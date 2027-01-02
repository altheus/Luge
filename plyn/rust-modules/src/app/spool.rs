//! **A player for Spool's web app and nothing else.** [`decide`] is the one switch: launch
//! parameters `{"spool":{"v":1,"nonce":"…"}}` turn it on before anything of Plex starts.
//!
//! The web app sends [`Command`]s and gets [`Event`]s, both through a [`Peer`]. [`tick`] does both
//! once a frame. What the viewer does that only the web app can answer arrives through [`ask`].
use super::events::PointerEdge;
pub(super) mod launch;
mod recovery;
mod shelf;
pub(in crate::app) use shelf::{ShelfInput, ShelfView};
mod submission;
pub(super) use submission::{after_draw, begin_measurement, check_window, direction, received, submitted};
pub use recovery::Recovery;
use super::playback;
use super::App;
use plx_machine::machine::Edge;
use plx_media::player::{FailureKind, PlaybackState};
pub use plx_media::route::Passthrough;
use plx_media::route::{silo, SoundKeeper};
use plx_media::spool::Loading;
use plx_plex::plex::session::DolbyVisionMode;
use spool_handoff::server::Server;
use spool_handoff::{Command, Event, Failure, LaunchInner, LinkReason, Marker, Order, Peer, State, Took, Want, VERSION};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const TELL_EVERY_MS: u32 = 5_000;
/// The first order, and the next one after an episode.
const ORDER_MS: u32 = 30_000;
/// After a film with nothing behind it.
const LAST_ORDER_MS: u32 = 3_000;
/// An unanswered wish can be made again after this.
const WISH_MS: u32 = 15_000;
/// Without a new link by then, the film fails.
const LINK_MS: u32 = 60_000;
/// Long enough to read a sentence.
const READ_MS: u32 = 7_000;
const FINISH: Duration = Duration::from_secs(2);
/// [`FINISH`] and the server's own end, with room.
const LEAVE_MS: u32 = 4_000;
/// Spool was seen in front half a second after it asked. The background ends the wait sooner.
const STAY_MS: u32 = 2_500;
/// When the system closes the app, it doesn't wait for long.
const QUIT_FINISH: Duration = Duration::from_millis(400);

