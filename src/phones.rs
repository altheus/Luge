//! A phone's Silo app as this television's remote: who may, what for, and what it hears back. The sockets are `remote.rs`;
//! `runtime/phone` handles title lookup, playback requests and sign-in changes through one plain
//! message each way. Nothing here waits, reads a clock or sends: every call says what the time is and leaves its orders in
//! `out`, so all of it can be tried in a test. Never says what a phone sent, a code or a token.
//!
//! After Silo's own televisions (silo-android `TvSiloCastReceiver`, silo-apple `TVControlReceiver`), with one step more: a phone
//! on the right server waits until the viewer allows it on the television, once.
mod access;

// Revoke old devices in the same snapshot as the household change.
// A sealed remote remains sealed, with a new key.
pub(crate) fn retire_access(store: &mut crate::store::Store) -> bool {
    store.remove(KEY);
    if store.get(access::SECRET).is_some() {
        let Some(key) = crate::remote::Pairing::generate() else { return false };
        store.set(access::SECRET.into(),key.encoded().as_str().to_owned());
    }
    true
}
mod allowed;
#[cfg(test)]
pub use access::SECRET;
use access::Access;
mod handoff;
mod wire;
#[cfg(test)]
mod tests;

pub use allowed::KEY;
use allowed::Allowed;
use handoff::{Call, Lent, Pending};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::time::{Duration, Instant};
use wire::{cancel, error, name, receipt, Command, Film, Hello, Launch, Offer, Role, Said};

/// How often a phone hears where the film is.
const LOOK: Duration = Duration::from_millis(500);
/// A title that hasn't reached the player by then no longer keeps the next one waiting.
const STARTS: Duration = Duration::from_secs(20);
/// Nobody answered the question about a phone.
const ASKS: Duration = Duration::from_secs(120);
/// One that was turned away isn't asked about again until then.
const REFUSED: Duration = Duration::from_secs(600);
/// Commands a phone may send: so many a second, so many at once, and one word about it a second.
const PACE: f64 = 20.0;
const BURST: f64 = 40.0;
const WORD: Duration = Duration::from_secs(1);
const RECEIPTS: usize = 128;
const LONGEST_COMMAND: usize = 64;
const DAY: i64 = 24 * 60 * 60;
const TV: &str = "LG webOS TV";
const PENDING: &str = "A title is already starting on this TV.";
const PREPARE: &str = "Prepare the phone profile before playing.";
const TURNED_AWAY: &str = "This TV didn't allow this phone.";

