//! An in-play action is scoped to the original file and one order. The
//! player owns the manual-selection epoch. The authorizing viewer lives
//! in runtime::play and supplies the next page, never a renderer address.
use super::{control, id, json, text, Command, Desk, Order, Play, Secret, Value};
use crate::silo::live::{Collector, Update};
use spool_handoff::{CaptionMenu, CaptionRow, Delivery, LiveCue, LiveUpdate};

struct Intent {
    instance: u64,
    socket: u64,
    job: Option<u64>,
    stream: Collector,
}

#[derive(Default)]
pub(super) struct Preview {
    pub(super) epoch: u64,
    revision: u64,
    offered: Vec<bool>,
    initial: bool,
    waiting: bool,
    intent: Option<Intent>,
    // Only an explicit saved-row action can ask to refresh a plan.
    pub(super) saved: Option<super::saved::Saved>,
}

impl Preview {
    fn page(&mut self, menu: &CaptionMenu) {
        self.revision = menu.revision;
        self.offered = menu.rows.iter().map(|r| r.enabled).collect();
        self.waiting = false;
    }

    pub(super) fn home(&mut self) -> CaptionMenu {
        let menu = CaptionMenu {
            revision: self.revision + 1,
            title: "Translate or transcribe".into(),
            rows: vec![CaptionRow {
                label: "Check availability".into(),
                detail: "For this file".into(),
                enabled: true,
            }],
        };
        self.initial = true;
        self.page(&menu);
        menu
    }

    fn pressed(&mut self, epoch: u64, revision: u64, row: u16) -> bool {
        if self.waiting || epoch != self.epoch || revision != self.revision
            || self.offered.get(usize::from(row)) != Some(&true) { return false }
        self.waiting = true;
        true
    }
}

impl Play {
    pub(super) fn caption_order(&self, order: &Order) -> bool {
        let Some(active) = &self.active else { return false };
        let file = id(&self.file["file_id"]);
        self.open["captionTools"] == true && !self.who.temporary && !self.open["remote"].is_object()
            && matches!(order.delivery, Delivery::File) && active.has(control::FEATURE)
            && !active.session().is_empty() && active.file() == file
            && file.parse::<i64>().is_ok_and(|n| n > 0 && n.to_string() == file)
    }

    fn caption_current(&self) -> bool {
        self.started && !self.over && !self.advancing && !self.ended
            && self.order.as_ref().is_some_and(|o| o.id == self.order_id && self.caption_order(o))
            && self.ordered_file == id(&self.file["file_id"])
    }

    fn scope(&self, kind: &str) -> Value {
        json!({"is":kind, "n":self.who.n, "order":self.order_id,
            "epoch":self.preview.epoch, "revision":self.preview.revision,
            "session":self.active.as_ref().map(|a| a.session()), "file":self.ordered_file})
    }

    fn player_text(&self, desk: &mut Desk, instance: u64, update: LiveUpdate) {
        desk.player(Command::LiveText {
            order_id: self.order_id.clone(), epoch: self.preview.epoch, instance, update,
        });
    }

    fn page(&self, desk: &mut Desk, menu: CaptionMenu) {
        desk.player(Command::CaptionTools {
            order_id: self.order_id.clone(), epoch: self.preview.epoch, menu: Some(menu),
        });
    }

    pub(super) fn caption_press(&mut self, desk: &mut Desk, epoch: u64, revision: u64, row: u16, at: u64) {
        if !self.caption_current() || !self.preview.pressed(epoch, revision, row) { return }
        let mut ask = self.scope("captionTool");
        ask["row"] = row.into();
        ask["at"] = at.into();
        ask["initial"] = self.preview.initial.into();
        // Only this file's catalog rows are needed by the runtime.
        ask["source"] = json!({"file_id":self.file["file_id"],
            "audio_tracks":self.file["audio_tracks"], "subtitle_tracks":self.file["subtitle_tracks"]});
        desk.page(ask);
    }

    pub(super) fn caption_dismissed(&mut self, desk: &mut Desk, now: u64, epoch: u64) {
        if epoch <= self.preview.epoch || self.preview.revision == 0 { return }
        desk.page(self.scope("captionGone"));
        self.preview.intent = None;
        self.preview.saved = None;
        if self.saving() { self.done(desk, now); }
        self.preview.epoch = epoch;
        if self.caption_current() {
            let menu = self.preview.home();
            self.page(desk, menu);
        }
    }

    fn detach(&mut self, desk: &mut Desk) {
        if let Some(intent) = self.preview.intent.take() {
            self.player_text(desk, intent.instance, LiveUpdate::Clear);
        }
    }

    pub(super) fn retire_captions(&mut self, desk: &mut Desk) {
        if self.preview.revision == 0 { return }
        if self.preview.initial && !self.preview.waiting {
            self.preview = Preview::default();
            return
        }
        self.detach(desk);
        desk.page(self.scope("captionGone"));
        desk.player(Command::CaptionTools {
            order_id: self.order_id.clone(), epoch: self.preview.epoch, menu: None,
        });
        self.preview = Preview::default();
    }

