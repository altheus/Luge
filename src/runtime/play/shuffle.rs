use super::{json, Launch, Play, Rc, Run, Session, Value};
use crate::runtime::details::shuffle::{Advance, Shuffle};

// Silo sends zero for a manual Next and increments the count on automatic
// continuation. Only the latter may follow a server-selected replacement.
pub(super) fn playback_advance(message: &Value, run: &Run) -> Option<Advance> {
    let next = run.next.take()?;
    match message["count"].as_u64()? {
        0 => Some(Advance::Confirmed(next["Id"].as_str().filter(|id| !id.trim().is_empty())?.into())),
        count => Some(Advance::Automatic(count)),
    }
}

impl Play {
    pub(crate) fn start_shuffle(self: &Rc<Self>, who: Session, pick: Shuffle, watch: Value, count: Option<u64>) {
        if who.temporary() || self.ui.client().check(&who).is_err() || self.active.get().is_some()
            || self.ui.current_panel() != 0 || !pick.at_origin(&self.ui,&who)
            || !pick.matches_watch(&watch) {
            return
        }
        self.open(who, pick.current.clone(), json!(0), json!({}), Launch {
            shuffle: Some(pick), watch: Some(watch), played: count.unwrap_or_default(),
            goes_on: count.is_some(), ..Launch::default()
        });
    }

    pub(super) fn shuffle_exit(&self, run: &Run, how: &str, message: &Value) -> bool {
        let Some(pick) = &run.shuffle else { return false };
        match how {
            "next" => {
                let advance = playback_advance(message, run);
                let details = self.host.details();
                details.left(&run.item, message["at"].as_f64().unwrap_or_default(), false);
                self.host.outdate(&run.who);
                if self.owns(run) && self.count.get() == run.n {
                    if let Some(advance) = advance {
                        details.advance_shuffle(&run.who, pick, advance);
                    } else if self.ui.current_panel() == 0 && pick.at_origin(&self.ui, &run.who) {
                        self.ui.notice("No other title is available.");
                    }
                }
                true
            }
            "stop" => {
                self.host.details().stop_shuffle(&run.who, pick);
                false
            }
            _ => {
                // Even a stale transport event must never reach normal follow.
                run.next.take();
                run.previous.take();
                false
            }
        }
    }
}
