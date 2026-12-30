#![forbid(unsafe_code)]
mod broker;
use broker::*;
use display2mqtt_core::*;
use display2mqtt_mqtt::*;

use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering::SeqCst},
    },
    thread,
    time::{Duration, Instant},
};

const WAIT: Duration = Duration::from_secs(5);
const BASE: &str = "display2mqtt/gaming-pc/";
const DISCOVERY: &str = "homeassistant/device/display2mqtt_gaming-pc/config";

fn listener() -> TcpListener {
    TcpListener::bind(("127.0.0.1", 0)).unwrap()
}
fn accept(l: &TcpListener) -> TcpStream {
    l.set_nonblocking(true).unwrap();
    let start = Instant::now();
    loop {
        if let Ok((s, peer)) = l.accept() {
            assert!(peer.ip().is_loopback());
            s.set_nonblocking(false).unwrap();
            s.set_read_timeout(Some(WAIT)).unwrap();
            s.set_write_timeout(Some(WAIT)).unwrap();
            s.set_nodelay(true).unwrap();
            return s;
        }
        assert!(start.elapsed() < WAIT, "connection deadline");
        thread::sleep(Duration::from_millis(5));
    }
}
impl<S: Read + Write> Broker<S> {
    fn subscribe(&mut self, early: bool) {
        self.connect(0);
        let Packet::Subscribe(id, filters) = self.recv() else {
            panic!()
        };
        assert_eq!(filters.len(), 3);
        for topic in [
            format!("{BASE}command"),
            format!("{BASE}profile/set"),
            "custom/status".into(),
        ] {
            assert!(filters.contains(&topic));
        }
        if early {
            self.apply("early");
        }
        self.suback(id, 3);
    }
    fn retained_command(&mut self) {
        self.publish(&format!("{BASE}profile/set"), "gaming", true);
        assert!(matches!(self.recv(), Packet::PubAck(id) if id == self.id));
        // rumqttc flushes PUBACKs before the agent handles a batch of events.
        // Send a harmless birth-topic message only after the first ACK. Its
        // ACK requires a new read, after the agent has queued the rejection.
        self.publish("custom/status", "offline", false);
        assert!(matches!(self.recv(), Packet::PubAck(id) if id == self.id));
    }
    fn hold_rejection(&mut self) -> u16 {
        self.connect(0);
        let Packet::Subscribe(id, _) = self.recv() else {
            panic!()
        };
        self.retained_command();
        id
    }
    fn expect_rejection(&mut self) {
        assert_eq!(self.expect("result")["error"]["code"], "retained_command");
    }
    fn publication(&mut self) -> Publish {
        loop {
            match self.recv() {
                Packet::PubAck(_) => continue,
                Packet::Publish(p) => {
                    assert_eq!(p.retain, p.topic != format!("{BASE}result"));
                    self.ack(p.pkid);
                    return p;
                }
                _ => panic!("expected publish"),
            }
        }
    }
    fn expect(&mut self, topic: &str) -> Value {
        let p = self.publication();
        assert_eq!(
            p.topic,
            if topic == DISCOVERY {
                topic.into()
            } else {
                format!("{BASE}{topic}")
            }
        );
        serde_json::from_slice(&p.payload)
            .unwrap_or_else(|_| Value::String(String::from_utf8(p.payload.to_vec()).unwrap()))
    }
    fn online(&mut self) {
        self.subscribe(false);
        self.initial();
    }
    fn initial(&mut self) {
        self.expect(DISCOVERY);
        self.expect("state");
        self.expect("diagnostics");
        assert_eq!(self.expect("availability"), "online");
    }
    fn command(&mut self, v: Value) {
        self.publish(&format!("{BASE}command"), &v.to_string(), false)
    }
    fn apply(&mut self, id: &str) {
        self.command(json!({"action":"apply","profile":"gaming","request_id":id}))
    }
    fn result(&mut self, id: &str) -> Value {
        loop {
            let p = self.publication();
            if p.topic == format!("{BASE}result") {
                let r: Value = serde_json::from_slice(&p.payload).unwrap();
                assert_eq!(r["request_id"], id);
                return r;
            }
            assert!(p.topic.ends_with("/diagnostics") || p.topic.ends_with("/state"));
        }
    }
    fn offline(&mut self) {
        loop {
            let p = self.publication();
            if p.topic.ends_with("/availability") {
                assert_eq!(&p.payload[..], b"offline");
                break;
            }
            assert!(p.topic.ends_with("/diagnostics") || p.topic.ends_with("/state"));
        }
        assert!(matches!(self.recv(), Packet::Disconnect));
    }
}
#[derive(Default, Clone)]
struct Fake {
    notifications: Arc<AtomicBool>,
    pending: Arc<AtomicBool>,
    unreadable: Arc<AtomicBool>,
    ambiguous: Arc<AtomicBool>,
    reads: Arc<std::sync::atomic::AtomicUsize>,
    calls: Arc<Mutex<Vec<String>>>,
    hold: Arc<AtomicBool>,
    changed: Arc<AtomicBool>,
    saved: Arc<AtomicBool>,
    busy: Arc<AtomicBool>,
}
impl ProfileApplier for Fake {
    fn apply(&mut self, name: &str) -> Outcome {
        self.calls.lock().unwrap().push(name.into());
        let start = Instant::now();
        while self.hold.load(SeqCst) && start.elapsed() < Duration::from_secs(45) {
            thread::sleep(Duration::from_millis(5));
        }
        if self.busy.load(SeqCst) {
            return Outcome::Failed {
                duration: start.elapsed(),
                cause: TransitionError::Busy,
            };
        }
        Outcome::NoChange(Observation {
            scaling_warning: None,
            topology: Ok(Topology { outputs: vec![] }),
            duration: start.elapsed(),
        })
    }
    fn restore_known_good(&mut self) -> Outcome {
        self.apply("restore")
    }
}
impl StateReader for Fake {
    fn take_refresh(&mut self) -> Option<bool> {
        self.notifications
            .load(SeqCst)
            .then(|| self.pending.swap(false, SeqCst))
    }
    fn read(&mut self) -> Result<(Topology, SessionState), ErrorCode> {
        self.reads.fetch_add(1, SeqCst);
        if self.unreadable.load(SeqCst) {
            return Err(ErrorCode::Internal);
        }
        let mut outputs = vec![];
        if self.changed.load(SeqCst) {
            outputs.push(Output {
                key: OutputKey::new(1, 1),
                identity: OutputIdentity {
                    technology: Technology::Hdmi,
                    hardware_id: Some("ABC1235".into()),
                    friendly_name: None,
                    device_path: None,
                    adapter_path: None,
                    connector_instance: None,
                },
                active: None,
                hdr_enabled: None,
            });
        }
        if self.ambiguous.load(SeqCst) {
            let mut other = outputs[0].clone();
            other.key = OutputKey::new(1, 2);
            outputs.push(other);
        }
        Ok((Topology { outputs }, SessionState::Console))
    }
    fn discovery_published(&mut self, c: &ComponentList) {
        assert!(!c.is_empty());
        self.saved.store(true, SeqCst);
    }
}
struct Run {
    fake: Fake,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<Result<(), &'static str>>>,
}
impl Run {
    fn start(l: &TcpListener, options: ClientOptions, tls: bool) -> Self {
        Self::with_max_age(l, options, tls, 1)
    }
    fn with_max_age(l: &TcpListener, options: ClientOptions, tls: bool, max_age_s: u64) -> Self {
        let mut c = Config::parse(include_str!("../../../config/example.toml")).unwrap();
        let m = c.mqtt.as_mut().unwrap();
        m.host = "127.0.0.1".into();
        m.username = Some("synthetic-login".into());
        m.port = l.local_addr().unwrap().port();
        m.tls = tls;
        m.allow_restore = true;
        m.max_command_age_s = max_age_s;
        m.discovery.birth_topic = Some("custom/status".into());
        let fake = Fake::default();
        let mut reader = fake.clone();
        let worker = fake.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let handle =
            thread::spawn(move || Agent::new(&c, options)?.run(worker, &mut reader, &flag));
        Self {
            fake,
            stop,
            handle: Some(handle),
        }
    }
    fn stop(&self) {
        self.stop.store(true, SeqCst)
    }
    fn join(&mut self) -> Result<(), &'static str> {
        self.handle.take().unwrap().join().unwrap()
    }
}
impl Drop for Run {
    fn drop(&mut self) {
        self.stop();
        self.fake.hold.store(false, SeqCst);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}
fn start() -> (TcpListener, Run, Broker<TcpStream>) {
    let l = listener();
    let run = Run::start(&l, ClientOptions::default(), false);
    let b = Broker::new(accept(&l));
    (l, run, b)
}

#[test]
fn subscription_barrier_retained_birth_and_external_change() {
    let (_l, r, mut b) = start();
    b.subscribe(true);
    b.initial();
    assert!(r.fake.saved.load(SeqCst));
    let mut delayed = Publish::new(
        format!("{BASE}command"),
        json!({"action":"apply","profile":"gaming","request_id":"early"}).to_string(),
    );
    delayed.pkid = 1;
    delayed.dup = true;
    b.duplicate(delayed);
    b.publish(&format!("{BASE}profile/set"), "gaming", true);
    b.expect_rejection();
    r.fake.changed.store(true, SeqCst);
    assert_eq!(b.expect("state")["displays"][1]["available"], true);
    b.io.set_read_timeout(Some(Duration::from_secs(7))).unwrap();
    b.publish("custom/status", "online", false);
    b.expect(DISCOVERY);
    b.expect("state");
    assert!(r.fake.calls.lock().unwrap().is_empty());
    r.stop();
    b.offline();
}
#[test]
fn slow_apply_allows_status_ping_and_supersession() {
    let (_l, r, mut b) = start();
    b.online();
    r.fake.hold.store(true, SeqCst);
    b.apply("a");
    assert_eq!(b.expect("state")["transitioning"], true);
    b.apply("a");
    b.apply("b");
    b.command(json!({"action":"restore","request_id":"c"}));
    assert_eq!(b.result("b")["error"]["code"], "superseded");
    b.command(json!({"action":"status","request_id":"s"}));
    assert_eq!(b.result("s")["success"], true);
    b.io.set_read_timeout(Some(Duration::from_secs(35)))
        .unwrap();
    assert!(matches!(b.recv(), Packet::PingReq));
    b.pong();
    r.fake.hold.store(false, SeqCst);
    let verified = b.expect("state");
    assert_eq!(verified["last_request_id"], "a");
    let a = b.result("a");
    assert_eq!(a["changed"], false);
    assert_eq!(b.result("c")["success"], true);
    b.apply("a");
    assert_eq!(b.result("a"), a);
    assert_eq!(*r.fake.calls.lock().unwrap(), ["gaming", "restore"]);
    r.stop();
    b.offline();
}
#[test]
fn restart_drops_old_results_and_preserves_gate() {
    let (l, r, mut b) = start();
    b.online();
    r.fake.hold.store(true, SeqCst);
    b.apply("once");
    b.expect("state");
    let addr = l.local_addr().unwrap();
    drop(b);
    drop(l);
    r.fake.hold.store(false, SeqCst);
    thread::sleep(Duration::from_millis(200));
    let l = TcpListener::bind(addr).unwrap();
    let mut b = Broker::new(accept(&l));
    b.online();
    b.apply("once");
    assert_eq!(b.result("once")["success"], true);
    assert_eq!(*r.fake.calls.lock().unwrap(), ["gaming"]);
    r.stop();
    b.offline();
}
#[test]
fn shutdown_drains_running_only() {
    let (_l, r, mut b) = start();
    b.online();
    r.fake.hold.store(true, SeqCst);
    b.apply("running");
    b.expect("state");
    b.apply("waiting");
    b.command(json!({"action":"status","request_id":"barrier"}));
    b.result("barrier");
    r.stop();
    assert_eq!(b.result("waiting")["error"]["code"], "cancelled");
    r.fake.hold.store(false, SeqCst);
    assert_eq!(b.result("running")["success"], true);
    b.offline();
    assert_eq!(*r.fake.calls.lock().unwrap(), ["gaming"]);
}
#[test]
fn shutdown_has_deadline() {
    let l = listener();
    let mut r = Run::start(
        &l,
        ClientOptions {
            shutdown_timeout: Duration::from_millis(250),
            ..Default::default()
        },
        false,
    );
    let mut b = Broker::new(accept(&l));
    b.online();
    r.fake.hold.store(true, SeqCst);
    let topic = format!("{BASE}availability");
    let mut observer = Peer::new(&l, b.hub.clone(), "observer");
    observer.subscribe(&topic);
    let online = observer.delivery();
    assert!(online.retain);
    assert_eq!(online.payload, b"online");
    b.apply("blocked");
    b.expect("state");
    r.stop();
    let start = Instant::now();
    assert!(r.join().is_err());
    assert!(start.elapsed() < Duration::from_secs(2));
    // No graceful DISCONNECT may suppress the Will on a timed out stop.
    assert!(b.read().is_none());
    let offline = observer.delivery();
    assert!(!offline.retain);
    assert_eq!(offline.payload, b"offline");
    let mut late = Peer::new(&l, b.hub.clone(), "late");
    late.subscribe(&topic);
    let saved = late.delivery();
    assert!(saved.retain);
    assert_eq!(saved.payload, b"offline");
    r.fake.hold.store(false, SeqCst);
}

#[test]
fn refused_credentials_back_off_without_disclosing_connection_details() {
    struct Capture(Mutex<String>);
    impl log::Log for Capture {
        fn enabled(&self, _: &log::Metadata) -> bool {
            true
        }
        fn log(&self, record: &log::Record) {
            self.0.lock().unwrap().push_str(&record.args().to_string());
        }
        fn flush(&self) {}
    }
    static LOG: Capture = Capture(Mutex::new(String::new()));
    log::set_logger(&LOG).unwrap();
    log::set_max_level(log::LevelFilter::Trace);
    let options = ClientOptions {
        password: Some("synthetic-secret".into()),
        ..Default::default()
    };
    let debug = format!("{options:?}");
    let l = listener();
    let mut r = Run::start(&l, options, false);
    let mut b = Broker::new(accept(&l));
    let now = Instant::now();
    b.connect(4);
    let mut b = Broker::new(accept(&l));
    assert!(now.elapsed() >= Duration::from_millis(490));
    b.connect(5);
    r.stop();
    let output = format!("{debug} {:?} {}", r.join(), LOG.0.lock().unwrap());
    assert!(output.contains("credentials refused"));
    for secret in ["synthetic-login", "synthetic-secret", "127.0.0.1"] {
        assert!(!output.contains(secret))
    }
}

#[cfg(not(windows))]
#[test]
fn tls_requires_trusted_chain_and_matching_host() {
    use rcgen::{BasicConstraints, CertificateParams, IsCa, KeyPair};
    use rustls::{ServerConfig, ServerConnection, StreamOwned, pki_types::PrivatePkcs8KeyDer};
    let mut ca_params = CertificateParams::default();
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let signer = KeyPair::generate().unwrap();
    let ca = ca_params.self_signed(&signer).unwrap();
    for (name, trusted, accepted) in [
        ("127.0.0.1", false, false),
        ("wrong.invalid", true, false),
        ("127.0.0.1", true, true),
    ] {
        let key = KeyPair::generate().unwrap();
        let mut params = CertificateParams::new(vec![name.into()]).unwrap();
        params
            .distinguished_name
            .push(rcgen::DnType::CommonName, name);
        let cert = params.signed_by(&key, &ca, &signer).unwrap();
        // Test-only loopback endpoint. Keep native TLS in the product and
        // avoid pulling a second native build system into these tests.
        #[allow(deprecated)]
        let server =
            ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(
                    vec![cert.der().clone()],
                    PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
                )
                .unwrap();
        let server = Arc::new(server);
        let l = listener();
        let mut m = Config::parse(include_str!("../../../config/example.toml"))
            .unwrap()
            .mqtt
            .unwrap();
        m.host = "127.0.0.1".into();
        m.port = l.local_addr().unwrap().port();
        let extra_ca = trusted.then(|| ca.pem().into_bytes());
        let probe = thread::spawn(move || {
            test_broker(
                &m,
                ClientOptions {
                    extra_ca,
                    ..Default::default()
                },
            )
        });
        let mut io = StreamOwned::new(ServerConnection::new(server.clone()).unwrap(), accept(&l));
        if accepted {
            let mut b = Broker::new(io);
            assert!(matches!(b.recv(), Packet::Connect(_, None)));
            b.io.write_all(&[0x20, 2, 0, 0]).unwrap();
            let Packet::Subscribe(id, topics) = b.recv() else {
                panic!()
            };
            assert_eq!(topics.len(), 3);
            b.suback(id, 3);
            assert!(matches!(b.recv(), Packet::Disconnect));
            assert_eq!(probe.join().unwrap(), Ok(()));
        } else {
            assert!(!matches!(io.read(&mut [0]), Ok(1)));
            assert_eq!(probe.join().unwrap(), Err("tls_failed"));
        }
        let l = listener();
        let r = Run::start(
            &l,
            ClientOptions {
                extra_ca: trusted.then(|| ca.pem().into_bytes()),
                ..Default::default()
            },
            true,
        );
        let mut io = StreamOwned::new(ServerConnection::new(server).unwrap(), accept(&l));
        if accepted {
            let mut b = Broker::new(io);
            b.online();
            r.stop();
            b.offline();
        } else {
            match io.read(&mut [0]) {
                Ok(0) => (),
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::InvalidData
                            | std::io::ErrorKind::UnexpectedEof
                            | std::io::ErrorKind::ConnectionReset
                            | std::io::ErrorKind::BrokenPipe
                    ) => {}
                _ => panic!("expected TLS rejection before any MQTT bytes"),
            }
            r.stop();
        }
    }
}