pub enum Out {
    /// To Luge's code.
    Core(Value),
    /// To the sockets.
    Remote(Value),
    Ask { id: i64, method: &'static str, url: String, token: String, body: String },
}

/// Where this television is signed in, and as whom.
struct Tv { server: String, origin: String, called: String, identity: String, user: String, device: String, profile: Option<(String, String)>, adult: bool, locked: bool, /** The network knows of it. */ open: bool }

/// One connection.
struct Phone {
    hello: Option<Hello>,
    /// It names this television's server.
    matched: bool,
    authorized: bool,
    /// An offer from before the viewer allowed it.
    held: Option<Offer>,
    tokens: f64, counted: Option<Instant>, told: Option<Instant>,
    /// Answers it may have lost: a command it sends again doesn't run again.
    receipts: VecDeque<(String, Option<String>)>,
    revision: u64,
}
impl Phone {
    fn has(&self, feature: &str) -> bool { self.hello.as_ref().and_then(|h| h.features.as_ref()).is_some_and(|f| f.iter().any(|f| f == feature)) }
    fn called(&self) -> &str { self.hello.as_ref().map_or("", |h| &h.device_name) }
    fn device(&self) -> &str { self.hello.as_ref().map_or("", |h| &h.device_id) }
    fn passive(&self) -> bool { self.hello.as_ref().is_some_and(|h| h.passive == Some(true)) }
    fn within(&mut self, now: Instant) -> bool {
        if let Some(at) = self.counted { self.tokens = (self.tokens + (now - at).as_secs_f64() * PACE).min(BURST) }
        self.counted = Some(now);
        if self.tokens < 1.0 { return false }
        self.tokens -= 1.0;
        true
    }
}
/// The one phone that may start a title, and as whom: the television's own profile, or one it lent (`Lent::key`).
struct Ready { phone: String, request: String, profile: String, lent: Option<u64> }
struct Asking { id: String, called: String, until: Instant, n: u64, pin: bool }
struct Starting { n: u64, content: String, at: Instant, phone: String, lent: Option<u64> }
/// The player that is open. `n` is Luge's own number for it.
struct Player { n: u64, content: String, at: Instant, profile: String, user: String, lent: Option<u64>, film: Film }

pub struct Phones {
    now: Instant,
    out: Vec<Out>,
    allowed: Allowed,
    access: Access,
    generation: u64,
    port: Option<u16>,
    tv: Option<Tv>,
    phones: BTreeMap<String, Phone>,
    ready: Option<Ready>,
    /// For the television's own profile: which, and the proof the phone may show again.
    issued: Option<(String, String)>,
    refused: HashMap<String, Instant>,
    /// Waiting for the viewer's answer, the oldest first, and whom the screen asks about.
    asking: VecDeque<Asking>, asked: Option<u64>,
    starting: Option<Starting>,
    player: Option<Player>,
    /// What the phones heard last while nothing played, so they hear it once.
    said: Option<String>,
    look: Instant,
    /// Commands on their way through Luge's code: whose, and by what name they want the answer.
    doing: BTreeMap<u64, (String, Option<String>)>,
    pending: Option<Pending>,
    lent: Vec<Lent>,
    /// The one of `lent` a phone may start with. The others only play to their end.
    current: Option<u64>,
    calls: HashMap<i64, (String, Call)>,
    count: u64,
}

fn word(v: &Value) -> String { v.as_str().map_or_else(|| if v.is_number() { v.to_string() } else { String::new() }, String::from) }
fn someone(called: &str) -> String { let n = name(called, 60); if n.is_empty() { "A phone".into() } else { n } }
/// One that doesn't say counts as the same.
fn same_account(a: &str, b: &str) -> bool { a.is_empty() || b.is_empty() || a == b }
/// 64 hex digits that nobody guesses.
fn token() -> Option<String> { crate::core::random(32) }
fn epoch() -> i64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64) }

impl Phones {
    pub(crate) fn retire_households(&mut self, store: &crate::store::Store) {
        let mut next = Self::from_store(store,self.now);
        next.count = self.count;
        next.generation = self.generation + 1;
        next.out.push(Out::Remote(json!({"do":"stop"})));
        *self = next;
    }

    /// `kept`: what is stored under `KEY`.
    pub fn new(kept: Option<&str>, now: Instant) -> Phones {
        Phones { now, out: vec![], access: Access::default(), generation: 0, port: None, allowed: Allowed::read(kept), tv: None, phones: BTreeMap::new(), ready: None, issued: None, refused: HashMap::new(), asking: VecDeque::new(), asked: None, starting: None, player: None, said: None, look: now, doing: BTreeMap::new(), pending: None, lent: vec![], current: None, calls: HashMap::new(), count: 0 }
    }
    /// What is to be done now, in this order.
    pub fn orders(&mut self) -> Vec<Out> { std::mem::take(&mut self.out) }
    /// Display only the label and revocation ID of each approved phone.
    pub fn approved_devices(&self) -> Vec<(String, String)> { self.allowed.devices() }
    #[cfg(test)]
    pub fn allowed(&self) -> String { self.allowed.json() }

    fn core(&mut self, message: Value) { self.out.push(Out::Core(message)) }
    fn send(&mut self, id: &str, message: Value) { self.out.push(Out::Remote(json!({"do": "send", "id": id, "message": message}))) }
    fn notice(&mut self, words: String) { self.core(json!({"do": "notice", "words": words})) }
    fn next_number(&mut self) -> u64 { self.count += 1; self.count }

