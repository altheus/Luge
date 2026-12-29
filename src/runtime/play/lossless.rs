//! Only a local Play from Details can offer setup. Never intercept a remote
//! launch, episode transition, recovery attempt, loan or group session.
use super::{playback, Launch, Play, Rc, Session, Value};
use crate::runtime::lossless as audio;
use plx_os::tv::{lossless::Action, receiver};
use serde_json::json;

struct Pending {
    player: Rc<Play>,
    who: Session,
    item: Value,
    start: Value,
    choices: Value,
    watch: Value,
    visit: u64,
    viewer: u64,
    generation: u64,
    opening: Value,
    audio_revision: u64,
    saved: Option<super::client::Result<Option<(Value,i64)>>>,
}

fn opening(ui: &crate::runtime::ui::Ui, who: &Session) -> Value {
    json!({"cap":ui.resolution_for(who),
        "video":crate::runtime::picture::selection(ui.video_settings(who))})
}

impl Pending {
    fn current(&self) -> bool {
        let ui = &self.player.ui;
        self.visit == ui.visit() && self.viewer == ui.viewer()
            && self.player.idle_generation() == Some(self.generation)
            && audio::current(ui, &self.who)
    }

    fn unchanged(&self) -> bool {
        let ui = &self.player.ui;
        self.audio_revision == ui.watches().audio_revision() && self.opening == opening(ui,&self.who)
    }

    fn owns(&self) -> bool {
        self.current() && self.unchanged() && self.player.ui.lossless().primary(&self.player.ui,&self.who)
    }

    fn play(&self) {
        if self.current() && self.player.ui.current_panel() == 0 {
            self.player.open(self.who.clone(), self.item.clone(), self.start.clone(), self.choices.clone(),
                Launch { watch: Some(self.watch.clone()),
                    resolved_audio: self.saved.clone().filter(|_| self.unchanged()), ..Launch::default() });
        }
    }

    fn ask(self: Rc<Self>) {
        let ui = self.player.ui.clone();
        let list = json!({"title":audio::TITLE,"text":audio::PROMPT,"at":0,"resetFocus":true,
            "lines":[{"label":audio::LATER},{"label":audio::ACCEPT,"under":audio::REVOKE}]});
        ui.panel(list, move |index| {
            let ui = &self.player.ui;
            ui.close();
            if !self.owns() { return }
            if index == 1 { self.clone().begin(Action::Enable); }
            else { ui.lossless().postpone(ui); self.play(); }
        }, None);
    }

    fn begin(self: Rc<Self>, action: Action) {
        let ui = self.player.ui.clone();
        let Some(request) = ui.lossless().request(&ui, &self.who, action) else {
            self.play();
            return
        };
        let stop = Rc::new({
            let ui = ui.clone();
            move || {
                ui.lossless().cancel();
                ui.close();
            }
        });
        let back = stop.clone();
        let revision = ui.panel(json!({"title":"Checking lossless audio","at":0,
            "text":"Verifying the receiver and Luge’s audio access on this TV.",
            "lines":[{"label":"Back"}]}), move |_| stop(), Some(back));
        let page = ui.clone();
        ui.spawn(async move {
            let active = || page.current_panel() == revision && self.owns();
            if !active() { return }
            let message = page.lossless().run(&page, &self.who, request, &active).await;
            if page.current_panel() != revision { return }
            page.close();
            if self.current() {
                page.notice(message);
                self.play();
            }
        });
    }
}

// A menu observation may predate eARC negotiation or a receiver swap. Read
// the link and app access on a worker even if the cached output name agrees.
// Do not update the player's evidence here. It rechecks at order and Load.
async fn fresh(ui: &super::Ui, active: &dyn Fn() -> bool) -> Option<receiver::Status> {
    #[cfg(not(feature = "tv"))]
    { let _ = (ui,active); Some(audio::status()) }
    #[cfg(feature = "tv")]
    {
        let (send, receive) = std::sync::mpsc::sync_channel(1);
        if !plx_base::task::spawn_small("audio-link", move || {
            let _ = send.send(receiver::inspect());
        }) { return None }
        for _ in 0..22 {
            if !active() { return None }
            match receive.try_recv() {
                Ok(status) => return Some(status),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => return None,
                Err(std::sync::mpsc::TryRecvError::Empty) => ui.delay(50).await,
            }
        }
        None
    }
}

