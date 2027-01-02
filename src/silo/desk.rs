//! What outlives one film: questions on their way to Silo, sessions being stopped, and what the server is.
use super::{id, plan::{self, Active, App, Server}, text};
use serde_json::{json, Value};
use spool_handoff::Command;
use std::collections::{BTreeMap, HashMap, VecDeque};

/// One playback session at a time: a start waits for the stops before it, but never longer than this.
const STOP_WAIT: u64 = 3000;
pub(super) const STOP_BUDGET: u64 = 12_000;
// Stop normally joins the reader on the very next player frame. Keep
// server cleanup bounded even when that frame never arrives.
const READER_WAIT: u64 = 750;

#[derive(Default)]
struct Readers {
    issued: u64,
    retired: u64,
}
/// The session now open, kept so that one a crash or a power cut left behind is stopped at the next film.
pub const LEFT: &str = "silo-webos-active-playback-v1";

/// What is to be done.
#[derive(Debug, PartialEq)]
pub enum Out {
    Player(Command),
    /// A mounted order that shares Play, Pause and Seek with other screens.
    Group(Option<String>),
    Socket(crate::socket::Order),
    /// For the playback controller in `runtime/play`.
    Page(Value),
    /// Kept in the store, or taken out.
    Keep(&'static str, Option<String>),
    /// One of this television's own settings.
    Setting(&'static str, Value),
    Log(String),
}
/// What a question was for.
#[derive(Clone, Debug)]
pub enum For { Server, Ticket, Plan { starts: bool }, Report { session: String }, Stop }
/// Whose film it is: `n` counts the plays, by which the pages know the sign-in.
#[derive(Clone, Debug, Default)]
pub struct Who { pub n: u64, pub server: String, pub profile: String, pub temporary: bool }
type ServerKey = (String, String);
impl Who { fn key(&self) -> ServerKey { (self.server.clone(), self.profile.clone()) } }
/// Expired local deliveries of one idempotent start. None may change the
/// player. A returned session belongs to its replay until that is abandoned.
struct LateStart {
    who: Who, attempt: String, ids: Vec<u64>, session: Option<String>, until: Option<u64>,
}
struct Stop {
    who: Who, session: String, last: Option<(u64, f64)>, sent: Option<u64>, ask: u64, since: u64,
    body: Option<Value>, retry: Option<u64>, tries: u32, cleanup_until: Option<u64>,
    final_retry: bool,
    reader: Option<u64>,
}
/// The timer, which goes on from one title to the next.
#[derive(Clone, Copy, Debug, Default)]
pub struct Sleep {
    pub at: Option<u64>,
    pub episode: bool,
    /// The original choice stays selected even as the remaining time falls.
    pub minutes: Option<u16>,
}

#[derive(Default)]
pub struct Desk {
    // One local retry can outlive its original Play. Never persist its track.
    pub(super) retry_caption: Option<super::play::RetryCaption>,
    pub(super) retry_copy: Option<super::play::RetryCopy>,
    pub app: App,
    pub prompt: crate::prompt::Prompt,
    pub out: VecDeque<Out>,
    pub sleep: Sleep,
    /// This television's own settings.
    pub kept: Value,
    /// The player closes then, unless another film comes.
    pub close_at: Option<u64>,
    servers: HashMap<ServerKey, Server>,
    // Only the play that made a request may use its refreshed sign-in.
    asked: BTreeMap<u64, (Who, For)>,
    late: Vec<LateStart>,
    stops: Vec<Stop>,
    readers: Option<Readers>,
    finished: Vec<u64>,
    count: u64,
}

/// Correlation ids for local orders and retries, never sign-in credentials.
pub fn name() -> String {
    let mut b = [0; 16];
    identifier(getrandom::fill(&mut b).ok().map(|_| b))
}

fn identifier(bytes: Option<[u8; 16]>) -> String {
    let mut b = bytes.unwrap_or_else(|| {
        // A failed read must not give every subsequent play the same stop id.
        use std::{sync::atomic::{AtomicU32, Ordering}, time::{SystemTime, UNIX_EPOCH}};
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let at = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        let mut bytes = [0; 16];
        bytes[..8].copy_from_slice(&(at.as_nanos() as u64).to_be_bytes());
        bytes[8..12].copy_from_slice(&std::process::id().to_be_bytes());
        bytes[12..].copy_from_slice(&COUNT.fetch_add(1, Ordering::Relaxed).to_be_bytes());
        bytes
    });
    (b[6], b[8]) = (b[6] & 15 | 64, b[8] & 63 | 128);
    let hex: String = b.iter().map(|b| format!("{b:02x}")).collect();
    [&hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..]].join("-")
}

#[test]
fn an_unavailable_random_source_does_not_merge_unrelated_stops() {
    assert_ne!(identifier(None), identifier(None));
    assert_eq!(identifier(Some([0; 16])), "00000000-0000-4000-8000-000000000000");
}

impl Desk {
    pub fn log(&mut self, words: impl Into<String>) { self.out.push_back(Out::Log(words.into())) }
    // Only the embedded player acknowledges every Stop in FIFO order.
    // Count even a Stop without a session. Its late acknowledgement must
    // never allow an unrelated, newer session to retire early.
    pub fn use_reader_receipts(&mut self) { self.readers = Some(Readers::default()); }
    pub fn reader_stopped(&mut self) {
        if let Some(readers) = &mut self.readers {
            if readers.retired < readers.issued { readers.retired += 1; }
        }
    }
    pub fn readers_gone(&mut self) { self.readers = None; }
    pub fn waiting_for_reader(&self) -> bool { self.stops.iter().any(|s| s.reader.is_some()) }
    pub fn stop_player(&mut self) -> Option<u64> {
        self.player(Command::Stop);
        self.readers.as_ref().map(|r| r.issued)
    }
    pub fn player(&mut self, command: Command) {
        if matches!(command, Command::Stop) {
            if let Some(readers) = &mut self.readers { readers.issued += 1; }
        }
        self.out.push_back(Out::Player(command))
    }
    pub fn page(&mut self, message: Value) { self.out.push_back(Out::Page(message)) }
    pub fn ask(&mut self, who: &Who, what: For, method: &str, path: String, body: Option<&Value>) -> u64 {
        self.count += 1;
        self.asked.insert(self.count, (who.clone(), what));
        self.page(json!({ "is": "ask", "n": who.n, "id": self.count, "method": method, "path": path, "body": body.map(Value::to_string) }));
        self.count
    }
    pub fn answered(&mut self, id: u64) -> Option<(Who, For)> { self.asked.remove(&id) }

