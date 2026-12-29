//! Only the window owner uses GL. Home workers are already running.
//! Submit dark first. Once motion starts, don't run a shader link or
//! player startup on this thread until the logo can stand still.
use super::super::{events::{decode_host_event, HostEvent, Lifecycle, PointerEdge}, platform::{Platform, Surface}};
use super::{damage, App, Pages, Spool};
use plx_gfx::launch::Renderer;
use std::time::{Duration, Instant};

const LEAD: Duration = Duration::from_millis(180);
const FRAME: Duration = Duration::from_micros(16_667);
const MAX_STEP: Duration = Duration::from_millis(25);
const RESOLVED: Duration = Duration::from_millis(1570);
const HOLD: Duration = Duration::from_millis(830);
const EXIT: Duration = Duration::from_millis(650);
const MAX_WAIT: Duration = Duration::from_secs(5);

/// Charge time only to successive frames of the same moving section.
/// A long swap or cold driver stall must not jump over the sled or letters.
#[derive(Default)]
struct Motion {
    last: Option<Duration>,
    position: Duration,
    frames: u32,
    stalls: u32,
    worst: Duration,
}

impl Motion {
    fn step(&mut self, now: Duration) -> Duration {
        if let Some(last) = self.last.replace(now) {
            let gap = now.saturating_sub(last);
            self.worst = self.worst.max(gap);
            self.stalls += u32::from(gap > Duration::from_millis(50));
            self.position += gap.min(MAX_STEP);
        }
        self.frames += 1;
        self.position
    }

    // A simulator or compositor without blocking swaps can otherwise
    // submit hundreds of duplicate frames. Never add a wait to a late one.
    fn remaining(&self, now: Duration, end: Duration) -> Duration {
        let Some(last) = self.last else { return Duration::ZERO };
        FRAME.min(end.saturating_sub(self.position)).saturating_sub(now.saturating_sub(last))
    }

    fn mark(&self, pages: &mut Option<Box<dyn Pages>>, phase: &'static str) {
        if let Some(p) = pages.as_mut() {
            p.launch_marker(phase, self.frames, self.stalls, self.worst.as_millis() as u32);
        }
    }
}

#[derive(Default)]
struct Timeline {
    first: Option<Duration>,
    settled: Option<Duration>,
    last_hold: Option<Duration>,
    entrance: Motion,
    exit: Motion,
    skipped: bool,
}

impl Timeline {
    fn can_exit(&self, now: Duration, ready: bool) -> bool {
        self.settled.is_some_and(|at| now.saturating_sub(at) >= HOLD)
            && (ready || now >= MAX_WAIT)
    }

    fn remaining(&self, now: Duration, ready: bool) -> Duration {
        if self.skipped { return Duration::ZERO }
        if self.exit.last.is_some() {
            return self.exit.remaining(now, EXIT)
        }
        // Pace an unchanged cover on non-blocking surfaces as well. A page
        // that is ready to exit can start moving on this very frame.
        if self.can_exit(now, ready) { return Duration::ZERO }
        self.last_hold.map_or(Duration::ZERO, |last| {
            FRAME.saturating_sub(now.saturating_sub(last))
        })
    }

    fn sample(&mut self, now: Duration, ready: bool) -> Option<f32> {
        if self.skipped { return None }
        if self.exit.last.is_none() && !self.can_exit(now, ready) {
            self.last_hold = Some(now);
            return Some(1570.0)
        }
        let since = self.exit.step(now);
        (since < EXIT).then(|| 2400.0 + since.as_secs_f32() * 1000.0)
    }
}

pub(super) struct Launch {
    renderer: Renderer,
    start: Instant,
    timeline: Timeline,
}

impl Launch {
    pub(super) fn entering(&self) -> bool {
        self.timeline.settled.is_none() && !self.timeline.skipped
    }

    // Prepare pages during the still hold. Once the exit starts, every
    // pixel is covered, so keep ticking the host but skip its hidden paint.
    pub(super) fn covers_pages(&self) -> bool {
        !self.timeline.skipped && !plx_base::motion::reduced()
            && (self.entering() || self.timeline.exit.last.is_some())
    }

