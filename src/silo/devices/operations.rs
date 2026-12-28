//! The menu sees display names and opaque IDs, not requests, server URLs
//! or credentials. Recheck the selected source session before every operation.
use super::*;

fn label(name: &Value) -> String {
    text(name).chars().filter(|c| !c.is_control()).take(80).collect()
}
impl Viewer {
    pub(super) fn menu(&self, now: u64) -> Value {
        let Some(s) = self.support.filter(|_| self.fresh(now)) else { return Value::Null };
        let devices: Vec<_> = list(&self.snapshot["devices"]).iter().filter(|d| valid_id(text(&d["id"]))).map(|d| json!({
            "id": d["id"], "name": label(&d["name"]), "session": d["session_id"], "group": d["group_id"],
            "leader": yes(&d["leader"]), "paused": paused(d), "position": d["position"]
        })).collect();
        let groups: Vec<_> = list(&self.snapshot["groups"]).iter().map(|g| json!({
            "id":g["id"], "name":label(&g["name"]), "members":g["device_ids"]
        })).collect();
        json!({"mine":self.snapshot["self_id"],"devices":devices,"saved":groups,"moves":s.moves,"groups":s.groups,"launch":s.launch})
    }

    pub(super) fn operation(&mut self, now: u64, message: &Value) -> bool {
        let action = text(&message["action"]);
        if !self.fresh(now) || !self.support.is_some_and(|s| s.allows(action)) || self.pending.len() >= 16 { return false }
        let targets = list(&message["targets"]);
        if targets.len() > 16 || targets.iter().enumerate().any(|(i, t)| !valid_id(text(t)) || targets[..i].contains(t)) { return false }
        let mut body = json!({"id":super::super::desk::name(), "action":action});
        let live = |t: &Value| device(&self.snapshot, text(t));
        let idle = |t: &Value| live(t).is_some_and(|d| text(&d["session_id"]).is_empty());
        match action {
            "save_group" | "delete_group" => {
                let key = text(&message["group"]);
                if !key.is_empty() {
                    if !list(&self.snapshot["groups"]).iter().any(|g| g["id"] == key) { return false }
                    body["group_id"] = key.into();
                }
                if action == "save_group" {
                    let name = label(&message["name"]);
                    if name.is_empty() || targets.is_empty() { return false }
                    body["name"] = name.into();
                } else if key.is_empty() || !targets.is_empty() { return false }
            }
            "launch" => {
                let item = text(&message["item"]);
                let file = id(&message["file"]);
                if !valid_id(item) || !wire::file_id(&file) || targets.len() != 1 || !idle(&targets[0]) || targets[0] == self.snapshot["self_id"] { return false }
                body["content_id"] = item.into();
                body["file_id"] = file.as_str().into();
                for (field, kind) in [("audio","audio"), ("subtitle","subtitle")] {
                    if let Some(n) = message[field].as_i64() {
                        if kind == "subtitle" && n == -1 { body["subtitles_off"] = true.into() }
                        else if n < 0 { return false }
                        else { body[format!("{kind}_track_id")] = wire::track(&file, kind, n).into() }
                    }
                }
            }
            "add" | "move" | "remove" | "only" | "play" | "pause" | "seek" | "stop_all" => {
                let Some(source) = live(&message["source"]) else { return false };
                if text(&source["session_id"]).is_empty() || source["session_id"] != message["session"] { return false }
                let allowed = match action {
                    "move" => targets.len() == 1 && idle(&targets[0]),
                    "add" => !targets.is_empty() && targets.iter().all(idle),
                    "only" | "remove" => !targets.is_empty() && (action == "remove" || targets.len() == 1) &&
                        !group(source).is_empty() && targets.iter().all(|t| live(t).is_some_and(|d| group(d) == group(source))),
                    _ => targets.is_empty(),
                };
                if !allowed { return false }
                body["source_id"] = source["id"].clone();
                body["session_id"] = source["session_id"].clone();
            }
            _ => return false,
        }
        if action == "seek" || action == "launch" && !message["position"].is_null() {
            if ms(message).is_none() || !message["position"].is_number() { return false }
            body["position"] = message["position"].clone();
        }
        if !targets.is_empty() { body["target_ids"] = targets.to_vec().into() }
        self.pending.push((id(&body["id"]), now + 130_000));
        self.queue(now, Route::Operations, body, self.clock.server(now).saturating_add(12_000));
        true
    }

    pub(super) fn results(&mut self, now: u64, desk: &mut Desk) {
        let mut notices = Vec::new();
        self.pending.retain(|(id, until)| {
            let op = list(&self.snapshot["operations"]).iter().find(|o| o["id"] == *id);
            if now >= *until { notices.push("The other screen did not answer."); return false }
            let Some(op) = op.filter(|o| o["status"] != "pending") else { return true };
            let words = if op["status"] == "failed" {
                match text(&op["reason"]) {
                    "version_unsupported" => "That screen can't play this version. Choose another file.",
                    "stream_limit_reached" => "The account is already using all its streams.",
                    "declined" => "The other screen declined.",
                    _ => "Playback couldn't change. Try again.",
                }
            } else if !list(&op["skipped"]).is_empty() { "Some screens couldn't join." }
            else { match text(&op["action"]) {
                "save_group" => "Group saved.",
                "delete_group" => "Group removed.",
                "add" => "Playback is shared.",
                "move" => "Playback moved.",
                "launch" => "Playback started.",
                "stop_all" => "Playback stopped.",
                "remove" | "only" => "Playback group updated.",
                _ => return false,
            }};
            notices.push(words);
            false
        });
        for words in notices { self.notice(desk, words); }
    }
}
