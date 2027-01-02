//! The core owns one Ui per runtime. A viewer change and a page visit are
//! different boundaries: navigating back must never restore an old account.
pub(crate) mod theme;
mod panel;
mod debug;
mod services;
pub(crate) use services::Screens;
mod clock;
#[cfg(test)]
mod tests;

use super::{
    account::child::{PinReply, PinWork},
    client::{Client, Result, Saved, Session},
    tasks::{Shared, Spawner},
    transport::{Reply, Transport, Work},
};
use serde_json::Value;
use std::{cell::{Cell, RefCell}, collections::VecDeque, future::Future, rc::Rc, time::Duration};

type Page = (String, String);

/// Effects remain on the core thread. The event driver forwards only the
/// native drawing messages, never a Session or a private action argument.
pub(crate) enum Effect {
    Language(Option<crate::localize::Language>),
    Page(String, String, Value),
    Failed(String, String, String),
    Notice(String),
    Show(String, String),
    Action(String, Vec<Value>),
    Play(Session, Value, Value, Value),
    /// The resolved Watch must travel with the exact choices and start it produced.
    PlayReady(Session, Value, Value, Value, Value),
    ShuffleReady(Session, super::details::shuffle::Shuffle, Value, Option<u64>),
    Forget,
    Bar,
    RestrictViewer,
    PhonesAway,
    RetireHouseholds,
    PhonesFor,
    DropPlay,
    Youtube(String),
}

pub(super) struct TitleLink {
    source: u64,
    who: Session,
    target: Page,
    pub library: Option<String>,
    pub name: Option<String>,
    pub verified: Option<Value>,
    pub ordinary: bool,
    pub anchor: Option<(String, Option<i64>)>,
}

#[derive(Default)]
struct Location {
    title_link: Option<TitleLink>,
    viewer: u64,
    visit: u64,
    level_generation: u64,
    depth: usize,
    returning: bool,
    open: Page,
    before: Page,
    home: Option<Shared<()>>,
}

impl Location {
    fn finish_home(&mut self) {
        if let Some(done) = self.home.take() { done.finish(()) }
    }
}

struct Inner {
    debug: RefCell<Option<plx_base::diag::timing::Grant<'static>>>,
    caption_cache: RefCell<super::play::device_captions::CaptionCache>,
    theme_generation: Cell<u64>,
    theme_foreground: Cell<bool>,
    theme: RefCell<Option<std::rc::Weak<dyn theme::ThemeMusic>>>,
    room_player: RefCell<std::rc::Weak<super::play::Play>>,
    room_epoch: Cell<u64>,
    io: Transport,
    spawner: Spawner,
    client: Client,
    saved: Rc<Saved>,
    effects: RefCell<VecDeque<Effect>>,
    language: Rc<Cell<Option<crate::localize::Language>>>,
    location: RefCell<Location>,
    panel: RefCell<Option<panel::Panel>>,
    revision: Cell<u64>,
    pick_start: RefCell<Option<Shared<()>>>,
    services: services::Services,
    watches: Rc<super::details::playback::Watches>,
    #[cfg(feature = "player")]
    lossless: super::lossless::Controller,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct VideoSettings {
    pub(crate) hdr: bool,
    pub(crate) dolby_vision: bool,
}

impl Default for VideoSettings {
    fn default() -> Self { Self { hdr: true, dolby_vision: true } }
}

#[derive(Clone)]
pub(crate) struct Ui(Rc<Inner>);

#[cfg(test)]
thread_local!(pub(crate) static CAPTION_FACES: std::cell::Cell<Option<spool_handoff::SubtitleFamily>> =
    const { std::cell::Cell::new(None) });

impl Ui {
    pub fn new(io: Transport, spawner: Spawner, client: Client, saved: Rc<Saved>) -> Self {
        Self(Rc::new(Inner {
            debug: RefCell::default(),
            caption_cache: RefCell::default(),
            theme_generation: Cell::new(0),
            theme_foreground: Cell::new(true),
            theme: RefCell::default(),
            room_player: RefCell::default(), room_epoch: Cell::new(0),
            io, spawner, client, saved,
            effects: RefCell::default(), location: RefCell::default(),
            language: Rc::default(),
            panel: RefCell::default(), revision: Cell::new(0), pick_start: RefCell::default(),
            services: services::Services::default(),
            watches: Rc::default(),
            #[cfg(feature = "player")]
            lossless: super::lossless::Controller::default(),
        }))
    }

