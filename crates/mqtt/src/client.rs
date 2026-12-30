use crate::{ComponentList, Topics};
use display2mqtt_core::MqttSettings;
use rumqttc::{
    AsyncClient, ConnectReturnCode, ConnectionError, Event, LastWill, MqttOptions, Outgoing,
    Packet, QoS::AtLeastOnce as Q1, SubscribeFilter, SubscribeReasonCode, TlsConfiguration,
    Transport,
};
use std::{
    collections::VecDeque,
    fmt,
    net::IpAddr,
    time::{Duration, Instant},
};

pub(crate) const LOGIN_REFUSED: &str = "MQTT credentials refused or not authorized";

pub struct ClientOptions {
    pub password: Option<String>,
    /// One additional PEM trust anchor. System roots remain enabled.
    pub extra_ca: Option<Vec<u8>>,
    pub previous: ComponentList,
    pub shutdown_timeout: Duration,
}
impl ClientOptions {
    /// Settings shared by the client and offline configuration checks.
    pub fn validate_settings(m: &MqttSettings) -> Result<Topics> {
        let topics = Topics::new(m)?;
        if m.username
            .as_ref()
            .is_some_and(|user| user.len() > u16::MAX as usize)
        {
            return Err("MQTT username exceeds 65535 bytes");
        }
        Ok(topics)
    }
}
impl Default for ClientOptions {
    fn default() -> Self {
        Self {
            password: None,
            extra_ca: None,
            previous: ComponentList::new(),
            shutdown_timeout: Duration::from_secs(30),
        }
    }
}
impl fmt::Debug for ClientOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ClientOptions")
            .field("shutdown_timeout", &self.shutdown_timeout)
            .finish_non_exhaustive()
    }
}
pub(crate) type Result<T> = std::result::Result<T, &'static str>;
pub(crate) const MAX_OUTGOING: usize = 1024 * 1024;
pub(crate) const TICK: Duration = Duration::from_millis(40);
const CAPACITY: usize = 64;
const FULL: &str = "MQTT send queue full";
pub(crate) fn options(
    m: &MqttSettings,
    t: &Topics,
    o: &ClientOptions,
    probe: bool,
) -> Result<MqttOptions> {
    let id = if probe {
        format!("d2mtest{:016x}", fastrand::u64(..))
    } else {
        t.client_id.clone()
    };
    let mut opts = MqttOptions::new(id, &m.host, m.port);
    if !probe {
        opts.set_last_will(LastWill::new(&t.availability, "offline", Q1, true));
    }
    opts.set_clean_session(true)
        .set_keep_alive(Duration::from_secs(30))
        .set_max_packet_size(128 * 1024, MAX_OUTGOING)
        .set_inflight(1);
    if let Some(user) = &m.username {
        let password = o.password.as_deref().unwrap_or_default();
        if password.len() > 65535 {
            return Err("MQTT credentials too long");
        }
        opts.set_credentials(user.as_str(), password);
        if !password.is_empty()
            && !m.tls
            && !m.host.eq_ignore_ascii_case("localhost")
            && !m.host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
        {
            log::warn!("MQTT password sent over an unencrypted non-local connection");
        }
    } else if o.password.is_some() {
        return Err("MQTT password requires a username");
    }
    if m.tls {
        let tls = match &o.extra_ca {
            Some(ca) => TlsConfiguration::SimpleNative {
                ca: ca.clone(),
                client_auth: None,
            },
            None => TlsConfiguration::Native,
        };
        opts.set_transport(Transport::tls_with_config(tls));
    } else if o.extra_ca.is_some() {
        return Err("MQTT CA requires TLS");
    }
    Ok(opts)
}
#[derive(Clone, Copy)]
pub(crate) enum Ack {
    Normal,
    Discovery,
    Cleanup,
    Announce,
    Online,
    Offline,
    Transition,
}
pub(crate) enum Phase {
    Connecting,
    Subscribing { id: Option<u16> },
    WaitingForState { retry_at: Instant },
    Announcing,
    Ready,
    Draining,
    Closing,
}
pub(crate) struct Wire {
    client: AsyncClient,
    // At most one QoS 1 publication in flight and 64 in the client queue.
    pending: VecDeque<Ack>,
    rejected: Vec<crate::CommandResult>,
    pub phase: Phase,
    pub birth: Option<Instant>,
    progress: Instant,
}
impl Wire {
    /// Poll the same future across ticks. Cancelling and restarting poll on
    /// each tick would abandon a slow CONNECT or a partially flushed packet.
    pub fn run(
        opts: MqttOptions,
        mut step: impl FnMut(&mut Wire, Option<Event>) -> Result<bool>,
    ) -> Result<()> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| "MQTT runtime unavailable")?;
        let (client, mut io) = AsyncClient::new(opts, CAPACITY);
        let mut wire = Self {
            client,
            pending: VecDeque::new(),
            rejected: Vec::new(),
            phase: Phase::Connecting,
            birth: None,
            progress: Instant::now(),
        };
        let result = runtime.block_on(async {
            loop {
                let mut poll = std::pin::pin!(io.poll());
                loop {
                    let event = match tokio::time::timeout(TICK, &mut poll).await {
                        Err(_) => None,
                        Ok(Ok(e)) => Some(e),
                        Ok(Err(ConnectionError::ConnectionRefused(
                            ConnectReturnCode::BadUserNamePassword
                            | ConnectReturnCode::NotAuthorized,
                        ))) => return Err(LOGIN_REFUSED),
                        Ok(Err(ConnectionError::ConnectionRefused(code))) => {
                            return Err(match code {
                                ConnectReturnCode::BadClientId => "MQTT client ID refused",
                                ConnectReturnCode::ServiceUnavailable => "MQTT broker unavailable",
                                _ => "MQTT protocol error",
                            });
                        }
                        Ok(Err(ConnectionError::Tls(_))) => {
                            return Err("MQTT TLS handshake failed");
                        }
                        Ok(Err(
                            ConnectionError::NetworkTimeout | ConnectionError::FlushTimeout,
                        )) => return Err("MQTT connection timeout"),
                        Ok(Err(ConnectionError::NotConnAck(_) | ConnectionError::MqttState(_))) => {
                            return Err("MQTT protocol error");
                        }
                        Ok(Err(_)) => return Err("MQTT connection lost"),
                    };
                    let finished = event.is_some();
                    if step(&mut wire, event)? {
                        return Ok(());
                    }
                    if matches!(wire.phase, Phase::Connecting)
                        && wire.progress.elapsed() >= Duration::from_secs(5)
                    {
                        return Err("MQTT connection timeout");
                    }
                    if (matches!(wire.phase, Phase::Subscribing { .. }) || !wire.pending.is_empty())
                        && wire.progress.elapsed() > Duration::from_secs(15)
                    {
                        return Err("MQTT acknowledgment timeout");
                    }
                    if finished {
                        break;
                    }
                }
            }
        });
        // Do not wait for a system DNS lookup on shutdown.
        runtime.shutdown_background();
        result
    }
    pub fn check_subscription(&self, ack: &rumqttc::SubAck, discovery: bool) -> Result<()> {
        let Phase::Subscribing { id } = self.phase else {
            return Err("unexpected MQTT SUBACK");
        };
        if id != Some(ack.pkid) || ack.return_codes.len() != 2 + usize::from(discovery) {
            return Err("MQTT protocol error");
        }
        if ack.return_codes.contains(&SubscribeReasonCode::Failure) {
            return Err("MQTT subscription refused");
        }
        if !ack
            .return_codes
            .iter()
            .all(|code| matches!(code, SubscribeReasonCode::Success(Q1)))
        {
            return Err("MQTT protocol error");
        }
        Ok(())
    }
    pub fn subscribe(&self, t: &Topics, discovery: bool) -> Result<()> {
        let mut filters = vec![&t.command, &t.profile_set];
        if discovery {
            filters.push(&t.birth)
        }
        self.client
            .try_subscribe_many(
                filters
                    .into_iter()
                    .map(|s| SubscribeFilter::new(s.clone(), Q1)),
            )
            .map_err(|_| FULL)
    }
    pub fn publish(
        &mut self,
        topic: &str,
        data: impl Into<Vec<u8>>,
        retain: bool,
        ack: Ack,
    ) -> Result<()> {
        self.client
            .try_publish(topic, Q1, retain, data)
            .map_err(|_| FULL)?;
        if self.pending.is_empty() {
            self.progress = Instant::now()
        }
        self.pending.push_back(ack);
        Ok(())
    }
    pub fn json(
        &mut self,
        topic: &str,
        value: &impl serde::Serialize,
        retain: bool,
        ack: Ack,
    ) -> Result<()> {
        self.publish(
            topic,
            serde_json::to_vec(value).map_err(|_| "MQTT serialization failed")?,
            retain,
            ack,
        )
    }
    // Count queued and in-flight publications together. A batch starting
    // below 48 ends at most at 47 + 4 (birth: two discovery, state, diagnostics).
    // Status adds at most three. At 48 defer refreshes and shed optional replies.
    // Allow four more for dispatch and completion (state twice, result, diagnostics),
    // one expired waiter, one cancellation and offline: at most 58. A second
    // transition needs the first result PUBACK, which drains its entire prefix.
    // The eight held startup rejections flush before accepting live traffic.
    pub fn under_pressure(&self) -> bool {
        self.pending.len() >= CAPACITY - 16
    }
    pub fn hold_rejection(&mut self, result: crate::CommandResult) {
        if self.rejected.len() < 8 {
            self.rejected.push(result);
        }
    }
    pub fn flush_rejections(&mut self, topic: &str) -> Result<()> {
        for result in std::mem::take(&mut self.rejected) {
            self.json(topic, &result, false, Ack::Normal)?;
        }
        Ok(())
    }
    pub fn idle(&self) -> bool {
        self.pending.is_empty()
    }
    pub fn ack(&mut self) -> Result<Ack> {
        self.progress = Instant::now();
        self.pending
            .pop_front()
            .ok_or("unexpected MQTT acknowledgment")
    }
    pub fn disconnect(&self) -> Result<()> {
        self.client.try_disconnect().map_err(|_| FULL)
    }
}

