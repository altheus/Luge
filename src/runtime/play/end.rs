//! A terminal film may leave an intent, never a live player or a Watch.
//! Only the panel revision and slot leave the owner. Its Watch is read on OK.
mod shuffle;

use super::{json, playback, text};
use crate::localize::Key;
use super::{pin, poll_fn, Cell, Future, Play, Poll, Rc, RefCell, Run, Session, Shared, Ui, Value};

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Origin {
    level: u64,
    room: u64,
    viewer: u64,
}

impl Origin {
    pub(super) fn new(ui: &Ui) -> Self {
        Self { level: ui.level_generation(), room: ui.room_epoch(), viewer: ui.viewer() }
    }
}

#[derive(Clone, Copy)]
enum Kind { Deck, Shuffle }

#[derive(Default)]
pub(super) struct State {
    pending: Cell<Option<(u64, Kind)>>,
    owner: RefCell<Option<Rc<Owner>>>,
}

struct Owner {
    n: u64,
    origin: Origin,
    who: Session,
    cancelled: Shared<()>,
    panel: Cell<u64>,
    picking: Cell<bool>,
    targets: RefCell<Vec<Value>>,
}

impl Owner {
    async fn until_cancelled<T>(&self, work: impl Future<Output = Option<T>>) -> Option<T> {
        let mut cancelled = pin!(self.cancelled.wait());
        let mut work = pin!(work);
        poll_fn(|cx| {
            if cancelled.as_mut().poll(cx).is_ready() { Poll::Ready(None) }
            else { work.as_mut().poll(cx) }
        }).await
    }
}

impl Play {
    pub(in crate::runtime) fn dismiss_end(&self) { self.cancel_end(self.count.get()); }

    // A delayed Back belongs to the completed run that offered the choices.
    pub(super) fn cancel_end(&self, n: u64) {
        if self.end.pending.get().is_some_and(|(id, _)| id == n) { self.end.pending.set(None); }
        if !self.end.owner.borrow().as_ref().is_some_and(|o| o.n == n) { return }
        if let Some(owner) = self.end.owner.take() {
            owner.cancelled.finish(());
            if owner.panel.get() != 0 && self.ui.current_panel() == owner.panel.get() {
                self.ui.close();
            }
        }
    }

    fn end_scope(&self, n: u64, origin: Origin, who: &Session, panel: u64) -> bool {
        self.count.get() == n && self.active.get().is_none()
            && origin == Origin::new(&self.ui) && self.ui.depth() > 0
            && self.ui.current_panel() == panel && !who.temporary()
            && self.ui.client().check(who).is_ok()
            && self.ui.session().is_ok_and(|session| session.same_page_scope(who))
    }

    pub(super) fn remember_end(&self, run: &Run, cause: &str) {
        if run.room.is_some() || !self.end_scope(run.n, run.origin, &run.who, 0) { return }
        let kind = match (cause, &run.shuffle) {
            ("natural", None) => Kind::Deck,
            ("shuffle", Some(pick)) if pick.current["Id"] == run.id() => Kind::Shuffle,
            _ => return,
        };
        self.end.pending.set(Some((run.n, kind)));
    }

    pub(super) fn release_end(self: &Rc<Self>, run: &Run) {
        let Some((_, kind)) = self.end.pending.get().filter(|(n, _)| *n == run.n) else { return };
        self.end.pending.set(None);
        if !self.end_scope(run.n, run.origin, &run.who, 0) { return }
        let owner = Rc::new(Owner {
            n: run.n, origin: run.origin, who: run.who.clone(),
            panel: Cell::new(0), picking: Cell::new(false),
            cancelled: Shared::default(), targets: RefCell::default(),
        });
        self.end.owner.replace(Some(owner.clone()));
        if let Kind::Shuffle = kind {
            if let Some(pick) = &run.shuffle { self.read_shuffle(owner, pick.clone(), false); }
            return
        }
        let (play, item) = (self.clone(), run.item.clone());
        self.ui.spawn(async move {
            let valid = || play.end_current(&owner);
            let cards = owner.until_cancelled(async {
                const KEY: &str = "playback.next_up_enabled";
                if !valid() { return None }
                let settings = play.ui.effective_until(&owner.who, &[KEY], &|| !valid()).await.ok()?;
                if !valid() || settings[KEY]["value"] != true { return None }
                play.load_deck(&owner.who, &item, valid).await.ok()
            }).await;
            if !cards.is_some_and(|cards| play.present_end(&owner, cards, false)) {
                play.cancel_end(owner.n);
            }
        });
    }

