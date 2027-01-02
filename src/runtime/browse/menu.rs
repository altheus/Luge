use super::*;
use crate::localize::Key as K;
use crate::runtime::{catalog::home::dropped_series_id, titles::cards::meta};

#[derive(Clone, Copy)]
enum Change { Watched(bool), List(bool), Favorite(bool) }

impl Change {
    fn words(self) -> (&'static str, &'static str) {
        match self {
            Self::Watched(on) => (if on { "Marked as watched" } else { "Marked as unwatched" }, "Couldn't change this."),
            Self::List(on) => (if on { "Added to your Watchlist" } else { "Removed from your Watchlist" }, "Couldn't change your watchlist."),
            Self::Favorite(on) => (if on { "Added to your Favorites" } else { "Removed from your Favorites" }, "Couldn't change your favorites."),
        }
    }
}

enum Choice {
    Play, Together, Remove(String), History(String), Launch(Rc<dyn Fn()>), Change(Change), GoToShow(String),
}

impl Browse {
    pub(super) fn title_menu(&self, id: &str, library: Option<&Value>) {
        let Ok(p) = self.page() else { return };
        if self.ui.at("grid","not-interested") {
            self.not_interested_menu(&p,id);
            return
        }
        let Ok(cards) = self.ui.cards(&p.who) else { return };
        let item = {
            let cards = cards.borrow();
            match library {
                Some(scope) => cards.item(id, scope.as_str()),
                None => cards.latest(id),
            }.ok().flatten().cloned()
        };
        if let Some(item) = item {
            if !id.starts_with("request:") && matches!(text(&item["Type"]), "Movie" | "Series" | "Episode") {
                self.menu(&p, &item, None);
            }
        }
    }

    pub(super) fn menu(&self, p: &Page, item: &Value, title: Option<&str>) {
        let launch = if matches!(text(&item["Type"]), "Movie" | "Episode") {
            self.ui.launch_line(item)
        } else { None };
        let revision = self.choices(p, item, title, launch.clone(), None);
        if item["Type"] == "Episode" && !self.ui.at("rails", "home") { return }
        if !matches!(text(&item["Type"]), "Movie" | "Series" | "Episode") { return }
        let Ok(caps) = self.ui.caps(&p.who) else { return };
        let (this,p,item,title) = (self.clone(),p.clone(),item.clone(),title.map(str::to_owned));
        self.ui.spawn(async move {
            let client = this.ui.client();
            let id = text(&item["Id"]);
            let Ok((Value::Bool(list), Value::Bool(favorite))) = pair(
                titles::is_in_watchlist(client, &p.who, &caps, id),
                titles::is_favorite(client, &p.who, &caps, id),
            ).await else { return };
            if this.current(&p) && this.ui.current_panel() == revision {
                this.choices(&p, &item, title.as_deref(), launch, Some((list, favorite)));
            }
        });
    }

