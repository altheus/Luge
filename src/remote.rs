//! The sockets of the phone remote (SiloControl), on a thread of their own. They only move frames and say on the home network
//! that the television is here; `phones.rs` decides everything. Never says what is in a frame.
mod sealed;
pub(crate) use sealed::Pairing;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

const SERVICE: &str = "_silocast-roku._tcp.local";
const META: &str = "_services._dns-sd._udp.local";
const GROUP: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);
const PORTS: std::ops::RangeInclusive<u16> = 52817..=52826;
const LONGEST: usize = 65536;
const MOST: usize = 4;
const HELLO: Duration = Duration::from_secs(5);
const PING: Duration = Duration::from_secs(3);
const AGAIN: Duration = Duration::from_secs(15);

type Tell = Box<dyn Fn(Value) + Send>;
pub struct Remote { tx: Sender<(Value, Option<Pairing>)>, wake: UnixStream }
impl Remote {
    /// `tell` gets `listening`, `failed`, `connected`, `message` and `closed` (`type`), with the connection's `id`.
    pub fn start(tell: Tell) -> std::io::Result<Remote> {
        let (wake, woken) = UnixStream::pair()?;
        woken.set_nonblocking(true)?;
        // Who orders never waits for a phone.
        wake.set_nonblocking(true)?;
        let (tx, rx) = channel();
        std::thread::Builder::new().name("remote".into()).stack_size(256 << 10).spawn(move || run(rx, woken, tell))?;
        Ok(Remote { tx, wake })
    }
    #[cfg(test)]
    pub fn order(&self, order: Value) { self.instruct(order, None) }
    pub fn instruct(&self, order: Value, pairing: Option<Pairing>) {
        let _ = self.tx.send((order, pairing));
        let _ = (&self.wake).write(&[1]);
    }
}

struct Phone { stream: TcpStream, transport: Transport, got: Vec<u8>, features: Vec<String>, said: bool, since: Instant, waits: bool, missed: u8, ping: Instant }
struct Live { listener: TcpListener, generation: u64, pairing: Option<Pairing>, port: u16, /* None: no network yet. */ air: Option<(UdpSocket, Ipv4Addr)>, instance: String, host: String, txt: Vec<String>, hello: Value, phones: BTreeMap<String, Phone>, next: Instant, told: HashMap<IpAddr, Instant> }

enum Transport { Plain, Waiting, Sealed(sealed::Channel) }
impl Phone {
    /// The public handshake is the only write that bypasses the selected
    /// transport. A failed encryption or a partial write ends this connection.
    fn send(&mut self, message: &Value) -> bool {
        match &mut self.transport {
            Transport::Plain => write(&self.stream, message),
            Transport::Waiting => false,
            Transport::Sealed(c) => c.send(message.to_string().as_bytes())
                .is_some_and(|body| body.len() <= LONGEST && write_frame(&self.stream, &body)),
        }
    }
}

fn write(to: &TcpStream, message: &Value) -> bool {
    write_frame(to, message.to_string().as_bytes())
}

fn write_frame(mut to: &TcpStream, data: &[u8]) -> bool {
    let Ok(size) = u32::try_from(data.len()) else { return false };
    to.write_all(&[&size.to_be_bytes()[..], data].concat()).is_ok()
}
/// On the home network, or this machine itself.
fn near(ip: IpAddr) -> bool {
    match ip { IpAddr::V4(ip) => ip.is_private() || ip.is_loopback() || ip.is_link_local(), IpAddr::V6(ip) => ip.to_ipv4_mapped().is_some_and(|ip| near(ip.into())) }
}