    /// A new approval must be durable before its phone can act.
    pub fn told(&mut self, order: &Value, now: Instant, save: impl FnOnce(String) -> bool) {
        self.now = now;
        let n = order["n"].as_u64().unwrap_or(0);
        match order["do"].as_str().unwrap_or("") {
            "on" => self.on(order),
            "profile" => self.profile(order),
            "off" => { self.off(); }
            "answer" => self.answer(&word(&order["id"]), n, false, order["word"].as_str().unwrap_or(""), save),
            "pairPin" => self.answer(&word(&order["id"]), n, true, if order["ok"] == true { "allow" } else { "dismiss" }, save),
            "permitted" => self.permitted(n, order["ok"] == true),
            "failed" => self.failed(n, order["message"].as_str().unwrap_or("")),
            "did" => self.did(n, order["code"].as_str(), order["message"].as_str().unwrap_or("")),
            "refused" => self.expire(n),
            "player" => {
                let lent = order["lent"].as_u64();
                self.player = Some(Player { n, content: word(&order["contentId"]), at: now, profile: word(&order["profileId"]), user: word(&order["userId"]), lent, film: film(&order["film"]).unwrap_or_default() });
                if let Some(key) = lent { self.played(key, true) }
                self.advertise();
                self.publish();
            }
            "film" => if let (Some(p), Some(f)) = (self.player.as_mut().filter(|p| p.n == n), film(&order["film"])) { let state = f.state(); p.film = f; self.state(state) },
            "closed" => {
                if let Some(key) = order["lent"].as_u64() { self.played(key, false) }
                if self.player.as_ref().is_none_or(|p| p.n != n) { return }
                self.player = None;
                self.advertise();
                self.publish();
            }
            what => crate::say(&format!("phones: no order {what}")),
        }
    }

    fn on(&mut self, o: &Value) {
        self.off();
        let origin = word(&o["origin"]);
        self.tv = Some(Tv { server: word(&o["server"]).trim().trim_end_matches('/').into(), called: name(&word(&o["name"]), 60), origin, identity: String::new(), user: word(&o["userId"]), device: word(&o["deviceId"]), profile: profile(&o["profile"]), adult: o["profile"]["adult"] == true, locked: o["locked"] == true, open: false });
        // The name of the server that is the same at every address: public, and it does without.
        self.call(Call::Identity, "GET", "/system/identity", Value::Null, "");
    }
    fn open(&mut self, identity: String) {
        let Some(tv) = &mut self.tv else { return };
        (tv.identity, tv.open) = (identity, true);
        self.port = None;
        self.generation = self.generation.wrapping_add(1);
        // An unreadable key cannot silently turn encryption off.
        if matches!(self.access, Access::Damaged) { return }
        let mut hello = json!({"role": "tv", "deviceName": TV, "deviceId": tv.device, "serverId": wire::server_id(&tv.origin), "serverName": tv.called, "supportedVersions": [2], "features": wire::FEATURES});
        if !tv.identity.is_empty() { hello["serverIdentity"] = tv.identity.clone().into() }
        let short: String = tv.device.chars().filter(char::is_ascii_alphanumeric).take(8).collect();
        let order = json!({"do": "start", "generation": self.generation, "id": tv.device, "instance": format!("Luge-{short}"), "hello": hello, "txt": self.txt()});
        self.out.push(Out::Remote(order));
    }
    fn txt(&self) -> Vec<String> {
        let Some(tv) = &self.tv else { return vec![] };
        let mut all = vec!["v=2".into(), format!("name={TV}"), format!("id={}", tv.device), format!("server={}", wire::server_id(&tv.origin)), format!("serverName={}", tv.called), format!("playing={}", self.player.is_some() as u8)];
        if !tv.identity.is_empty() { all.push(format!("serverIdentity={}", tv.identity)) }
        match &self.access {
            Access::Plain => all.push("sec=plain".into()),
            Access::Encrypted(key) => { all.push("sec=sealed".into()); all.push(format!("kid={}",key.id())); }
            Access::Damaged => return vec![],
        }
        all
    }
    fn advertise(&mut self) {
        if self.tv.as_ref().is_some_and(|tv| tv.open) { let order = json!({"do": "update", "txt": self.txt()}); self.out.push(Out::Remote(order)) }
    }
    /// Another profile, or none while one is being chosen. `locked`: a child's, which only the PIN leaves.
    fn profile(&mut self, o: &Value) {
        let Some(tv) = &mut self.tv else { return };
        tv.adult = o["profile"]["adult"] == true;
        let next = profile(&o["profile"]);
        let locked = o["locked"] == true;
        if tv.profile == next && tv.locked == locked { return }
        let another = tv.profile.as_ref().map(|p| &p.0) != next.as_ref().map(|p| &p.0);
        let invalidate = another || (locked && !tv.locked);
        let cancel_pairing = another || locked != tv.locked;
        tv.profile = next;
        tv.locked = locked;
        // A PIN is never good for another viewer, connection or lock setting.
        if cancel_pairing {
            let waiting = std::mem::take(&mut self.asking);
            self.ask();
            for a in waiting { self.nobody(&a.id) }
        }
        // An approval belongs to the viewer who granted it. Even before a
        // challenge, crossing a profile boundary requires a new offer and PIN.
        if invalidate {
            if let Some(p) = &self.pending {
                let phone = p.phone.clone();
                let message = cancel(&p.offer.request_id, "handoff_failed", "The TV profile changed. Offer again.");
                self.send(&phone, message);
                self.abandon();
            }
            self.cancel_start();
            self.ready = None;
            self.issued = None;
            if let Some(key) = self.current.take() {
                if locked || self.lent.iter().any(|l| l.key == key && l.players == 0) { self.end(key, locked) }
            }
        }
        self.changed();
    }
    /// Finish withdrawals at the current server before releasing its identity.
    fn off(&mut self) -> Option<Tv> {
        self.port = None;
        self.supersede("");
        for key in self.lent.iter().map(|l| l.key).collect::<Vec<_>>() { self.end(key, true) }
        self.asking.clear();
        self.ask();
        self.phones.clear();
        self.doing.clear();
        // Outstanding approvals and codes still require cleanup at their old server.
        self.calls.retain(|_, (_, call)| matches!(call, Call::Start(_) | Call::Poll(_)));
        (self.ready, self.issued, self.starting, self.said) = (None, None, None, None);
        let tv = self.tv.take();
        if tv.as_ref().is_some_and(|tv| tv.open) { self.out.push(Out::Remote(json!({"do": "stop"}))) }
        tv
    }

