//! Calendar and Arrange run on the core thread. The pages own request
//! tickets and navigation. Only a viewer change retires outstanding saves.
mod sections;
mod add_row;
#[cfg(test)]
mod tests;

use super::{
    arrange::Arrange,
    browse::Browse,
    calendar::Calendar,
    catalog::{self, browse, layout},
    client::{Error, Result, Session},
    tasks::Shared,
    titles,
    ui::Ui,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{cell::RefCell, rc::Rc};
use time::OffsetDateTime;

#[derive(Clone)]
pub(crate) struct Layout {
    ui: Ui,
    browse: Browse,
    state: Rc<RefCell<State>>,
}

#[derive(Default)]
struct State {
    calendar: Calendar,
    arrange: Arrange,
    owner: Option<Rc<Viewer>>,
}

struct Viewer {
    who: Session,
    generation: u64,
}

#[derive(Clone, Copy)]
enum Page {
    Calendar,
    Arrange,
}

impl Page {
    fn name(self) -> &'static str {
        match self {
            Self::Calendar => "calendar",
            Self::Arrange => "arrange",
        }
    }

    fn handle(self, state: &mut State, event: &Value) -> Vec<Value> {
        match self {
            Self::Calendar => state.calendar.handle(event),
            Self::Arrange => state.arrange.handle(event),
        }
    }
}

#[derive(Deserialize)]
struct Job {
    ticket: u64,
    #[serde(flatten)]
    query: Query,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "lowercase")]
enum Query {
    Fetch { start: String, end: String, filter: String },
    Libraries,
    Rails,
    Layout { library: Option<i64> },
    Save { library: Option<i64>, layout: Value, edit: Value },
}

fn summary(rows: &[Value]) -> Value {
    Value::Array(rows.iter().map(|row| {
        let count = row["items"].as_array().map_or(0, Vec::len);
        json!({"id":row["id"], "title":row["title"], "items":count})
    }).collect())
}

impl Layout {
    pub(crate) fn new(ui: Ui, browse: Browse) -> Self {
        Self { ui, browse, state: Default::default() }
    }

    pub(crate) fn forget(&self) {
        let mut state = self.state.borrow_mut();
        state.owner = None;
        let event = json!({"op":"forget"});
        state.calendar.handle(&event);
        state.arrange.handle(&event);
        // The Browse-owned queue outlives each page binding and viewer switch.
    }

    pub(crate) fn on_show(&self, next: &str) {
        let open = self.ui.open().0;
        if open == next { return }
        let mut state = self.state.borrow_mut();
        match open.as_str() {
            "calendar" => state.calendar.handle(&json!({"op":"leave"})),
            "arrange" => state.arrange.handle(&json!({"op":"leave"})),
            _ => return,
        };
    }

    pub(crate) fn show(&self, kind: &str, id: &str) -> bool {
        let page = match kind {
            "calendar" => Page::Calendar,
            "arrange" => Page::Arrange,
            _ => return false,
        };
        let Ok(who) = self.ui.session() else {
            self.forget();
            self.ui.failed(kind, id, "This page couldn't be loaded.");
            return true;
        };
        let previous = self.state.borrow().owner.clone();
        let owner = match previous {
            Some(owner) if self.check(&owner).is_ok() => owner,
            _ => {
                let owner = Rc::new(Viewer { who, generation: self.ui.viewer() });
                self.state.borrow_mut().owner = Some(owner.clone());
                owner
            }
        };
        self.dispatch(page, &owner, json!({"op":"show", "before":self.ui.before().0}));
        true
    }

