//! The loopback server between the web app and the player. See `SPOOL.md`, "The messages".
//!
//! The player keeps the [`Server`] and hands a [`ServerPeer`] to whatever plays. Requests are
//! handled on their own short-lived threads, one request per connection, so a stuck client or a
//! fault in here costs a thread and never the player. The locks are held only to move messages in
//! or out, never during a read, a write or JSON.
//!
//! Nothing here prints. The optional log function gets fixed texts and numbers only.

use crate::{Command, Event, Events, Numbered, Peer, Secret, PORT, VERSION};
use std::collections::{BTreeMap, VecDeque};
use std::io::{self, ErrorKind, Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::os::fd::OwnedFd;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

/// Commands the player has not taken yet. One more is answered with 503.
pub const MAX_COMMANDS: usize = 32;
/// Events the web app has not collected yet. See [`Peer::emit`] on [`ServerPeer`].
pub const MAX_EVENTS: usize = 256;
pub const MAX_HEAD: usize = 8 * 1024;
pub const MAX_BODY: usize = 1024 * 1024;
pub const MAX_WAIT: Duration = Duration::from_millis(25_000);
/// One more connection is answered with 503.
pub const MAX_CONNECTIONS: usize = 16;
/// Waiting polls, fewer than the connections so that a command always gets through.
pub const MAX_POLLS: usize = 8;

const HEAD_TIME: Duration = Duration::from_secs(5);
/// Head and body together.
const REQUEST_TIME: Duration = Duration::from_secs(10);
const WRITE_TIME: Duration = Duration::from_secs(5);
/// How long an answered client gets to close its side.
const LINGER: Duration = Duration::from_millis(500);
/// How often a waiting poll looks whether its client is still there.
const LOOK: Duration = Duration::from_secs(1);
/// Enough for JSON at serde_json's depth limit. Only touched pages cost memory.
const STACK: usize = 512 * 1024;

pub type Log = Box<dyn Fn(&str) + Send + Sync>;

#[derive(Default)]
struct State {
    commands: VecDeque<Command>,
    events: VecDeque<Numbered>,
    /// The newest event's number.
    last: u64,
    /// Everything up to this number has reached the web app.
    collected: u64,
    closing: bool,
    polls: usize,
    connections: BTreeMap<u64, Arc<TcpStream>>,
    accepting: bool,
    stop: bool,
}

struct Shared {
    nonce: Secret,
    version: String,
    log: Option<Log>,
    state: Mutex<State>,
    /// Any change someone may be waiting for.
    changed: Condvar,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wait<'a>(&self, state: MutexGuard<'a, State>, time: Duration) -> MutexGuard<'a, State> {
        self.changed.wait_timeout(state, time).unwrap_or_else(PoisonError::into_inner).0
    }

    /// Waits until `done`, at most `time`. Says whether it was done.
    fn wait_until(&self, time: Duration, done: impl Fn(&State) -> bool) -> bool {
        let until = Instant::now() + time;
        let mut state = self.state();
        loop {
            if done(&state) {
                return true;
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            state = self.wait(state, left);
        }
    }

    fn log(&self, text: &str) {
        if let Some(log) = &self.log {
            let _ = catch_unwind(AssertUnwindSafe(|| log(text)));
        }
    }
}

/// Listens from [`Server::start`] until it is dropped.
pub struct Server {
    shared: Arc<Shared>,
    port: u16,
    /// A second handle to the listening socket, to end its `accept`.
    listener: TcpStream,
}

impl Server {
    /// On the agreed port, without a log.
    pub fn start(nonce: Secret, player_version: &str) -> io::Result<Server> {
        Server::start_on(PORT, nonce, player_version, None)
    }

