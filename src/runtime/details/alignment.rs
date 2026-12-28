//! Shared timing for the explicitly selected stored subtitle. Selection
//! itself does no alignment work, and closing a panel never repeats a write.
use super::{provider::{alignment::{self, Failure, State, Status}, stored as inventory},
    search::Search, stored, text, Error, Page, Result, Value};
use serde_json::json;
use std::cell::RefCell;

const TITLE: &str = "Subtitle timing";

#[derive(Clone)]
struct Timing {
    menu: Search,
    stamp: f64,
    pick: Value,
    track: String,
}

enum Action {
    Open,
    Check(State, Receipt),
    Sync(State),
    Reset(State),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Receipt { None, Sync, Reset, ResetDuringSync }

impl Page {
    pub(super) fn timing(&self, watch: &Value, file: &str, pick: &Value) {
        // The film options panel can survive a redraw. Bind the new flow
        // only if the Watch shown in that menu is still the current read.
        let mut page = self.clone();
        page.visit = self.ui().visit();
        let Some(menu) = Search::new(page, watch, file) else { self.ui().close(); return };
        let Some(stamp) = watch["readAt"].as_f64() else { self.ui().close(); return };
        let timing = Timing { menu, stamp, pick: pick.clone(), track: String::new() };
        if !timing.selected() { self.ui().close(); return }
        timing.run(Action::Open);
    }
}

impl Timing {
    fn selected(&self) -> bool {
        self.menu.same_read(self.stamp)
            && self.menu.page.title.borrow().film.choices["storedSubtitle"] == self.pick
    }

    fn retired(&self, revision: u64) -> bool {
        if !self.menu.pending(revision) { return true }
        if self.selected() { return false }
        self.menu.page.ui().close();
        true
    }

    // Consume this panel's state on the first press, including Back.
    fn panel(&self, data: Value, act: impl FnOnce(Self, Option<usize>) + 'static) -> u64 {
        let once = RefCell::new(Some((self.clone(), act)));
        self.menu.panel(data, move |menu, row| {
            let Some((timing, act)) = once.take() else { return };
            if timing.selected() { act(timing, row); } else { menu.page.ui().close(); }
        })
    }

    fn message(&self, words: &str) -> u64 {
        self.panel(json!({"eyebrow":TITLE,"text":words,"lines":[{"label":"Back"}]}),
            |timing, _| timing.menu.options())
    }

    fn run(mut self, action: Action) {
        // This lock outlives Back, viewer changes and navigation until the
        // sent request resolves. A replacement panel cannot race that write.
        let busy = self.menu.page.owner.aligning.clone();
        if busy.get() {
            self.message("A timing change is still in progress. Check again shortly.");
            return;
        }
        let write = matches!(action, Action::Sync(_) | Action::Reset(_));
        if write { busy.set(true); }
        let revision = self.message(if write { "Back closes this panel. A sent request can still finish." }
            else { "Checking subtitle timing…" });
        let ui = self.menu.page.ui().clone();
        ui.spawn(async move {
            let mut receipt = Receipt::None;
            let result = self.request(action, revision, &mut receipt).await;
            if write { busy.set(false); }
            if self.retired(revision) { return }
            match result {
                Ok(Some(state)) => self.show(state, receipt),
                Ok(None) => { self.message("Timing isn’t available for this subtitle."); }
                Err(error) => {
                    let words = match error.status() {
                        _ if receipt == Receipt::ResetDuringSync => "Timing reset. Reopen to check the sync that started during reset.",
                        _ if receipt == Receipt::Reset => "Timing reset. Reopen to check the latest timing.",
                        _ if receipt == Receipt::Sync => "Sync accepted. Reopen to check the latest timing.",
                        Some(412 | 428) => "Timing changed. Reopen subtitle timing to check it.",
                        Some(403 | 404 | 422) => "Timing isn’t available for this subtitle.",
                        _ if write => "Change unconfirmed. Reopen subtitle timing before trying again.",
                        _ => "Couldn’t check timing. Reopen subtitle timing to check again.",
                    };
                    self.message(words);
                }
            }
        });
    }

