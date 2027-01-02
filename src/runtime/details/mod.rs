//! Film and series pages keep their source items on the core. Only the
//! display projection crosses to the renderer. Each async read has a visit.
mod actions;
mod collections;
mod alignment;
mod binding;
pub(crate) use binding::RoomMix;
mod franchise;
mod captions;
mod options;
mod provider;
pub(crate) mod playback;
pub(crate) mod render;
mod search;
mod series;
mod season_request;
pub(crate) mod shuffle;
mod stored;
mod translation;
mod theme;
#[cfg(test)]
mod tests;

use crate::runtime::{
    catalog::episodes, client::{Error, Result, Session}, library::cards::heading_text, tasks::Shared, titles, ui::Ui,
};
use serde_json::{json, Value};
use std::{cell::{Cell, RefCell}, collections::BTreeMap, rc::Rc};

fn text(value: &Value) -> &str { value.as_str().unwrap_or_default() }
fn list(value: &Value) -> &[Value] { value.as_array().map(Vec::as_slice).unwrap_or_default() }

#[derive(Clone)]
pub(crate) struct Film {
    pub(crate) detail: Value,
    pub(crate) watch: Option<Value>,
    pub(crate) extras: Option<Value>,
    pub(crate) similar: Vec<Value>,
    pub(crate) listed: bool,
    pub(crate) choices: Value,
}

impl Film {
    fn position(&mut self, position: f64) {
        if let Some(watch) = self.watch.as_mut() {
            if !watch["user_data"].is_object() { watch["user_data"] = json!({}); }
            watch["user_data"]["position_seconds"] = position.into();
        }
    }
}

// Both the initial card and the details reply can contain display fallbacks.
// Omission preserves an existing name in both film and series merges.
fn strip_missing_names(item: &mut Value) {
    let Some(fields) = item.as_object_mut() else { return };
    if fields.remove("NameMissing") == Some(Value::Bool(true)) { fields.remove("Name"); }
    for key in ["Name", "SeriesName"] {
        if fields.get(key).is_some_and(|v| heading_text(v).is_none()) { fields.remove(key); }
    }
}

#[derive(Clone)]
struct MorePanel {
    revision: u64,
    cap: Value,
    parent_link: Value,
}

struct Title {
    // Distinguish an unchanged shelf from a new name on a later visit.
    card_name: Value,
    confirmed_name: bool,
    owner: Session,
    visit: u64,
    marks: Vec<(Rc<episodes::WatchMark>, Shared<()>)>,
    // Only the opening reads for this visit can still return pre-write data.
    confirmed: Vec<Rc<episodes::WatchMark>>,
    translation: Option<String>,
    rated: bool,
    rating_pending: bool,
    more_panel: Option<MorePanel>,
    not_interested_available: bool,
    not_interested_pending: bool,
    film: Film,
    franchise: Option<franchise::BoxSet>,
    box_pending: bool,
    track_file: Option<binding::Binding>,
    stored: stored::Status,
    options_revision: Option<u64>,
    show: Option<series::Show>,
    list_revision: u64,
    liked: Option<bool>,
    like_revision: u64,
}

impl Title {
    fn mark(&mut self, change: &episodes::WatchMark) {
        let film = change.apply(&mut self.film.detail);
        for item in &mut self.film.similar { change.apply(item); }
        if let Some(set) = &mut self.franchise {
            for item in &mut set.movies { change.apply(item); }
        }
        let mut selected = film && self.show.is_none();
        if let Some(show) = &mut self.show {
            for (_, rows) in &mut show.episodes {
                for row in rows {
                    if change.apply(row) && show.on.as_deref() == row["Id"].as_str() { selected = true; }
                }
            }
        }
        if selected { self.film.position(0.0); }
    }
}

type Record = Rc<RefCell<Title>>;
struct Level {
    kind: &'static str,
    id: String,
    title: Record,
}

#[derive(Default)]
struct Cache {
    // A recommendation can contain a different copy of an ancestor.
    // Back restores the actual level even when the IDs are identical.
    levels: BTreeMap<usize, Level>,
    recent: Option<Level>,
    downloads: Vec<(Session, String)>,
    depth: usize,
    refresh: bool,
}

