//! One subtitle preference lane per TV profile and one per temporary login.
//! The menu and player use the same pending writes and native subtitle rank.
use super::{playback, series::until, text, Details, Session, Shared, Value};
use crate::runtime::{
    client::Request,
    prefs::{subtitles::{self, Read, Ready, Viewer, Viewers}, tracks},
};
use std::cell::{Cell, RefCell};

mod processing;

#[derive(Default)]
pub(super) struct Captions {
    viewers: RefCell<Viewers>,
    processing: Cell<bool>,
    loans: RefCell<Vec<(Session, Viewer)>>,
    loading: RefCell<Vec<(Read, Shared<()>)>>,
}

impl Captions {
    pub(super) fn forget(&self) {
        self.viewers.borrow_mut().forget();
        self.loans.borrow_mut().clear();
        let pending = self.loading.take();
        for (_, done) in pending { done.finish(()); }
    }

    fn lane(&self, who: &Session) -> Option<Viewer> {
        if who.temporary() {
            if let Some((_, id)) = self.loans.borrow().iter().find(|(owner, _)| owner.same_login(who)) {
                return Some(*id);
            }
        }
        let viewer = self.viewers.borrow_mut().viewer(who.fields())?;
        if who.temporary() { self.loans.borrow_mut().push((who.clone(), viewer)); }
        Some(viewer)
    }
}

impl Details {
    /// Retire the borrowed preference lane only. Watch never caches a loan.
    /// The caller still owns returning the Session to the client.
    pub(crate) fn end_loan(&self, who: &Session) {
        self.ui.watches().forget_audio(Some(who));
        self.captions.loans.borrow_mut().retain(|(owner, viewer)| {
            if !owner.same_login(who) { return true }
            self.captions.viewers.borrow_mut().end_loan(*viewer);
            false
        });
    }

    fn viewer(&self, who: &Session) -> Option<Viewer> {
        self.ui.client().check(who).ok()?;
        self.captions.lane(who)
    }

    fn read_subtitles(&self, who: &Session, read: Read) -> Shared<()> {
        let signal = Shared::default();
        self.captions.loading.borrow_mut().push((read, signal.clone()));
        let (ui, who, lanes, done) = (self.ui.clone(), who.clone(), self.captions.clone(), signal.clone());
        self.ui.spawn(async move {
            let rows = if ui.client().check(&who).is_ok() {
                ui.effective(&who, &subtitles::KEYS).await.ok()
            } else { None };
            lanes.viewers.borrow_mut().loaded(read, rows.as_ref());
            lanes.loading.borrow_mut().retain(|(ticket, _)| *ticket != read);
            done.finish(());
        });
        signal
    }

    pub(crate) async fn load_subtitle_preferences(&self, who: &Session) {
        let Some(viewer) = self.viewer(who) else { return };
        let request = self.captions.viewers.borrow_mut().load(viewer);
        if let Some(read) = request { self.read_subtitles(who, read).wait().await; }
    }

    pub(crate) fn begin_subtitle_preferences(&self, who: &Session) -> Option<Shared<()>> {
        let viewer = self.viewer(who)?;
        let ready = self.captions.viewers.borrow_mut().ready(viewer);
        match ready {
            Some(Ready::Load(read)) => Some(self.read_subtitles(who, read)),
            Some(Ready::Wait(read)) => self.captions.loading.borrow().iter()
                .find(|(ticket, _)| *ticket == read).map(|(_, done)| done.clone()),
            _ => None,
        }
    }

    pub(crate) async fn subtitle_preferences_ready(&self, who: &Session, early: Option<Shared<()>>) {
        // Even a failed early read has settled. Do not retry it at first dress.
        if let Some(signal) = early.or_else(|| self.begin_subtitle_preferences(who)) {
            until(&self.ui, signal, u64::from(subtitles::READY_TIMEOUT_MS)).await;
        }
    }

    pub(crate) fn profile_subtitle_language(&self, who: &Session, watch: &Value) -> Option<String> {
        let viewer = self.viewer(who)?;
        self.captions.viewers.borrow().profile_language(viewer, watch)
    }

    pub(crate) fn auto_subtitle_index(&self, who: &Session, watch: &Value, file: &Value, audio: Option<i64>) -> Option<i64> {
        let viewer = self.viewer(who)?;
        let input = self.captions.viewers.borrow().auto_input(viewer, watch, file, audio)?;
        tracks::auto_subtitle_index(Some(&input), &playback::select("subtitle", &input))
    }

    pub(crate) fn session_subtitle_index(&self, who: &Session, watch: &Value, file: &Value, audio: Option<i64>, inventory: &[Value]) -> Option<i64> {
        let viewer = self.viewer(who)?;
        let context = self.captions.viewers.borrow().context(viewer, watch)?;
        let input = tracks::session_subtitle_input(context, file, audio, inventory);
        tracks::auto_subtitle_index(Some(&input), &playback::select("subtitle", &input))
    }

    pub(crate) fn choice_summary(&self, who: &Session, watch: &Value, choices: &Value) -> Value {
        let file = playback::select_playback_version(watch, choices, self.ui.resolution());
        if let Some(name) = super::stored::summary(choices) {
            let mut summary = tracks::choice_summary(file, choices, None);
            summary["subtitles"] = format!("Stored · {name}").into();
            return summary;
        }
        let index = file.filter(|_| choices["subtitleOff"] != true && choices["subtitleIndex"].is_null())
            .and_then(|file| self.auto_subtitle_index(who, watch, file, choices["audioIndex"].as_i64()));
        tracks::choice_summary(file, choices, index)
    }

    pub(crate) fn save_subtitle_preference(&self, who: &Session, id: &str, track: Option<&Value>) {
        self.remember(who, id, Some(subtitles::inventory_choice(track)));
    }

    pub(super) fn remember(&self, who: &Session, id: &str, choice: Option<Value>) {
        let Some(viewer) = self.viewer(who) else { return };
        let write = self.captions.viewers.borrow_mut().remember(viewer, id, choice);
        let Some(mut write) = write else { return };
        let (ui, who, lanes) = (self.ui.clone(), who.clone(), self.captions.clone());
        self.ui.spawn(async move {
            loop {
                let spec = &write.request;
                let request = Request {
                    method: if spec["method"] == "PUT" { "PUT" } else { "DELETE" },
                    body: spec["body"].as_str().map(String::from),
                    ..Request::get(text(&spec["path"]))
                };
                let saved = ui.client().request(&who, request).await.ok().map(|_| ui.watches().elapsed());
                let next = lanes.viewers.borrow_mut().completed(write, saved);
                let Some(next) = next else { break };
                write = next;
            }
        });
    }
}
