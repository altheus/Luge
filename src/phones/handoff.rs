//! Another profile's title: the server gives this television a sign-in for the phone's own profile once that phone approves it.
//! It is lent for that phone's titles only, never kept, and handed back after them. The tokens go straight to Luge's code,
//! which plays with them and signs out; what stays here is who has it and until when.
use super::*;

/// Lent, and nothing started.
const UNUSED: Duration = Duration::from_secs(60);
/// After its player closed: the next episode's may follow.
const AFTER: Duration = Duration::from_secs(5);
/// A phone that says when it has approved is given this long before the first question; that word brings the question forward.
const APPROVES: Duration = Duration::from_secs(2);
/// Questions in a row that may fail.
const MISSES: u32 = 3;
const UNREACHED: &str = "The TV couldn't reach the server to switch profiles. Try again.";
const CANNOT: &str = "This server can't switch the TV to your profile.";
const LATE: &str = "The handoff expired. Try again.";

/// A question to the server. The number is its handoff's (`Pending::n`): by the answer that one may be over.
pub enum Call { Identity, Capability(u64), Start(u64), Poll(u64), /** Nobody waits. */ Done }
enum Step { /** The children's PIN. */ Permit, Called, Wait(Instant) }
pub struct Pending {
    n: u64, pub phone: String, pub offer: Offer, viewer: String, step: Step,
    /// The server's name for the request; empty until there is one.
    code: String,
    until: Instant, every: u64, misses: u32,
    /// The phone has said it approved, and nobody asked the server since.
    word: bool,
}
pub struct Lent {
    pub key: u64, pub viewer: String, profile: String, pub called: String, user: String, pub device: String, pub device_name: String, phone: String,
    proof: String, pub until: Instant, ends: String, pub players: u32, unused: Option<Instant>, after: Option<Instant>,
}

impl Lent {
    pub(super) fn await_launch(&mut self, now: Instant) {
        if self.players == 0 { (self.unused, self.after) = (Some(now + UNUSED), None) }
    }
    pub(super) fn started(&mut self) { (self.unused, self.after) = (None, None) }
}

impl Phones {
    pub(super) fn call(&mut self, call: Call, method: &'static str, path: &str, body: Value, token: &str) {
        let Some(server) = self.tv.as_ref().map(|tv| tv.server.clone()) else { return };
        self.call_at(server, call, method, path, body, token);
    }
    fn call_at(&mut self, server: String, call: Call, method: &'static str, path: &str, body: Value, token: &str) {
        // Below zero: Luge's own questions count up from it.
        let id = -(self.next_number() as i64);
        if !matches!(call, Call::Done) { self.calls.insert(id, (server.clone(), call)); }
        self.out.push(Out::Ask { id, method, url: format!("{server}/api/v2{path}"), token: token.into(), body: if body.is_null() { String::new() } else { body.to_string() } });
    }
    /// From the server. `status` 0: no answer.
    pub fn answered(&mut self, id: i64, status: u16, body: &[u8], now: Instant) {
        self.now = now;
        let good = (200..300).contains(&status);
        let got: Value = if good { serde_json::from_slice(body).unwrap_or_default() } else { Value::Null };
        let mine = |n: u64, p: &Option<Pending>| p.as_ref().is_some_and(|p| p.n == n);
        let Some((server, call)) = self.calls.remove(&id) else { return };
        match call {
            Call::Identity => if self.tv.as_ref().is_some_and(|tv| !tv.open) { self.open(name(&word(&got["server_id"]), 128)) },
            Call::Capability(n) if mine(n, &self.pending) => {
                if !good { return self.fail(UNREACHED) }
                let can = got["state"] == "available" && got["allowed"] != false && got["remote_playback_handoff"] == true && got["protocol_versions"].as_array().is_some_and(|v| v.contains(&2.into()));
                if !can { return self.fail(CANNOT) }
                self.call(Call::Start(n), "POST", "/auth/device/start", json!({"device_name": TV, "device_platform": "webOS", "client_purpose": "remote_playback", "temporary": true}), "");
            }
            Call::Start(n) => {
                let code = word(&got["device_code"]);
                if !mine(n, &self.pending) { return self.withdraw_at(server, &code) }
                if !good { return self.fail(UNREACHED) }
                if got["client_purpose"] != "remote_playback" || got["temporary"] != true || code.is_empty() { self.withdraw(&code); return self.fail(CANNOT) }
                let p = self.pending.as_mut().unwrap();
                p.every = got["interval"].as_u64().unwrap_or(1).clamp(1, 60);
                p.until = now + Duration::from_secs(got["expires_in"].as_u64().unwrap_or(0).clamp(1, 3600));
                p.code = code;
                let says = self.phones.get(&p.phone).is_some_and(|p| p.has("handoff_approved"));
                p.step = Step::Wait(now + if says { APPROVES } else { Duration::from_secs(p.every) });
                let (phone, m) = (p.phone.clone(), json!({"type": "handoff_challenge", "v": 2, "handoffChallenge": {"requestId": p.offer.request_id, "userCode": got["user_code"], "matchCode": got["match_code"], "expiresAt": got["expires_at"]}}));
                self.send(&phone, m);
            }
            Call::Poll(n) => {
                let approved = got["status"] == "approved";
                // One nobody waits for any more isn't left open on the server.
                if !mine(n, &self.pending) { if approved { self.discard_at(server, &got) } return }
                let p = self.pending.as_mut().unwrap();
                p.misses = if good { 0 } else { p.misses + 1 };
                if p.misses >= MISSES { let code = std::mem::take(&mut p.code); self.withdraw(&code); return self.fail(UNREACHED) }
                match got["status"].as_str() {
                    Some("approved") => self.lent(&got),
                    Some("denied") => self.fail("The handoff was declined on the phone."),
                    Some("pending") | None => {
                        let every = got["poll_after"].as_u64().unwrap_or(p.every).clamp(1, 60);
                        p.step = Step::Wait(if std::mem::take(&mut p.word) { now } else { now + Duration::from_secs(every) });
                    }
                    _ => self.fail(LATE),
                }
            }
            _ => {}
        }
    }

