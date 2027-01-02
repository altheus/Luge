//! The window owner draws startup while Home and sign-in load in parallel.
//! Once the first page has painted it stays live under the entire fade.
use super::super::{events::{decode_host_event, HostEvent, Lifecycle, PointerEdge}, platform::{Platform, Surface}};
use super::{damage, App, Pages, Spool};
use plx_gfx::launch::Renderer;
use std::time::{Duration, Instant};

// Both runners are on screen here. Freeze this exact pose while GL is busy.
const POSE: Duration = Duration::from_millis(200);
const LATE: Duration = Duration::from_millis(40);
const FADE_AT: Duration = Duration::from_millis(1200);
const POSTERS: Duration = Duration::from_millis(180);
const FADE: Duration = Duration::from_millis(160);
/// Still allow a loading page through on a slow server. Count from motion,
/// so a cold link never consumes the animation's entire deadline.
const LIMIT: Duration = Duration::from_millis(1900);

fn smooth(v: f32) -> f32 {
    let v = v.clamp(0., 1.);
    v * v * (3. - 2. * v)
}

#[derive(Default)]
struct Timeline {
    last: Option<Duration>,
    interactive: Option<Duration>,
    fade: Option<Duration>,
    progress: f64,
    skipped: bool,
    frames: u32,
    stalls: u32,
    worst: Duration,
}

impl Timeline {
    fn deadline(&self) -> Duration {
        self.interactive.map_or(LIMIT, |at| LIMIT.min(at + POSTERS))
    }

    fn force_page(&self, now: Duration) -> bool {
        self.fade.is_none() && (self.skipped || now >= self.deadline())
    }

    // First complete, interactive paint starts a short grace period for
    // missing covers. Exit and fade share one clock, including on Skip.
    fn opacity(&mut self, now: Duration, interactive: bool, ready: bool) -> f32 {
        if interactive { self.interactive.get_or_insert(now); }
        let due = self.deadline();
        if self.fade.is_none() && (self.skipped || (interactive && ready) || now >= due) {
            self.fade = Some(if self.last.is_some() && interactive && now >= due { due } else { now });
        }
        if let Some(began) = self.fade {
            let from = self.last.unwrap_or(began).max(began);
            let elapsed = now.saturating_sub(from).min(LATE);
            self.progress += elapsed.as_secs_f64() / FADE.as_secs_f64();
        }
        self.observe(now);
        1. - smooth(self.progress as f32)
    }

    fn observe(&mut self, now: Duration) {
        if let Some(last) = self.last.replace(now) {
            let gap = now.saturating_sub(last);
            self.worst = self.worst.max(gap);
            self.stalls += u32::from(gap > LATE);
        }
        self.frames += 1;
    }

    fn brand(&self, ms: f32, first_visit: bool) -> f32 {
        if first_visit { return smooth(ms / 220.); }
        // Only beside a mark that is being held. Once it shows, it stays for the fade.
        if self.fade.is_some_and(|at| at < FADE_AT) { return 0.; }
        smooth((ms - 1200.) / 250.)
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
    ok: bool,
    play: bool,
    play_pause: bool,
    pointer: bool,
    // Physical presses outlive the page repeat and pointer state.
    held_keys: Vec<(plx_ui::consts::Key, Owner)>,
}

impl Input {
    pub(super) fn embedded() -> Self {
        Self { before_page: true, ..Self::default() }
    }

    pub(super) fn ok(&mut self, state: u32, covered: bool) -> bool {
        if state & 0xff != 1 { return std::mem::take(&mut self.ok); }
        self.ok = self.before_page || covered || (self.ok && state & 0x100 != 0);
        self.ok
    }

    pub(super) fn media(&mut self, key: plx_ui::consts::Key, state: u32, covered: bool, pages: bool) -> bool {
        use plx_ui::consts::Key;
        let held = match key {
            Key::Play => &mut self.play,
            Key::PlayPause => &mut self.play_pause,
            _ => return false,
        };
        if state & 0xff != 1 { return std::mem::take(held); }
        *held = (pages && (self.before_page || covered)) || (*held && state & 0x100 != 0);
        *held
    }

    pub(super) fn retire_keys(&mut self) {
        for (_, owner) in &mut self.held_keys { *owner = Owner::Retired; }
    }