impl Cache {
    fn navigate(&mut self, ui: &Ui) {
        let depth = ui.depth();
        let (kind, id) = ui.open();
        let returning = ui.returning() && self.levels.get(&depth)
            .is_some_and(|level| level.kind == kind && level.id == id);
        self.refresh = returning && self.depth == depth;
        self.depth = depth;
        let removed = self.levels.split_off(&depth.saturating_add(if returning { 1 } else { 0 }));
        // Keep at most one popped title for reopening from the same shelf.
        if let Some((_, level)) = removed.into_iter().next() { self.recent = Some(level); }
    }
}

#[derive(Clone)]
pub(crate) struct Details {
    ui: Ui,
    browse: crate::runtime::browse::Browse,
    pages: Rc<RefCell<Cache>>,
    play_revision: Rc<Cell<u64>>,
    shuffle_panel: Rc<Cell<u64>>,
    focus: Rc<Cell<u64>>,
    captions: Rc<captions::Captions>,
    aligning: Rc<Cell<bool>>,
}

#[derive(Clone)]
struct Page {
    owner: Details,
    kind: &'static str,
    id: String,
    who: Session,
    visit: u64,
    title: Record,
}

impl Details {
    #[cfg(test)]
    pub(crate) fn new(ui: Ui) -> Self {
        Self::with_browse(ui.clone(), crate::runtime::browse::Browse::new(ui))
    }

    pub(crate) fn with_browse(ui: Ui, browse: crate::runtime::browse::Browse) -> Self {
        let pages = Rc::new(RefCell::new(Cache::default()));
        let weak = Rc::downgrade(&pages);
        ui.on_watched(move |who, change| {
            let Some(pages) = weak.upgrade() else { return };
            let pages = pages.borrow();
            for level in pages.levels.values().chain(pages.recent.iter()) {
                let mut title = level.title.borrow_mut();
                if title.owner.same_page_scope(who) { title.mark(change); }
            }
        });
        // Reopening a popped film reuses its detail instead of the Home
        // card. Only the visit already popped at the press may follow Home.
        let weak = Rc::downgrade(&pages);
        ui.bind_popped_mark(move |who, change| {
            let pages = weak.upgrade()?;
            let pages = pages.borrow();
            let level = pages.recent.as_ref()?;
            let title = level.title.borrow();
            if level.kind != "film" || !title.owner.same_page_scope(who)
                || !change.includes(&level.id, title.film.detail["SeriesId"].as_str()) { return None }
            let visit = title.visit;
            let record = Rc::downgrade(&level.title);
            let weak = weak.clone();
            Some(Box::new(move |ui: &Ui, change: &episodes::WatchMark| {
                let (Some(pages), Some(record)) = (weak.upgrade(), record.upgrade()) else { return };
                if !pages.borrow().recent.as_ref().is_some_and(|level| Rc::ptr_eq(&level.title, &record)) { return }
                let mut title = record.borrow_mut();
                if title.visit == visit && ui.client().check(&title.owner).is_ok() {
                    change.apply(&mut title.film.detail);
                }
            }))
        });
        Self { ui, browse, pages, shuffle_panel: Rc::default(), play_revision: Rc::default(), focus: Rc::default(), captions: Rc::default(),
            aligning: Rc::default() }
    }

    pub(crate) fn cancel_pending(&self) {
        self.play_revision.set(self.play_revision.get() + 1);
        self.cancel_shuffle();
        self.ui.cancel_play_ready();
    }

    fn cancel_start(&self) -> u64 {
        self.cancel_pending();
        self.play_revision.get()
    }

    pub(crate) fn on_show(&self, _kind: &str) {
        self.cancel_start();
        self.focus.set(self.focus.get() + 1);
        self.pages.borrow_mut().navigate(&self.ui);
    }

    pub(crate) fn forget(&self) {
        self.focus.set(self.focus.get() + 1);
        self.cancel_start();
        self.pages.take();
        self.ui.watches().invalidate(None);
        self.ui.watches().forget_audio(None);
        self.captions.forget();
    }

    pub(crate) fn invalidate_watch(&self, id: Option<&str>) { self.ui.watches().invalidate(id); }

    fn record(&self, kind: &'static str, id: &str) -> Option<Record> {
        let title = self.pages.borrow().levels.values().rev()
            .find(|level| level.kind == kind && level.id == id)?.title.clone();
        self.ui.client().check(&title.borrow().owner).ok()?;
        Some(title)
    }

    #[cfg(test)]
    pub(crate) fn film(&self, id: &str) -> Option<Film> {
        let title = self.record("film", id)?;
        let film = title.borrow().film.clone();
        Some(film)
    }

    #[cfg(test)]
    pub(crate) fn series_extras(&self, id: &str) -> Option<Value> {
        let title = self.record("series", id)?;
        let extras = title.borrow().film.extras.clone();
        extras
    }

