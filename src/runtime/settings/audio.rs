use super::{Action, Editor, Row, Sheet, State};
use crate::runtime::lossless as audio;
use plx_os::tv::{receiver, updater};
use serde_json::json;
use std::{rc::Rc, sync::mpsc::{sync_channel, TryRecvError}};

#[cfg(test)]
thread_local! { pub(super) static OPEN_CALLS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) }; }

const LISTING: &str = "https://repo.webosbrew.org/apps/io.github.josippapez.dtsenabler/";

#[derive(Clone, Copy)]
pub(super) enum Choice { Guide, OpenHomebrew, Refresh }

impl super::Settings {
    pub(crate) fn cancel_homebrew(self: &Rc<Self>) {
        if self.state.borrow().opening_homebrew.upgrade().is_none() { return }
        self.sheet_revision.set(self.sheet_revision.get() + 1);
        {
            let mut s = self.state.borrow_mut();
            s.opening_homebrew = Default::default();
            s.over = None;
        }
        if let Some(editor) = self.editor() { editor.draw(); }
    }
}

impl Editor {
    #[cfg(feature = "tv")]
    pub(super) fn follow_receiver(&self) {
        use crate::runtime::picture;
        // The worker can finish between the initial draw and the first tick.
        let mut last = (audio::status(), picture::display());
        self.spawn(move |e| async move {
            if e.visible() && e.state.borrow().over.is_none() { e.draw(); }
            while e.visible() {
                e.ui.delay(650).await;
                if !e.visible() { break }
                let next = (audio::status(), picture::display());
                if next != last {
                    last = next;
                    if e.state.borrow().over.is_none() { e.draw(); }
                }
            }
        });
    }

    pub(super) fn audio_rows(&self, s: &State, rows: &mut Vec<Row>) {
        rows.push(Row::value("receiver-output", "Audio output", &audio::output(audio::status(), audio::mode(&self.ui)),
            Action::Audio(Choice::Refresh)));
        if s.primary && self.ui.lossless().primary(&self.ui, &self.who) {
            rows.push(Row::value("dts-enabler", "DTS Enabler", "Homebrew Channel", Action::Audio(Choice::Guide)));
        }
    }

    pub(super) fn audio_choice(&self, choice: Choice) {
        if matches!(choice, Choice::Refresh) {
            let mode = audio::mode(&self.ui);
            if mode != "off" { receiver::refresh(); }
            let request = receiver::request();
            let revision = self.sheet_revision.get();
            let status = audio::status();
            self.ui.notice(audio::reason(status, mode));
            self.draw();
            if status.checking && mode != "off" {
                self.spawn(move |e| async move {
                    for _ in 0..40 {
                        e.ui.delay(100).await;
                        if !e.visible() || revision != e.sheet_revision.get()
                            || request != receiver::request() || mode != audio::mode(&e.ui) { return }
                        let fresh = audio::status();
                        if !fresh.checking {
                            e.ui.notice(audio::reason(fresh, mode));
                            e.draw();
                            return
                        }
                    }
                });
            }
            return
        }
        if !self.visible() || !self.state.borrow().primary || !self.ui.lossless().primary(&self.ui, &self.who)
            || self.state.borrow().opening_homebrew.upgrade().is_some() {
            self.draw();
            return
        }
        if matches!(choice, Choice::Guide) {
            self.over(Sheet::new(json!({"kind":"ask","title":"Open Homebrew Channel?",
                "text":"On a supported rooted TV, choose DTS Enabler in Homebrew Channel. Install it there, then open DTS Enabler to turn it on. Luge checks audio when you return.",
                "buttons":[{"label":"Cancel","danger":false},{"label":"Open Homebrew","danger":false}]}),
                vec![Action::Close, Action::Audio(Choice::OpenHomebrew)]));
            return
        }

        // A dropped profile check also releases the slot. Keep Back available
        // until the external launcher takes over.
        self.over(Sheet::new(json!({"kind":"ask","title":"Opening Homebrew Channel",
            "text":"Checking the primary profile…","buttons":[{"label":"Cancel","danger":false}]}),
            vec![Action::Close]));
        let pending = Rc::new(());
        self.state.borrow_mut().opening_homebrew = Rc::downgrade(&pending);
        let revision = self.settings.sheet_revision.get();
        self.spawn(move |e| async move {
            let _pending = pending;
            let same_sheet = || e.visible() && revision == e.settings.sheet_revision.get();
            let current = || same_sheet() && e.state.borrow().primary;
            let controller = e.ui.lossless();
            let allowed = controller.confirm_owner(&e.ui, &e.who, &current).await;
            if !same_sheet() { return }
            if !allowed || !current() || !controller.primary(&e.ui, &e.who) {
                e.state.borrow_mut().over = None;
                e.draw();
                if current() { e.ui.notice("Couldn’t confirm the primary profile. Open Homebrew Channel from LG Home."); }
                return
            }
            // Once dispatched the platform owns the launch. Dismissal or
            // leaving the app retires only this sheet and its fallback.
            e.over(Sheet::new(json!({"kind":"ask","title":"Opening Homebrew Channel",
                "text":"Choose DTS Enabler in Homebrew Channel.",
                "buttons":[{"label":"Dismiss","danger":false}]}), vec![Action::Close]));
            let sent = e.settings.sheet_revision.get();
            let opened = e.launch_homebrew().await;
            if !e.visible() || sent != e.settings.sheet_revision.get() { return }
            if opened || !e.state.borrow().primary || !controller.primary(&e.ui, &e.who) {
                e.state.borrow_mut().over = None;
                e.draw();
            } else {
                e.enabler_listing();
            }
        });
    }

    // Only the platform's fixed Homebrew Channel launch. No package URLs,
    // app identifiers or instructions from a server enter the platform call.
    async fn launch_homebrew(&self) -> bool {
        #[cfg(test)]
        OPEN_CALLS.with(|count| count.set(count.get()+1));
        let (tx, rx) = sync_channel(1);
        if !plx_base::task::spawn_small("open-homebrew", move || {
            let _ = tx.send(matches!(updater::open(), updater::Opened::Launched));
        }) { return false }
        for _ in 0..40 {
            match rx.try_recv() {
                Ok(opened) => return opened,
                Err(TryRecvError::Disconnected) => return false,
                Err(TryRecvError::Empty) => self.ui.delay(100).await,
            }
        }
        false
    }

    fn enabler_listing(&self) {
        self.over(Sheet::new(json!({"kind":"code","title":"Find DTS Enabler",
            "text":"Scan for the Homebrew listing, or open Homebrew Channel from LG Home and choose DTS Enabler.",
            "note":"After installation, turn it on in DTS Enabler.","address":LISTING,"wide":true,
            "qr":self.ui.qr(LISTING),"buttons":[{"label":"Done","danger":false}],"at":0}), vec![Action::Close]));
    }
}