    fn choices(&self, p: &Page, item: &Value, title: Option<&str>, launch: Option<Rc<dyn Fn()>>,
               membership: Option<(bool,bool)>) -> u64 {
        let lang = self.ui.language();
        let mut lines = vec![];
        let mut actions = vec![];
        if let Some(title) = title {
            let resume = crate::runtime::catalog::episodes::resume_position(item) > 0.0;
            let label = if resume { lang.caption(K::DetailResume, "Resume") }
                else { lang.caption(K::CommonPlay, "Play") };
            lines.push(json!({"label":label}));
            actions.push(Choice::Play);
            let under = if dropped_series_id(item).is_some() { "Watching this series again brings it back to Home" } else { "" };
            lines.push(json!({"label":format!("Remove from {title}"),"under":under}));
            actions.push(Choice::Remove(title.into()));
        }
        let seen = item["UserData"]["Played"] == true;
        lines.push(json!({"label":lang.watched_action(seen)}));
        actions.push(Choice::Change(Change::Watched(!seen)));
        if let Some(target) = self.history_target(p, text(&item["Id"])) {
            lines.push(json!({"label":lang.caption(K::PersonalHistoryRemove, "Remove from History"),"more":true}));
            actions.push(Choice::History(target));
        }
        if let Some(launch) = launch {
            lines.push(json!({"label":"Play on Another Screen","more":true}));
            actions.push(Choice::Launch(launch));
        }
        if matches!(text(&item["Type"]), "Movie" | "Episode") && crate::runtime::rooms::offered(&self.ui, &p.who) {
            lines.push(json!({"label":lang.caption(K::WatchPartyPickerWatchTogether, "Watch Together"),"more":true}));
            actions.push(Choice::Together);
        }
        if let Some(id) = titles::parent_show(item) {
            lines.push(json!({"label":lang.caption(K::DetailGoToSeries, "Go to Series"),"more":true}));
            actions.push(Choice::GoToShow(id.into()));
        }
        // Late membership reads must never move a focused action.
        if let Some((listed,liked)) = membership {
            lines.push(json!({"label":lang.watchlist_action(listed)}));
            actions.push(Choice::Change(Change::List(!listed)));
            lines.push(json!({"label":lang.favorite_action(liked)}));
            actions.push(Choice::Change(Change::Favorite(!liked)));
        }
        let (this,p,item) = (self.clone(),p.clone(),item.clone());
        self.ui.panel(json!({"action_menu":true,"title":item["Name"],"text":meta(lang,&item,false),"lines":lines}), move |n| {
            if !this.current(&p) { return }
            match actions.get(n) {
                Some(Choice::Play) => {
                    this.ui.close();
                    this.play_card(&p, item.clone());
                }
                Some(Choice::GoToShow(id)) => {
                    this.ui.close();
                    this.ui.go_title(&p.who, "series", id, item["LibraryId"].as_str(), &item["SeriesName"], None);
                }
                Some(Choice::Together) => crate::runtime::rooms::menu(&this.ui, item.clone(), json!({})),
                Some(Choice::Launch(run)) => run(),
                Some(Choice::Remove(title)) => { this.ui.close(); this.remove(&p, &item, title); }
                Some(Choice::History(target)) => this.confirm_history(&p, text(&item["Id"]), target),
                Some(Choice::Change(action)) => { this.ui.close(); this.change(&p, &item, *action); }
                None => {}
            }
        }, None)
    }

    fn change(&self, p: &Page, item: &Value, action: Change) {
        let mark = match action {
            Change::Watched(on) => Some(WatchMark::new(item, text(&item["Id"]), on)),
            _ => None,
        };
        // Even a press on Home can settle after leaving and returning to it.
        let press = mark.as_ref().map(|mark| self.ui.watch_press(&p.who, mark));
        let home = mark.as_ref().and_then(|mark| self.ui.prepare_home_mark(&p.who, mark));
        let (this,p,item) = (self.clone(),p.clone(),item.clone());
        self.ui.spawn(async move {
            if !this.live(&p) { return }
            let client = this.ui.client();
            let id = text(&item["Id"]);
            let result = match action {
                Change::Watched(on) => titles::set_watched(client, &p.who, id, on).await,
                Change::List(on) => titles::set_watchlist(client, &p.who, id, on).await,
                Change::Favorite(on) => titles::set_favorite(client, &p.who, id, on).await,
            };
            if !this.live(&p) { return }
            if press.is_some_and(|ticket| ticket.upgrade().is_none()) { return }
            let current = this.ui.visit() == p.visit;
            if let (Ok(_), Some(mark)) = (&result, mark) {
                this.ui.watches().invalidate_mark(&p.who, p.visit, &mark);
                if current {
                    if this.ui.confirmed_watched(&p.who, &mark).is_err() { return }
                } else if let Some(apply) = home {
                    apply(&this.ui, &mark);
                }
            }
            if !current { return }
            let (done, failed) = action.words();
            match result {
                Ok(_) => {
                    this.ui.notice(done);
                    this.ui.again();
                }
                Err(Error::Changed) => {}
                Err(error) => this.ui.notice(&error.text(failed)),
            }
        });
    }
}