/// The app's own pages in the same program, in front whenever no film is: they order films through
/// [`Pages::peer`] as the web app does from outside, and draw in the player's window with `plx_gfx`.
pub trait Pages: Send {
    fn peer(&mut self) -> Box<dyn Peer>;
    /// One receipt for each Stop consumed from the embedded peer, in order.
    /// Final close covers any undelivered commands once the reader is gone.
    fn reader_stopped(&mut self, _final_close: bool) {}
    /// The app-owned SDL teardown waits for the page audio worker before quitting SDL.
    fn shutdown_app_audio(&mut self) {}
    /// A key while they are in front: pressed, repeated because it is held, or released. A release
    /// comes only for a press they were given, and not at all when a film took the screen between the two.
    fn key(&mut self, key: plx_ui::consts::Key, edge: Edge);
    /// The pointer is here now, or was pressed or released here, while they are in front.
    fn point(&mut self, x: f32, y: f32, edge: PointerEdge);
    fn wheel(&mut self, down: bool);
    /// They want the television's own keyboard on the screen.
    fn keyboard(&self) -> bool {
        false
    }
    /// It wrote this. `None`: it takes back one character.
    fn text(&mut self, _text: Option<&str>) {}
    /// Whether this app may present anything, including a film.
    fn foreground(&mut self, _visible: bool) {}
    /// Local measurement only. Hosts opt in explicitly.
    fn measuring(&self) -> bool { false }
    /// After a real window swap returns. The panel's presentation time is unknown.
    fn submitted(&mut self, _now: std::time::Instant, _interval: Option<Duration>, _hud_active: bool) {}
    /// Keep a focused control's progress separate from longer-lived decoration.
    /// Hosts implementing just the original callback still receive submissions.
    fn submitted_motion(&mut self, now: std::time::Instant, interval: Option<Duration>,
                        active: bool, _focus: bool, _picker: bool) {
        self.submitted(now, interval, active)
    }
    /// Discard any partial frame on loss or restoration of visibility.
    fn suspended(&mut self, _hidden: bool) {}
    /// The previously drawn player focus was covered or displaced.
    fn player_interrupted(&mut self) {}
    /// Committed directional moves that were replaced before submission.
    fn player_displaced(&mut self, _count: u32) {}
    /// Receipt time of a player direction confirmed to change visible HUD focus.
    /// Delivered immediately before the corresponding submitted callback.
    fn player_direction(&mut self, _received: std::time::Instant) {}
    /// Return the host's raw offer. Only the player knows if its corresponding
    /// order has arrived yet. None clears an acknowledged recovery.
    fn recovery(&self) -> Option<&Recovery> { None }
    fn retry(&self, _offer: &Recovery) {}
    /// A pending handoff has no actionable offer yet.
    fn draw_recovery(&self, _offer: Option<&Recovery>) {}
    fn retry_hit(&self, _x: f32, _y: f32) -> bool { false }
    /// Saved preference and effective continuation after playback holds.
    fn autoplay(&self, _order: &str) -> Option<(bool, bool, u64)> { None }
    fn set_autoplay(&self, _order: &str, _enabled: bool, _reply: std::sync::Weak<AutoplayReply>) {}
    fn dismiss_next(&self, _order: &str) {}
    /// Only embedded owners that can confirm this exact order may expose the picker.
    fn shelf_available(&self, _order: &str) -> Option<crate::host::ShelfKind> { None }
    /// A filtered name and an opaque key bound to this exact destination.
    fn return_offer(&self, _order: &str) -> Option<(u64, std::sync::Arc<str>)> { None }
    /// Optional embedded shelf. False means the request was not accepted.
    fn shelf(&self, _request: crate::host::ShelfRequest) -> bool { false }
    /// Whether this order is controlled by a room.
    fn grouped(&self, _order: &str) -> bool { false }
    fn group_press(&self, _order: &str, _press: Command) {}
    /// Once a frame. True: they want to be drawn. `front`: they are the ones on the screen.
    fn tick(&mut self, front: bool) -> bool;
    fn draw(&mut self);
    /// The local loading view has no target. Do not pass an unseen press
    /// through to a later page, even if the animation was never created.
    fn page_input_blocked(&self) -> bool { false }
    /// After drawing, is the host ready to replace the launch artwork?
    fn launch_accepts_input(&self) -> bool { true }
    fn launch_usable(&self) -> bool { self.launch_accepts_input() }
    fn launch_ready(&self) -> bool { true }
    /// The first launch frame has been submitted to the window.
    fn launch_presented(&mut self) {}
    /// Full paint under the held word or during the fade.
    fn launch_paint(&mut self, _hide_loading: bool) { self.draw(); }
    /// Stop consuming page messages and starting picture work.
    fn launch_lock(&mut self) {}
    fn launch_clear(&mut self) {}
    /// Only phase timing and aggregate frame counts. No viewer data.
    fn launch_marker(&mut self, _phase: &'static str, _frames: u32, _stalls: u32, _worst_ms: u32) {}
    /// The picture behind the page on the screen, for the start screen to begin with. It keeps it until it is drawn again.
    fn still(&self) -> Option<plx_media::spool::Still>;
    /// The button the player shows, with its segment boundaries and any countdown
    /// in seconds. Return true once to press it. Nothing queued survives a change.
    fn player_offer(&mut self, _order: &str, _offer: Option<(&'static str, i64, i64)>, _seconds: Option<u32>) -> bool { false }
    /// The viewer's setting for DTS and TrueHD.
    fn passthrough(&self) -> Passthrough {
        Passthrough::Auto
    }
    /// Everything they still had to tell the server is told, or can't be.
    fn settled(&self) -> bool;
}

static PAGES: Mutex<Option<Box<dyn Pages>>> = Mutex::new(None);

/// Before the start: this process is the whole app, and nobody launches it for one film.
pub fn set_pages(pages: Box<dyn Pages>) {
    *PAGES.lock().unwrap_or_else(|e| e.into_inner()) = Some(pages);
}

/// Keep page motion separate from the player's Back and drag state.
#[derive(Default)]
struct PagePointer {
    visible: Option<(f32, f32)>,
    anchor: Option<(f32, f32)>,
    last_back: Option<u32>,
    dismissing: bool,
}

impl PagePointer {
    fn hide(&mut self) {
        if let Some(position) = self.visible.take() { self.anchor = Some(position); }
    }
}

pub(super) fn page_pointer_hidden(app: &mut App) {
    if let Some(spool) = app.spool.as_mut().filter(|s| s.pages_in_front()) {
        spool.pointer.hide();
    }
}

pub(super) fn window_visibility(app: &mut App) {
    if let Some(spool) = app.spool.as_mut() {
        let visible = app.window_activity.allow_present(true);
        if !visible && spool.pages_in_front() { spool.launch_input.retire_keys(); }
        if let Some(pages) = &mut spool.pages { pages.foreground(visible); }
    }
}

/// Return the normalized edge only when the player owns it. Page releases
/// still get physical cleanup in ingest, without reaching a hidden player.
pub(super) fn route_key(app: &mut App, sym: u32, wcode: u32, state: u32) -> Option<Edge> {
    let spool = app.spool.as_mut()?;
    use plx_ui::consts::Key;
    let key = plx_ui::consts::classify(sym, wcode);
    use launch::Owner;
    let owner = if spool.page_input_blocked() {
        Owner::Retired
    } else if spool.pages_in_front() {
        Owner::Pages
    } else if (spool.recovery.covers() && matches!(key, Key::Back | Key::Stop | Key::Up | Key::Down | Key::Left { .. } | Key::Right { .. }))
        || (key == Key::Ok && (spool.recovery.current.is_some() || spool.recovery.covers())) {
        Owner::Recovery
    } else { Owner::Player };
    let Some(mut edge) = spool.launch_input.return_key(key, state, owner) else {
        if owner == Owner::Retired && state & 0xff == 1 && key != Key::PointerHidden {
            if let Some(launch) = spool.launch.as_mut() { launch.skip(); }
            damage(app);
        }
        return None;
    };
    if owner == Owner::Player { return Some(edge) }
    if owner == Owner::Recovery {
        if edge == Edge::Down {
            match key {
                Key::Back | Key::Stop => { ask(Ask::Leave); }
                Key::Ok => spool.retry_recovery(),
                _ => {}
            }
        }
        return None;
    }
    if key == Key::Back {
        // LG starts repeating after about 500 ms, then every 50 ms (appkit/held_key).
        // Allow the same 700 ms restart gap as the player, renewed by each repeat.
        let now = super::clock::now();
        let pointer = &mut spool.pointer;
        let expired = pointer.last_back.is_some_and(|last|
            now.wrapping_sub(last) > plx_appkit::player_hud::SCRUB_REPEAT_RESTART_MS);
        pointer.last_back = (state & 0xff == 1).then_some(now);
        if expired && edge == Edge::Repeat { edge = Edge::Down; }
        if pointer.dismissing {
            if state & 0x1ff == 0x101 && !expired { return None }
            pointer.dismissing = false;
            if state & 0xff != 1 { return None }
        }
    }
    let arrow = matches!(key, Key::Up | Key::Down | Key::Left { alt: false } | Key::Right { alt: false });
    let dismiss = key == Key::Back && edge == Edge::Down && spool.pointer.visible.is_some();
    if (arrow && edge != Edge::Up) || dismiss {
        if spool.pointer.visible.is_some() || !app.ptr.cur_hidden {
            app.platform.shell.hide_pointer();
        }
        app.ptr.enter_dpad();
        spool.pointer.hide();
        if dismiss && !spool.pages.as_ref().is_some_and(|p| p.keyboard()) {
            spool.pointer.dismissing = true;
            return None;
        }
    }
    if sym == plx_ui::consts::SDLK_BACKSPACE {
        if let Some(pages) = spool.pages.as_mut().filter(|_| edge != Edge::Up) { pages.text(None) }
        return None;
    }
    match key {
        plx_ui::consts::Key::Exit if edge != Edge::Up => return (!ask(Ask::Exit)).then_some(edge),
        plx_ui::consts::Key::Exit => {}
        key => if let Some(pages) = &mut spool.pages { pages.key(key, edge) },
    }
    None
}

#[cfg(all(test, feature = "sim", feature = "play-feed"))]
fn page_key(app: &mut App, sym: u32, wcode: u32, state: u32) -> bool {
    route_key(app, sym, wcode, state).is_none()
}

/// The pointer is the pages'. They say themselves when they have to be drawn again.
pub(super) fn page_point(app: &mut App, x: f32, y: f32, edge: PointerEdge) -> bool {
    if let Some(spool) = app.spool.as_mut() {
        if spool.launch_input.pointer(edge, spool.page_input_blocked()) {
            if edge == PointerEdge::Down {
                if let Some(launch) = spool.launch.as_mut() { launch.skip(); }
            }
            damage(app);
            return true;
        }
    }
    if let Some(spool) = app.spool.as_mut().filter(|s| s.recovery.current.is_some() || s.recovery.covers()) {
        app.ptr.note_cursor_motion(app.platform.shell);
        if edge != PointerEdge::Move {
            let hit = spool.pages.as_ref().is_some_and(|p| p.retry_hit(x, y));
            if spool.recovery.pointer(hit, edge == PointerEdge::Down) { spool.retry_recovery(); }
        }
        return true;
    }
    let Some(spool) = app.spool.as_mut().filter(|s| s.pages_in_front()) else { return false };
    let Some(pages) = spool.pages.as_mut() else { return false };
    if edge == PointerEdge::Move && spool.pointer.anchor.is_some_and(|(ax, ay)| {
        (x - ax).abs() + (y - ay).abs() <= 4.0
    }) { return true }
    if edge != PointerEdge::Up {
        spool.pointer.visible = Some((x, y));
        spool.pointer.anchor = None;
        app.ptr.note_cursor_motion(app.platform.shell);
    }
    app.last_input = super::clock::now();
    app.ptr.last_motion = app.last_input;
    pages.point(x, y, edge);
    true
}

pub(super) fn page_wheel(app: &mut App, dy: i32) -> bool {
    if let Some(launch) = app.spool.as_mut().and_then(|s| s.launch.as_mut()) { launch.skip(); }
    if app.spool.as_ref().is_some_and(|s| s.page_input_blocked() || s.recovery.covers()) { return true }
    let Some(pages) = app.spool.as_mut().filter(|spool| spool.pages_in_front()).and_then(|spool| spool.pages.as_mut()) else { return false };
    app.last_input = super::clock::now();
    // One turn of the wheel is many of these.
    if dy != 0 && app.last_input.wrapping_sub(app.ptr.last_wheel) > 120 {
        app.ptr.last_wheel = app.last_input;
        pages.wheel(dy < 0);
    }
    true
}

/// The television's keyboard wrote something, and the pages have the screen.
pub(super) fn page_text(app: &mut App, text: &str) -> bool {
    if app.spool.as_ref().is_some_and(|s| s.page_input_blocked()) { return true }
    let Some(pages) = app.spool.as_mut().filter(|spool| spool.pages_in_front()).and_then(|spool| spool.pages.as_mut()) else { return false };
    app.last_input = super::clock::now();
    pages.text(Some(text));
    true
}

/// Draws the pages, when they have the screen.
pub(super) fn draw_pages(spool: &mut Option<Spool>) -> bool {
    let Some(spool) = spool.as_mut().filter(|s| s.pages_in_front()) else { return false };
    let Some(pages) = spool.pages.as_mut() else { return false };
    if let Some(launch) = spool.launch.as_mut() {
        use launch::Paint;
        match launch.begin_frame(pages.as_mut()) {
            Paint::Prepare => {
                pages.draw();
                launch.prepared(pages.as_ref());
            }
            Paint::Rehearse => pages.launch_paint(false),
            Paint::Covered => pages.launch_lock(),
            Paint::Fade { hide_loading } => {
                pages.launch_lock();
                pages.launch_paint(hide_loading);
            }
            Paint::Clear => {
                pages.launch_paint(false);
                spool.launch_input.before_page = !spool.boot_events.is_empty() || !pages.launch_accepts_input();
                let launch = spool.launch.take().unwrap();
                spool.end_launch(&launch, "reveal");
                return true;
            }
        }
    } else {
        pages.draw();
        if spool.launch_input.before_page && spool.boot_events.is_empty() && pages.launch_accepts_input() {
            spool.launch_input.before_page = false;
        }
    }
    true
}

/// A local press while an embedded player belongs to a shared session.
/// Keep the mounted order with the press through a change of film. Commands
/// coming back from the host use obey(), never this input path.
#[derive(Default)]
pub(super) struct Group {
    order: Option<String>,
    presses: Vec<super::watch_party::Press>,
}

impl Group {
    pub(super) fn route(&mut self, press: super::watch_party::Press) -> bool {
        if self.order.is_none() || matches!(press, super::watch_party::Press::Rate { .. }) { return false }
        self.presses.push(press);
        true
    }

    fn frame(&mut self, pages: &dyn Pages, playing: Option<&str>) {
        use super::watch_party::Press;
        if let Some(order) = &self.order {
            for press in self.presses.drain(..) {
                let command = match press {
                    Press::Pause => Command::Pause,
                    Press::Play => Command::Resume,
                    Press::Seek { position_ns } => Command::Seek { to_ms: position_ns.max(0) as u64 / 1_000_000 },
                    Press::Rate { .. } => continue,
                };
                pages.group_press(order, command);
            }
        }
        let current = playing.filter(|order| pages.grouped(order));
        if current != self.order.as_deref() { self.order = current.map(str::to_owned) }
    }
}

// Only this mounted attempt owns the completion. Dropping it revokes late saves.
type AutoplayReply = std::sync::OnceLock<Option<&'static str>>;

/// What the viewer did, or the film, that isn't the player's to answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Ask {
    DismissNext { attempt: plx_media::route::RouteStartAttempt },
    SetAutoplay { attempt: plx_media::route::RouteStartAttempt, enabled: bool },
    SetSleep { playback: u32, choice: plx_media::spool::SleepChoice },
    Leave,
    /// The remote's EXIT key.
    Exit,
    Ended,
    /// The player's own countdown to the next episode ran out.
    CountedDown,
    ConfirmNext { attempt: plx_media::route::RouteStartAttempt },
    Next,
    Previous,
    /// Go on with the film in Spool's own player.
    WebPlayer,
}

static ASKED: Mutex<Vec<Ask>> = Mutex::new(Vec::new());

#[cfg(all(test, feature = "sim", feature = "play-feed", feature = "spool-only"))]
pub(super) fn take_test_leave() {
    assert_eq!(ASKED.lock().unwrap().pop(), Some(Ask::Leave));
}

/// True when Spool answers this, and the caller has nothing left to do.
pub(crate) fn ask(what: Ask) -> bool {
    if !plx_media::spool::on() {
        return false;
    }
    ASKED.lock().unwrap_or_else(|e| e.into_inner()).push(what);
    true
}

fn due(now: u32, at: u32) -> bool {
    now.wrapping_sub(at) as i32 >= 0
}

// The shared settings still belong to the previous film until start calls follow.
fn order_dolby_vision_mode(order: &Order) -> DolbyVisionMode {
    match order.settings.as_ref().map(|settings| settings.dolby_vision) {
        Some(true) => DolbyVisionMode::Auto,
        Some(false) => DolbyVisionMode::Off,
        None => plx_media::route::dolby_vision_mode(),
    }
}

fn state_of(state: PlaybackState, held: bool) -> Option<State> {
    match state {
        PlaybackState::Idle | PlaybackState::Error => None,
        _ if held => Some(State::Paused),
        PlaybackState::Playing => Some(State::Playing),
        PlaybackState::Paused => Some(State::Paused),
        PlaybackState::Resolving | PlaybackState::Connecting | PlaybackState::Buffering | PlaybackState::Seeking => Some(State::Buffering),
    }
}

fn why(kind: FailureKind) -> Failure {
    match kind {
        FailureKind::MediaSource | FailureKind::NoVideoTrack => Failure::Media,
        FailureKind::PlaybackInterrupted => Failure::Network,
        FailureKind::TvPipeline | FailureKind::LoadTimeout | FailureKind::ReleaseTimeout
        | FailureKind::JailMissingRtkmem | FailureKind::PlaybackPolicy => Failure::Decoder,
        _ => Failure::Player,
    }
}

/// A precise demux fault takes precedence over the player's generic
/// interruption. Keep network recovery for actual connection failures.
fn demux_failure(exit: Option<u8>, surround: bool) -> Option<(Failure, &'static str)> {
    use plx_telemetry::telemetry::classes::DemuxExitClass;
    if exit == Some(DemuxExitClass::NoAudioAu.latch()) && surround {
        // This mix already used the encoder. Re-enter directly in stereo.
        Some((Failure::Surround, "Dolby Digital encoding unavailable."))
    } else if exit == Some(DemuxExitClass::SeekUnavailable.latch()) {
        Some((Failure::Position, "Couldn’t find that position in this file."))
    } else if exit == Some(DemuxExitClass::NoFraming.latch()) {
        Some((Failure::Media, "This video stream can’t be read."))
    } else { None }
}

// Audio, primary subtitle and the session-only secondary. A change to
// either subtitle must produce a complete, order-scoped acknowledgement.
type Tracks = (Option<String>, Option<String>, Option<String>);

/// The player in one frame.
#[derive(Clone, Debug, Default)]
struct Seen {
    /// `None` while the player doesn't know.
    at_ms: Option<u64>,
    // A terminal decoder clock can reset to zero. Only a viewer seek owns a new position.
    unconfirmed_seek: bool,
    picture: bool,
    /// `None` when nothing plays.
    state: Option<State>,
    tracks: Tracks,
    audio_pending: bool,
    restoring: bool,
    failure: Option<(Failure, String)>,
    /// The film's, or that of a subtitle.
    link_refused: bool,
    node_lost: bool,
    reopen: bool,
}

fn intro_origin(marker: Marker, before: u32, after: u32) -> Option<i64> {
    if !marker.auto_skip || marker.kind != spool_handoff::MarkerKind::Intro || before == after { return None }
    i64::try_from(marker.start_ms).ok()?.checked_mul(1_000_000)
}

/// The parts to skip without asking, each once.
#[derive(Default)]
struct Skips {
    /// By their place in the order: skipped, or the viewer went there on purpose.
    done: Vec<usize>,
    /// Where the film last played. A seek is only measured against that.
    at_ms: u64,
}

impl Skips {
    /// The part to skip now, by its place in `parts`.
    fn frame(&mut self, parts: &[Marker], at_ms: u64, playing: bool) -> Option<usize> {
        let back = at_ms < self.at_ms;
        if playing {
            self.at_ms = at_ms;
        }
        let here = parts.iter().enumerate()
            .find(|(i, m)| m.auto_skip && (m.start_ms..m.end_ms).contains(&at_ms) && !self.done.contains(i))?.0;
        // A part is entered backwards by a seek, and that is the viewer's own.
        if back || playing {
            self.done.push(here);
        }
        (playing && !back).then_some(here)
    }
}

/// Subtitles for a moment after a short skip back with subtitles off: the web player's rules
/// (`skipBackSubtitles.ts`).
#[derive(Default)]
struct Replay {
    /// Where the film last played or stood. A seek is measured against that.
    at_ms: Option<u64>,
    /// The furthest place the viewer skipped back from, while the words show.
    until: Option<u64>,
    /// What was shown before, as the web app knows it, and the one shown now.
    shows: Option<(Option<String>, String)>,
}

/// All skips of one moment together.
const REPLAY_MS: u64 = 30_500;
/// The shortest skip has five seconds. Less is a picture that begins before the place asked for.
const REPLAY_LEAST_MS: u64 = 3_000;
/// For the line on the screen at the end.
const REPLAY_REST_MS: u64 = 2_000;

impl Replay {
    /// Whether the words show now.
    fn frame(&mut self, at_ms: u64, steady: bool) -> bool {
        let from = *self.at_ms.get_or_insert(at_ms);
        if at_ms + REPLAY_LEAST_MS <= from {
            let until = self.until.unwrap_or(from).max(from);
            self.until = Some(until).filter(|until| until - at_ms <= REPLAY_MS);
        } else if at_ms >= from + REPLAY_LEAST_MS || self.until.is_some_and(|until| steady && at_ms >= until + REPLAY_REST_MS) {
            self.until = None;
        }
        if steady {
            self.at_ms = Some(at_ms);
        }
        self.until.is_some()
    }
}

/// Turns frames into events, for one order.
#[derive(Default)]
struct Report {
    dismissed_next: bool,
    saving: Option<(plx_media::route::RouteStartAttempt, Arc<AutoplayReply>)>,
    id: String,
    at_ms: u64,
    started: bool,
    failed: bool,
    /// The last `Progress`: when, where and what.
    told: Option<(u32, u64, State)>,
    /// What the web app believes plays. `None`: it is told in any case.
    tracks: Option<Tracks>,
    /// A planner-selected sibling is not a request to change the viewer's saved mix.
    automatic_audio: Option<String>,
    opening_mix: Option<String>,
    /// A new link was asked for then.
    link: Option<u32>,
    /// The last one asked for, whether nobody pressed for it, and when.
    wish: Option<(Want, bool, u32)>,
    /// When the order came, and how long each step after it took.
    came: u32,
    took: Took,
}

impl Report {
    fn planned_audio(&mut self, actual: Option<String>, embedded: bool) {
        // Standalone clients use Tracks to observe the *actual* stream, including
        // substitutions. In Luge's own pages an audio change also saves a preference.
        if !embedded { return }
        if let (Some((wanted, _, _)), Some(actual)) = (&mut self.tracks, actual) {
            self.opening_mix = Some(actual.clone());
            if wanted.as_ref() != Some(&actual) {
                *wanted = Some(actual.clone());
                self.automatic_audio = Some(actual);
            }
        }
    }

    fn new(order: &Order) -> Report {
        let (audio, primary) = silo::ordered_tracks(order);
        Report { id: order.id.clone(), at_ms: order.start_ms,
            tracks: Some((audio, primary, order.secondary_subtitle.clone())), ..Report::default() }
    }

    /// Where the start is by now, and notes when it got there.
    fn loading(&mut self, now: u32, state: PlaybackState, fill: u16) -> Loading {
        // At least 1: 0 is for a step nobody saw.
        let since = now.wrapping_sub(self.came).max(1);
        let note = |at: &mut u32| if *at == 0 { *at = since };
        if matches!(state, PlaybackState::Resolving | PlaybackState::Connecting) && fill == 0 {
            return Loading::Opening;
        }
        note(&mut self.took.open_ms);
        if fill >= 1000 {
            note(&mut self.took.filled_ms);
        }
        Loading::Filling(fill)
    }

    fn progress(&mut self, now: u32, state: State) -> Event {
        self.told = Some((now, self.at_ms, state));
        Event::Progress { order_id: self.id.clone(), at_ms: self.at_ms, state }
    }

    fn fail(&mut self, why: Failure, message: String, renewal_rejected: bool, attempted_audio: Option<String>, retry_at_ms: Option<u64>) -> Option<Event> {
        if std::mem::replace(&mut self.failed, true) {
            return None;
        }
        Some(Event::Failed { order_id: self.id.clone(), at_ms: self.at_ms, why, message, renewal_rejected, attempted_audio, retry_at_ms })
    }

    /// `None` while the same wish still waits for its answer. The viewer's own doesn't wait for one
    /// that nobody pressed for (`auto`).
    fn want(&mut self, now: u32, what: Want, auto: bool) -> Option<Event> {
        if self.wish.is_some_and(|(w, by_itself, at)| w == what && (auto || !by_itself) && !due(now, at.wrapping_add(WISH_MS))) {
            return None;
        }
        self.wish = Some((what, auto, now));
        Some(Event::Wanted { order_id: self.id.clone(), at_ms: self.at_ms, what, auto, reason: None })
    }

    // The host can already know the opening pair from its own order.
    // Later choices must pass the same Tracks gate as normal reporting.
    fn confirmed_pair<'a>(&self, seen: &'a Seen) -> Option<(&'a str, &'a str)> {
        if !self.started || self.failed || seen.restoring || !matches!(seen.state, Some(State::Playing | State::Paused))
            || self.tracks.as_ref() != Some(&seen.tracks)
        { return None }
        Some((seen.tracks.1.as_deref()?, seen.tracks.2.as_deref()?))
    }

    fn frame(&mut self, now: u32, seen: &Seen) -> Vec<Event> {
        let mut out = Vec::new();
        if self.failed {
            return out;
        }
        // An unavailable seek never confirms a new clock. Report the last
        // picture and leave without invoking a connection renewal.
        if let Some((Failure::Position, message)) = &seen.failure {
            out.extend(self.fail(Failure::Position, message.clone(), false, None, None));
            return out;
        }
        // A failed range can be retried at the viewer's chosen position.
        // No picture landed there, so Progress and Closing keep the last one shown.
        let retry_at_ms = seen.at_ms.filter(|_| self.started && seen.unconfirmed_seek);
        // The accepted replacement could not be spliced into this reader.
        // Reopen at the pending seek, or the last picture if there was no seek.
        if seen.reopen {
            out.extend(self.fail(Failure::Network, "The film needs to reopen on the new connection.".into(), true, None, retry_at_ms));
            return out;
        }
        if let Some((why, message)) = &seen.failure {
            let attempted = if matches!(why, Failure::Passthrough | Failure::Surround) { seen.tracks.0.clone() } else { None };
            out.extend(self.fail(*why, message.clone(), false, attempted, retry_at_ms.filter(|_| *why == Failure::Network)));
            return out;
        }
        // Before the first picture the place is the one the order asked for.
        // The Feed readout deliberately carries intent while landing. Use
        // it for an explicit link retry above, but never for periodic
        // progress, a Position failure or Back before a picture confirms it.
        if let Some(at) = seen.at_ms.filter(|_| !seen.unconfirmed_seek && (self.started || seen.picture)) {
            self.at_ms = at;
        }
        if (seen.link_refused || seen.node_lost) && self.link.is_none() {
            self.link = Some(now);
            out.push(Event::Wanted {
                order_id: self.id.clone(), at_ms: self.at_ms, what: Want::NewLink, auto: false,
                reason: seen.node_lost.then_some(LinkReason::NodeLost),
            });
        }
        if seen.picture && !self.started {
            self.started = true;
            let picture_ms = now.wrapping_sub(self.came).max(1);
            // Steps that fell between two frames were done by now.
            for at in [&mut self.took.open_ms, &mut self.took.filled_ms] {
                if *at == 0 { *at = picture_ms };
            }
            self.took.picture_ms = picture_ms;
            out.push(Event::Started { order_id: self.id.clone(), at_ms: self.at_ms, took: self.took });
        }
        let Some(state) = seen.state else { return out };
        let tell = match self.told {
            None => true,
            // A seek while paused changes the place and not the state.
            Some((_, at, State::Paused)) if state == State::Paused => self.at_ms.abs_diff(at) >= 1_000,
            Some((when, _, before)) => before != state || state == State::Playing && due(now, when.wrapping_add(TELL_EVERY_MS)),
        };
        if tell {
            out.push(self.progress(now, state));
        }
        // A paused or outgoing frame can coexist with a queued audio reload.
        // Do not turn the intended track into an acknowledgement until the
        // current load presents a frame. A failed load never gets that far.
        if !self.started || seen.restoring || seen.audio_pending || state == State::Buffering {
            return out
        }
        if let Some(audio) = self.opening_mix.take().filter(|a| seen.tracks.0.as_ref() == Some(a)) {
            out.push(Event::AudioObserved { order_id:self.id.clone(), audio });
        }
        if self.tracks.as_ref() != Some(&seen.tracks) {
            self.tracks = Some(seen.tracks.clone());
            let (mut audio, subtitle, secondary_subtitle) = seen.tracks.clone();
            if self.automatic_audio == audio {
                audio = None;
            } else if audio.is_some() {
                self.automatic_audio = None;
            }
            out.push(Event::Tracks { order_id: self.id.clone(), audio, subtitle, secondary_subtitle });
        }
        out
    }
}

enum Phase {
    /// No film. The player closes then unless an order comes.
    Waiting { until: u32 },
    /// A film, or the reason why there is none, until the viewer leaves.
    Playing,
    /// The app's own pages are in front, until they order a film.
    Pages,
    /// A last sentence is on the screen.
    Parting { until: u32 },
    /// `stay`: how long the window still stands, so that Spool comes in front of it. With no app in front for
    /// a moment, the television, or a launcher in its place, opens its home over Spool.
    Leaving { until: u32, stay: u32, told: Arc<AtomicBool> },
}

/// A sentence in place of the film, and whether the player closes after it.
struct Sentence {
    text: String,
    last: bool,
}

pub(crate) struct Spool {
    pub(super) return_title: super::return_title::ReturnTitle,
    shelf: std::rc::Rc<std::cell::RefCell<shelf::Slot>>,
    launch: Option<launch::Launch>,
    pub(super) boot_events: Vec<[u8; 128]>,
    launch_input: launch::Input,
    /// `None`: nobody to talk to.
    peer: Option<Box<dyn Peer>>,
    server: Option<Server>,
    pages: Option<Box<dyn Pages>>,
    measurement: submission::Measurement,
    pointer: PagePointer,
    recovery: recovery::Overlay,
    /// Came, and the film before it is still on its way out.
    coming: Option<Box<Order>>,
    retiring: plx_media::spool::Retirement,
    sound: SoundKeeper,
    /// The viewer knows that this film's sound isn't sent as they want.
    sound_told: bool,
    sound_track: Option<i64>,
    /// When the last order came.
    came: u32,
    order: Option<Box<Order>>,
    /// Commands for a film without a picture yet.
    later: Vec<Command>,
    report: Report,
    skips: Skips,
    replay: Replay,
    sentence: Option<Sentence>,
    phase: Phase,
}

/// The launch parameters, when they are Spool's. `Err`: they are, and make no sense.
fn read_launch(raw: &str) -> Option<Result<LaunchInner, ()>> {
    let v: serde_json::Value = serde_json::from_str(raw).ok()?;
    let spool = v.get("parameters").unwrap_or(&v).get("spool")?;
    Some(serde_json::from_value(spool.clone()).map_err(|_| ()))
}

/// How Spool started this process.
pub(super) enum Start {
    Pages(Box<dyn Pages>),
    Web(Result<LaunchInner, ()>),
    /// By hand, or by the television itself. Only a build that is nothing else gets here.
    Alone,
    #[cfg(feature = "devtriggers")]
    File(String),
}

/// **The switch.** Called before anything that could ask Plex for something, and before the log's
/// first line. `None`: an ordinary start. A dev build also takes the parameters, or commands to
/// obey, from the trigger file `plxnative-spool`.
pub(super) fn decide() -> Option<Start> {
    let mut found = PAGES.lock().unwrap_or_else(|e| e.into_inner()).take().map(Start::Pages);
    for raw in plx_os::tv::launch::take_all() {
        match read_launch(&raw) {
            Some(launch) => found = Some(Start::Web(launch)),
            None => plx_os::tv::launch::offer(&raw),
        }
    }
    #[cfg(feature = "devtriggers")]
    if found.is_none() {
        found = plx_base::devtrig::read("spool").map(|raw| read_launch(&raw).map_or(Start::File(raw), Start::Web));
    }
    if plx_base::flavor::SPOOL_ONLY && found.is_none() {
        found = Some(Start::Alone);
    }
    if found.is_some() {
        plx_media::spool::turn_on();
    }
    found
}

impl Start {
    /// Opens the way to the web app. Without one the screen says why, and the player closes.
    pub(super) fn begin(self) -> Spool {
        let mut spool = Spool {
            return_title: Default::default(),
            shelf: Default::default(),
            launch: None,
            boot_events: Vec::new(),
            launch_input: launch::Input::default(),
            peer: None,
            server: None,
            pages: None,
            measurement: submission::Measurement::default(),
            pointer: PagePointer::default(),
            recovery: recovery::Overlay::default(),
            coming: None,
            retiring: plx_media::spool::Retirement::default(),
            sound: SoundKeeper::default(),
            sound_told: false,
            sound_track: None,
            came: 0,
            order: None,
            later: Vec::new(),
            report: Report::default(),
            skips: Skips::default(),
            replay: Replay::default(),
            sentence: None,
            phase: Phase::Waiting { until: super::clock::now().wrapping_add(ORDER_MS) },
        };
        let refusal = match self {
            Start::Pages(mut pages) => {
                spool.launch_input = launch::Input::embedded();
                spool.peer = Some(pages.peer());
                spool.pages = Some(pages);
                spool.phase = Phase::Pages;
                None
            }
            #[cfg(feature = "devtriggers")]
            Start::File(raw) => match file_peer::FilePeer::new(&raw) {
                Some(peer) => {
                    spool.peer = Some(Box::new(peer));
                    None
                }
                None => Some("The test order can't be read."),
            },
            Start::Web(Ok(launch)) if launch.v == VERSION => match Server::start_on(spool_handoff::PORT, launch.nonce, env!("PLX_VERSION"), Some(Box::new(|text: &str| super::log(text)))) {
                Ok(server) => {
                    spool.peer = Some(Box::new(server.peer()));
                    spool.server = Some(server);
                    None
                }
                Err(e) => {
                    super::log(&format!("spool: the web app can't reach the player: {:?}", e.kind()));
                    Some("The player can't connect to Spool. Close it and try again.")
                }
            },
            Start::Alone => Some("Films are started from Spool. Open Spool to choose one."),
            Start::Web(_) => Some("This player and Spool don't fit together. Update both."),
        };
        spool.sentence = refusal.map(|text| Sentence { text: text.into(), last: true });
        super::log(if refusal.is_some() { "spool: on, with nobody to talk to" } else { "spool: on, waiting for an order" });
        spool
    }
}

pub(super) fn tick(app: &mut App, now: u32) {
    let Some(mut spool) = app.spool.take() else { return };
    spool.frame(app, now);
    if launch::needs_frame(&spool) {
        damage(app);
    }
    app.spool = Some(spool);
}

/// The system closes the app.
pub(super) fn quit(app: &mut App) {
    let Some(mut spool) = app.spool.take() else { return };
    spool.retire_shelf();
    // Firmware can tear down the context concurrently with a close. Leave any
    // incomplete launch resources to process cleanup, like the glass surfaces.
    if let Some(launch) = spool.launch.take() {
        spool.end_launch(&launch, "cancel");
        std::mem::forget(launch);
    }
    if let Some(server) = spool.server.take() {
        spool.close(false);
        server.finish(QUIT_FINISH);
        // The process ends now. Its orderly end could take longer than there is.
        std::mem::forget(server);
    }
    if spool.pages.is_some() && !matches!(spool.phase, Phase::Pages | Phase::Leaving { .. }) {
        spool.stop(app);
        spool.close(false);
    }
    // The last frame has already run. Bound the final reports with the same
    // monotonic clock as the rest of run_and_shutdown, even during replay.
    let start = plx_base::clock::vclock_ms();
    if let Some(pages) = spool.pages.as_mut() {
        pages.reader_stopped(true);
    }
    while spool.pages.as_ref().is_some_and(|pages| !pages.settled())
        && plx_base::clock::vclock_ms().wrapping_sub(start) < QUIT_FINISH.as_millis() as u32
    {
        std::thread::sleep(Duration::from_millis(10));
    }
    // webOS firmware owns SDL_Quit and can already be closing its context.
    if app.platform.shell.sdl().quit == plx_shell_sdl::SdlQuit::App {
        if let Some(pages) = spool.pages.as_mut() {
            pages.shutdown_app_audio();
        }
    }
}

fn damage(app: &mut App) {
    app.note_presentation_damage(plx_machine::present::Provenance::Lifecycle);
}

impl Spool {
    fn emit(&mut self, event: Event) {
        // The decoder and a failed link renewal both report here. A live
        // reader requesting an address still owns its real picture.
        if self.pages.is_some() { self.recovery.observe(&self.report, &event); }
        if let Some(peer) = &mut self.peer {
            peer.emit(event);
        }
    }