    /// From the sockets.
    pub fn heard(&mut self, mut event: Value, now: Instant) {
        self.now = now;
        let id = word(&event["id"]);
        let live = event["generation"].as_u64() == Some(self.generation) &&
            self.tv.as_ref().is_some_and(|tv| tv.open) && !matches!(self.access, Access::Damaged);
        match event["type"].as_str() {
            Some("listening") if live => self.port = event["port"].as_u64().and_then(|n| u16::try_from(n).ok()).filter(|n| *n > 0),
            // One from before the last sign-out is closed by the sockets themselves.
            Some("connected") if live => { self.phones.insert(id, Phone { hello: None, matched: false, authorized: false, held: None, tokens: BURST, counted: None, told: None, receipts: VecDeque::new(), revision: 0 }); }
            Some("closed") => self.closed(&id),
            Some("message") if self.phones.contains_key(&id) => self.message(&id, wire::read(event["message"].take())),
            Some("failed") => crate::say("phones: the television can't be found by a phone: no port"),
            _ => {}
        }
    }
    fn closed(&mut self, id: &str) {
        if self.phones.remove(id).is_none() { return }
        if self.starting.as_ref().is_some_and(|s| s.phone == id) { self.cancel_start(); }
        if self.ready.as_ref().is_some_and(|r| r.phone == id) { self.ready = None }
        if self.pending.as_ref().is_some_and(|p| p.phone == id) { self.abandon() }
        self.answered_for(id);
        self.changed();
    }
    fn drop(&mut self, id: &str, reason: &str) {
        self.out.push(Out::Remote(json!({"do": "close", "id": id, "reason": reason})));
        self.closed(id);
    }

    fn message(&mut self, id: &str, said: Said) {
        let Some(p) = self.phones.get_mut(id) else { return };
        match said {
            Said::Nonsense => return self.drop(id, ""),
            Said::Other => return,
            Said::Hello(hello) => return self.hello(id, hello),
            Said::Presence(passive) => {
                let Some(hello) = &mut p.hello else { return };
                hello.passive = Some(passive);
                if !passive && p.matched && !p.authorized { self.ask_for(id) }
                return self.changed();
            }
            Said::Offer(offer) => {
                let no = |code, words: &str| cancel(&offer.request_id, code, words);
                if p.hello.is_none() { let m = no("version_unsupported", "Update Silo on both devices to continue."); return self.send(id, m) }
                if p.authorized { return self.offer(id, offer) }
                // Answered once the viewer allows the phone: a title and one OK on the television are all it takes the first time.
                if p.matched { p.held = Some(offer); return self.ask_for(id) }
                let m = no("handoff_failed", &self.elsewhere());
                return self.send(id, m);
            }
            Said::Cancel(request) => {
                // A handoff can be waiting for approval of the phone itself,
                // waiting for the server, or already ready to open a title.
                p.held.take_if(|offer| offer.request_id == request);
                if self.pending.as_ref().is_some_and(|p| p.phone == id && p.offer.request_id == request) { self.abandon() }
                if self.ready.as_ref().is_some_and(|r| r.phone == id && r.request == request) {
                    self.ready = None;
                    if self.starting.as_ref().is_some_and(|s| s.phone == id) {
                        self.cancel_start();
                        self.changed();
                    }
                }
                return
            }
            Said::Approved(request) => return self.approved(id, &request),
            Said::Launch(_) | Said::Control(_) if !p.authorized => {
                let matched = p.matched;
                self.send(id, error("unauthorized", if matched { "Press OK on the TV to allow this phone." } else { "Connect with a matching Silo account first." }));
                if matched { self.ask_for(id) }
            }
            Said::Launch(launch) => self.launch(id, launch),
            Said::Control(command) => self.control(id, command),
        }
    }
    fn elsewhere(&self) -> String { format!("This TV plays from {}.", self.tv.as_ref().map_or("another server", |tv| &tv.called)) }
    fn here(&self, id: &str, identity: &str) -> bool { self.tv.as_ref().is_some_and(|tv| wire::same_server(id, identity, &tv.origin, &tv.identity)) }

