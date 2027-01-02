//! Silo owns the order. The page retains only a handle, never a playable
//! queue. Leaving this title or restoring another viewer cannot transfer it.
use super::{episodes, list, playback, series::Show, text, Details, Error, Page, Result, Session, Ui};
use crate::runtime::{client::Request, library::cards::catalog_card};
use serde_json::{json, Value};
use std::{cell::RefCell, rc::Rc};

const BUSY: &str = "Loading shuffle";

#[derive(Clone, PartialEq, Eq)]
pub(super) enum Scope {
    Series(String),
    Season { series: String, number: i64, id: String },
    Catalog { kind: &'static str, id: String },
}

impl Scope {
    fn kind(&self) -> &'static str {
        match self { Self::Series(_) => "series", Self::Season { .. } => "season", Self::Catalog { kind, .. } => kind }
    }

    fn id(&self) -> &str {
        match self { Self::Series(id) | Self::Season { id, .. } | Self::Catalog { id, .. } => id }
    }

    fn series(&self) -> Option<&str> {
        match self { Self::Series(s) | Self::Season { series:s, .. } => Some(s), Self::Catalog { .. } => None }
    }

    fn label(&self) -> String {
        match self {
            Self::Series(_) => "Shuffle Series".into(),
            Self::Season { number:0, .. } => "Shuffle Specials".into(),
            Self::Season { number, .. } => format!("Shuffle Season {number}"),
            Self::Catalog { kind:"library", .. } => "Shuffle Library".into(),
            Self::Catalog { .. } => "Shuffle Collection".into(),
        }
    }

    fn accepts(&self, row: &Value) -> bool {
        if text(&row["content_id"]).trim().is_empty() { return false }
        if row["type"] == "movie" { return self.series().is_none() }
        let series = text(&row["series_id"]);
        row["type"] == "episode" && !series.trim().is_empty()
            && self.series().is_none_or(|expected| expected == series)
            && !matches!(self, Self::Season { number, .. } if row["season_number"].as_i64() != Some(*number))
    }

    fn card(&self, row: &Value) -> Value {
        let mut card = catalog_card(row);
        // Only a library queue pins every card to the same library.
        if let Self::Catalog { kind:"library", id } = self { card["LibraryId"] = json!(id); }
        card
    }
}

fn supported(cap: &Value, kind: &str) -> bool {
    cap["state"] == "available" && cap.get("allowed").is_none_or(|v| v == true)
        && list(&cap["scope_kinds"]).iter().any(|k| k == kind)
}

fn enough<'a>(rows: impl Iterator<Item = &'a Value>) -> bool {
    let mut ids = rows.filter(|row| row["Type"] == "Episode" && row["HasEpisodeFile"] == true)
        .map(|row| text(&row["Id"])).filter(|id| !id.is_empty());
    let Some(first) = ids.next() else { return false };
    ids.any(|other| other != first)
}

impl Show {
    fn can_shuffle_series(&self) -> bool {
        enough(self.episodes.iter().flat_map(|(_, rows)| rows))
    }

