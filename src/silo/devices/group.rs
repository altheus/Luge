//! A press from a group member is an operation on the leader. A command
//! from the server reaches the player directly, never back through here.
use super::*;

const REACH: u64 = 2500;
const SETTLE: u64 = 20000;

struct Press {
    order: String,
    group: String,
    action: &'static str,
    position: Option<f64>,
}
struct Sent {
    press: Press,
    id: String,
    until: u64,
    accepted: bool,
}
#[derive(Default)]
pub(super) struct Controls {
    waiting: VecDeque<Press>,
    sent: Option<Sent>,
    // If a server processed a press but the network lost the answer, a
    // delayed command must not seek back to the same point a second time.
    local: VecDeque<String>,
}

impl Devices {
    pub fn press(&mut self, now: u64, p: &Play, message: &Value) -> bool {
        let Some(v) = self.viewer.as_mut().filter(|v| self.visible && v.sharing(now, p)) else { return false };
        let Some(me) = v.me() else { return false };
        let group = group(me);
        // A leader can take several seconds to answer. Toggle the most recent
        // request for this film and group, without predicting its next sample.
        let wants_pause = || v.controls.waiting.iter().rev()
            .chain(v.controls.sent.iter().map(|sent| &sent.press))
            .find(|last| last.order == p.order_id && last.group == group && last.position.is_none())
            .map_or_else(|| p.wants_pause(), |last| last.action == "pause");
        let (action, position) = match text(&message["name"]) {
            "pause" => ("pause", None),
            "play" => ("play", None),
            "play_pause" => (if wants_pause() { "play" } else { "pause" }, None),
            "seek" => {
                let Some(seconds) = super::super::num(&message["seconds"]) else { return false };
                ("seek", Some(seconds.max(0.0)))
            }
            _ => return false,
        };
        let press = Press { order:p.order_id.clone(), group:group.into(), action, position };
        v.controls.waiting.retain(|prev| prev.position.is_some() != position.is_some());
        v.controls.waiting.push_back(press);
        true
    }
}

impl Viewer {
    pub(super) fn sharing(&self, now: u64, p: &Play) -> bool {
        if self.disabled || !self.support.is_some_and(|s| s.groups) || !self.fresh(now) || !p.started || p.finished() { return false }
        let Some(me) = self.me().filter(|d| !group(d).is_empty()) else { return false };
        self.sample(now, Some(p)).is_some_and(|s| wire::mounted(me, &s))
    }
    fn source<'a>(&'a self, p: &Play, press: &Press) -> Option<&'a Value> {
        let me = self.me().filter(|m| group(m) == press.group)?;
        let leader = list(&self.snapshot["devices"]).iter().find(|d|
            group(d) == press.group && d["leader"] == true && !text(&d["session_id"]).is_empty()).unwrap_or(me);
        // Group members may be on successive episodes or different cuts.
        if press.position.is_some() && (leader["content_id"] != p.open["item"] || leader["file_id"] != me["file_id"]) { return None }
        Some(leader)
    }
    pub(super) fn steering(&self) -> bool { self.controls.sent.is_some() || !self.controls.waiting.is_empty() }
    pub(super) fn abandon_presses(&mut self) {
        if let Some(sent) = self.controls.sent.take() { self.retire(&sent.id) }
        self.controls.waiting.clear();
    }
    pub(super) fn local(&self, op: &Value) -> bool { self.controls.local.iter().any(|id| op == id) }
    pub(super) fn completed(&mut self, op: &Value) {
        if self.controls.sent.as_ref().is_some_and(|s| op == &s.id) { self.controls.sent = None }
    }
    fn retire(&mut self, op: &str) {
        self.writing.take_if(|f| f.route == Route::Operations && f.body["id"] == op);
        self.queue.retain(|d| d.route != Route::Operations || d.body["id"] != op);
    }
    fn here(&mut self, now: u64, p: &mut Play, desk: &mut Desk, press: &Press) {
        if p.order_id != press.order || p.finished() { return }
        self.follow.hold(now);
        self.correction = now + 5000;
        p.command(desk, now, &json!({"name":press.action,"seconds":press.position}));
    }
    pub(super) fn steer(&mut self, now: u64, play: Option<&mut Play>, desk: &mut Desk) {
        let Some(p) = play.filter(|p| !p.finished()) else {
            if let Some(sent) = self.controls.sent.take() { self.retire(&sent.id) }
            self.controls.waiting.clear();
            return
        };
        if let Some(mut sent) = self.controls.sent.take() {
            let op = list(&self.snapshot["operations"]).iter().find(|o| o["id"] == sent.id);
            let commanded = list(&self.snapshot["commands"]).iter().any(|c| c["operation_id"] == sent.id);
            if !sent.accepted && (op.is_some() || commanded) {
                sent.accepted = true;
                sent.until = now + SETTLE;
            }
            if p.order_id != sent.press.order || op.is_some_and(|o| o["status"] != "pending") && !commanded {
                self.retire(&sent.id);
            } else if now >= sent.until || self.disabled {
                self.retire(&sent.id);
                if !sent.accepted {
                    self.here(now, p, desk, &sent.press);
                    self.controls.local.push_back(sent.id);
                    if self.controls.local.len() > 16 { self.controls.local.pop_front(); }
                }
            } else {
                self.schedule(sent.until);
                self.controls.sent = Some(sent);
                return
            }
        }
        while let Some(press) = self.controls.waiting.pop_front() {
            if p.order_id != press.order { continue }
            let Some(source) = self.source(p, &press).filter(|_| self.sharing(now,p)) else {
                self.here(now, p, desk, &press);
                continue
            };
            let id = super::super::desk::name();
            let mut body = json!({"id":id, "action":press.action, "source_id":source["id"], "session_id":source["session_id"]});
            if let Some(seconds) = press.position { body["position"] = seconds.into() }
            self.queue(now, Route::Operations, body, self.clock.server(now).saturating_add(REACH));
            self.follow.hold(now);
            self.schedule(now + REACH);
            self.controls.sent = Some(Sent { press, id, until:now + REACH, accepted:false });
            break
        }
    }
}