fn offline_agent() -> (TcpListener, Run, Peer) {
    // Keep the general age limit well beyond the two-second readiness margin.
    let l = listener();
    let r = Run::with_max_age(&l, ClientOptions::default(), false, 30);
    let mut b = Broker::new(accept(&l));
    b.online();
    let publisher = Peer::new(&l, b.hub.clone(), "publisher");
    drop(b);
    (l, r, publisher)
}

fn timestamped_apply(age_ms: u64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let issued = now - age_ms;
    json!({"action":"apply","profile":"gaming","request_id":"offline","issued_at":issued})
        .to_string()
}

#[test]
fn command_published_while_offline_is_never_delivered_or_run() {
    let (l, r, mut publisher) = offline_agent();
    publisher.publish(&format!("{BASE}command"), &timestamped_apply(0), false);
    let mut b = Broker::with_hub(accept(&l), publisher.server.hub.clone());
    b.online();
    b.flush();
    // The broker assigns an id to every delivery, even one ignored during startup.
    assert_eq!(b.id, 0);
    b.command(json!({"action":"status","request_id":"barrier"}));
    assert_eq!(b.result("barrier")["success"], true);
    r.stop();
    b.offline();
    assert!(r.fake.calls.lock().unwrap().is_empty());
}

#[test]
fn command_repeated_after_reconnect_is_stale_if_issued_over_two_seconds_before_online() {
    let (l, r, mut publisher) = offline_agent();
    let message = timestamped_apply(2_001);
    publisher.publish(&format!("{BASE}command"), &message, false);
    publisher.publish(&format!("{BASE}profile/set"), "gaming", true);
    let mut b = Broker::with_hub(accept(&l), publisher.server.hub.clone());
    b.online();
    b.expect_rejection();
    publisher.publish(&format!("{BASE}command"), &message, false);
    b.flush();
    assert_eq!(b.result("offline")["error"]["code"], "stale");
    assert!(r.fake.calls.lock().unwrap().is_empty());
    r.stop();
    b.offline();
}
#[test]
fn plain_profile_redelivery_is_not_a_second_request() {
    let (_l, r, mut b) = start();
    b.online();
    b.publish(&format!("{BASE}profile/set"), "gaming", false);
    // Consume the first acknowledgment before simulating a lost ACK.
    assert!(matches!(b.recv(), Packet::PubAck(_)));
    let mut dup = Publish::new(format!("{BASE}profile/set"), "gaming");
    dup.dup = true;
    dup.pkid = b.id;
    b.duplicate(dup);
    b.expect("state");
    b.expect("state");
    assert_eq!(b.expect("result")["success"], true);
    b.expect("diagnostics");
    b.command(json!({"action":"status","request_id":"after"}));
    assert_eq!(b.result("after")["success"], true);
    r.stop();
    b.offline();
    assert_eq!(*r.fake.calls.lock().unwrap(), ["gaming"]);
}