    fn close(&mut self, exit_app: bool) {
        // The host transferred ownership at Play, even if the old pipeline is
        // still releasing. Never report the outgoing film's position as the new one.
        let (order_id, at_ms) = match &self.coming {
            Some(next) => (Some(next.id.clone()), next.start_ms),
            None => (self.order.as_ref().map(|o| o.id.clone()), self.report.at_ms),
        };
        self.emit(Event::Closing { order_id, at_ms, exit_app });
    }

    /// Ends whatever plays. The page stays and shows that it waits.
    fn stop(&mut self, app: &mut App) {
        self.report.saving = None;
        self.retire_shelf();
        plx_media::player::secondary::abandon_restore();
        self.retiring.stop(|| {
            playback::stop_player_resources(&mut app.player, &mut app.adapters.player, &mut app.repause_at, &mut app.pages);
            // Film teardown joins the demuxer synchronously. Native Unload may finish later.
            true
        });
        plx_media::route::await_order(&mut app.player.session);
        damage(app);
    }

    fn retry_recovery(&mut self) {
        self.retire_shelf();
        if let (Some(pages), Some(offer)) = (&self.pages, self.recovery.retry()) {
            pages.retry(offer);
        }
    }

    pub(super) fn draw_recovery(&self, ps: &plx_media::route::PlaybackSession) {
        let Some(pages) = &self.pages else { return };
        if let Some(order) = self.recovery.artwork_order() {
            let sid = plx_media::route::item_sid(plx_media::route::cur_sid(ps)).raw();
            plx_appkit::player_hud::web_start::recovery_backdrop(plx_ui::Painter::root(), sid, order);
        }
        if self.recovery.covers() || self.recovery.current.is_some() {
            pages.draw_recovery(self.recovery.current.as_ref());
        }
    }

    fn pages_in_front(&self) -> bool {
        matches!(self.phase, Phase::Pages)
    }

    #[cfg(all(test, feature = "sim", feature = "play-feed"))]
    pub(super) fn test_player_phase(&mut self, playing: bool) {
        if playing { self.phase = Phase::Playing; } else { self.show_pages(); }
    }

    /// The film is over and the pages are in front again, as they were left.
    fn to_pages(&mut self, app: &mut App) {
        self.stop(app);
        self.show_pages();
    }

    fn show_pages(&mut self) {
        if self.report.started { plx_os::tv::receiver::picture_event(false); }
        self.order = None;
        self.coming = None;
        self.later.clear();
        self.sentence = None;
        self.report = Report::default();
        self.launch_input.retire_keys();
        self.phase = Phase::Pages;
        self.pointer = PagePointer::default();
        self.recovery = recovery::Overlay::default();
        self.sound.refresh();
        plx_media::spool::set_loading(None);
        plx_media::spool::set_still(None);
        super::log("spool: the pages are in front");
    }

    fn leave(&mut self, app: &mut App, now: u32, exit_app: bool) {
        // Preserve the closing order and position until the reader has
        // joined. Its last partial range must not retry a retired session.
        self.stop(app);
        if !self.pages_in_front() {
            self.close(exit_app);
        }
        if self.pages.is_some() && !exit_app {
            return self.show_pages();
        }
        let told = Arc::new(AtomicBool::new(self.server.is_none()));
        if let Some(server) = self.server.take() {
            let told = told.clone();
            let _ = plx_base::task::spawn("spool-close", move || {
                server.finish(FINISH);
                drop(server);
                told.store(true, Ordering::Release);
            });
        }
        let stay = if exit_app || self.peer.is_none() || self.pages.is_some() { now } else { now.wrapping_add(STAY_MS) };
        self.phase = Phase::Leaving { until: now.wrapping_add(LEAVE_MS), stay, told };
    }

    fn frame(&mut self, app: &mut App, now: u32) {
        self.return_title.controls(now, super::run::return_controls_visible(app, now));
        // Later launch parameters are not for a player that runs, and none of them are Plex's.
        drop(plx_os::tv::launch::take_all());
        if matches!(self.phase, Phase::Leaving { .. }) {
            if let Some(launch) = self.launch.take() { self.end_launch(&launch, "cancel"); }
        }
        if let Phase::Leaving { until, stay, told } = &self.phase {
            let settled = self.pages.as_mut().is_none_or(|pages| { pages.foreground(false); pages.tick(false); pages.settled() });
            if (told.load(Ordering::Acquire) && settled && (due(now, *stay) || !plx_base::task::watchdog::foreground())) || due(now, *until) {
                app.running = false;
            }
            return;
        }
        if super::bridge::player(&app.pages).is_none() {
            self.retire_shelf();
            return; // Its page comes with the first frame.
        }
        let front = self.pages_in_front();
        if let Some(pages) = self.pages.as_mut() { pages.foreground(app.window_activity.allow_present(true)); }
        if !front {
            if let Some(launch) = self.launch.take() { self.end_launch(&launch, "cancel"); }
            self.pointer = PagePointer::default();
        }
        if self.pages.as_mut().is_some_and(|pages| pages.tick(front)) && front {
            damage(app);
        }
        // Each does nothing when it is so already. Spool has no other page with a keyboard.
        if front && self.pages.as_ref().is_some_and(|pages| pages.keyboard()) {
            crate::textinput::start(app.platform.shell);
        } else if self.pages.is_some() {
            crate::textinput::stop(app.platform.shell);
        }
        while let Some(command) = self.peer.as_mut().and_then(|p| p.next_command()) {
            let stopping = matches!(command, Command::Stop);
            self.obey(app, now, command);
            if stopping {
                if let Some(pages) = self.pages.as_mut() { pages.reader_stopped(false); }
            }
            if matches!(self.phase, Phase::Leaving { .. }) {
                return;
            }
        }
        // A live film may lose receiver admission, never silently gain it.
        match &self.pages {
            Some(pages) if front => self.sound.follow(pages.passthrough()),
            None if self.peer.is_some() && matches!(self.phase, Phase::Waiting { .. }) => self.sound.follow(Passthrough::Auto),
            _ => {}
        }
        if matches!(self.phase, Phase::Playing) && plx_media::route::receiver_hbr_admitted(&app.player.session) {
            self.sound.monitor(std::time::Instant::now(), &app.player.session);
        }
        self.sound.frame();
        self.start(app, now);
        let id = self.coming.as_ref().map_or(self.report.id.as_str(), |o| o.id.as_str());
        let next = self.pages.as_ref().and_then(|p| p.recovery());
        if self.recovery.update(id, next) { damage(app); }
        let local = self.coming.is_none() && self.sentence.is_none() && matches!(self.phase, Phase::Playing)
            && !self.report.failed && self.pages.as_ref().is_none_or(|pages| !pages.grouped(&self.report.id));
        plx_media::spool::solo_playback(local);
        self.watch(app, now);
        self.phone_offer(app, now);
        if let Some(pages) = self.pages.as_deref() {
            let playing = self.report.started && self.coming.is_none() && matches!(self.phase, Phase::Playing);
            app.bridge.group.frame(pages, playing.then_some(self.report.id.as_str()));
        }
        // Continue timing the replacement without restarting the opening animation.
        let loading = self.loading(app, now).filter(|_| !self.recovery.covers());
        if plx_media::spool::set_loading(loading) {
            super::log(&format!("spool: loading {loading:?}"));
            damage(app);
        }
        let solo = local && app.runtime.watch_party.driver.seat() == super::watch_party::Seat::Alone;
        let mut asked = std::mem::take(&mut *ASKED.lock().unwrap_or_else(|e| e.into_inner()));
        // A press on the visible offer wins over either terminal event in this batch.
        for &what in &asked {
            if let Ask::DismissNext { attempt } = what {
                if solo && self.owns_next(&app.player.session, attempt) && !self.report.dismissed_next {
                    if let Some(pages) = &self.pages {
                        pages.dismiss_next(&self.report.id);
                        self.report.dismissed_next = true;
                    }
                }
            }
        }
        // Explicit Next must reach the host before an EOF that would otherwise stop playback.
        if asked.iter().any(|a| matches!(a, Ask::Ended | Ask::CountedDown)) {
            asked.sort_by_key(|a| matches!(a, Ask::Ended | Ask::CountedDown));
        }
        if let Some((attempt, reply)) = &self.report.saving {
            if !solo || !self.owns_next(&app.player.session, *attempt) {
                self.report.saving = None;
            } else if let Some(warning) = reply.get().copied() {
                if let Some(words) = warning { plx_media::spool::say(words.into()); damage(app); }
                self.report.saving = None;
            } else if Arc::weak_count(reply) == 0 {
                // Core retired the request without delivering it to this viewer.
                self.report.saving = None;
            }
        }
        let ps = &app.player.session;
        let autoplay = ps.attempt_view().attempt().and_then(|attempt| {
            let pages = self.pages.as_ref()?;
            if !solo || self.report.saving.is_some() || !self.can_confirm_next(ps, attempt) { return None }
            let (enabled, effective, revision) = pages.autoplay(&self.report.id)?;
            // A newer sleep choice takes precedence over a delayed preference reply.
            if self.order.as_ref()?.sleep?.revision != revision { return None }
            Some((attempt, enabled, effective && !self.report.dismissed_next))
        });
        if plx_media::spool::publish_autoplay(&self.report.id, autoplay) {
            if let Some((_, _, effective)) = autoplay {
                if let Some(next) = self.order.as_mut().and_then(|o| o.up_next.as_mut()) { next.auto = effective; }
            }
            damage(app);
        }
        for what in asked {
            match what {
                Ask::DismissNext { .. } => {}
                Ask::SetAutoplay { attempt, enabled } => {
                    if autoplay.is_some_and(|(current, old, _)| current == attempt && old != enabled)
                        && self.live_attempt(&app.player.session, attempt) {
                        if let Some(pages) = self.pages.as_ref().filter(|_| self.report.saving.is_none()) {
                            let reply = Arc::new(AutoplayReply::new());
                            pages.set_autoplay(&self.report.id, enabled, Arc::downgrade(&reply));
                            self.report.saving = Some((attempt, reply));
                            plx_media::spool::hold_autoplay(&self.report.id);
                            if let Some(next) = self.order.as_mut().and_then(|o| o.up_next.as_mut()) { next.auto = false; }
                            damage(app);
                        }
                    }
                }
                Ask::SetSleep { playback, choice } => {
                    if self.report.started && !self.report.failed && self.coming.is_none() && matches!(self.phase, Phase::Playing) {
                        if let Some(event) = plx_media::spool::sleep_press(&app.player.session, &self.report.id, playback, choice) {
                            self.emit(event);
                        }
                    }
                }
                Ask::Leave => return self.leave(app, now, false),
                Ask::Exit => return self.leave(app, now, true),
                Ask::Ended => self.ended(app, now),
                Ask::CountedDown => {
                    // It asks once.
                    super::bridge::send_player_message(&mut app.pages,
                        plx_screens::registry::AppMsg::PlayerCancelNext { decline: false });
                    self.wish(now, Want::Next, true);
                }
                Ask::ConfirmNext { attempt } => {
                    if local && app.runtime.watch_party.driver.seat() == super::watch_party::Seat::Alone
                        && self.can_confirm_next(&app.player.session, attempt)
                    {
                        self.wish(now, Want::Next, false);
                    }
                }
                Ask::Next => self.wish(now, Want::Next, false),
                Ask::Previous => self.wish(now, Want::Previous, false),
                Ask::WebPlayer => self.wish(now, Want::WebPlayer, false),
            }
        }
        self.shelf_tick(app);
        self.speak(app, now);
        if let Phase::Waiting { until } | Phase::Parting { until } = self.phase {
            // Do not abandon an announced film while the host is retrying it.
            let recovering = matches!(self.phase, Phase::Waiting { .. }) && self.recovery.current.is_some();
            if !recovering && due(now, until) && self.coming.is_none() && self.sentence.is_none() {
                self.leave(app, now, false);
            }
        }
    }

    fn loading(&mut self, app: &App, now: u32) -> Option<Loading> {
        if self.sentence.is_some() {
            return None;
        }
        if self.coming.is_some() {
            return Some(Loading::Opening);
        }
        match self.phase {
            // After a film that ended nobody knows whether another one comes.
            Phase::Waiting { .. } if self.order.is_none() => Some(Loading::Order),
            Phase::Playing if self.order.is_some() && !self.report.started && !self.report.failed => {
                let ps = &app.player.session;
                Some(self.report.loading(now, plx_media::player::state(ps), plx_media::player::start_fill(ps)))
            }
            _ => None,
        }
    }

    // The host can replace the order or retry its route between OK and this frame.
    // play_order clears the old attempt and installs one immutable neighbour per order.
    fn can_confirm_next(&self, ps: &plx_media::route::PlaybackSession, attempt: plx_media::route::RouteStartAttempt) -> bool {
        self.owns_next(ps, attempt) && matches!(plx_media::player::state(ps), PlaybackState::Playing | PlaybackState::Paused)
    }

    fn live_attempt(&self, ps: &plx_media::route::PlaybackSession, attempt: plx_media::route::RouteStartAttempt) -> bool {
        self.owns_attempt(ps, attempt) && matches!(plx_media::player::state(ps), PlaybackState::Playing | PlaybackState::Paused)
    }

    fn owns_next(&self, ps: &plx_media::route::PlaybackSession, attempt: plx_media::route::RouteStartAttempt) -> bool {
        self.owns_attempt(ps, attempt) && self.order.as_ref().is_some_and(|o| o.next.is_some())
            && plx_media::route::queue_neighbors(ps).1
    }

    fn owns_attempt(&self, ps: &plx_media::route::PlaybackSession, attempt: plx_media::route::RouteStartAttempt) -> bool {
        use plx_media::route;
        let Some(order) = &self.order else { return false };
        let view = ps.attempt_view();
        matches!(self.phase, Phase::Playing) && self.coming.is_none() && self.sentence.is_none()
            && self.report.started && !self.report.failed && self.report.link.is_none()
            && !self.recovery.covers() && !order.id.is_empty() && order.id == self.report.id
            && view.attempt() == Some(attempt) && !ps.finished && view.facts().ended != Some(true)
            && view.facts().runtime_failure.is_none() && route::failure(ps).is_none() && !route::is_live(ps)
            && !matches!(plx_media::player::state(ps), PlaybackState::Idle | PlaybackState::Error)
            && route::playing_key_is(ps, &order.id)
    }

    fn wish(&mut self, now: u32, what: Want, auto: bool) {
        if auto && what == Want::Next && (self.report.dismissed_next || self.report.saving.is_some()) { return }
        if matches!(self.phase, Phase::Playing) && self.coming.is_none() {
            if let Some(event) = self.report.want(now, what, auto) {
                self.emit(event);
            }
        }
    }

    fn ended(&mut self, app: &mut App, now: u32) {
        let (Phase::Playing, Some(order)) = (&self.phase, &self.order) else { return };
        let auto = order.up_next.map_or_else(
            || plx_media::route::next_episode_mode() != plx_media::route::NextEpisodeMode::Off, |rule| rule.auto);
        let goes_on = order.next.is_some() && auto && !self.report.dismissed_next && self.report.saving.is_none();
        self.emit(Event::Ended { order_id: self.report.id.clone(), at_ms: self.report.at_ms });
        if goes_on {
            self.wish(now, Want::Next, true);
        }
        self.stop(app);
        self.phase = Phase::Waiting { until: now.wrapping_add(if goes_on { ORDER_MS } else { LAST_ORDER_MS }) };
    }

