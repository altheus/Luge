use super::*;
use crate::localize::Key as K;
use crate::runtime::{
    catalog::home::{self, Dismissals, HomeCache},
    client::Request,
    prefs::settings,
    titles::cards::{EPISODE_SPOILERS, spoiler_values},
};

const ART: &str = "ui.title_art";

#[derive(Default)]
pub(super) struct Rails {
    retry_visit: Option<u64>,
    known: HashMap<String, Vec<Value>>,
    cache: HomeCache,
    actions: Dismissals,
    going: HashMap<u64, Value>,
    refresh: u64,
    // Only the current Home read can still return a pre-save layout.
    confirmed_during_read: Option<Vec<Value>>,
    sequence: u64,
    art_read: bool,
    art_settled: bool,
    art_revision: u64,
}

impl Rails {
    pub(super) fn mark(&mut self, who: &Session, change: &WatchMark) {
        self.cache.mark(who.fields(), change, None);
        for rows in self.known.values_mut() { change.apply_rails(rows); }
    }

    // Completions and reads can share the same millisecond.
    fn order(&mut self) -> f64 {
        self.sequence += 1;
        self.sequence as f64
    }

    fn home(&self, who: &Value) -> Option<Vec<Value>> {
        let rows = self.cache.cached(who)?;
        Some(home::without_removed(rows, &self.going.values().collect::<Vec<_>>()))
    }
}

impl Browse {
    // Back can expose the same Home rows before a library write settles.
    // The full watched listener would also edit unrelated, newer visits.
    pub(super) fn bind_home_mark(&self) {
        let weak = Rc::downgrade(&self.state);
        let layout_writes = self.layout_writes.clone();
        self.ui.bind_home_mark(move |who, change, popped| {
            let state = weak.upgrade()?;
            let mut state = state.borrow_mut();
            if !state.owner.as_ref()?.same_page_scope(who) { return None }
            let ticket = state.rails.cache.prepare_mark(who.fields(), change)?;
            let generation = state.generation;
            let (weak, who, layout_writes) = (weak.clone(), who.clone(), layout_writes.clone());
            Some(Box::new(move |ui: &Ui, change: &WatchMark| {
                if ticket.upgrade().is_none() || ui.viewer() != generation || ui.client().check(&who).is_err() {
                    return
                }
                let Some(state) = weak.upgrade() else { return };
                {
                    let rails = &mut state.borrow_mut().rails;
                    rails.cache.mark(who.fields(), change, Some(rails.refresh));
                }
                if let Some(apply) = popped { apply(ui, change); }
                if !ui.at("rails", "home") { return }
                let browse = Browse { ui: ui.clone(), state, layout_writes };
                if let Ok(p) = browse.page() { browse.repaint_home(&p); }
            }))
        });
    }

    pub(crate) fn with_home_cache<T>(&self, who: &Session, work: impl FnOnce(&mut HomeCache) -> T) -> Result<T> {
        self.ui.client().check(who)?;
        if !who.temporary() { self.bind_viewer(who); }
        Ok(work(&mut self.state.borrow_mut().rails.cache))
    }

    #[cfg(test)]
    pub(crate) fn cached_home_rails(&self, who: &Session) -> Option<Vec<Value>> {
        self.with_home_cache(who, |cache| cache.cached(who.fields()).map(<[Value]>::to_vec)).ok().flatten()
    }

    pub(crate) fn recent_home_rails(&self, who: &Session) -> Vec<Value> {
        let now = self.ui.now() as i64;
        self.with_home_cache(who, |cache| cache.recent(who.fields(), now).unwrap_or_default().to_vec())
            .unwrap_or_default()
    }

    pub(crate) fn home_layout_confirmed(&self, who: &Session, rows: &[Value]) {
        if who.temporary() || !self.ui.at("rails", "home") { return }
        let Ok(p) = self.page() else { return };
        if !p.who.same_page_scope(who) { return }
        self.state.borrow_mut().rails.confirmed_during_read = Some(rows.to_vec());
        self.repaint_home(&p);
    }

    pub(crate) fn outdate_home_rails(&self, who: &Session) {
        let _ = self.with_home_cache(who, |cache| cache.outdate(who.fields()));
    }

    pub(crate) fn forget_home_rails(&self, server: &str, user: &str) {
        let mut state = self.state.borrow_mut();
        let root = server.trim().trim_end_matches('/');
        if state.owner.as_ref().is_some_and(|s| s.server().trim().trim_end_matches('/') == root && s.fields()["userId"] == user) {
            state.rails.cache.clear();
            state.rails.confirmed_during_read = None;
            state.rails.refresh += 1;
            state.rails.going.clear();
            state.rails.actions.clear();
        }
    }

