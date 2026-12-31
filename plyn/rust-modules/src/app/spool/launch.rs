//! The window owner draws startup while Home and sign-in load in parallel.
//! Once the first page has painted it stays live under the entire fade.
use super::super::{events::{decode_host_event, HostEvent, Lifecycle, PointerEdge}, platform::{Platform, Surface}};
use super::{damage, App, Pages, Spool};
use plx_gfx::launch::Renderer;
use std::time::{Duration, Instant};

const FRAME: Duration = Duration::from_micros(16_667);
const LATE: Duration = Duration::from_millis(50);
/// The mark leaves here at the earliest. Until the page is ready it is held in view.
const EXIT_AT: Duration = Duration::from_millis(925);
const REVEAL: Duration = Duration::from_millis(275);
const FADE_AT: Duration = Duration::from_millis(1200);
/// A page still waiting for its content or posters is revealed from here all the same.
const LIMIT: Duration = Duration::from_millis(1900);
const SKIP: Duration = Duration::from_millis(160);

fn smooth(v: f32) -> f32 {
    let v = v.clamp(0., 1.);
    v * v * (3. - 2. * v)
}

#[derive(Default)]
struct Timeline {
    last: Option<Duration>,
    exit: Option<Duration>,
    fade: Option<Duration>,
    progress: f64,
    skipped: bool,
    frames: u32,
    stalls: u32,
    worst: Duration,
}

impl Timeline {
    /// Boot draws without calling this, so the mark never leaves before there is a page under it.
    /// A page that merely accepts input may still lack its posters. That is not `ready`.
    fn leave(&mut self, now: Duration, ready: bool) {
        if self.exit.is_some() || now < EXIT_AT { return }
        if ready || self.skipped || self.fade.is_some() || now >= LIMIT - REVEAL {
            // Unless a frame has already shown the mark held, keep to the authored time.
            let held = self.last.is_none_or(|last| last > EXIT_AT) || now - EXIT_AT > LATE;
            self.exit = Some(if held { now } else { EXIT_AT });
        }
    }

    // The path follows real time. Only the fade is rate limited so that a
    // delayed first draw or swap can never turn it into a single hard cut.
    fn opacity(&mut self, now: Duration, ready: bool) -> f32 {
        self.leave(now, ready);
        let due = self.exit.map_or(LIMIT, |at| LIMIT.min(at + REVEAL));
        let elapsed = if let Some(began) = self.fade {
            now.saturating_sub(self.last.unwrap_or(began)).min(LATE)
        } else if ready || self.skipped || now >= due {
            // A due fade starts between frames. One that is overdue starts here.
            let past = now.saturating_sub(due);
            let past = if past <= FRAME { past } else { Duration::ZERO };
            self.fade = Some(now - past);
            past
        } else {
            Duration::ZERO
        };
        if let Some(began) = self.fade {
            let duration = if self.skipped { SKIP } else {
                Duration::from_secs_f64(0.26 + 0.19 * began.min(FADE_AT).as_secs_f64() / FADE_AT.as_secs_f64())
            };
            self.progress += elapsed.as_secs_f64() / duration.as_secs_f64();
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
        if self.exit.or(self.fade).is_some_and(|at| at < FADE_AT) { return 0.; }
        smooth((ms - 1200.) / 250.)
    }

    fn mark(&self, pages: &mut Option<Box<dyn Pages>>, phase: &'static str) {
        if let Some(p) = pages.as_mut() {
            p.launch_marker(phase, self.frames, self.stalls, self.worst.as_millis() as u32);
        }
    }
}

/// Keep activation suppression independent of GL lifetime. A lifecycle event
/// or a failed draw can destroy the renderer before SDL replays the boot queue.
#[derive(Default)]
pub(super) struct Input {
    pub(super) before_page: bool,
    ok: bool,
    pointer: bool,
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
    start: Instant,
    timeline: Timeline,
    first_visit: bool,
}

impl Launch {
    pub(super) fn skip(&mut self) { self.timeline.skipped = true; }

    fn delay(&self) -> Duration {
        self.timeline.last.map_or(Duration::ZERO, |last| {
            FRAME.saturating_sub(self.start.elapsed().saturating_sub(last))
        })
    }

