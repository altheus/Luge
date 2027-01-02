//! Viewer-scoped page helpers. Check the original session even when a caller
//! has kept an Rc to an older cache. A temporary viewer has a separate slot.
use super::{Ui, VideoSettings};
use crate::runtime::{
    catalog::episodes::WatchMark,
    client::{Client, Error, Request, Result, Session},
    library::Library,
    prefs::{settings, tracks::Resolution},
    titles::{cards::Cards, Capabilities},
};
use serde_json::Value;
use std::{cell::{RefCell, RefMut}, rc::{Rc, Weak}};

struct Resources {
    who: Session,
    library: Library,
    caps: Rc<Capabilities>,
    cards: Rc<RefCell<Cards>>,
    presses: RefCell<Vec<(WatchMark, Rc<()>)>>,
}

impl Resources {
    fn new(ui: &Ui, who: &Session) -> Self {
        Self {
            who: who.clone(),
            presses: RefCell::default(),
            library: Library::new(ui.client().clone(), who.clone(), ui.spawner().clone()),
            caps: Rc::new(Capabilities::new(who, ui.spawner())),
            cards: Rc::new(RefCell::new(Cards::for_viewer(ui.client(), who, ui.0.language.clone()))),
        }
    }
    fn matches(&self, client: &Client, who: &Session) -> bool {
        self.who.same_page_scope(who) && client.check(&self.who).is_ok()
    }
}

type MarkListener = Box<dyn Fn(&Session, &WatchMark)>;
type HomeMark = Box<dyn FnOnce(&Ui, &WatchMark)>;
type PreparePoppedMark = Box<dyn Fn(&Session, &WatchMark) -> Option<HomeMark>>;
type PrepareHomeMark = Box<dyn Fn(&Session, &WatchMark, Option<HomeMark>) -> Option<HomeMark>>;
type PlaybackLoaded = Rc<dyn Fn(&Session)>;
type Recent = Box<dyn Fn(&Session) -> Vec<Value>>;
type Launch = Rc<dyn Fn()>;

/// A concrete device list can supply a launch action bound to the exact
/// target IDs the viewer saw. The TV can be used without any paired screens.
pub(crate) trait Screens {
    fn available(&self) -> bool;
    fn launch(&self, item: &Value) -> Option<Launch>;
}

const HDR: &str = "player.hdr_enabled";
const DOLBY_VISION: &str = "player.dolby_vision_enabled";

// One saved viewer per Ui. A confirmed true differs from a missing switch:
// only the latter may still be filled by the launch request.
#[derive(Default)]
struct Playback {
    owner: Option<Session>,
    quality: Resolution,
    hdr: Option<bool>,
    dolby_vision: Option<bool>,
}

impl Playback {
    fn forget(&mut self) {
        self.owner = None;
        self.quality.forget();
        self.hdr = None;
        self.dolby_vision = None;
    }

    fn select(&mut self, who: &Session) {
        // A new grant retires all pending reads. Within this Ui viewer
        // lifetime only confirmed values for the same person survive it.
        if let Some(owner) = &self.owner {
            if owner.same_page_scope(who) { return }
            if ["serverUrl", "userId", "profileId"].iter().all(|&key| owner.fields()[key] == who.fields()[key]) {
                self.quality.retire();
            } else {
                self.forget();
            }
        }
        self.owner = Some(who.clone());
    }
}

#[derive(Default)]
pub(super) struct Services {
    playback: RefCell<Playback>,
    playback_loaded: RefCell<Option<PlaybackLoaded>>,
    local: RefCell<Option<Rc<Resources>>>,
    loan: RefCell<Option<Rc<Resources>>>,
    profiles: RefCell<Option<(Weak<()>, Session, Vec<Value>)>>,
    recent: RefCell<Option<Recent>>,
    mark_listeners: RefCell<Vec<MarkListener>>,
    home_mark: RefCell<Option<PrepareHomeMark>>,
    popped_mark: RefCell<Option<PreparePoppedMark>>,
    screens: RefCell<Option<Box<dyn Screens>>>,
}

impl Services {
    pub(super) fn forget(&self) {
        self.playback.borrow_mut().forget();
        self.local.take();
        self.loan.take();
        self.profiles.take();
    }
}

impl Ui {
    fn resources(&self, who: &Session) -> Result<Rc<Resources>> {
        self.client().check(who)?;
        let services = &self.0.services;
        let slot = if who.temporary() { &services.loan } else { &services.local };
        let mut current = slot.borrow_mut();
        if let Some(active) = current.as_ref().filter(|v| v.matches(self.client(), who)) {
            return Ok(active.clone())
        }
        let next = Rc::new(Resources::new(self, who));
        *current = Some(next.clone());
        Ok(next)
    }
    pub fn cards(&self, who: &Session) -> Result<Rc<RefCell<Cards>>> {
        Ok(self.resources(who)?.cards.clone())
    }
    pub fn library(&self, who: &Session) -> Result<Library> {
        Ok(self.resources(who)?.library.clone())
    }
    pub fn caps(&self, who: &Session) -> Result<Rc<Capabilities>> {
        Ok(self.resources(who)?.caps.clone())
    }
    pub fn end_loan(&self, who: &Session) {
        let mut loan = self.0.services.loan.borrow_mut();
        if loan.as_ref().is_some_and(|r| r.who.same_login(who)) { *loan = None }
    }

