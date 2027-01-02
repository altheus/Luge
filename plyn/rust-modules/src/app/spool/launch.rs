//! The window owner draws startup while Home and sign-in load in parallel.
//! Once the first page has painted it stays live under the entire fade.
use super::super::{events::{decode_host_event, HostEvent, Lifecycle, PointerEdge}, platform::{Platform, Surface}};
use super::{damage, App, Pages, Spool};
use plx_gfx::launch::Renderer;
use plx_ui::consts::Key;
use std::time::{Duration, Instant};

const START: Duration = Duration::from_millis(95);
const EXIT: f32 = 840.;
const FADE_AT: Duration = Duration::from_millis(1220);
const STEP: Duration = Duration::from_millis(34);
const STEADY: u8 = 3;
const SETTLE: Duration = Duration::from_millis(300);
const POSTERS: Duration = Duration::from_millis(180);
const FADE: Duration = Duration::from_millis(160);
const LATE: Duration = Duration::from_millis(40);
const LIMIT: Duration = Duration::from_millis(5000);
const RUN_LIMIT: Duration = Duration::from_millis(2500);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Paint {
    Prepare,
    Rehearse,
    Covered,
    Fade { hide_loading: bool },
    Clear,
}

#[derive(Clone, Copy, Default)]
enum Phase {
    #[default]
    Hold,
    Run { began: Duration },
    Fade { elapsed: Duration, moving: bool, hide_loading: bool },
}

struct Timeline {
    phase: Phase,
    clock: Duration,
    last: Option<Duration>,
    painted: Option<Duration>,
    settling: Option<Duration>,
    rehearsed: bool,
    steady: u8,
    skipped: bool,
    frames: u32,
    stalls: u32,
    worst: Duration,
}

impl Default for Timeline {
    fn default() -> Self {
        Self {
            phase: Phase::Hold, clock: START, last: None, painted: None, settling: None,
            rehearsed: false, steady: 0, skipped: false, frames: 0, stalls: 0, worst: Duration::ZERO,
        }
    }
}

impl Timeline {
    fn frame(&mut self, now: Duration, usable: bool, painted: bool, posters: bool) -> Paint {
        let gap = self.last.replace(now).map_or(Duration::ZERO, |last| now - last);
        self.worst = self.worst.max(gap);
        self.stalls += u32::from(gap > STEP);
        self.frames += 1;

        match &mut self.phase {
            Phase::Hold if self.skipped || (!usable && now >= LIMIT) => {
                self.fade(false, !usable && !painted, Duration::ZERO)
            }
            Phase::Hold => {
                if !usable || !painted {
                    if !usable { self.settling = None; }
                    self.rehearsed = false;
                    self.steady = 0;
                    return Paint::Prepare;
                }
                let first = *self.painted.get_or_insert(now);
                if self.settling.is_none() && !posters && now - first < POSTERS {
                    return Paint::Prepare;
                }
                let settling = *self.settling.get_or_insert(now);
                self.steady = if self.rehearsed && gap <= STEP { self.steady + 1 } else { 0 };
                self.rehearsed = true;
                if self.steady < STEADY && now - settling < SETTLE {
                    return Paint::Rehearse;
                }

                self.phase = Phase::Run { began: now };
                self.frames = 1;
                self.stalls = 0;
                self.worst = Duration::ZERO;
                Paint::Covered
            }
            Phase::Run { began } => {
                self.clock += gap.min(STEP);
                if self.skipped || now - *began >= RUN_LIMIT {
                    self.fade(true, false, Duration::ZERO)
                } else if self.clock >= FADE_AT {
                    self.fade(true, false, self.clock - FADE_AT)
                } else {
                    Paint::Covered
                }
            }
            Phase::Fade { elapsed, moving, hide_loading } => {
                if *moving { self.clock += gap.min(STEP); }
                *elapsed += gap.min(LATE);
                if *elapsed >= FADE { Paint::Clear }
                else { Paint::Fade { hide_loading: *hide_loading } }
            }
        }
    }