    /// For a profile that isn't the television's.
    pub(super) fn lend(&mut self, id: &str, offer: Offer) {
        let Some(viewer) = self.viewer().map(String::from) else { return };
        let (now, phone) = (self.now, &self.phones[id]);
        // The same phone's again: by the same connection, or by the proof it was given.
        let again = self.lent.iter_mut().find(|l| Some(l.key) == self.current && l.viewer == viewer && l.until > now && l.profile == offer.profile_id && same_account(&l.user, offer.user_id.as_deref().unwrap_or("")) && !l.device.is_empty() && l.device == phone.device() && (l.phone == id || offer.resume_token.as_deref().is_some_and(|t| same(t, &l.proof))));
        if let Some(l) = again {
            l.phone = id.into();
            l.await_launch(now);
            let key = l.key;
            return self.lent_ready(key, &offer, true);
        }
        let n = self.next_number();
        let called = someone(self.phones[id].called());
        self.pending = Some(Pending { n, phone: id.into(), offer, viewer, step: Step::Permit, code: String::new(), until: now, every: 1, misses: 0, word: false });
        self.core(json!({"do": "permit", "n": n, "name": called}));
    }
    pub(super) fn permitted(&mut self, n: u64, ok: bool) {
        let Some(p) = self.pending.as_mut().filter(|p| p.n == n && matches!(p.step, Step::Permit)) else { return };
        p.step = Step::Called;
        if !ok { return self.fail("The TV did not approve the profile change.") }
        self.call(Call::Capability(n), "GET", "/auth/device/capability", Value::Null, "");
    }
    /// The phone says it has: only the server's answer counts, but now is the time to ask.
    pub(super) fn approved(&mut self, id: &str, request: &str) {
        let now = self.now;
        let Some(p) = self.pending.as_mut().filter(|p| p.phone == id && p.offer.request_id == request && !p.code.is_empty()) else { return };
        if matches!(p.step, Step::Wait(_)) { p.step = Step::Wait(now) } else { p.word = true }
    }
    fn fail(&mut self, words: &str) {
        let Some(p) = self.pending.take() else { return };
        self.send(&p.phone, cancel(&p.offer.request_id, "handoff_failed", words));
    }
    fn withdraw(&mut self, code: &str) {
        if let Some(tv) = &self.tv { self.withdraw_at(tv.server.clone(), code); }
    }
    fn withdraw_at(&mut self, server: String, code: &str) {
        if !code.is_empty() { self.call_at(server, Call::Done, "POST", "/auth/device/cancel", json!({"device_code": code}), "") }
    }
    /// The phone cancelled, left, or offers something else.
    pub(super) fn abandon(&mut self) {
        let Some(p) = self.pending.take() else { return };
        if matches!(p.step, Step::Permit) { self.core(json!({"do": "unpermit"})) }
        self.withdraw(&p.code);
    }
    /// One at a time, and the newest: another phone hears that its own is over.
    pub(super) fn supersede(&mut self, by: &str) {
        if let Some(p) = self.pending.as_ref().filter(|p| p.phone != by) {
            let who = self.phones.get(by).map(|p| name(p.called(), 60)).filter(|n| !n.is_empty()).unwrap_or("Another device".into());
            let (phone, m) = (p.phone.clone(), cancel(&p.offer.request_id, "superseded", &format!("{who} started playing on this TV.")));
            if !by.is_empty() { self.send(&phone, m) }
        }
        self.abandon();
    }