    // Who may.

    fn hello(&mut self, id: &str, hello: Hello) {
        let Some(p) = self.phones.get_mut(id).filter(|p| p.hello.is_none()) else { return };
        let server = hello.server_id.clone().unwrap_or_default();
        let good = hello.role == Role::Phone && hello.supported_versions.contains(&2) && !server.is_empty();
        let (device, identity) = (hello.device_id.clone(), hello.server_identity.clone().unwrap_or_default());
        p.hello = Some(hello);
        if !good {
            self.send(id, error("version_unsupported", "Update Silo on both devices to continue."));
            return self.drop(id, "unauthorized");
        }
        // The same phone's older connection is one it has left.
        let left: Vec<String> = self.phones.iter().filter(|(other, p)| *other != id && !device.is_empty() && p.device() == device).map(|(other, _)| other.clone()).collect();
        for other in left { self.drop(&other, "replaced") }
        if self.here(&server, &identity) {
            self.phones.get_mut(id).unwrap().matched = true;
            let now = self.now;
            self.refused.retain(|_, until| *until > now);
            if self.refused.contains_key(&device) { return self.turn_away(id, TURNED_AWAY) }
            self.admit(id);
        }
        self.changed();
    }
    fn admit(&mut self, id: &str) {
        let Some(p) = self.phones.get_mut(id) else { return };
        if self.allowed.has(p.device()) { p.authorized = true; self.welcome(id) }
        // One that came back by itself waits until someone uses it, so the question never comes out of nowhere.
        else if !p.passive() { self.ask_for(id) }
    }
    fn welcome(&mut self, id: &str) {
        if let Some(words) = self.phones.get(id).filter(|p| !p.passive()).map(|p| format!("{} connected", someone(p.called()))) { self.notice(words) }
    }
    fn ask_for(&mut self, id: &str) {
        if self.asking.iter().any(|a| a.id == id) { return }
        if self.viewer().is_none() { return self.turn_away(id, "Choose a profile on the TV first.") }
        let Some(called) = self.phones.get(id).map(|p| someone(p.called())) else { return };
        let n = self.next_number();
        self.asking.push_back(Asking { id: id.into(), called, until: self.now + ASKS, n, pin: false });
        self.ask();
    }
    /// The screen asks about the first of them.
    fn ask(&mut self) {
        let first = self.asking.front().map(|a| a.n);
        if first == self.asked { return }
        let message = self.asking.front().map_or(json!({"do": "ask"}), |a| json!({"do": "ask", "id": a.id, "name": a.called, "n": a.n, "pin": a.pin}));
        self.asked = first;
        self.core(message);
    }
    fn answered_for(&mut self, id: &str) { self.asking.retain(|a| a.id != id); self.ask() }
    /// The viewer's word: allow, refuse, or neither (Back), after which it may ask again.
    fn answer(&mut self, id: &str, n: u64, pin: bool, word: &str, save: impl FnOnce(String) -> bool) {
        if self.asked != Some(n) || self.asking.front().is_none_or(|a| a.id != id || a.n != n || a.pin != pin || a.until <= self.now) { return }
        if word == "allow" && !pin && self.tv.as_ref().is_some_and(|tv| tv.locked) {
            // Keep the offer on hold and leave its original deadline alone.
            // A second Allow cannot answer the new question, even for this phone.
            let n = self.next_number();
            let a = self.asking.front_mut().unwrap();
            a.n = n;
            a.pin = true;
            return self.ask()
        }
        // The screen has closed its question itself.
        self.asked = None;
        self.answered_for(id);
        let Some(p) = self.phones.get_mut(id).filter(|p| !p.authorized) else { return };
        let device = p.device().to_string();
        match word {
            "allow" => {
                let mut next = self.allowed.clone();
                let evicted = next.add(&device, p.called(), epoch() as f64 * 1000.0);
                if !next.has(&device) || !save(next.json()) {
                    self.notice("Couldn't save this phone. Access denied. Try again.".into());
                    return self.turn_away(id, "The TV couldn't save this approval. Try again.")
                }
                self.allowed = next;
                p.authorized = true;
                let held = p.held.take();
                for old in evicted {
                    if !self.allowed.has(&old) { self.revoke(&old) }
                }
                self.core(json!({"do":"accessChanged"}));
                self.welcome(id);
                self.changed();
                if let Some(offer) = held { self.offer(id, offer) }
            }
            "refuse" => { if !device.is_empty() { self.refused.insert(device, self.now + REFUSED); } self.turn_away(id, TURNED_AWAY) }
            _ => self.nobody(id),
        }
    }
    fn nobody(&mut self, id: &str) { self.turn_away(id, "Nobody answered on the TV. Try again.") }
    fn turn_away(&mut self, id: &str, words: &str) {
        let held = self.phones.get_mut(id).and_then(|p| p.held.take());
        self.send(id, held.map_or_else(|| error("unauthorized", words), |o| cancel(&o.request_id, "handoff_failed", words)));
        self.drop(id, "unauthorized");
    }