    #[cfg(test)]
    pub fn fixture(f: &super::client::fixture::Fixture) -> Self {
        Self::new(f.io.clone(), f.tasks.spawner.clone(), f.client.clone(), f.saved.clone())
    }

    pub(super) fn bind_room_player(&self, play: &Rc<super::play::Play>) { self.0.room_player.replace(Rc::downgrade(play)); }
    pub(super) fn room_player(&self) -> Option<Rc<super::play::Play>> { self.0.room_player.borrow().upgrade() }
    pub(super) fn room_epoch(&self) -> u64 { self.0.room_epoch.get() }
    pub(super) fn cancel_room(&self) {
        self.0.room_epoch.set(self.room_epoch().wrapping_add(1));
        #[cfg(feature = "player")]
        if let Some(play) = self.room_player() { play.dismiss_end(); }
    }

    pub fn client(&self) -> &Client { &self.0.client }
    #[cfg(feature = "player")]
    pub(super) fn lossless(&self) -> &super::lossless::Controller { &self.0.lossless }
    pub fn saved(&self) -> &Saved { &self.0.saved }
    // Menus are built on the core thread, before projection to the renderer.
    pub fn language(&self) -> crate::localize::Language {
        self.0.language.get().unwrap_or_else(crate::localize::device)
    }
    pub fn session(&self) -> Result<Session> { self.client().session() }
    pub fn spawner(&self) -> &Spawner { &self.0.spawner }
    pub fn spawn(&self, job: impl Future<Output = ()> + 'static) { self.spawner().spawn(job) }
    pub async fn delay(&self, ms: u64) { self.0.io.delay(Duration::from_millis(ms)).await }

    /// The worker gets only one derivation. The core retains all account
    /// context and checks the result against the request that initiated it.
    pub async fn pin(&self, work: PinWork) -> PinReply {
        let Reply::Pin(reply) = self.0.io.send(Work::Pin(work)).await else {
            unreachable!("unexpected reply for PIN worker")
        };
        // Transport has now dropped the completed slot. It has a single reader.
        Rc::try_unwrap(reply).unwrap_or_else(|_| unreachable!("shared PIN reply"))
    }

    pub fn watches(&self) -> Rc<super::details::playback::Watches> { self.0.watches.clone() }

    pub async fn watch_start(&self, who: &Session, item: &Value) -> Result<Option<(Value, Value, Value)>> {
        super::details::playback::watch_start(self, who, item).await
    }

    pub fn viewer(&self) -> u64 { self.0.location.borrow().viewer }
    // A settlement redraw gets a fresh visit but keeps the underlying level.
    pub(super) fn level_generation(&self) -> u64 { self.0.location.borrow().level_generation }
    pub fn visit(&self) -> u64 { self.0.location.borrow().visit }
    pub fn open(&self) -> Page { self.0.location.borrow().open.clone() }
    pub fn before(&self) -> Page { self.0.location.borrow().before.clone() }
    pub fn at(&self, kind: &str, id: &str) -> bool {
        let here = self.0.location.borrow();
        here.open.0 == kind && here.open.1 == id
    }

    pub fn depth(&self) -> usize { self.0.location.borrow().depth }
    pub fn returning(&self) -> bool { self.0.location.borrow().returning }

    #[cfg(test)]
    pub fn begin_page(&self, kind: &str, id: &str) {
        self.begin_level(kind, id, 1, false);
    }

    // Keep the source on the core, for just the push caused by this press.
    pub(super) fn go_title(&self, who: &Session, kind: &str, id: &str, library: Option<&str>,
        name: &Value, anchor: Option<(String, Option<i64>)>) {
        let link = TitleLink {
            source: self.visit(), who: who.clone(), target: (kind.into(), id.into()),
            library: library.map(String::from), anchor, verified: None, ordinary: false,
            name: super::library::cards::heading_text(name).map(String::from),
        };
        self.0.location.borrow_mut().title_link = Some(link);
        self.page("go", "", serde_json::json!([kind, id]));
    }

    pub(super) fn go_verified(&self, who: &Session, kind: &str, id: &str, item: Value) {
        let link = TitleLink {
            source: self.visit(), who: who.clone(), target: (kind.into(), id.into()),
            library: item["LibraryId"].as_str().map(String::from),
            verified: Some(item), ordinary: false, name: None, anchor: None,
        };
        self.0.location.borrow_mut().title_link = Some(link);
        self.page("go", "", serde_json::json!([kind, id]));
    }

    pub(super) fn select_copy(&self, who: &Session, target: Page, library: Option<String>) {
        let link = TitleLink {
            source: self.visit(), who: who.clone(), target, library, ordinary: true,
            verified: None, name: None, anchor: None,
        };
        self.0.location.borrow_mut().title_link = Some(link);
    }

    pub(super) fn take_title_link(&self, who: &Session) -> Option<TitleLink> {
        let mut here = self.0.location.borrow_mut();
        here.title_link.take().filter(|link| !here.returning && link.target == here.open
            && link.source.checked_add(1) == Some(here.visit) && link.who.same_page_scope(who))
    }

    pub fn begin_level(&self, kind: &str, id: &str, depth: usize, returning: bool) {
        self.set_theme_music(None);
        let mut here = self.0.location.borrow_mut();
        // Settlement redraws the visible level. Leaving it, including a
        // fresh push of the same page, permanently retires the old press.
        let changed = !returning || here.depth != depth.max(1) || here.open.0 != kind || here.open.1 != id;
        if changed {
            here.level_generation += 1;
            self.cancel_pick_start();
        }
        here.visit += 1;
        here.depth = depth.max(1);
        here.returning = returning;
        here.before = std::mem::replace(&mut here.open, (kind.into(), id.into()));
        if kind != "rails" || id != "home" { here.finish_home() }
        drop(here);
        #[cfg(feature = "player")]
        if changed {
            if let Some(play) = self.room_player() { play.dismiss_end(); }
        }
    }

    fn emit(&self, event: Effect) { self.0.effects.borrow_mut().push_back(event) }
    pub fn take(&self) -> Option<Effect> { self.0.effects.borrow_mut().pop_front() }

    pub fn page(&self, kind: &str, id: &str, data: Value) {
        self.emit(Effect::Page(kind.into(), id.into(), data));
        self.finish(kind, id);
    }
    pub fn failed(&self, kind: &str, id: &str, words: &str) {
        self.emit(Effect::Failed(kind.into(), id.into(), words.into()));
        self.finish(kind, id);
    }
    fn finish(&self, kind: &str, id: &str) {
        if kind == "rails" && id == "home" && self.at(kind, id) {
            self.0.location.borrow_mut().finish_home();
        }
    }

    /// The first Home response or a navigation away releases the waiter.
    /// The caller checks the current page and viewer before using the reply.
    pub(super) fn home_response(&self) -> Shared<()> {
        let done = Shared::default();
        if let Some(old) = self.0.location.borrow_mut().home.replace(done.clone()) {
            old.finish(());
        }
        done
    }

    pub async fn home(&self) {
        let done = self.home_response();
        self.show("rails", "home");
        done.wait().await;
    }

    pub fn show(&self, kind: &str, id: &str) { self.emit(Effect::Show(kind.into(), id.into())) }
    pub fn again(&self) {
        let (kind, id) = self.open();
        if !kind.is_empty() { self.show(&kind, &id) }
    }
    pub fn action(&self, name: &str, args: Vec<Value>) { self.emit(Effect::Action(name.into(), args)) }
    pub fn notice(&self, words: &str) { self.emit(Effect::Notice(words.into())) }
    pub fn bar(&self) { self.emit(Effect::Bar) }
    pub fn restrict_viewer(&self) {
        self.end_debug();
        #[cfg(feature = "player")]
        self.lossless().end_viewer();
        super::inbox::dismiss(self);
        self.emit(Effect::RestrictViewer)
    }
    pub fn phones_away(&self) {
        self.end_debug();
        self.emit(Effect::PhonesAway)
    }
    pub fn retire_households(&self) { self.emit(Effect::RetireHouseholds); }
    pub fn phones_for(&self) { self.emit(Effect::PhonesFor) }
    pub fn drop_play(&self) { self.emit(Effect::DropPlay) }
    pub fn youtube(&self, key: &str) { self.emit(Effect::Youtube(key.into())) }
    pub fn qr(&self, text: &str) -> Vec<String> { crate::core::qr(text) }
    pub fn play(&self, who: &Session, item: Value, start: Value, choices: Value) {
        if self.client().check(who).is_ok() {
            self.emit(Effect::Play(who.clone(), item, start, choices))
        }
    }

    pub fn play_ready(&self, who: &Session, item: Value, start: Value, choices: Value, watch: Value) {
        if self.client().check(who).is_ok() {
            self.emit(Effect::PlayReady(who.clone(), item, start, choices, watch))
        }
    }

    // Only the launch waits on this signal. The Pick deck and its pending
    // suggestions survive a phone or device taking over playback.
    pub fn begin_pick_start(&self) -> Shared<()> {
        self.cancel_pick_start();
        let cancelled = Shared::default();
        self.0.pick_start.replace(Some(cancelled.clone()));
        cancelled
    }

    pub fn cancel_pick_start(&self) {
        if let Some(cancelled) = self.0.pick_start.take() {
            cancelled.finish(());
            self.cancel_play_ready();
        }
    }

    pub(crate) fn shuffle_ready(&self, who: Session, pick: super::details::shuffle::Shuffle, watch: Value, count: Option<u64>) {
        if self.client().check(&who).is_ok() { self.emit(Effect::ShuffleReady(who, pick, watch, count)); }
    }

    pub fn cancel_play_ready(&self) {
        self.0.effects.borrow_mut().retain(|e| !matches!(e, Effect::ShuffleReady(..)));
        // Details also cancels on film exit and same-level redraw. While
        // Pick owns the launch, only its own cancellation can retract it.
        if self.0.pick_start.borrow().is_some() { return }
        self.0.effects.borrow_mut().retain(|e| !matches!(e, Effect::PlayReady(..)));
    }

    pub(super) fn device_caption_cache(&self) -> &RefCell<super::play::device_captions::CaptionCache> {
        &self.0.caption_cache
    }

    pub fn forget(&self) {
        self.end_debug();
        self.clear_device_caption_style();
        self.set_theme_music(None);
        #[cfg(feature = "player")]
        self.lossless().end_viewer();
        self.cancel_pick_start();
        self.cancel_play_ready();
        {
            let mut here = self.0.location.borrow_mut();
            here.title_link = None;
            here.viewer += 1;
            here.level_generation += 1;
            here.visit += 1;
            here.depth = 0;
            here.returning = false;
            here.open = Page::default();
            here.before = Page::default();
            here.finish_home();
        }
        self.client().forget();
        self.0.services.forget();
        self.0.language.set(None);
        // Keep cleanup effects and user notices in order. Never deliver
        // pending page content, launches or selections to another viewer.
        self.0.effects.borrow_mut().retain(|event| matches!(event,
            Effect::Notice(_) | Effect::DropPlay | Effect::PhonesAway | Effect::RetireHouseholds | Effect::Forget
        ) || matches!(event,
            Effect::Page(kind, _, Value::Null) if kind == "panel"
        ));
        self.close();
        self.emit(Effect::Forget);
    }
}


impl Ui {
    pub fn caption_font_family_available(&self) -> bool {
        use spool_handoff::SubtitleFamily::{Monospace, Serif};
        self.supports_caption_font_family(Serif) || self.supports_caption_font_family(Monospace)
    }

    pub fn supports_caption_font_family(&self, family: spool_handoff::SubtitleFamily) -> bool {
        if family == spool_handoff::SubtitleFamily::SansSerif {
            return true;
        }
        // The player loads its faces at startup. Tests name theirs.
        #[cfg(test)]
        if CAPTION_FACES.with(|faces| faces.get() == Some(family)) { return true }
        #[cfg(feature = "player")]
        return plxnative_modules::host::caption_font_family_available(family);
        #[cfg(not(feature = "player"))]
        false
    }
}
