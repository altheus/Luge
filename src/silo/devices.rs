//! Silo's server-coordinated playback between ordinary logins on the same
//! profile. Never use a temporary session or the pairing state of a LAN phone.
//! All time is from the core's monotonic clock. The player supplies real
//! samples and the server supplies the deadlines.
mod commands;
mod group;
mod episodes;
mod operations;
mod timeline;
pub(super) mod wire;

use super::{desk::Desk, id, list, parts::Parts, play::Play, text, valid_id, yes};
use serde_json::{json, Value};
use spool_handoff::State;
use std::collections::VecDeque;
use timeline::{Clock, Follow};
use wire::{device, group, ms, paused, Route, Support};

#[derive(Default)]
pub(super) struct Devices {
    viewer: Option<Viewer>,
    visible: bool,
    free: bool,
    sharing: Option<String>,
}

struct Flight {
    id: u64,
    route: Route,
    sent: u64,
    wait: bool,
    body: Value,
}

struct Delivery { route: Route, body: Value, due: u64, attempts: u32, expires: u64 }

#[derive(Default)]
struct Viewer {
    epoch: u64,
    user: String,
    profile: String,
    server: String,
    support: Option<Support>,
    disabled: bool,
    clock: Clock,
    snapshot: Value,
    fresh: Option<u64>,
    follow: Follow,
    controls: group::Controls,
    episodes: episodes::Episodes,
    serial: u64,
    sync: Option<Flight>,
    writing: Option<Flight>,
    queue: VecDeque<Delivery>,
    sent: VecDeque<(String, Value, u64)>,
    pending: Vec<(String, u64)>,
    work: Option<commands::Work>,
    sample: Value,
    sampled: u64,
    was_loading: bool,
    due: u64,
    retries: u32,
    wake: Option<u64>,
    correction: u64,
}

impl Devices {
    pub fn foreground(&mut self, now: u64, visible: bool, free: bool) {
        self.free = free;
        if self.visible == visible { return }
        self.visible = visible;
        if let Some(v) = &mut self.viewer {
            // Let an existing HTTP call return. No answer from before the app
            // was hidden can act as a fresh invitation on the way back.
            v.sync = None;
            v.fresh = None;
            v.episodes = Default::default();
            v.follow.hold(now);
            v.due = now;
            v.wake = visible.then_some(now);
        }
    }
    pub fn tell(&mut self, now: u64, message: &Value, play: &mut Option<Play>, desk: &mut Desk) -> Value {
        let epoch = message["epoch"].as_u64().unwrap_or_default();
        let kind = text(&message["do"]);
        if kind == "viewer" {
            if let Some(v) = &self.viewer { v.cancel_open(play.as_mut(), desk, now) }
            let (user, profile, server) = (id(&message["user"]), id(&message["profile"]), text(&message["server"]));
            self.viewer = (epoch > 0 && valid_id(&user) && valid_id(&profile) && !server.is_empty() && !yes(&message["temporary"]))
                .then(|| Viewer { epoch, user, profile, server: server.into(), ..Viewer::default() });
            return Value::Null
        }
        let Some(v) = self.viewer.as_mut().filter(|v| v.epoch == epoch && !v.disabled) else { return Value::Null };
        match kind {
            "deviceAnswer" => v.answer(desk, now, self.visible, message),
            "deviceReady" => return Value::Bool(self.visible && self.free && play.is_none() && v.ready(now, text(&message["id"]))),
            "deviceFailed" => v.failed(now, text(&message["id"])),
            "deviceMenu" if self.visible => return v.menu(now),
            "deviceOperation" if self.visible => return Value::Bool(v.operation(now, message)),
            _ => {}
        }
        Value::Null
    }
    pub fn stopped(&mut self, n: u64, session: &str, success: bool) {
        if let Some(v) = self.viewer.as_mut() { v.stopped(n, session, success) }
    }
    pub fn tick(&mut self, now: u64, mut play: Option<&mut Play>, desk: &mut Desk) {
        let mut order = None;
        if play.as_ref().is_some_and(|p| p.in_room()) {
            if let Some(v) = self.viewer.as_mut() { v.wake = None; }
            order = play.as_ref().map(|p| p.order_id.as_str());
        } else if let Some(v) = self.viewer.as_mut() {
            v.wake = None;
            if self.visible && !v.disabled {
                v.tick(now, self.free, play.as_deref_mut(), desk);
                order = play.as_ref().filter(|p| v.sharing(now, p)).map(|p| p.order_id.as_str());
            } else {
                v.cancel_open(play.as_deref_mut(), desk, now);
                if v.disabled && self.visible { v.steer(now, play.as_deref_mut(), desk) }
                else { v.withdraw() }
            }
        }
        if self.sharing.as_deref() != order {
            self.sharing = order.map(str::to_owned);
            desk.out.push_back(super::desk::Out::Group(self.sharing.clone()));
        }
    }
    pub fn next(&self) -> Option<u64> { self.viewer.as_ref()?.wake }
}