    fn present_end(self: &Rc<Self>, owner: &Rc<Owner>, items: Vec<Value>, failed: bool) -> bool {
        if !self.end_current(owner) { return false }
        let Ok(cards) = self.ui.cards(&owner.who) else { return false };
        let mut targets = Vec::new();
        let mut lines = Vec::new();
        for item in items {
            let shown = cards.borrow().for_display(&item);
            let Some(title) = self.title(&owner.who, &shown, &Value::Null) else { continue };
            let label = text(&title["main"]).trim();
            let under = text(&title["sub"]).trim();
            if label.is_empty() { continue }
            lines.push(json!({"label":label,"under":under}));
            targets.push(item);
        }
        if lines.is_empty() || !self.end_current(owner) { return false }
        owner.targets.replace(targets);
        owner.picking.set(false);
        let (play, visit) = (Rc::downgrade(self), Rc::downgrade(owner));
        let (back, n) = (play.clone(), owner.n);
        let lang = self.ui.language();
        let words = if failed { lang.word(Key::LugeBrowseRailsFailed) } else { "" };
        let revision = self.ui.panel(json!({"title":lang.word(Key::LugePlayerOnDeck),
            "text":words,"at":0,"resetFocus":true,"lines":lines}), move |slot| {
            if let (Some(play), Some(owner)) = (play.upgrade(), visit.upgrade()) {
                play.pick_end(owner, slot);
            }
        }, Some(Rc::new(move || {
            if let Some(play) = back.upgrade() { play.cancel_end(n); }
        })));
        owner.panel.set(revision);
        true
    }

    fn pick_end(self: &Rc<Self>, owner: Rc<Owner>, slot: usize) {
        if !self.end_current(&owner) { self.cancel_end(owner.n); return }
        let Some(item) = owner.targets.borrow().get(slot).cloned() else { return };
        if owner.picking.replace(true) { return }
        let play = self.clone();
        self.ui.spawn(async move {
            if !play.end_current(&owner) { play.cancel_end(owner.n); return }
            let ready = owner.until_cancelled(playback::ShelfWatch::prepare(&play.ui, &owner.who, &item)).await;
            if !play.end_current(&owner) { play.cancel_end(owner.n); return }
            let watch = ready.and_then(|r| r.finish(&play.ui, &owner.who, &item))
                .filter(|watch| play.end_file_matches(&owner.who, &item, watch));
            if let Some(watch) = watch {
                // Starting normally consumes the panel and cannot create an in-play return.
                play.start_ready(owner.who.clone(), item, Value::Null, json!({}), watch);
            }
            if play.end_current(&owner) {
                let targets = owner.targets.take();
                if !play.present_end(&owner, targets, true) { play.cancel_end(owner.n); }
            }
        });
    }

    fn end_file_matches(&self, who: &Session, item: &Value, watch: &Value) -> bool {
        let Some(file) = playback::select_playback_version(watch, &json!({}), self.ui.resolution_for(who))
            else { return false };
        let scoped = |raw: &Value| raw.is_null() || item["LibraryId"].as_str().is_some_and(|id|
            raw == id || raw.as_u64().is_some_and(|n| n.to_string() == id));
        watch["available"] != false && file["available"] != false
            && (watch["unreadable"].is_null() || watch["unreadable"] == false)
            && (file["unreadable"].is_null() || file["unreadable"] == false)
            && (watch["type"].is_null() || watch["type"] == if item["Type"] == "Movie" { "movie" } else { "episode" })
            && (watch["season_number"].is_null() || watch["season_number"] == item["ParentIndexNumber"])
            && (watch["episode_number"].is_null() || watch["episode_number"] == item["IndexNumber"])
            && scoped(&watch["library_id"]) && scoped(&file["library_id"])
    }

    fn end_current(&self, owner: &Rc<Owner>) -> bool {
        self.end.owner.borrow().as_ref().is_some_and(|o| Rc::ptr_eq(o, owner))
            && self.end_scope(owner.n, owner.origin, &owner.who, owner.panel.get())
    }
}

#[cfg(test)]
impl Play {
    pub(super) fn end_targets(&self) -> Vec<Value> {
        self.end.owner.borrow().as_ref().filter(|o| self.end_current(o))
            .map(|o| o.targets.borrow().clone()).unwrap_or_default()
    }
}