    /// Says a sentence in place of the film, as soon as the film is gone.
    fn speak(&mut self, app: &mut App, now: u32) {
        let Some(sentence) = &self.sentence else { return };
        if !plx_media::route::show_refusal(&mut app.player.session, app.runtime.metadata_mut(), &sentence.text) {
            return;
        }
        self.phase = if sentence.last { Phase::Parting { until: now.wrapping_add(READ_MS) } } else { Phase::Playing };
        self.report.failed = true;
        self.sentence = None;
        damage(app);
    }

    /// The film can't go on without the link the web app doesn't have.
    fn no_link(&mut self, app: &mut App, message: String) {
        self.stop(app);
        if let Some(event) = self.report.fail(Failure::Network, message.clone(), false, None, None) {
            self.emit(event);
        }
        self.sentence = Some(Sentence { text: message, last: false });
    }

    /// The title the viewer chose, on the screen until its order comes.
    fn announce(&mut self, app: &mut App, now: u32, order: Order, wash: Option<String>, reduce_motion: bool) {
        // Another film may still play: this is where it ends.
        self.stop(app);
        self.recovery = recovery::Overlay::default();
        (self.order, self.coming, self.sentence) = (None, None, None);
        self.later.clear();
        plx_media::spool::announce(&order, wash, reduce_motion);
        plx_media::spool::set_still(self.pages.as_ref().and_then(|pages| pages.still()));
        let mut bridge = app.runtime.bridge(&mut app.bridge);
        bridge.metadata_run(plx_data::stores::metadata::MetadataCmd::SetNowPlaying(Some(silo::now_playing(&order))));
        bridge.start_store_jobs();
        self.report = Report::new(&order);
        self.phase = Phase::Waiting { until: now.wrapping_add(ORDER_MS) };
        damage(app);
    }

    fn obey(&mut self, app: &mut App, now: u32, command: Command) {
        match command {
            // It answers no film any more.
            Command::Stop if self.pages_in_front() => {}
            // The one who says it knows: no word of it that a next film could take for its own.
            Command::Stop if self.pages.is_some() => self.to_pages(app),
            Command::Opening { order_id, title, loading, wash, reduce_motion } => {
                self.announce(app, now, plx_media::spool::announced(order_id, title, loading), wash, reduce_motion);
            }
            Command::PlaySaved { order_id, epoch, order, paused } => {
                let accepted = matches!(self.phase, Phase::Playing) && self.coming.is_none()
                    && self.report.started && !self.report.failed && self.report.id == order_id
                    && !order.id.is_empty() && order.id != order_id
                    && self.order.as_ref().is_some_and(|old| old.id == order_id
                        && silo::audio_name(old, plx_media::route::cur_audio_sid(&app.player.session)) == order.selected_audio)
                    && plx_media::spool::accepts_saved(&order_id, epoch);
                let replacement = order.id.clone();
                if accepted {
                    self.obey(app, now, Command::Play { order });
                    if paused { self.later.push(Command::Pause); }
                }
                // Queued before start() can publish any new-order progress.
                self.emit(Event::SavedResponse { order_id, epoch, replacement, accepted });
            }
            Command::Play { order } => {
                self.later.clear();
                self.sentence = None;
                self.sound.prepare(&order);
                self.came = now;
                self.coming = Some(order);
            }
            Command::Stop => self.leave(app, now, false),
            Command::Renew { order_id, media, subtitles } => {
                if order_id == self.report.id && self.coming.is_none() && !self.report.failed {
                    plx_media::spool::renew(&media, &subtitles);
                    self.report.link = None;
                }
            }
            Command::SleepChanged { order_id, menu, auto_next } => {
                if self.report.id == order_id && self.coming.is_none() && !self.report.failed
                    && plx_media::spool::sleep_changed(&order_id, menu, auto_next) {
                    if let Some(order) = &mut self.order {
                        order.sleep = Some(menu);
                        if let Some(next) = &mut order.up_next { next.auto = auto_next; }
                    }
                    damage(app);
                }
            }
            Command::CaptionTools { order_id, epoch, menu } => {
                if self.report.id == order_id && plx_media::spool::caption_page(&order_id, epoch, menu) {
                    damage(app);
                }
            }
            Command::LiveText { order_id, epoch, instance, update } => {
                if self.report.id == order_id && self.report.started && !self.report.failed
                    && plx_media::spool::live_text(&order_id, epoch, instance, update) {
                    damage(app);
                }
            }
            Command::Cast { order_id, people, logo } => {
                plx_media::spool::set_cast(&order_id, people, logo);
                damage(app);
            }
            Command::Refused { order_id, message } => {
                if order_id != self.report.id || self.coming.is_some() {
                    return;
                }
                // A refusal dismisses the offer before this frame drains local presses.
                ASKED.lock().unwrap_or_else(|e| e.into_inner()).retain(|a| !matches!(a, Ask::ConfirmNext { .. }));
                if self.report.failed { self.recovery = recovery::Overlay::default(); }
                let message = if message.is_empty() { "Spool can't do that.".to_owned() } else { message };
                if self.report.link.is_some() && plx_media::spool::link_refused() {
                    self.no_link(app, message);
                } else if self.report.link.take().is_some() {
                    plx_media::spool::give_up_subtitle();
                    plx_media::spool::say(message);
                    damage(app);
                } else if matches!(self.phase, Phase::Waiting { .. }) {
                    self.sentence = Some(Sentence { text: message, last: true });
                } else {
                    // The film goes on, and doesn't ask again by itself. The viewer can.
                    self.report.wish = None;
                    plx_media::spool::say(message);
                    super::bridge::send_player_message(&mut app.pages,
                        plx_screens::registry::AppMsg::PlayerCancelNext { decline: true });
                    damage(app);
                }
            }
            Command::Tracks { ref order_id, ref audio, ref subtitle, ref secondary_subtitle } => match &mut self.coming {
                Some(order) if order.id == *order_id => {
                    // It starts with them, and says so then.
                    order.selected_audio = audio.clone().or(order.selected_audio.take());
                    order.selected_subtitle = subtitle.clone();
                    order.secondary_subtitle = secondary_subtitle.clone();
                    if audio.is_none() || subtitle.is_some() { plx_media::spool::cancel_subtitle_notice(order); }
                    self.later.push(command);
                }
                None if *order_id == self.report.id => {
                    if audio.is_none() || subtitle.is_some() {
                        if let Some(order) = &mut self.order { plx_media::spool::cancel_subtitle_notice(order); }
                    }
                    if self.report.started {
                        if audio.is_none() || subtitle.is_some() {
                            plx_media::spool::dismiss_captions();
                        }
                        // A phone can choose the very stream already visible for a short replay.
                        // Only the explicit command claims it. Automatic show/restore bypass this
                        // branch, and a request for a pair must still meet the temporary guard.
                        if let (Phase::Playing, Some(order), Some((_, shown)), Some(wanted), None) =
                            (&self.phase, &self.order, &self.replay.shows, subtitle, secondary_subtitle)
                        {
                            let live = plx_media::route::cur_sub_sid(&app.player.session);
                            if !self.report.failed && order.id == *order_id && wanted == shown
                                && silo::subtitle_name(order, live).as_ref() == Some(wanted)
                            {
                                self.replay = Replay::default();
                                plx_media::spool::temporary_subtitle(order_id, false);
                            }
                        }
                        self.change_tracks(app, audio.as_deref(), subtitle.as_deref(), secondary_subtitle.as_deref());
                    } else {
                        self.later.push(command);
                    }
                }
                _ => {}
            },
            Command::Pause | Command::Resume | Command::Seek { .. } if self.coming.is_some() || !self.report.started => {
                self.later.push(command);
            }
            Command::Pause => self.hold(app, true),
            Command::Resume => {
                self.sound.recheck_active();
                self.hold(app, false);
            }
            Command::Seek { to_ms } => {
                if matches!(self.phase, Phase::Playing) {
                    self.sound.recheck_active();
                    let end = self.order.as_ref().and_then(|o| o.duration_ms).unwrap_or(u64::MAX);
                    let to_ns = to_ms.min(end).min(i64::MAX as u64 / 1_000_000) as i64 * 1_000_000;
                    playback::request_seek(&mut app.player.session, &mut app.adapters.player, to_ns);
                    damage(app);
                }
            }
        }
    }

    fn change_tracks(&mut self, app: &mut App, audio: Option<&str>, subtitle: Option<&str>, other: Option<&str>) {
        use plx_appkit::track_menu::TrackCommit;
        let (Phase::Playing, Some(order), false) = (&self.phase, &self.order, self.report.failed) else { return };
        let App { player, adapters, runtime, .. } = &mut *app;
        let (ps, pa) = (&mut player.session, &mut adapters.player);
        let Some(item) = runtime.metadata_view().playing().cloned() else { return };
        let request = if self.pages.is_some() { silo::MixRequest::Exact } else { silo::MixRequest::Compatible };
        let sound = audio.map(|name| silo::sound_to_play(ps, order, &item, name, request));
        let text = silo::subtitle_to_show(order, &item, subtitle);
        let commits = [
            sound.flatten().filter(|id| *id != plx_media::route::cur_audio_sid(ps)).and_then(|id| TrackCommit::audio_for_stream_id(&item, id)),
            text.filter(|id| *id != plx_media::route::cur_sub_sid(ps)).and_then(|id| TrackCommit::subtitle_for_stream_id(&item, id)),
        ];
        for commit in commits.into_iter().flatten() {
            playback::commit_track(ps, pa, runtime.metadata_mut(), commit);
        }
        if !plx_media::spool::ordered_secondary(ps, order, plx_media::route::cur_sub_sid(ps), subtitle, other) {
            plx_media::player::secondary::clear();
            plx_media::spool::say("Second subtitle unavailable.".into());
        }
        if sound == Some(None) {
            plx_media::spool::say("This TV can't play that sound track.".into());
            if let Some(name) = audio.filter(|_| self.pages.is_some()) {
                self.emit(Event::AudioRefused { order_id: order.id.clone(), audio: name.into() });
            }
        } else if text.is_none() {
            plx_media::spool::say("The player can't show that subtitle.".into());
        }
        self.report.tracks = None;
        damage(app);
    }

    fn hold(&mut self, app: &mut App, paused: bool) {
        if matches!(self.phase, Phase::Playing) {
            super::lifecycle::set_transport_paused(&mut app.player.session, &mut app.adapters.player, paused);
            damage(app);
        }
    }

    fn refuse_passthrough(&mut self, app: &mut App, order: &Order) {
        self.report = Report::new(order);
        if let Some(event) = self.report.fail(Failure::Passthrough, "eARC passthrough unavailable.".into(), false, order.selected_audio.clone(), None) {
            self.emit(event);
        }
        self.to_pages(app);
    }

    fn start(&mut self, app: &mut App, now: u32) {
        use plx_media::route::AudioStart;
        let Some(order) = self.coming.take() else { return };
        match self.sound.audio_start(&order, now.wrapping_sub(self.came)) {
            AudioStart::Probing => {
                self.coming = Some(order);
                return;
            }
            AudioStart::Unavailable => return self.refuse_passthrough(app, &order),
            AudioStart::Ready => {}
        }
        let local = order.local_audio.then(|| self.sound.local_decode(&order));
        let sound = local.as_ref().unwrap_or(&self.sound);
        let App { player, adapters, pages, runtime, bridge: retained, .. } = &mut *app;
        let (ps, pa) = (&mut player.session, &mut adapters.player);
        playback::close_player_overlays(pages);
        let caps = Arc::new((*playback::start_caps()).clone().with_app_lossy_as_last_resort());
        let television = silo::Television {
            caps: &sound.caps(&caps),
            dolby_vision: plx_os::devcaps::dv::capability(),
            dolby_vision_mode: order_dolby_vision_mode(&order),
        };
        let start_ns = order.start_ms as i64 * 1_000_000;
        plx_media::spool::follow(order.settings.clone());
        let plan = silo::plan(&order, &television);
        if sound.missing_forced_carrier(&order, &plan) {
            return self.refuse_passthrough(app, &order);
        }
        let initial_audio = plan.audio.as_ref().and_then(|a| silo::audio_name(&order, a.sid));
        if !self.retiring.stop(|| plx_media::player::stop_for_replacement(ps, pa))
            || !plx_media::route::play_order(ps, runtime.metadata_mut(), caps.clone(), sound, plan, &order.title.main, &order.title.sub, start_ns)
        {
            self.coming = Some(order); // The next frame tries again.
            return;
        }
        if self.pages.is_some() || order.keep_audio {
            plx_media::route::preserve_active_mix(ps);
        }
        plx_media::spool::open(&order);
        let mut bridge = runtime.bridge(retained);
        bridge.metadata_run(plx_data::stores::metadata::MetadataCmd::SetNowPlaying(Some(silo::now_playing(&order))));
        bridge.start_store_jobs();
        playback::start_playback(ps, pa, start_ns, playback::Origin::Unchanged, playback::HUD_LINGER_MS, None, pages, &mut bridge);
        self.report = Report::new(&order);
        self.report.planned_audio(initial_audio, self.pages.is_some());
        self.report.came = self.came;
        self.sound_told = false;
        self.report.took.asked_ms = now.wrapping_sub(self.came).max(1);
        self.skips = Skips::default();
        self.replay = Replay::default();
        self.order = Some(order);
        self.phase = Phase::Playing;
        let event = self.report.progress(now, State::Buffering);
        self.emit(event);
        damage(app);
    }

    /// Looks at the film and tells the web app what is new.
    fn watch(&mut self, app: &mut App, now: u32) {
        let (Phase::Playing, Some(order)) = (&self.phase, &self.order) else { return };
        if self.coming.is_some() || self.sentence.is_some() {
            return;
        }
        let ps = &app.player.session;
        // In the background the picture is gone and the place with it.
        let shown = app.window_activity.allow_present(true);
        let held = !shown || super::lifecycle::viewer_paused_for(ps, &app.adapters.player);
        let (node_lost, reopen) = plx_media::spool::observe_link(held, self.report.link.is_none() && !self.report.failed);
        let primary = plx_media::route::cur_sub_sid(ps);
        let picture = plx_media::player::seen_frame(ps) == Some(true);
        let can_restore = !self.report.failed && !reopen && plx_media::route::failure(ps).is_none();
        if picture && !self.report.started && can_restore && order.secondary_subtitle.is_some()
            && !plx_media::spool::ordered_secondary(ps, order, primary,
                order.selected_subtitle.as_deref(), order.secondary_subtitle.as_deref())
        {
            plx_media::spool::say("Second subtitle unavailable.".into());
        }
        let restoring = if !can_restore {
            plx_media::player::secondary::abandon_restore();
            false
        } else if self.report.started {
            plx_media::player::secondary::retry(ps, &order.id, primary)
        } else {
            plx_media::player::secondary::restoring()
        };
        let mut other = plx_media::player::secondary::selected(&order.id, primary);
        if other.is_some() && plx_media::player::secondary::primary_failed(ps, &order.id, primary) {
            plx_media::player::secondary::clear();
            other = None;
        }
        // A confirmed clock can arrive one pump before the HUD leaves
        // Seeking. Report that picture even while the bar holds its target.
        let feed = ps.attempt_view().backend() == Some(plx_media::player::attempt_view::Backend::Feed);
        let readout = ps.readout();
        let unconfirmed_seek = feed && readout.unconfirmed_seek_target().is_some();
        let position = if feed && !unconfirmed_seek && readout.paused()
            && readout.seek_display_ns().is_some() && readout.raw().frames > 0
            && readout.raw().seek_landed_epoch == readout.seek_epoch()
        {
            plx_media::player::observed_position_ns(ps)
        } else {
            plx_media::player::intended_pos_known_ns(ps)
        };
        let mut seen = Seen {
            audio_pending: plx_media::player::audio_pick_pending() || !picture
                || !matches!(plx_media::player::state(ps), PlaybackState::Playing | PlaybackState::Paused),
            restoring,
            node_lost,
            at_ms: position.filter(|_| shown).map(|ns| (ns.max(0) / 1_000_000) as u64),
            unconfirmed_seek,
            picture,
            state: state_of(plx_media::player::state(ps), held),
            tracks: (
                silo::audio_name(order, plx_media::route::cur_audio_sid(ps)),
                silo::subtitle_name(order, primary),
                other.and_then(|id| silo::subtitle_name(order, id)),
            ),
            reopen,
            failure: if plx_media::route::forced_passthrough_refused(ps) {
                Some((Failure::Passthrough, "eARC passthrough unavailable.".into()))
            } else {
                plx_media::route::failure(ps).map(|f| {
                    let exit = ps.attempt_view().facts().demux_exit;
                    let surround = order.delivery == spool_handoff::Delivery::File
                        && plx_media::route::stream_surround(ps).is_some();
                    let (cause, words) = demux_failure(exit, surround)
                        .unwrap_or_else(|| (why(f.kind()), f.shape().readout));
                    (cause, words.to_owned())
                })
            },
            link_refused: plx_media::spool::link_refused() || plx_media::spool::subtitle_refused(),
        };
        // The moment's subtitle is not the viewer's choice, unless they chose another meanwhile.
        match &self.replay.shows {
            Some((before, now)) if seen.tracks.1.as_ref() == Some(now) => {
                seen.tracks.1 = before.clone();
                seen.tracks.2 = None;
            }
            Some(_) => {
                self.replay = Replay::default();
                plx_media::spool::temporary_subtitle(&order.id, false);
            }
            None => {}
        }
        let chosen = seen.tracks.1.clone();
        // A newly chosen track can lose something the last one didn't.
        let playing = plx_media::route::cur_audio_sid(ps);
        if self.sound_track.replace(playing) != Some(playing) { self.sound_told = false; }
        let sound = if self.sound_told || !seen.picture { None } else { plx_media::route::quality_lost(ps, order, &self.sound, !self.report.started) };
        let secondary_failed = plx_media::player::secondary::take_failure(&order.id, primary);
        if secondary_failed {
            seen.restoring = false;
            seen.tracks.2 = None;
            plx_media::spool::say("Second subtitle unavailable.".into());
            damage(app);
        }
        if !seen.restoring && self.report.tracks.as_ref().is_some_and(|t| t.1 != chosen) && other.is_none() {
            plx_media::player::secondary::clear();
        }
        if let Some(ms) = plx_media::spool::new_timing() {
            let order_id = self.report.id.clone();
            self.emit(Event::SubtitleTiming { order_id, ms });
        }
        // Not a wish: nothing waits for the answer.
        if plx_media::spool::wants_cast() {
            let (order_id, at_ms) = (self.report.id.clone(), self.report.at_ms);
            self.emit(Event::Wanted { order_id, at_ms, what: Want::Cast, auto: false, reason: None });
        }
        let was_started = self.report.started;
        let changed_text = !seen.restoring && self.report.tracks.as_ref().is_some_and(|t| t.1 != chosen || t.2 != seen.tracks.2);
        let was_failed = self.report.failed;
        for event in self.report.frame(now, &seen) {
            if matches!(event, Event::Started { .. }) {
                self.shelf.borrow_mut().picture = app.player.session.attempt_view().attempt().map(|a| (a, now));
            }
            self.emit(event);
        }
        if self.report.started && !self.report.failed && !seen.restoring {
            if let Some(event) = plx_media::spool::caption_event(&self.report.id, self.report.at_ms) {
                self.emit(event);
            }
        }
        if let Some((first, second)) = self.report.confirmed_pair(&seen) {
            if let Some(event) = plx_media::player::secondary::take_adjustment(
                &app.player.session, &self.report.id, primary, first, second,
            ) {
                self.emit(event);
            }
        }
        if !was_failed && self.report.failed { damage(app); }
        if changed_text || (!was_failed && self.report.failed) {
            plx_media::spool::subtitle_notice(&self.report.id, None);
        }
        if let Some(words) = sound {
            super::log(&format!("spool: {words}"));
            plx_media::spool::say(words);
            self.sound_told = true;
            damage(app);
        }
        if self.report.started && !self.report.failed && (!was_started || self.recovery.waiting_for_frame()) {
            #[cfg(all(feature = "sim", feature = "play-feed"))]
            let reveal = !self.recovery.covers() || {
                use super::adapters::hostsim::{recovery_picture, RecoveryPicture};
                let elapsed = now.wrapping_sub(self.report.came).saturating_sub(self.report.took.picture_ms);
                match recovery_picture(app.player.video_plane_bound, elapsed) {
                    RecoveryPicture::Ready => true,
                    RecoveryPicture::Waiting => false,
                    RecoveryPicture::Unavailable => {
                        let words = "Simulator video unavailable";
                        super::log(words);
                        plx_media::spool::say(words.into());
                        true
                    }
                }
            };
            #[cfg(not(all(feature = "sim", feature = "play-feed")))]
            let reveal = true;
            if self.recovery.picture(&self.report.id, reveal) { damage(app); }
        }
        if self.report.started && !was_started {
            plx_os::tv::receiver::picture_event(true);
            if let Some(message) = self.order.as_mut().filter(|o| !seen.restoring && o.selected_subtitle == chosen && seen.tracks.2.is_none())
                .and_then(|o| o.subtitle_notice.take()) {
                plx_media::spool::subtitle_notice(&self.report.id, Some(message));
                damage(app);
            }
            for command in std::mem::take(&mut self.later) {
                self.obey(app, now, command);
            }
        }
        if self.report.link.is_some_and(|at| due(now, at.wrapping_add(LINK_MS))) {
            if plx_media::spool::link_refused() {
                // Leave subtitle-only timeouts and unrelated orders alone.
                if self.recovery.current.is_some() { return }
                self.no_link(app, "The server no longer gives out this film.".into());
            } else {
                self.report.link = None;
                plx_media::spool::give_up_subtitle();
            }
            return;
        }
        self.skip(app);
        self.replay(app, chosen);
    }