#[derive(Default)]
pub(crate) struct Backoff {
    failures: u32,
}
impl Backoff {
    pub fn delay(&mut self, connected: Option<Duration>, now: Duration, jitter: f64) -> Duration {
        if connected.is_some_and(|start| now.saturating_sub(start) >= Duration::from_secs(60)) {
            self.failures = 0
        }
        let seconds = (1u64 << self.failures).min(60);
        self.failures = (self.failures + 1).min(6);
        Duration::from_secs(seconds).mul_f64(0.5 + 0.5 * jitter)
    }
}
#[test]
fn reconnect_uses_elapsed_time_and_capped_jitter() {
    let mut b = Backoff::default();
    let s = Duration::from_secs;
    for n in [1, 2, 4, 8, 16, 32, 60, 60] {
        assert_eq!(b.delay(Some(s(10)), s(69), 1.), s(n));
    }
    assert_eq!(b.delay(None, s(100), 0.), s(30));
    assert_eq!(b.delay(Some(s(10)), s(70), 0.), Duration::from_millis(500));
    assert_eq!(b.delay(None, s(100), 0.5), Duration::from_millis(1500));
}

/// Local control codes. Never expose a packet, an address or a transport error.
pub(crate) fn connection_code(reason: &str) -> &'static str {
    match reason {
        LOGIN_REFUSED => "login_refused",
        "MQTT client ID refused" => "client_id_refused",
        "MQTT broker unavailable" => "broker_unavailable",
        "MQTT TLS handshake failed" => "tls_failed",
        "MQTT subscription refused" => "subscription_refused",
        "MQTT connection timeout" | "MQTT acknowledgment timeout" => "broker_timeout",
        "MQTT connection lost" => "broker_unreachable",
        _ => "broker_protocol",
    }
}

