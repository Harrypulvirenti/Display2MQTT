//! Synchronous MQTT 3.1.1 subset. The test drives each connection so it can
//! withhold individual acknowledgments without racing a background server.
use super::{BASE, WAIT, accept};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet, VecDeque},
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    rc::Rc,
};

#[derive(Clone)]
pub struct Publish {
    pub topic: String,
    pub payload: Vec<u8>,
    pub pkid: u16,
    pub retain: bool,
    pub dup: bool,
}
impl Publish {
    pub fn new(topic: impl Into<String>, payload: impl Into<Vec<u8>>) -> Self {
        Self {
            topic: topic.into(),
            payload: payload.into(),
            pkid: 0,
            retain: false,
            dup: false,
        }
    }
}
pub enum Packet {
    Connect(String, Option<Publish>),
    Subscribe(u16, Vec<String>),
    Publish(Publish),
    PubAck(u16),
    PingReq,
    Disconnect,
}
fn frame(io: &mut impl Write, header: u8, body: &[u8]) {
    let mut bytes = vec![header];
    let mut len = body.len();
    loop {
        let digit = (len & 127) as u8;
        len >>= 7;
        bytes.push(if len == 0 { digit } else { digit | 128 });
        if len == 0 {
            break;
        }
    }
    bytes.extend_from_slice(body);
    io.write_all(&bytes).unwrap();
    io.flush().unwrap();
}
fn read_frame(io: &mut impl Read) -> Option<(u8, Vec<u8>)> {
    let mut b = [0];
    if io.read(&mut b).unwrap() == 0 {
        return None;
    }
    let header = b[0];
    let mut n = 0;
    for shift in [0, 7, 14, 21] {
        io.read_exact(&mut b).unwrap();
        n |= usize::from(b[0] & 127) << shift;
        if b[0] & 128 == 0 {
            assert!(n <= 1024 * 1024 && (shift == 0 || b[0] != 0));
            let mut body = vec![0; n];
            io.read_exact(&mut body).unwrap();
            return Some((header, body));
        }
    }
    panic!("invalid MQTT remaining length")
}
fn word(data: &mut &[u8]) -> u16 {
    let (a, b) = data.split_at(2);
    *data = b;
    u16::from_be_bytes([a[0], a[1]])
}
fn field<'a>(data: &mut &'a [u8]) -> &'a [u8] {
    let n = word(data) as usize;
    let (a, b) = data.split_at(n);
    *data = b;
    a
}
fn text(data: &mut &[u8]) -> String {
    let s = std::str::from_utf8(field(data)).unwrap();
    assert!(!s.is_empty() && !s.contains(['\0', '#', '+']));
    s.to_owned()
}
fn put(data: &mut Vec<u8>, s: &str) {
    data.extend_from_slice(&u16::try_from(s.len()).unwrap().to_be_bytes());
    data.extend_from_slice(s.as_bytes());
}
fn encode(io: &mut impl Write, p: &Publish) {
    let mut data = vec![];
    put(&mut data, &p.topic);
    data.extend_from_slice(&p.pkid.to_be_bytes());
    data.extend_from_slice(&p.payload);
    frame(
        io,
        0x32 | u8::from(p.retain) | (u8::from(p.dup) << 3),
        &data,
    );
}
fn decode(header: u8, mut data: &[u8]) -> Publish {
    assert_eq!(header & 0xf6, 0x32, "only QoS 1 PUBLISH supported");
    let topic = text(&mut data);
    let pkid = word(&mut data);
    assert_ne!(pkid, 0);
    Publish {
        topic,
        pkid,
        payload: data.to_vec(),
        retain: header & 1 != 0,
        dup: header & 8 != 0,
    }
}
fn parse(h: u8, mut data: &[u8]) -> Packet {
    let packet = match h {
        0x10 => {
            assert_eq!(field(&mut data), b"MQTT");
            assert_eq!(data[0], 4);
            let flags = data[1];
            assert_eq!(flags & 3, 2, "clean sessions only");
            assert!(flags & 0x40 == 0 || flags & 0x80 != 0);
            data = &data[2..];
            assert_eq!(word(&mut data), 30);
            let name = text(&mut data);
            let will = match flags & 0x3c {
                0 => None,
                0x2c => {
                    let mut p = Publish::new(text(&mut data), field(&mut data));
                    p.retain = true;
                    Some(p)
                }
                _ => panic!("expected retained QoS 1 Will"),
            };
            if flags & 0x80 != 0 {
                field(&mut data);
            }
            if flags & 0x40 != 0 {
                field(&mut data);
            }
            Packet::Connect(name, will)
        }
        0x82 => {
            let id = word(&mut data);
            let mut filters = vec![];
            while !data.is_empty() {
                filters.push(text(&mut data));
                assert_eq!(data[0], 1);
                data = &data[1..];
            }
            assert!(!filters.is_empty());
            Packet::Subscribe(id, filters)
        }
        0x40 => Packet::PubAck(word(&mut data)),
        0xc0 => Packet::PingReq,
        0xe0 => Packet::Disconnect,
        _ if h >> 4 == 3 => return Packet::Publish(decode(h, data)),
        _ => panic!("unsupported MQTT packet or flags"),
    };
    assert!(data.is_empty(), "trailing packet bytes");
    packet
}