#[test]
fn refusal_clears_transitioning_before_result() {
    let (_l, r, mut b) = start();
    b.online();
    r.fake.busy.store(true, SeqCst);
    b.apply("busy");
    assert_eq!(b.expect("state")["transitioning"], true);
    assert_eq!(b.expect("state")["transitioning"], false);
    assert_eq!(b.result("busy")["error"]["code"], "busy");
    assert_eq!(b.expect("diagnostics")["last_error"], "busy");
    r.stop();
    b.offline();
}
#[test]
fn waiter_expires_while_running() {
    let (_l, r, mut b) = start();
    b.online();
    r.fake.hold.store(true, SeqCst);
    b.apply("running");
    b.expect("state");
    let issued = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    b.command(json!({"action":"restore","request_id":"waiting","issued_at":issued}));
    b.command(json!({"action":"status","request_id":"barrier"}));
    b.result("barrier");
    thread::sleep(Duration::from_millis(1100));
    r.fake.hold.store(false, SeqCst);
    assert_eq!(b.result("running")["success"], true);
    assert_eq!(b.result("waiting")["error"]["code"], "stale");
    assert_eq!(*r.fake.calls.lock().unwrap(), ["gaming"]);
    r.stop();
    b.offline();
}

fn queued(r: &Run, b: &mut Broker<TcpStream>) {
    r.fake.hold.store(true, SeqCst);
    b.apply("a");
    b.expect("state");
    b.apply("b");
    b.command(json!({"action":"status","request_id":"barrier"}));
    b.result("barrier");
}
#[test]
fn loss_cancels_waiter_and_caches_rejection() {
    let (l, r, mut b) = start();
    b.online();
    queued(&r, &mut b);
    drop(b);
    thread::sleep(Duration::from_millis(200));
    r.fake.hold.store(false, SeqCst);
    let mut b = Broker::new(accept(&l));
    b.online();
    b.apply("b");
    assert_eq!(b.result("b")["error"]["code"], "cancelled");
    assert_eq!(r.fake.calls.lock().unwrap().len(), 1);
    r.stop();
    b.offline();
}
#[test]
fn reconnect_during_transition() {
    let (l, r, mut b) = start();
    b.online();
    queued(&r, &mut b);
    drop(b);
    let mut b = Broker::new(accept(&l));
    b.subscribe(false);
    b.expect(DISCOVERY);
    assert_eq!(b.expect("state")["transitioning"], true);
    b.expect("diagnostics");
    b.expect("availability");
    r.fake.hold.store(false, SeqCst);
    assert_eq!(b.result("a")["success"], true);
    r.stop();
    b.offline();
}
#[test]
fn waiter_requires_result_ack() {
    for disconnect in [true, false] {
        let (l, r, mut b) = start();
        b.online();
        queued(&r, &mut b);
        r.fake.hold.store(false, SeqCst);
        b.expect("state");
        let Packet::Publish(p) = b.recv() else {
            panic!()
        };
        assert!(p.topic.ends_with("/result"));
        thread::sleep(Duration::from_millis(180));
        assert_eq!(r.fake.calls.lock().unwrap().len(), 1);
        if disconnect {
            drop(b);
            b = Broker::new(accept(&l));
            b.online();
            b.apply("b");
            assert_eq!(b.result("b")["error"]["code"], "cancelled");
        } else {
            b.ack(p.pkid);
            assert_eq!(b.result("b")["success"], true);
        }
        r.stop();
        b.offline();
    }
}
#[test]
fn retained_before_suback_waits() {
    let (_l, r, mut b) = start();
    let id = b.hold_rejection();
    b.io.set_read_timeout(Some(Duration::from_millis(150)))
        .unwrap();
    assert!(b.io.peek(&mut [0]).is_err());
    b.io.set_read_timeout(Some(WAIT)).unwrap();
    b.suback(id, 3);
    b.initial();
    b.expect_rejection();
    r.stop();
    b.offline();
}
#[test]
fn shutdown_interrupts_connect() {
    let l = listener();
    let mut r = Run::start(
        &l,
        ClientOptions {
            shutdown_timeout: Duration::from_millis(200),
            ..Default::default()
        },
        false,
    );
    let mut b = Broker::new(accept(&l));
    assert!(matches!(b.recv(), Packet::Connect(..)));
    let start = Instant::now();
    r.stop();
    let _ = r.join();
    assert!(start.elapsed() < Duration::from_millis(500));
}
#[test]
fn status_reads_immediately() {
    let (_l, r, mut b) = start();
    b.online();
    thread::sleep(Duration::from_millis(90));
    r.fake.changed.store(true, SeqCst);
    b.command(json!({"action":"status","request_id":"read"}));
    assert_eq!(b.expect("state")["displays"][1]["available"], true);
    b.result("read");
    r.stop();
    b.offline();
}
#[test]
fn no_poll_during_transition() {
    let (_l, r, mut b) = start();
    b.online();
    queued(&r, &mut b);
    let reads = r.fake.reads.load(SeqCst);
    thread::sleep(Duration::from_millis(700));
    b.command(json!({"action":"status","request_id":"read"}));
    assert_eq!(b.result("read")["success"], true);
    assert_eq!(reads, r.fake.reads.load(SeqCst));
    r.fake.hold.store(false, SeqCst);
    b.result("a");
    b.result("b");
    r.stop();
    b.offline();
}
#[test]
fn failed_read_keeps_connection() {
    let (_l, r, mut b) = start();
    b.online();
    r.fake.unreadable.store(true, SeqCst);
    assert_eq!(b.expect("diagnostics")["last_error"], "internal");
    b.apply("still-online");
    assert_eq!(b.result("still-online")["success"], true);
    r.stop();
    b.offline();
}
#[test]
#[should_panic(expected = "packet identifier already in use")]
fn broker_rejects_reused_subscribe_id() {
    let l = listener();
    let mut s = TcpStream::connect(l.local_addr().unwrap()).unwrap();
    let mut b = Broker::new(accept(&l));
    s.write_all(b"\x10\x0d\0\x04MQTT\x04\x02\0\x1e\0\x01p")
        .unwrap();
    b.recv();
    s.write_all(b"\x82\x06\0\x01\0\x01x\x01\x32\x05\0\x01x\0\x01")
        .unwrap();
    b.recv();
    b.recv();
}