impl Viewer {
    fn page(&self, desk: &mut Desk, mut data: Value) {
        data["is"] = "devices".into();
        data["epoch"] = self.epoch.into();
        desk.page(data)
    }

    fn http(&mut self, now: u64, desk: &mut Desk, route: Route, body: Value) -> Flight {
        self.serial += 1;
        self.page(desk, json!({"task":"request","route":route,"body":body,"id":self.serial}));
        Flight { id:self.serial, route, sent:now, wait:body["wait_ms"].as_u64().unwrap_or(0) > 0, body }
    }
    fn matches(&self, play: &Play) -> bool {
        !play.who.temporary && play.who.server == self.server && play.who.profile == self.profile &&
            self.user == play.open["user"] && matches!(text(&play.open["kind"]), "Movie" | "Episode") &&
            Parts::of(&play.watch, &play.file).is_none()
    }
    fn sample(&self, now: u64, play: Option<&Play>) -> Option<Value> {
        let play = play.filter(|p| self.matches(p) && self.episodes.left != Some(p.who.n))?;
        let active = play.active.as_ref()?;
        let file = active.file();
        if !wire::file_id(&file) { return None }
        let mut sample = json!({"session_id":active.session(), "content_id":play.open["item"], "file_id":file,
            "position":play.seconds(now), "paused":play.sampled_pause()});
        if let Some(index) = play.sound { sample["audio_track_id"] = wire::track(&file, "audio", index).into() }
        match play.subtitle {
            Some(index) => sample["subtitle_track_id"] = wire::track(&file, "subtitle", index).into(),
            None if play.order.is_some() => sample["subtitles_off"] = true.into(),
            None => {}
        }
        if self.support.is_some_and(|s| s.samples) && self.snapshot["server_ms"].is_u64() {
            sample["sampled_at_ms"] = self.clock.server(now).into();
        }
        Some(sample)
    }

    fn me(&self) -> Option<&Value> { device(&self.snapshot, text(&self.snapshot["self_id"])) }
    fn grouped(&self) -> bool { self.me().is_some_and(|me| !group(me).is_empty()) }
    fn fresh(&self, now: u64) -> bool { self.fresh.is_some_and(|at| now.saturating_sub(at) < 15_000) }
    fn schedule(&mut self, at: u64) { self.wake = Some(self.wake.map_or(at, |old| old.min(at))) }
    fn queue(&mut self, now: u64, route: Route, body: Value, expires: u64) {
        let delivery = Delivery { route, body, due:now, attempts:0, expires };
        if route == Route::Responses && self.writing.is_none() { self.queue.push_front(delivery) }
        else { self.queue.push_back(delivery) }
    }
    fn tick(&mut self, now: u64, free: bool, mut play: Option<&mut Play>, desk: &mut Desk) {
        if self.support.is_none() {
            if self.sync.is_none() {
                if now >= self.due { self.sync = Some(self.http(now, desk, Route::Capabilities, Value::Null)) }
                else { self.schedule(self.due) }
            }
            return
        }
        if self.between_episodes(now, play.as_deref(), desk) { return }
        if self.fresh(now) { self.commands(now, free, play.as_deref_mut(), desk) }
        else if self.work.is_some() { self.expire_work(now, play.as_deref_mut(), desk) }

        self.steer(now, play.as_deref_mut(), desk);
        if self.writing.is_none() {
            let time = self.clock.server(now);
            self.queue.retain(|d| d.expires > time);
            if let Some(d) = self.queue.front() {
                if d.due <= now { self.writing = Some(self.http(now, desk, d.route, d.body.clone())) }
                else { self.schedule(d.due) }
            }
        }
        let play = play.as_deref().filter(|p| !p.finished());
        let sample = self.sample(now, play).unwrap_or_default();
        let loading = play.is_some_and(|p| !p.started || p.state == State::Buffering || p.busy()) && !sample.is_null();
        let elapsed = now.saturating_sub(self.sampled);
        let change = self.was_loading != loading || ["session_id","file_id","content_id","paused","audio_track_id","subtitle_track_id","subtitles_off"]
            .iter().any(|key| self.sample[*key] != sample[*key]) ||
            ms(&sample).zip(ms(&self.sample)).is_some_and(|(at, old)| {
                let elapsed = if paused(&sample) || self.was_loading { 0 } else { elapsed };
                old.saturating_add(elapsed).abs_diff(at) >= 450
            });
        let urgent = self.retries == 0 && (change || loading && elapsed >= 500);
        // Interrupt one long poll with a prompt report. A late reply cannot
        // replace it, and the next request can wait only after that report.
        if urgent && self.sync.as_ref().is_some_and(|f| f.wait) { self.sync = None }
        if self.sync.is_none() && (urgent || now >= self.due) {
            let revision = self.snapshot["revision"].as_u64().unwrap_or(0);
            let wait = if urgent || self.fresh.is_none() || self.retries != 0 { 0 }
                else if loading || self.grouped() || self.work.is_some() { 350 }
                else if sample.is_null() { 7500 } else { 2000 };
            // Silo currently has no webOS platform value. It uses the same TV
            // category as the LAN receiver, with the actual platform in name.
            let mut body = json!({"name":"LG webOS TV","platform":"roku","revision":revision,"wait_ms":wait});
            if !sample.is_null() {
                let same = elapsed < 200 && !change && timeline::same_projection(&self.sample, &sample, elapsed);
                if !same { self.sampled = now; self.sample = sample; }
                for (key, value) in self.sample.as_object().into_iter().flatten() {
                    if key != "file_id" { body[key] = value.clone() }
                }
            } else { self.sampled = now; self.sample = Value::Null; }
            self.was_loading = loading;
            self.sync = Some(self.http(now, desk, Route::Sync, body));
        }
        if self.sync.is_none() { self.schedule(self.due) }
        if loading && now < self.sampled + 500 { self.schedule(self.sampled + 500) }
        if self.work.is_some() || self.grouped() { self.schedule(now + 250) }
    }
}