    /// On another port, 0 for any free one.
    pub fn start_on(port: u16, nonce: Secret, player_version: &str, log: Option<Log>) -> io::Result<Server> {
        if nonce.0.len() < 32 || !nonce.0.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(io::Error::new(ErrorKind::InvalidInput, "the nonce is not 32 or more hex digits"));
        }
        // The standard library sets SO_REUSEADDR, so the port is free again right after a stop.
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))?;
        let port = listener.local_addr()?.port();
        let second = TcpStream::from(OwnedFd::from(listener.try_clone()?));
        let shared = Arc::new(Shared {
            nonce,
            version: player_version.to_owned(),
            log,
            state: Mutex::new(State { accepting: true, ..State::default() }),
            changed: Condvar::new(),
        });
        let for_thread = shared.clone();
        thread::Builder::new().name("spool-accept".into()).stack_size(STACK).spawn(move || {
            accept(&for_thread, listener);
            for_thread.state().accepting = false;
            for_thread.changed.notify_all();
        })?;
        Ok(Server { shared, port, listener: second })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// The player's end. It may outlive the server: then nobody hears it.
    pub fn peer(&self) -> ServerPeer {
        ServerPeer { shared: self.shared.clone() }
    }

    /// Call it after emitting [`Event::Closing`] and before the player exits. Waits until the web
    /// app has every event, at most `time`, and says whether it does. Two seconds is plenty when
    /// the web app is polling.
    pub fn finish(&self, time: Duration) -> bool {
        self.shared.wait_until(time, |s| s.collected >= s.last)
    }
}

impl Drop for Server {
    /// Milliseconds as a rule, 1.3 seconds at most.
    fn drop(&mut self) {
        self.shared.state().stop = true;
        self.shared.changed.notify_all();
        // Linux ends a waiting accept on this. Others refuse it and need a visitor instead.
        if self.listener.shutdown(Shutdown::Both).is_err() {
            let _ = TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, self.port).into(), LINGER);
        }
        let ended = |s: &State| !s.accepting && s.connections.is_empty();
        if !self.shared.wait_until(Duration::from_millis(300), ended) {
            for stream in self.shared.state().connections.values() {
                let _ = stream.shutdown(Shutdown::Both);
            }
            self.shared.wait_until(Duration::from_secs(1), ended);
        }
    }
}

/// The player's end of a [`Server`]. Neither call waits.
#[derive(Clone)]
pub struct ServerPeer {
    shared: Arc<Shared>,
}

impl Peer for ServerPeer {
    fn next_command(&mut self) -> Option<Command> {
        self.shared.state().commands.pop_front()
    }

    /// With more than [`MAX_EVENTS`] uncollected, the oldest `Progress` goes, or else the oldest
    /// `Started` or `Tracks`. The others are never dropped, not even when only they are left. A
    /// dropped event leaves a gap in the numbers.
    fn emit(&mut self, event: Event) {
        let mut state = self.shared.state();
        state.closing |= matches!(event, Event::Closing { .. });
        state.last += 1;
        let seq = state.last;
        state.events.push_back(Numbered { seq, event });
        if state.events.len() > MAX_EVENTS {
            let progress = state.events.iter().position(|n| matches!(n.event, Event::Progress { .. }));
            let other = || state.events.iter().position(|n| matches!(n.event, Event::Started { .. } | Event::Tracks { .. }));
            if let Some(at) = progress.or_else(other) {
                state.events.remove(at);
            }
        }
        drop(state);
        self.shared.changed.notify_all();
    }
}

fn accept(shared: &Arc<Shared>, listener: TcpListener) {
    let mut id = 0;
    loop {
        let accepted = listener.accept();
        if shared.state().stop {
            return;
        }
        let Ok((stream, _)) = accepted else {
            // Out of file handles, or a client that left already.
            thread::sleep(Duration::from_millis(50));
            continue;
        };
        let stream = Arc::new(stream);
        id += 1;
        {
            let mut state = shared.state();
            if state.connections.len() >= MAX_CONNECTIONS {
                drop(state);
                // Fits the empty send buffer, so it can't hold up the others.
                let _ = send(&stream, &Answer::empty(503), None, Duration::from_millis(50));
                continue;
            }
            state.connections.insert(id, stream.clone());
        }
        let connection = Connection { shared: shared.clone(), id, stream };
        // When no thread can be made, the closure is dropped and the connection with it.
        let _ = thread::Builder::new().name("spool-http".into()).stack_size(STACK).spawn(move || connection.run());
    }
}

struct Connection {
    shared: Arc<Shared>,
    id: u64,
    stream: Arc<TcpStream>,
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.shared.state().connections.remove(&self.id);
        self.shared.changed.notify_all();
    }
}

struct Answer {
    status: u16,
    body: Vec<u8>,
    /// The newest event in the body, 0 for none.
    newest: u64,
    preflight: Option<Preflight>,
}

struct Preflight {
    private_network: bool,
}

impl Answer {
    fn empty(status: u16) -> Answer {
        Answer { status, body: Vec::new(), newest: 0, preflight: None }
    }