    // What for.

    /// "Let me play as this profile." The television's own needs nothing; another one is lent (`handoff.rs`).
    fn offer(&mut self, id: &str, offer: Offer) {
        let no = |code, words: &str| cancel(&offer.request_id, code, words);
        if !self.here(&offer.server_id, offer.server_identity.as_deref().unwrap_or("")) { let m = no("handoff_failed", &self.elsewhere()); return self.send(id, m) }
        let Some((own, user)) = self.tv.as_ref().and_then(|tv| Some((tv.profile.as_ref()?.0.clone(), tv.user.clone()))) else { let m = no("handoff_failed", "Choose a profile on the TV first."); return self.send(id, m) };
        if self.starting.is_some() { let m = no("launch_pending", PENDING); return self.send(id, m) }
        if let Some(m) = self.in_the_way(id, &offer) { return self.send(id, m) }
        self.supersede(id);
        // Every account from before profiles has one called "default": that alone doesn't say whose it is.
        let theirs = offer.user_id.as_deref().unwrap_or("");
        let mine = own == offer.profile_id && if user.is_empty() || theirs.is_empty() { own != "default" } else { user == theirs };
        if !mine {
            if own == offer.profile_id && self.ready.as_ref().is_some_and(|r| r.phone == id) { self.ready = None }
            return self.lend(id, offer);
        }
        let proof = if self.phones[id].has("resume_token") {
            if self.issued.as_ref().is_none_or(|i| i.0 != own) {
                let Some(proof) = token() else { return self.send(id, no("handoff_failed", "The TV couldn't prepare this handoff.")) };
                self.issued = Some((own.clone(), proof));
            }
            self.issued.as_ref().map(|i| i.1.clone())
        } else { None };
        self.ready = Some(Ready { phone: id.into(), request: offer.request_id.clone(), profile: own.clone(), lent: None });
        self.send(id, wire::ready(&offer, &own, &wire::time(epoch() + DAY), true, proof.as_deref()));
    }
    /// A title that plays as someone else, unless the phone has asked about that very one: it asks, and offers again.
    /// A phone that can't ask replaces it.
    fn in_the_way(&self, id: &str, offer: &Offer) -> Option<Value> {
        let (p, tv) = (self.player.as_ref()?, self.tv.as_ref()?);
        if !self.phones.get(id)?.has("replace_confirmation") || p.profile == offer.profile_id && same_account(&p.user, offer.user_id.as_deref().unwrap_or("")) { return None }
        if offer.replace_confirmed == Some(true) && offer.replacing_content_id.as_deref().unwrap_or("") == p.content { return None }
        let lent = self.lent.iter().find(|l| Some(l.key) == p.lent);
        // One that was lent without a name stays without.
        let who = if p.lent.is_some() { lent.map(|l| l.called.clone()) } else { tv.profile.as_ref().map(|p| p.1.clone()) }.filter(|n| !n.is_empty());
        let title = if p.film.title.is_empty() { "a title" } else { &p.film.title };
        let mut m = cancel(&offer.request_id, "replace_confirmation_required", &format!("{} is watching {title} on this TV.", who.as_deref().unwrap_or("Someone")));
        m["handoffCancel"]["nowPlaying"] = json!({"contentId": p.content, "title": title, "subtitle": p.film.subtitle, "profileName": who, "controllerName": lent.map(|l| name(&l.device_name, 60))});
        Some(m)
    }

