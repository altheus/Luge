use super::{Action, Editor, Row, Sheet, State};
use crate::runtime::lossless::{self as audio, Consent};
use plx_os::tv::{lossless::Action as Operation, receiver};

#[derive(Clone, Copy)]
pub(super) enum Choice { Open, Enable, Later, Repair, Remove, ConfirmRemove, Refresh, Cancel }

impl Editor {
    #[cfg(feature = "tv")]
    pub(super) fn follow_receiver(&self) {
        receiver::refresh();
        self.state.borrow_mut().audio_setup = None;
        self.spawn(|e| async move {
            use crate::runtime::picture;
            let mut display = picture::display();
            let mut last = audio::status();
            let mut busy = e.ui.lossless().busy();
            while e.visible() {
                e.ui.delay(650).await;
                if !e.visible() { break }
                let next = audio::status();
                let running = e.ui.lossless().busy();
                let panel = picture::display();
                let check = !running && !next.checking && !next.device && next.link.ready()
                    && audio::mode(&e.ui) != "off" && e.state.borrow().primary
                    && e.ui.lossless().primary(&e.ui,&e.who) && e.state.borrow().audio_setup.is_none()
                    && e.ui.lossless().state(&e.ui) != Consent::Cleanup;
                if check {
                    let result = audio::prerequisites(&e.ui, || e.visible()
                        && e.ui.lossless().primary(&e.ui,&e.who)).await;
                    if !e.visible() { break }
                    if e.ui.lossless().primary(&e.ui,&e.who) { e.state.borrow_mut().audio_setup = Some(result); }
                }
                if check || (next, running, panel) != (last, busy, display) {
                    display = panel;
                    last = next;
                    busy = running;
                    if e.state.borrow().over.is_none() { e.draw(); }
                }
            }
        });
    }

    pub(super) fn audio_rows(&self, s: &State, rows: &mut Vec<Row>) {
        let ui = &self.ui;
        let mode = audio::mode(ui);
        let status = audio::status();
        rows.push(Row::value("receiver-output", "Audio output", &audio::output(status, mode),
            Action::Audio(Choice::Refresh)));
        if !s.primary || !ui.lossless().primary(ui, &self.who) { return }
        let controller = ui.lossless();
        if controller.removing() {
            rows.push(Row::fixed("Lossless audio", "Removing access…"));
            return
        } else if controller.busy() {
            rows.push(Row::value("lossless-access", "Setting up audio…", "Cancel", Action::Audio(Choice::Cancel)));
            return
        }
        let state = controller.state(ui);
        if state != Consent::Cleanup {
            if status.device {
                rows.push(Row::fixed("Lossless audio", if state == Consent::Approved { "Access verified" } else { "Existing provider" }));
            } else if mode == "off" || status.checking || !status.link.ready() {
                rows.push(Row::fixed("Lossless audio", if mode == "off" { "Off" } else if status.checking {
                    "Checking…"
                } else { "Needs compatible eARC" }));
            } else if s.audio_setup != Some(Ok(())) {
                let label = match s.audio_setup {
                    None => "Checking support…",
                    Some(Err(plx_os::tv::lossless::Problem::Unsupported)) => "TV not verified",
                    _ => "Needs rooted Homebrew Channel",
                };
                rows.push(Row::value("lossless-check", "Lossless audio", label, Action::Audio(Choice::Refresh)));
            } else {
                let (label, choose) = match state {
                    Consent::Approved => ("Check access", Choice::Repair),
                    _ => ("Set up", Choice::Open),
                };
                rows.push(Row::value("lossless-access", "Lossless audio", label, Action::Audio(choose)));
            }
        }
        // A reinstall can remove local state before the provider receipt.
        rows.push(Row::value("lossless-remove", "Remove Luge audio access",
            if state == Consent::Cleanup { "Cleanup pending" } else { "" },
            Action::Audio(Choice::Remove)).with("danger", true));
    }

    pub(super) fn audio_choice(&self, choice: Choice) {
        if matches!(choice, Choice::Refresh) {
            let result = self.state.borrow_mut().audio_setup.take();
            let why = result.and_then(Result::err).map(audio::words)
                .unwrap_or_else(|| audio::reason(audio::status(), audio::mode(&self.ui)));
            self.ui.notice(why);
            receiver::refresh();
            self.draw();
            return
        }
        let ui = &self.ui;
        if !self.visible() || !self.state.borrow().primary || !ui.lossless().primary(ui, &self.who) {
            self.draw();
            return
        }
        let controller = ui.lossless();
        if matches!(choice, Choice::Open | Choice::Enable | Choice::Repair)
            && self.state.borrow().audio_setup != Some(Ok(())) {
            self.draw();
            return
        }
        let operation = match choice {
            Choice::Refresh => return,
            Choice::Open => {
                self.over(Sheet::new(audio::sheet(), vec![Action::Audio(Choice::Later), Action::Audio(Choice::Enable)]));
                return
            }
            Choice::Later => { controller.postpone(ui); self.draw(); return }
            Choice::Remove => {
                self.ask("Remove Luge audio access?",
                    "Homebrew Channel will use root access to remove only Luge’s setup and stop automatic repair. Other apps keep their settings. A shared driver stays loaded until restart.",
                    "Remove", Action::Audio(Choice::ConfirmRemove));
                return
            }
            Choice::Cancel => { controller.cancel(); self.draw(); return }
            Choice::Enable => Operation::Enable,
            Choice::Repair => Operation::Repair,
            Choice::ConfirmRemove => Operation::Remove,
        };
        let Some(request) = controller.request(ui, &self.who, operation) else {
            self.draw();
            return
        };
        // A setup check is evidence for one offer. Never reuse that
        // positive result after an operation has newer platform evidence.
        self.state.borrow_mut().audio_setup = None;
        self.draw();
        self.spawn(move |e| async move {
            let current = || e.visible() && e.state.borrow().primary;
            let message = e.ui.lossless().run(&e.ui, &e.who, request, &current).await;
            if e.visible() {
                e.state.borrow_mut().audio_setup = None;
                e.ui.notice(message);
                e.draw();
            }
        });
    }
}