    fn json(value: &impl serde::Serialize) -> Answer {
        match serde_json::to_vec(value) {
            Ok(body) => Answer { body, ..Answer::empty(200) },
            Err(_) => Answer::empty(500),
        }
    }
}

/// Why there is no answer to send, or which error it is.
enum Stop {
    /// The client left or never said anything.
    Gone,
    Status(u16),
}

impl Connection {
    fn run(&self) {
        let _ = self.stream.set_nodelay(true);
        let started = Instant::now();
        let mut origin = None;
        let answer = match self.answer(started, &mut origin) {
            Ok(answer) => answer,
            Err(Stop::Status(status)) => Answer::empty(status),
            Err(Stop::Gone) => return,
        };
        if answer.status >= 400 {
            self.shared.log(&format!("spool: answered {}", answer.status));
        }
        if send(&self.stream, &answer, origin.as_deref(), WRITE_TIME).is_ok() && self.see_off() && answer.newest > 0 {
            let mut state = self.shared.state();
            state.collected = state.collected.max(answer.newest);
            drop(state);
            self.shared.changed.notify_all();
        }
    }

    fn answer(&self, started: Instant, origin: &mut Option<String>) -> Result<Answer, Stop> {
        let (head, rest) = self.read_head(started + HEAD_TIME)?;
        let head = Head::read(&head).ok_or(Stop::Status(400))?;
        if !local_host(head.one("host")?.ok_or(Stop::Status(400))?) {
            return Err(Stop::Status(403));
        }
        *origin = match head.one("origin")? {
            None => None,
            Some(page) if local_page(page) => Some(page.to_owned()),
            Some(_) => return Err(Stop::Status(403)),
        };
        let (path, query) = head.target.split_once('?').unwrap_or((head.target, ""));
        if head.method == "OPTIONS" {
            let private_network = head.one("access-control-request-private-network")? == Some("true");
            return Ok(Answer { preflight: Some(Preflight { private_network }), ..Answer::empty(204) });
        }
        if !head.one("authorization")?.is_some_and(|v| self.knows(v)) {
            return Err(Stop::Status(401));
        }
        let length = head.body_length()?;
        match (head.method, path) {
            ("GET", _) if length.unwrap_or(0) > 0 => Err(Stop::Status(400)),
            ("GET", "/v1/hello") => {
                Ok(Answer::json(&serde_json::json!({ "v": VERSION, "player": self.shared.version })))
            }
            ("GET", "/v1/events") => {
                let after = number(query, "after")?.unwrap_or(0);
                let wait = number(query, "wait_ms")?.unwrap_or(0);
                self.events(after, Duration::from_millis(wait).min(MAX_WAIT))
            }
            ("POST", "/v1/command") => {
                let length = length.ok_or(Stop::Status(411))?;
                let body = self.read_body(rest, length, started + REQUEST_TIME)?;
                // Its error text can quote the order, so it goes nowhere.
                let command = serde_json::from_slice(&body).map_err(|_| Stop::Status(400))?;
                let mut state = self.shared.state();
                if state.commands.len() >= MAX_COMMANDS || state.closing || state.stop {
                    return Err(Stop::Status(503));
                }
                state.commands.push_back(command);
                Ok(Answer::empty(202))
            }
            (_, "/v1/hello" | "/v1/events" | "/v1/command") => Err(Stop::Status(405)),
            _ => Err(Stop::Status(404)),
        }
    }

    /// Compares the whole value whatever it holds. Only the length shows in the time.
    fn knows(&self, authorization: &str) -> bool {
        let Some(("Bearer", given)) = authorization.split_once(' ') else { return false };
        let (given, nonce) = (given.as_bytes(), self.shared.nonce.0.as_bytes());
        let differ = given.iter().zip(nonce).fold(0u8, |d, (a, b)| std::hint::black_box(d | (a ^ b)));
        given.len() == nonce.len() && differ == 0
    }

