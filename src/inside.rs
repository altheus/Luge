//! The pages in the player's program: it has the window, the loop and the films, and asks this for the rest.
//! Luge's code orders a film as it does from a browser, only without a launch, an address or another app.
use crate::{core::{self, Availability, Core}, draw::Ui, say, pages::App, view::Message, voice, Key};
use crate::store::Store;
use plx_ui::consts::Key as Pressed;
use plxnative_modules::host::{ControlWords, Edge, Pages, Passthrough, PointerEdge, set_pages};
use spool_handoff::{Command, Event, Peer};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// The way to Luge's code.
struct Line { commands: Receiver<Command>, core: Core, asked: Arc<Mutex<Option<Instant>>> }
impl Peer for Line {
    fn next_command(&mut self) -> Option<Command> { self.commands.try_recv().ok() }
    fn emit(&mut self, event: Event) {
        if let Event::Started { took, .. } = &event {
            match self.asked.lock().unwrap().take() {
                Some(at) => say(&format!("first picture {:.0} ms after the key; the player's part {took:?}", at.elapsed().as_secs_f64() * 1e3)),
                None => say(&format!("first picture without a key; the player's part {took:?}")),
            }
        }
        self.core.event(&event)
    }
}

#[derive(Default)]
enum Return {
    #[default]
    Open,
    Away,
    Waiting(Receiver<()>),
    // The player still owns the screen. Check again when pages return.
    Deferred,
    // The decision arrived. Input waits for its first complete draw.
    Presenting,
}

struct Inside {
    app: App,
    /// From the first drawing on: it needs the window.
    ui: Option<Ui>,
    messages: Receiver<Message>,
    commands: Option<Receiver<Command>>,
    dirty: bool,
    minute: i64,
    front: bool,
    visible: bool,
    hidden: bool,
    availability: Option<Availability>,
    wake: Return,
    pressed: Vec<Pressed>,
    painted: bool,
    began: Instant,
    home_drawn: bool,
    launching: bool,
    locked: bool,
    deferred: Vec<Message>,
    rebuilt: bool,
    /// When Play was pressed.
    asked: Arc<Mutex<Option<Instant>>>,
    /// The language the player's controls have their words in.
    named: Option<crate::localize::Language>,
}

/// The player's controls have no translations of their own.
fn control_words(language: crate::localize::Language) -> ControlWords {
    use crate::localize::Key;
    let word = |key| language.word(key).to_owned();
    ControlWords {
        play: word(Key::CommonPlay), pause: word(Key::LugePlayerPause), audio: word(Key::LugePlayerAudio), subtitles: word(Key::DetailSubtitles),
        playback: word(Key::SettingsCategoryPlayback), next: word(Key::SettingsPlaybackNextEpisode), stats: word(Key::LugePlayerStats),
        chapters: word(Key::LugePlayerChapters), ends: word(Key::LugePlayerEnds), chapter: word(Key::LugePlayerChapter),
        return_position: word(Key::LugePlayerReturnPosition), watch_intro: word(Key::LugePlayerWatchIntro),
        episode_end: word(Key::LugePlayerEpisodeEnd), sleep_timer: word(Key::PlayerSleepTimerPickerTitle),
        episodes: word(Key::DetailEpisodesTitle),
        return_title: word(Key::LugePlayerReturnToTitle),
        on_deck: word(Key::LugePlayerOnDeck),
        on_deck_failed: word(Key::LugeBrowseRailsFailed),
        loading: word(Key::CommonLoading),
        retry: word(Key::CommonRetry),
        empty: word(Key::DetailNone),
        refused: word(Key::LugeBrowseEpisodesFailed),
        timer_off: word(Key::OptionsOff), timer_minutes: word(Key::CatalogRuntimeMinutesShort),
    }
}

impl Inside {
    fn blocked(&self) -> bool {
        !self.visible || !matches!(self.wake, Return::Open | Return::Presenting)
    }

    fn neutral(&mut self) {
        plx_gfx::gfx::frame_clear(7.0 / 255.0, 8.0 / 255.0, 9.0 / 255.0);
        crate::draw::no_spots();
        self.painted = false;
    }

    fn presented_page(&self) -> bool {
        self.painted && self.visible && matches!(self.wake, Return::Open)
    }

    fn presented(&mut self, ready: bool) {
        self.painted = ready;
        if ready && matches!(self.wake, Return::Presenting) { self.wake = Return::Open; }
    }