fn selected_mix(file: &Value, mut selected: Value, saved: &super::client::Result<Option<(Value,i64)>>) -> Option<Value> {
    if let Some((id,at)) = saved.as_ref().ok()? {
        // A stream number is meaningful only on the copy used by replay.
        if id.is_null() || id != &file["file_id"] { return None }
        if selected["audioIndex"].is_null() { selected["audioIndex"] = (*at).into(); }
    }
    Some(selected)
}

impl Pending {
    async fn check(mut self, revision: u64, action: Action) {
        let ui = self.player.ui.clone();
        let live = || ui.current_panel() == revision;
        if !live() { return }
        if self.owns() {
            self.saved = Some(playback::audio::replay(&ui, &self.who, &self.item,
                &self.watch, &self.choices, &self.opening).await);
        }
        let current = || live() && self.owns() && ui.lossless().opportunity(&ui) == Some(action);
        let mut choices = self.choices.clone();
        let selected = crate::silo::automatic_version(&self.opening, &self.watch, &mut choices)
            .and_then(|file| selected_mix(file, choices, self.saved.as_ref()?).map(|mix| (file,mix)));
        let mut offer = false;
        if let Some((file,mix)) = selected.filter(|_| current()) {
            if let Some(status) = fresh(&ui, &current).await {
                offer = current() && !status.checking && !status.device
                    && audio::eligible(file, &mix, audio::mode(&ui), status.link);
                if offer && action == Action::Enable {
                    offer = audio::prerequisites(&ui, &current).await.is_ok();
                }
            }
        }
        if !live() { return }
        offer &= current();
        ui.close();
        if !self.current() { return }
        if !offer { self.play(); return }
        let pending = Rc::new(self);
        if action == Action::Repair { pending.begin(action) } else { pending.ask() }
    }
}

#[test]
fn selected_mix_alone_determines_whether_to_offer_or_repair() {
    let link = receiver::Link { output:receiver::Output::Earc,pass_through:true,dts_hd:0,true_hd:8 };
    let mut file = json!({"file_id":7,"audio_tracks":[
        {"index":8,"codec":"ac3","language":"en","channels":6},
        {"index":4,"codec":"truehd","language":"en","channels":8}]});
    for (default, saved, needed) in [(8,4,true),(4,8,false)] {
        file["effective_audio_track_index"] = default.into();
        let decide = |choices:Value,answer| selected_mix(&file,choices,&answer)
            .is_some_and(|selection| audio::eligible(&file,&selection,"auto",link));
        assert_eq!(decide(json!({}),Ok(Some((json!(7),saved)))),needed);
        assert!(!decide(json!({}),Ok(Some((json!(8),4)))));
        assert_eq!(decide(json!({}),Ok(None)),!needed);
        assert!(!decide(json!({}),Err(super::client::Error::Changed)));
        assert!(!decide(json!({"audioIndex":8}),Ok(Some((json!(7),4)))));
    }
}

impl Play {
    pub(super) fn offer_audio(self: &Rc<Self>, who: &Session, item: &Value, start: &Value,
        choices: &Value, watch: &Value) -> bool {
        let ui = &self.ui;
        let Some(generation) = self.idle_generation() else { return false };
        if ui.current_panel() != 0 || !audio::current(ui, who) || !playback::audio::matches_watch(item, watch)
            || !ui.lossless().primary(ui, who) || ui.watches().audio_refusal(who, item).is_some() {
            return false
        }
        let Some(action) = ui.lossless().opportunity(ui) else { return false };
        let opening = opening(ui,who);
        let Some(file) = crate::silo::automatic_version(&opening, watch, &mut choices.clone()) else { return false };
        let mode = audio::mode(ui);
        let Some(tracks) = file["audio_tracks"].as_array() else { return false };
        if !tracks.iter().any(|row| audio::candidate(row, mode)) { return false }
        let pending = Pending {
            player: self.clone(), who: who.clone(), item: item.clone(), start: start.clone(),
            choices: choices.clone(), watch: watch.clone(), visit: ui.visit(), viewer: ui.viewer(), generation,
            opening, audio_revision: ui.watches().audio_revision(), saved: None,
        };
        let page = ui.clone();
        let revision = ui.panel(json!({"title":"Checking audio","at":0,
            "text":"Checking your soundtrack and receiver.","lines":[{"label":"Back"}]}),
            move |_| page.close(), None);
        ui.spawn(pending.check(revision,action));
        true
    }
}