    fn events(&self, after: u64, wait: Duration) -> Result<Answer, Stop> {
        let until = Instant::now() + wait;
        let mut state = self.shared.state();
        if after > state.last {
            return Err(Stop::Status(400));
        }
        while state.events.front().is_some_and(|n| n.seq <= after) {
            state.events.pop_front();
        }
        if after > state.collected {
            state.collected = after;
            self.shared.changed.notify_all();
        }
        if state.polls >= MAX_POLLS {
            return Err(Stop::Status(503));
        }
        state.polls += 1;
        let mut gone = false;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            if !state.events.is_empty() || state.stop || left.is_zero() {
                break;
            }
            state = self.shared.wait(state, left.min(LOOK));
            drop(state);
            gone = hung_up(&self.stream);
            state = self.shared.state();
            if gone {
                break;
            }
        }
        state.polls -= 1;
        let events = Events { events: state.events.iter().cloned().collect() };
        drop(state);
        // Asked again after a wait, so that an answer to nobody doesn't count as collected.
        if gone || hung_up(&self.stream) {
            return Err(Stop::Gone);
        }
        Ok(Answer { newest: events.events.last().map_or(0, |n| n.seq), ..Answer::json(&events) })
    }

    /// The head without its empty line, and what came after it.
    fn read_head(&self, until: Instant) -> Result<(Vec<u8>, Vec<u8>), Stop> {
        let mut got = Vec::new();
        loop {
            let seen = got.len();
            if let Err(stop) = self.read_some(&mut got, until) {
                // A browser opens connections ahead of need. Those end without a word.
                return Err(if got.is_empty() { Stop::Gone } else { stop });
            }
            let from = seen.saturating_sub(3);
            let end = got[from..].windows(4).position(|w| w == b"\r\n\r\n").map(|at| from + at);
            if end.unwrap_or(got.len()) > MAX_HEAD {
                return Err(Stop::Status(431));
            }
            if let Some(end) = end {
                let rest = got.split_off(end + 4);
                got.truncate(end);
                return Ok((got, rest));
            }
        }
    }

    fn read_body(&self, mut got: Vec<u8>, length: usize, until: Instant) -> Result<Vec<u8>, Stop> {
        while got.len() < length {
            self.read_some(&mut got, until)?;
        }
        got.truncate(length);
        Ok(got)
    }

    fn read_some(&self, to: &mut Vec<u8>, until: Instant) -> Result<(), Stop> {
        let mut piece = [0; 8 * 1024];
        match read_before(&self.stream, &mut piece, until) {
            Ok(0) => Err(Stop::Gone),
            Ok(n) => {
                to.extend_from_slice(&piece[..n]);
                Ok(())
            }
            Err(e) if e.kind() == ErrorKind::TimedOut => Err(Stop::Status(408)),
            Err(_) => Err(Stop::Gone),
        }
    }

    /// Lets the client read the answer and close first: closing with unread bytes would reset the
    /// connection and can lose the answer. False when the client broke the connection off.
    fn see_off(&self) -> bool {
        if self.stream.shutdown(Shutdown::Write).is_err() {
            return false;
        }
        let until = Instant::now() + LINGER;
        let mut piece = [0; 8 * 1024];
        loop {
            match read_before(&self.stream, &mut piece, until) {
                Ok(0) => return true,
                Ok(_) => {}
                Err(e) => return e.kind() == ErrorKind::TimedOut,
            }
        }
    }
}

/// A page of an app on this television: `null`, `file://`, or as webOS 6 names it,
/// `file://<app id>-webos`. Browsers send it with every POST, and with a GET only sometimes.
/// Which app it is doesn't matter: only the one that made the code knows it.
fn local_page(origin: &str) -> bool {
    origin == "null" || origin.strip_prefix("file://").is_some_and(|app| {
        app.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
    })
}

struct Head<'a> {
    method: &'a str,
    target: &'a str,
    headers: Vec<(&'a str, &'a str)>,
}

impl<'a> Head<'a> {
    fn read(bytes: &'a [u8]) -> Option<Head<'a>> {
        let text = std::str::from_utf8(bytes).ok()?;
        let mut lines = text.split("\r\n");
        let mut words = lines.next()?.split(' ');
        let (method, target, version) = (words.next()?, words.next()?, words.next()?);
        if words.next().is_some() || version != "HTTP/1.1" || !target.starts_with('/') || text.contains('\0') {
            return None;
        }
        let headers = lines
            .map(|line| {
                let (name, value) = line.split_once(':')?;
                let token = |b: u8| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b);
                let fine = !name.is_empty() && name.bytes().all(token) && !value.contains(['\r', '\n']);
                fine.then_some((name, value.trim_matches([' ', '\t'])))
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Head { method, target, headers })
    }

    /// The header's value. Sent twice is an error.
    fn one(&self, name: &str) -> Result<Option<&'a str>, Stop> {
        let mut values = self.headers.iter().filter(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| *v);
        let value = values.next();
        if values.next().is_some() { Err(Stop::Status(400)) } else { Ok(value) }
    }