    /// Shows the order's subtitle after a short skip back, and what was there before when that is over.
    fn replay(&mut self, app: &mut App, chosen: Option<String>) {
        let Some(order) = self.order.as_ref().filter(|_| self.report.started && !self.report.failed) else { return };
        let Some(words) = order.settings.as_ref().and_then(|s| s.skip_back_subtitle.clone()) else { return };
        let steady = matches!(self.report.told, Some((.., State::Playing | State::Paused)));
        // A forced one steps aside for the moment. Any other has the words already.
        let off = chosen.as_ref().is_none_or(|id| order.subtitles.iter().any(|s| s.id == *id && s.forced));
        let paired = plx_media::player::secondary::restoring() || self.report.tracks.as_ref().is_some_and(|t| t.2.is_some());
        let show = self.replay.frame(self.report.at_ms, steady) && off && !paired && !plx_media::spool::previewing();
        let to = match (&self.replay.shows, show) {
            (None, true) if chosen.as_ref() != Some(&words) => Some(words.clone()),
            (Some((before, _)), false) => before.clone(),
            _ => return,
        };
        plx_media::spool::temporary_subtitle(&order.id, show);
        let told = self.report.tracks.clone();
        self.change_tracks(app, None, to.as_deref(), None);
        self.report.tracks = told;
        self.replay.shows = show.then_some((chosen, words));
    }
}

impl Spool {
    /// A phone presses the same prompt as the viewer. Recheck the drawn slot
    /// before acting, including a dismissal or a replacement in this frame.
    fn phone_offer(&mut self, app: &mut App, now: u32) {
        use plx_data::metadata::MarkerKind;
        let Some(pages) = &mut self.pages else { return };
        let show = matches!(self.phase, Phase::Playing) && self.report.started && !self.report.failed
            && self.coming.is_none() && self.sentence.is_none() && app.window_activity.allow_present(true);
        let visible = super::bridge::player(&app.pages).filter(|_| show).and_then(|screen| {
            let slot = screen.visible_offer(&app.player.session, now)?;
            let marker = slot.marker()?;
            let next = slot.is_up_next_pair();
            let name = match marker.kind {
                _ if next => "play_next",
                MarkerKind::Intro => "skip_intro",
                MarkerKind::Recap => "skip_recap",
                MarkerKind::Credits => "skip_credits",
            };
            let seconds = if next { screen.up_next.view(now).seconds() } else { None };
            Some((name, marker, seconds))
        });
        let Some((name, marker, seconds)) = visible else {
            pages.player_offer(&self.report.id, None, None);
            return
        };
        if !pages.player_offer(&self.report.id, Some((name, marker.start_ms, marker.end_ms)), seconds) { return }
        if name == "play_next" {
            self.wish(now, Want::Next, false);
        } else {
            let App { player, adapters, pages, runtime, bridge: retained, repause_at, refresh_hubs, .. } = &mut *app;
            playback::perform_skip_prompt(player, &mut adapters.player, repause_at, plx_appkit::skip_pill::prompt_for(marker),
                refresh_hubs, pages, &mut runtime.bridge(retained));
            damage(app);
        }
    }

    /// Skips the part the film is in, when the order says so.
    fn skip(&mut self, app: &mut App) {
        let Some(order) = self.order.as_ref().filter(|_| self.report.started && !self.report.failed) else { return };
        let playing = matches!(self.report.told, Some((.., State::Playing)));
        let Some(part) = self.skips.frame(&order.markers, self.report.at_ms, playing) else { return };
        let Some(marker) = silo::marker(order, &order.markers[part]) else { return };
        let App { player, adapters, pages, runtime, bridge: retained, repause_at, refresh_hubs, .. } = &mut *app;
        // The same as a press on the button, which is gone with it.
        let before = plx_media::spool::undo_epoch(&player.session);
        playback::perform_skip_prompt(player, &mut adapters.player, repause_at, plx_appkit::skip_pill::prompt_for(marker),
            refresh_hubs, pages, &mut runtime.bridge(retained));
        let skipped = order.markers[part];
        if let Some(ns) = intro_origin(skipped, before, plx_media::spool::undo_epoch(&player.session)) {
            plx_media::spool::note_auto_intro(&player.session, ns);
        }
        damage(app);
    }
}

/// Commands from a file, all there from the start, and events into another: for trying the player
/// without a web app.
#[cfg(feature = "devtriggers")]
mod file_peer {
    use super::*;
    use std::io::Write;

    pub(super) struct FilePeer {
        commands: std::collections::VecDeque<Command>,
        events: Option<std::fs::File>,
    }

    pub(super) fn commands(raw: &str) -> Option<Vec<Command>> {
        serde_json::from_str(raw).or_else(|_| serde_json::from_str(raw).map(|one| vec![one])).ok()
    }

    impl FilePeer {
        pub(super) fn new(raw: &str) -> Option<FilePeer> {
            let events = std::fs::File::create(plx_base::paths::runtime_dir().join("plxnative-spool-events")).ok();
            Some(FilePeer { commands: commands(raw)?.into(), events })
        }
    }

    impl Peer for FilePeer {
        fn next_command(&mut self) -> Option<Command> {
            self.commands.pop_front()
        }