    pub fn set_profiles(&self, who: &Session, profiles: Vec<Value>) {
        if who.temporary() || self.client().check(who).is_err() { return }
        #[cfg(feature = "player")]
        self.lossless().observe(self, who, &profiles);
        let Some(owner) = self.saved().edit(|reg,s| reg.selected_lifetime(s)) else { return };
        if !profiles.is_empty() {
            self.saved().edit(|reg,s| reg.remember_profiles(s, &owner, &profiles));
        }
        self.0.services.profiles.replace((!profiles.is_empty()).then(|| (owner, who.clone(), profiles)));
    }
    pub fn profiles_of(&self, who: &Value) -> Option<Vec<Value>> {
        let people = self.0.services.profiles.borrow();
        let (login, owner, profiles) = people.as_ref()?;
        let active = self.saved().edit(|reg,s| reg.selected_lifetime(s))?;
        (login.ptr_eq(&active) && self.client().check(owner).is_ok()
            && who["serverUrl"] == owner.fields()["serverUrl"] && who["userId"] == owner.fields()["userId"])
            .then(|| profiles.clone())
    }

    // Each controller registers a weak reference to its cache once. Commit
    // all projections before a redraw can put an old item back into Cards.
    pub fn on_watched(&self, listen: impl Fn(&Session, &WatchMark) + 'static) {
        self.0.services.mark_listeners.borrow_mut().push(Box::new(listen));
    }

    pub fn confirmed_watched(&self, who: &Session, change: &WatchMark) -> Result<()> {
        self.cards(who)?.borrow_mut().mark(change);
        for listen in self.0.services.mark_listeners.borrow().iter() { listen(who, change); }
        Ok(())
    }

    pub fn bind_popped_mark(&self, prepare: impl Fn(&Session, &WatchMark) -> Option<HomeMark> + 'static) {
        self.0.services.popped_mark.replace(Some(Box::new(prepare)));
    }

    pub fn bind_home_mark(&self, prepare: impl Fn(&Session, &WatchMark, Option<HomeMark>) -> Option<HomeMark> + 'static) {
        self.0.services.home_mark.replace(Some(Box::new(prepare)));
    }

    // Press order belongs to the viewer, independent of visits and Home
    // snapshots. A settled newer write must not revive the older ticket.
    pub fn watch_press(&self, who: &Session, change: &WatchMark) -> Weak<()> {
        let Ok(resources) = self.resources(who) else { return Weak::new() };
        let mut presses = resources.presses.borrow_mut();
        presses.retain(|(old, ticket)| Rc::weak_count(ticket) != 0 && !old.overlaps(change));
        let ticket = Rc::new(());
        let reply = Rc::downgrade(&ticket);
        presses.push((change.clone(), ticket));
        reply
    }

    pub fn prepare_home_mark(&self, who: &Session, change: &WatchMark) -> Option<HomeMark> {
        self.client().check(who).ok()?;
        let handler = self.0.services.home_mark.borrow();
        let popped = self.0.services.popped_mark.borrow();
        handler.as_ref()?(who, change, popped.as_ref().and_then(|prepare| prepare(who, change)))
    }

    pub fn bind_recent(&self, read: impl Fn(&Session) -> Vec<Value> + 'static) {
        self.0.services.recent.replace(Some(Box::new(read)));
    }
    pub fn recent_home(&self, who: &Session) -> Vec<Value> {
        if who.temporary() || self.client().check(who).is_err() { return Vec::new() }
        self.0.services.recent.borrow().as_ref().map(|read| read(who)).unwrap_or_default()
    }

    pub fn bind_screens(&self, screens: Box<dyn Screens>) {
        self.0.services.screens.replace(Some(screens));
    }
    pub fn has_screens(&self) -> bool {
        self.0.services.screens.borrow().as_ref().is_some_and(|s| s.available())
    }
    pub fn launch_line(&self, item: &Value) -> Option<Launch> {
        self.0.services.screens.borrow().as_ref()?.launch(item)
    }

