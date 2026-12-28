//! One Silo group can span two successive episodes. A TV can reach
//! the next one itself, or follow a yield/restore from another screen.
use super::{Desk, Devices, Play, Viewer, Value, id, json, text, valid_id};
use super::super::desk::Sleep;

const GAP: u64 = 20_000;

#[derive(Default)]
pub(super) struct Episodes {
    until: Option<u64>,
    follow: Option<Follow>,
    pub(super) left: Option<u64>,
}

struct Follow {
    operation: String,
    until: u64,
    stopped: bool,
    sleep: Sleep,
    count: u64,
    series: String,
    closing: u64,
}

impl Devices {
    pub fn advancing(&mut self, now: u64, play: &Play) {
        let Some(v) = self.viewer.as_mut().filter(|v| self.visible && v.grouped() && v.fresh(now) &&
            play.open["kind"] == "Episode" && v.matches(play)) else { return };
        v.abandon_presses();
        v.episodes.until = Some(now + GAP);
        v.sync = None;
        v.fresh = None;
    }

    pub fn opening(&mut self, now: u64, p: &mut Play, desk: &mut Desk) {
        let Some(v) = &mut self.viewer else { return };
        v.episodes.left = None;
        if !v.matches(p) || p.open["kind"] != "Episode" {
            v.episodes = Episodes::default();
            return
        }
        let command = v.work.as_ref().and_then(|w| w.restoring_episode(text(&p.open["remote"]["id"])));
        let Some(c) = command else { v.episodes.follow = None; return };
        if let Some(f) = v.episodes.follow.as_ref().filter(|f| f.operation == c["operation_id"] && now < f.until && f.stopped) {
            desk.sleep = f.sleep;
            p.open["count"] = f.count.into();
        }
    }
}

impl Viewer {
    /// Silo expects silence while loading. Resume on the first
    /// actual picture, a departure, or the end of Silo's membership window.
    pub(super) fn between_episodes(&mut self, now: u64, play: Option<&Play>, desk: &Desk) -> bool {
        let Some(until) = self.episodes.until else { return false };
        let loading = match play {
            Some(p) => !p.started && !p.finished() && p.open["goes_on"] == true && self.matches(p),
            None => desk.close_at.is_some_and(|at| at > now),
        };
        if loading && now < until { self.schedule(until); return true }
        self.episodes.until = None;
        self.sync = None;
        self.fresh = None;
        self.follow.hold(now);
        self.due = now;
        false
    }
}

impl Episodes {
    pub(super) fn follow(&mut self, c: &Value, now: u64, play: &Play, desk: &Desk) -> bool {
        let operation = text(&c["operation_id"]);
        if !valid_id(operation) { return false }
        let mut series = id(&play.watch["series_id"]);
        if series.is_empty() { series = id(&play.open["series_id"]) }
        if !valid_id(&series) || !play.follows_group(desk, now) {
            // Let this TV finish its episode under its own timer or
            // accessibility settings while the other screens move on.
            self.left = Some(play.who.n);
            self.follow = None;
            return false
        }
        self.follow = Some(Follow { operation:operation.into(), until:now + GAP, stopped:false,
            sleep:desk.sleep, count:play.open["count"].as_u64().unwrap_or_default().saturating_add(1),
            series, closing:play.who.n });
        true
    }
    pub(super) fn stopped(&mut self, c: &Value) {
        if let Some(f) = self.follow.as_mut().filter(|f| f.operation == c["operation_id"] && c["operation_action"] == "next") {
            f.stopped = true;
        }
    }
    pub(super) fn replacing(&mut self, c: &Value, n: u64) {
        if let Some(f) = self.follow.as_mut().filter(|f| f.operation == c["operation_id"] && c["operation_action"] == "next") {
            f.closing = n;
        }
    }
    /// A second Next may overtake a pending start. Let its late session
    /// close and the player return before opening the replacement.
    pub(super) fn waiting(&self, desk: &Desk, free: bool, play: Option<&Play>) -> bool {
        self.follow.as_ref().is_some_and(|f| !free || desk.closing(f.closing) ||
            play.is_some_and(|p| p.who.n == f.closing && p.finished()))
    }
    pub(super) fn episode(&self) -> Value {
        json!({"series":self.follow.as_ref().map(|f| &f.series)})
    }
    pub(super) fn may_restore(&self, c: &Value, now: u64) -> bool {
        c["action"] == "restore" && self.follow.as_ref().is_some_and(|f| f.stopped && f.operation == c["operation_id"]
            && now < f.until && f.sleep.at.is_none_or(|at| at > now))
    }
}