fn name(of: &str) -> Vec<u8> { of.split('.').flat_map(|l| [&[l.len() as u8][..], l.as_bytes()].concat()).chain([0]).collect() }
fn record(of: &str, kind: u16, class: u16, ttl: u32, data: &[u8]) -> Vec<u8> {
    [&name(of)[..], &kind.to_be_bytes(), &class.to_be_bytes(), &ttl.to_be_bytes(), &(data.len() as u16).to_be_bytes(), data].concat()
}
fn answer(records: &[Vec<u8>]) -> Vec<u8> { [&[0, 0, 0x84, 0, 0, 0, 0, records.len() as u8, 0, 0, 0, 0][..], &records.concat()].concat() }
fn announcement(instance: &str, host: &str, port: u16, txt: &[String], ip: Ipv4Addr, ttl: u32) -> Vec<u8> {
    let words: Vec<u8> = txt.iter().flat_map(|w| [&[w.len().min(255) as u8][..], &w.as_bytes()[..w.len().min(255)]].concat()).collect();
    let place = [&[0, 0, 0, 0][..], &port.to_be_bytes(), &name(host)].concat();
    answer(&[
        record(SERVICE, 12, 1, ttl, &name(instance)),
        record(instance, 33, 0x8001, ttl, &place),
        record(instance, 16, 0x8001, ttl, &words),
        record(host, 1, 0x8001, ttl, &ip.octets()),
    ])
}

/// The names a packet asks for.
fn questions(p: &[u8]) -> Vec<String> {
    let mut out = vec![];
    let (Some(count), mut at) = (p.get(4..6).map(|c| u16::from_be_bytes([c[0], c[1]])), 12) else { return out };
    for _ in 0..count {
        let mut labels: Vec<String> = vec![];
        loop {
            let Some(&n) = p.get(at) else { return out };
            at += 1;
            if n == 0 { break }
            if n & 0xc0 == 0xc0 { at += 1; break }
            let Some(l) = p.get(at..at + n as usize) else { return out };
            labels.push(String::from_utf8_lossy(l).to_lowercase());
            at += n as usize;
        }
        at += 4;
        out.push(labels.join("."));
    }
    out
}

/// The address the network knows this television by. Nothing is sent.
pub(crate) fn own() -> Option<Ipv4Addr> {
    let probe = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    probe.connect((GROUP, 5353)).ok()?;
    match probe.local_addr().ok()?.ip() { IpAddr::V4(ip) if !ip.is_unspecified() => Some(ip), _ => None }
}
fn air(ip: Ipv4Addr) -> std::io::Result<UdpSocket> {
    // The television has its own listener on this port: both have to allow the other before they bind.
    // SAFETY: a socket made here and owned by `udp` from the next line on; the pointers are to locals.
    let udp = unsafe {
        let fd = libc::socket(libc::AF_INET, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, 0);
        if fd < 0 { return Err(std::io::Error::last_os_error()) }
        let udp = UdpSocket::from_raw_fd(fd);
        let yes: libc::c_int = 1;
        libc::setsockopt(fd, libc::SOL_SOCKET, libc::SO_REUSEADDR, (&yes as *const libc::c_int).cast(), 4);
        let mut a: libc::sockaddr_in = std::mem::zeroed();
        (a.sin_family, a.sin_port) = (libc::AF_INET as _, 5353u16.to_be());
        if libc::bind(fd, (&a as *const libc::sockaddr_in).cast(), std::mem::size_of_val(&a) as _) < 0 { return Err(std::io::Error::last_os_error()) }
        let out = libc::in_addr { s_addr: u32::from_ne_bytes(ip.octets()) };
        libc::setsockopt(fd, libc::IPPROTO_IP, libc::IP_MULTICAST_IF, (&out as *const libc::in_addr).cast(), 4);
        udp
    };
    udp.set_nonblocking(true)?;
    udp.set_multicast_ttl_v4(255)?;
    udp.join_multicast_v4(&GROUP, &ip)?;
    Ok(udp)
}