#[derive(Default)]
struct Session {
    filters: BTreeSet<String>,
    out: VecDeque<Publish>,
}
#[derive(Default)]
struct Routes {
    clients: BTreeMap<String, Session>,
    retained: BTreeMap<String, Publish>,
}
impl Routes {
    fn route(&mut self, mut p: Publish) {
        if p.retain {
            if p.payload.is_empty() {
                self.retained.remove(&p.topic);
            } else {
                self.retained.insert(p.topic.clone(), p.clone());
            }
        }
        p.retain = false;
        for session in self.clients.values_mut() {
            if session.filters.contains(&p.topic) {
                assert!(session.out.len() < 256);
                session.out.push_back(p.clone());
            }
        }
    }
}
#[derive(Default, Clone)]
pub struct Hub(Rc<RefCell<Routes>>);
pub struct Broker<S> {
    pub io: S,
    pub hub: Hub,
    name: Option<String>,
    will: Option<Publish>,
    // SUBSCRIBE and PUBLISH share one identifier space per direction.
    incoming: BTreeMap<u16, u8>,
    outgoing: BTreeSet<u16>,
    pub id: u16,
}
impl<S> Broker<S> {
    fn close(&mut self) {
        if let Some(name) = self.name.take() {
            let mut routes = self.hub.0.borrow_mut();
            routes.clients.remove(&name);
            if let Some(will) = self.will.take() {
                routes.route(will)
            }
        }
    }
}
impl<S> Drop for Broker<S> {
    fn drop(&mut self) {
        self.close()
    }
}
impl<S: Read + Write> Broker<S> {
    pub fn new(io: S) -> Self {
        Self::with_hub(io, Hub::default())
    }
    pub fn with_hub(io: S, hub: Hub) -> Self {
        Self {
            io,
            hub,
            name: None,
            will: None,
            incoming: BTreeMap::new(),
            outgoing: BTreeSet::new(),
            id: 0,
        }
    }
    pub fn read(&mut self) -> Option<Packet> {
        let Some((h, body)) = read_frame(&mut self.io) else {
            self.close();
            return None;
        };
        let packet = parse(h, &body);
        if let Packet::Connect(name, will) = &packet {
            assert!(self.name.is_none());
            assert!(
                self.hub
                    .0
                    .borrow_mut()
                    .clients
                    .insert(name.clone(), Session::default())
                    .is_none()
            );
            self.name = Some(name.clone());
            self.will = will.clone();
            return Some(packet);
        }
        let name = self.name.as_ref().expect("CONNECT required");
        let mut reserve = |id, kind| {
            assert_ne!(id, 0);
            assert!(
                self.incoming.insert(id, kind).is_none(),
                "packet identifier already in use"
            );
        };
        match &packet {
            Packet::Subscribe(id, filters) => {
                reserve(*id, 0x82);
                let mut routes = self.hub.0.borrow_mut();
                for topic in filters {
                    let retained = routes.retained.get(topic).cloned();
                    let session = routes.clients.get_mut(name).unwrap();
                    session.filters.insert(topic.clone());
                    if let Some(p) = retained {
                        session.out.push_back(p)
                    }
                }
            }
            Packet::Publish(p) => {
                reserve(p.pkid, 0x32);
                self.hub.0.borrow_mut().route(p.clone());
            }
            Packet::PubAck(id) => assert!(self.outgoing.remove(id), "unknown PUBACK"),
            Packet::Disconnect => {
                self.will = None;
                self.close()
            }
            _ => (),
        }
        Some(packet)
    }
    pub fn recv(&mut self) -> Packet {
        self.read().expect("unexpected EOF")
    }
    pub fn connect(&mut self, code: u8) {
        let Packet::Connect(name, Some(w)) = self.recv() else {
            panic!()
        };
        assert_eq!(name, "display2mqtt-gaming-pc");
        assert_eq!(w.topic, format!("{BASE}availability"));
        assert_eq!(w.payload, b"offline");
        frame(&mut self.io, 0x20, &[0, code]);
        if code != 0 {
            self.will = None;
            self.close()
        }
    }
    pub fn ack(&mut self, id: u16) {
        assert_eq!(self.incoming.remove(&id), Some(0x32));
        frame(&mut self.io, 0x40, &id.to_be_bytes());
    }
    pub fn suback(&mut self, id: u16, count: usize) {
        assert_eq!(self.incoming.remove(&id), Some(0x82));
        let mut body = id.to_be_bytes().to_vec();
        body.resize(2 + count, 1);
        frame(&mut self.io, 0x90, &body);
        self.flush();
    }
    pub fn pong(&mut self) {
        frame(&mut self.io, 0xd0, &[])
    }
    pub fn duplicate(&mut self, mut p: Publish) {
        p.dup = true;
        self.outgoing.insert(p.pkid);
        encode(&mut self.io, &p);
    }
    pub fn flush(&mut self) {
        let mut routes = self.hub.0.borrow_mut();
        let session = routes.clients.get_mut(self.name.as_ref().unwrap()).unwrap();
        while let Some(mut p) = session.out.pop_front() {
            self.id += 1;
            p.pkid = self.id;
            assert!(self.outgoing.insert(p.pkid));
            encode(&mut self.io, &p);
        }
    }
    pub fn publish(&mut self, topic: &str, payload: &str, retained_delivery: bool) {
        let mut p = Publish::new(topic, payload);
        if retained_delivery {
            p.retain = true;
            let mut hub = self.hub.0.borrow_mut();
            let session = hub.clients.get_mut(self.name.as_ref().unwrap()).unwrap();
            assert!(session.filters.contains(topic));
            session.out.push_back(p);
        } else {
            self.hub.0.borrow_mut().route(p)
        }
        self.flush();
    }
}