    async fn request(&mut self, action: Action, revision: u64, receipt: &mut Receipt) -> Result<Option<State>> {
        if self.retired(revision) { return Err(Error::Changed) }
        let page = &self.menu.page;
        let (client, who, file, id) = (page.ui().client(), &page.who, &self.menu.file, text(&self.pick["id"]));
        let state = match action {
            Action::Open => {
                let list = inventory::list(client, who, file).await?;
                if self.retired(revision) { return Err(Error::Changed) }
                let Some(row) = list.rows(client, who, file)?.iter()
                    .find(|row| stored::choice(file, row) == self.pick) else { return Ok(None) };
                self.track = format!("{} · {}", row.detail, row.label);
                let Some(state) = alignment::inspect(client, who, file, &list, id,
                    &|| self.retired(revision)).await? else { return Ok(None) };
                state
            }
            Action::Check(state, previous) => {
                // Refresh follows this job, even when its next read fails.
                // A later job must not inherit the reset acknowledgement.
                if state.active() && previous == Receipt::ResetDuringSync { *receipt = previous; }
                state
            }
            Action::Sync(state) => {
                let result = state.start(client, who, file, id, &|| self.retired(revision)).await?;
                *receipt = Receipt::Sync;
                if result.active() { return Ok(Some(result)) }
                result
            }
            Action::Reset(state) => {
                let result = state.reset(client, who, file, id, &|| self.retired(revision)).await?;
                *receipt = if result.active() { Receipt::ResetDuringSync } else { Receipt::Reset };
                // A job can start between GET and PUT. Follow that exact job
                // even though the reset itself restored the original timing.
                if !result.active() && synced(&result).is_none() { return Ok(Some(result)) }
                result
            }
        };
        // Timing can be read before the server attaches its latest job.
        // Once we first see Synced, get one fresh snapshot of that job.
        let before = synced(&state).map(str::to_owned);
        let expected = state.job().map(|job| job.0.to_owned());
        let mut fresh = state.read(client, who, file, id, &|| self.retired(revision)).await?;
        if *receipt != Receipt::None && fresh.job().map(|job| job.0) != expected.as_deref() { return Err(Error::Changed) }
        if let Some(job) = synced(&fresh).filter(|job| Some(*job) != before.as_deref()) {
            let expected = job.to_owned();
            fresh = fresh.read(client, who, file, id, &|| self.retired(revision)).await?;
            if synced(&fresh) != Some(expected.as_str()) { return Err(Error::Changed) }
        }
        Ok(Some(fresh))
    }

    fn show(&self, state: State, receipt: Receipt) {
        let status = match state.job() {
            Some((_, Status::Pending, _)) => "Sync queued.",
            Some((_, Status::Running, _)) => "Sync in progress.",
            _ if receipt == Receipt::Reset && state.timing() == (0, 1.0) => "Timing reset.",
            Some((_, Status::Synced, _)) => "Last sync completed.",
            Some((_, Status::AlreadySynced, _)) => "Already in sync.",
            Some((_, Status::NoMatch, _)) => "No audio match.",
            Some((_, Status::Failed, reason)) => match reason {
                Some(Failure::SubtitleChanged) => "Sync stopped. The subtitle changed.",
                Some(Failure::NoAudio) => "Sync failed. No usable audio.",
                Some(Failure::Unavailable) => "Audio analysis unavailable.",
                _ => "Sync failed.",
            },
            None => "",
        };
        let mut lines = vec![json!({"label":"Refresh","under":self.track})];
        if !state.active() {
            lines.push(json!({"label":"Sync to audio","more":true}));
            if state.can_reset() { lines.push(json!({"label":"Reset timing","more":true})); }
        }
        lines.push(json!({"label":"Back"}));
        let prefix = if receipt == Receipt::ResetDuringSync && state.timing() == (0, 1.0) { "Timing reset. " } else { "" };
        let words = format!("{prefix}{status} {}", correction(&state));
        self.panel(json!({"eyebrow":TITLE,"text":words.trim(),"lines":lines}), move |timing, row| {
            match row {
                Some(0) => timing.run(Action::Check(state, receipt)),
                Some(1) if !state.active() => timing.confirm(state, false),
                Some(2) if state.can_reset() => timing.confirm(state, true),
                _ => timing.menu.options(),
            }
        });
    }

    fn confirm(&self, state: State, reset: bool) {
        let label = if reset { "Reset timing" } else { "Sync to audio" };
        let words = if reset { "Restore original timing for everyone using this subtitle?" }
            else { "Sync this subtitle to audio for everyone using this version?" };
        self.panel(json!({"eyebrow":label,"at":0,"text":format!("{words} {}", correction(&state)),
            "lines":[{"label":"Cancel"},{"label":label,"under":self.track}]}), move |timing, row| {
            if row == Some(1) { timing.run(if reset { Action::Reset(state) } else { Action::Sync(state) }); }
            else { timing.show(state, Receipt::None); }
        });
    }
}

fn synced(state: &State) -> Option<&str> {
    state.job().and_then(|(id, status, _)| (status == Status::Synced).then_some(id))
}

fn correction(state: &State) -> String {
    match state.timing() {
        (0, 1.0) => "Original timing.".into(),
        (ms, scale) => format!("Offset {ms:+} ms · Scale {scale}"),
    }
}