    fn playback(&self, who: &Session) -> Option<RefMut<'_, Playback>> {
        if who.temporary() || !who.fields()["profileId"].as_str().is_some_and(|id| !id.is_empty())
            || self.client().check(who).is_err() { return None }
        let mut prefs = self.0.services.playback.borrow_mut();
        prefs.select(who);
        Some(prefs)
    }

    pub(crate) fn video_settings(&self, who: &Session) -> VideoSettings {
        let Some(prefs) = self.playback(who) else { return VideoSettings::default() };
        VideoSettings {
            hdr: prefs.hdr.unwrap_or(true),
            dolby_vision: prefs.dolby_vision.unwrap_or(true),
        }
    }

    pub(crate) fn accept_video_settings(&self, who: &Session, values: &Value) {
        let Some(mut prefs) = self.playback(who) else { return };
        if let Some(value) = values[HDR].as_bool() { prefs.hdr = Some(value); }
        if let Some(value) = values[DOLBY_VISION].as_bool() { prefs.dolby_vision = Some(value); }
    }

    pub(crate) fn bind_playback_loaded(&self, read: impl Fn(&Session) + 'static) {
        self.0.services.playback_loaded.replace(Some(Rc::new(read)));
    }

    pub(crate) fn accept_quality(&self, who: &Session, value: &Value) {
        if let Some(mut prefs) = self.playback(who) { prefs.quality.accept(value); }
    }

    pub(crate) fn resolution_for(&self, who: &Session) -> u32 {
        self.playback(who).map_or(2160, |prefs| prefs.quality.cap())
    }

    pub fn resolution(&self) -> u32 { self.0.services.playback.borrow().quality.cap() }

    // Only the access category changed. Pending reads under the retired
    // grant need replacing, even when an older cap is still in use.
    pub fn complete_resolution(&self, who: &Session) {
        if self.0.services.playback.borrow().owner.is_none() { return }
        let pending = self.playback(who).is_some_and(|prefs| prefs.quality.pending());
        if pending { self.load_resolution(who); }
    }

    pub async fn effective(&self, who: &Session, keys: &[&str]) -> Result<Value> {
        self.effective_until(who, keys, &|| false).await
    }

    pub(in crate::runtime) async fn effective_until(&self, who: &Session, keys: &[&str], retired: &dyn Fn() -> bool) -> Result<Value> {
        let projection = settings::effective_request(&self.client().device_id()?, keys);
        let path = projection["path"].as_str().ok_or_else(Error::invalid)?;
        let request = Request::get(path).television();
        let reply = self.client().response(who, &request, retired).await?;
        settings::effective_rows(&request.json(&reply)?).ok_or_else(Error::invalid)
    }

    pub(crate) fn accept_poster_size(&self, who: &Session, row: &Value) {
        use crate::{runtime::account::profile, view::PosterSize};
        let Some(value) = row.get("value") else { return };
        let Ok(cards) = self.cards(who) else { return };
        let next = match profile::poster_size(value,row["source"].as_str(),who.fields()["profileIsChild"] == true) {
            "compact" => PosterSize::Compact, "large" => PosterSize::Large, _ => PosterSize::Standard
        };
        let mut cards = cards.borrow_mut();
        if cards.poster_size == next { return }
        cards.poster_size = next;
        drop(cards);
        if matches!(self.open().0.as_str(), "rails" | "grid") { self.again(); }
    }

    pub fn load_resolution(&self, who: &Session) {
        let Some(generation) = self.playback(who).map(|mut prefs| prefs.quality.reload()) else { return };
        let (ui, who) = (self.clone(), who.clone());
        self.spawn(async move {
            let state = &ui.0.services.playback;
            let retired = || state.borrow().quality.begin() != generation;
            if retired() { return }
            let poster = crate::runtime::account::profile::CARD_PRESENTATION;
            let keys = ["playback.preferred_quality", HDR, DOLBY_VISION, poster, crate::localize::APP_LANGUAGE];
            let mut rows = ui.effective_until(&who, &keys, &retired).await;
            if retired() || ui.client().check(&who).is_err() { return }
            // Older contracts reject an unknown key for the whole projection. Read the
            // video choices alone, then each optional key, so one cannot cost another.
            let rejected = |e: &Error| e.answered(422) || e.answered(400);
            let isolated = matches!(&rows, Err(e) if rejected(e));
            if isolated {
                rows = ui.effective_until(&who, &keys[..3], &retired).await;
                if retired() || ui.client().check(&who).is_err() { return }
            }
            let mut prefs = state.borrow_mut();
            prefs.quality.loaded(generation, rows.as_ref().ok());
            let Ok(mut rows) = rows else { return };
            prefs.hdr = prefs.hdr.or_else(|| rows[HDR]["value"].as_bool());
            prefs.dolby_vision = prefs.dolby_vision.or_else(|| rows[DOLBY_VISION]["value"].as_bool());
            drop(prefs);
            let mut language_unread = false;
            if isolated {
                for key in [poster, crate::localize::APP_LANGUAGE] {
                    let one = ui.effective_until(&who, &[key], &retired).await;
                    if retired() || ui.client().check(&who).is_err() { return }
                    match one {
                        Ok(mut one) => rows[key] = one[key].take(),
                        Err(e) if rejected(&e) => {}
                        Err(_) => language_unread |= key == crate::localize::APP_LANGUAGE,
                    }
                }
            }
            ui.accept_poster_size(&who, &rows[poster]);
            let choice = crate::localize::preference(&rows);
            if !language_unread && ui.0.language.replace(choice) != choice {
                ui.emit(super::Effect::Language(choice));
            }
            let read = ui.0.services.playback_loaded.borrow().clone();
            if let Some(read) = read { read(&who); }
        });
    }
}