fn assert_failed_status(result: &Value) {
    assert_eq!(result["success"], false);
    assert_eq!(result["changed"], false);
    assert_eq!(result["error"]["code"], "internal");
    assert_eq!(result.get("actual_profile"), Some(&Value::Null));
}

#[test]
fn ambiguous_observation_keeps_state_and_running_result() {
    let (_l, r, mut b) = start();
    b.online();
    r.fake.hold.store(true, SeqCst);
    b.apply("in-flight");
    assert_eq!(b.expect("state")["transitioning"], true);
    r.fake.changed.store(true, SeqCst);
    r.fake.ambiguous.store(true, SeqCst);
    thread::sleep(Duration::from_millis(650));
    r.fake.hold.store(false, SeqCst);
    assert_eq!(b.result("in-flight")["success"], true);
    b.expect("diagnostics");
    b.command(json!({"action":"status","request_id":"read"}));
    assert_eq!(b.expect("diagnostics")["last_error"], "internal");
    let failed = b.result("read");
    assert_failed_status(&failed);
    r.fake.ambiguous.store(false, SeqCst);
    b.command(json!({"action":"status","request_id":"recovered"}));
    assert_eq!(b.expect("state")["displays"][1]["available"], true);
    assert_eq!(b.result("recovered")["success"], true);
    b.command(json!({"action":"status","request_id":"read"}));
    assert_eq!(b.result("read"), failed);
    r.stop();
    b.offline();
}