        fn emit(&mut self, event: Event) {
            if let (Some(file), Ok(line)) = (&mut self.events, serde_json::to_string(&event)) {
                let _ = writeln!(file, "{line}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(all(feature = "sim", feature = "play-feed"))]
    #[test]
    fn pages_hide_pointer_on_first_back_and_dpad_arrows_and_ignore_drift() {
        use std::sync::atomic::AtomicBool;
        use std::sync::Arc;
        use plx_ui::consts::{Key, SDLK_DOWN, SDLK_ESCAPE, SDLK_LEFT, SDLK_RIGHT, SDLK_UP};
        let _serial = plx_base::testlock::serial();

        struct StubPages {
            events: Arc<Mutex<Vec<&'static str>>>,
            keys: Arc<Mutex<Vec<(Key, Edge)>>>,
            kbd: Arc<AtomicBool>,
            blocked: Arc<AtomicBool>,
        }
        struct EmptyPeer;
        impl Peer for EmptyPeer {
            fn next_command(&mut self) -> Option<Command> { None }
            fn emit(&mut self, _: Event) {}
        }
        impl Pages for StubPages {
            fn peer(&mut self) -> Box<dyn Peer> { Box::new(EmptyPeer) }
            fn key(&mut self, key: Key, edge: Edge) { self.keys.lock().unwrap().push((key, edge)); }
            fn point(&mut self, _: f32, _: f32, _: PointerEdge) { self.events.lock().unwrap().push("point"); }
            fn wheel(&mut self, _: bool) { self.events.lock().unwrap().push("wheel"); }
            fn text(&mut self, _: Option<&str>) { self.events.lock().unwrap().push("text"); }
            fn keyboard(&self) -> bool { self.kbd.load(Ordering::Relaxed) }
            fn page_input_blocked(&self) -> bool { self.blocked.load(Ordering::Relaxed) }
            fn draw(&mut self) { self.blocked.store(false, Ordering::Relaxed); }
            fn tick(&mut self, _: bool) -> bool { false }
            fn still(&self) -> Option<plx_media::spool::Still> { None }
            fn settled(&self) -> bool { true }
        }

        let events = Arc::new(Mutex::new(Vec::new()));
        let keys = Arc::new(Mutex::new(Vec::new()));
        let kbd = Arc::new(AtomicBool::new(false));
        let (platform, shell) = crate::app::platform::SwapShell::platform();
        let mut app = crate::app::run::lifecycle_rig_support::app_on(platform);
        let blocked = Arc::new(AtomicBool::new(false));
        let mut spool = Start::Pages(Box::new(StubPages {
            events: events.clone(), keys: keys.clone(), kbd: kbd.clone(), blocked: blocked.clone(),
        })).begin();
        spool.launch = None;
        app.spool = Some(spool);

        // A cancelled renderer leaves boot replay and its held keys behind.
        for code in [plx_ui::consts::WCODE_PLAY, plx_ui::consts::WCODE_PLAYPAUSE] {
            let spool = app.spool.as_mut().unwrap();
            spool.launch_input = launch::Input::embedded();
            spool.boot_events.push([0; 128]);
            assert!(draw_pages(&mut app.spool));
            assert!(page_key(&mut app, 0, code, 1));
            assert!(keys.lock().unwrap().is_empty(), "boot replay reached a page");
            app.spool.as_mut().unwrap().boot_events.clear();
            assert!(draw_pages(&mut app.spool));
            for state in [0x101, 0x101, 0] { assert!(page_key(&mut app, 0, code, state)); }
            assert!(keys.lock().unwrap().is_empty());
            assert!(page_key(&mut app, 0, code, 1));
            page_key(&mut app, 0, code, 0);
            assert_eq!(keys.lock().unwrap().len(), 2);
            keys.lock().unwrap().clear();
            let spool = app.spool.as_mut().unwrap();
            spool.phase = Phase::Playing;
            spool.launch_input = launch::Input::embedded();
            assert!(!page_key(&mut app, 0, code, 1));
            assert!(!page_key(&mut app, 0, code, 0));
            app.spool.as_mut().unwrap().show_pages();
        }


        // Reduced motion and renderer cancellation have no GL owner.
        // Boot replay must still wait for an uncovered, interactive draw.
        for sym in [SDLK_RIGHT, SDLK_DOWN, SDLK_UP, SDLK_LEFT, SDLK_ESCAPE, plx_ui::consts::SDLK_RETURN] {
            let spool = app.spool.as_mut().unwrap();
            spool.launch_input = launch::Input::embedded();
            spool.boot_events.push([0; 128]);
            assert!(draw_pages(&mut app.spool));
            assert!(page_key(&mut app, sym, 0, 1));
            assert!(keys.lock().unwrap().is_empty(), "blind navigation reached a page");
            app.spool.as_mut().unwrap().boot_events.clear();
            assert!(draw_pages(&mut app.spool));
            for state in [0x101, 0x101, 0] { assert!(page_key(&mut app, sym, 0, state)); }
            assert!(keys.lock().unwrap().is_empty());
            assert!(page_key(&mut app, sym, 0, 1));
            page_key(&mut app, sym, 0, 0);
            assert_eq!(keys.lock().unwrap().len(), 2);
            keys.lock().unwrap().clear();
        }
        app.spool.as_mut().unwrap().launch_input = launch::Input::embedded();
        assert!(page_point(&mut app, 500., 400., PointerEdge::Move));
        assert!(page_point(&mut app, 500., 400., PointerEdge::Down));
        assert!(page_text(&mut app, "z"));
        app.ptr.last_wheel = super::super::clock::now().wrapping_sub(200);
        assert!(page_wheel(&mut app, -1));
        assert!(draw_pages(&mut app.spool));
        assert!(page_point(&mut app, 510., 400., PointerEdge::Move));
        assert!(page_point(&mut app, 510., 400., PointerEdge::Up));
        assert!(events.lock().unwrap().is_empty());
        assert!(page_point(&mut app, 510., 400., PointerEdge::Down));
        assert!(page_point(&mut app, 510., 400., PointerEdge::Up));
        assert!(page_wheel(&mut app, -1));
        assert!(page_text(&mut app, "z"));
        assert_eq!(*events.lock().unwrap(), ["point", "point", "wheel", "text"]);
        app.spool.as_mut().unwrap().pointer = PagePointer::default();

        let hides_before_back = shell.hides.load(Ordering::Relaxed);
        let back = |app: &mut App| {
            assert!(page_key(app, SDLK_ESCAPE, 0, 1));
            page_key(app, SDLK_ESCAPE, 0, 0);
        };
        back(&mut app);
        assert_eq!(keys.lock().unwrap().len(), 2);
        keys.lock().unwrap().clear();
        assert!(page_point(&mut app, 500., 400., PointerEdge::Move));
        for state in [1, 0x101, 0x101, 0] {
            assert!(page_key(&mut app, SDLK_ESCAPE, 0, state));
        }
        assert_eq!(shell.hides.load(Ordering::Relaxed), hides_before_back + 1);
        assert!(keys.lock().unwrap().is_empty());
        assert!(page_point(&mut app, 502., 402., PointerEdge::Move));
        assert!(app.ptr.cur_hidden);
        back(&mut app);
        assert_eq!(*keys.lock().unwrap(), [(Key::Back, Edge::Down), (Key::Back, Edge::Up)]);
        keys.lock().unwrap().clear();
        for sym in [SDLK_RIGHT, SDLK_DOWN, SDLK_UP, SDLK_LEFT] {
            assert!(page_point(&mut app, 520., 400., PointerEdge::Move));
            assert!(!app.ptr.cur_hidden);
            for state in [1, 0x101, 0] { page_key(&mut app, sym, 0, state); }
            assert!(app.ptr.cur_hidden);
            assert_eq!(keys.lock().unwrap()[1].1, Edge::Repeat);
            keys.lock().unwrap().clear();
            assert!(page_point(&mut app, 600., 400., PointerEdge::Move));
        }
        kbd.store(true, Ordering::Relaxed);
        back(&mut app);
        assert!(app.ptr.cur_hidden);
        assert_eq!(keys.lock().unwrap().len(), 2);
        kbd.store(false, Ordering::Relaxed);
        assert!(page_point(&mut app, 700., 400., PointerEdge::Move));
        page_pointer_hidden(&mut app);
        back(&mut app);
        assert_eq!(keys.lock().unwrap().len(), 4);
        keys.lock().unwrap().clear();
        assert!(page_point(&mut app, 750., 400., PointerEdge::Move));
        app.spool.as_mut().unwrap().phase = Phase::Playing;
        assert!(!page_key(&mut app, SDLK_ESCAPE, 0, 1));
        assert!(!page_point(&mut app, 800., 400., PointerEdge::Move));
        app.spool.as_mut().unwrap().show_pages();
        back(&mut app);
        assert_eq!(keys.lock().unwrap().len(), 2);
        keys.lock().unwrap().clear();

        // Warm return, after launch. Interleaved keys must not turn a raw
        // repeat into a new press once the first page draw has completed.
        use plx_ui::consts::{SDLK_RETURN, WCODE_PLAY, WCODE_PLAYPAUSE, WCODE_EXIT};
        app.spool.as_mut().unwrap().launch_input = launch::Input::default();
        let held = [(SDLK_RETURN, 0), (SDLK_ESCAPE, 0), (SDLK_LEFT, 0), (SDLK_RIGHT, 0),
            (SDLK_UP, 0), (SDLK_DOWN, 0), (0, WCODE_PLAY), (0, WCODE_PLAYPAUSE)];
        blocked.store(true, Ordering::Relaxed);
        for (sym, code) in held {
            for state in [1, 0x101] { assert!(page_key(&mut app, sym, code, state)); }
        }
        assert_eq!(page_key(&mut app, 0, WCODE_EXIT, 1), plx_media::spool::on());
        if plx_media::spool::on() { assert_eq!(ASKED.lock().unwrap().pop(), Some(Ask::Exit)); }
        page_key(&mut app, 0, WCODE_EXIT, 0);
        assert!(draw_pages(&mut app.spool));
        for (sym, code) in held {
            for state in [0x101, 0x101, 0] { assert!(page_key(&mut app, sym, code, state)); }
            assert!(keys.lock().unwrap().is_empty());
            assert!(page_key(&mut app, sym, code, 1));
            page_key(&mut app, sym, code, 0);
            let key = plx_ui::consts::classify(sym, code);
            assert_eq!(*keys.lock().unwrap(), [(key, Edge::Down), (key, Edge::Up)]);
            keys.lock().unwrap().clear();
        }
        blocked.store(true, Ordering::Relaxed);
        app.spool.as_mut().unwrap().phase = Phase::Playing;
        for (sym, code) in held {
            for state in [1, 0x101, 0] { assert!(!page_key(&mut app, sym, code, state)); }
        }
        app.spool.as_mut().unwrap().show_pages();
        assert!(draw_pages(&mut app.spool));

        // A retired media key and a new one can both have symbol zero.
        for skip in [false, true] {
            for (old, fresh) in [(WCODE_PLAY, WCODE_PLAYPAUSE), (WCODE_PLAYPAUSE, WCODE_PLAY)] {
                let spool = app.spool.as_mut().unwrap();
                if skip {
                    spool.launch_input = launch::Input::embedded();
                    spool.launch = Some(launch::Launch::without_gl());
                    assert!(page_key(&mut app, 0, old, 1));
                    assert!(draw_pages(&mut app.spool));
                    app.spool.as_mut().unwrap().launch.as_mut().unwrap().finish_skip();
                } else {
                    spool.phase = Phase::Playing;
                    assert!(!page_key(&mut app, 0, old, 1));
                    app.spool.as_mut().unwrap().show_pages();
                }
                assert!(draw_pages(&mut app.spool));
                assert!(app.spool.as_ref().unwrap().launch.is_none());
                assert!(page_key(&mut app, 0, fresh, 1));
                for state in [0x101, 0] {
                    assert!(page_key(&mut app, 0, old, state));
                    assert!(page_key(&mut app, 0, fresh, 0x101));
                }
                page_key(&mut app, 0, fresh, 0);
                let key = plx_ui::consts::classify(0, fresh);
                let got = std::mem::take(&mut *keys.lock().unwrap());
                assert_eq!(got, [(key, Edge::Down), (key, Edge::Repeat), (key, Edge::Repeat),
                    (key, Edge::Up)], "skip={skip}, fresh={key:?}");
            }
        }

        // Both keys are live. Test both release orders and repeat each
        // surviving key after the other comes up.
        let mut wrong = vec![];
        for a in held {
            for b in held.into_iter().filter(|b| *b != a) {
                for (first, last) in [(b, a), (a, b)] {
                    let mut expected = vec![];
                    for ((sym, code), state, edge) in [
                        (a, 1, Edge::Down), (b, 1, Edge::Down), (first, 0, Edge::Up),
                        (last, 0x101, Edge::Repeat), (last, 0, Edge::Up),
                    ] {
                        page_key(&mut app, sym, code, state);
                        expected.push((plx_ui::consts::classify(sym, code), edge));
                    }
                    let got = std::mem::take(&mut *keys.lock().unwrap());
                    if got != expected { wrong.push((a, b, first, got)); }
                }
            }
        }
        assert!(wrong.is_empty(), "wrong edges: {wrong:?}");

        // A page gesture cannot become a player gesture. Release either
        // key first, with the other still held across the handoff.
        for a in held {
            for b in held.into_iter().filter(|b| *b != a) {
                for (first, last) in [(a, b), (b, a)] {
                    for (sym, code) in [a, b] { assert!(page_key(&mut app, sym, code, 1)); }
                    keys.lock().unwrap().clear();
                    app.spool.as_mut().unwrap().phase = Phase::Playing;
                    assert!(page_key(&mut app, first.0, first.1, 0));
                    assert!(page_key(&mut app, last.0, last.1, 0x101));
                    assert_eq!(route_key(&mut app, first.0, first.1, 0x101), Some(Edge::Down));
                    assert!(page_key(&mut app, last.0, last.1, 0));
                    assert_eq!(route_key(&mut app, first.0, first.1, 0x101), Some(Edge::Repeat));
                    assert_eq!(route_key(&mut app, first.0, first.1, 0), Some(Edge::Up));
                    app.spool.as_mut().unwrap().show_pages();
                    assert!(keys.lock().unwrap().is_empty());
                }
            }
        }

        // No key event between the player's down and the completed page draw.
        // Collect every misrouted key so one failure cannot mask the others.
        let mut leaked = Vec::new();
        for (sym, code) in held {
            let spool = app.spool.as_mut().unwrap();
            spool.phase = Phase::Playing;
            blocked.store(true, Ordering::Relaxed);
            let recovery_back = sym == SDLK_ESCAPE;
            if recovery_back {
                let mut report = Report { id: "film".into(), started: true, ..Report::default() };
                let event = report.fail(Failure::Network, "Lost".into(), false, None, None).unwrap();
                spool.recovery.observe(&report, &event);
                assert!(spool.recovery.covers());
            }
            assert_eq!(page_key(&mut app, sym, code, 1), recovery_back);
            if recovery_back && plx_media::spool::on() {
                assert_eq!(ASKED.lock().unwrap().pop(), Some(Ask::Leave));
            }
            app.spool.as_mut().unwrap().show_pages();
            assert!(draw_pages(&mut app.spool));
            assert!(!blocked.load(Ordering::Relaxed));
            for state in [0x101, 0x101, 0] { page_key(&mut app, sym, code, state); }
            leaked.extend(keys.lock().unwrap().drain(..));
            assert!(page_key(&mut app, sym, code, 1));
            page_key(&mut app, sym, code, 0);
            let key = plx_ui::consts::classify(sym, code);
            assert_eq!(*keys.lock().unwrap(), [(key, Edge::Down), (key, Edge::Up)]);
            keys.lock().unwrap().clear();
        }

        // Some drivers mark the very first down after release as a repeat.
        assert!(page_key(&mut app, SDLK_RETURN, 0, 0x101));
        page_key(&mut app, SDLK_RETURN, 0, 0);
        assert_eq!(*keys.lock().unwrap(), [(Key::Ok, Edge::Down), (Key::Ok, Edge::Up)]);
        keys.lock().unwrap().clear();

        // Even a Back restart timeout cannot transfer a pre-hide press.
        assert!(page_key(&mut app, SDLK_ESCAPE, 0, 1));
        keys.lock().unwrap().clear();
        for event in [0x104, 0x106] {
            app.window_activity.event(event);
            window_visibility(&mut app);
        }
        app.spool.as_mut().unwrap().pointer.last_back = Some(super::super::clock::now()
            .wrapping_sub(plx_appkit::player_hud::SCRUB_REPEAT_RESTART_MS + 1));
        assert!(draw_pages(&mut app.spool));
        for state in [0x101, 0] { page_key(&mut app, SDLK_ESCAPE, 0, state); }
        leaked.extend(keys.lock().unwrap().drain(..));
        back(&mut app);
        assert_eq!(*keys.lock().unwrap(), [(Key::Back, Edge::Down), (Key::Back, Edge::Up)]);
        assert!(leaked.is_empty(), "old presses reached the new page: {leaked:?}");
    }

    #[cfg(all(feature = "sim", feature = "play-feed", feature = "spool-only"))]
    #[test]
    fn recovery_accepts_one_repeat_marked_first_press_after_release() {
        use plx_ui::consts::{Key, SDLK_ESCAPE, SDLK_RETURN, WCODE_STOP};
        use std::sync::atomic::AtomicUsize;
        let _serial = plx_base::testlock::serial();
        assert!(plx_media::spool::on());
        struct Page(Arc<AtomicUsize>);
        struct EmptyPeer;
        impl Peer for EmptyPeer {
            fn next_command(&mut self) -> Option<Command> { None }
            fn emit(&mut self, _: Event) {}
        }
        impl Pages for Page {
            fn peer(&mut self) -> Box<dyn Peer> { Box::new(EmptyPeer) }
            fn key(&mut self, key: Key, edge: Edge) { panic!("leaked {key:?} {edge:?}"); }
            fn retry(&self, _: &Recovery) { self.0.fetch_add(1, Ordering::Relaxed); }
            fn point(&mut self, _: f32, _: f32, _: PointerEdge) {}
            fn wheel(&mut self, _: bool) {}
            fn draw(&mut self) {}
            fn tick(&mut self, _: bool) -> bool { false }
            fn still(&self) -> Option<plx_media::spool::Still> { None }
            fn settled(&self) -> bool { true }
        }
        let mut missed = Vec::new();
        for (sym, code) in [(SDLK_ESCAPE, 0), (0, WCODE_STOP), (SDLK_RETURN, 0)] {
            let retries = Arc::new(AtomicUsize::new(0));
            let (platform, _) = crate::app::platform::SwapShell::platform();
            let mut app = crate::app::run::lifecycle_rig_support::app_on(platform);
            crate::app::bridge::nav_push(&mut app.pages, plx_screens::registry::AppArg::Player);
            crate::app::run::lifecycle_rig_support::frame(&mut app, 16);
            let mut spool = Start::Pages(Box::new(Page(retries.clone()))).begin();
            spool.launch = None;
            spool.launch_input = launch::Input::default();
            spool.phase = Phase::Playing;
            app.spool = Some(spool);
            for state in [1, 0] { assert!(!page_key(&mut app, sym, code, state)); }
            let spool = app.spool.as_mut().unwrap();
            let mut report = Report { id: "film".into(), started: true, ..Report::default() };
            let event = report.fail(Failure::Network, "Lost".into(), false, None, None).unwrap();
            spool.recovery.observe(&report, &event);
            let offer = Recovery { run: 1, origin: "film".into(), order: "film".into(),
                generation: "one".into(), exhausted: true };
            spool.recovery.update("film", Some(&offer));
            assert!(spool.recovery.covers());
            assert!(ASKED.lock().unwrap().is_empty());
            for _ in 0..3 {
                assert!(page_key(&mut app, sym, code, 0x101));
                let asks = ASKED.lock().unwrap();
                let ok = if sym == SDLK_RETURN {
                    asks.is_empty() && retries.load(Ordering::Relaxed) == 1
                } else {
                    asks.as_slice() == [Ask::Leave] && retries.load(Ordering::Relaxed) == 0
                };
                if !ok { missed.push(plx_ui::consts::classify(sym, code)); break; }
            }
            if sym != SDLK_RETURN && !ASKED.lock().unwrap().is_empty() {
                tick(&mut app, 32);
                assert!(app.spool.as_ref().unwrap().pages_in_front());
                assert!(draw_pages(&mut app.spool));
                for state in [0x101, 0] { assert!(page_key(&mut app, sym, code, state)); }
            }
        }
        assert!(missed.is_empty(), "wrong recovery action count for {missed:?}");
    }

    fn order() -> Order {
        match serde_json::from_str(include_str!("../../../../handoff/examples/order.json")).unwrap() {
            Command::Play { order } => *order,
            _ => panic!("the example plays something"),
        }
    }

    #[cfg(feature = "play-feed")]
    fn mount_next(spool: &mut Spool, ps: &mut plx_media::route::PlaybackSession, id: &str,
                  attempt: plx_media::route::RouteStartAttempt, state: PlaybackState) {
        use plx_plex::plex::QueueRow;
        let mut mounted = order();
        mounted.id = id.into();
        mounted.next = Some(Default::default());
        spool.sentence = None;
        spool.phase = Phase::Playing;
        spool.report = Report::new(&mounted);
        spool.report.started = true;
        spool.order = Some(Box::new(mounted));
        ps.begin_attempt_view(attempt, plx_media::player::attempt_view::Backend::Feed);
        plx_media::route::seed_queue_for_test(ps, id, vec![
            QueueRow { rk: id.into(), ..Default::default() },
            QueueRow { rk: format!("{id}:next"), ..Default::default() },
        ], None);
        plx_media::player::swap_state_for_test(ps, state);
    }

    #[cfg(feature = "play-feed")]
    #[test]
    fn confirm_next_requires_the_mounted_attempt_report_and_neighbour() {
        use plx_media::route::RouteStartAttempt as Attempt;
        let _serial = plx_base::testlock::serial();
        let mut spool = Start::Alone.begin();
        let mut ps = plx_media::route::PlaybackSession::default();
        let attempt = Attempt::fixture();
        mount_next(&mut spool, &mut ps, "a", attempt, PlaybackState::Playing);
        assert!(spool.can_confirm_next(&ps, attempt));
        assert!(!spool.can_confirm_next(&ps, Attempt::fixture_n(2)));
        spool.report.started = false;
        assert!(!spool.can_confirm_next(&ps, attempt));
        spool.report.started = true;
        spool.report.failed = true;
        assert!(!spool.can_confirm_next(&ps, attempt));
        spool.report.failed = false;
        spool.coming = Some(Box::new(order()));
        assert!(!spool.can_confirm_next(&ps, attempt));
        spool.coming = None;
        spool.report.id = "b".into();
        assert!(!spool.can_confirm_next(&ps, attempt));
        spool.report.id = "a".into();
        spool.order.as_mut().unwrap().next = None;
        assert!(!spool.can_confirm_next(&ps, attempt));
        mount_next(&mut spool, &mut ps, "a", attempt, PlaybackState::Paused);
        assert!(spool.can_confirm_next(&ps, attempt));
        plx_media::route::seed_queue_for_test(&mut ps, "a", vec![], None);
        assert!(!spool.can_confirm_next(&ps, attempt));
        mount_next(&mut spool, &mut ps, "a", attempt, PlaybackState::Error);
        assert!(!spool.can_confirm_next(&ps, attempt));
    }

    #[cfg(all(feature = "sim", feature = "play-feed"))]
    #[test]
    fn dismiss_next_and_preference_replies_cannot_cross_attempts() {
        use plx_media::route::RouteStartAttempt as Attempt;
        let _serial = plx_base::testlock::serial();
        let (mut app, mut spool, _, _) = shelf_fixture();
        crate::app::bridge::nav_push(&mut app.pages, plx_screens::registry::AppArg::Player);
        crate::app::run::lifecycle_rig_support::frame(&mut app, 16);
        assert!(super::super::bridge::player(&app.pages).is_some());
        let (a, b) = (Attempt::fixture(), Attempt::fixture_n(2));
        let reply = Arc::new(AutoplayReply::new());
        let pending = Arc::downgrade(&reply);
        spool.report.saving = Some((a, reply));
        for state in [PlaybackState::Buffering, PlaybackState::Seeking, PlaybackState::Paused] {
            plx_media::player::swap_state_for_test(&mut app.player.session, state);
            spool.frame(&mut app, 64);
            assert!(pending.upgrade().is_some(), "{state:?}");
        }
        app.player.session.begin_attempt_view(b, plx_media::player::attempt_view::Backend::Feed);
        ASKED.lock().unwrap().push(Ask::DismissNext { attempt: a });
        spool.frame(&mut app, 80);
        assert!(pending.upgrade().is_none());
        assert!(!spool.report.dismissed_next);
        mount_next(&mut spool, &mut app.player.session, "a", b, PlaybackState::Playing);
        ASKED.lock().unwrap().push(Ask::DismissNext { attempt: b });
        spool.frame(&mut app, 96);
        assert!(spool.report.dismissed_next);
        mount_next(&mut spool, &mut app.player.session, "b", a, PlaybackState::Playing);
        assert!(!spool.report.dismissed_next);
    }

    #[cfg(all(feature = "sim", feature = "play-feed"))]
    fn shelf_fixture() -> (App, Spool, ShelfInput, std::sync::mpsc::Receiver<crate::host::ShelfRequest>) {
        use crate::host::ShelfRequest;
        use plx_media::route::RouteStartAttempt as Attempt;
        struct Page(std::sync::mpsc::Sender<ShelfRequest>);
        impl Pages for Page {
            fn peer(&mut self) -> Box<dyn Peer> { unreachable!() }
            fn key(&mut self, _: plx_ui::consts::Key, _: Edge) {}
            fn point(&mut self, _: f32, _: f32, _: PointerEdge) {}
            fn wheel(&mut self, _: bool) {}
            fn tick(&mut self, _: bool) -> bool { false }
            fn draw(&mut self) {}
            fn still(&self) -> Option<plx_media::spool::Still> { None }
            fn settled(&self) -> bool { true }
            fn shelf_available(&self, order: &str) -> Option<crate::host::ShelfKind> {
                match order {
                    "a" => Some(crate::host::ShelfKind::Episodes),
                    "movie" => Some(crate::host::ShelfKind::OnDeck),
                    _ => None,
                }
            }
            fn shelf(&self, request: ShelfRequest) -> bool { self.0.send(request).is_ok() }
        }

        let mut app = crate::app::run::lifecycle_rig_support::app();
        let mut spool = Start::Alone.begin();
        mount_next(&mut spool, &mut app.player.session, "a", Attempt::fixture(), PlaybackState::Paused);
        let handle = spool.shelf_input();
        spool.shelf_tick(&app);
        assert!(handle.open(Attempt::fixture()).is_none());
        let (send, input) = std::sync::mpsc::channel();
        spool.pages = Some(Box::new(Page(send)));
        spool.shelf_tick(&app);
        (app, spool, handle, input)
    }

    #[cfg(all(feature = "sim", feature = "play-feed"))]
    mod detached_shelf;

    #[cfg(all(feature = "sim", feature = "play-feed"))]
    #[test]
    fn shelf_revokes_before_cancel_and_rechecks_after_preparation() {
        use crate::host::{ShelfPick, ShelfReply, ShelfRequest, ShelfRow};
        use plx_media::route::RouteStartAttempt as Attempt;
        let _serial = plx_base::testlock::serial();
        for case in 0..10 {
            let (mut app, mut spool, handle, input) = shelf_fixture();
            let id = handle.open(Attempt::fixture()).unwrap();
            assert!(matches!(handle.view(id), ShelfView::Opening));
            spool.shelf_tick(&app);
            let ShelfRequest::Open { permit, reply, .. } = input.try_recv().unwrap() else { panic!() };
            let rows = vec![ShelfRow { key: 6, main: "Next".into(), sub: String::new() }];
            assert!(reply.try_send(ShelfReply::Ready { id, kind: crate::host::ShelfKind::Episodes, revision: 3, rows }).is_ok());
            spool.shelf_tick(&app);
            let pick = ShelfPick { id, revision: 3, key: 6 };
            assert!(!handle.select(ShelfPick { key: 4, ..pick }));
            assert!(handle.select(pick));
            assert!(!handle.select(pick));
            assert!(matches!(handle.view(id), ShelfView::Preparing));
            spool.shelf_tick(&app);
            assert!(matches!(input.try_recv(), Ok(ShelfRequest::Select(p)) if p == pick));
            let prepared = if case == 3 { ShelfPick { revision: 9, ..pick } } else { pick };
            if case == 4 { drop(reply); } else {
                assert!(reply.try_send(ShelfReply::Prepared(prepared)).is_ok());
            }
            match case {
                0 => { handle.cancel(id); assert!(!permit.live()); }
                1 => mount_next(&mut spool, &mut app.player.session, "a", Attempt::fixture_n(2), PlaybackState::Paused),
                2 => app.runtime.watch_party.driver = crate::app::watch_party::WatchParty::in_room_for_test(),
                5 => { drop(input); spool.shelf_tick(&app); assert!(!permit.live()); continue }
                _ => {}
            }
            spool.shelf_tick(&app);
            if case >= 6 {
                assert!(matches!(input.try_recv(), Ok(ShelfRequest::Commit { pick: p, .. }) if p == pick));
                assert!(permit.live());
                assert!(matches!(handle.view(id), ShelfView::Committing));
                if case == 7 {
                    drop(spool);
                    assert!(!permit.claim());
                    assert!(matches!(handle.view(id), ShelfView::Retired));
                    assert!(handle.open(Attempt::fixture()).is_none());
                    continue
                }
                handle.cancel(crate::host::ShelfId { request: 2, ..id });
                assert!(permit.live());
                match case {
                    8 => mount_next(&mut spool, &mut app.player.session, "a", Attempt::fixture_n(2), PlaybackState::Paused),
                    9 => app.runtime.watch_party.driver = crate::app::watch_party::WatchParty::in_room_for_test(),
                    _ => { handle.cancel(id); assert!(!permit.live()); }
                }
                spool.shelf_tick(&app);
            }
            assert!(!permit.claim());
            assert!(matches!(input.try_recv(), Ok(ShelfRequest::Cancel(cancel)) if cancel == id));
            assert!(matches!(handle.view(id), ShelfView::Retired));
        }
    }

    #[cfg(all(feature = "sim", feature = "play-feed"))]
    #[test]
    fn confirm_next_queued_before_retry_replacement_room_or_refusal_cannot_advance() {
        use crate::app::run::lifecycle_rig_support as rig;
        use plx_media::route::RouteStartAttempt as Attempt;
        let _serial = plx_base::testlock::serial();
        let mut app = rig::app();
        crate::app::bridge::nav_push(&mut app.pages, plx_screens::registry::AppArg::Player);
        rig::frame(&mut app, 16);
        let mut spool = Start::Alone.begin();
        struct Host(std::sync::mpsc::Sender<String>);
        impl Peer for Host {
            fn next_command(&mut self) -> Option<Command> { None }
            fn emit(&mut self, event: Event) {
                if let Event::Wanted { order_id, what: Want::Next, auto: false, .. } = event {
                    self.0.send(order_id).unwrap();
                }
            }
        }
        let (send, received) = std::sync::mpsc::channel();
        spool.peer = Some(Box::new(Host(send)));
        let queue = |attempt| ASKED.lock().unwrap().push(Ask::ConfirmNext { attempt });
        let (a, b) = (Attempt::fixture(), Attempt::fixture_n(2));
        for (id, state) in [("a", PlaybackState::Playing), ("b", PlaybackState::Paused)] {
            mount_next(&mut spool, &mut app.player.session, "a", a, PlaybackState::Playing);
            queue(a);
            mount_next(&mut spool, &mut app.player.session, id, b, state);
            spool.frame(&mut app, 32);
            assert!(received.try_recv().is_err());
            queue(b);
            queue(b);
            spool.frame(&mut app, 48);
            assert_eq!(received.try_iter().collect::<Vec<_>>(), [id]);
            queue(b);
            spool.obey(&mut app, 64, Command::Refused { order_id: id.into(), message: String::new() });
            spool.frame(&mut app, 64);
            assert!(received.try_recv().is_err());
        }
        queue(b);
        app.runtime.watch_party.driver = crate::app::watch_party::WatchParty::in_room_for_test();
        spool.frame(&mut app, 80);
        assert!(received.try_recv().is_err());
        assert!(ASKED.lock().unwrap().is_empty());
    }

    #[test]
    fn a_bad_hevc_access_point_uses_media_recovery_even_after_playback_started() {
        use plx_telemetry::telemetry::classes::DemuxExitClass as Exit;
        let classify = |exit: Exit, surround| demux_failure(Some(exit.latch()), surround)
            .map(|pair| pair.0).unwrap_or_else(|| why(FailureKind::PlaybackInterrupted));
        for surround in [false, true] {
            assert_eq!(classify(Exit::HttpOpenFailed, surround), Failure::Network);
            assert_eq!(classify(Exit::SeekUnavailable, surround), Failure::Position);
            assert_eq!(classify(Exit::NoAudioAu, surround),
                if surround { Failure::Surround } else { Failure::Network });
            assert_eq!(classify(Exit::NoFraming, surround), Failure::Media);
        }
    }

    #[test]
    fn incoming_order_plans_dolby_vision_independently_of_the_last_film() {
        use DolbyVisionMode::{Auto, Off};
        let _guard = plx_base::testlock::serial();
        let mut next = order();
        let settings = |dolby_vision| spool_handoff::Settings { dolby_vision, ..Default::default() };
        let saved = plx_media::route::dolby_vision_mode();
        plx_media::route::restore_dolby_vision_mode(Off);
        plx_media::spool::follow(None);

        next.settings = Some(settings(true));
        let first = order_dolby_vision_mode(&next);
        plx_media::spool::follow(next.settings.clone());
        next.settings = Some(settings(false));
        let off_after_on = order_dolby_vision_mode(&next);
        plx_media::spool::follow(next.settings.clone());
        plx_media::spool::Retirement::default().stop(|| true);
        let retry = order_dolby_vision_mode(&next);
        next.settings = Some(settings(true));
        let on_after_off = order_dolby_vision_mode(&next);
        plx_media::spool::follow(next.settings.clone());
        next.settings = None;
        let inherited_off = order_dolby_vision_mode(&next);
        plx_media::route::restore_dolby_vision_mode(Auto);
        plx_media::spool::follow(Some(settings(false)));
        let inherited_auto = order_dolby_vision_mode(&next);

        plx_media::spool::follow(None);
        plx_media::route::restore_dolby_vision_mode(saved);
        assert_eq!((first, off_after_on, retry, on_after_off), (Auto, Off, Off, Auto));
        assert_eq!((inherited_off, inherited_auto), (Off, Auto));
    }

    fn playing(at_ms: u64) -> Seen {
        Seen { at_ms: Some(at_ms), picture: true, state: Some(State::Playing), ..Seen::default() }
    }

    fn places(events: &[Event]) -> Vec<(State, u64)> {
        events.iter().filter_map(|e| match e {
            Event::Progress { at_ms, state, .. } => Some((*state, *at_ms)),
            _ => None,
        }).collect()
    }

    #[test]
    fn an_unshared_or_rate_press_stays_with_the_player() {
        use super::super::watch_party::Press;
        let mut group = Group::default();
        assert!(!group.route(Press::Play));
        group.order = Some("one".into());
        assert!(!group.route(Press::Rate { permille: 1100 }));
        assert!(group.route(Press::Pause));
        assert!(group.route(Press::Seek { position_ns: 150_000 }));
        assert_eq!(group.presses, [Press::Pause, Press::Seek { position_ns: 150_000 }]);
    }

    #[test]
    fn the_pages_are_told_a_press_its_repeats_and_its_release() {
        let mut input = launch::Input::default();
        let mut all = |keys: &[(u32, u32)]| keys.iter().map(|&(sym, state)|
            input.return_key(plx_ui::consts::classify(sym, 0), state, launch::Owner::Pages)).collect::<Vec<_>>();
        let (down, again, up) = (Some(Edge::Down), Some(Edge::Repeat), Some(Edge::Up));
        assert_eq!(all(&[(13, 1), (13, 0x101), (13, 0x101), (13, 0)]), [down, again, again, up]);
        assert_eq!(all(&[(13, 0), (13, 0x101), (13, 0)]), [None, down, up], "a release of nothing, and a first press marked as a repeat");
        assert_eq!(all(&[(13, 1), (13, 1)]), [down, down], "its release never came");
        assert_eq!(all(&[(14, 1), (13, 0), (14, 0)]), [down, up, up], "each key has its own release");
    }

    #[test]
    fn live_keys_lost_release_and_recovery_handoff() {
        use launch::Owner::{Player, Recovery};
        use plx_ui::consts::Key;
        for key in [Key::Back, Key::Stop, Key::Ok] {
            for (from, to) in [(Player, Recovery), (Recovery, Player)] {
                let mut input = launch::Input::default();
                assert_eq!(input.return_key(key, 1, from), Some(Edge::Down));
                assert_eq!(input.return_key(key, 0x101, to), None);
                assert_eq!(input.return_key(key, 0x101, from), None);
                assert_eq!(input.return_key(key, 1, to), Some(Edge::Down));
                assert_eq!(input.return_key(key, 0x101, to), Some(Edge::Repeat));
                assert_eq!(input.return_key(key, 0, to), Some(Edge::Up));
                assert_eq!(input.return_key(key, 0x101, from), Some(Edge::Down));
            }
        }
    }

    #[test]
    fn the_place_is_the_orders_until_there_is_a_picture() {
        let mut report = Report::new(&order());
        let connecting = Seen { at_ms: Some(0), state: Some(State::Buffering), ..Seen::default() };
        assert_eq!(places(&report.frame(0, &connecting)), [(State::Buffering, 1_800_000)]);
        assert!(report.frame(16, &connecting).is_empty());
        let events = report.frame(32, &playing(1_800_040));
        assert!(matches!(events[0], Event::Started { at_ms: 1_800_040, .. }), "{events:?}");
        assert_eq!(places(&events), [(State::Playing, 1_800_040)]);
    }

    #[test]
    fn a_start_says_where_it_is_and_how_long_each_step_took() {
        let mut report = Report { came: 100, ..Report::new(&order()) };
        assert_eq!(report.loading(300, PlaybackState::Resolving, 0), Loading::Opening);
        assert_eq!(report.loading(500, PlaybackState::Connecting, 0), Loading::Opening);
        assert_eq!(report.loading(900, PlaybackState::Buffering, 0), Loading::Filling(0));
        assert_eq!(report.loading(1100, PlaybackState::Buffering, 400), Loading::Filling(400));
        assert_eq!(report.loading(1300, PlaybackState::Buffering, 1000), Loading::Filling(1000));
        assert_eq!(report.loading(1400, PlaybackState::Buffering, 1000), Loading::Filling(1000));
        let events = report.frame(1600, &playing(1_800_040));
        let Event::Started { took, .. } = &events[0] else { panic!("{events:?}") };
        assert_eq!(*took, Took { asked_ms: 0, open_ms: 800, filled_ms: 1200, picture_ms: 1500 });
    }

    #[test]
    fn progress_comes_at_every_change_and_every_five_seconds_of_playing() {
        let mut report = Report::new(&order());
        report.frame(0, &playing(0));
        assert!(report.frame(4_999, &playing(4_999)).is_empty());
        assert_eq!(places(&report.frame(5_000, &playing(5_000))), [(State::Playing, 5_000)]);
        let paused = |at| Seen { state: Some(State::Paused), ..playing(at) };
        assert_eq!(places(&report.frame(5_016, &paused(5_016))), [(State::Paused, 5_016)], "at once");
        assert!(report.frame(60_000, &paused(5_016)).is_empty());
        assert_eq!(places(&report.frame(60_016, &paused(90_000))), [(State::Paused, 90_000)], "a seek while paused");
        // The player lost its place, as it does in the background.
        let gone = Seen { at_ms: None, state: Some(State::Buffering), ..Seen::default() };
        assert_eq!(places(&report.frame(61_000, &gone)), [(State::Buffering, 90_000)]);
    }

    #[test]
    fn a_queued_audio_reload_cannot_be_acknowledged_by_the_outgoing_frame() {
        for failure in [Some(Failure::Passthrough), Some(Failure::Surround), None] {
            let fail = failure.is_some();
            let mut r = Report::new(&order());
            let mut s = Seen { tracks:r.tracks.clone().unwrap(), ..playing(1) };
            r.frame(0,&s);
            s.tracks.0 = Some("a99".into());
            s.audio_pending = true;
            for state in [State::Playing,State::Paused,State::Buffering] {
                s.state = Some(state);
                assert!(!r.frame(1000,&s).iter().any(|e| matches!(e, Event::Tracks { .. })));
            }
            s.state = Some(State::Paused);
            s.audio_pending = false;
            if let Some(why) = failure { s.failure = Some((why,"unavailable".into())); }
            let events = r.frame(2000,&s);
            assert_eq!(events.iter().any(|e| matches!(e, Event::Tracks { audio:Some(a), .. } if a=="a99")),!fail);
            assert_eq!(events.iter().any(|e| matches!(e, Event::Failed { .. })),fail);
            if fail {
                assert!(matches!(&events[..], [Event::Failed { attempted_audio:Some(id), why, .. }]
                    if id == "a99" && Some(*why) == failure));
            }
        }
    }

    #[test]
    fn automatic_sibling_is_never_saved_even_after_a_subtitle_change() {
        let mut movie = order();
        movie.audio[0].codec = "dts".into();
        let mut report = Report::new(&movie);
        let (chosen, subtitle) = silo::ordered_tracks(&movie);
        let sibling = movie.audio[1].id.clone();
        assert_ne!(chosen.as_ref(), Some(&sibling));
        let mut standalone = Report::new(&movie);
        standalone.planned_audio(Some(sibling.clone()), false);
        report.planned_audio(Some(sibling.clone()), true);
        let mut at = Seen { tracks: (Some(sibling.clone()), subtitle, None), ..playing(1) };
        assert!(standalone.frame(0, &at).iter().any(|e| matches!(e,
            Event::Tracks { audio: Some(a), .. } if a == &sibling)));
        let initial = report.frame(0, &at);
        assert!(initial.iter().any(|e| matches!(e, Event::AudioObserved { audio, .. } if audio == &sibling)));
        assert!(!initial.iter().any(|e| matches!(e, Event::Tracks { .. })));
        assert!(!report.frame(0, &at).iter().any(|e| matches!(e, Event::AudioObserved { .. })));
        at.tracks.1 = Some("s99".into());
        assert!(report.frame(1, &at).iter().any(|e| matches!(e,
            Event::Tracks { audio: None, subtitle: Some(s), .. } if s == "s99")));
        let third = "a99".to_owned();
        assert_ne!(chosen.as_ref(), Some(&third));
        assert_ne!(sibling, third);
        at.tracks.0 = Some(third.clone());
        assert!(report.frame(2, &at).iter().any(|e| matches!(e,
            Event::Tracks { audio: Some(a), .. } if a == &third)));
        assert!(!report.frame(3, &at).iter().any(|e| matches!(e, Event::Tracks { .. })));
    }

    #[test]
    fn decoded_retry_saves_no_track_until_a_later_manual_change() {
        let mut movie = order();
        movie.local_audio = true;
        let mut report = Report::new(&movie);
        let (chosen, subtitle) = silo::ordered_tracks(&movie);
        let at = |audio| Seen { tracks: (audio, subtitle.clone(), None), ..playing(1) };
        assert!(chosen.is_some());
        assert!(!report.frame(0, &at(chosen.clone())).iter().any(|e| matches!(e, Event::Tracks { .. })));
        let other = movie.audio.iter().find(|a| Some(&a.id) != chosen.as_ref()).unwrap().id.clone();
        let changed = at(Some(other.clone()));
        assert!(report.frame(1, &changed).iter().any(|e| matches!(e,
            Event::Tracks { audio: Some(a), .. } if a == &other)));
        assert!(!report.frame(2, &changed).iter().any(|e| matches!(e, Event::Tracks { .. })));
    }

    #[test]
    fn a_track_is_told_when_the_viewer_changed_it_and_it_plays() {
        let mut report = Report::new(&order());
        report.tracks = Some((Some("a1".into()), None, None));
        let with = |audio: &str, state| Seen { tracks: (Some(audio.into()), None, None), state: Some(state), ..playing(1) };
        assert!(!report.frame(0, &with("a1", State::Playing)).iter().any(|e| matches!(e, Event::Tracks { .. })));
        assert!(!report.frame(1, &with("a2", State::Buffering)).iter().any(|e| matches!(e, Event::Tracks { .. })));
        let told = |events: Vec<Event>| events.into_iter().filter(|e| matches!(e, Event::Tracks { audio: Some(a), subtitle: None, .. } if a == "a2")).count();
        assert_eq!(told(report.frame(2, &with("a2", State::Playing))), 1);
        assert_eq!(told(report.frame(3, &with("a2", State::Playing))), 0);
        report.tracks = None; // The web app asked for a track, and gets an answer in any case.
        assert_eq!(told(report.frame(4, &with("a2", State::Playing))), 1);
    }

    #[test]
    fn upper_adjustment_waits_for_matching_tracks_even_while_paused() {
        let mut report = Report::new(&order());
        let mut seen = Seen { tracks: (None, Some("s1".into()), Some("s42".into())),
            state: Some(State::Buffering), ..playing(7) };
        assert!(report.confirmed_pair(&seen).is_none());
        report.frame(1, &seen);
        assert!(report.confirmed_pair(&seen).is_none());
        seen.state = Some(State::Paused);
        assert!(report.confirmed_pair(&seen).is_none());
        let events = report.frame(2, &seen);
        assert!(matches!(events.last(), Some(Event::Tracks { secondary_subtitle: Some(id), .. }) if id == "s42"));
        assert_eq!(report.confirmed_pair(&seen), Some(("s1", "s42")));
        seen.restoring = true;
        assert!(report.confirmed_pair(&seen).is_none());
        seen.restoring = false;
        seen.tracks.2 = Some("s7".into());
        assert!(report.confirmed_pair(&seen).is_none());
        seen.tracks.2 = None;
        report.frame(3, &seen);
        assert!(report.confirmed_pair(&seen).is_none());
        seen.tracks.2 = Some("s42".into());
        report.frame(4, &seen);
        report.failed = true;
        assert!(report.confirmed_pair(&seen).is_none());
    }

    #[test]
    fn pending_secondary_is_neither_a_track_ack_nor_an_off_event() {
        let mut report = Report::new(&order());
        for active in [None, Some("old")] {
            report.tracks = None;
            let mut seen = Seen { restoring: true, tracks: (None, Some("s1".into()), active.map(str::to_owned)),
                state: Some(State::Paused), ..playing(42) };
            assert!(!report.frame(1, &seen).iter().any(|e| matches!(e, Event::Tracks { .. })));
            assert!(report.tracks.is_none());
            seen.restoring = false;
            seen.tracks.2 = Some("s2".into());
            assert!(matches!(report.frame(2, &seen).as_slice(),
                [Event::Tracks { secondary_subtitle: Some(id), .. }] if id == "s2"));
            assert!(report.frame(3, &seen).is_empty());
        }
    }

    #[test]
    fn only_the_secondary_changed_while_paused() {
        let order = order();
        let mut report = Report::new(&order);
        let seen = |second: Option<&str>| Seen {
            tracks: (Some("a1".into()), Some("s1".into()), second.map(str::to_owned)),
            state: Some(State::Paused), ..playing(42)
        };
        report.frame(0, &seen(None));
        let changed = report.frame(1, &seen(Some("s2")));
        assert!(matches!(changed.as_slice(), [Event::Tracks { order_id, subtitle: Some(primary), secondary_subtitle: Some(other), .. }]
            if *order_id == order.id && primary == "s1" && other == "s2"));
        assert!(report.frame(2, &seen(Some("s2"))).is_empty());
        assert!(matches!(report.frame(3, &seen(None)).as_slice(),
            [Event::Tracks { subtitle: Some(primary), secondary_subtitle: None, .. }] if primary == "s1"));
    }

    #[test]
    fn another_track_than_the_ordered_one_is_told_after_the_start() {
        let order = order();
        assert_eq!(silo::ordered_tracks(&order), (Some("a1".into()), Some("s1".into())));
        let with = |audio: &str| Seen { tracks: (Some(audio.into()), Some("s1".into()), None), ..playing(1) };
        let told = |seen| Report::new(&order).frame(0, &seen).iter().map(|e| matches!(e, Event::Tracks { .. })).collect::<Vec<_>>();
        assert_eq!(told(with("a1")), [false, false]);
        assert_eq!(told(with("a2")), [false, false, true]);
    }

    #[test]
    fn a_refused_link_is_asked_for_once_each_time() {
        let mut report = Report::new(&order());
        let refused = Seen { link_refused: true, state: Some(State::Buffering), ..Seen::default() };
        let asked = |events: Vec<Event>| events.iter().filter(|e| matches!(e, Event::Wanted { what: Want::NewLink, reason: None, at_ms: 1_800_000, .. })).count();
        assert_eq!(asked(report.frame(0, &refused)), 1);
        assert_eq!(asked(report.frame(1, &refused)), 0);
        report.link = None; // Renewed, and that one is refused too.
        assert_eq!(asked(report.frame(2, &refused)), 1);
    }

    #[test]
    fn node_loss_requests_one_link_before_or_after_the_first_picture() {
        for started in [false, true] {
            let mut report = Report::new(&order());
            if started { report.frame(0, &playing(7_000)); }
            let seen = Seen { node_lost: true, ..Seen::default() };
            let at = if started { 7_000 } else { 1_800_000 };
            assert!(matches!(&report.frame(1, &seen)[..],
                [Event::Wanted { what: Want::NewLink, reason: Some(LinkReason::NodeLost), at_ms, .. }] if *at_ms == at));
            assert!(report.frame(2, &seen).is_empty());
            let failed = Seen { reopen: true, failure: Some((Failure::Media, "changed".into())), ..seen };
            assert!(matches!(&report.frame(3, &failed)[..],
                [Event::Failed { why: Failure::Network, renewal_rejected: true, at_ms, .. }] if *at_ms == at));
            assert!(report.frame(4, &failed).is_empty());
        }
    }

    #[test]
    fn unconfirmed_seek_is_only_a_retry_target_after_a_picture() {
        for reopen in [false, true] {
            for (started, pending, position, retry) in [
                (false, true, Some(415_123), None),
                (true, false, Some(0), None),
                (true, false, Some(415_123), None),
                (true, true, None, None),
                (true, true, Some(415_123), Some(415_123)),
                (true, true, Some(0), Some(0)),
            ] {
                let expected = if started { 229_000 } else { 1_800_000 };
                let mut report = Report::new(&order());
                if started { report.frame(0, &playing(229_000)); }
                let failed = Seen {
                    at_ms: position, unconfirmed_seek: pending, reopen,
                    failure: Some((Failure::Network, "source failed".into())),
                    ..Seen::default()
                };
                assert_eq!(failed.unconfirmed_seek, pending);
                let events = report.frame(1, &failed);
                assert!(matches!(&events[..], [Event::Failed { at_ms, renewal_rejected, retry_at_ms, .. }]
                    if *at_ms == expected && *retry_at_ms == retry && *renewal_rejected == reopen),
                    "started={started} seek={pending} position={position:?} reopen={reopen} saved={}", report.at_ms);
                assert_eq!(report.at_ms, expected);
                assert!(report.frame(2, &playing(9_000)).is_empty());
                assert!(report.frame(3, &failed).is_empty());
                assert_eq!(report.at_ms, expected);
            }
        }
    }

    #[test]
    fn terminal_errors_keep_the_picture_without_a_reconnect_target() {
        for why in [Failure::Media, Failure::Decoder, Failure::Position, Failure::Passthrough] {
            let mut r = Report::new(&order());
            r.frame(0, &playing(7_000));
            let seen = Seen { failure: Some((why, "failed".into())),
                unconfirmed_seek: true, ..playing(99_000) };
            assert!(matches!(&r.frame(100, &seen)[..],
                [Event::Failed { at_ms: 7_000, retry_at_ms: None, .. }]));
        }
    }

    #[test]
    fn pending_seek_ticks_do_not_move_progress_or_close_before_landing() {
        for target in [0, 99_000, 415_123] {
            let mut r = Report::new(&order());
            r.frame(0, &playing(7_000));
            let jump = Seen {
                state: Some(State::Buffering), picture: false,
                unconfirmed_seek: true, ..playing(target)
            };
            let updates = r.frame(100, &jump);
            assert!(matches!(updates.first(), Some(Event::Progress { at_ms: 7_000, state: State::Buffering, .. })));
            assert_eq!(r.at_ms, 7_000, "Back before the seek completed");
            let second = jump;
            r.frame(600, &second);
            let failure = Seen { failure: Some((Failure::Position, "position".into())), ..second };
            assert!(matches!(&r.frame(700, &failure)[..],
                [Event::Failed { at_ms: 7_000, why: Failure::Position, .. }]));
            assert_eq!(r.at_ms, 7_000);

            let mut r = Report::new(&order());
            r.frame(0, &playing(7_000));
            r.frame(100, &Seen { state: Some(State::Buffering), unconfirmed_seek: true, ..playing(target) });
            let updates = r.frame(600, &playing(target));
            assert!(matches!(updates.first(), Some(Event::Progress { at_ms, state: State::Playing, .. }) if *at_ms == target));
            assert_eq!(r.at_ms, target);
        }
    }

    #[test]
    fn invalid_remux_seek_preserves_the_last_confirmed_picture() {
        let mut report = Report::new(&order());
        report.frame(0, &playing(7_000));
        let bad = Seen { failure: Some((Failure::Position, "position".into())),
            unconfirmed_seek: true, ..playing(99_000) };
        assert!(matches!(&report.frame(1, &bad)[..],
            [Event::Failed { at_ms: 7_000, why: Failure::Position, .. }]));
        assert!(report.frame(2, &bad).is_empty());
    }

    #[test]
    fn a_failure_is_the_last_word_about_an_order() {
        let mut report = Report::new(&order());
        report.frame(0, &playing(7_000));
        let failed = Seen { failure: Some((Failure::Network, "gone".into())), ..playing(0) };
        assert!(matches!(&report.frame(1, &failed)[..], [Event::Failed { at_ms: 7_000, why: Failure::Network, renewal_rejected: false, .. }]));
        assert!(report.frame(2, &failed).is_empty() && report.frame(9_000, &playing(1)).is_empty());
    }

    #[test]
    fn only_a_dispatched_automatic_intro_returns_to_its_marker_start() {
        use spool_handoff::MarkerKind::{Intro, Credits, Recap};
        let m = Marker { kind: Intro, start_ms: 230, end_ms: 5_000, auto_skip: true };
        assert_eq!(intro_origin(m, 1, 2), Some(230_000_000));
        assert_eq!(intro_origin(m, 1, 1), None);
        for other in [Marker { kind: Recap, ..m }, Marker { kind: Credits, ..m },
            Marker { auto_skip: false, ..m }, Marker { start_ms: u64::MAX, ..m }] {
            assert_eq!(intro_origin(other, 1, 2), None);
        }
    }

    #[test]
    fn a_part_is_skipped_once_and_not_when_the_viewer_goes_back_into_it() {
        let part = |start_ms, end_ms, auto_skip| Marker { kind: spool_handoff::MarkerKind::Intro, start_ms, end_ms, auto_skip };
        let parts = [part(0, 9_000, true), part(9_000, 50_000, true), part(60_000, 70_000, false)];
        let mut skips = Skips::default();
        assert_eq!(skips.frame(&parts, 40, true), Some(0), "from the very start");
        assert_eq!(skips.frame(&parts, 9_000, false), None, "the seek is on its way");
        assert_eq!(skips.frame(&parts, 8_200, true), None, "it lands on a whole picture before the place");
        assert_eq!(skips.frame(&parts, 9_010, true), Some(1));
        assert_eq!(skips.frame(&parts, 51_000, true), None);
        assert_eq!(skips.frame(&parts, 20_000, true), None, "skipped once");
        assert_eq!(skips.frame(&parts, 60_500, true), None, "only a button");

        let mut resumed = Skips::default();
        assert_eq!(resumed.frame(&parts, 80_000, true), None);
        assert_eq!(resumed.frame(&parts, 10_000, false), None, "back on purpose");
        assert_eq!(resumed.frame(&parts, 8_500, true), None);
        assert_eq!(resumed.frame(&parts, 10_100, true), None);

        let mut forward = Skips::default();
        assert_eq!(forward.frame(&parts[1..], 40, true), None);
        assert_eq!(forward.frame(&parts[1..], 20_000, false), None);
        assert_eq!(forward.frame(&parts[1..], 18_500, true), Some(0), "a seek forward is no wish to see it");
    }

    #[cfg(all(feature = "sim", feature = "play-feed"))]
    #[test]
    fn saved_replacement_checks_local_selection_before_dismissal_is_reported() {
        let _serial = plx_base::testlock::serial();
        let mut app = crate::app::run::lifecycle_rig_support::app();
        for changed in [false, true] {
            let mut spool = Start::Alone.begin();
            let mut film = order();
            film.caption_tools = Some(spool_handoff::CaptionMenu {
                revision: 1, title: "Captions".into(), rows: vec![],
            });
            let id = film.id.clone();
            spool.phase = Phase::Playing;
            spool.sentence = None;
            spool.report = Report::new(&film);
            spool.report.started = true;
            plx_media::spool::open(&film);
            spool.order = Some(Box::new(film));
            let replace = |order_id: String, epoch| {
                let mut next = order();
                next.id = "saved".into();
                next.selected_audio = None;
                Command::PlaySaved { order_id, epoch, order: Box::new(next), paused: true }
            };
            spool.obey(&mut app, 1, replace("other".into(), 0));
            spool.obey(&mut app, 2, replace(id.clone(), 1));
            let mut wrong = replace(id.clone(), 0);
            if let Command::PlaySaved { order, .. } = &mut wrong { order.selected_audio = Some("different".into()); }
            spool.obey(&mut app, 2, wrong);
            assert!(spool.coming.is_none() && spool.later.is_empty());
            if changed { plx_media::spool::dismiss_captions(); }
            // The very next beat is processing host replies. No caption_event
            // has yet transmitted this selection to the host.
            spool.obey(&mut app, 3, replace(id.clone(), 0));
            if changed {
                assert!(spool.coming.is_none() && spool.later.is_empty());
                assert!(matches!(plx_media::spool::caption_event(&id, 1),
                    Some(Event::CaptionDismissed { epoch: 1, .. })));
            } else {
                assert_eq!(spool.coming.as_ref().unwrap().id, "saved");
                assert!(matches!(spool.later.as_slice(), [Command::Pause]));
            }
            assert!(spool.retiring.stop(|| true));
        }
    }

    #[cfg(all(feature = "sim", feature = "play-feed"))]
    #[test]
    fn phone_pick_keeps_the_live_skip_back_subtitle_only_on_explicit_selection() {
        use plx_data::metadata::{PlayingItem, Stream};
        use plx_data::stores::metadata::MetadataCmd;
        let _serial = plx_base::testlock::serial();
        let mut app = crate::app::run::lifecycle_rig_support::app();
        let mut spool = Start::Alone.begin();
        let mut film = order();
        film.selected_subtitle = None;
        let words = film.settings.as_ref().unwrap().skip_back_subtitle.clone().unwrap();
        let sid = 10_002;
        assert_eq!(silo::subtitle_name(&film, sid).as_ref(), Some(&words));
        let item = PlayingItem::with_subs(vec![Stream {
            id: sid, external: true, codec: "subrip".into(), key: "fixture".into(), ..Default::default()
        }]);
        spool.phase = Phase::Playing;
        spool.sentence = None;
        spool.report = Report::new(&film);
        spool.report.started = true;
        let id = film.id.clone();
        spool.order = Some(Box::new(film));
        plx_media::route::set_subtitle(&mut app.player.session, sid);
        let temporary = || {
            let mut r = Replay::default();
            assert!(!r.frame(100_000, true));
            assert!(r.frame(90_000, true));
            r.shows = Some((None, words.clone()));
            r
        };
        let pick = |order_id: &str, subtitle: Option<String>, secondary_subtitle: Option<String>| Command::Tracks {
            order_id: order_id.into(), audio: Some("a1".into()), subtitle, secondary_subtitle,
        };

        // The same command for an old film or with a second track cannot claim this replay.
        spool.replay = temporary();
        spool.obey(&mut app, 1, pick("previous", Some(words.clone()), None));
        assert!(spool.replay.shows.is_some());
        spool.obey(&mut app, 2, pick(&id, Some(words.clone()), Some("s1".into())));
        assert!(spool.replay.shows.is_some());
        assert_eq!(spool.replay.shows.as_ref().unwrap().0, None);
        spool.report.told = Some((2, 100_000, State::Playing));
        spool.report.at_ms = 102_000;
        spool.replay(&mut app, None);
        assert!(spool.replay.shows.is_none(), "normal expiry consumed the pending restore");

        spool.replay = temporary();
        spool.obey(&mut app, 3, pick(&id, None, None));
        assert!(spool.replay.shows.is_some(), "audio alone did not adopt the temporary text");

        plx_media::route::set_subtitle(&mut app.player.session, sid);
        spool.replay = temporary();
        assert!(app.runtime.bridge(&mut app.bridge).metadata_run(MetadataCmd::InstallPlaying(Some(item))));
        plx_media::spool::open(spool.order.as_deref().unwrap());
        plx_media::spool::temporary_subtitle(&id, true);
        spool.obey(&mut app, 4, Command::Tracks {
            order_id: id, audio: None, subtitle: Some(words.clone()), secondary_subtitle: None,
        });
        assert!(spool.retiring.stop(|| true));
        assert!(spool.replay.shows.is_none(), "no deferred return to Off");
        spool.replay(&mut app, Some(words.clone()));
        assert_eq!(plx_media::route::cur_sub_sid(&app.player.session), sid);
        assert!(spool.report.tracks.is_none(), "the next observation reports the viewer's choice");
    }

    #[test]
    fn a_short_skip_back_shows_the_words_until_the_place_it_came_from() {
        let mut replay = Replay::default();
        let mut at = |at_ms, steady| replay.frame(at_ms, steady);
        assert!(!at(100_000, true));
        assert!(!at(98_500, true), "a picture that begins a little earlier");
        assert!(!at(100_000, true));
        assert!(at(90_000, false), "at once, while it seeks");
        assert!(at(88_500, true));
        assert!(at(80_000, false), "a second skip adds up");
        assert!(at(80_000, true));
        for ms in (80_500..101_900).step_by(500) {
            assert!(at(ms, true), "{ms}");
        }
        assert!(!at(102_000, true));
        assert!(!at(60_000, false), "too far back for that");
        assert!(!at(60_000, true));
        assert!(at(50_000, true));
        assert!(!at(80_000, false), "forward ends it");
    }

    #[test]
    fn a_wish_waits_for_its_answer() {
        let mut report = Report::new(&order());
        assert!(matches!(report.want(0, Want::Next, true), Some(Event::Wanted { auto: true, .. })));
        assert!(report.want(50, Want::Next, true).is_none());
        assert!(matches!(report.want(60, Want::Next, false), Some(Event::Wanted { auto: false, .. })), "the viewer doesn't wait for the countdown");
        assert!(report.want(100, Want::Next, false).is_none() && report.want(100, Want::Next, true).is_none());
        assert!(report.want(200, Want::Previous, false).is_some());
        assert!(report.want(200 + WISH_MS, Want::Previous, false).is_some());
    }

    #[test]
    fn only_spools_own_launch_parameters_turn_it_on() {
        let launch = read_launch(r#"{"event":"launch","parameters":{"spool":{"v":1,"nonce":"ab","new":1}}}"#).unwrap().unwrap();
        assert_eq!((launch.v, launch.nonce.0.as_str()), (1, "ab"));
        assert!(read_launch(r#"{"parameters":{"spool":{"v":"x"}}}"#).unwrap().is_err());
        assert!(read_launch(r#"{"parameters":{"plex":{"ratingKey":"1"}}}"#).is_none());
        assert!(read_launch(r#"{"parameters":{}}"#).is_none() && read_launch("nonsense").is_none());
    }

    #[cfg(feature = "devtriggers")]
    #[test]
    fn a_file_holds_one_command_or_several() {
        assert_eq!(file_peer::commands(r#"{"do":"pause"}"#), Some(vec![Command::Pause]));
        assert_eq!(file_peer::commands(r#"[{"do":"pause"},{"do":"stop"}]"#), Some(vec![Command::Pause, Command::Stop]));
        assert_eq!(file_peer::commands("[1]"), None);
    }
}

#[cfg(all(test, feature = "sim", feature = "play-feed"))]
pub(in crate::app) mod rc22_help {
    use super::*;
    pub(in crate::app) fn playing(app: &mut App) { app.spool.as_mut().unwrap().phase = Phase::Playing; }
    pub(in crate::app) fn film_over(app: &mut App) { app.spool.as_mut().unwrap().show_pages(); }
}