    // Called after every command, ticket loss or reconnect. Disconnection
    // never grants a replacement socket the previous job's audience.
    pub(super) fn check_stream(&mut self, desk: &mut Desk) {
        let Some(intent) = &self.preview.intent else { return };
        if !self.caption_current() || self.active.as_ref().and_then(|a| self.control.generation(&a.session())) != Some(intent.socket) {
            self.terminal(desk, "detached", None);
        }
    }

    fn terminal(&mut self, desk: &mut Desk, why: &str, saved: Option<u64>) {
        let Some(intent) = &self.preview.intent else { return };
        let mut msg = self.scope("captionTerminal");
        msg["reason"] = why.into();
        msg["result"] = json!(saved.map(|id| id.to_string()));
        msg["instance"] = intent.instance.into();
        msg["job"] = json!(intent.job.map(|id| id.to_string()));
        self.detach(desk);
        desk.page(msg);
    }

    fn publish(&mut self, desk: &mut Desk, update: Update) {
        let Some(intent) = &self.preview.intent else { return };
        match update {
            Update::None => {}
            Update::Failed => self.terminal(desk, "failed", None),
            Update::Completed(saved) => self.terminal(desk, "completed", Some(saved)),
            Update::Cues(cues) if intent.job.is_some() => {
                let cues = cues.into_iter().map(|cue| LiveCue {
                    start_ms: cue.start_ms, end_ms: cue.end_ms, text: Secret(cue.text),
                }).collect();
                self.player_text(desk, intent.instance, LiveUpdate::Append { cues });
            }
            Update::Cues(_) => {}
        }
    }

    pub(super) fn caption_frame(&mut self, desk: &mut Desk, key: u64, frame: &Value) {
        self.check_stream(desk);
        if let Some(intent) = &mut self.preview.intent {
            let update = intent.stream.push(key, frame);
            self.publish(desk, update);
        }
    }

    fn prepare(&mut self, m: &Value) -> Option<Value> {
        if self.busy() || !self.preview.waiting || self.preview.intent.is_some() { return None }
        let session = self.active.as_ref()?.session();
        let socket = self.control.generation(&session)?;
        let file = self.ordered_file.parse::<u64>().ok()?;
        let instance = self.preview.revision;
        if m["instance"] != instance { return None }
        self.preview.intent = Some(Intent {
            instance, socket, job: None, stream: Collector::new(&session, file, socket),
        });
        Some(Value::Bool(true))
    }

    fn attach(&mut self, desk: &mut Desk, m: &Value) -> Option<Value> {
        self.check_stream(desk);
        let intent = self.preview.intent.as_mut()?;
        if intent.job.is_some() || m["instance"] != intent.instance { return None }
        let job = m["job"].as_str()?.parse::<u64>().ok().filter(|n| *n > 0)?;
        intent.job = Some(job);
        let instance = intent.instance;
        let update = intent.stream.attach(job);
        if !matches!(update, Update::Failed | Update::Completed(_)) {
            self.player_text(desk, instance, LiveUpdate::Begin);
        }
        self.publish(desk, update);
        Some(Value::Bool(true))
    }

    pub(super) fn caption_reply(&mut self, desk: &mut Desk, now: u64, m: &Value) -> Option<Value> {
        if m["n"].as_u64() != Some(self.who.n) || m["order"] != self.order_id
            || m["epoch"].as_u64() != Some(self.preview.epoch)
            || self.preview.revision == 0 || !self.caption_current()
            || m["session"] != self.active.as_ref()?.session()
            || m["file"] != self.ordered_file { return None }
        let op = text(&m["op"]);
        // Explicit cancellation is bound to the intent, independent of
        // which progress panel has arrived in the meantime.
        if op == "detach" {
            if self.preview.intent.as_ref().is_some_and(|i| m["instance"] == i.instance) {
                self.detach(desk);
            }
            return Some(Value::Bool(true))
        }
        if m["revision"].as_u64() != Some(self.preview.revision) { return None }
        match op {
            "page" => {
                let mut menu: CaptionMenu = serde_json::from_value(m["menu"].clone()).ok()?;
                if menu.rows.is_empty() || menu.rows.len() > u16::MAX as usize { return None }
                menu.revision = self.preview.revision.checked_add(1)?;
                self.preview.initial = false;
                self.preview.page(&menu);
                self.page(desk, menu);
                Some(self.preview.revision.into())
            }
            "prepare" => self.prepare(m),
            "attach" => self.attach(desk, m),
            "use" if self.preview.waiting && !self.busy() && self.preview.intent.is_none()
                && m["pick"]["fileId"] == self.ordered_file => {
                let pick = super::order::Stored::parse(&m["pick"])?;
                self.save_request(now, pick)
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caption_offer_expires_on_press_replacement_and_manual_selection() {
        let mut state = Preview::default();
        let mut page = state.home();
        assert!(!state.pressed(0, 1, 1));
        assert!(state.pressed(0, 1, 0));
        assert!(!state.pressed(0, 1, 0));
        page.revision += 1;
        page.rows[0].enabled = false;
        state.page(&page);
        assert!(!state.pressed(0, 1, 0));
        assert!(!state.pressed(0, 2, 0));
        state.epoch = 1;
        state.home();
        assert!(!state.pressed(0, 3, 0));
        assert!(state.pressed(1, 3, 0));
    }
}
