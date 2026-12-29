//! Only a local Play from Details can offer setup. Never intercept a remote
//! launch, episode transition, recovery attempt, loan or group session.
use super::{playback, Launch, Play, Rc, Session, Value};
use crate::runtime::lossless as audio;
use plx_os::tv::lossless::{prerequisites_now, Action};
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
}

impl Pending {
    fn current(&self) -> bool {
        let ui = &self.player.ui;
        self.visit == ui.visit() && self.viewer == ui.viewer()
            && self.player.idle_generation() == Some(self.generation)
            && audio::current(ui, &self.who)
    }

    fn owns(&self) -> bool {
        self.current() && self.player.ui.lossless().primary(&self.player.ui,&self.who)
    }

    fn play(&self) {
        if self.current() && self.player.ui.current_panel() == 0 {
            self.player.open(self.who.clone(), self.item.clone(), self.start.clone(), self.choices.clone(),
                Launch { watch: Some(self.watch.clone()), ..Launch::default() });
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

impl Play {
    pub(super) fn offer_audio(self: &Rc<Self>, who: &Session, item: &Value, start: &Value,
        choices: &Value, watch: &Value) -> bool {
        let ui = &self.ui;
        let Some(generation) = self.idle_generation() else { return false };
        let status = audio::status();
        if ui.current_panel() != 0 || status.checking || status.device || !status.link.ready()
            || !audio::current(ui, who) || !playback::audio::matches_watch(item, watch) {
            return false
        }
        let Some(action) = ui.lossless().opportunity(ui) else { return false };
        let open = json!({"cap":ui.resolution_for(who),
            "video":crate::runtime::picture::selection(ui.video_settings(who))});
        let mut selected = choices.clone();
        let Some(file) = crate::silo::automatic_version(&open, watch, &mut selected) else { return false };
        if !audio::eligible(file, &selected, audio::mode(ui), status.link)
            || !ui.lossless().primary(ui, who) {
            return false
        }
        let pending = Rc::new(Pending {
            player: self.clone(), who: who.clone(), item: item.clone(), start: start.clone(),
            choices: choices.clone(), watch: watch.clone(), visit: ui.visit(), viewer: ui.viewer(), generation,
        });
        if action == Action::Repair { pending.begin(action); return true }
        let (send, receive) = std::sync::mpsc::sync_channel(1);
        if !plx_base::task::spawn_small("audio-tv", move || { let _ = send.send(prerequisites_now().is_ok()); }) {
            return false
        }
        let page = ui.clone();
        ui.spawn(async move {
            // A missing TV information service must not hold up the film.
            for _ in 0..10 {
                if !pending.current() || page.current_panel() != 0 { return }
                match receive.try_recv() {
                    Ok(true) if pending.owns() && page.lossless().opportunity(&page) == Some(Action::Enable) => {
                        pending.ask();
                        return
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => page.delay(50).await,
                    _ => break,
                }
            }
            pending.play();
        });
        true
    }
}
