//! Settings edits one signed-in viewer. A visit owns the visible document.
//! Writes may finish after Back, but never after a change of viewer.
mod accounts;
mod appearance;
mod connection;
mod data;
mod devices;
mod document;
mod manifest;
mod metadata;
mod overlays;
mod pending;
mod performance;
mod rows;
mod help;
mod interface;
mod theme;
mod held;
#[cfg(feature = "player")]
mod audio;
#[cfg(feature = "player")]
mod fel;
mod support;
mod writes;
#[cfg(test)]
mod tests;

use super::{
    account::{avatars, child, profile::Launch},
    browse::Browse,
    catalog::browse as catalog,
    client::{Error, Request, Result, Session},
    details::Details,
    entry::{Departure, Entry, LoginMarker},
    prefs::{language, local, settings as api, style, subtitles},
    ui::Ui,
};
use serde_json::{json, Value};
use std::{cell::{Cell, RefCell}, collections::{HashMap, HashSet}, future::Future, rc::{Rc, Weak}};
use accounts::Account;
use document::{Choice, Group, Row, Sheet};
use manifest::*;
use pending::Snapshot;

/// Borrow the existing screen owners. Phone access is always decided by
/// the TV service. IDs are private and must never be row keys.
pub(crate) trait Host {
    fn entry(&self) -> &Entry;
    fn browse(&self) -> &Browse;
    fn details(&self) -> &Details;
    fn allowed_phones(&self) -> Vec<(String, String)>;
    fn phone_security(&self) -> &'static str;
    fn phone_code(&self) -> Vec<String>;
    fn phone_encryption(&self, action: &str) -> bool;
    fn forget_phone(&self, id: &str) -> bool;
}

pub(crate) struct Settings {
    ui: Ui,
    host: Rc<dyn Host>,
    state: RefCell<State>,
    owner: RefCell<Option<Session>>,
    login: RefCell<Option<Weak<()>>>,
    epoch: Cell<u64>,
    visit: Cell<u64>,
    next_phone: Cell<u64>,
    sheet_revision: Cell<u64>,
}