#[test]
fn completion_before_suback_precedes_reconnect_state() {
    for during_connect in [false, true] {
        let (l, r, mut b) = start();
        b.online();
        r.fake.hold.store(true, SeqCst);
        b.apply("finished");
        b.expect("state");
        drop(b);
        let mut b = Broker::new(accept(&l));
        if !during_connect {
            b.connect(0);
        }
        r.fake.hold.store(false, SeqCst);
        thread::sleep(Duration::from_millis(150));
        if during_connect {
            b.connect(0);
        }
        let Packet::Subscribe(id, _) = b.recv() else {
            panic!()
        };
        b.suback(id, 3);
        b.expect(DISCOVERY);
        let first = b.expect("state");
        assert_eq!(first["transitioning"], false);
        assert_eq!(first["last_request_id"], "finished");
        b.expect("diagnostics");
        assert_eq!(b.expect("availability"), "online");
        b.apply("finished");
        assert_eq!(b.result("finished")["success"], true);
        assert_eq!(r.fake.calls.lock().unwrap().len(), 1);
        r.stop();
        b.offline();
    }
}

#[test]
fn first_verified_state_gates_availability_and_commands() {
    let (_l, r, mut b) = start();
    r.fake.unreadable.store(true, SeqCst);
    let id = b.hold_rejection();
    b.suback(id, 3);
    b.expect(DISCOVERY);
    assert_eq!(b.expect("diagnostics")["last_error"], "internal");
    b.command(json!({"action":"status","request_id":"before"}));
    b.apply("ignored");
    for _ in 0..2 {
        assert!(matches!(b.recv(), Packet::PubAck(_)));
    }
    thread::sleep(Duration::from_millis(650));
    assert!(r.fake.reads.load(SeqCst) >= 2);
    assert!(r.fake.calls.lock().unwrap().is_empty());
    r.fake.unreadable.store(false, SeqCst);
    b.expect("state");
    b.expect("diagnostics");
    assert_eq!(b.expect("availability"), "online");
    b.command(json!({"action":"status","request_id":"after"}));
    b.expect_rejection();
    assert_eq!(b.result("after")["success"], true);
    r.stop();
    b.offline();
}