    pub(crate) fn action(&self, name: &str, args: &[Value]) -> bool {
        if name == "arrangeAdd" {
            if args.is_empty() { self.add_row_menu(); }
            return true
        }
        if name == "arrangeDelete" {
            if let [id] = args {
                if let Some(id) = id.as_str() { self.ask_delete(id); }
            }
            return true
        }
        if name == "arrangeReset" {
            if args.is_empty() { self.ask_reset(); }
            return true
        }
        let page = match name {
            "calFilter" | "calDay" | "calWeek" | "calToday" | "calRetry" => Page::Calendar,
            "arrangePage" | "arrangeMove" | "arrangePlace" | "arrangeShow" => Page::Arrange,
            _ => return false,
        };
        if self.ui.open().0 != page.name() { return true }
        let owner = self.state.borrow().owner.clone();
        if let Some(owner) = owner {
            let mut event = json!({"op":name});
            if let Some(arg) = args.first() { event["arg"] = arg.clone() }
            if let Some(by) = args.get(1) { event["by"] = by.clone() }
            self.dispatch(page, &owner, event);
        }
        true
    }

    fn ask_delete(&self, id: &str) {
        use crate::localize::Key as K;
        if self.ui.open().0 != "arrange" { return }
        let state = self.state.borrow();
        let Some((scope,title)) = state.arrange.custom_to_delete(id) else { return };
        let Some(owner) = state.owner.clone().filter(|v| !v.who.temporary()) else { return };
        drop(state);
        if self.check(&owner).is_err() { return }
        let visit = self.ui.visit();
        let lang = self.ui.language();
        let (this,id) = (self.clone(),id.to_owned());
        let label = lang.word(K::LugeBrowseDeleteRow);
        self.ui.ask(label,&title,label,move || {
            if this.ui.visit() != visit
                || this.state.borrow().arrange.custom_to_delete(&id).map(|row| row.0) != Some(scope) { return }
            this.dispatch(Page::Arrange,&owner,json!({"op":"arrangeDelete","arg":id}));
        },lang.caption(K::CommonCancel,"Cancel"),true);
    }

    fn ask_reset(&self) {
        use crate::localize::Key as K;
        if self.ui.open().0 != "arrange" { return }
        let state = self.state.borrow();
        let Some(scope) = state.arrange.editable_scope() else { return };
        let Some(owner) = state.owner.clone().filter(|v| !v.who.temporary()) else { return };
        drop(state);
        if self.check(&owner).is_err() { return }
        let visit = self.ui.visit();
        let lang = self.ui.language();
        let this = self.clone();
        self.ui.ask(lang.word(K::LugeBrowseResetConfirmTitle),lang.word(K::LugeBrowseResetConfirmBody),
            lang.word(K::LugeBrowseResetConfirmAction),move || {
                if this.ui.visit() != visit || this.state.borrow().arrange.editable_scope() != Some(scope) { return }
                this.dispatch(Page::Arrange,&owner,json!({"op":"arrangeReset"}));
            },lang.caption(K::CommonCancel,"Cancel"),true);
    }

    // A selected account can change before the global forget notification.
    // A callback from an older binding must never retire a newer one.
    fn check(&self, owner: &Rc<Viewer>) -> Result<()> {
        if !self.state.borrow().owner.as_ref().is_some_and(|v| Rc::ptr_eq(v, owner)) {
            return Err(Error::Changed)
        }
        if self.ui.viewer() != owner.generation || self.ui.client().check(&owner.who).is_err() {
            self.forget();
            return Err(Error::Changed)
        }
        Ok(())
    }

