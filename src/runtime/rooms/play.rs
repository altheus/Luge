//! Compiled as a child of runtime::play. The local run id is never a server id.
use super::*;

impl Play {
    pub(crate) fn room_generation(&self) -> u64 { self.count.get() }

    pub(crate) fn room_revision(&self) -> Option<u64> { self.on()?.room }

    pub(crate) fn room_start(self: &Rc<Self>, who: Session, item: Value, choices: Value, watch: Value, revision: u64, seconds: f64) -> Option<u64> {
        let expected = self.idle_generation()?+1;
        let remote = json!({"paused": true, "attempt": format!("webos:{}", crate::silo::room_uuid()) });
        self.open(who, item, json!({"seek": seconds }), choices, Launch { remote: Some(remote), room: Some(revision), watch: Some(watch), ..Launch::default() });
        self.on().filter(|r|r.n == expected && self.current(r) && r.room == Some(revision)).map(|r|r.n)
    }

    fn owns_room(&self, n: u64) -> bool { self.on().is_some_and(|r|r.n == n && r.room.is_some() && self.current(&r)) }

    pub(crate) fn room_sample(&self, n: u64) -> Option<Value> {
        if !self.owns_room(n) { return None }
        let sample = self.host.film(json!({"do": "roomSample", "n": n }));
        sample.is_object().then_some(sample)
    }

    pub(crate) fn room_stop(&self, n: u64) {
        if let Some(run) = self.on().filter(|r|r.n == n && r.room.is_some()) {
            self.close(&run); self.host.film(json!({"do": "stop", "n": n }));
            if self.owns(&run) { self.ui.watches().invalidate(Some(run.id())); self.host.outdate(&run.who) }
        }
    }

    pub(crate) fn room_command(&self, n: u64, name: &str, seconds: f64) {
        if self.owns_room(n) { self.host.film(json!({"do": "roomApply", "n": n, "name": name, "seconds": seconds })); }
    }

    pub(crate) fn room_press(&self, n: u64) -> Option<Value> {
        self.on().filter(|r|r.n == n && self.current(r))?.press.borrow_mut().pop_front()
    }

    pub(crate) fn room_result(&self, n: u64, key: &str, ok: bool) {
        if self.owns_room(n) {
            self.host.film(json!({"do":"roomResult", "n":n, "control":key, "ok":ok}));
        }
    }

    pub(crate) fn room_exit(&self, n: u64) -> String {
        self.room_end.borrow().as_ref().filter(|(run, _)|*run == n).map(|(_, why)|why.clone()).unwrap_or_default()
    }
}