    pub(crate) fn show(&self, kind: &str, id: &str) -> bool {
        let kind = match kind { "film" => "film", "series" => "series", _ => return false };
        if let Err(error) = self.enter(kind, id) {
            if error != Error::Changed && self.ui.at(kind, id) {
                self.ui.failed(kind, id, &error.text("This page couldn't be loaded."));
            }
        }
        true
    }

    fn enter(&self, kind: &'static str, id: &str) -> Result<()> {
        let who = self.ui.session()?;
        let depth = self.ui.depth();
        let link = self.ui.take_title_link(&who);
        let (restored, refresh) = {
            let cache = self.pages.borrow();
            let title = cache.levels.get(&depth).filter(|level| level.kind == kind && level.id == id)
                .map(|level| level.title.clone());
            (title, cache.refresh)
        };
        let entering = !refresh;
        let title = if let Some(title) = restored {
            self.ui.client().check(&title.borrow().owner)?;
            title
        } else {
            let cards = self.ui.cards(&who)?;
            let mut detail = {
                let cards = cards.borrow();
                let card = match &link {
                    Some(link) => cards.item(id, link.library.as_deref())?,
                    None => cards.latest(id)?,
                };
                card.cloned().unwrap_or_else(|| json!({"Id":id}))
            };
            strip_missing_names(&mut detail);
            let mut card_name = detail["Name"].clone();
            let mut confirmed_name = false;
            if let Some(verified) = link.as_ref().and_then(|l| l.verified.as_ref()) {
                // The card lookup above already matched the viewer and library.
                let cached = std::mem::replace(&mut detail, verified.clone());
                strip_missing_names(&mut detail);
                if detail["SeriesName"].is_null() && detail["Id"] == cached["Id"]
                    && titles::parent_show(&detail).is_some_and(|id| Some(id) == titles::parent_show(&cached)) {
                    detail["SeriesName"] = cached["SeriesName"].clone();
                }
                confirmed_name = !detail["Name"].is_null();
                if !confirmed_name { detail["Name"] = card_name.clone(); }
            }
            if kind == "series" { detail["Type"] = "Series".into(); }
            if let Some(link) = &link {
                if let Some(library) = &link.library { detail["LibraryId"] = library.clone().into(); }
                if detail["Name"].is_null() { detail["Name"] = json!(link.name); }
            }
            let library = detail.get("LibraryId");
            let recent = self.pages.borrow_mut().recent.take().filter(|level| {
                let prior = level.title.borrow();
                level.kind == kind && level.id == id && prior.film.detail.get("LibraryId") == library
                    && self.ui.client().check(&prior.owner).is_ok()
            });
            // A confirmed name beats an unchanged or missing card, never a
            // fresh catalog result. A one-press hint cannot enter this path.
            if let Some(level) = &recent {
                let prior = level.title.borrow();
                if !confirmed_name && prior.confirmed_name && (card_name.is_null() || card_name == prior.card_name) {
                    detail["Name"] = prior.film.detail["Name"].clone();
                    card_name = prior.card_name.clone();
                    confirmed_name = true;
                }
            }
            let title = if let Some(level) = recent.filter(|_| link.as_ref().is_none_or(|l| l.ordinary)) {
                let mut prior = level.title.borrow_mut();
                prior.card_name = card_name;
                prior.confirmed_name = confirmed_name;
                prior.film.detail["Name"] = detail["Name"].clone();
                if detail["SeriesId"] == prior.film.detail["SeriesId"] && !detail["SeriesName"].is_null() {
                    prior.film.detail["SeriesName"] = detail["SeriesName"].clone();
                }
                drop(prior);
                // A new renderer cannot restore a gap by ID. Withhold the
                // old rail until the refreshed rows settle on a real target.
                if let Some(show) = level.title.borrow_mut().show.as_mut().filter(|s| s.blank) {
                    show.blank = false;
                    show.season = None;
                    show.seasons.clear();
                    show.episodes.clear();
                }
                level.title
            } else {
                Rc::new(RefCell::new(Title {
                    card_name, confirmed_name, owner: who.clone(), visit: self.ui.visit(), marks: Vec::new(),
                    franchise: None, box_pending: false,
                    confirmed: Vec::new(), translation: None, rated: false, rating_pending: false, more_panel: None, not_interested_available:false, not_interested_pending:false, track_file: None,
                    stored: stored::Status::None, options_revision: None,
                    film: Film { detail, watch: None, extras: None, similar: vec![], listed: false, choices: json!({}) },
                    show: (kind == "series").then(series::Show::default),
                    list_revision: 0, liked: None, like_revision: 0,
                }))
            };
            self.pages.borrow_mut().levels.insert(depth, Level { kind, id: id.into(), title: title.clone() });
            title
        };
        // Preserve the viewer's choices, but only offer Options against a
        // Watch from this visit. A redraw after playback keeps its exit clock.
        {
            let mut active = title.borrow_mut();
            // A previous run can settle after the next launch. Only a
            // redraw of this same level carries the live handoff forward.
            if active.stored == stored::Status::Started(active.visit) {
                active.stored = if refresh { stored::Status::Started(self.ui.visit()) }
                    else { stored::Status::None };
            }
            if let Some(show) = active.show.as_mut() {
                show.focus_episode = false;
                show.requested = link.and_then(|l| l.anchor).map(|(episode, season)| {
                    show.season = season;
                    episode
                });
            }
            active.visit = self.ui.visit();
            active.translation = None;
            active.marks.clear();
            active.confirmed.clear();
            // Back restores the cursor by identity, never stale movie data.
            active.franchise = None;
            active.box_pending = kind == "film" && self.ui.library(&who)?.viewer_libraries().is_some();
            active.rated = false;
            active.rating_pending = false;
            active.more_panel = None;
            active.not_interested_available = false;
            active.liked = None;
            if entering { active.film.watch = None; }
        }
        let page = Page { owner: self.clone(), kind, id: id.into(), who, visit: self.ui.visit(), title };
        page.draw();
        page.read(entering)
    }