    fn draw(&mut self, now: Duration, opacity: f32) -> bool {
        let ms = now.as_secs_f32() * 1000.;
        let exit = self.timeline.exit.map_or(f32::INFINITY, |at| at.as_secs_f32() * 1000.);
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
                renderer, start: Instant::now(), timeline: Timeline::default(),
                first_visit: self.pages.as_ref().is_some_and(|p| p.launch_first_visit()),
            });
        }
    }

    /// A driver may compile a program only on its first draw. Exercise one
    /// small patch of the covered back buffer at a time, presenting the loop
    /// between programs. The first page clears this buffer before its fade.
    pub(in crate::app) fn prepare_page(&mut self, platform: &Platform, surface: &dyn Surface) {
        use plx_gfx::{gfx, text};
        let covered = |owner: &Self| owner.launch.as_ref()
            .is_some_and(|l| !l.timeline.skipped && l.start.elapsed() < LIMIT);
        if !covered(self) { return }
        let dark = [0., 0., 0., 1.];
        let pale = [1., 1., 1., 0.5];
        // Setup uses a shadowed panel, a tracked heading and a flat caret.
        // Leave the gradient and rounded poster path for Home.
        let setup = self.launch.as_ref().is_some_and(|l| l.first_visit);
        if setup {
            gfx::draw_shadow(2., 2., 8., 8., 2., 2., 0., -1., pale.as_ptr());
        } else {
            gfx::draw_grad4(0., 0., 8., 8., dark.as_ptr(), pale.as_ptr(), pale.as_ptr(), pale.as_ptr());
        }
        self.progress(platform, surface);
        if !covered(self) { return }
        text::draw_text(
            c"…".as_ptr(), 0., 0., text::fit::face(27, 400), pale.as_ptr(), 0, 0, gfx::Zoom::NONE,
        );
        self.progress(platform, surface);
        if !covered(self) { return }
        gfx::draw_rrect_sheened(0., 0., 8., 8., 3., 3., dark.as_ptr(), 1., pale.as_ptr(), 0., 1.);
        self.progress(platform, surface);
        if !covered(self) { return }
        if setup {
            text::draw_text_tracked(
                c"LG".as_ptr(), 0., 0., text::fit::face(22, 700), pale.as_ptr(), 0, 0, gfx::Zoom::NONE, 2.,
            );
            self.progress(platform, surface);
            if !covered(self) { return }
            gfx::draw_rrect(0., 0., 2., 8., 0., 0., pale.as_ptr());
            self.progress(platform, surface);
            if !covered(self) { return }
        }
        // Like posters, use non-power-of-two dimensions. Some drivers choose
        // a different sampling path for a power-of-two texture.
        let tile = gfx::upload_rgba(0, 3, 5, [255u8; 3 * 5 * 4].as_ptr());
        if tile != 0 {
            let radii: &[f32] = if setup { &[0.] } else { &[0., 2.] };
            for &radius in radii {
                if !covered(self) { break }
                gfx::draw_tex(tile, 0., 0., 8., 8., radius, pale.as_ptr());
                self.progress(platform, surface);
            }
            gfx::delete_tex(tile);
        }
    }

    /// Submit the dark frame immediately. Sample only when due between setup
    /// stages. Never delay the first real page for the sake of the animation.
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
        if launch.delay().is_zero() {
            let first = launch.timeline.last.is_none();
            let now = if first { Duration::ZERO } else { launch.start.elapsed() };
            if !launch.draw(now, 1.) {
                launch.timeline.mark(&mut self.pages, "cancel");
                return;
            }
            (platform.shell.frame().present.before_swap)();
            surface.swap();
            if first {
                launch.start = Instant::now();
                if let Some(pages) = self.pages.as_mut() { pages.launch_presented(); }
            }
            launch.timeline.observe(now);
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
    let now = launch.start.elapsed();
    let entering = launch.timeline.fade.is_none();
    let opacity = launch.timeline.opacity(now, ready);
    if entering && launch.timeline.fade.is_some() {
        let reason = if launch.timeline.skipped { "skip" } else if ready { "ready" } else { "bounded" };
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
        t.opacity(Duration::from_millis(ms), ready)
    }

    fn at(ms: u64) -> Option<Duration> { Some(Duration::from_millis(ms)) }

    #[test]
    fn missing_posters_hold_the_mark_and_the_page_until_the_deadline() {
        // The page accepts input but its posters never arrive. No refresh lands on a deadline.
        for step in [8, 17, 20] {
            let mut t = Timeline::default();
            for ms in (3..=2400).step_by(step) {
                let shown = 1. - frame(&mut t, ms, false);
                // The approved exit and 450 ms reveal, 700 ms later than for a ready page.
                let wanted = smooth((ms as f32 - 1900.) / 450.);
                assert!((shown - wanted).abs() < if step == 20 { 0.08 } else { 0.001 }, "{step} {ms} {shown} {wanted}");
                assert_eq!(t.exit.is_some(), ms >= 1625, "{ms}");
            }
            assert!(t.exit.unwrap() - Duration::from_millis(1625) <= Duration::from_millis(step as u64));
            assert_eq!(t.opacity(Duration::from_millis(2420), false), 0.);
        }
    }

    #[test]
    fn a_ready_page_is_fully_shown_within_the_approved_window() {
        for ready in (40..=1200).step_by(40) {
            let mut t = Timeline::default();
            for ms in (0..=1660).step_by(20) {
                let opacity = frame(&mut t, ms, ms >= ready);
                if ms <= ready { assert_eq!(opacity, 1.); }
            }
            assert_eq!(t.fade, at(ready));
            assert_eq!(1. - smooth(t.progress as f32), 0., "{ready}");
            assert_eq!(t.exit, at(ready.max(925)), "{ready}");
        }
    }

    #[test]
    fn a_boot_longer_than_the_animation_shows_the_mark_until_the_first_page() {
        let mut t = Timeline::default();
        // Boot only observes. The mark is still held when the first page arrives.
        for ms in (0..=4000).step_by(20) { t.observe(Duration::from_millis(ms)); }
        assert!(t.exit.is_none() && t.fade.is_none());
        assert_eq!(t.brand(4000., false), 1.);
        assert_eq!(frame(&mut t, 4020, true), 1.0);
        assert_eq!((t.exit, t.fade), (at(4020), at(4020)));
        assert!(frame(&mut t, 4040, true) > 0.9);
        assert_eq!(t.brand(4040., false), 1.);

        // A stall across the exit must not drop the mark out of view.
        let mut t = Timeline::default();
        t.observe(Duration::from_millis(600));
        assert_eq!(frame(&mut t, 2600, false), 1.0);
        assert_eq!((t.exit, t.fade), (at(2600), at(2600)));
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
