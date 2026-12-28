//! A response belongs to a server command, never simply to the current
//! player. In particular, do not acknowledge a move on a successful HTTP
//! start, or a yield when the viewer has merely seen the player close.
use super::*;

pub(super) struct Work {
    command: Value,
    stage: Stage,
}
enum Stage {
    Catalog,
    Opening(u64),
    Stopping { n: u64, sample: Value, receipt: Option<bool> },
    Applying { n: u64, since: u64 },
}
impl Work {
    fn is(&self, id: &str) -> bool { self.command["id"] == id }
    pub(super) fn restoring_episode(&self, id: &str) -> Option<&Value> {
        (self.is(id) && matches!(self.stage, Stage::Catalog) && self.command["operation_action"] == "next"
            && action(&self.command) == "restore").then_some(&self.command)
    }
    fn expires(&self) -> u64 { deadline(&self.command) }
}
fn deadline(c: &Value) -> u64 { c["expires_at_ms"].as_u64().unwrap_or_default() }
fn action(c: &Value) -> &str { text(&c["action"]) }
fn due(c: &Value) -> u64 { c["execute_at_ms"].as_u64().unwrap_or_default() }
fn waiting(c: &Value, server: u64) -> bool { deadline(c) > server && valid_id(text(&c["id"])) }
fn stopping(c: &Value) -> bool { matches!(action(c), "yield" | "stop") }

impl Viewer {
    fn commanded(&self, id: &str) -> bool {
        list(&self.snapshot["commands"]).iter().any(|c| c["id"] == id)
    }
    pub(super) fn ready(&self, now: u64, id: &str) -> bool {
        self.fresh(now) && self.commanded(id) && self.work.as_ref().is_some_and(|w|
            w.is(id) && matches!(w.stage, Stage::Catalog) && w.expires() > self.clock.server(now)
                && (w.command["operation_action"] != "next" || self.episodes.may_restore(&w.command, now)))
    }
    pub(super) fn failed(&mut self, now: u64, id: &str) {
        if let Some(w) = self.work.take_if(|w| w.is(id) && matches!(w.stage, Stage::Catalog)) {
            self.reply(now, &w.command, "failed", None);
        }
    }
    pub(super) fn stopped(&mut self, n: u64, session: &str, success: bool) {
        if let Some(Work { stage:Stage::Stopping { n:owner, sample, receipt }, .. }) = &mut self.work {
            if n == *owner && sample["session_id"] == session { *receipt = Some(success) }
        }
    }
    pub(super) fn cancel_open(&self, play: Option<&mut Play>, desk: &mut Desk, now: u64) {
        if let Some(Work { command, stage:Stage::Opening(_) | Stage::Catalog }) = &self.work {
            if let Some(p) = play.filter(|p| p.open["remote"]["id"] == command["id"]) { p.leave(desk, now, None) }
        }
    }
    pub(super) fn withdraw(&mut self) {
        if self.work.as_ref().is_some_and(|w| matches!(w.stage, Stage::Catalog | Stage::Opening(_))) {
            self.work = None;
        }
        self.abandon_presses();
    }
    pub(super) fn expire_work(&mut self, now: u64, play: Option<&mut Play>, desk: &mut Desk) {
        if self.work.as_ref().is_some_and(|w| w.expires() <= self.clock.server(now)) {
            self.cancel_open(play, desk, now);
            self.work = None;
        }
    }
    fn reply(&mut self, now: u64, command: &Value, result: &'static str, sample: Option<&Value>) {
        if !waiting(command, self.clock.server(now)) { return }
        let id = text(&command["id"]);
        if self.sent.iter().any(|(key, ..)| key == id) { return }
        let mut body = json!({"command_id":id, "result":result});
        if let Some(sample) = sample {
            for field in ["session_id", "position", "sampled_at_ms"] {
                if !sample[field].is_null() { body[field] = sample[field].clone() }
            }
        }
        self.completed(&command["operation_id"]);
        let expires = deadline(command);
        self.sent.push_back((id.into(), body.clone(), expires));
        self.queue(now, Route::Responses, body, expires);
    }
    fn complete(&mut self, now: u64, work: &Work, play: Option<&Play>, desk: &Desk) -> bool {
        let c = &work.command;
        let sample = self.sample(now, play);
        match &work.stage {
            Stage::Catalog => return false,
            Stage::Opening(n) => {
                if let Some(p) = play.filter(|p| p.who.n == *n && p.open["remote"]["id"] == c["id"]) {
                    let Some(s) = sample.as_ref().filter(|_| p.started && !p.unsettled()) else { return false };
                    let exact = s["content_id"] == c["content_id"] && s["file_id"] == c["file_id"] &&
                        p.active.as_ref().is_some_and(|a| a.attempt == c["playback_attempt_id"]);
                    if exact && paused(s) == paused(c) {
                        self.reply(now, c, "started", Some(s));
                        return true
                    }
                    // Silo cannot count a player that did not present its exact order.
                    return false
                }
                if desk.closing(*n) { return false }
            }
            Stage::Stopping { n, sample, receipt } => {
                if desk.closing(*n) { return false }
                if *receipt == Some(true) {
                    self.episodes.stopped(c);
                    self.reply(now, c, "ended", Some(sample));
                    return true
                }
            }
            Stage::Applying { n, since } => {
                if let Some(p) = play.filter(|p| p.who.n == *n && sample.as_ref().is_some_and(|s| wire::mounted(c,s))) {
                    if !p.started || p.unsettled() || p.last_sample() < *since { return false }
                    let actual = sample.as_ref().unwrap();
                    let at = ms(c).unwrap_or_default().saturating_add(if paused(c) { 0 } else { now.saturating_sub(*since) });
                    if paused(c) != paused(actual) || action(c) == "seek" && p.place(now).abs_diff(at) > 1500 { return false }
                    self.reply(now, c, "applied", Some(actual));
                    self.follow.hold(now);
                    return true
                }
            }
        }
        self.reply(now, c, "failed", None);
        true
    }