    /// A timed-out POST no longer blocks its replay, but may have acquired a
    /// stream. Keep only the original owner and correlation IDs for cleanup.
    pub fn retire_request(&mut self, ask: u64, attempt: &str) {
        match self.answered(ask) {
            Some((who, For::Server)) => self.give_up_stops(who.n),
            Some((who, For::Plan { starts: true })) => {
                if let Some(old) = self.late.iter_mut().find(|l| l.who.n == who.n && l.attempt == attempt) {
                    // Bound retained IDs to one full cycle, even after manual retries.
                    if old.ids.len() > super::play::RECONNECT_RETRIES as usize { old.ids.remove(0); }
                    old.ids.push(ask);
                } else {
                    self.late.push(LateStart { who, attempt: attempt.into(), ids: vec![ask], session: None, until: None });
                }
            }
            _ => {}
        }
    }

    pub fn late_answer(&mut self, ask: u64, message: &Value, now: u64) {
        let Some(late) = self.late.iter_mut().find(|l| l.ids.contains(&ask)) else { return };
        late.ids.retain(|&id| id != ask);
        if late.until.is_some_and(|end| now >= end) || late.session.is_some() { return }
        // A retired viewer's page strips the plan down to its session ID,
        // which reads as Converted. No headers or media are adopted here.
        late.session = match answer(&message["status"], &message["body"], &Value::Null) {
            plan::Answer::Plan(plan) => Some(id(&plan["session_id"])),
            plan::Answer::Converted(session) => Some(session),
            _ => None,
        };
    }

    /// Recheck a waiting launch when an earlier start is accounted for.
    pub fn settle_starts(&mut self, now: u64, pending: Option<(u64, &str)>, adopted: Option<(u64, &str)>) -> bool {
        let before = self.late.len();
        let mut cleanup = Vec::new();
        self.late.retain_mut(|late| {
            let key = Some((late.who.n, late.attempt.as_str()));
            // The same playback_attempt_id replays the same session. Once
            // adopted, only the normal playback stop may release it.
            if adopted == key || late.session.is_none() && late.ids.is_empty() { return false }
            if pending == key { return true }
            if let Some(session) = late.session.take() {
                cleanup.push((late.who.clone(), session));
                return false
            }
            // Start the grace period on abandonment, even during a long backoff.
            now < *late.until.get_or_insert(now + super::play::RESPONSE_MS)
        });
        for (who, session) in cleanup {
            // Even an unanswered cleanup DELETE must eventually release the run.
            self.queue_stop(&who, session, None, now, Some(now + super::play::RESPONSE_MS), None);
        }
        self.late.len() < before
    }