    fn availability(&mut self) {
        let state = if !self.visible { Availability::Hidden }
            else if !self.front { Availability::Player }
            else { Availability::Pages { free: self.app.free_for_playback() } };
        if self.availability.replace(state) == Some(state) { return }
        let reply = if self.visible && matches!(self.wake, Return::Away | Return::Deferred | Return::Waiting(_)) {
            let (tx, rx) = channel();
            self.wake = Return::Waiting(rx);
            self.painted = false;
            Some(tx)
        } else { None };
        self.app.core.foreground(state, reply);
    }
}

impl Pages for Inside {
    fn peer(&mut self) -> Box<dyn Peer> {
        Box::new(Line { commands: self.commands.take().expect("one line to the player"), core: self.app.core.clone(), asked: self.asked.clone() })
    }
    fn page_input_blocked(&self) -> bool { self.launching || !self.presented_page() }
    fn key(&mut self, key: Pressed, edge: Edge) {
        if self.page_input_blocked() { return }
        // A held key from before concealment has no down edge on this page.
        let held = self.pressed.iter().position(|&k| k == key);
        match edge {
            Edge::Down if held.is_none() => self.pressed.push(key),
            Edge::Repeat if held.is_none() => return,
            Edge::Up => {
                let Some(i) = held else { return };
                self.pressed.swap_remove(i);
            }
            _ => {}
        }
        if matches!(key, Pressed::Play | Pressed::PlayPause) {
            if edge == Edge::Down { self.dirty |= self.app.focused_play(); }
            return
        }
        let key = match key { Pressed::Up => Key::Up, Pressed::Down => Key::Down, Pressed::Left { .. } => Key::Left, Pressed::Right { .. } => Key::Right, Pressed::Ok => Key::Ok, Pressed::Back => Key::Back, _ => return self.app.forget() };
        let now = Instant::now();
        if edge == Edge::Up { self.dirty |= self.app.spent(key) && self.app.release(now); return }
        // Only a down confirms. A hold is timed by App::held, even if the
        // original page or focus changes before the first repeat.
        if key == Key::Ok && edge == Edge::Repeat { return }
        if key == Key::Ok { *self.asked.lock().unwrap() = Some(now) }
        self.dirty |= self.app.key(key, now);
        // Only a press begins a hold: this one's was for what was here before.
        if edge == Edge::Repeat { self.app.forget() }
        // The program stays: the television's own Home comes over it.
        if std::mem::take(&mut self.app.leave) && plx_os::tv::home::take_root_press() { say("back at the first page"); plx_os::tv::home::go_home() }
    }
    fn point(&mut self, x: f32, y: f32, edge: PointerEdge) {
        if self.page_input_blocked() { return }
        let (now, press) = (Instant::now(), edge == PointerEdge::Down);
        if edge == PointerEdge::Up { self.dirty |= !self.app.spent(Key::Ok) && self.app.release(now); return }
        if press { *self.asked.lock().unwrap() = Some(now); say(&format!("pressed at {x:.0},{y:.0}")) }
        self.dirty |= self.app.point(x, y, press, now);
    }
    fn wheel(&mut self, down: bool) { if self.page_input_blocked() { return } self.dirty |= self.app.wheel(down, Instant::now()) }
    fn keyboard(&self) -> bool { !self.page_input_blocked() && voice::keyboard() }
    fn foreground(&mut self, visible: bool) {
        if !visible { self.app.conceal_start(); self.dirty = true; }
        if self.visible != visible {
            crate::perf::visible(visible && !self.hidden);
            if visible { plx_os::tv::receiver::refresh() }
        }
        if self.visible && !visible {
            self.wake = Return::Away;
            self.pressed.clear();
            self.painted = false;
            self.app.forget();
            voice::stop();
            self.visible = false;
            self.availability();
        }
        self.visible = visible;
    }
    fn shutdown_app_audio(&mut self) { self.app.core.shutdown_theme(); }
    fn reader_stopped(&mut self, final_close: bool) { self.app.core.reader_stopped(final_close); }
    fn measuring(&self) -> bool { crate::perf::enabled() }
    fn launch_accepts_input(&self) -> bool {
        self.presented_page() && self.app.launch_ready()
            && (self.locked || (!self.dirty && self.ui.as_ref().is_some_and(|ui| !ui.partial())))
    }
    fn launch_usable(&self) -> bool { self.app.launch_usable() }
    fn launch_ready(&self) -> bool {
        self.front && self.launch_accepts_input() && self.ui.as_ref().is_some_and(|ui| {
            !self.app.home_visible() || ui.launch_ready()
        })
    }
    fn launch_presented(&mut self) {
        self.launching = true;
        say(&format!("launch submitted after {:.0} ms", self.began.elapsed().as_secs_f64() * 1e3));
    }
    fn launch_lock(&mut self) {
        if self.locked { return }
        self.locked = true;
        if let Some(ui) = &mut self.ui {
            ui.art.pause_jobs(true);
            // A Skip can reveal a page changed by this turn's messages
            // before a preparation draw had a chance to retire its old art.
            if self.dirty { self.app.prepare_art(ui); }
        }
    }
    fn launch_clear(&mut self) {
        self.launching = false;
        self.locked = false;
        self.dirty = true;
        if let Some(ui) = &mut self.ui { ui.art.pause_jobs(false); }
    }
    fn launch_paint(&mut self, hide_loading: bool) {
        // Keep expensive page rebuilds out of motion. Look through refreshes
        // before each reveal draw, including Clear. An entry change retires
        // the old drawing immediately. Apply the whole batch after unlock.
        if self.locked {
            self.deferred.extend(self.messages.try_iter());
            if self.deferred.iter().any(|m| matches!(m, Message::Start(_) | Message::Panel(_))) {
                return self.neutral()
            }
        }
        if self.blocked() { return self.neutral() }
        let locked = self.locked;
        let ui = self.ui.get_or_insert_with(|| {
            let ui = Ui::new();
            if locked { ui.art.pause_jobs(true); }
            ui
        });
        // Keep the last preparation paint's time and focus while warming
        // the complete path. A picture lookup here only samples the cache.
        ui.begin_launch_paint(hide_loading);
        self.app.draw(ui);
        ui.end_launch_paint();
        // Skip can reach Clear without an ordinary preparation draw.
        self.presented(self.app.launch_ready());
    }
    fn launch_marker(&mut self, phase: &'static str, frames: u32, stalls: u32, worst_ms: u32) {
        if phase == "cancel" { self.painted = false; self.dirty = true; }
        say(&format!("launch {phase} after {} ms frames={frames} stalls={stalls} gap={worst_ms}", self.began.elapsed().as_millis()));
    }
    fn suspended(&mut self, hidden: bool) {
        if hidden { self.app.conceal_start(); self.dirty = true; }
        if hidden && !self.hidden {
            if let Some(ui) = &mut self.ui { ui.art.leave_home(); }
        }
        self.hidden = hidden;
        crate::perf::visible(self.visible && !hidden);
    }
    fn player_displaced(&mut self, count: u32) { crate::perf::player_displaced(count) }
    fn player_interrupted(&mut self) { crate::perf::focus_replaced(true) }
    fn player_direction(&mut self, at: Instant) { crate::perf::input(at, true) }
    fn submitted_motion(&mut self, now: Instant, period: Option<std::time::Duration>,
                        hud: bool, focus: bool, picker: bool) {
        crate::perf::submitted(now, period, hud, focus, picker);
    }
    fn text(&mut self, text: Option<&str>) { if self.page_input_blocked() { return } self.dirty |= self.app.write(text, Instant::now()) }
    fn tick(&mut self, front: bool) -> bool {
        let now = Instant::now();
        if front != std::mem::replace(&mut self.front, front) {
            if !front {
                self.pressed.clear();
                if let Some(ui) = &mut self.ui { ui.art.leave_home(); }
            }
            self.dirty = true;
            if crate::perf::enabled() { crate::perf::visible(self.visible && !self.hidden) }
            match *self.asked.lock().unwrap() {
                Some(at) if !front => say(&format!("the player has the screen {:.1} ms after the key", at.elapsed().as_secs_f64() * 1e3)),
                _ => say(if front { "the pages have the screen" } else { "the player has the screen" }),
            }
        }
        if self.locked { return front }
        // Poll before draining. An acknowledged turn has already enqueued
        // all of its entry screens. A second absence drops the old receiver.
        if matches!(&self.wake, Return::Waiting(rx) if rx.try_recv().is_ok()) {
            self.wake = if matches!(self.availability, Some(Availability::Pages { .. })) { Return::Presenting } else { Return::Deferred };
            self.dirty = true;
        }
        self.rebuilt = false;
        for m in self.deferred.drain(..).chain(self.messages.try_iter()) {
            if matches!(m, Message::Start(_) | Message::Panel(_)) { self.painted = false; }
            self.rebuilt |= self.launching && matches!(m, Message::Page(..));
            self.app.take(m, now);
            self.dirty = true;
        }
        let language = crate::localize::active();
        if self.named != Some(language) {
            self.named = Some(language);
            plxnative_modules::host::say_control_words(control_words(language));
        }
        if !front { self.app.covered(); voice::stop(); voice::no_keyboard(); }
        self.availability();
        if front && !self.page_input_blocked() { self.dirty |= self.app.held(now) | self.app.hear(now) }
        // The clock on Home.
        let minute = unsafe { libc::time(std::ptr::null_mut()) } as i64 / 60;
        self.dirty |= minute != std::mem::replace(&mut self.minute, minute);
        let moving = front && (self.app.moving(now) || crate::draw::another_frame());
        front && (self.dirty || moving || self.ui.as_ref().is_none_or(|ui| ui.art.busy))
    }
    fn draw(&mut self) {
        if self.blocked() {
            self.neutral();
            self.dirty = false;
            return
        }
        let now = Instant::now();
        let ui = self.ui.get_or_insert_with(|| { say(&format!("first drawing after {:.0} ms", self.began.elapsed().as_secs_f64() * 1e3)); Ui::new() });
        self.app.prepare_art(ui);
        if self.launching {
            if self.rebuilt { ui.launch_rebuild(); return }
            if !self.app.launch_ready() { ui.warm_one(); return }
            if !self.dirty {
                ui.launch_upload(now);
                return
            }
            ui.art.begin_limited(now, 1);
        } else {
            ui.art.begin(now);
        }
        ui.now = now;
        ui.launch_frame(self.launching && self.app.home_visible());
        self.dirty = false;
        self.app.draw(ui);
        ui.end_launch_frame();
        if ui.partial() { self.dirty = true; return }
        if self.launching && self.app.home_visible() { ui.launch_ready(); }
        self.presented(true);
        if self.visible && self.front && self.app.mark_home(&mut self.home_drawn) {
            say(&format!("Home drawn after {:.0} ms", self.began.elapsed().as_secs_f64() * 1e3));
        }
    }
    fn still(&self) -> Option<(u32, f32, f32)> {
        if self.blocked() { return None }
        self.ui.as_ref()?.art.there(self.app.still()?, 1920, 1080, crate::pictures::Fit::Film)
    }
    fn player_offer(&mut self, order: &str, offer: Option<(&'static str, i64, i64)>, seconds: Option<u32>) -> bool {
        self.app.core.prompt.frame(order, offer, seconds)
    }
    fn recovery(&self) -> Option<&Recovery> { self.app.recovery.as_ref() }
    fn retry(&self, offer: &Recovery) {
        if offer.exhausted && self.app.recovery.as_ref() == Some(offer) {
            self.app.core.retry(offer);
        }
    }
    fn retry_hit(&self, x: f32, y: f32) -> bool {
        (832.0..1088.0).contains(&x) && (546.0..612.0).contains(&y)
    }
    fn draw_recovery(&self, offer: Option<&Recovery>) {
        use crate::draw::{centred, face, fill, rgb, white};
        let dark = rgb(20, 22, 26);
        if offer.is_some_and(|o| o.exhausted) {
            fill(716., 424., 488., 220., 24., dark);
            centred("Connection lost", 960., 466., face(34, 600), white(1.));
            fill(832., 546., 256., 66., 33., white(1.));
            centred("Try again", 960., 561., face(28, 600), dark);
        } else {
            fill(770., 492., 380., 96., 48., dark);
            centred("Reconnecting…", 960., 521., face(30, 600), white(1.));
        }
    }
    fn autoplay(&self, order: &str) -> Option<(bool, bool, u64)> { self.app.core.autoplay(order) }
    fn set_autoplay(&self, order: &str, enabled: bool, reply: crate::core::AutoplaySave) {
        self.app.core.set_autoplay(order, enabled, reply)
    }
    fn dismiss_next(&self, order: &str) { self.app.core.dismiss_next(order) }
    fn shelf_available(&self, order: &str) -> Option<plxnative_modules::host::ShelfKind> {
        self.app.core.shelf_available(order)
    }
    fn return_offer(&self, order: &str) -> Option<(u64, std::sync::Arc<str>)> {
        self.app.core.return_offer(order)
    }
    fn shelf(&self, request: plxnative_modules::host::ShelfRequest) -> bool {
        self.app.core.shelf(request)
    }
    fn grouped(&self, order: &str) -> bool { self.app.group.as_deref() == Some(order) }
    fn group_press(&self, order: &str, press: Command) { self.app.core.group_press(order, press) }
    fn passthrough(&self) -> Passthrough { core::passthrough() }
    fn settled(&self) -> bool { core::settled() }
}

/// Luge's code started, and its pages handed to the player. Call it before the player starts.
pub fn begin(store: Store) {
    let began = Instant::now();
    let (tx, messages) = channel();
    let (orders, commands) = channel();
    // Luge's code starts first and asks for Home while the window opens.
    crate::http::ready();
    let core = Core::start(store, tx, orders);
    core.begin();
    set_pages(Box::new(Inside { app: App::new(core), ui: None, messages, commands: Some(commands), dirty: true, minute: 0, front: true, visible: false, hidden: false, availability: None, wake: Return::Open, pressed: Vec::new(), painted: false,
        began, home_drawn: false, launching: false, locked: false, deferred: Vec::new(), rebuilt: false, asked: Arc::default(), named: None }));
}

#[cfg(feature = "sim")]
pub fn run(store: Store) -> ! {
    begin(store);
    let root = plxnative_modules::sim_runtime_dir();
    plx_base::paths::ensure_sim_runtime_dir(&root).expect("the runtime folder");
    plx_platform_desktop::reset_event_log(&plxnative_modules::sim_events_log(), "Luge trial: the pages and the player in one program.\n").expect("the log");
    let status = plx_platform_desktop::run(c"", 32400);
    plx_base::process::exit_now(status)
}

use plxnative_modules::host::Recovery;

// The core can retire a failed order while its successor is already visible.
// A delayed clear must never dismiss the successor's offer.
pub(crate) fn update_offer(current: &mut Option<Recovery>, message: &serde_json::Value) {
    let (Some(run), Some(order), Some(generation), Some(state)) = (
        message["n"].as_u64(), message["order"].as_str(),
        message["generation"].as_str(), message["state"].as_str(),
    ) else { return };
    let origin = message["origin"].as_str().unwrap_or(order);
    if origin.is_empty() || order.is_empty() || generation.is_empty() { return }
    match state {
        "clear" if current.as_ref().is_some_and(|r|
            r.run == run && r.origin == origin && r.order == order && r.generation == generation) => *current = None,
        "reconnecting" | "exhausted" => *current = Some(Recovery {
            run, origin: origin.into(), order: order.into(), generation: generation.into(), exhausted: state == "exhausted",
        }),
        _ => {}
    }
}

#[cfg(test)]
#[test]
fn retry_offer_clear_is_scoped_to_run_order_and_generation() {
    use serde_json::json;
    let mut offer = None;
    let mut event = json!({"n":1, "origin":"first", "order":"film", "generation":"new", "state":"exhausted"});
    update_offer(&mut offer, &event);
    event["state"] = "clear".into();
    for (field, stale) in [("n", json!(2)), ("origin", json!("other")), ("order", json!("old")), ("generation", json!("old"))] {
        let mut late = event.clone();
        late[field] = stale;
        update_offer(&mut offer, &late);
        assert!(offer.as_ref().unwrap().exhausted);
    }
    update_offer(&mut offer, &event);
    assert!(offer.is_none());
}

#[cfg(test)]
#[test]
fn launch_home_waits_for_title_art_preference() {
    let now = Instant::now();
    let mut inside = Inside {
        app: App::new(Core::fixture()), ui: None, messages: channel().1, commands: None,
        dirty: false, minute: 0, front: true, visible: false, hidden: false,
        availability: None, wake: Return::Open, pressed: Vec::new(), painted: false, began: now, home_drawn: false,
        launching: true, locked: false, deferred: Vec::new(), rebuilt: false, asked: Arc::default(), named: None,
    };
    inside.app.take(Message::Start(crate::start::Step { kind: crate::start::Kind::None, ..Default::default() }), now);
    let mut home = serde_json::json!({"rows":[{"title":"Continue", "wide":true, "cards":[{
        "id":"film", "open":["film","film"], "title":"Film", "meta":"", "progress":0, "watched":false
    }]}], "title_art_pending":true});
    for pending in [true, false] {
        home["title_art_pending"] = pending.into();
        inside.app.take(Message::read("rails", "home".into(), &home.to_string()).unwrap(), now);
        assert!(inside.app.home_visible());
        assert_eq!(inside.launch_usable(), !pending);
    }
}

#[cfg(test)]
pub(crate) mod opening;