    fn body_length(&self) -> Result<Option<usize>, Stop> {
        if self.one("transfer-encoding")?.is_some() {
            return Err(Stop::Status(501));
        }
        let Some(text) = self.one("content-length")? else { return Ok(None) };
        if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
            return Err(Stop::Status(400));
        }
        match text.parse() {
            Ok(length) if length <= MAX_BODY => Ok(Some(length)),
            _ => Err(Stop::Status(413)),
        }
    }
}

/// Stops a web site that points its own name at 127.0.0.1.
fn local_host(host: &str) -> bool {
    let (name, port) = host.split_once(':').unwrap_or((host, "0"));
    let port_fine = !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit());
    port_fine && (name == "127.0.0.1" || name.eq_ignore_ascii_case("localhost"))
}

fn number(query: &str, name: &str) -> Result<Option<u64>, Stop> {
    let mut values = query.split('&').filter_map(|p| p.split_once('=')).filter(|(n, _)| *n == name);
    match values.next() {
        None => Ok(None),
        Some((_, v)) if v.bytes().all(|b| b.is_ascii_digit()) => v.parse().map(Some).map_err(|_| Stop::Status(400)),
        Some(_) => Err(Stop::Status(400)),
    }
}

fn hung_up(stream: &TcpStream) -> bool {
    if stream.set_nonblocking(true).is_err() {
        return true;
    }
    let peeked = stream.peek(&mut [0]);
    if stream.set_nonblocking(false).is_err() {
        return true;
    }
    match peeked {
        Ok(n) => n == 0,
        Err(e) => !matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted),
    }
}

fn left(until: Instant) -> io::Result<Duration> {
    let left = until.saturating_duration_since(Instant::now());
    if left.is_zero() { Err(ErrorKind::TimedOut.into()) } else { Ok(left) }
}

/// A timeout is always `TimedOut`.
fn read_before(mut stream: &TcpStream, to: &mut [u8], until: Instant) -> io::Result<usize> {
    loop {
        stream.set_read_timeout(Some(left(until)?))?;
        match stream.read(to) {
            // Too early or interrupted: `left` decides.
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted) => {}
            other => return other,
        }
    }
}

/// `write` and not `write_vectored`: only the first keeps SIGPIPE away when `main` isn't Rust's.
fn write_before(mut stream: &TcpStream, mut bytes: &[u8], until: Instant) -> io::Result<()> {
    while !bytes.is_empty() {
        stream.set_write_timeout(Some(left(until)?))?;
        match stream.write(bytes) {
            Ok(0) => return Err(ErrorKind::WriteZero.into()),
            Ok(n) => bytes = &bytes[n..],
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

fn send(stream: &TcpStream, answer: &Answer, origin: Option<&str>, time: Duration) -> io::Result<()> {
    let reason = match answer.status {
        200 => "OK",
        202 => "Accepted",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        411 => "Length Required",
        413 => "Content Too Large",
        431 => "Request Header Fields Too Large",
        501 => "Not Implemented",
        503 => "Service Unavailable",
        _ => "Internal Server Error",
    };
    let mut text = format!("HTTP/1.1 {} {reason}\r\nConnection: close\r\nCache-Control: no-store\r\n", answer.status);
    if let Some(origin) = origin {
        text += &format!("Access-Control-Allow-Origin: {origin}\r\nVary: Origin\r\n");
    }
    if let Some(preflight) = &answer.preflight {
        text += "Access-Control-Allow-Methods: GET, POST\r\n\
                 Access-Control-Allow-Headers: Authorization, Content-Type\r\n\
                 Access-Control-Max-Age: 600\r\n";
        if preflight.private_network {
            text += "Access-Control-Allow-Private-Network: true\r\n";
        }
    } else {
        text += &format!("Content-Length: {}\r\n", answer.body.len());
    }
    if !answer.body.is_empty() {
        text += "Content-Type: application/json\r\n";
    }
    text += "\r\n";
    let mut bytes = text.into_bytes();
    bytes.extend_from_slice(&answer.body);
    write_before(stream, &bytes, Instant::now() + time)
}