#[test]
fn accepted_stop_waits_for_suback_then_disconnects() {
    let (_l, mut r, mut b) = start();
    let id = b.hold_rejection();
    r.stop();
    thread::sleep(Duration::from_millis(120));
    b.suback(id, 3);
    b.expect_rejection();
    b.offline();
    r.join().unwrap();
    assert!(r.fake.calls.lock().unwrap().is_empty());
}

#[test]
fn stop_during_announcement_suppresses_online() {
    let (_l, mut r, mut b) = start();
    b.subscribe(false);
    let Packet::Publish(discovery) = b.recv() else {
        panic!()
    };
    assert_eq!(discovery.topic, DISCOVERY);
    b.retained_command();
    r.stop();
    thread::sleep(Duration::from_millis(100));
    b.ack(discovery.pkid);
    b.expect("state");
    b.expect("diagnostics");
    b.expect_rejection();
    b.offline();
    r.join().unwrap();
    assert!(r.fake.calls.lock().unwrap().is_empty());
}

#[test]
fn failed_accepted_stop_returns_error() {
    let (_l, mut r, mut b) = start();
    b.online();
    r.stop();
    let Packet::Publish(p) = b.recv() else {
        panic!()
    };
    assert_eq!(p.payload, b"offline");
    drop(b);
    assert!(r.join().is_err());
}