    /// The caller has already excluded temporary and retired sessions.
    pub(crate) fn left(&self, item: &Value, position: f64, watched: bool) {
        let id = text(&item["Id"]);
        if id.is_empty() { return }
        self.cancel_start();
        self.invalidate_watch(Some(id));
        let update = |old: &Value| if watched { episodes::apply_watched_state(old, true) }
            else { episodes::apply_resume_state(old, position) };
        if let Some(title) = self.record("film", id) {
            let mut title = title.borrow_mut();
            title.film.detail = update(&title.film.detail);
            title.film.position(if watched { 0.0 } else { position });
        }
        if let Some(title) = self.record("series", text(&item["SeriesId"])) {
            let mut title = title.borrow_mut();
            if let Some(row) = title.show.as_mut().and_then(|show| show.episode_mut(item)) {
                *row = update(row);
            }
            if title.show.as_ref().and_then(|show| show.on.as_deref()) == Some(id) {
                title.film.position(if watched { 0.0 } else { position });
            }
        }
    }
}

impl Page {
    fn ui(&self) -> &Ui { &self.owner.ui }

    fn same_title(&self) -> bool {
        self.ui().at(self.kind, &self.id) && self.ui().client().check(&self.who).is_ok()
            && self.owner.record(self.kind, &self.id).is_some_and(|title| Rc::ptr_eq(&title, &self.title))
    }

    fn current(&self) -> bool { self.ui().visit() == self.visit && self.same_title() }

    fn preview(&self, watch: Value) {
        if let Some(words) = self.title.borrow().track_notice(&watch, self.ui().resolution()) {
            self.ui().notice(words);
        }
        let lost = self.check_stored(&watch);
        self.title.borrow_mut().film.watch = Some(watch);
        self.draw();
        if lost { self.refresh_options(); }
    }