    fn lent(&mut self, got: &Value) {
        let Some(p) = self.pending.take() else { return };
        let of = |key: &str| Some(word(&got["tokens"][key])).filter(|w| !w.is_empty()).unwrap_or_else(|| word(&got[key]));
        let (access, refresh, profile) = (of("access_token"), of("refresh_token"), word(&got["profile_id"]));
        let user = if got["tokens"]["user"].is_object() { &got["tokens"]["user"] } else { &got["user"] };
        let account = word(&user["id"]);
        let valid = crate::silo::token;
        if !valid(&access) || !valid(&refresh) || !got["profile_token"].as_str().is_some_and(valid)
            || got["temporary"] != true || profile != p.offer.profile_id || account.is_empty()
            || !same_account(&account, p.offer.user_id.as_deref().unwrap_or(""))
            || self.viewer() != Some(p.viewer.as_str()) {
            self.discard(got);
            return self.send(&p.phone, cancel(&p.offer.request_id, "handoff_failed", "The server did not approve the requested profile."));
        }
        let now = epoch();
        let Some(ends) = got["session_expires_at"].as_str().and_then(wire::seconds).filter(|ends| *ends > now) else {
            self.discard(got);
            return self.send(&p.phone, cancel(&p.offer.request_id, "handoff_failed", LATE));
        };
        // Someone may have started a title meanwhile.
        if let Some(m) = self.in_the_way(&p.phone, &p.offer) { self.discard(got); return self.send(&p.phone, m) }
        let Some(proof) = token() else {
            self.discard(got);
            return self.send(&p.phone, cancel(&p.offer.request_id, "handoff_failed", "The TV couldn't prepare this handoff."));
        };
        let key = self.next_number();
        let phone = &self.phones[&p.phone];
        let lent = Lent {
            key, viewer: p.viewer, profile: profile.clone(), called: name(p.offer.profile_name.as_deref().unwrap_or(""), 60), user: account, device: phone.device().into(), device_name: phone.called().into(), phone: p.phone.clone(),
            proof, until: self.now + Duration::from_secs((ends - now).clamp(0, 30 * DAY) as u64), ends: wire::time(ends), players: 0, unused: Some(self.now + UNUSED), after: None,
        };
        // The last one goes back, or once its player closes.
        if let Some(last) = self.current.take().filter(|last| self.lent.iter().any(|l| l.key == *last && l.players == 0)) { self.end(last, false) }
        let server = self.tv.as_ref().expect("viewer checked above").server.clone();
        self.core(json!({"do": "lend", "lent": key, "serverUrl": server, "accessToken": access, "refreshToken": refresh, "profileId": profile, "profileToken": got["profile_token"], "userId": lent.user, "username": user["username"]}));
        self.lent.push(lent);
        self.current = Some(key);
        self.lent_ready(key, &p.offer, false);
    }
    fn lent_ready(&mut self, key: u64, offer: &Offer, again: bool) {
        let Some(l) = self.lent.iter().find(|l| l.key == key) else { return };
        let phone = l.phone.clone();
        let proof = self.phones[&phone].has("resume_token").then_some(l.proof.as_str());
        let m = wire::ready(offer, &l.profile, &l.ends, again, proof);
        self.ready = Some(Ready { phone: phone.clone(), request: offer.request_id.clone(), profile: l.profile.clone(), lent: Some(key) });
        self.send(&phone, m);
    }
    /// An approved sign-in that isn't used is signed out at once.
    fn discard(&mut self, got: &Value) {
        if let Some(tv) = &self.tv { self.discard_at(tv.server.clone(), got); }
    }
    fn discard_at(&mut self, server: String, got: &Value) {
        let token = Some(word(&got["tokens"]["access_token"])).filter(|t| !t.is_empty()).unwrap_or_else(|| word(&got["access_token"]));
        if crate::silo::token(&token) { self.call_at(server, Call::Done, "POST", "/auth/logout", Value::Null, &token) }
    }

