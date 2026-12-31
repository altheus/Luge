//! A saved result is a request to change subtitles only. Keep the current
//! player, audio and plan authoritative until the labels are ready too.
use super::{id, json, name, order, text, transcode, Command, Desk, Mount, Pick, Play, Target, Then, Value};

pub(super) struct Saved {
    request: String,
    order: String,
    epoch: u64,
    session: String,
    file: String,
    audio: Option<i64>,
    pick: order::Stored,
    plan: Option<Value>,
    ready: Option<Ready>,
}

struct Ready {
    next: Mount,
    dress: Value,
    step: String,
}

impl Play {
    pub(super) fn saving(&self) -> bool {
        self.job.as_ref().is_some_and(|j| matches!(j.then, Then::Saved))
    }

    pub(super) fn save_request(&mut self, now: u64, pick: order::Stored) -> Option<Value> {
        let session = self.active.as_ref()?.session();
        self.preview.saved = Some(Saved {
            request: name(), order: self.order_id.clone(), epoch: self.preview.epoch,
            session, file: self.ordered_file.clone(), audio: self.sound, pick, plan: None, ready: None,
        });
        self.begin(super::Ask::Replan(None), Then::Saved, now);
        Some(Value::Bool(true))
    }

    fn accepts_saved(&self, desk: &Desk, saved: &Saved, plan: &Value) -> Option<i64> {
        let active = self.active.as_ref()?;
        if !self.started || self.ended || self.over || self.advancing || self.failed_meanwhile.is_some()
            || self.recovery.is_some() || self.converting() || self.who.temporary
            || self.order_id != saved.order || self.preview.epoch != saved.epoch
            || saved.file != self.ordered_file || saved.file != id(&self.file["file_id"])
            || saved.file != active.file() || saved.file != id(&plan["effective_media_file_id"])
            || saved.session != active.session() || saved.session != id(&plan["session_id"])
            || plan["delivery"] != "original_http" || transcode::hls(plan)
            || order::needs_another(&self.open, &self.file)
            || order::needs_another_source(&self.open, &self.file, &plan["source"])
            || self.order.as_ref()?.video != order::video(plan, &self.file)
            || active.plan["source"]["dynamic_range"] != plan["source"]["dynamic_range"]
            || text(&plan["stream"]["url"]).is_empty() || self.sound != saved.audio
        { return None }
        if self.p7() || super::p7::source7(&self.file, &plan["source"]) {
            let order = self.order.as_ref()?;
            if !super::p7::compatible(&self.file, plan) || order.local_p81 != self.local_p81(desk, plan)
                || !order.local_p81 && !super::p7::minimal(&self.file, &plan["source"]) && !super::p7::kept()
                || order.video.dolby_vision != order::video(plan, &self.file).dolby_vision
                || !order.local_p81 && plan["transformations"].as_array().is_some_and(|r| !r.is_empty()) {
                return None
            }
        }
        let audio = &plan["selected_tracks"]["audio"];
        match saved.audio {
            Some(i) => {
                let key = format!("file:{}:audio:{i}", saved.file);
                if audio["index"].as_i64() != Some(i)
                    || ["id", "track_id"].iter().any(|k| audio.get(*k).is_some_and(|id| id != &key))
                { return None }
            }
            None if !audio.is_null() => return None,
            None => {}
        }
        saved.pick.resolve(plan, &self.file)
    }

    pub(super) fn saved_plan(&mut self, desk: &mut Desk, now: u64, mut plan: Value) {
        let origin = self.job.as_ref().is_some_and(|j| j.origin_only);
        if origin && !order::select_origin(&self.way, &mut plan)
            || self.preview.saved.as_ref().and_then(|s| self.accepts_saved(desk, s, &plan)).is_none() {
            return self.saved_unavailable(desk, now)
        }
        let (Some(saved), Some(job)) = (&mut self.preview.saved, &mut self.job) else { return };
        // Do not install the new plan here. A track change during this async
        // read still addresses the original inventory and cancels our intent.
        job.dressing = true;
        desk.page(json!({"is":"dress", "n":self.who.n, "file":saved.file, "sound":saved.audio,
            "savedRequest":saved.request, "inventory":order::page_inventory(&plan, &self.file)}));
        saved.plan = Some(plan);
    }

    pub(super) fn saved_unavailable(&mut self, desk: &mut Desk, now: u64) {
        if self.preview.saved.take().is_some() {
            self.refuse(desk, "Saved subtitle unavailable for this version.");
        }
        self.done(desk, now);
    }

    pub(super) fn saved_dressed(&mut self, desk: &mut Desk, now: u64, message: &Value) {
        if !self.saving() || !self.job.as_ref().is_some_and(|j| j.dressing)
            || !self.preview.saved.as_ref().is_some_and(|s| message["savedRequest"] == s.request)
        { return }
        let Some(saved) = &self.preview.saved else { return };
        if saved.ready.is_some() { return }
        let Some(plan) = saved.plan.as_ref() else { return self.saved_unavailable(desk, now) };
        let Some(index) = self.accepts_saved(desk, saved, plan) else { return self.saved_unavailable(desk, now) };
        let Some((_, _, tried)) = self.job.as_ref().and_then(|j| j.sent.as_ref()) else {
            return self.saved_unavailable(desk, now)
        };
        let Some(mut active) = self.active.clone() else { return self.saved_unavailable(desk, now) };
        let step = format!("plan:{}", name());
        active.follow(plan.clone(), step.clone(), tried.clone());
        let at_ms = self.pending_seek.as_ref().map_or_else(|| self.place(now), |seek| seek.target);
        let dress = message["dress"].clone();
        let next = self.project(desk, now, Target {
            id: &name(), active: &active, dress: &dress, at_ms, subtitle: Some(index), saved: true,
        });
        if next.primary != Some(index) || next.order.selected_audio != saved.audio.map(order::sound_id) {
            return self.saved_unavailable(desk, now)
        }
        // A manual change can still be queued on the player thread. Only
        // the player can accept this offer at the point of replacement.
        desk.player(Command::PlaySaved { order_id: saved.order.clone(), epoch: saved.epoch,
            order: Box::new(next.order.clone()), paused: self.wants_pause() });
        if let Some(saved) = &mut self.preview.saved { saved.ready = Some(Ready { next, dress, step }); }
    }

    pub(super) fn saved_response(&mut self, desk: &mut Desk, now: u64, epoch: u64, replacement: &str, accepted: bool) {
        if !self.saving() || !self.preview.saved.as_ref().is_some_and(|s| s.epoch == epoch
            && s.ready.as_ref().is_some_and(|r| r.next.order.id == replacement))
        { return }
        let Some(saved) = self.preview.saved.take() else { return };
        if !accepted { return self.done(desk, now) }
        let (Some(ready), Some(plan)) = (saved.ready, saved.plan) else { return self.done(desk, now) };
        let Some((_, _, tried)) = self.job.as_mut().and_then(|j| j.sent.take()) else {
            return self.done(desk, now)
        };
        self.retire_captions(desk);
        self.move_to(ready.next.order.start_ms, now);
        let Some(active) = &mut self.active else { return self.done(desk, now) };
        active.follow(plan, ready.step, tried);
        self.started = false;
        self.dress = ready.dress;
        self.pick = Pick::Stored(saved.pick);
        self.mount(ready.next);
        self.done(desk, now);
    }
}
