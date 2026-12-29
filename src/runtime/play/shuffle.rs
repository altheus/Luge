use super::{json, Launch, Play, Rc, Run, Session, Value};
use crate::runtime::details::shuffle::Shuffle;

impl Play {
    pub(crate) fn start_shuffle(self: &Rc<Self>, who: Session, pick: Shuffle, watch: Value, count: Option<u64>) {
        if who.temporary() || self.ui.client().check(&who).is_err() || self.active.get().is_some()
            || self.ui.current_panel() != 0 || !self.ui.at("series", super::text(&pick.current["SeriesId"]))
            || watch["content_id"] != pick.current["Id"] || watch["series_id"] != pick.current["SeriesId"] {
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
            "next" if run.next.take().is_some() => {
                let details = self.host.details();
                details.left(&run.item, message["at"].as_f64().unwrap_or_default(), false);
                self.host.outdate(&run.who);
                if self.owns(run) && self.count.get() == run.n {
                    details.advance_shuffle(&run.who, pick, message["count"].as_u64().unwrap_or_default());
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