#[test]
fn unacknowledged_subscription_cannot_stop_cleanly() {
    let l = listener();
    let mut r = Run::start(
        &l,
        ClientOptions {
            shutdown_timeout: Duration::from_millis(250),
            ..Default::default()
        },
        false,
    );
    let mut b = Broker::new(accept(&l));
    b.connect(0);
    assert!(matches!(b.recv(), Packet::Subscribe(..)));
    let before = Instant::now();
    r.stop();
    assert!(r.join().is_err());
    assert!(before.elapsed() < Duration::from_secs(1));
}

#[test]
fn reconnect_uses_last_verified_state_when_reader_fails() {
    let (l, r, mut b) = start();
    r.fake.changed.store(true, SeqCst);
    b.online();
    drop(b);
    r.fake.unreadable.store(true, SeqCst);
    let mut b = Broker::new(accept(&l));
    b.subscribe(false);
    b.expect(DISCOVERY);
    assert_eq!(b.expect("state")["displays"][1]["available"], true);
    assert_eq!(b.expect("diagnostics")["last_error"], "internal");
    assert_eq!(b.expect("availability"), "online");
    b.command(json!({"action":"status","request_id":"cached"}));
    assert_failed_status(&b.result("cached"));
    r.stop();
    b.offline();
}

#[test]
fn stop_waiting_for_state_flushes_rejection() {
    let (_l, mut r, mut b) = start();
    r.fake.unreadable.store(true, SeqCst);
    let id = b.hold_rejection();
    b.suback(id, 3);
    b.expect(DISCOVERY);
    b.expect("diagnostics");
    r.stop();
    b.expect_rejection();
    b.offline();
    r.join().unwrap();
}

#[test]
fn refresh_waits_for_idle_and_wakes_before_fallback() {
    let (_l, r, mut b) = start();
    r.fake.notifications.store(true, SeqCst);
    b.online();
    r.fake.hold.store(true, SeqCst);
    b.apply("a");
    b.expect("state");
    r.fake.pending.store(true, SeqCst);
    r.fake.changed.store(true, SeqCst);
    thread::sleep(Duration::from_millis(100));
    assert!(r.fake.pending.load(SeqCst));
    r.fake.hold.store(false, SeqCst);
    b.result("a");
    b.expect("diagnostics");
    assert_eq!(b.expect("state")["displays"][1]["available"], true);
    assert!(!r.fake.pending.load(SeqCst));
    thread::sleep(Duration::from_millis(700));
    let before = r.fake.reads.load(SeqCst);
    thread::sleep(Duration::from_millis(650));
    assert_eq!(before, r.fake.reads.load(SeqCst));
    let until = Instant::now() + Duration::from_secs(5);
    while before == r.fake.reads.load(SeqCst) && Instant::now() < until {
        thread::sleep(Duration::from_millis(50))
    }
    assert!(
        r.fake.reads.load(SeqCst) > before,
        "missed notification needs a five-second fallback"
    );
    r.fake.changed.store(false, SeqCst);
    r.fake.pending.store(true, SeqCst);
    assert_eq!(b.expect("state")["displays"][1]["available"], false);
    r.stop();
    b.offline();
}