    /// A stop and a start can share the same capabilities lookup.
    pub fn asking_server(&self, who: &Who) -> Option<u64> {
        self.asked.iter().find_map(|(&id, (owner, what))| (owner.n == who.n && matches!(what, For::Server)).then_some(id))
    }

    /// What the server is. None: it is asked.
    pub fn server(&mut self, who: &Who) -> Option<Server> {
        let key = who.key();
        if let Some(known) = self.servers.get(&key) { return Some(known.clone()) }
        if self.asking_server(who).is_none() {
            self.ask(who, For::Server, "GET", "/playback/capabilities".into(), None);
        }
        None
    }
    pub fn is(&mut self, who: &Who, body: &Value) -> bool { Server::read(body).map(|s| self.servers.insert(who.key(), s)).is_some() }
    pub fn forget(&mut self, who: &Who) { self.servers.remove(&who.key()); }

    /// Ends a session, with the film's last place.
    pub fn stop(&mut self, who: &Who, active: &mut Active, at: f64, now: u64) {
        self.stop_until(who, active, at, now, None, None)
    }
    pub fn stop_until(&mut self, who: &Who, active: &mut Active, at: f64, now: u64, cleanup_until: Option<u64>, reader: Option<u64>) {
        active.sequence += 1;
        self.queue_stop(who, active.session(), Some((active.sequence, at)), now, cleanup_until, reader);
        if !who.temporary { self.out.push_back(Out::Keep(LEFT, None)) }
    }
    pub fn stop_session(&mut self, who: &Who, session: String, last: Option<(u64, f64)>, now: u64) {
        self.queue_stop(who, session, last, now, None, None)
    }
    fn queue_stop(&mut self, who: &Who, session: String, last: Option<(u64, f64)>, now: u64, cleanup_until: Option<u64>, reader: Option<u64>) {
        // Opening another title can still see the recovery record from the film
        // just closed. Its one real stop already carries the last position.
        if self.stops.iter().any(|s| s.session == session && s.who.server == who.server && s.who.profile == who.profile) { return }
        // A later cleanup deadline must not grant an extra write of an
        // earlier session's position after playback has moved on.
        let final_retry = cleanup_until.is_some() && last.is_some();
        self.stops.push(Stop { who: who.clone(), session, last, sent: None, ask: 0, since: now, body: None, retry: None, tries: 0, cleanup_until, final_retry, reader });
        self.send_stops(now);
    }
    pub fn left_behind(&mut self, who: &Who, left: Option<String>, now: u64) {
        // A phone lends one play. It never acquires the TV viewer's session.
        if who.temporary { return }
        let left: Value = left.and_then(|l| serde_json::from_str(&l).ok()).unwrap_or_default();
        if !super::valid_id(text(&left["sessionId"])) || text(&left["serverUrl"]) != who.server || id(&left["profileId"]) != who.profile { return }
        self.stop_session(who, text(&left["sessionId"]).into(), None, now);
        self.out.push_back(Out::Keep(LEFT, None));
    }
    /// Never extend the original budget when recovery ends. A new play
    /// must not inherit an unanswered DELETE from the retired run.
    pub fn bound_recovery_stops(&mut self, n: u64) {
        for stop in self.stops.iter_mut().filter(|s| s.who.n == n) {
            stop.cleanup_until.get_or_insert(stop.since.saturating_add(STOP_BUDGET));
        }
    }
    pub fn send_stops(&mut self, now: u64) {
        self.stops.retain(|stop| {
            if stop.cleanup_until.is_none_or(|end| now < end) { return true }
            self.asked.remove(&stop.ask);
            false
        });
        for n in 0..self.stops.len() {
            if self.stops[n].sent.is_some() || self.stops[n].retry.is_some_and(|at| at > now) { continue }
            if let Some(seq) = self.stops[n].reader {
                if self.readers.as_ref().is_some_and(|r| r.retired < seq)
                    && now < self.stops[n].since.saturating_add(READER_WAIT) { continue }
                self.stops[n].reader = None;
            }
            let who = self.stops[n].who.clone();
            let body = if let Some(body) = &self.stops[n].body { body.clone() } else {
                let Some(server) = self.server(&who) else { continue };
                let mut body = json!({ "installation_id": server.installation, "stop_id": name() });
                if let Some((sequence, at)) = self.stops[n].last { body["sequence"] = sequence.into(); body["position"] = at.into(); body["is_paused"] = true.into() }
                self.stops[n].body = Some(body.clone());
                body
            };
            self.stops[n].retry = None;
            let path = format!("/playback/{}", super::encoded(&self.stops[n].session));
            let ask = self.ask(&who, For::Stop, "DELETE", path, Some(&body));
            (self.stops[n].sent, self.stops[n].ask) = (Some(now), ask);
        }
    }
    pub fn next_stop(&self) -> Option<u64> {
        self.stops.iter().flat_map(|s| [s.retry, s.cleanup_until]).flatten()
            .chain(self.stops.iter().filter(|s| s.reader.is_some()).map(|s| s.since.saturating_add(READER_WAIT)))
            .chain(self.late.iter().filter_map(|l| l.until)).min()
    }
    /// A lost reply can mean the server already wrote the final position.
    /// Replay the same DELETE, including the original stop_id. Only an explicit
    /// v3 receipt can acknowledge a server-coordinated yield.
    pub fn stopped(&mut self, ask: u64, now: u64, said: &plan::Answer) -> Option<(String, bool)> {
        let n = self.stops.iter().position(|s| s.sent.is_some() && s.ask == ask)?;
        let stop = &mut self.stops[n];
        if let plan::Answer::Away(after) = said {
            // The first three retries finish in 3.5s on a refused connection.
            // Leaving during an outage gets one final sample near the end of the
            // original budget. Never shorten Retry-After or move the deadline.
            let at = match stop.tries {
                0..=2 => now.saturating_add(after.unwrap_or(500 << stop.tries)),
                3 if stop.final_retry =>
                    stop.since.saturating_add(10_000).max(now.saturating_add(after.unwrap_or(500))),
                _ => u64::MAX,
            };
            if at < stop.since.saturating_add(STOP_BUDGET) {
                stop.tries += 1;
                stop.retry = Some(at);
                stop.sent = None;
                return None
            }
        }
        // A replay carries the first writer's receipt, which can belong to
        // a different DELETE. A fresh stop must confirm this exact write.
        let receipt = matches!(said, plan::Answer::Fine(data) if match text(&data["outcome"]) {
            "stopped" => stop.body.as_ref().is_some_and(|b| b["stop_id"] == data["stop_id"]),
            "replayed" => super::devices::wire::uuid(&data["stop_id"]),
            _ => false,
        });
        Some((self.stops.remove(n).session, receipt))
    }
    pub fn closing(&self, n: u64) -> bool {
        self.stops.iter().any(|s| s.who.n == n)
            || self.late.iter().any(|l| l.who.n == n)
            || self.asked.values().any(|(who, what)| who.n == n && matches!(what, For::Plan { starts: true }))
    }
    pub fn finished(&mut self, n: u64) { self.finished.push(n) }
    /// The pages can drop the sign-in after the last stop. A start still
    /// on the wire can create a session even after Back closed the player.
    pub fn release_finished(&mut self) {
        for n in std::mem::take(&mut self.finished) {
            if self.closing(n) { self.finished.push(n) }
            else { self.out.push_back(Out::Page(json!({ "is": "stopped", "n": n }))) }
        }
    }
    /// The server can't be asked: stops don't wait for it for ever.
    pub fn give_up_stops(&mut self, n: u64) {
        self.stops.retain(|s| s.who.n != n || s.sent.is_some());
    }
    /// A cancelled start may already hold a stream on this server. Its
    /// session cannot be stopped until we receive the reply. A profile
    /// switch can still use the same account's stream allowance.
    pub fn starting(&self, server: &str) -> bool {
        // The authority can use the default port or different host casing.
        // Two servers behind one proxy can still have different mount paths.
        fn mount(base: &str) -> &str {
            base.trim_end_matches('/').split_once("://")
                .and_then(|(_, rest)| rest.split_once('/')).map_or("", |(_, path)| path)
        }
        let same = |who: &Who| who.server == server || (read_ahead::same_origin(&who.server, server)
            && mount(&who.server) == mount(server));
        self.asked.values().any(|(who, what)| matches!(what, For::Plan { starts: true }) && same(who))
            || self.late.iter().any(|l| self.finished.contains(&l.who.n) && same(&l.who))
    }
    /// Until when a start waits for the stops before it.
    pub fn stopping(&self, now: u64) -> Option<u64> { self.stops.iter().map(|s| s.since + STOP_WAIT).max().filter(|until| *until > now) }
}
pub fn answer(status: &Value, body: &Value, wait: &Value) -> plan::Answer { plan::read(super::num(status).unwrap_or(0.0) as u16, body.as_str().unwrap_or(""), super::num(wait)) }