// HTTP replies arrive through the viewer's token refresh path. Each answer
// belongs to a single in-flight call and sign-in, even on reconnect.
impl Viewer {
    fn answer(&mut self, desk: &mut Desk, now: u64, visible: bool, message: &Value) {
        let Some(id) = message["id"].as_u64() else { return };
        let Some(sent) = self.sync.take_if(|f| f.id == id).or_else(|| self.writing.take_if(|f| f.id == id)) else { return };
        let status = message["status"].as_u64().unwrap_or(0);
        let body = &message["data"];
        let transient = matches!(status, 0 | 408 | 429 | 500..=599);
        if matches!(status, 401 | 403) || status == 404 && matches!(sent.route, Route::Sync | Route::Capabilities) {
            self.disabled = true;
            return
        }
        let ok = status == 200 && wire::valid_snapshot(body);
        let writing = matches!(sent.route, Route::Responses | Route::Operations);
        if writing {
            if let Some(first) = self.queue.front_mut().filter(|d| d.body == sent.body) {
                if (transient || status == 200 && !ok) && first.attempts < 5 {
                    first.due = now + (250 << first.attempts);
                    first.attempts += 1;
                } else {
                    self.queue.pop_front();
                    if !ok && sent.route == Route::Operations {
                        if !matches!(status, 404 | 408 | 429 | 500..=599 | 0) { self.completed(&sent.body["id"]); }
                        self.pending.retain(|(op, _)| op != &sent.body["id"]);
                        self.notice(desk, "Playback changed. Choose a screen again.");
                    }
                }
            }
            // Refresh even on a stale selection or a missing command.
            self.due = now;
            if self.sync.as_ref().is_some_and(|s| s.wait) { self.sync = None }
        }
        if !visible { return }
        if sent.route == Route::Capabilities && status == 200 {
            self.support = Support::read(body);
            self.disabled = self.support.is_none();
            self.due = now;
            self.retries = 0;
            return
        }
        if !ok {
            if !writing {
                self.retries = (self.retries + 1).min(6);
                self.due = now + (500 << (self.retries - 1));
            }
            return
        }
        if !writing {
            self.retries = 0;
            // Do not spin if the server doesn't honour a long wait.
            self.due = now.max(sent.sent + 150);
        }
        if self.snapshot.is_object() {
            if self.snapshot["self_id"] != body["self_id"] {
                if writing { return }
                self.clock = Clock::default();
                self.follow = Follow::default();
                self.episodes = Default::default();
                self.queue.clear();
                self.writing = None;
                self.pending.clear();
                self.sent.clear();
            } else if (body["revision"].as_u64(), body["server_ms"].as_u64()) <
                      (self.snapshot["revision"].as_u64(), self.snapshot["server_ms"].as_u64()) { return }
        }
        self.clock.record(sent.sent, now, body["server_ms"].as_u64().unwrap(), sent.wait);
        self.snapshot = body.clone();
        self.fresh = Some(now);
        self.follow.update(body, now);
        self.results(now, desk);
    }

    fn notice(&self, desk: &mut Desk, words: &'static str) {
        self.page(desk, json!({"task":"notice","words":words}));
    }
}