    pub(super) fn commands(&mut self, now: u64, free: bool, mut play: Option<&mut Play>, desk: &mut Desk) {
        let server = self.clock.server(now);
        self.sent.retain(|(_,_,until)| *until > server);
        self.expire_work(now, play.as_deref_mut(), desk);
        let incoming = list(&self.snapshot["commands"]);
        if let Some(w) = &self.work {
            if !self.commanded(text(&w.command["id"])) {
                // A remove may replace a start with a stop for the very session
                // being opened. Let that stop own the final sample and reply.
                let replaced = self.sample(now, play.as_deref()).is_some_and(|s| incoming.iter().any(|c|
                    stopping(c) && waiting(c, server) && wire::mounted(c, &s)));
                if !replaced {
                    if let Stage::Opening(n) = w.stage { self.episodes.replacing(&w.command, n) }
                    self.cancel_open(play.as_deref_mut(), desk, now)
                }
                self.work = None;
            }
        }
        if let Some(mut work) = self.work.take() {
            if matches!(work.stage, Stage::Catalog) {
                if let Some(p) = play.as_ref() {
                    if p.open["remote"]["id"] == work.command["id"] { work.stage = Stage::Opening(p.who.n) }
                    else { self.reply(now, &work.command, "failed", None); return }
                }
            }
            if !self.complete(now, &work, play.as_deref(), desk) { self.work = Some(work) }
            return
        }
        let command = incoming.iter().filter(|c| waiting(c, server) && !self.sent.iter().any(|(id, ..)| c["id"] == *id))
            .min_by_key(|c| (!stopping(c), due(c), deadline(c))).cloned();
        if let Some(c) = command {
            if due(&c) > server {
                self.schedule(now.saturating_add(due(&c) - server).min(now + 1000));
                return
            }
            self.act(now, free, play, desk, c);
            return
        }
        // Never undo a commanded seek by chasing what the other screen did
        // before it. This includes a response currently on its way.
        if !incoming.is_empty() || !self.grouped() || now < self.correction || self.steering() { return }
        let Some(p) = play.filter(|p| p.started && !p.unsettled() && !p.finished()) else { return };
        let Some(sample) = self.sample(now, Some(p)) else { return };
        if !self.me().is_some_and(|me| wire::mounted(me, &sample)) { return }
        let end = p.order.as_ref().and_then(|o| o.duration_ms);
        if let Some(target) = self.follow.target(now, server, &sample, end) {
            if p.seek(desk, now, target).is_ok() { self.correction = now + 2500 }
        }
    }