    fn launch(&mut self, id: &str, launch: Launch) {
        let ready = self.ready.as_ref().filter(|r| r.phone == id && self.can_play(r, self.now));
        let Some(lent) = ready.map(|r| r.lent) else { return self.send(id, error("handoff_required", PREPARE)) };
        // On another address of this server it names its own; what its hello called the server counts.
        let identity = self.phones[id].hello.as_ref().and_then(|h| h.server_identity.clone()).unwrap_or_default();
        if !self.here(&launch.server_id, &identity) { return self.send(id, error("server_mismatch", "This TV is connected to a different Silo server.")) }
        if self.starting.is_some() { return self.send(id, error("launch_pending", PENDING)) }
        if let Some(l) = self.lent.iter_mut().find(|l| Some(l.key) == lent) { l.started() }
        let (n, film) = (self.next_number(), launch.playback);
        self.starting = Some(Starting { n, content: film.content_id.clone(), at: self.now, phone: id.into(), lent });
        self.publish();
        self.core(json!({"do": "start", "n": n, "contentId": film.content_id, "libraryId": film.library_id, "from": film.from(), "choices": film.choices(), "lent": lent}));
    }
    fn can_play(&self, ready: &Ready, now: Instant) -> bool {
        let Some(viewer) = self.viewer() else { return false };
        if !self.phones.get(&ready.phone).is_some_and(|phone| phone.authorized) { return false }
        let Some(key) = ready.lent else { return ready.profile == viewer };
        self.current == Some(key) && self.lent.iter().any(|l| l.key == key && l.viewer == viewer && l.until > now)
    }

    /// The catalog read can finish after timeout, disconnection or a change
    /// of viewer. Check on the core thread immediately before replacing a film.
    pub fn may_launch(&self, n: u64, now: Instant) -> bool {
        self.starting.as_ref().is_some_and(|s| s.n == n && now < s.at + STARTS &&
            self.ready.as_ref().is_some_and(|r| r.phone == s.phone && r.lent == s.lent && self.can_play(r, now)))
    }

    #[cfg(test)]
    pub(crate) fn has_profile(&self, id: &str) -> bool { self.viewer() == Some(id) }

    fn viewer(&self) -> Option<&str> {
        self.tv.as_ref()?.profile.as_ref().map(|(id, _)| id.as_str()).filter(|id| !id.is_empty())
    }

    fn cancel_start(&mut self) -> Option<Starting> {
        let s = self.starting.take()?;
        if let Some(l) = self.lent.iter_mut().find(|l| Some(l.key) == s.lent) {
            l.await_launch(self.now);
        }
        Some(s)
    }

    fn failed(&mut self, n: u64, words: &str) {
        if self.starting.as_ref().is_none_or(|s| s.n != n) { return }
        let Some(s) = self.cancel_start() else { return };
        self.send(&s.phone, error("launch_failed", words));
        self.publish();
    }
    /// The player opened for it.
    fn began(&mut self, s: Starting) {
        let Some(l) = self.lent.iter().find(|l| Some(l.key) == s.lent) else { return };
        let (who, from) = (if l.called.is_empty() { "your profile" } else { &l.called }, name(&l.device_name, 60));
        let words = format!("Playing as {who} · From {}", if from.is_empty() { "your phone" } else { &from });
        self.notice(words);
    }