#[derive(Default)]
struct State {
    contract: Option<Value>,
    values: Value,
    sources: HashMap<String, String>,
    suggested: HashMap<String, Vec<Value>>,
    writes: HashMap<String, u64>,
    saving: HashSet<String>,
    pending: HashMap<&'static str, pending::Pending>,
    held: HashMap<&'static str, held::Change>,
    error: String,
    rendered_language: Option<crate::localize::Language>,
    load_error: String,
    retrying: bool,
    // Which discovery read may still settle the video skip check.
    reads: u64,
    video_skips: Check,
    role: String,
    overlay_config: Option<Value>,
    adult: bool,
    not_interested_available: Option<bool>,
    theme_available: Option<bool>,
    #[cfg(feature = "player")]
    primary: bool,
    #[cfg(feature = "player")]
    opening_homebrew: Weak<()>,
    look: Value,
    look_here: bool,
    brightness: Option<Value>,
    connection: connection::Connection,
    reset_notice: String,
    phone_keys: HashMap<String, String>,
    runs: HashMap<String, Action>,
    listed: String,
    over: Option<Sheet>,
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Check { #[default] Read, Running, Failed }

impl State {
    fn fresh() -> Self {
        Self { values: json!({}), look: style::default_appearance(), ..Self::default() }
    }

    fn bump(&mut self, key: &str) -> u64 {
        // A scope change or reset supersedes any ordinary edits.
        self.pending.remove(key);
        self.held.remove(key);
        let version = self.writes.entry(key.to_owned()).or_default();
        *version += 1;
        *version
    }

    fn revision(&self, key: &str) -> u64 { self.writes.get(key).copied().unwrap_or_default() }
}

#[derive(Clone)]
struct Editor {
    settings: Rc<Settings>,
    who: Session,
    login: Weak<()>,
    epoch: u64,
    visit: u64,
}

impl std::ops::Deref for Editor {
    type Target = Settings;
    fn deref(&self) -> &Settings { &self.settings }
}

// Only actions in the last document may run. Private values stay with the
// command, never in the JSON sent to the renderer or the input queue.
#[derive(Clone)]
enum Action {
    BadgeOptions(&'static str),
    BadgeField(&'static str),
    BadgeList(&'static str),
    BadgeItem(&'static str, String),
    BadgeSelect(&'static str, String, &'static str),
    Exceptions(Option<String>),
    Picture,
    Passthrough,
    Profile7,
    Signal,
    Close,
    #[cfg(feature = "player")]
    Audio(audio::Choice),
    #[cfg(feature = "player")]
    Fel,
    Retry,
    RetrySkips,
    Choose(&'static str, String),
    Save(&'static str, Value),
    Inherit(Vec<&'static str>),
    Local(&'static str, Value),
    Next(&'static str),
    ResetPlayback,
    Confirm(&'static str, &'static str, &'static str, Box<Action>),
    TitleArt(bool, bool, bool),
    Spoiler(&'static str),
    Style(&'static str, Value),
    ChooseStyle(&'static str, &'static str),
    Brightness(&'static str),
    SetBrightness(&'static str, u8),
    ResetStyle,
    CaptionScope(bool),
    TestSpeed,
    ResetLimit,
    LaunchPicker,
    SetLaunch(Launch),
    PosterSize(crate::view::PosterSize),
    ThemeMode(Option<&'static str>),
    HeldMenu(&'static str),
    RetryHeld(&'static str, u64),
    DiscardHeld(&'static str, u64),
    AppLanguagePicker,
    SetAppLanguage(Option<crate::localize::Language>),
    Navigate(&'static str),
    Pin(&'static str),
    Devices(devices::Command),
    SignOut(Account),
    Remove(Account, Departure),
    PhoneCode,
    ConfigurePhone(&'static str),
    ForgetPhone(String),
    Report(bool, usize),
    Privacy,
    Source,
    Thanks(usize),
    Licenses,
    Logging(bool),
    Logs,
    Performance(performance::Command),
}

fn text(v: &Value) -> &str { v.as_str().unwrap_or_default() }
fn list(v: &Value) -> &[Value] { v.as_array().map(Vec::as_slice).unwrap_or_default() }
fn app() -> &'static str { crate::APP.trim() }
fn version() -> &'static str { include_str!("../../../brand/version").trim() }

impl Settings {
    pub(crate) fn new(ui: Ui, host: Rc<dyn Host>) -> Rc<Self> {
        support::retire_history(&ui);
        let settings = Rc::new(Self {
            ui, host, state: RefCell::new(State::fresh()), owner: RefCell::default(),
            login: RefCell::default(), epoch: Cell::default(), visit: Cell::default(), next_phone: Cell::default(),
            sheet_revision: Cell::default(),
        });
        let weak = Rc::downgrade(&settings);
        settings.ui.bind_playback_loaded(move |who| {
            let Some(editor) = weak.upgrade().and_then(|settings| settings.editor()) else { return };
            if editor.who.same_page_scope(who) { editor.playback_loaded(); }
        });
        settings
    }

    pub(crate) fn forget(&self) {
        crate::perf::reset();
        self.owner.take();
        self.login.take();
        self.epoch.set(self.epoch.get() + 1);
        self.ui.end_debug();
        self.state.replace(State::fresh());
        self.host.entry().retire_child_pin_edit();
    }

    fn selected_login(&self) -> Option<Weak<()>> {
        self.ui.saved().edit(|registry, store| registry.selected_lifetime(store))
    }

    pub(crate) fn on_show(&self, kind: &str) {
        if kind == "settings" {
            // An install can reuse every session field, including both tokens.
            // A normal grant rotation keeps this registry marker.
            let login = self.selected_login();
            let replaced = self.login.borrow().as_ref().is_some_and(|old|
                login.as_ref().is_none_or(|active| !active.ptr_eq(old)));
            if replaced { self.forget(); }
            self.login.replace(login);
        }
        {
            let mut s = self.state.borrow_mut();
            s.adult = false;
            s.theme_available = None;
            if s.not_interested_available != Some(true) { s.not_interested_available = None; }
            #[cfg(feature = "player")]
            { s.primary = false; s.opening_homebrew = Weak::new(); }
            s.over = None;
            s.runs.clear();
        }
        self.sheet_revision.set(self.sheet_revision.get() + 1);
        self.host.entry().retire_child_pin_edit();
    }

    pub(super) fn expire_debug(self: &Rc<Self>) {
        let expired = self.ui.debug_expired();
        let sheet = self.state.borrow().over.as_ref().is_some_and(|sheet| sheet.debug);
        if expired || (sheet && !self.ui.debug_active()) {
            if sheet { self.state.borrow_mut().over = None; }
            if let Some(editor) = self.editor() { editor.draw(); }
        }
    }

    fn editor(self: &Rc<Self>) -> Option<Editor> {
        let who = self.owner.borrow().clone()?;
        let login = self.login.borrow().clone()?;
        let editor = Editor { settings: self.clone(), who, login, epoch: self.epoch.get(), visit: self.visit.get() };
        editor.visible().then_some(editor)
    }

    pub(crate) fn show(self: &Rc<Self>) {
        self.show_with_sign_out(None);
    }

    fn show_with_sign_out(self: &Rc<Self>, pending: Option<Account>) {
        if self.ui.open().0 != "settings" { return }
        let Ok(who) = self.ui.session() else { self.forget(); return };
        if self.owner.borrow().as_ref().is_some_and(|old| !old.same_login(&who) || self.ui.client().check(old).is_err()) {
            self.forget();
        }
        self.on_show("settings");
        self.owner.replace(Some(who));
        self.visit.set(self.ui.visit());
        let Some(editor) = self.editor() else { return };
        self.state.borrow_mut().retrying = false;
        // A previous visit may have seen a different receiver on the same input.
        #[cfg(feature = "player")]
        plx_os::tv::receiver::refresh();
        if let Some(account) = pending { editor.sign_out(account); } else { editor.draw(); }
        editor.discover();
        editor.load();
        #[cfg(feature = "tv")]
        editor.follow_receiver();
    }

    pub(crate) fn action(self: &Rc<Self>, name: &str, args: &[Value]) -> bool {
        if !matches!(name, "settingsAppearance" | "settingsOk" | "settingsPick" | "settingsClose" | "settingsSignOut" | "phoneAccessChanged") {
            return false
        }
        let Some(editor) = self.editor() else { return true };
        if name == "settingsAppearance" {
            editor.discover_not_interested();
            editor.discover_theme();
            return true
        }
        let action = {
            let s = self.state.borrow();
            match name {
                "settingsOk" if s.over.is_none() => args.first().and_then(Value::as_str)
                    .and_then(|key| s.runs.get(key)).cloned(),
                "settingsSignOut" if s.over.is_none() => editor.current_account().map(Action::SignOut),
                "settingsPick" => args.first().and_then(Value::as_u64).and_then(|n| usize::try_from(n).ok())
                    .and_then(|n| s.over.as_ref()?.actions.get(n).cloned()),
                "settingsClose" => s.over.as_ref().map(|sheet| sheet.back.clone()),
                "phoneAccessChanged" if s.over.as_ref().is_some_and(|sheet| sheet.phone) => Some(Action::Close),
                _ => None,
            }
        };
        if let Some(action) = action {
            self.state.borrow_mut().over = None;
            #[cfg(feature = "player")]
            { self.state.borrow_mut().opening_homebrew = Weak::new(); }
            self.sheet_revision.set(self.sheet_revision.get() + 1);
            editor.run(action);
        } else if name == "phoneAccessChanged" { editor.draw(); }
        true
    }
}

impl Editor {
    fn live(&self) -> bool {
        self.epoch == self.settings.epoch.get() && self.ui.client().check(&self.who).is_ok()
            && self.selected_login().is_some_and(|active| active.ptr_eq(&self.login))
    }
    fn visible(&self) -> bool {
        self.visit == self.ui.visit() && self.ui.open().0 == "settings" && self.live()
    }
    fn current(&self, key: &str, number: u64) -> bool {
        self.live() && self.state.borrow().revision(key) == number
    }
    fn spawn<F: Future<Output = ()> + 'static>(&self, work: impl FnOnce(Editor) -> F + 'static) {
        let editor = self.clone();
        self.ui.spawn(async move { if editor.live() { work(editor).await } });
    }
    fn run(&self, action: Action) {
        if !self.visible() { return }
        use Action::*;
        if self.host.entry().family_limited() && matches!(action, Navigate(_) | Pin(_) | Devices(_) |
            SignOut(_) | Remove(..) | PhoneCode | ConfigurePhone(_) | ForgetPhone(_)) { return self.draw(); }
        match action {
            BadgeOptions(key) => self.badge_options(key),
            BadgeField(field) => self.badge_field(field),
            BadgeList(key) => self.badge_list(key),
            BadgeItem(key,id) => self.badge_item(key,&id),
            BadgeSelect(key,id,field) => self.badge_select(key,&id,field),
            Exceptions(source) => self.exceptions(source),
            Close => self.draw(),
            #[cfg(feature = "player")]
            Audio(choice) => self.audio_choice(choice),
            #[cfg(feature = "player")]
            Fel => self.fel_details(),
            Retry => {
                if self.state.borrow().retrying { return }
                self.state.borrow_mut().retrying = true;
                self.draw();
                self.load();
            }
            RetrySkips => self.retry_video_skips(),
            Confirm(title, words, yes, run) => self.ask(title, words, yes, *run),
            Choose(key, title) => self.choose(key, &title),
            Save(key, value) => self.save(key, value),
            Inherit(keys) => self.inherit(keys),
            Next(mode) => self.next_episode(mode),
            ResetPlayback => self.reset_playback(),
            TitleArt(show, all, was_all) => self.title_art(show, all, was_all),
            Spoiler(key) => self.spoiler(key),
            Local(key, value) => {
                // Checked again here, after any confirmation.
                if key == "watch-together" && !self.may_switch_rooms(&self.state.borrow()) { return self.draw() }
                {
                    let mut store = self.ui.saved().store.borrow_mut();
                    match key {
                        "reduce-motion" => local::set_reduce_motion(&mut store, value == true),
                        "missing-episodes" => catalog::set_show_missing_episodes(&mut store, value == true),
                        "watch-together" => crate::runtime::rooms::set_enabled(&mut store, value == true),
                        "force-audio-passthrough" => local::set_local_force_audio_passthrough(&mut store, text(&value)),
                        "dolby-vision-profile7" => local::set_profile7_always(&mut store, value == true),
                        "subtitles-after-skip-back" => local::set_local_subtitles_after_skip_back(&mut store, value == true),
                        _ => return,
                    }
                }
                self.draw();
            }
            Style(key, value) => self.change_style(key, value),
            ChooseStyle(key, title) => self.choose_style(key, title),
            Brightness(range) => self.choose_brightness(range),
            SetBrightness(range, n) => self.set_brightness(range, n),
            ResetStyle => self.reset_style(),
            CaptionScope(here) => self.caption_scope(here),
            TestSpeed => self.test_speed(),
            ResetLimit => self.reset_limit(),
            LaunchPicker => self.launch_picker(),
            PosterSize(size) => self.set_poster_size(size),
            ThemeMode(mode) => self.set_theme_mode(mode),
            HeldMenu(key) => self.held_menu(key),
            RetryHeld(key, revision) => self.retry_held(key,revision),
            DiscardHeld(key, revision) => self.discard_held(key,revision),
            AppLanguagePicker => self.app_language_picker(),
            SetAppLanguage(choice) => self.set_app_language(choice),
            SetLaunch(launch) => {
                launch.write(&mut self.ui.saved().store.borrow_mut());
                self.draw();
            }
            Navigate(name) => self.ui.action(name, vec![]),
            Pin(mode) => self.pin(mode),
            Devices(command) => self.devices(command),
            SignOut(account) => self.sign_out(account),
            Remove(account, owner) => self.remove(account, owner),
            PhoneCode => self.phone_code(),
            ConfigurePhone(mode) => self.configure(mode),
            ForgetPhone(id) => self.forget_phone(&id),
            Report(details, at) => self.report(details, at),
            Privacy => self.privacy(),
            Picture => self.picture_output(),
            Passthrough => self.choose_passthrough(),
            Profile7 => self.choose_profile7(),
            Signal => self.signal_information(),
            Source => self.source(),
            Thanks(at) => self.thanks(at),
            Licenses => self.licenses(),
            Performance(command) => self.performance(command),
            Logging(on) => self.logging(on),
            Logs => self.logs(),
        }
    }
}