    pub(crate) fn choose_title_art(&self, show: bool) {
        let Ok(p) = self.page() else { return };
        let Ok(cards) = self.ui.cards(&p.who) else { return };
        let readiness_changed = {
            let mut state = self.state.borrow_mut();
            state.rails.art_read = true;
            state.rails.art_revision += 1;
            !std::mem::replace(&mut state.rails.art_settled, true)
        };
        let display_changed = std::mem::replace(&mut cards.borrow_mut().display.title_art, show) != show;
        if display_changed || readiness_changed { self.repaint_home(&p); }
    }

    pub(crate) fn choose_spoilers(&self, images: bool, descriptions: bool) {
        let Ok(p) = self.page() else { return };
        let Ok(cards) = self.ui.cards(&p.who) else { return };
        let changed = cards.borrow_mut().protect_episodes(images, descriptions);
        if changed { self.repaint_home(&p); }
    }

    async fn effective(&self, who: &Session, keys: &[&str]) -> Result<Value> {
        let client = self.ui.client();
        let data = settings::effective_request(&client.device_id()?, keys);
        let reply = client.request(who, Request::get(text(&data["path"])).television()).await?;
        settings::effective_rows(&reply).ok_or_else(Error::invalid)
    }

    fn restore_appearance(&self, p: &Page) -> Result<()> {
        let art = {
            let mut state = self.state.borrow_mut();
            let rails = &mut state.rails;
            if rails.art_read { return Ok(()) }
            rails.art_read = true;
            rails.art_revision
        };
        // Do not request logos while waiting for the viewer's preference.
        let cards = self.ui.cards(&p.who)?;
        let spoilers = cards.borrow().spoiler_revision();
        cards.borrow_mut().display.title_art = false;
        let (this, p) = (self.clone(), p.clone());
        self.ui.spawn(async move {
            if !this.live(&p) { return }
            let (mut show, mut protection, mut retry) = (true, None, false);
            let [images, descriptions] = EPISODE_SPOILERS;
            match this.effective(&p.who, &[ART, images, descriptions]).await {
                Ok(values) => {
                    show = values[ART]["value"] != false;
                    protection = spoiler_values(&values);
                }
                Err(error) if error.answered(422) && this.live(&p) &&
                    this.state.borrow().rails.art_revision == art => {
                    protection = match this.effective(&p.who, &EPISODE_SPOILERS).await {
                        Ok(values) => spoiler_values(&values),
                        Err(error) if error.answered(422) => Some((false, false)),
                        Err(_) => {
                            retry = true;
                            None
                        }
                    };
                    if !this.live(&p) { return }
                    if let Ok(values) = this.effective(&p.who, &[ART]).await {
                        show = values[ART]["value"] != false;
                    }
                }
                Err(_) => retry = true,
            }
            if !this.live(&p) { return }
            if cards.borrow().spoiler_revision() == spoilers {
                if let Some((images, descriptions)) = protection {
                    this.choose_spoilers(images, descriptions);
                }
            }
            if this.state.borrow().rails.art_revision == art {
                this.choose_title_art(show);
                if retry { this.state.borrow_mut().rails.art_read = false; }
            }
        });
        Ok(())
    }

    fn paint_rails(&self, p: &Page, id: &str, rails: &[Value]) -> Result<()> {
        let cards = self.ui.cards(&p.who)?;
        cards.borrow_mut().begin_badge_page(self.ui.visit());
        let mut rows = vec![];
        for rail in rails {
            let mut row = cards.borrow_mut().row(rail, true)?;
            if list(&row["cards"]).is_empty() { continue }
            if id == "home" && !childs_app(p.who.fields()) && home::is_progress_row(rail) {
                for card in row["cards"].as_array_mut().unwrap() {
                    if list(&rail["items"]).iter().any(|i| i["Id"] == card["id"] && i["LibraryId"] == card["library"] && home::home_dismissal(i).is_some()) {
                        card["hold"] = json!({"name":"cardMenu","args":[rail["id"],card["id"]]});
                    }
                }
            }
            rows.push(row);
        }
        let empty = (rows.is_empty() && matches!(id, "home" | "foryou")).then(|| json!({
            "title": self.ui.language().caption(K::LugeBrowseEmptyHome, "Nothing to watch yet"),
            "settings": id == "home"
        }));
        let poster_size = cards.borrow().poster_size;
        let title_art_pending = id == "home" && !self.state.borrow().rails.art_settled;
        self.ui.page("rails", id, json!({"rows":rows, "empty":empty, "poster_size":poster_size,
            "title_art_pending":title_art_pending}));
        if self.current(p) && self.ui.at("rails", id) {
            let (this, page, id) = (self.clone(), p.clone(), id.to_owned());
            self.ui.read_card_badges(&p.who, false, move |enabled| {
                if !enabled || !this.current(&page) || !this.ui.at("rails", &id) { return }
                if id == "home" { this.repaint_home(&page); return }
                let rows = this.state.borrow().rails.known.get(&id).cloned();
                if let Some(rows) = rows { let _ = this.paint_rails(&page, &id, &rows); }
            });
        }
        Ok(())
    }