    fn fade(&mut self, moving: bool, hide_loading: bool, elapsed: Duration) -> Paint {
        self.phase = Phase::Fade { elapsed, moving, hide_loading };
        Paint::Fade { hide_loading }
    }

    fn opacity(&self) -> f32 {
        let Phase::Fade { elapsed, .. } = self.phase else { return 1. };
        let t = (elapsed.as_secs_f32() / FADE.as_secs_f32()).min(1.);
        1. - t * t * (3. - 2. * t)
    }

    fn mark(&self, pages: &mut Option<Box<dyn Pages>>, phase: &'static str) {
        if let Some(p) = pages.as_mut() {
            p.launch_marker(phase, self.frames, self.stalls, self.worst.as_millis() as u32);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Owner { Pages, Player, Recovery, Retired }

/// Keep activation suppression independent of GL lifetime. A lifecycle event
/// or a failed draw can destroy the renderer before SDL replays the boot queue.
#[derive(Default)]
pub(super) struct Input {
    pub(super) before_page: bool,
    pointer: bool,
    // Physical presses outlive the page repeat and pointer state.
    held_keys: Vec<(Key, Owner)>,
}

impl Input {
    pub(super) fn embedded() -> Self {
        Self { before_page: true, ..Self::default() }
    }

    pub(super) fn retire_keys(&mut self) {
        for (_, owner) in &mut self.held_keys { *owner = Owner::Retired; }
    }

    // Only the owner of the down can receive repeats or the release. Once
    // ownership changes, even returning to that owner cannot revive a hold.
    pub(super) fn return_key(&mut self, key: Key, state: u32, owner: Owner) -> Option<super::Edge> {
        use super::Edge;
        let down = state & 0xff == 1;
        if key == Key::Exit { return Some(if down { Edge::Down } else { Edge::Up }) }
        let live = owner != Owner::Retired;
        if let Some(i) = self.held_keys.iter().position(|(k, _)| *k == key) {
            if !down { return (self.held_keys.swap_remove(i).1 == owner && live).then_some(Edge::Up) }
            let previous = &mut self.held_keys[i].1;
            if state & 0x100 != 0 {
                if *previous != owner { *previous = Owner::Retired; }
                return (*previous != Owner::Retired).then_some(Edge::Repeat)
            }
            // An unmarked down replaces a press whose release was lost.
            *previous = owner;
        } else {
            if !down { return None }
            self.held_keys.push((key, owner));
        }
        live.then_some(Edge::Down)
    }

    pub(super) fn pointer(&mut self, edge: PointerEdge, blocked: bool) -> bool {
        match edge {
            PointerEdge::Down => { self.pointer = blocked; blocked }
            PointerEdge::Up => std::mem::take(&mut self.pointer) || blocked,
            PointerEdge::Move => self.pointer || blocked,
        }
    }
}

const BOOT_LIMIT: usize = 128;

pub(super) struct Launch {
    #[cfg(not(test))]
    renderer: Renderer,
    #[cfg(test)]
    renderer: Option<Renderer>,
    submitted: bool,
    start: Option<Instant>,
    timeline: Timeline,
}

impl Launch {
    pub(super) fn skip(&mut self) { self.timeline.skipped = true; }

    pub(super) fn begin_frame(&mut self, pages: &mut dyn Pages) -> Paint {
        let now = Instant::now();
        let start = *self.start.get_or_insert(now);
        // Once moving, neither new page readiness nor picture readiness can
        // change the sequence. In particular launch_ready can touch the queue.
        let (usable, painted, posters) = if matches!(self.timeline.phase, Phase::Hold) {
            let painted = pages.launch_accepts_input();
            (pages.launch_usable(), painted, painted && pages.launch_ready())
        } else {
            (true, true, true)
        };
        self.timeline.frame(now - start, usable, painted, posters)
    }

    pub(super) fn prepared(&mut self, pages: &dyn Pages) {
        if pages.launch_accepts_input() {
            if let Some(start) = self.start {
                self.timeline.painted.get_or_insert_with(|| start.elapsed());
            }
        }
    }

    fn draw(&mut self, opacity: f32) -> bool {
        let ms = (self.timeline.clock.as_secs_f64() * 1000.) as f32;
        let (x, y, w, h) = plx_base::surface::viewport();
        #[cfg(not(test))]
        let renderer = &mut self.renderer;
        #[cfg(test)]
        let renderer = self.renderer.as_mut().expect("drawing requires GL");
        renderer.draw(ms, EXIT, opacity, w + 2 * x, h + 2 * y)
    }
}

impl Spool {
    pub(super) fn page_input_blocked(&self) -> bool {
        self.pages_in_front() && (self.launch_input.before_page || self.launch.is_some()
            || self.pages.as_ref().is_some_and(|p| p.page_input_blocked()))
    }

    pub(in crate::app) fn embedded(&self) -> bool {
        self.pages.is_some()
    }

    pub(in crate::app) fn begin_launch(&mut self) {
        if self.embedded() && !plx_base::motion::reduced() {
            self.launch = Renderer::new().map(|renderer| Launch {
                #[cfg(not(test))]
                renderer,
                #[cfg(test)]
                renderer: Some(renderer),
                submitted: false, start: None, timeline: Timeline::default(),
            });
        }
    }

    pub(super) fn end_launch(&mut self, launch: &Launch, reason: &'static str) {
        if let Some(pages) = self.pages.as_mut() { pages.launch_clear(); }
        launch.timeline.mark(&mut self.pages, reason);
    }

    /// Submit one still, then keep polling for Skip and lifecycle events
    /// between links. No swaps or sample draws interrupt program setup.
    pub(in crate::app) fn progress(&mut self, platform: &Platform, surface: &dyn Surface) {
        let Some(mut launch) = self.launch.take() else { return };
        let mut bytes = [0; 128];
        while self.boot_events.len() < BOOT_LIMIT && surface.poll(&mut bytes) {
            self.boot_events.push(bytes);
            match decode_host_event(platform.shell.sdl().flavor, &bytes) {
                Some(HostEvent::Quit | HostEvent::Lifecycle(Lifecycle::WillBackground | Lifecycle::DidBackground)) => {
                    self.end_launch(&launch, "cancel");
                    return;
                }
                Some(HostEvent::Key(key)) if key.state() & 0xff == 1 => {
                    let pair = key.pair();
                    if plx_ui::consts::classify(pair.sym, pair.wcode) != plx_ui::consts::Key::PointerHidden {
                        launch.skip();
                    }
                }
                Some(HostEvent::Pointer { edge: PointerEdge::Down, .. }) => launch.skip(),
                _ => {}
            }
        }
        // The next unread edge may hide or destroy the window. Resume event
        // processing in the main loop, without presenting another boot frame.
        if self.boot_events.len() >= BOOT_LIMIT {
            self.end_launch(&launch, "cancel");
            return;
        }
        if !launch.submitted {
            if !launch.draw(1.) {
                self.end_launch(&launch, "cancel");
                return;
            }
            (platform.shell.frame().present.before_swap)();
            surface.swap();
            launch.submitted = true;
            if let Some(pages) = self.pages.as_mut() { pages.launch_presented(); }
        }
        self.launch = Some(launch);
    }
}

pub(in crate::app) fn cancel(app: &mut App) {
    if let Some(spool) = app.spool.as_mut() {
        if let Some(launch) = spool.launch.take() {
            spool.end_launch(&launch, "cancel");
            damage(app);
        }
    }
}

pub(in crate::app) fn uncovered(spool: &Spool) -> bool {
    spool.launch.is_none() && !spool.launch_input.before_page && spool.pages_in_front()
}

pub(super) fn needs_frame(spool: &Spool) -> bool {
    spool.launch.is_some()
}

pub(in crate::app) fn overlay(app: &mut App) {
    let Some(spool) = app.spool.as_mut() else { return };
    let Some(mut launch) = spool.launch.take() else { return };
    if !spool.pages_in_front() || app.player.video_plane_bound || plx_base::motion::reduced() {
        spool.end_launch(&launch, "cancel");
        return;
    }
    // The swap or the software pacer times this frame. Waiting here as well would miss refreshes.
    let opacity = launch.timeline.opacity();
    if !launch.draw(opacity) {
        spool.end_launch(&launch, "cancel");
        damage(app);
        return;
    }
    spool.launch = Some(launch);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(all(feature = "sim", feature = "play-feed"))]
    impl Launch {
        pub(in crate::app::spool) fn without_gl() -> Self {
            Self { renderer: None, submitted: false, start: None, timeline: Timeline::default() }
        }

        pub(in crate::app::spool) fn finish_skip(&mut self) {
            assert!(self.timeline.skipped);
            let Phase::Fade { elapsed, .. } = &mut self.timeline.phase else { panic!("expected Skip fade") };
            *elapsed = FADE;
        }
    }

    impl Input {
        fn key(&mut self, key: Key, state: u32, blocked: bool) -> Option<super::super::Edge> {
            self.return_key(key, state, if blocked { Owner::Retired } else { Owner::Pages })
        }

        fn ok(&mut self, state: u32, covered: bool) -> bool {
            self.key(Key::Ok, state, covered || self.before_page).is_none()
        }
    }

    #[test]
    fn held_navigation_and_media_survive_cover_and_cancellation_but_exit_passes() {
        let mut input = Input::default();
        let keys = [Key::Play, Key::PlayPause, Key::Ok, Key::Back, Key::Right { alt: false },
            Key::Left { alt: true }, Key::Up, Key::Down, Key::Other];
        assert_eq!(input.key(Key::Exit, 1, true), Some(super::super::Edge::Down));
        for key in keys { assert!(input.key(key, 1, true).is_none()); }
        for key in keys {
            assert!(input.key(key, 0x101, false).is_none());
            assert!(input.key(key, 0, false).is_none());
            assert_eq!(input.key(key, 1, false), Some(super::super::Edge::Down));
        }
    }

    #[test]
    fn embedded_page_guards_a_held_press_without_any_renderer() {
        let mut keys = Input::embedded();
        assert!(keys.ok(1, false));
        // A non-interactive first draw does not arm a future button.
        assert!(keys.ok(0x101, false));
        keys.before_page = false;
        assert!(keys.ok(0x101, false));
        assert!(keys.ok(0, false));
        assert!(!keys.ok(1, false));
        assert!(!keys.ok(0, false));
        assert!(!Input::default().ok(1, false));
    }

    #[test]
    fn cancelled_boot_still_swallows_blind_ok_repeats_and_release() {
        let mut keys = Input { before_page: true, ..Input::default() };
        // At replay the GL owner can already be gone after WillBackground.
        assert!(keys.ok(1, false));
        keys.before_page = false;
        assert!(keys.ok(0x101, false));
        assert!(keys.ok(0, false));
        assert!(!keys.ok(1, false));
        assert!(!keys.ok(0, false));
        assert!(keys.ok(1, true));
        assert!(!keys.ok(1, false)); // a genuinely new press after a lost Up
    }

    #[test]
    fn pointer_release_after_a_failed_draw_cannot_activate_a_card() {
        let mut keys = Input { before_page: true, ..Input::default() };
        assert!(keys.pointer(PointerEdge::Move, true));
        assert!(keys.pointer(PointerEdge::Down, true));
        keys.before_page = false;
        assert!(keys.pointer(PointerEdge::Up, false));
        assert!(!keys.pointer(PointerEdge::Down, false));
        assert!(!keys.pointer(PointerEdge::Up, false));
        assert!(keys.pointer(PointerEdge::Down, true));
        assert!(keys.pointer(PointerEdge::Up, false));
    }

    fn ms(ms: u64) -> Duration { Duration::from_millis(ms) }

    fn home(t: &mut Timeline, now: u64) -> Paint {
        t.frame(ms(now), true, true, true)
    }

    fn running() -> Timeline {
        let mut t = Timeline::default();
        for now in [0, 20, 40] { assert_eq!(home(&mut t, now), Paint::Rehearse); }
        assert_eq!(home(&mut t, 60), Paint::Covered);
        assert_eq!(t.clock, START);
        t
    }

    #[test]
    fn opening_clock_matches_each_steady_refresh_period() {
        for step in [8, 17, 20, 33] {
            let mut t = running();
            for elapsed in (step..=1285 + step).step_by(step as usize) {
                let paint = home(&mut t, 60 + elapsed);
                assert_eq!(t.clock, START + ms(elapsed));
                assert_eq!(paint, match elapsed {
                    0..1125 => Paint::Covered,
                    1125..1285 => Paint::Fade { hide_loading: false },
                    _ => Paint::Clear,
                });
                if paint == Paint::Clear { break; }
            }
        }
    }

    #[test]
    fn slow_graphics_do_not_spend_the_live_wait_and_late_home_runs_in_full() {
        let boot = ms(2400);
        let mut t = Timeline::default();
        for wall in [2400, 4100, 6399] {
            assert_eq!(t.frame(ms(wall) - boot, false, false, false), Paint::Prepare);
            assert_eq!(t.clock, START);
            assert_eq!(t.opacity(), 1.);
        }
        for now in [4000, 4017, 4034] { assert_eq!(home(&mut t, now), Paint::Rehearse); }
        assert_eq!(home(&mut t, 4051), Paint::Covered);
        assert_eq!(t.clock, START);
        for elapsed in 1..1125 { assert_eq!(home(&mut t, 4051 + elapsed), Paint::Covered); }
        assert_eq!(home(&mut t, 5176), Paint::Fade { hide_loading: false });
    }

    #[test]
    fn no_page_fades_the_held_word_before_loading_text_can_be_painted() {
        let mut t = Timeline::default();
        for now in [0, 1700, 4999] {
            assert_eq!(t.frame(ms(now), false, false, false), Paint::Prepare);
            assert_eq!(t.clock, START);
        }
        for elapsed in (0..160).step_by(20) {
            assert_eq!(t.frame(ms(5000 + elapsed), false, false, false), Paint::Fade { hide_loading: true });
            assert_eq!(t.clock, START);
        }
        assert_eq!(t.frame(ms(5160), false, false, false), Paint::Clear);
        assert_eq!(t.opacity(), 0.);
    }

    #[test]
    fn opening_waits_for_appearance_even_when_home_and_posters_have_painted() {
        let mut t = Timeline::default();
        for now in [0, 20, 40, 60, 180, 480, 3990] {
            assert_eq!(t.frame(ms(now), false, true, true), Paint::Prepare);
            assert_eq!(t.clock, START);
        }
        for now in [4000, 4020, 4040] { assert_eq!(home(&mut t, now), Paint::Rehearse); }
        assert_eq!(home(&mut t, 4060), Paint::Covered);
    }

    #[test]
    fn appearance_wait_reveals_painted_home_on_deadline_or_skip() {
        for skip in [false, true] {
            let mut t = Timeline::default();
            let reveal = if skip { 200 } else { 5000 };
            for now in [0, 20, 40, 60, reveal - 1] {
                assert_eq!(t.frame(ms(now), false, true, true), Paint::Prepare);
            }
            t.skipped = skip;
            for elapsed in (0..160).step_by(20) {
                assert_eq!(t.frame(ms(reveal + elapsed), false, true, true), Paint::Fade { hide_loading: false });
                assert_eq!(t.clock, START);
            }
            assert_eq!(t.frame(ms(reveal + 160), false, true, true), Paint::Clear);
        }
    }

    #[test]
    fn poster_deadline_and_settle_deadline_are_independent() {
        let mut t = Timeline::default();
        assert_eq!(t.frame(ms(4900), true, true, false), Paint::Prepare);
        assert_eq!(t.frame(ms(5079), true, true, false), Paint::Prepare);
        assert_eq!(t.frame(ms(5080), true, true, false), Paint::Rehearse);
        for now in [5140, 5220, 5319, 5379] {
            assert_eq!(t.frame(ms(now), true, true, false), Paint::Rehearse);
            assert_eq!(t.clock, START);
        }
        assert_eq!(t.frame(ms(5380), true, true, false), Paint::Covered);
        assert_eq!(t.clock, START);
    }

    #[test]
    fn ready_posters_start_rehearsal_without_waiting_out_the_grace() {
        let mut t = Timeline::default();
        assert_eq!(t.frame(ms(0), true, false, false), Paint::Prepare);
        assert_eq!(t.frame(ms(10), true, true, false), Paint::Prepare);
        assert_eq!(home(&mut t, 20), Paint::Rehearse);
        assert_eq!(home(&mut t, 37), Paint::Rehearse);
        assert_eq!(home(&mut t, 72), Paint::Rehearse); // breaks the steady streak
        for now in [106, 140] { assert_eq!(home(&mut t, now), Paint::Rehearse); }
        assert_eq!(home(&mut t, 174), Paint::Covered);
    }

    #[test]
    fn a_late_frame_advances_at_most_one_step_without_catching_up() {
        let mut t = running();
        for now in (80..=160).step_by(20) { assert_eq!(home(&mut t, now), Paint::Covered); }
        assert_eq!(t.clock, ms(195));
        assert_eq!(home(&mut t, 360), Paint::Covered);
        assert_eq!(t.clock, ms(229));
        home(&mut t, 380);
        assert_eq!(t.clock, ms(249));
        assert_eq!(t.stalls, 1);
        assert_eq!(t.worst, ms(200));
    }

    #[test]
    fn the_real_time_run_limit_starts_a_bounded_fade_even_when_frames_are_late() {
        let mut t = running();
        assert_eq!(home(&mut t, 2559), Paint::Covered);
        assert_eq!(home(&mut t, 2560), Paint::Fade { hide_loading: false });
        assert_eq!(t.opacity(), 1.);
        assert_eq!(home(&mut t, 3800), Paint::Fade { hide_loading: false });
        assert!(t.opacity() > 0. && t.opacity() < 1.);
        for now in [3840, 3880] { assert_eq!(home(&mut t, now), Paint::Fade { hide_loading: false }); }
        assert_eq!(home(&mut t, 3920), Paint::Clear);
    }

    #[test]
    fn skipping_while_held_fades_from_the_centre_even_on_the_first_frame() {
        for usable in [false, true] {
            let mut t = Timeline { skipped: true, ..Timeline::default() };
            for now in (0..160).step_by(20) {
                assert_eq!(t.frame(ms(now), usable, false, false), Paint::Fade { hide_loading: !usable });
                assert_eq!(t.clock, START);
            }
            assert_eq!(t.frame(ms(160), usable, false, false), Paint::Clear);
            assert_eq!(t.opacity(), 0.);
        }
    }

    #[test]
    fn skipping_preserves_the_clock_and_changes_only_cover_opacity() {
        for skip in [300, 790, 1000] {
            let mut quiet = running();
            let mut skipped = running();
            let skip_frame = 60 + skip - 95;
            let mut opacity = 1.;
            for now in 61..=skip_frame + 160 {
                if now == skip_frame { skipped.skipped = true; }
                home(&mut quiet, now);
                let paint = home(&mut skipped, now);
                if now < skip_frame {
                    assert_eq!(paint, Paint::Covered);
                } else if now < skip_frame + 160 {
                    assert_eq!(paint, Paint::Fade { hide_loading: false });
                } else {
                    assert_eq!(paint, Paint::Clear);
                }
                assert_eq!(skipped.clock, quiet.clock);
                assert!(skipped.opacity() <= opacity);
                opacity = skipped.opacity();
            }
            assert_eq!(opacity, 0.);
        }
    }

    #[test]
    fn in_flight_page_updates_do_not_change_any_run_or_fade_frame() {
        let mut quiet = running();
        let mut busy = running();
        for elapsed in (20..=1300).step_by(20) {
            let now = 60 + elapsed;
            let expected = home(&mut quiet, now);
            let unchanged = elapsed < 300;
            let paint = busy.frame(ms(now), unchanged, unchanged, unchanged);
            assert_eq!(paint, expected);
            assert_eq!(busy.clock, quiet.clock);
            assert_eq!(busy.opacity(), quiet.opacity());
            if paint == Paint::Clear { break; }
        }
    }
}