    /// A player opened or closed that plays with it.
    pub(super) fn played(&mut self, key: u64, opened: bool) {
        let after = self.now + AFTER;
        let Some(l) = self.lent.iter_mut().find(|l| l.key == key) else { return };
        if opened { l.players += 1; l.started() }
        else {
            l.players = l.players.saturating_sub(1);
            // The previous player can close while the next title is still loading.
            if l.players == 0 && !self.starting.as_ref().is_some_and(|s| s.lent == Some(key)) {
                l.after = Some(after);
            }
        }
    }
    /// The server takes it no more, or its time is over.
    pub(super) fn expire(&mut self, key: u64) {
        let Some(l) = self.lent.iter().find(|l| l.key == key) else { return };
        let (phone, plays) = (l.phone.clone(), l.players > 0);
        self.send(&phone, error("temporary_session_expired", "The phone profile session expired."));
        self.end(key, plays);
    }
    /// Signed out. `stop`: its film too.
    pub(super) fn end(&mut self, key: u64, stop: bool) {
        if self.starting.as_ref().is_some_and(|s| s.lent == Some(key)) { self.cancel_start(); }
        self.lent.retain(|l| l.key != key);
        if self.current == Some(key) { self.current = None }
        if self.ready.as_ref().is_some_and(|r| r.lent == Some(key)) { self.ready = None }
        self.core(json!({"do": "end", "lent": key, "stop": stop}));
    }

    pub(super) fn handoffs(&self) -> impl Iterator<Item = Instant> + '_ {
        let wait = self.pending.as_ref().and_then(|p| if let Step::Wait(at) = p.step { Some(at) } else { None });
        wait.into_iter().chain(self.lent.iter().flat_map(|l| [Some(l.until), l.unused, l.after].into_iter().flatten()))
    }
    pub(super) fn tick_handoffs(&mut self) {
        let now = self.now;
        if let Some(p) = self.pending.as_mut().filter(|p| matches!(p.step, Step::Wait(at) if at <= now)) {
            let (n, code, late) = (p.n, p.code.clone(), now >= p.until);
            p.step = Step::Called;
            if late { self.withdraw(&code); self.fail(LATE) } else { self.call(Call::Poll(n), "POST", "/auth/device/poll", json!({"device_code": code}), "") }
        }
        for key in self.lent.iter().map(|l| l.key).collect::<Vec<_>>() {
            let Some(l) = self.lent.iter().find(|l| l.key == key) else { continue };
            if l.until <= now { self.expire(key) }
            else if l.unused.is_some_and(|at| at <= now) {
                let phone = l.phone.clone();
                self.send(&phone, error("launch_timeout", "Nothing was played on the TV in time. Try again."));
                self.end(key, false);
            }
            else if l.after.is_some_and(|at| at <= now) { self.end(key, false) }
        }
    }
}
/// Without saying by its time how much of it was right.
fn same(a: &str, b: &str) -> bool { a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |d, (a, b)| d | (a ^ b)) == 0 }