    fn repaint_home(&self, p: &Page) {
        if !self.live(p) || !(self.ui.at("rails", "home") || self.ui.open().0 == "settings") { return }
        let rows = self.state.borrow().rails.home(p.who.fields());
        if let Some(rows) = rows { let _ = self.paint_rails(p, "home", &rows); }
    }

    pub(super) fn retry_rails(&self, id: String) {
        let Ok(page) = self.page() else { return };
        {
            let mut state = self.state.borrow_mut();
            if state.rails.retry_visit == Some(page.visit) { return }
            state.rails.retry_visit = Some(page.visit);
        }
        let app = self.clone();
        self.ui.spawn(async move {
            if !app.current(&page) { return }
            let result = app.load_rails(&page, &id).await;
            if !app.live(&page) { return }
            {
                let mut state = app.state.borrow_mut();
                if state.rails.retry_visit == Some(page.visit) { state.rails.retry_visit = None; }
            }
            if let Err(error) = result {
                if error != Error::Changed && app.current(&page) {
                    app.ui.failed("rails", &id, &error.text("This page couldn't be loaded."));
                }
            }
        });
    }

    pub(super) async fn load_rails(&self, p: &Page, id: &str) -> Result<()> {
        let mut parts = id.split(':');
        let section = parts.next().unwrap_or_default();
        let library = parts.next().unwrap_or_default();
        let home = section == "home";
        let scoped = matches!(section, "movies" | "series");
        if home { self.restore_appearance(p)?; }
        let (ticket, from, before) = {
            let mut state = self.state.borrow_mut();
            let rails = &mut state.rails;
            let before = if home {
                rails.refresh += 1;
                rails.confirmed_during_read = None;
                rails.home(p.who.fields())
            } else { rails.known.get(id).cloned() };
            (rails.refresh, rails.order(), before)
        };
        if let Some(rows) = &before { self.paint_rails(p, id, rows)?; }
        let mut partial = false;
        let result = async {
            let api = self.ui.library(&p.who)?;
            if home {
                let read = api.home_sections().await?;
                let state = self.state.borrow();
                let prior = state.rails.cache.recoverable(p.who.fields(), self.ui.now() as i64);
                let (rows, missed) = read.finish(prior.or_else(|| before.as_ref().map(|_| &[][..])))?;
                partial = missed;
                return Ok(Value::Array(rows))
            }
            if section == "foryou" { return api.get_for_you_rails().await }
            let selected = if scoped { self.selected_library(p, section, library).await? } else { None };
            if !self.current(p) { return Err(Error::Changed) }
            api.get_libraries_rails(selected.as_slice()).await
        }.await;
        if !self.current(p) || (home && self.state.borrow().rails.refresh != ticket) { return Ok(()) }
        match result {
            Ok(Value::Array(rows)) if home => {
                let now = self.ui.now() as i64;
                let visible = {
                    let mut state = self.state.borrow_mut();
                    let rails = &mut state.rails;
                    let mut rows = rails.actions.without_removed_since(p.who.fields(), &rows, from);
                    if let Some(before) = &before {
                        rails.cache.reconcile_mark(p.who.fields(), ticket, before, &mut rows);
                    }
                    // Keep the new cards even on a cold start. A detached
                    // save may have confirmed after this read started.
                    if let Some(layout) = rails.confirmed_during_read.take() {
                        rows = crate::runtime::catalog::layout::project(&rows, &layout);
                    }
                    let saved = rails.cache.store_refresh(&self.ui.saved().store.borrow(), p.who.fields(), rows, now, partial);
                    home::without_removed(&saved, &rails.going.values().collect::<Vec<_>>())
                };
                if partial { self.ui.notice("Some rows couldn’t update. Open Home again to retry."); }
                self.paint_rails(p, id, &visible)
            }
            Ok(Value::Array(rows)) => {
                self.paint_rails(p, id, &rows)?;
                self.state.borrow_mut().rails.known.insert(id.into(), rows);
                Ok(())
            }
            Ok(_) => Err(Error::invalid()),
            Err(error) if scoped && error.answered(404) => {
                let instead = format!("browse:{section}:{library}");
                self.ui.page("lead", "", json!([["rails",id],["grid",instead]]));
                self.ui.show("grid", &instead);
                Ok(())
            }
            Err(error) if home && matches!(error.status(), Some(401 | 403)) => {
                self.state.borrow_mut().rails.cache.clear();
                self.paint_rails(p, id, &[])?;
                Err(error)
            }
            Err(error) if section == "foryou" && matches!(error.status(), Some(401 | 403)) => {
                self.state.borrow_mut().rails.known.remove(id);
                if before.is_some() { self.paint_rails(p, id, &[])?; }
                Err(error)
            }
            Err(error) if matches!(id, "home" | "foryou") && !matches!(error.status(), Some(401 | 403)) => {
                if before.as_ref().is_none_or(Vec::is_empty) {
                    self.ui.page("rails", id, json!({"rows":[], "empty":{
                        "title":self.ui.language().caption(K::LugeBrowseRailsFailed,"Something went wrong"), "settings":id == "home"
                    }}));
                } else if home { self.ui.notice("Home couldn’t update. Open Home again to retry."); }
                Ok(())
            }
            Err(_) if before.is_some() => {
                if home { self.ui.notice("Home couldn’t update. Open Home again to retry."); }
                Ok(())
            }
            Err(error) => Err(error),
        }
    }