    fn selected_scope(&self, series: &str) -> Option<Scope> {
        let n = self.season?;
        if self.blank || n < 0 { return None }
        let season = self.seasons.iter().find(|row| episodes::season_number(row) == n)?;
        let id = text(&season["Id"]);
        let rows = self.rows(n);
        if id.is_empty() || rows.iter().any(|row| row["ParentIndexNumber"].as_i64() != Some(n))
            || !enough(rows.iter()) { return None }
        Some(Scope::Season { series: series.into(), number:n, id:id.into() })
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Handle {
    scope: Scope,
    id: String,
}

#[derive(Clone)]
pub(crate) struct Shuffle {
    grid: Option<GridQueue>,
    handle: Handle,
    pub(crate) current: Value,
    pub(crate) next: Option<Value>,
}

impl Shuffle {
    pub(crate) fn at_origin(&self, ui: &Ui, who: &Session) -> bool {
        match &self.grid {
            Some(grid) => grid.current(ui,who) && grid.slot.borrow().as_ref() == Some(&self.handle),
            None => self.handle.scope.series().is_some_and(|id| ui.at("series",id)),
        }
    }

    pub(crate) fn matches_watch(&self, watch: &Value) -> bool {
        watch["content_id"] == self.current["Id"]
            && (watch["type"].is_null() || watch["type"] == text(&self.current["Type"]).to_ascii_lowercase())
            && match text(&self.current["Type"]) {
                "Movie" => watch["series_id"].is_null() || watch["series_id"] == "",
                "Episode" => watch["series_id"] == self.current["SeriesId"],
                _ => false,
            }
    }

    fn parse(scope: &Scope, expected: Option<&Handle>, data: &Value) -> Result<Self> {
        let id = text(&data["id"]);
        if id.is_empty() || id.len() > 128 || !id.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
            || expected.is_some_and(|h| h.id != id || h.scope != *scope)
            || data["scope"]["kind"] != scope.kind() || data["scope"]["id"] != scope.id()
            || !scope.accepts(&data["current"]) || !scope.accepts(&data["next"]) {
            return Err(Error::invalid())
        }
        let current = scope.card(&data["current"]);
        let next = (data["next"]["content_id"] != current["Id"]).then(|| scope.card(&data["next"]));
        Ok(Self { grid:None, handle: Handle { scope: scope.clone(), id: id.into() }, current, next })
    }

    // Re-check the upcoming card. A previously advanced but unplayed
    // current is still the next pick. Never guess a sequential neighbour.
    pub(crate) async fn upcoming(&self, ui: &Ui, who: &Session) -> Option<Value> {
        match ui.client().get(who, self.handle.path()).await {
            Ok(data) => {
                let fresh = Self::parse(&self.handle.scope, Some(&self.handle), &data).ok()?;
                if fresh.current["Id"] == self.current["Id"] { fresh.next } else { Some(fresh.current) }
            }
            Err(e) if e == Error::Network || e.status().is_some_and(|s| s >= 500) => self.next.clone(),
            Err(_) => None,
        }
    }
}

impl Handle {
    fn path(&self) -> String { format!("/shuffles/{}", self.id) }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Advance {
    Confirmed(String),
    Automatic(u64),
    Management,
}

#[derive(Clone)]
pub(super) enum Step {
    Create(Scope),
    Manage(Handle),
    Resume(Handle),
    Advance(Handle, String, Advance),
    Skip(Handle, String),
    Stop(Handle),
}

impl Step {
    fn handle(&self) -> Option<&Handle> {
        match self {
            Self::Create(_) => None,
            Self::Manage(h) | Self::Resume(h) | Self::Advance(h, ..) | Self::Skip(h, _) | Self::Stop(h) => Some(h),
        }
    }

    fn scope(&self) -> &Scope {
        match self { Self::Create(scope) => scope, _ => &self.handle().unwrap().scope }
    }

    fn request(&self) -> Request {
        match self {
            Self::Create(scope) => Request::write("POST", "/shuffles",
                Some(&json!({"scope":{"kind":scope.kind(),"id":scope.id()}}))),
            Self::Resume(h) | Self::Manage(h) => return Request::get(h.path()),
            Self::Advance(h, from, _) => Request::write("POST", format!("{}/advance", h.path()),
                Some(&json!({"from_content_id":from}))),
            Self::Skip(h, next) => Request::write("POST", format!("{}/skip", h.path()),
                Some(&json!({"next_content_id":next}))),
            Self::Stop(h) => Request::write("DELETE", h.path(), None),
        }.without_replay()
    }
}

impl Page {
    pub(super) fn shuffle_rows(&self, show: &Show, cap: &Value) -> Vec<(String, Step)> {
        let mut rows = vec![];
        if supported(cap, "series") && !self.id.is_empty() && show.can_shuffle_series() {
            let scope = Scope::Series(self.id.clone());
            rows.push((scope.label(), Step::Create(scope)));
        }
        if supported(cap, "season") {
            if let Some(scope) = show.selected_scope(&self.id) {
                rows.push((scope.label(), Step::Create(scope)));
            }
        }
        if let Some(h) = &show.shuffle {
            if supported(cap, h.scope.kind()) && h.scope.series() == Some(&self.id) {
                rows.push(("Manage Shuffle".into(), Step::Manage(h.clone())));
            }
        }
        rows
    }

    pub(super) fn discover_shuffle(&self, panel: u64) {
        if self.kind != "series" || self.who.temporary() { return }
        // While the list refreshes there may be no playable pair. A live
        // shuffle can still be managed even if its old files disappeared.
        if !self.title.borrow().show.as_ref().is_some_and(|show|
            show.shuffle.is_some() || show.can_shuffle_series()) { return }
        let page = self.clone();
        self.ui().spawn(async move {
            let live = || page.current() && page.ui().current_panel() == panel;
            if !live() { return }
            let Ok(cap) = page.ui().client().get(&page.who, "/shuffles/capabilities").await else { return };
            if live() && (supported(&cap, "series") || supported(&cap, "season")) {
                page.more_with(&cap);
            }
        });
    }

    fn valid_step(&self, step: &Step) -> bool {
        if self.who.temporary() || !self.current() || step.scope().series() != Some(&self.id) { return false }
        let title = self.title.borrow();
        let Some(show) = &title.show else { return false };
        match step {
            Step::Create(Scope::Series(_)) => show.can_shuffle_series(),
            Step::Create(scope) => show.selected_scope(&self.id).as_ref() == Some(scope),
            _ => show.shuffle.as_ref() == step.handle(),
        }
    }

    fn retain_shuffle(&self, handle: Option<Handle>) {
        self.title.borrow_mut().show.as_mut().unwrap().shuffle = handle;
    }

    pub(super) fn shuffle(&self, step: Step) {
        Queue { ui:self.ui().clone(), who:self.who.clone(), owner:Owner::Title(self.clone()) }.shuffle(step);
    }
}

// The grid owns the handle across Back. No UI, credentials or card inventory
// are retained in a handle. A new viewer receives a new grid and slot.
#[derive(Clone)]
pub(crate) struct GridQueue {
    id: String,
    viewer: u64,
    scope: Scope,
    slot: Rc<RefCell<Option<Handle>>>,
}

impl GridQueue {
    pub(crate) fn offered(cap: &Value, kind: &'static str, id: String, grid: String, viewer: u64,
                          previous: Option<&Self>) -> Option<Self> {
        if !matches!(kind, "library" | "library_collection" | "user_collection")
            || id.trim().is_empty() || !supported(cap, kind) { return None }
        let scope = Scope::Catalog { kind, id };
        let slot = previous.filter(|q| q.viewer == viewer && q.id == grid && q.scope == scope)
            .map(|q| q.slot.clone()).unwrap_or_default();
        Some(Self { id:grid, viewer, scope, slot })
    }

    fn current(&self, ui: &Ui, who: &Session) -> bool {
        !who.temporary() && ui.viewer() == self.viewer && ui.at("grid",&self.id)
            && ui.client().check(who).is_ok()
    }

    pub(crate) fn press(&self, ui: &Ui, who: &Session) {
        if !self.current(ui,who) || ui.current_panel() != 0 { return }
        let step = self.slot.borrow().clone().map(Step::Manage).unwrap_or_else(|| Step::Create(self.scope.clone()));
        Queue { ui:ui.clone(), who:who.clone(), owner:Owner::Grid(self.clone()) }.shuffle(step);
    }
}

#[derive(Clone)]
enum Owner { Title(Page), Grid(GridQueue) }

#[derive(Clone)]
struct Queue { ui: Ui, who: Session, owner: Owner }

impl Queue {
    fn valid_step(&self, step: &Step) -> bool {
        match &self.owner {
            Owner::Title(page) => page.valid_step(step),
            Owner::Grid(grid) => grid.current(&self.ui,&self.who) && step.scope() == &grid.scope
                && grid.slot.borrow().as_ref() == step.handle(),
        }
    }

    fn retain_shuffle(&self, handle: Option<Handle>) {
        match &self.owner {
            Owner::Title(page) => page.retain_shuffle(handle),
            Owner::Grid(grid) => { grid.slot.replace(handle); }
        }
    }

    fn shuffle(&self, step: Step) {
        if !self.valid_step(&step) { return }
        let visit = self.ui.visit();
        let ticket = match &self.owner {
            Owner::Title(page) => Some(page.owner.cancel_start()),
            Owner::Grid(_) => None,
        };
        let ui = self.ui.clone();
        let panel = self.ui.panel(json!({"title":BUSY,"lines":[{"label":"Cancel"}]}),
            move |_| ui.close(), None);
        if let Owner::Title(page) = &self.owner { page.owner.shuffle_panel.set(panel); }
        let page = self.clone();
        self.ui.spawn(async move {
            let ui = &page.ui;
            let live = || ui.visit() == visit && ui.current_panel() == panel && match &page.owner {
                Owner::Title(p) => p.current() && Some(p.owner.play_revision.get()) == ticket,
                Owner::Grid(g) => g.current(ui,&page.who),
            };
            if !live() { return }
            if !page.valid_step(&step) { ui.close(); return }
            let request = step.request();
            let result = ui.client().response(&page.who, &request, &|| !live()).await
                .and_then(|response| request.json(&response));
            if !live() { return }
            if !page.valid_step(&step) { ui.close(); return }
            let data = match result {
                Ok(data) => data,
                Err(error) => {
                    ui.close();
                    if step.handle().is_some() && (error.answered(404) || error.answered(409)) {
                        page.retain_shuffle(None);
                    }
                    if error.answered(409) { ui.notice("Nothing here can be shuffled."); }
                    else if error != Error::Changed { ui.notice(&error.text("Couldn't update the shuffle.")); }
                    return
                }
            };
            if matches!(step, Step::Stop(_)) {
                page.retain_shuffle(None);
                ui.close();
                ui.notice("Shuffle stopped.");
                return
            }
            let Ok(mut pick) = Shuffle::parse(step.scope(), step.handle(), &data) else {
                ui.close();
                ui.notice("Couldn't read the shuffle.");
                return
            };
            if let Owner::Grid(grid) = &page.owner { pick.grid = Some(grid.clone()); }
            page.retain_shuffle(Some(pick.handle.clone()));
            if matches!(step, Step::Manage(_) | Step::Skip(..)) {
                page.manage(pick);
                return
            }
            let count = match &step {
                Step::Advance(_, from, advance) => {
                    if pick.current["Id"] == *from || matches!(advance,
                        Advance::Confirmed(expected) if pick.current["Id"] != *expected) {
                        ui.close();
                        ui.notice("No other title is available.");
                        return
                    }
                    Some(match advance {
                        Advance::Automatic(count) => *count,
                        Advance::Confirmed(_) | Advance::Management => 0,
                    })
                }
                _ => None,
            };
            let watch = playback::get_watch_detail(ui, &page.who, &pick.current, true).await;
            if !live() { return }
            ui.close();
            if !page.valid_step(&Step::Resume(pick.handle.clone())) { return }
            if let Owner::Title(origin) = &page.owner {
                if !origin.valid_step(&step) { return }
            }
            match watch {
                Ok(watch) if pick.matches_watch(&watch)
                    && playback::select_playback_version(&watch, &json!({}), ui.resolution()).is_some() => {
                    ui.shuffle_ready(page.who.clone(), pick, watch, count);
                }
                Err(Error::Changed) => {}
                Err(error) => ui.notice(&error.text("Couldn't play this title.")),
                _ => ui.notice("This title isn't available."),
            }
        });
    }

    fn manage(&self, pick: Shuffle) {
        let handle = pick.handle;
        let mut lines = vec![json!({"label":"Play Current"})];
        let mut steps = vec![Step::Resume(handle.clone())];
        if let Some(next) = pick.next {
            let code = match (next["ParentIndexNumber"].as_i64(), next["IndexNumber"].as_i64()) {
                (Some(s), Some(e)) if matches!(self.owner, Owner::Grid(_)) => format!("{} S{s} E{e}", text(&next["SeriesName"])).trim().to_owned(),
                (Some(s), Some(e)) => format!("S{s} E{e}"),
                _ => text(&next["Name"]).to_owned(),
            };
            lines.push(json!({"label":"Play Next","value":code}));
            steps.push(Step::Advance(handle.clone(), text(&pick.current["Id"]).into(), Advance::Management));
            lines.push(json!({"label":"Pick Another"}));
            steps.push(Step::Skip(handle.clone(), text(&next["Id"]).into()));
        }
        lines.push(json!({"label":"Stop Shuffling"}));
        steps.push(Step::Stop(handle.clone()));
        let page = self.clone();
        self.ui.panel(json!({"title":handle.scope.label(),"lines":lines,"resetFocus":true}), move |i| {
            if let Some(step) = steps.get(i) { page.shuffle(step.clone()); }
        }, None);
    }
}

impl Details {
    pub(crate) fn advance_shuffle(&self, who: &Session, pick: &Shuffle, advance: Advance) {
        if let Some(grid) = &pick.grid {
            if self.ui.current_panel() == 0 && pick.at_origin(&self.ui,who) {
                Queue { ui:self.ui.clone(), who:who.clone(), owner:Owner::Grid(grid.clone()) }
                    .shuffle(Step::Advance(pick.handle.clone(), text(&pick.current["Id"]).into(), advance));
            }
            return
        }
        let Some(id) = pick.handle.scope.series().map(str::to_owned) else { return };
        let Some(title) = self.record("series", &id) else { return };
        if !title.borrow().owner.same_page_scope(who) || self.ui.current_panel() != 0 { return }
        let page = Page { owner: self.clone(), kind: "series", id, who: who.clone(), visit: self.ui.visit(), title };
        page.shuffle(Step::Advance(pick.handle.clone(), text(&pick.current["Id"]).into(), advance));
    }

    pub(crate) fn cancel_shuffle(&self) {
        let panel = self.shuffle_panel.replace(0);
        if panel != 0 && self.ui.current_panel() == panel { self.ui.close(); }
    }

    // Explicit Stop retires this handle synchronously. An old DELETE must
    // never remove a replacement or dispatch with a different login.
    pub(crate) fn stop_shuffle(&self, who: &Session, pick: &Shuffle) {
        if who.temporary() || self.ui.client().check(who).is_err() { return }
        if let Some(grid) = &pick.grid {
            if grid.viewer != self.ui.viewer() || grid.slot.borrow().as_ref() != Some(&pick.handle) { return }
            grid.slot.replace(None);
        } else if let Some(record) = pick.handle.scope.series().and_then(|id| self.record("series", id)) {
            let mut title = record.borrow_mut();
            if title.owner.same_page_scope(who) {
                if let Some(show) = &mut title.show {
                    if show.shuffle.as_ref() == Some(&pick.handle) { show.shuffle = None; }
                }
            }
        }
        let request = Step::Stop(pick.handle.clone()).request();
        let (ui, who) = (self.ui.clone(), who.clone());
        self.ui.spawn(async move {
            if let Err(e) = ui.client().request(&who, request).await {
                if e != Error::Changed && ui.client().check(&who).is_ok() {
                    ui.notice("Playback stopped. Couldn't clear the shuffle on Silo.");
                }
            }
        });
    }
}

#[cfg(test)]
pub(crate) fn fixture_pick(data: &Value) -> Shuffle {
    Shuffle::parse(&Scope::Series("s".into()), None, data).unwrap()
}

#[cfg(feature = "player")]
impl Details {
    // The title address alone is insufficient: this visit may own a newer shuffle.
    fn end_queue(&self, who: &Session, pick: &Shuffle) -> Option<Queue> {
        if who.temporary() || !pick.at_origin(&self.ui, who)
            || !self.ui.session().ok()?.same_page_scope(who) { return None }
        let owner = if let Some(grid) = &pick.grid {
            Owner::Grid(grid.clone())
        } else {
            let id = pick.handle.scope.series()?.to_owned();
            let title = self.record("series", &id)?;
            if !title.borrow().owner.same_page_scope(who) { return None }
            Owner::Title(Page { owner:self.clone(), kind:"series", id, who:who.clone(),
                visit:self.ui.visit(), title })
        };
        let queue = Queue { ui:self.ui.clone(), who:who.clone(), owner };
        queue.valid_step(&Step::Manage(pick.handle.clone())).then_some(queue)
    }

    pub(crate) fn owns_end_shuffle(&self, who: &Session, pick: &Shuffle) -> bool {
        self.end_queue(who, pick).is_some()
    }

    // Stop leaves immediately. A late DELETE result must not affect a newer
    // panel or clear a replacement handle, even if it used the same page.
    pub(crate) fn stop_end_shuffle(&self, who: &Session, pick: &Shuffle) {
        let Some(queue) = self.end_queue(who, pick) else { return };
        queue.retain_shuffle(None);
        let request = Step::Stop(pick.handle.clone()).request();
        let (ui, who) = (self.ui.clone(), who.clone());
        self.ui.spawn(async move {
            let _ = ui.client().request(&who, request).await;
        });
    }

    // Only skip a next item from the last successful response shown on this panel.
    // Never use upcoming's cached fallback or treat an unplayed current as next.
    pub(crate) async fn end_shuffle_pick(&self, who: &Session, pick: &Shuffle, skip: bool,
        current: &dyn Fn() -> bool) -> Result<Shuffle> {
        let queue = self.end_queue(who, pick).ok_or(Error::Changed)?;
        let step = if skip {
            let next = pick.next.as_ref().ok_or(Error::Changed)?;
            Step::Skip(pick.handle.clone(), text(&next["Id"]).into())
        } else { Step::Manage(pick.handle.clone()) };
        let live = || current() && queue.valid_step(&step);
        let result = self.ui.client().request_when(who, step.request(), &live).await;
        if !live() { return Err(Error::Changed) }
        let data = result.inspect_err(|error| {
            if error.answered(404) || error.answered(409) { queue.retain_shuffle(None); }
        })?;
        let mut fresh = Shuffle::parse(&pick.handle.scope, Some(&pick.handle), &data)?;
        if fresh.current["Id"] != pick.current["Id"] { return Err(Error::Changed) }
        fresh.grid = pick.grid.clone();
        Ok(fresh)
    }
}

#[cfg(all(test, feature = "player"))]
pub(crate) fn fixture_grid_shuffle(ui: &Ui, data: &Value) -> (Shuffle, impl Fn()) {
    let scope = Scope::Catalog { kind:"library", id:"4".into() };
    let mut pick = Shuffle::parse(&scope, None, data).unwrap();
    let slot = Rc::new(RefCell::new(Some(pick.handle.clone())));
    pick.grid = Some(GridQueue { id:"films".into(), viewer:ui.viewer(), scope, slot:slot.clone() });
    (pick, move || slot.borrow_mut().as_mut().unwrap().id = "replacement".into())
}