/// One clean connection, without a Will or an agent. The poll loop ticks
/// during DNS and TLS too, and never waits for DNS on runtime shutdown.
pub fn test_broker(m: &MqttSettings, o: ClientOptions) -> Result<()> {
    let end = Instant::now() + Duration::from_secs(15);
    let topics = ClientOptions::validate_settings(m).map_err(|_| "invalid_settings")?;
    let opts = options(m, &topics, &o, true).map_err(|_| "invalid_settings")?;
    let discovery = m.discovery.enabled;
    Wire::run(opts, |w, event| {
        if Instant::now() >= end {
            return Err("MQTT connection timeout");
        }
        match event {
            Some(Event::Incoming(Packet::ConnAck(a)))
                if !a.session_present && matches!(w.phase, Phase::Connecting) =>
            {
                w.subscribe(&topics, discovery)?;
                w.phase = Phase::Subscribing { id: None };
            }
            Some(Event::Outgoing(Outgoing::Subscribe(id))) => {
                w.phase = Phase::Subscribing { id: Some(id) }
            }
            Some(Event::Incoming(Packet::SubAck(a))) => {
                w.check_subscription(&a, discovery)?;
                w.disconnect()?;
                w.phase = Phase::Closing;
            }
            Some(Event::Outgoing(Outgoing::Disconnect)) => return Ok(true),
            None | Some(Event::Incoming(Packet::Publish(_)) | Event::Outgoing(_)) => (),
            _ => return Err("MQTT protocol error"),
        }
        Ok(false)
    })
    .map_err(connection_code)
}

/// Publish only a retained tombstone on an isolated clean connection.
pub fn remove_discovery(m: &MqttSettings, o: ClientOptions) -> Result<()> {
    let end = Instant::now() + Duration::from_secs(15);
    let topics = ClientOptions::validate_settings(m).map_err(|_| "invalid_settings")?;
    let opts = options(m, &topics, &o, true).map_err(|_| "invalid_settings")?;
    let mut sent = None;
    Wire::run(opts, |w, event| {
        if Instant::now() >= end {
            return Err("MQTT connection timeout");
        }
        match event {
            Some(Event::Incoming(Packet::ConnAck(a)))
                if !a.session_present && matches!(w.phase, Phase::Connecting) =>
            {
                w.publish(&topics.discovery, Vec::new(), true, Ack::Discovery)?;
                w.phase = Phase::Draining;
            }
            Some(Event::Outgoing(Outgoing::Publish(id))) if id != 0 && sent.is_none() => {
                sent = Some(id)
            }
            Some(Event::Incoming(Packet::PubAck(a))) if sent == Some(a.pkid) => return Ok(true),
            None => (),
            _ => return Err("MQTT protocol error"),
        }
        Ok(false)
    })
    .map_err(connection_code)
}