    // Only the owner of the down can receive repeats or the release. Once
    // ownership changes, even returning to that owner cannot revive a hold.
    pub(super) fn return_key(&mut self, key: plx_ui::consts::Key, state: u32, owner: Owner) -> Option<super::Edge> {
        use super::Edge;
        let down = state & 0xff == 1;
        if key == plx_ui::consts::Key::Exit { return Some(if down { Edge::Down } else { Edge::Up }) }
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

    pub(super) fn pointer(&mut self, edge: PointerEdge, covered: bool) -> bool {
        match edge {
            PointerEdge::Down => {
                self.pointer = self.before_page || covered;
                self.pointer
            }
            PointerEdge::Up => std::mem::take(&mut self.pointer),
            PointerEdge::Move => false,
        }
    }
}

const BOOT_LIMIT: usize = 128;

pub(super) struct Launch {
    renderer: Renderer,
    submitted: bool,
    start: Instant,
    frame_at: Option<Duration>,
    timeline: Timeline,
    first_visit: bool,
}

impl Launch {
    pub(super) fn skip(&mut self) { self.timeline.skipped = true; }

    // Use the same timestamp for page preparation and compositing. A
    // deadline crossed mid-slice must never expose an unfinished buffer.
    pub(super) fn begin_frame(&mut self) -> bool {
        let now = if self.timeline.last.is_none() { POSE } else { POSE + self.start.elapsed() };
        self.frame_at = Some(now);
        self.timeline.force_page(now)
    }

    fn draw(&mut self, now: Duration, opacity: f32) -> bool {
        let ms = now.as_secs_f32() * 1000.;
        let exit = self.timeline.fade.map_or(f32::INFINITY, |at| at.as_secs_f32() * 1000.);
        let (x, y, w, h) = plx_base::surface::viewport();
        self.renderer.draw(ms, exit, opacity, self.timeline.brand(ms, self.first_visit), w + 2 * x, h + 2 * y)
    }
}

impl Spool {
    pub(in crate::app) fn embedded(&self) -> bool {
        self.pages.is_some()
    }

    pub(in crate::app) fn begin_launch(&mut self) {
        if self.embedded() && !plx_base::motion::reduced() {
            self.launch = Renderer::new().map(|renderer| Launch {
                renderer, submitted: false, start: Instant::now(), frame_at: None, timeline: Timeline::default(),
                first_visit: self.pages.as_ref().is_some_and(|p| p.launch_first_visit()),
            });
        }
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
                    launch.timeline.mark(&mut self.pages, "cancel");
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
            launch.timeline.mark(&mut self.pages, "cancel");
            return;
        }
        if !launch.submitted {
            let now = POSE;
            if !launch.draw(now, 1.) {
                launch.timeline.mark(&mut self.pages, "cancel");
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
            launch.timeline.mark(&mut spool.pages, "cancel");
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
        launch.timeline.mark(&mut spool.pages, "cancel");
        return;
    }
    // The swap or the software pacer times this frame. Waiting here as well would miss refreshes.
    let ready = spool.pages.as_ref().is_some_and(|p| p.launch_ready());
    if launch.timeline.last.is_none() {
        launch.start = Instant::now();
    }
    let now = launch.frame_at.take().unwrap_or_else(|| POSE + launch.start.elapsed());
    let entering = launch.timeline.fade.is_none();
    let opacity = launch.timeline.opacity(now, !spool.launch_input.before_page, ready);
    if entering && launch.timeline.fade.is_some() {
        let reason = if launch.timeline.skipped { "skip" } else if ready { "ready" } else if launch.timeline.interactive.is_some() { "posters" } else { "bounded" };
        launch.timeline.mark(&mut spool.pages, reason);
    }
    if opacity <= 0. {
        launch.timeline.mark(&mut spool.pages, "reveal");
        return;
    }
    if !launch.draw(now, opacity) {
        launch.timeline.mark(&mut spool.pages, "cancel");
        return;
    }
    spool.launch = Some(launch);
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(!keys.pointer(PointerEdge::Move, false));
        assert!(keys.pointer(PointerEdge::Down, false));
        keys.before_page = false;
        assert!(keys.pointer(PointerEdge::Up, false));
        assert!(!keys.pointer(PointerEdge::Down, false));
        assert!(!keys.pointer(PointerEdge::Up, false));
        assert!(keys.pointer(PointerEdge::Down, true));
        assert!(keys.pointer(PointerEdge::Up, false));
    }