    fn control(&mut self, id: &str, command: Command) {
        let now = self.now;
        let Some(p) = self.phones.get_mut(id) else { return };
        let tag = command.command_id.clone().filter(|t| !t.is_empty() && p.has("command_receipt_v1"));
        let within = p.within(now);
        if !within {
            // An answer to every one would only add to the flood.
            if p.told.is_some_and(|at| now - at < WORD) { return }
            p.told = Some(now);
        }
        if let Some(tag) = &tag {
            if tag.len() > LONGEST_COMMAND { return self.send(id, error("command_failed", "The command ID is too long.")) }
            if let Some(m) = p.receipts.iter().find(|r| r.0 == *tag).map(|r| receipt(&r.0, r.1.as_deref())) { return self.send(id, m) }
        }
        // Not remembered: it may send this one again later.
        if !within { return self.send(id, tag.map_or_else(|| error("rate_limited", "Wait a moment before sending another command."), |t| receipt(&t, Some("rate_limited")))) }
        if !command.known() || (command.name == "context_action" && !p.has(wire::CONTEXT)) { if tag.is_some() { self.reply(id, tag, Some("command_failed"), "") } return }
        if self.player.is_none() {
            if tag.is_some() || command.name != "stop" { self.reply(id, tag, Some("player_not_ready"), "Nothing is playing on the TV.") }
            return;
        }
        let n = self.next_number();
        self.doing.insert(n, (id.into(), tag));
        if self.doing.len() > RECEIPTS { self.doing.pop_first(); }
        self.core(json!({"do": "command", "n": n, "command": command.plain()}));
    }
    fn did(&mut self, n: u64, code: Option<&str>, words: &str) {
        let Some((id, tag)) = self.doing.remove(&n) else { return };
        self.reply(&id, tag, code, words);
        self.publish();
    }
    fn reply(&mut self, id: &str, tag: Option<String>, refused: Option<&str>, words: &str) {
        let Some(tag) = tag else { if let Some(code) = refused { self.send(id, error(code, words)) } return };
        self.send(id, receipt(&tag, refused));
        let Some(p) = self.phones.get_mut(id) else { return };
        p.receipts.push_back((tag, refused.map(String::from)));
        if p.receipts.len() > RECEIPTS { p.receipts.pop_front(); }
    }

    // What they hear.

    fn watched(&self) -> bool { self.phones.values().any(|p| p.authorized) }
    fn changed(&mut self) { self.said = None; self.publish() }
    /// Where the film is, from Luge's code; or once, that one is starting or nothing plays.
    fn publish(&mut self) {
        // Done when a player opened for it, not when the same title was on already.
        if let Some(p) = &self.player { if let Some(s) = self.starting.take_if(|s| p.content == s.content && p.lent == s.lent && p.at >= s.at) { self.began(s) } }
        if !self.watched() { return }
        if self.player.is_some() {
            (self.said, self.look) = (None, self.now + LOOK);
            return self.core(json!({"do": "look"}));
        }
        let content = self.starting.as_ref().map(|s| s.content.clone()).unwrap_or_default();
        if self.said.as_ref() == Some(&content) { return }
        let film = if content.is_empty() { Film::idle() } else { Film::loading(&content) };
        self.said = Some(content);
        self.state(film.state());
    }
    fn state(&mut self, state: Value) {
        let mut all = vec![];
        for (id, p) in self.phones.iter_mut().filter(|(_, p)| p.authorized) {
            let mut state = state.clone();
            if !p.has(wire::CONTEXT) { if let Some(s) = state["state"].as_object_mut() { s.remove("contextActions"); } }
            if p.has("command_receipt_v1") { p.revision += 1; state["state"]["revision"] = p.revision.into() }
            all.push((id.clone(), state));
        }
        for (id, state) in all { self.send(&id, state) }
    }

    /// When `tick` is wanted next.
    pub fn next(&self) -> Option<Instant> {
        let look = (self.player.is_some() && self.watched()).then_some(self.look);
        look.into_iter().chain(self.starting.as_ref().map(|s| s.at + STARTS)).chain(self.asking.iter().map(|a| a.until)).chain(self.handoffs()).min()
    }
    pub fn tick(&mut self, now: Instant) {
        self.now = now;
        while let Some(id) = self.asking.iter().find(|a| a.until <= now).map(|a| a.id.clone()) { self.answered_for(&id); self.nobody(&id) }
        if self.starting.as_ref().is_some_and(|s| s.at + STARTS <= now) { self.cancel_start(); self.publish() }
        self.tick_handoffs();
        if self.player.is_some() && self.watched() && self.look <= now { self.publish() }
    }
}

fn profile(of: &Value) -> Option<(String, String)> { of.is_object().then(|| (word(&of["id"]), word(&of["name"]))) }
fn film(of: &Value) -> Option<Film> { serde_json::from_value(of.clone()).map_err(|e| crate::say(&format!("phones: the film doesn't fit: {e}"))).ok() }