    pub(super) fn card_menu(&self, rail: &str, id: &str, library: Option<&str>) {
        if !self.ui.at("rails", "home") { return }
        let Ok(p) = self.page() else { return };
        if childs_app(p.who.fields()) { return }
        let Some(rows) = self.state.borrow().rails.home(p.who.fields()) else { return };
        let Some(row) = rows.iter().find(|r| r["id"] == rail && home::is_progress_row(r)) else { return };
        let Some(mut item) = list(&row["items"]).iter().find(|i| i["Id"] == id
            && i["LibraryId"].as_str() == library && home::home_dismissal(i).is_some()).cloned() else { return };
        if let Ok(cards) = self.ui.cards(&p.who) {
            if let Ok(Some(prior)) = cards.borrow().item(id, library) {
                crate::runtime::library::cards::preserve_names(&mut item, prior);
            }
        }
        self.menu(&p, &item, Some(text(&row["title"])));
    }

    pub(super) fn remove(&self, p: &Page, item: &Value, title: &str) {
        let Ok(api) = self.ui.library(&p.who) else { return };
        let (ticket, action) = {
            let mut state = self.state.borrow_mut();
            let rails = &mut state.rails;
            let Some(action) = rails.actions.begin(p.who.fields(), item) else { return };
            let Some(ticket) = action["ticket"].as_u64() else { return };
            rails.going.insert(ticket, item.clone());
            (ticket, action)
        };
        self.repaint_home(p);
        let (this,p,title) = (self.clone(),p.clone(),title.to_owned());
        self.ui.spawn(async move {
            let result = api.dismiss_home_item(text(&action["surface"]), text(&action["id"]), text(&action["anchor"])).await;
            if !this.live(&p) { return }
            let changed = {
                let mut state = this.state.borrow_mut();
                let rails = &mut state.rails;
                if rails.going.remove(&ticket).is_none() { return }
                let before = rails.cache.cached(p.who.fields()).map(<[Value]>::to_vec);
                let at = result.is_ok().then(|| rails.order());
                rails.actions.finish(&mut rails.cache, p.who.fields(), &action, at);
                before.as_deref() != rails.cache.cached(p.who.fields())
            };
            if let Err(error) = result {
                if this.current(&p) && error != Error::Changed {
                    this.ui.notice(&error.text(&format!("Couldn't remove this title from {title}.")));
                }
            } else if this.current(&p) && this.ui.at("rails","home") && this.ui.current_panel() == 0 {
                let (app, page) = (this.clone(), p.clone());
                this.ui.ask("Removed from Home", "Undo to bring it back without playing it again.", "Undo",
                    move || app.undo_removal(&page, &action), "Done", false);
            }
            this.repaint_home(&p);
            if changed && this.current(&p) { let _ = this.load_rails(&p, "home").await; }
        });
    }

    fn undo_removal(&self, p: &Page, action: &Value) {
        if !self.current(p) || !self.ui.at("rails","home") || childs_app(p.who.fields()) { return }
        let Ok(api) = self.ui.library(&p.who) else { return };
        let (this,p,action) = (self.clone(),p.clone(),action.clone());
        self.ui.spawn(async move {
            if !this.current(&p) || !this.state.borrow().rails.actions.can_undo(p.who.fields(), &action) { return }
            let result = api.undo_home_dismissal(text(&action["surface"]), text(&action["id"])).await;
            if !this.live(&p) { return }
            if let Err(error) = result {
                if this.current(&p) { this.ui.notice(&error.text("Couldn’t undo the removal.")); }
                return
            }
            this.state.borrow_mut().rails.actions.undo(p.who.fields(), &action);
            this.outdate_home_rails(&p.who);
            if this.ui.at("rails","home") {
                if let Ok(page) = this.page() {
                    if this.load_rails(&page, "home").await.is_err() && this.current(&page) {
                        this.ui.notice("Restored. Open Home again to refresh.");
                    }
                }
            }
        });
    }
}