    fn act(&mut self, now: u64, free: bool, play: Option<&mut Play>, desk: &mut Desk, c: Value) {
        let operation = text(&c["operation_action"]);
        let allowed = self.support.is_some_and(|s| s.allows(operation));
        if action(&c) == "offer" {
            let yes = allowed && free && play.is_none() && desk.close_at.is_none();
            return self.reply(now, &c, if yes { "ready" } else { "declined" }, None)
        }
        if matches!(action(&c), "start" | "restore") {
            if operation == "next" {
                if !self.episodes.may_restore(&c, now) { return self.reply(now, &c, "failed", None) }
                if self.episodes.waiting(desk, free, play.as_deref()) { self.schedule(now + 100); return }
            }
            if let Some(mut start) = wire::start(&c).filter(|_| allowed && free && play.is_none() && desk.close_at.is_none()) {
                if operation == "next" { start["episode"] = self.episodes.episode() }
                self.page(desk, json!({"task":"open","id":c["id"],"start":start}));
                self.work = Some(Work { command:c, stage:Stage::Catalog });
                return
            }
            return self.reply(now, &c, "failed", None)
        }
        let sample = self.sample(now, play.as_deref());
        let follows = operation == "next" && action(&c) == "yield";
        // Autoplay may win the race. Reporting failure for an old episode
        // would eject this screen even when it reached the new one itself.
        if follows && sample.as_ref().is_none_or(|s| s["session_id"] != c["session_id"]) { return }
        let Some((p, sample)) = play.zip(sample).filter(|(_, s)| wire::mounted(&c,s)) else {
            return self.reply(now, &c, "failed", None)
        };
        let n = p.who.n;
        if stopping(&c) {
            if follows && p.extras["plays_on"].is_null() && p.extras["all"] != true {
                self.schedule(now + 100);
                return
            }
            if follows && (!allowed || !self.episodes.follow(&c, now, p, desk)) {
                return self.reply(now, &c, "failed", None)
            }
            p.end_here(desk, now);
            self.work = Some(Work { command:c, stage:Stage::Stopping { n, sample, receipt:None } });
            return
        }
        if !allowed || !matches!(action(&c), "play" | "pause" | "seek") || !c["paused"].is_boolean() {
            return self.reply(now, &c, "failed", None)
        }
        if self.local(&c["operation_id"]) {
            let reached = paused(&c) == paused(&sample) && (action(&c) != "seek" ||
                ms(&c).is_some_and(|target| target.abs_diff(p.place(now)) <= 1500));
            return self.reply(now, &c, if reached { "applied" } else { "failed" }, Some(&sample))
        }
        if !p.started || p.unsettled() { self.schedule(now + 100); return }
        if action(&c) == "seek" {
            let Some(target) = ms(&c) else { return self.reply(now, &c, "failed", None) };
            if p.seek(desk, now, target).is_err() { return self.reply(now, &c, "failed", None) }
        }
        if paused(&c) != paused(&sample) {
            desk.player(if paused(&c) { spool_handoff::Command::Pause } else { spool_handoff::Command::Resume });
        } else if action(&c) != "seek" {
            return self.reply(now, &c, "applied", Some(&sample))
        }
        self.follow.hold(now);
        self.work = Some(Work { command:c, stage:Stage::Applying { n, since:now } });
    }
}