impl Live {
    fn open(order: &Value, pairing: Option<Pairing>) -> std::io::Result<Live> {
        let txt = txt(&order["txt"]);
        let expects_key = txt.iter().any(|t| t == "sec=sealed");
        if expects_key != pairing.is_some() || pairing.as_ref().is_some_and(|k|
            !txt.contains(&format!("kid={}", k.id())) || txt.iter().any(|t| t == "sec=plain")) {
            return Err(std::io::Error::other("pairing unavailable"))
        }
        let generation = order["generation"].as_u64().unwrap_or_default();
        let listener = PORTS.chain([0]).find_map(|p| TcpListener::bind((Ipv4Addr::UNSPECIFIED, p)).ok()).ok_or_else(|| std::io::Error::other("no free port"))?;
        listener.set_nonblocking(true)?;
        let word = |key: &str| order[key].as_str().unwrap_or("tv").to_string();
        let short: String = word("id").chars().filter(char::is_ascii_alphanumeric).take(12).collect::<String>().to_lowercase();
        Ok(Live { generation, pairing, port: listener.local_addr()?.port(), listener, air: None, instance: format!("{}.{SERVICE}", word("instance").replace('.', " ").chars().take(60).collect::<String>()), host: format!("silo-{short}.local"), txt, hello: order["hello"].clone(), phones: BTreeMap::new(), next: Instant::now(), told: HashMap::new() })
    }
    fn announce(&self, ttl: u32) {
        let Some((_, ip)) = &self.air else { return };
        self.cast(&announcement(&self.instance, &self.host, self.port, &self.txt, *ip, ttl));
    }
    fn cast(&self, packet: &[u8]) { if let Some((udp, _)) = &self.air { let _ = udp.send_to(packet, (GROUP, 5353)); } }
    fn asked(&mut self, now: Instant) {
        let mut p = [0u8; 4096];
        while let Some(Ok((n, from))) = self.air.as_ref().map(|a| a.0.recv_from(&mut p)) {
            for q in questions(&p[..n]) {
                if q == META { self.cast(&answer(&[record(META, 12, 1, 120, &name(SERVICE))])) }
                else if q == SERVICE || q == self.instance.to_lowercase() || q == self.host {
                    // They ask in bursts.
                    if self.told.get(&from.ip()).is_some_and(|t| now - *t < Duration::from_secs(1)) { continue }
                    if self.told.len() > 64 { self.told.clear() }
                    self.told.insert(from.ip(), now);
                    self.announce(120);
                }
            }
        }
    }
    /// With the reason, for one that understands it.
    fn close(&mut self, id: &str, reason: &str, tell: &Tell) {
        let Some(mut p) = self.phones.remove(id) else { return };
        p.send(&if !reason.is_empty() && p.features.iter().any(|f| f == "close_reason") { json!({"type": "close", "v": 2, "close": {"reason": reason}}) } else { json!({"type": "close", "v": 2}) });
        tell(json!({"type": "closed", "id": id}));
    }
    fn drop(&mut self, id: &str, tell: &Tell) { if self.phones.remove(id).is_some() { tell(json!({"type": "closed", "id": id})) } }
    fn come(&mut self, stream: TcpStream, from: SocketAddr, last: &mut u32, tell: &Tell) {
        if !near(from.ip()) || stream.set_nonblocking(false).is_err() { return }
        let _ = stream.set_write_timeout(Some(Duration::from_secs(1)));
        let _ = stream.set_read_timeout(Some(Duration::from_millis(100)));
        let hello = json!({"type": "hello", "v": 2, "hello": self.hello});
        if self.phones.len() >= MOST {
            // One that never said who it is goes first.
            let Some(quiet) = self.phones.iter().find(|p| !p.1.said).map(|p| p.0.clone()) else {
                // Without a completed sealed handshake there is no
                // authenticated channel on which to send the busy message.
                if self.pairing.is_some() { return }
                for m in [hello, json!({"type": "error", "v": 2, "error": {"code": "too_many_controllers", "message": "Too many devices are controlling this TV. Disconnect one and try again."}}), json!({"type": "close", "v": 2, "close": {"reason": "too_many_controllers"}})] { write(&stream, &m); }
                return;
            };
            self.close(&quiet, "too_many_controllers", tell);
        }
        *last += 1;
        let (id, now) = (format!("c{last}"), Instant::now());
        let transport = if self.pairing.is_some() { Transport::Waiting } else {
            if !write(&stream, &hello) { return }
            tell(json!({"type":"connected","id":id,"generation":self.generation}));
            Transport::Plain
        };
        self.phones.insert(id, Phone { stream, transport, got: vec![], features: vec![], said: false, since: now, waits: false, missed: 0, ping: now + PING });
    }
    fn read(&mut self, id: &str, tell: &Tell) {
        let Some(p) = self.phones.get_mut(id) else { return };
        let mut some = [0u8; 8192];
        match p.stream.read(&mut some) {
            Ok(0) => return self.drop(id, tell),
            Ok(n) => p.got.extend(&some[..n]),
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut | std::io::ErrorKind::Interrupted) => return,
            Err(_) => return self.drop(id, tell),
        }
        while let Some(p) = self.phones.get_mut(id) {
            let Some(size) = p.got.get(..4).map(|s| u32::from_be_bytes([s[0], s[1], s[2], s[3]]) as usize) else { return };
            if size == 0 || size > LONGEST || matches!(p.transport, Transport::Waiting) && size > 512 {
                return self.drop(id, tell)
            }
            if p.got.len() < 4 + size { return }
            let frame: Vec<u8> = p.got.drain(..4 + size).skip(4).collect();
            let opened;
            let data: &[u8] = match &mut p.transport {
                Transport::Plain => &frame,
                Transport::Waiting => {
                    let Some((reply, keys)) = self.pairing.as_ref().and_then(|k| k.answer(&frame)) else { return self.drop(id, tell) };
                    if !write(&p.stream, &reply) { return self.drop(id, tell) }
                    p.transport = Transport::Sealed(keys);
                    if !p.send(&json!({"type":"hello","v":2,"hello":self.hello})) { return self.drop(id, tell) }
                    continue
                }
                Transport::Sealed(c) => {
                    let Some(clear) = c.receive(&frame) else { return self.drop(id, tell) };
                    opened = clear;
                    &opened
                }
            };
            let message: Value = serde_json::from_slice(data).unwrap_or(Value::Null);
            if matches!(p.transport, Transport::Sealed(_)) && !p.said {
                if message["type"] != "hello" || message["v"] != 2 || !message["hello"].is_object() { return self.drop(id, tell) }
                tell(json!({"type":"connected","id":id,"generation":self.generation}));
            }
            match message["type"].as_str() {
                None => return self.close(id, "", tell),
                Some("ping") => if !p.send(&json!({"type": "pong", "v": 2})) { return self.drop(id, tell) },
                // Only after a ping, so one that reads nothing can't keep itself alive.
                Some("pong") => if std::mem::take(&mut p.waits) { p.missed = 0 },
                Some("close") => return self.drop(id, tell),
                Some(kind) => {
                    if kind == "hello" && message["hello"].is_object() {
                        p.said = true;
                        if let Some(f) = message["hello"]["features"].as_array() { p.features = f.iter().filter_map(|f| f.as_str().map(String::from)).collect() }
                    }
                    tell(json!({"type": "message", "id": id, "message": message}));
                }
            }
        }
    }
    fn beat(&mut self, now: Instant, tell: &Tell) {
        if now >= self.next {
            self.next = now + AGAIN;
            // The network came, or gave another address.
            let ip = own();
            if ip != self.air.as_ref().map(|a| a.1) { self.air = ip.and_then(|ip| Some((air(ip).ok()?, ip))) }
            self.announce(120);
        }
        for id in self.phones.keys().cloned().collect::<Vec<_>>() {
            let p = self.phones.get_mut(&id).unwrap();
            if !p.said { if now - p.since >= HELLO { self.close(&id, "timeout", tell) } continue }
            if now < p.ping { continue }
            p.ping = now + PING;
            if p.waits { p.missed += 1 }
            if p.missed > 3 { self.drop(&id, tell); continue }
            p.waits = true;
            if !p.send(&json!({"type": "ping", "v": 2})) { self.drop(&id, tell) }
        }
    }
    fn stop(mut self, tell: &Tell) {
        for id in self.phones.keys().cloned().collect::<Vec<_>>() { self.close(&id, "tv_disconnected", tell) }
        self.announce(0);
    }
}
fn txt(of: &Value) -> Vec<String> { of.as_array().into_iter().flatten().filter_map(|w| w.as_str().map(String::from)).collect() }