    fn draw(&mut self, ms: f32) -> bool {
        let (x, y, w, h) = plx_base::surface::viewport();
        self.renderer.draw(ms, w + 2 * x, h + 2 * y)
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
            });
        }
    }

    /// Keep SDL order. Leave input to the usual dispatcher so that a
    /// blind OK still dismisses the cover without selecting a title.
    pub(in crate::app) fn progress(&mut self, platform: &Platform, surface: &dyn Surface, finish: bool) {
        let Some(mut launch) = self.launch.take() else { return };
        let mut bytes = [0; 128];
        loop {
            while self.boot_events.len() < 128 && surface.poll(&mut bytes) {
                self.boot_events.push(bytes);
                match decode_host_event(platform.shell.sdl().flavor, &bytes) {
                    Some(HostEvent::Quit | HostEvent::Lifecycle(Lifecycle::WillBackground | Lifecycle::DidBackground)) => return,
                    Some(HostEvent::Key(key)) if key.state() & 0xff == 1 => {
                        let pair = key.pair();
                        if plx_ui::consts::classify(pair.sym, pair.wcode) != plx_ui::consts::Key::PointerHidden {
                            launch.timeline.skipped = true;
                        }
                    }
                    Some(HostEvent::Pointer { edge: PointerEdge::Down, .. }) => launch.timeline.skipped = true,
                    _ => {}
                }
            }
            if self.boot_events.len() == 128 || plx_base::motion::reduced() { return }
            if !launch.entering() { break }
            let now = launch.start.elapsed();
            let Some(first) = launch.timeline.first else {
                if !launch.draw(0.0) { return }
                (platform.shell.frame().present.before_swap)();
                surface.swap();
                launch.timeline.first = Some(launch.start.elapsed());
                if let Some(pages) = self.pages.as_mut() { pages.launch_presented(); }
                continue;
            };
            // Use the compositor lead-in for early setup. If setup overruns
            // it, the first animated frame still starts at scene time zero.
            let since_first = now.saturating_sub(first);
            if since_first < LEAD {
                if !finish { break }
                std::thread::sleep((LEAD - since_first).min(FRAME));
                continue;
            }
            let left = launch.timeline.entrance.remaining(now, RESOLVED);
            if left > Duration::from_millis(1) {
                std::thread::sleep(left);
                continue;
            }
            let previous = launch.timeline.entrance.position;
            let position = launch.timeline.entrance.step(now).min(RESOLVED);
            if !launch.draw(position.as_secs_f32() * 1000.0) { return }
            (platform.shell.frame().present.before_swap)();
            surface.swap();
            let visible = Duration::from_millis(50);
            if previous < visible && position >= visible {
                launch.timeline.entrance.mark(&mut self.pages, "motion");
            }
            if position == RESOLVED {
                launch.timeline.settled = Some(launch.start.elapsed());
                launch.timeline.entrance.mark(&mut self.pages, "hold");
                break;
            }
        }
        self.launch = Some(launch);
    }
}

pub(in crate::app) fn cancel(app: &mut App) {
    if app.spool.as_mut().and_then(|s| s.launch.take()).is_some() {
        damage(app);
    }
}

pub(super) fn needs_frame(spool: &Spool) -> bool {
    spool.launch.as_ref().is_some_and(|launch| {
        launch.timeline.skipped || launch.timeline.exit.last.is_some() || !spool.pages_in_front()
            || plx_base::motion::reduced() || launch.start.elapsed() >= MAX_WAIT
            || spool.pages.as_ref().is_some_and(|p| p.launch_ready())
    })
}