    fn dispatch(&self, page: Page, owner: &Rc<Viewer>, mut event: Value) {
        if self.check(owner).is_err() { return }
        let who = &owner.who;
        match page {
            Page::Calendar => {
                let now = (self.ui.now() / 1000) as i64;
                let minutes = self.ui.zone_offset(None, now).unwrap_or_default();
                let Ok(local) = OffsetDateTime::from_unix_timestamp(now + i64::from(minutes) * 60) else {
                    self.ui.failed(page.name(), "", "This page couldn't be loaded.");
                    return;
                };
                event["today"] = local.date().to_string().into();
            }
            Page::Arrange => {
                // Reduce the snapshot in place. Never clone the cards or
                // require the cache to be fresh just to count its rows.
                let Ok(cached) = self.browse.with_home_cache(who, |cache| {
                    cache.cached(who.fields()).map(summary)
                }) else { return };
                if let Some(rows) = cached { event["cached"] = rows }
                event["local"] = layout::read_local(&self.ui.saved().store.borrow(), who.fields());
            }
        }
        let effects = page.handle(&mut self.state.borrow_mut(), &event);
        let mut busy = false;
        for mut effect in effects {
            if self.check(owner).is_err() { return }
            match effect["op"].as_str() {
                Some("draw") => {
                    if self.ui.open().0 != page.name() { continue }
                    let mut data = effect["data"].take();
                    busy = data["busy"] == true;
                    if matches!(page,Page::Arrange) {
                        if !who.temporary() {
                            let editable = self.state.borrow().arrange.editable_scope().is_some();
                            data["resettable"] = editable.into();
                            data["addable"] = (editable && !super::account::profile::childs_app(who.fields())).into();
                        } else if let Some(rows) = data["rows"].as_array_mut() {
                            for row in rows { row["custom"] = false.into(); }
                        }
                    }
                    if let Some(releases) = data.get_mut("cards").and_then(Value::as_array_mut) {
                        let Ok(cards) = self.ui.cards(who) else { return };
                        cards.borrow_mut().begin_badge_page(self.ui.visit());
                        for release in releases {
                            let Ok(card) = cards.borrow_mut().card(&release["card"], false, false) else { return };
                            release["card"] = card;
                        }
                    }
                    self.ui.page(page.name(), "", data);
                    if matches!(page, Page::Calendar) {
                        let (layout, viewer) = (self.clone(), owner.clone());
                        self.ui.read_card_badges(who, false, move |enabled| {
                            if enabled && layout.ui.open().0 == "calendar" {
                                layout.dispatch(Page::Calendar, &viewer, json!({"op":"badgesReady"}));
                            }
                        });
                    }
                }
                Some("notice") => {
                    if let Some(words) = effect["words"].as_str() { self.ui.notice(words) }
                }
                Some("local") => {
                    let local = &effect["value"];
                    if self.browse.with_home_cache(who, |cache| {
                        layout::write_local(&mut self.ui.saved().store.borrow_mut(), who.fields(), local);
                        cache.update_local(who.fields(), local);
                    }).is_err() { return }
                }
                _ => {
                    // Requests are emitted by the two local state machines.
                    let job = serde_json::from_value(effect).expect("invalid page request");
                    self.start(page, owner.clone(), job, busy);
                }
            }
        }
    }

    fn start(&self, page: Page, owner: Rc<Viewer>, job: Job, busy: bool) {
        let this = self.clone();
        self.ui.spawn(async move {
            let mut reply = json!({"op":"reply", "ticket":job.ticket});
            let result = this.ask(&owner, job.query).await;
            match (page, result) {
                (Page::Calendar, Ok(days)) => reply["days"] = days,
                (Page::Arrange, Ok(result)) => reply["result"] = result,
                (Page::Calendar, Err(error)) => {
                    reply["error"] = if busy { error.reason().into() }
                        else { error.text("Couldn't load the release calendar.").into() };
                }
                (Page::Arrange, Err(_)) => reply["error"] = true.into(),
            }
            this.dispatch(page, &owner, reply);
        });
    }

    async fn ask(&self, owner: &Rc<Viewer>, query: Query) -> Result<Value> {
        self.check(owner)?;
        let who = &owner.who;
        match query {
            Query::Fetch { start, end, filter } => {
                self.ui.library(who)?.get_calendar(&start, &end, &filter, &self.ui.zone()).await
            }
            Query::Libraries => {
                let rows = titles::get_libraries(self.ui.client(), who).await?;
                self.check(owner)?;
                let enabled = browse::audiobooks_shown(&self.ui.saved().store.borrow());
                let menu = browse::menu_libraries(rows.as_array().ok_or_else(Error::invalid)?, enabled);
                Ok(Value::Array(menu.iter().map(|r| json!({"id":r["id"],"name":r["name"]})).collect()))
            }
            Query::Rails => {
                let rows = self.ui.library(who)?.get_home_rails().await?;
                Ok(summary(rows.as_array().ok_or_else(Error::invalid)?))
            }
            Query::Layout { library } => self.sections(owner, library, None).await,
            Query::Save { library, layout, edit } => self.sections(owner, library, Some((layout, edit))).await,
        }
    }
}