fn run(orders: Receiver<(Value, Option<Pairing>)>, mut woken: UnixStream, tell: Tell) {
    let (mut live, mut last): (Option<Live>, u32) = (None, 0);
    loop {
        let mut fds = vec![woken.as_raw_fd()];
        let mut ids = vec![];
        if let Some(l) = &live { fds.extend([l.listener.as_raw_fd(), l.air.as_ref().map_or(-1, |a| a.0.as_raw_fd())]); for (id, p) in &l.phones { fds.push(p.stream.as_raw_fd()); ids.push(id.clone()) } }
        let mut asks: Vec<libc::pollfd> = fds.iter().map(|&fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 }).collect();
        // Without anyone to answer it sleeps until it is told something, or has to say again that it is here.
        let wait = match &live { None => -1, Some(l) => (l.next.saturating_duration_since(Instant::now()).as_millis() as i32 + 1).min(if l.phones.is_empty() { 15000 } else { 500 }) };
        // SAFETY: `asks` lives through the call and its length is what is said.
        unsafe { libc::poll(asks.as_mut_ptr(), asks.len() as _, wait) };
        let ready = |n: usize| asks.get(n).is_some_and(|a| a.revents != 0);
        let now = Instant::now();
        if let Some(l) = &mut live {
            for (n, id) in ids.iter().enumerate() { if ready(3 + n) { l.read(id, &tell) } }
            if ready(1) { while let Ok((stream, from)) = l.listener.accept() { l.come(stream, from, &mut last, &tell) } }
            if ready(2) { l.asked(now) }
            l.beat(now, &tell);
        }
        if !ready(0) { continue }
        let mut some = [0u8; 64];
        if matches!(woken.read(&mut some), Ok(0)) { if let Some(l) = live { l.stop(&tell) } return }
        for (order, pairing) in orders.try_iter() {
            let id = order["id"].as_str().unwrap_or("");
            match (order["do"].as_str(), &mut live) {
                (Some("start"), _) => {
                    if let Some(l) = live.take() { l.stop(&tell) }
                    match Live::open(&order, pairing) {
                        Ok(l) => { tell(json!({"type": "listening", "port": l.port, "generation": l.generation})); live = Some(l) }
                        Err(e) => tell(json!({"type": "failed", "message": e.to_string()})),
                    }
                }
                (Some("stop"), _) => if let Some(l) = live.take() { l.stop(&tell) },
                (Some("update"), Some(l)) => {
                    if order["hello"].is_object() { l.hello = order["hello"].clone() }
                    if order["txt"].is_array() { l.txt = txt(&order["txt"]); l.announce(120) }
                }
                (Some("send"), Some(l)) => if l.phones.get_mut(id).is_some_and(|p| !p.send(&order["message"])) { l.drop(id, &tell) },
                (Some("close"), Some(l)) => l.close(&id.to_string(), order["reason"].as_str().unwrap_or(""), &tell),
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn read(s: &mut TcpStream) -> Value { let mut n = [0; 4]; s.read_exact(&mut n).unwrap(); let mut b = vec![0; u32::from_be_bytes(n) as usize]; s.read_exact(&mut b).unwrap(); serde_json::from_slice(&b).unwrap() }
    #[test]
    fn a_phone_finds_the_television_and_both_hear_each_other() {
        let (tx, rx) = channel();
        let r = Remote::start(Box::new(move |v| { let _ = tx.send(v); })).unwrap();
        r.order(json!({"do": "start", "id": "abc-1", "instance": "Luge-abc1", "txt": ["v=2", "name=TV"], "hello": {"deviceName": "TV"}}));
        let next = || rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let port = next()["port"].as_u64().unwrap() as u16;
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        assert_eq!(read(&mut s)["hello"]["deviceName"], "TV");
        let id = next()["id"].as_str().unwrap().to_string();
        write(&s, &json!({"type": "hello", "hello": {"features": ["close_reason"]}}));
        assert_eq!(next()["message"]["type"], "hello");
        r.order(json!({"do": "send", "id": id, "message": {"type": "state"}}));
        assert_eq!(read(&mut s)["type"], "state");
        r.order(json!({"do": "stop"}));
        assert_eq!(read(&mut s)["close"]["reason"], "tv_disconnected");
        assert_eq!(next()["type"], "closed");
    }
    #[test]
    fn one_that_reads_nothing_is_dropped_and_holds_nobody_up() {
        let (tx, rx) = channel();
        let r = Remote::start(Box::new(move |v| { let _ = tx.send(v); })).unwrap();
        r.order(json!({"do": "start", "id": "abc-2", "instance": "Luge-abc2", "txt": [], "hello": {}}));
        let next = || rx.recv_timeout(Duration::from_secs(10)).unwrap();
        let port = next()["port"].as_u64().unwrap() as u16;
        let _deaf = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let deaf = next()["id"].as_str().unwrap().to_string();
        let mut good = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let id = next()["id"].as_str().unwrap().to_string();
        read(&mut good);
        let (began, much) = (Instant::now(), "x".repeat(1 << 20));
        for _ in 0..30 { r.order(json!({"do": "send", "id": deaf, "message": {"type": "state", "much": much}})) }
        r.order(json!({"do": "send", "id": id, "message": {"type": "state"}}));
        assert!(began.elapsed() < Duration::from_secs(1));
        assert_eq!(read(&mut good)["type"], "state");
        assert!(began.elapsed() < Duration::from_secs(4));
        assert_eq!(next(), json!({"type": "closed", "id": deaf}));
    }
    #[test]
    fn a_sealed_listener_sends_no_plain_greeting_and_never_admits_an_unauthenticated_phone() {
        let (tx, rx) = channel();
        let r = Remote::start(Box::new(move |v| { let _ = tx.send(v); })).unwrap();
        let next = || rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let key = Pairing::generate().unwrap();
        let offer = json!({"do":"start","id":"tv","generation":9,"txt":["sec=sealed",format!("kid={}",key.id())],"hello":{"deviceName":"TV"}});
        r.instruct(offer.clone(),None);
        assert_eq!(next()["type"],"failed");
        r.instruct(offer,Some(key));
        let port = next()["port"].as_u64().unwrap() as u16;
        for data in [json!({"type":"hello","v":2}),json!({"type":"sealed_hello","v":1,"keyId":"unknown"})] {
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            assert!(write(&s, &data));
            assert_eq!(s.read(&mut [0;1]).unwrap(),0);
            assert_eq!(next()["type"],"closed");
        }
        r.order(json!({"do":"stop"}));
    }
    #[test]
    fn only_the_home_network_comes_in() {
        for ip in ["192.168.1.9", "10.0.0.4", "172.31.0.2", "169.254.7.7", "127.0.0.1", "::ffff:192.168.1.9"] { assert!(near(ip.parse().unwrap()), "{ip}") }
        for ip in ["8.8.8.8", "172.32.0.1", "100.64.0.1", "::ffff:8.8.8.8", "2001:db8::1", "::1"] { assert!(!near(ip.parse().unwrap()), "{ip}") }
    }
    #[test]
    fn advertised_address_and_port_follow_the_chosen_interface_even_on_withdrawal() {
        for (ip,ttl) in [(Ipv4Addr::new(192,168,1,7),120),(Ipv4Addr::new(10,0,0,9),0)] {
            let packet = announcement("unit.local","screen.local",4567,&["v=1".into()],ip,ttl);
            assert_eq!(&packet[6..8], &[0,4]);
            let host = name("screen.local");
            let place = [&[0,0,0,0,0x11,0xd7][..],host.as_slice()].concat();
            let srv = record("unit.local",33,0x8001,ttl,&place);
            assert!(packet.windows(srv.len()).any(|window| window == srv.as_slice()));
            assert!(packet.ends_with(&record("screen.local",1,0x8001,ttl,&ip.octets())));
        }
    }
    #[test]
    fn a_question_is_read_and_nonsense_is_not() {
        let q = [&[0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0][..], &name(SERVICE), &[0, 12, 0, 1]].concat();
        assert_eq!(questions(&q), [SERVICE]);
        assert!(questions(&q[..20]).is_empty() && questions(&[1, 2]).is_empty());
    }
}