// A second TCP session. Keep its deliveries on the wire, including Will and
// retained replay. The test controls when the server drains its route queue.
pub struct Peer {
    pub server: Broker<TcpStream>,
    socket: TcpStream,
}
impl Peer {
    pub fn new(l: &TcpListener, hub: Hub, name: &str) -> Self {
        let mut socket = TcpStream::connect(l.local_addr().unwrap()).unwrap();
        socket.set_read_timeout(Some(WAIT)).unwrap();
        let mut server = Broker::with_hub(accept(l), hub);
        let mut connect = b"\0\x04MQTT\x04\x02\0\x1e".to_vec();
        put(&mut connect, name);
        frame(&mut socket, 0x10, &connect);
        assert!(matches!(server.recv(), Packet::Connect(..)));
        frame(&mut server.io, 0x20, &[0, 0]);
        assert_eq!(read_frame(&mut socket).unwrap(), (0x20, vec![0, 0]));
        Self { server, socket }
    }
    pub fn publish(&mut self, topic: &str, payload: &str, retain: bool) {
        let mut p = Publish::new(topic, payload);
        p.pkid = 1;
        p.retain = retain;
        encode(&mut self.socket, &p);
        assert!(matches!(self.server.recv(), Packet::Publish(_)));
        self.server.ack(1);
        assert_eq!(read_frame(&mut self.socket).unwrap(), (0x40, vec![0, 1]));
    }
    pub fn subscribe(&mut self, topic: &str) {
        let mut body = vec![0, 1];
        put(&mut body, topic);
        body.push(1);
        frame(&mut self.socket, 0x82, &body);
        assert!(matches!(self.server.recv(), Packet::Subscribe(..)));
        self.server.suback(1, 1);
        assert_eq!(read_frame(&mut self.socket).unwrap(), (0x90, vec![0, 1, 1]));
    }
    pub fn delivery(&mut self) -> Publish {
        self.server.flush();
        let (h, data) = read_frame(&mut self.socket).unwrap();
        let p = decode(h, &data);
        frame(&mut self.socket, 0x40, &p.pkid.to_be_bytes());
        assert!(matches!(self.server.recv(), Packet::PubAck(_)));
        p
    }
}
