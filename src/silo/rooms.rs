use super::{desk::Desk, play::Play, id, text };
use serde_json::{ json, Value };

impl Play {
    pub(super) fn in_room(&self) -> bool { self.open["room"].is_u64() }

    pub(super) fn room_sample(&self, now: u64) -> Value {
        json!({"control":self.control.room_id(), "file": id(&self.file["file_id"]), "session": self.active.as_ref().map(|a|a.session()),
            "order": self.order_id, "localRetry": !self.started && self.local_retry_order.as_ref() == Some(&self.order_id),
            "duration": self.file["duration"], "at": self.seconds(now), "paused": self.sampled_pause(), "ready": self.started && !self.unsettled() && !self.finished() })
    }

    pub(super) fn room_input(&self, desk: &mut Desk, press: &Value) -> bool {
        if !self.in_room() { return false }
        match text(&press["name"]) {
            "seek"|"pause"|"play"|"play_pause" => {
                desk.page(json!({"is": "roomPress", "n": self.who.n, "control":press["control"], "name": press["name"], "seconds": press["seconds"] })); true
            }
            _ => false
        }
    }
}