    fn frame(t: &mut Timeline, ms: u64, ready: bool) -> f32 {
        t.opacity(Duration::from_millis(ms), ready, ready)
    }

    fn at(ms: u64) -> Option<Duration> { Some(Duration::from_millis(ms)) }

    #[test]
    fn movement_while_waiting_does_not_depend_on_the_refresh_period() {
        for step in [8, 17, 20, 33] {
            let mut t = Timeline::default();
            for ms in (200..1900).step_by(step) {
                assert_eq!(frame(&mut t, ms, false), 1.);
            }
            assert!(t.fade.is_none());
            frame(&mut t, 1900, false);
            assert_eq!(t.fade, at(1900));
            assert_eq!(t.stalls, 0);
        }
    }

    #[test]
    fn skip_and_deadlines_require_a_full_draw_before_compositing() {
        let mut t = Timeline::default();
        assert!(!t.force_page(LIMIT - Duration::from_millis(1)));
        assert!(t.force_page(LIMIT));
        t.opacity(at(500).unwrap(), true, false);
        assert!(!t.force_page(at(679).unwrap()));
        assert!(t.force_page(at(680).unwrap()));
        t.skipped = true;
        assert!(t.force_page(at(501).unwrap()));
    }

    #[test]
    fn missing_posters_cannot_hold_an_interactive_page() {
        for step in [8, 17, 20, 33] {
            let mut t = Timeline::default();
            let mut uncovered = None;
            for ms in (701..=1101).step_by(step) {
                if t.opacity(at(ms).unwrap(), true, false) == 0. {
                    uncovered = Some(ms);
                    break;
                }
            }
            assert_eq!(t.fade, at(881));
            assert!(uncovered.unwrap() <= 1101);
        }
    }

    #[test]
    fn ready_during_grace_starts_exit_on_the_same_frame() {
        let mut t = Timeline::default();
        t.opacity(at(1410).unwrap(), true, false);
        assert!(t.fade.is_none());
        frame(&mut t, 1430, true);
        assert_eq!(t.fade, at(1430));
        assert!(frame(&mut t, 1450, false) < 1.);
    }

    #[test]
    fn already_rendered_sign_in_or_posters_start_fading_without_a_hold() {
        let mut t = Timeline::default();
        assert_eq!(frame(&mut t, 80, true), 1.0);
        let mut alpha = 1.0;
        for ms in (100..=400).step_by(20) {
            let next = frame(&mut t, ms, false);
            assert!(next <= alpha);
            if ms == 120 { assert!(next < 1.0 && next > 0.0); }
            alpha = next;
        }
        assert_eq!(alpha, 0.0);
    }

    #[test]
    fn skipping_speeds_up_the_same_fade_even_when_the_ui_is_still_loading() {
        for started in [false, true] {
            let mut t = Timeline::default();
            let mut previous = 1.0;
            for ms in (500..=620).step_by(20) { previous = frame(&mut t, ms, started); }
            t.skipped = true;
            let next = frame(&mut t, 640, false);
            assert!(next > 0.0 && next <= previous);
            for ms in (660..=820).step_by(20) {
                let v = frame(&mut t, ms, false);
                assert!(v <= previous);
                previous = v;
            }
            assert_eq!(previous, 0.0);
        }
    }

    #[test]
    fn a_stalled_swap_never_advances_an_entire_fade_in_one_frame() {
        let mut t = Timeline::default();
        t.skipped = true;
        assert_eq!(frame(&mut t, 3500, true), 1.0);
        let partial = frame(&mut t, 4800, true);
        assert!(partial > 0.0 && partial < 1.0);
    }

    #[test]
    fn wordmark_only_for_first_use_or_a_held_mark() {
        let mut t = Timeline::default();
        assert!(t.brand(400.0, true) > 0.0);
        assert_eq!(t.brand(1200.0, false), 0.0);
        assert!(t.brand(1450.0, false) == 1.0);
        frame(&mut t, 800, true);
        assert_eq!(t.brand(1450.0, false), 0.0);

        // Content arriving while it shows must not make it blink out.
        let mut t = Timeline::default();
        for ms in (0..=1300).step_by(20) { frame(&mut t, ms, false); }
        let before = t.brand(1300., false);
        frame(&mut t, 1320, true);
        assert!(before > 0. && t.brand(1320., false) > before);
    }
}