#[test]
fn flood_status_replays_without_reading_and_limits_new_ids() {
    let (_l, r, mut b) = start();
    r.fake.notifications.store(true, SeqCst);
    b.online();
    let status = |id: &str| json!({"action":"status","request_id":id});
    let started = Instant::now();
    b.command(status("first"));
    let first = b.result("first");
    assert_eq!(first["success"], true);
    let reads = r.fake.reads.load(SeqCst);
    for _ in 0..10 {
        b.command(status("first"));
        assert_eq!(b.result("first"), first);
    }
    assert_eq!(r.fake.reads.load(SeqCst), reads);
    b.command(json!({"action":"status","request_id":"bad","extra":true}));
    assert_eq!(b.result("bad")["error"]["code"], "invalid_command");
    // Fill the low-priority allowance with replays while idle. The ignored
    // request must spend neither the second read nor its request ID.
    b.command(status("first"));
    assert!(matches!(b.recv(), Packet::PubAck(_)));
    let Packet::Publish(held) = b.recv() else {
        panic!()
    };
    assert_eq!(
        serde_json::from_slice::<Value>(&held.payload).unwrap(),
        first
    );
    for _ in 0..100 {
        b.command(status("first"));
    }
    b.command(status("second"));
    for _ in 0..101 {
        assert!(matches!(b.recv(), Packet::PubAck(_)));
    }
    b.ack(held.pkid);
    for _ in 0..47 {
        assert_eq!(b.result("first"), first);
    }
    assert_eq!(r.fake.reads.load(SeqCst), reads);
    b.command(status("second"));
    assert_eq!(b.result("second")["success"], true);
    // The broker may take long enough to earn more reads. Bound every
    // prefix by elapsed time and require exactly one read per success.
    // The fixed-clock gate test checks the exact refill boundary.
    let mut successes = 2;
    for i in 0..10 {
        let id = i.to_string();
        b.command(status(&id));
        let result = b.result(&id);
        if result["success"] == true {
            successes += 1;
        } else {
            assert_eq!(result["error"]["code"], "busy");
        }
        assert!(successes <= 2 + started.elapsed().as_secs() as usize);
        assert_eq!(r.fake.reads.load(SeqCst), reads + successes - 1);
    }
    r.stop();
    b.offline();
}

fn burst(valid: bool) {
    let (_l, r, mut b) = start();
    r.fake.notifications.store(true, SeqCst);
    b.online();
    r.fake.hold.store(true, SeqCst);
    b.apply("running");
    // Hold the only in-flight publication until every delivery is acknowledged.
    assert!(matches!(b.recv(), Packet::PubAck(_)));
    let Packet::Publish(state) = b.recv() else {
        panic!()
    };
    assert!(state.topic.ends_with("/state"));
    for i in 0..300 {
        if valid {
            b.apply(&format!("apply-{i}"));
        } else if i % 2 == 0 {
            b.publish(&format!("{BASE}command"), "{", false);
        } else {
            b.publish(&format!("{BASE}profile/set"), "invalid", false);
        }
    }
    b.apply("running");
    b.command(json!({"action":"apply","profile":"gaming","issued_at":1,"request_id":"old"}));
    let status = json!({"action":"status","request_id":"retry"});
    b.command(status.clone());
    for _ in 0..303 {
        assert!(matches!(b.recv(), Packet::PubAck(_)));
    }
    r.fake.hold.store(false, SeqCst);
    b.ack(state.pkid);
    for _ in 0..47 {
        let result = b.expect("result");
        assert_eq!(result["success"], false);
        if valid {
            assert_eq!(result["error"]["code"], "superseded");
        }
    }
    assert_eq!(b.expect("state")["transitioning"], false);
    assert_eq!(b.result("running")["success"], true);
    b.expect("diagnostics");
    if valid {
        assert_eq!(b.result("apply-299")["success"], true);
        b.expect("diagnostics");
    }
    let reads = r.fake.reads.load(SeqCst);
    b.command(status);
    assert_eq!(b.result("retry")["success"], true);
    assert_eq!(r.fake.reads.load(SeqCst), reads + 1);
    assert_eq!(
        r.fake.calls.lock().unwrap().len(),
        if valid { 2 } else { 1 }
    );
    r.stop();
    b.offline();
}

#[test]
fn flood_invalid_keeps_connection() {
    burst(false);
}

#[test]
fn flood_valid_keeps_connection_and_last_waiter() {
    burst(true);
}

#[test]
fn probe_has_one_deadline_even_while_waiting_for_suback() {
    let l = listener();
    let mut m = Config::parse(include_str!("../../../config/example.toml"))
        .unwrap()
        .mqtt
        .unwrap();
    m.host = "127.0.0.1".into();
    m.port = l.local_addr().unwrap().port();
    m.tls = false;
    let start = Instant::now();
    let probe = thread::spawn(move || test_broker(&m, ClientOptions::default()));
    let mut b = Broker::new(accept(&l));
    assert!(matches!(b.recv(), Packet::Connect(_, None)));
    thread::sleep(Duration::from_secs(2));
    b.io.write_all(&[0x20, 2, 0, 0]).unwrap();
    assert!(matches!(b.recv(),Packet::Subscribe(_,filters) if filters.len()==3));
    assert_eq!(probe.join().unwrap(), Err("broker_timeout"));
    assert!(start.elapsed() < Duration::from_secs(17));
}
