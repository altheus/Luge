use super::{json, text, Key, Owner, Play, Rc, Value};
use crate::runtime::details::shuffle::{Advance, Shuffle};

#[derive(Clone, Copy)]
enum Action { Play, Skip, Stop }

impl Play {
    pub(super) fn read_shuffle(self: &Rc<Self>, owner: Rc<Owner>, pick: Shuffle, skip: bool) {
        if owner.picking.replace(true) { return }
        let play = self.clone();
        self.ui.spawn(async move {
            let details = play.host.details();
            let live = || play.end_current(&owner);
            let result = owner.until_cancelled(async {
                Some(details.end_shuffle_pick(&owner.who, &pick, skip, &live).await)
            }).await;
            if !live() { return }
            match result {
                Some(Ok(fresh)) => play.show_shuffle(&owner, fresh),
                _ => {
                    play.cancel_end(owner.n);
                    if skip && details.owns_end_shuffle(&owner.who, &pick) {
                        play.ui.notice(play.ui.language().word(Key::LugePlayerPickAnotherFailed));
                    }
                }
            }
        });
    }

    fn show_shuffle(self: &Rc<Self>, owner: &Rc<Owner>, pick: Shuffle) {
        let lang = self.ui.language();
        let mut lines = Vec::new();
        let mut actions = Vec::new();
        if let Some(next) = &pick.next {
            let Some(title) = self.ui.cards(&owner.who).ok().and_then(|cards| {
                let shown = cards.borrow().for_display(next);
                self.title(&owner.who, &shown, &Value::Null)
            }) else { self.cancel_end(owner.n); return };
            let name = [text(&title["main"]), text(&title["sub"])].into_iter()
                .filter(|s| !s.trim().is_empty()).collect::<Vec<_>>().join(" · ");
            if !name.is_empty() {
                lines.push(json!({"label":lang.word(Key::LugePlayerPlayNow),"under":name}));
                actions.push(Action::Play);
                lines.push(json!({"label":lang.word(Key::LugePlayerPickAnother)}));
                actions.push(Action::Skip);
            }
        }
        lines.push(json!({"label":lang.word(Key::LugePlayerStopShuffling),"danger":true}));
        actions.push(Action::Stop);
        let (play, visit) = (Rc::downgrade(self), Rc::downgrade(owner));
        let (back, n) = (play.clone(), owner.n);
        owner.picking.set(false);
        let revision = self.ui.panel(json!({"title":lang.word(Key::LugePlayerHeadingShuffle),
            "at":0,"resetFocus":true,"lines":lines}), move |slot| {
            let (Some(play), Some(owner), Some(action)) =
                (play.upgrade(), visit.upgrade(), actions.get(slot)) else { return };
            let details = play.host.details();
            if !play.end_current(&owner) || !details.owns_end_shuffle(&owner.who, &pick) {
                play.cancel_end(n);
                return
            }
            match action {
                Action::Stop => {
                    play.cancel_end(n);
                    details.stop_end_shuffle(&owner.who, &pick);
                }
                _ if owner.picking.get() => {}
                Action::Skip => play.read_shuffle(owner, pick.clone(), true),
                Action::Play => {
                    let Some(next) = &pick.next else { return };
                    play.cancel_end(n);
                    details.advance_shuffle(&owner.who, &pick, Advance::Confirmed(text(&next["Id"]).into()));
                }
            }
        }, Some(Rc::new(move || {
            if let Some(play) = back.upgrade() { play.cancel_end(n); }
        })));
        owner.panel.set(revision);
    }
}