pub(in crate::app) fn overlay(app: &mut App) {
    let Some(spool) = app.spool.as_mut() else { return };
    let Some(mut launch) = spool.launch.take() else { return };
    if !spool.pages_in_front() { return }
    if app.player.video_plane_bound || plx_base::motion::reduced() || launch.timeline.skipped {
        if launch.covers_pages() {
            plx_ui::guard(|| { super::draw_pages(&mut app.spool); });
        }
        return;
    }
    let ready = spool.pages.as_ref().is_some_and(|p| p.launch_ready());
    let left = launch.timeline.remaining(launch.start.elapsed(), ready);
    if left > Duration::from_millis(1) {
        std::thread::sleep(left);
    }
    let Some(ms) = launch.timeline.sample(launch.start.elapsed(), ready) else {
        // The last covered frame skipped the page pass. Draw the current
        // page before this swap, including any artwork that arrived meanwhile.
        plx_ui::guard(|| { super::draw_pages(&mut app.spool); });
        if let Some(spool) = app.spool.as_mut() {
            launch.timeline.exit.mark(&mut spool.pages, "reveal");
        }
        return;
    };
    if !launch.draw(ms) {
        plx_ui::guard(|| { super::draw_pages(&mut app.spool); });
        return;
    }
    if launch.timeline.exit.frames == 1 {
        launch.timeline.exit.mark(&mut spool.pages, "exit");
    }
    spool.launch = Some(launch);
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ms(t: u64) -> Duration { Duration::from_millis(t) }

    #[test]
    fn pacing_counts_work_and_never_extends_the_last_step() {
        let mut motion = Motion::default();
        assert_eq!(motion.remaining(ms(4100), EXIT), Duration::ZERO);
        motion.step(ms(4100));
        assert_eq!(motion.remaining(ms(4106), EXIT), FRAME - ms(6));
        assert_eq!(motion.remaining(ms(4127), EXIT), Duration::ZERO);
        motion.position = EXIT - ms(6);
        assert_eq!(motion.remaining(ms(4104), EXIT), ms(2));
        assert_eq!(motion.remaining(ms(4110), EXIT), Duration::ZERO);
    }

    #[test]
    fn pacing_a_still_logo_never_holds_a_ready_exit_or_skip() {
        let mut t = Timeline { settled: Some(ms(2000)), ..Timeline::default() };
        assert_eq!(t.remaining(ms(2826), false), Duration::ZERO);
        assert_eq!(t.sample(ms(2826), false), Some(1570.0));
        assert_eq!(t.remaining(ms(2831), false), FRAME - ms(5));
        assert_eq!(t.remaining(ms(2831), true), Duration::ZERO);
        t.skipped = true;
        assert_eq!(t.remaining(ms(2831), false), Duration::ZERO);
    }

    #[test]
    fn cold_start_stalls_do_not_consume_the_entrance() {
        let mut motion = Motion::default();
        assert_eq!(motion.step(ms(2600)), Duration::ZERO);
        assert_eq!(motion.step(ms(2617)), ms(17));
        assert_eq!(motion.step(ms(4337)), ms(42));
        assert_eq!(motion.stalls, 1);
        assert_eq!(motion.step(ms(4354)), ms(59));
    }

    #[test]
    fn hold_is_counted_from_the_settled_swap_even_after_a_slow_boot() {
        for hold in [1800, 3600, 5300] {
            for ready_at in [0, 4200, 8000] {
                let mut t = Timeline { settled: Some(ms(hold)), ..Timeline::default() };
                let exit = (hold + 830).max(ready_at.min(5000));
                assert_eq!(t.sample(ms(exit - 1), exit - 1 >= ready_at), Some(1570.0));
                assert_eq!(t.sample(ms(exit), exit >= ready_at), Some(2400.0));
                for dt in (10..650).step_by(10) {
                    assert_eq!(t.sample(ms(exit + dt), false), Some(2400.0 + dt as f32));
                }
                assert_eq!(t.sample(ms(exit + 650), false), None);
            }
        }
    }

    #[test]
    fn a_stalled_exit_keeps_the_trails_and_a_skip_reveals_immediately() {
        let mut t = Timeline { settled: Some(ms(2000)), ..Timeline::default() };
        assert_eq!(t.sample(ms(3000), true), Some(2400.0));
        assert_eq!(t.sample(ms(3800), true), Some(2425.0));
        t.skipped = true;
        assert_eq!(t.sample(ms(3801), true), None);
    }
}