    fn read(&self, entering: bool) -> Result<()> {
        let ui = self.ui();
        let caps = ui.caps(&self.who)?;
        let logo_width = ui.library(&self.who)?.knows_logo_width();
        let detail = self.title.borrow().film.detail.clone();
        let library = detail["LibraryId"].as_str().map(String::from);
        let loaded = Shared::default();
        let theme_generation = ui.theme_generation();
        let (page, done, photos, scope) = (self.clone(), loaded.clone(), caps.clone(), library.clone());
        ui.spawn(async move {
            if page.current() {
                let read = titles::get_title_details(page.ui().client(), &page.who, &photos,
                    &page.id, scope.as_deref(), titles::Place::Page { logo_width }).await;
                if page.current() {
                    let movie = page.title.borrow().box_pending && read.as_ref().is_ok_and(|data|
                        data["item"]["Type"] == "Movie" && data["item"]["Id"] == page.id);
                    if !movie { page.title.borrow_mut().box_pending = false; }
                    if let Some(data) = read.ok().filter(|data| data["item"]["Id"] == page.id) {
                        page.offer_translation(&data);
                        page.offer_theme(&data, theme_generation);
                        page.merge(data);
                        page.draw();
                    } else if page.kind == "film" {
                        page.draw();
                    }
                    if movie { page.read_franchise(scope); }
                }
            }
            done.finish(());
        });

        if self.kind == "film" {
            if let Ok(watch) = ui.watches().begin(ui, &self.who, &detail, entering) {
                let page = self.clone();
                ui.spawn(async move {
                    if let Ok(answer) = watch.wait().await {
                        if page.current() && page.ui().watches().current(&page.id, &watch) {
                            page.preview(answer);
                        }
                    }
                });
            }
        }
        if self.kind == "film" || self.title.borrow().film.similar.is_empty() {
            let page = self.clone();
            ui.spawn(async move {
                if !page.current() { return }
                if let Ok(items) = titles::get_similar_items(page.ui().client(), &page.who, &page.id, logo_width).await {
                    if page.current() {
                        let mut similar = list(&items).to_vec();
                        for change in &page.title.borrow().confirmed {
                            for item in &mut similar { change.apply(item); }
                        }
                        page.title.borrow_mut().film.similar = similar;
                        page.draw();
                    }
                }
            });
        }
        self.membership(caps.clone(), false);
        if self.kind == "series" || matches!(text(&self.title.borrow().film.detail["Type"]), "Movie" | "Episode") {
            self.membership(caps, true);
        }
        if self.kind == "series" {
            self.load_seasons(library, loaded, false);
        }
        Ok(())
    }

    fn merge(&self, mut data: Value) {
        let mut title = self.title.borrow_mut();
        strip_missing_names(&mut data["item"]);
        if !data["item"]["Name"].is_null() { title.confirmed_name = true; }
        if !data["item"]["SeriesId"].is_null() && data["item"]["SeriesId"] != title.film.detail["SeriesId"] {
            title.film.detail["SeriesName"] = Value::Null;
        }
        if title.rated {
            if let Some(fields) = data.get_mut("item").and_then(Value::as_object_mut) {
                fields.remove("UserRating");
            }
        }
        let Title { film, confirmed, .. } = &mut *title;
        if self.kind == "film" {
            let item = &data["item"];
            let mut merged = episodes::with_title_read(&film.detail, item);
            if merged["Type"] == "Episode" {
                // A safe flag for the old picture says nothing about a new
                // unclassified one. Keep the two image slots independent.
                for (url, flag, hash) in [
                    ("PosterUrl", "PosterIsEpisodeStill", "PosterThumbhash"),
                    ("BackdropUrl", "BackdropIsEpisodeStill", "BackdropThumbhash"),
                    ("CardBackdropUrl", "CardBackdropIsEpisodeStill", ""),
                ] {
                    if item.get(url).is_none() || item[url] == film.detail[url] { continue }
                    if let Some(fields) = merged.as_object_mut() {
                        if item.get(flag).is_none() { fields.remove(flag); }
                        if !hash.is_empty() && item.get(hash).is_none() { fields.remove(hash); }
                    }
                }
            }
            film.detail = merged;
        } else if let Some(fields) = data["item"].as_object() {
            for (key, value) in fields { film.detail[key] = value.clone(); }
        }
        for change in confirmed { change.apply(&mut film.detail); }
        film.extras = data.get("extras").filter(|v| !v.is_null()).cloned();
    }

    fn membership(&self, caps: Rc<titles::Capabilities>, favorite: bool) {
        let page = self.clone();
        let revision = self.title.borrow().revision(favorite);
        self.ui().spawn(async move {
            if !page.current() { return }
            let client = page.ui().client();
            let result = if favorite {
                titles::is_favorite(client, &page.who, &caps, &page.id).await
            } else {
                titles::is_in_watchlist(client, &page.who, &caps, &page.id).await
            };
            let Ok(Value::Bool(on)) = result else { return };
            if !page.current() || page.title.borrow().revision(favorite) != revision { return }
            page.title.borrow_mut().set_member(favorite, on);
            if !favorite { page.draw(); return }
            let more = page.title.borrow().more_panel.clone();
            if let Some(MorePanel { revision, cap, .. }) = more.filter(|m| m.revision == page.ui().current_panel()) {
                page.more_with(&cap);
                if cap.is_null() && revision != page.ui().current_panel() {
                    page.discover_shuffle(page.ui().current_panel());
                }
            }
        });
    }
}
