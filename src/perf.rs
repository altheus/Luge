//! Opt-in, local measurements. Only distributions and counts survive a
//! submission. Times still in flight are discarded across visibility changes.
//! A window swap is a submission, never evidence of panel presentation.
use std::sync::{Mutex, atomic::{AtomicU64, Ordering}};
use std::time::{Duration, Instant};

#[path = "perf/surfaces.rs"]
mod surfaces;
pub use surfaces::Surface;
use surfaces::Groups;

static RUNNING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static CURRENT: Mutex<Option<Session>> = Mutex::new(None);
// Zero is the cheap path for a disabled session and for work from a hidden app.
static ACTIVE: AtomicU64 = AtomicU64::new(0);
static NEXT: AtomicU64 = AtomicU64::new(1);

fn serial() -> u64 { NEXT.fetch_add(1, Ordering::Relaxed) }
pub fn ticket() -> u64 { ACTIVE.load(Ordering::Acquire) }
fn session() -> std::sync::MutexGuard<'static, Option<Session>> {
    CURRENT.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn enabled() -> bool { RUNNING.load(Ordering::Acquire) }
pub fn has_data() -> bool { session().is_some() }
pub fn start() {
    let mut held = session();
    *held = Some(Session::new(Instant::now()));
    ACTIVE.store(serial(), Ordering::Release);
    RUNNING.store(true, Ordering::Release);
}
pub fn stop() {
    let mut held = session();
    RUNNING.store(false, Ordering::Release);
    ACTIVE.store(0, Ordering::Release);
    if let Some(s) = &mut *held {
        s.interrupt();
        s.running = false;
    }
}
pub fn reset() {
    let mut held = session();
    RUNNING.store(false, Ordering::Release);
    ACTIVE.store(0, Ordering::Release);
    *held = None;
}
pub fn summary() -> Vec<String> {
    session().as_ref().map(Session::summary).unwrap_or_default()
}

/// Retire work already queued by a previous view, even when the session
/// itself remains open for comparison on the next page or overlay.
pub fn visible(show: bool) {
    let mut held = session();
    if let Some(s) = held.as_mut().filter(|s| s.running) {
        s.interrupt();
        s.since = Instant::now();
        ACTIVE.store(if show { serial() } else { 0 }, Ordering::Release);
    }
}
fn record(id: u64, apply: impl FnOnce(&mut Session)) {
    if id == 0 { return }
    let mut held = session();
    if id == ticket() {
        if let Some(s) = &mut *held { apply(s) }
    }
}

#[derive(Clone, Copy)]
pub enum Phase { Queue, Fetch, Decode, Upload }
// A worker belongs to the specific visible request that queued it, not to
// every subsequent Home appearance within this measurement session.
pub fn artwork_ticket() -> u64 {
    let mut id = 0;
    record(ticket(), |s| {
        // A row can queue a load before its crossfade is eligible.
        if let Some(h) = &s.hero { id = h.id }
    });
    id
}
pub fn stage(id: u64, phase: Phase, duration: Duration) {
    if id != 0 { record(ticket(), |s| s.stage(id, phase, duration)) }
}
pub fn hide_artwork() { record(ticket(), Session::cancel_hero) }
pub fn player_displaced(n: u32) {
    if n > 0 { record(ticket(), |s| s.displaced(u64::from(n))) }
}
pub fn focus_replaced(player: bool) { record(ticket(), |s| s.replace_focus(player)) }

// App navigation knows its destination at input time. A background page
// can refresh before the first draw. Retain only the fixed surface enum.
pub fn app_input(at: Instant, owner: Surface) {
    record(ticket(), |s| s.begin_input(at, false, Some(owner)));
}
pub fn target_replaced(owner: Surface) {
    record(ticket(), |s| s.replace_target(owner));
}

pub fn input(at: Instant, player: bool) {
    record(ticket(), |s| s.input(at, player));
}
pub fn drawn(view: Surface, active: bool, focus: bool, visible: bool) {
    record(ticket(), |s| {
        s.view = view;
        s.frame = Some(PageFrame::new(active, focus, visible));
    });
}
pub fn submitted(now: Instant, interval: Option<Duration>, hud_active: bool, focus: bool, picker: bool) {
    record(ticket(), |s| s.present(now, interval, hud_active, focus, picker));
}
pub fn hero_start(at: Instant) -> u64 {
    let mut id = 0;
    record(ticket(), |s| {
        if at >= s.since {
            id = serial();
            s.cancel_hero();
            s.hero = Some(Hero { id, at, requested: false, reused: false, visible: false, first: false, done: false });
        }
    });
    id
}
pub fn hero_request(id: u64, now: Instant, cached: bool, hold: Duration) {
    if id != 0 { record(ticket(), |s| s.request(id, now, cached, hold)) }
}
pub fn hero_reused(id: u64) {
    if id != 0 { record(ticket(), |s| s.mark_reused(id)) }
}
pub fn hero_visible(id: u64) {
    if id != 0 { record(ticket(), |s| {
        if let Some(h) = s.hero.as_mut().filter(|h| h.id == id && h.requested && !h.visible) { h.first = true }
    }) }
}
pub fn hero_done(id: u64) {
    if id != 0 { record(ticket(), |s| {
        if let Some(h) = s.hero.as_mut().filter(|h| h.id == id && h.requested) { h.done = true }
    }) }
}
pub fn hero_cancel(id: u64) {
    if id != 0 { record(ticket(), |s| {
        if s.hero.as_ref().is_some_and(|h| h.id == id) { s.cancel_hero() }
    }) }
}

/// A first visible submission no later than this after its input is timely.
const TIMELY: Duration = Duration::from_millis(50);

/// Display refreshes an interval spans, to the nearest period. A tie goes
/// down, so one and a half periods are one slot.
fn refreshes(elapsed: Duration, period: Duration) -> u64 {
    let period = period.as_nanos().max(1);
    ((elapsed.as_nanos() + (period - 1) / 2) / period).min(u128::from(u64::MAX)) as u64
}

// Fixed-size histograms, 0.1 ms resolution at common refresh intervals,
// 1 ms around the motion targets, coarser bins for downloads and stalls.
// Only the summary formats text. No sample log or per-frame allocation.
struct Times {
    bins: Box<[u32]>,
    count: u64,
    worst: u64,
}
impl Default for Times {
    fn default() -> Self {
        Self { bins: vec![0; 2149].into_boxed_slice(), count: 0, worst: 0 }
    }
}
impl Times {
    fn bin(us: u64) -> usize {
        match us {
            0..=100_000 => us.div_ceil(100) as usize,
            100_001..=512_000 => 1000 + (us - 100_000).div_ceil(1_000) as usize,
            512_001..=4_096_000 => 1412 + (us - 512_000).div_ceil(8_000) as usize,
            _ => 1860 + (us - 4_096_000).div_ceil(100_000).min(288) as usize,
        }
    }
    fn add(&mut self, time: Duration) {
        let us = time.as_micros().min(u128::from(u64::MAX)) as u64;
        let bin = &mut self.bins[Self::bin(us)];
        if *bin < u32::MAX {
            *bin += 1;
            self.count += 1;
        }
        self.worst = self.worst.max(us);
    }
    fn upper(&self, bin: usize) -> u64 {
        match bin as u64 {
            i @ 0..=1000 => i * 100,
            i @ 1001..=1412 => 100_000 + (i - 1000) * 1_000,
            i @ 1413..=1860 => 512_000 + (i - 1412) * 8_000,
            i @ 1861..=2147 => 4_096_000 + (i - 1860) * 100_000,
            _ => self.worst,
        }
    }
    fn percentile(&self, p: u64) -> u64 {
        let wanted = (self.count * p).div_ceil(100);
        let mut total = 0;
        for (i, &n) in self.bins.iter().enumerate() {
            total += u64::from(n);
            if total >= wanted {
                return self.upper(i).min(self.worst)
            }
        }
        self.worst
    }
    // When SDL cannot report a screen interval, still compare each run
    // with its own observed submission cadence without calling it refresh.
    fn stalls(&self, label: &str) -> String {
        if self.count < 8 { return format!("{label} slow intervals · need 8 samples") }
        let median = self.percentile(50);
        let limit = median.saturating_add(median / 2);
        // Use the same approximate times as the displayed distribution.
        // Rounding the cutoff up as well would discard a whole extra bin.
        let bin = Self::bin(limit);
        let first = bin + usize::from(self.upper(bin).min(self.worst) <= limit);
        let late: u64 = self.bins[first..].iter().map(|&n| u64::from(n)).sum();
        format!("{label} over 1.5× median · {late} of {}", self.count)
    }
    fn line(&self, name: &str) -> String {
        if self.count == 0 { return format!("{name} · no samples") }
        let ms = |us: u64| us as f64 / 1000.0;
        format!("{name} · n={} · {:.1} / {:.1} / {:.1}", self.count,
            ms(self.percentile(50)), ms(self.percentile(95)), ms(self.worst))
    }
}

struct Hero {
    id: u64,
    at: Instant,
    requested: bool,
    reused: bool,
    visible: bool,
    first: bool,
    done: bool,
}
#[derive(Clone, Copy)]
struct PageFrame {
    active: bool,
    focus: bool,
    visible: bool,
}
impl PageFrame {
    fn new(active: bool, focus: bool, visible: bool) -> Self {
        Self { active, focus, visible }
    }
}

#[derive(Clone, Copy)]
struct Pending {
    at: Instant,
    owner: Option<Surface>,
    player: bool,
    seen: bool,
}
struct Session {
    running: bool,
    since: Instant,
    frame: Option<PageFrame>,
    view: Surface,
    groups: Groups,
    previous: Option<(Instant, Surface, Option<Duration>)>,
    pending: Option<Pending>,
    hero: Option<Hero>,
    frames: Times,
    hud: Times,
    first: Times,
    finish: Times,
    dwell: Times,
    row: Times,
    art: [Times; 4],
    visible: Times,
    complete: Times,
    cadence: Times,
    late: u64,
    changed: u64,
    abandoned: u64,
    warm: u64,
    cold: u64,
    reused: u64,
    // Focus moves. One still waiting counts in `moves` and nowhere else.
    moves: u64,
    timely: u64,
    dropped_before: u64,
    dropped_after: u64,
    // Moving submissions against the refreshes they spanned.
    fresh: u64,
    slots: u64,
    unpaced: u64,
}

impl Session {
    fn new(since: Instant) -> Self {
        Self {
            view: Surface::Browse, groups: Groups::default(),
            running: true, since, frame: None, previous: None, pending: None, hero: None,
            frames: Times::default(), hud: Times::default(), first: Times::default(), finish: Times::default(),
            dwell: Times::default(), row: Times::default(), art: Default::default(), visible: Times::default(),
            complete: Times::default(), cadence: Times::default(), late: 0, changed: 0, abandoned: 0, warm: 0, cold: 0, reused: 0,
            moves: 0, timely: 0, dropped_before: 0, dropped_after: 0, fresh: 0, slots: 0, unpaced: 0,
        }
    }
    fn mark_reused(&mut self, id: u64) {
        if let Some(h) = self.hero.as_mut().filter(|h| h.id == id && !h.reused) {
            h.reused = true;
            self.reused += 1;
        }
    }
    fn cancel_hero(&mut self) {
        if self.hero.take().is_some() { self.abandoned += 1 }
    }
    fn stage(&mut self, id: u64, phase: Phase, duration: Duration) {
        if self.hero.as_ref().is_some_and(|h| h.id == id) {
            self.art[phase as usize].add(duration)
        }
    }
    fn cancel_focus(&mut self) {
        if let Some(pending) = self.pending.take() {
            if let Some(view) = pending.owner { self.groups.at(view).changed += 1 }
            self.changed += 1;
            if pending.seen { self.dropped_after += 1 } else { self.dropped_before += 1 }
        }
    }
    // Moves replaced before they could be submitted never became pending.
    fn displaced(&mut self, count: u64) {
        self.changed += count;
        self.moves += count;
        self.dropped_before += count;
    }
    fn replace_focus(&mut self, player: bool) {
        // An input can lose its owner while the previous frame is still fading.
        // Visibility boundaries are handled by interrupt(), not by a focus change.
        if self.pending.is_some_and(|pending| pending.player == player) {
            self.cancel_focus();
        }
    }
    fn interrupt(&mut self) {
        self.previous = None;
        self.frame = None;
        self.cancel_focus();
        self.cancel_hero();
    }
    fn replace_target(&mut self, owner: Surface) {
        if self.pending.is_some_and(|p| !p.player && p.owner.is_none_or(|view| view == owner)) {
            self.cancel_focus();
        }
    }
    fn input(&mut self, at: Instant, player: bool) {
        self.begin_input(at, player, None);
    }
    fn begin_input(&mut self, at: Instant, player: bool, owner: Option<Surface>) {
        if at < self.since { return }
        self.cancel_focus();
        self.moves += 1;
        self.pending = Some(Pending { at, owner, player, seen: false });
    }
    fn request(&mut self, id: u64, now: Instant, cached: bool, hold: Duration) {
        let Some(h) = self.hero.as_mut().filter(|h| h.id == id && !h.requested) else { return };
        h.requested = true;
        let elapsed = now.saturating_duration_since(h.at);
        self.dwell.add(elapsed.saturating_sub(hold));
        self.row.add(hold.min(elapsed));
        if cached { self.warm += 1 } else { self.cold += 1 }
    }
    #[cfg(test)]
    fn submit(&mut self, now: Instant, interval: Option<Duration>, hud_active: bool) {
        self.present(now, interval, hud_active, hud_active, false)
    }
    fn present(&mut self, now: Instant, interval: Option<Duration>, hud_active: bool, hud_focus: bool, picker: bool) {
        let frame = self.frame.take();
        let view = if frame.is_some() { self.view } else if picker { Surface::Picker } else { Surface::Player };
        if let Some(mut pending) = self.pending {
            let visible = frame.is_none_or(|f| f.visible);
            let moving = frame.map_or(hud_focus, |f| f.focus);
            if pending.player != view.player() || pending.owner.is_some_and(|old| old != view)
                || !visible && !moving {
                self.cancel_focus();
            } else {
                // A scrolling page can submit several frames before the new ring
                // reaches the clip. Remember only the surface until then.
                pending.owner = Some(view);
                let elapsed = now.saturating_duration_since(pending.at);
                if visible && !pending.seen {
                    self.first.add(elapsed);
                    self.groups.at(view).first.add(elapsed);
                    pending.seen = true;
                    if elapsed <= TIMELY { self.timely += 1 }
                }
                if moving {
                    self.pending = Some(pending);
                } else {
                    self.finish.add(elapsed);
                    self.groups.at(view).settled.add(elapsed);
                    self.pending = None;
                }
            }
        }
        if frame.is_some() {
            if let Some(h) = self.hero.as_mut() {
                let elapsed = now.saturating_duration_since(h.at);
                if h.first && !h.visible {
                    self.visible.add(elapsed);
                    h.visible = true;
                }
                if h.done && h.visible {
                    self.complete.add(elapsed);
                    self.hero = None;
                }
            }
        }
        // Only contiguous submitted animation frames join an interval.
        // Ordinary video playback and a waiting page must never start one.
        let hud = frame.is_none();
        let active = frame.map_or(hud_active, |f| f.active);
        let period = interval.filter(|t| (Duration::from_millis(2)..=Duration::from_millis(100)).contains(t));
        if let Some((last, previous, prior)) = self.previous.take() {
            if previous == view && now > last {
                let elapsed = now - last;
                if hud { self.hud.add(elapsed) } else { self.frames.add(elapsed) }
                let measured = period.filter(|p| Some(*p) == prior);
                self.groups.at(view).add(elapsed, measured);
                if let Some(p) = measured {
                    self.cadence.add(p);
                    // Allow half an interval for swap jitter. This counts
                    // late submissions, not dropped display frames.
                    if elapsed > p + p / 2 { self.late += 1 }
                    // A second submission inside one refresh adds nothing.
                    let spanned = refreshes(elapsed, p);
                    if spanned > 0 {
                        self.fresh += 1;
                        self.slots += spanned;
                    }
                } else {
                    self.unpaced += 1;
                }
            }
        }
        if active { self.previous = Some((now, view, period)); }
    }
    fn summary(&self) -> Vec<String> {
        let pace = if self.cadence.count > 0 {
            format!("Late submissions (>1.5 intervals) · {} of {}", self.late, self.cadence.count)
        } else { "Display refresh unavailable · submission times only".into() };
        let mut lines = vec![
            "Samples · median / 95th percentile / worst (ms, approx.)".into(),
            self.first.line("Focus to submission"), self.finish.line("Focus settled"),
            format!("Focus completed {} · interrupted {}", self.finish.count, self.changed),
            self.frames.line("App animation frames"), self.hud.line("Player animation frames"),
            self.frames.stalls("App"), self.hud.stalls("Player"),
            self.cadence.line("Refresh interval"), pace,
            format!("Backdrop requests · {} cached · {} uncached", self.warm, self.cold),
            self.dwell.line("Focus wait"), self.row.line("Extra row hold"),
            self.art[0].line("Queue"), self.art[1].line("Fetch"),
            self.art[2].line("Decode and scale"), self.art[3].line("Texture upload"),
            self.visible.line("Focus to backdrop"), self.complete.line("Backdrop settled"),
            format!("Backdrops completed {} · interrupted {}", self.complete.count, self.abandoned),
            "Stages may overlap. Times to backdrop start at focus.".into(),
        ];
        lines.push(format!("Already loading at focus · {} · prior work excluded", self.reused));
        self.groups.report(&mut lines);
        lines.push(format!("Observed focus moves {} · visible within 50 ms {}", self.moves, self.timely));
        lines.push(format!("Moves interrupted before submission {} · after {}", self.dropped_before, self.dropped_after));
        lines.push(if self.slots > 0 {
            format!("Moving refreshes with a new submission · {} of {}", self.fresh, self.slots)
        } else { "Moving refreshes unknown · no stable display period".into() });
        lines.push(format!("Moving intervals left out, refresh unknown or changing · {}", self.unpaced));
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ms(n: u64) -> Duration { Duration::from_millis(n) }

    #[test]
    fn only_a_refresh_of_the_input_owner_can_cancel_the_move() {
        for owner in [Surface::Navigation, Surface::Menu, Surface::Home, Surface::Episodes] {
            for seen in [false, true] {
                let t = Instant::now();
                let mut s = Session::new(t);
                s.begin_input(t, false, Some(owner));
                if seen {
                    s.view = owner;
                    s.frame = Some(PageFrame::new(true, true, true));
                    s.submit(t + ms(5), None, false);
                }
                for other in [Surface::Navigation, Surface::Home, Surface::Settings, Surface::Detail] {
                    if other != owner { s.replace_target(other) }
                }
                assert!(s.pending.is_some());
                s.replace_target(owner);
                s.replace_target(owner);
                assert!(s.pending.is_none());
                assert_eq!((s.first.count, s.finish.count, s.changed), (u64::from(seen), 0, 1));
                assert_eq!(s.groups.at(owner).changed, 1);
            }
        }
    }

    #[test]
    fn clipped_destinations_only_count_after_becoming_visible() {
        let start = Instant::now();
        let mut s = Session::new(start);
        s.view = Surface::Home;
        s.input(start, false);
        s.input(start + ms(1), false);
        s.frame = Some(PageFrame::new(true, true, false));
        s.submit(start + ms(11), None, false);
        assert_eq!((s.first.count, s.finish.count, s.changed), (0, 0, 1));
        s.frame = Some(PageFrame::new(true, true, true));
        s.submit(start + ms(45), None, false);
        assert_eq!((s.first.count, s.finish.count, s.changed), (1, 0, 1));
        s.frame = Some(PageFrame::new(true, false, true));
        s.submit(start + ms(171), None, false);
        assert_eq!((s.first.count, s.finish.count, s.changed), (1, 1, 1));
        s.input(start + ms(200), false);
        s.frame = Some(PageFrame::new(true, true, false));
        s.submit(start + ms(204), None, false);
        s.input(start + ms(210), false); // reverse while outside the clip
        s.frame = Some(PageFrame::new(false, false, true));
        s.submit(start + ms(211), None, false);
        assert_eq!((s.first.count, s.finish.count, s.changed), (2, 2, 2));
        s.input(start + ms(250), false);
        s.frame = Some(PageFrame::new(true, true, false));
        s.submit(start + ms(255), None, false);
        s.view = Surface::Settings;
        s.frame = Some(PageFrame::new(false, false, true));
        s.submit(start + ms(300), None, false);
        assert_eq!((s.first.count, s.finish.count, s.changed), (2, 2, 3));
    }

    #[test]
    fn dismissed_hud_stops_focus_but_finishes_the_visible_fade_interval() {
        let start = Instant::now();
        let mut s = Session::new(start);
        s.input(start, true);
        s.present(start + ms(10), None, true, true, false);
        s.replace_focus(true);
        s.present(start + ms(28), None, true, false, false);
        s.present(start + ms(44), None, false, false, false);
        s.present(start + ms(60), None, false, false, false);
        assert_eq!((s.first.count, s.finish.count, s.changed), (1, 0, 1));
        assert_eq!(s.hud.count, 2);
    }

    #[test]
    fn reversing_to_an_inflight_backdrop_counts_once_without_relabelling_the_job() {
        let start = Instant::now();
        let mut s = Session::new(start);
        for id in 1..=3 {
            s.cancel_hero();
            s.hero = Some(Hero { id, at: start, requested: false, reused: false, visible: false, first: false, done: false });
        }
        s.mark_reused(1);
        assert_eq!(s.reused, 0);
        s.mark_reused(3);
        s.mark_reused(3);
        s.stage(1, Phase::Upload, ms(4));
        s.request(3, start + ms(150), false, Duration::ZERO);
        assert_eq!((s.cold, s.reused, s.art[3].count, s.abandoned), (1, 1, 0, 2));
        s.interrupt();
        s.mark_reused(3);
        assert_eq!(s.reused, 1);
        assert_eq!(Session::new(start).reused, 0);
    }

    #[test]
    fn bounded_timings_show_real_counts_median_p95_and_the_longest_stall() {
        let mut h = Times::default();
        for n in 1..=99 { h.add(ms(n)) }
        h.add(ms(55000));
        assert_eq!((h.count, h.percentile(50), h.percentile(95), h.worst), (100, 50000, 95000, 55000000));
        assert_eq!(h.stalls("App"), "App over 1.5× median · 25 of 100");
        assert!(h.line("App").contains("n=100"));
        let mut last = 0;
        for us in [0,1,100,16900,32000,32001,512000,512001,4096000,4096001,50000000,u64::MAX] {
            let bin = Times::bin(us);
            assert!(bin >= last && bin < h.bins.len());
            last = bin;
        }
    }

    #[test]
    fn slow_submissions_include_the_bin_above_a_fractional_cutoff() {
        let mut h = Times::default();
        for _ in 0..7 { h.add(ms(33)) }
        h.add(ms(50));
        assert_eq!(h.stalls("App"), "App over 1.5× median · 1 of 8");
        let mut exact = Times::default();
        for _ in 0..7 { exact.add(ms(34)) }
        exact.add(ms(51));
        assert_eq!(exact.stalls("App"), "App over 1.5× median · 0 of 8");
    }

    #[test]
    fn submissions_exclude_idle_background_and_unrendered_interruptions() {
        let zero = Instant::now();
        let mut s = Session::new(zero);
        let at = |n| zero + ms(n);
        s.input(at(2), false);
        s.input(at(4), false);
        for (t, active) in [(12,true),(32,true),(64,false),(62000,false),(81000,true)] {
            s.frame = Some(PageFrame::new(active, active, true));
            s.submit(at(t), Some(ms(20)), false);
        }
        assert_eq!((s.first.count, s.first.worst, s.finish.worst, s.changed), (1,8000,60000,1));
        assert_eq!((s.frames.count, s.frames.worst, s.late), (2,32000,1));
        s.input(at(81001),false);
        s.interrupt();
        s.frame = Some(PageFrame::new(false, false, true));
        s.submit(at(180000), None, false);
        assert_eq!((s.frames.count,s.changed,s.first.count), (2,2,1));
        assert_eq!(s.cadence.count,2);
    }

    #[test]
    fn active_player_focus_uses_submitted_frames_and_ignores_ordinary_video() {
        let zero=Instant::now();
        let mut s=Session::new(zero);
        s.input(zero,true);
        for (time,active) in [(12,true),(32,true),(55,false),(500,false),(900,false)] {
            s.submit(zero+ms(time),None,active);
        }
        assert_eq!((s.hud.count,s.hud.worst,s.cadence.count),(2,23000,0));
        assert_eq!((s.first.worst,s.finish.worst), (12000,55000));
        assert!(s.summary().join(" ").contains("refresh unavailable"));
    }

    #[test]
    fn hidden_artwork_and_replaced_focus_cannot_finish_on_the_covering_view() {
        let start = Instant::now();
        let mut s = Session::new(start);
        s.hero = Some(Hero { id: 9, at: start, requested: true, reused: false, visible: false, first: false, done: false });
        s.input(start, false);
        s.stage(9, Phase::Queue, ms(5));
        s.replace_focus(false); // OK to open another page before the frame
        s.cancel_hero();
        s.stage(9, Phase::Fetch, ms(8000));
        s.frame = Some(PageFrame::new(false, false, true));
        s.submit(start+ms(9000), None, false);
        assert_eq!((s.first.count, s.finish.count, s.changed), (0,0,1));
        assert_eq!((s.visible.count, s.complete.count, s.abandoned), (0,0,1));
        assert_eq!((s.art[0].count, s.art[1].count), (1,0));
        s.input(start+ms(9001), true);
        s.submit(start+ms(9010), None, true);
        s.replace_focus(false);
        s.replace_focus(true); // the transport was covered before settling
        s.submit(start+ms(9020), None, false);
        assert_eq!((s.first.count, s.finish.count, s.changed), (1,0,2));
    }

    #[test]
    fn focus_to_art_uses_display_submission_and_never_charges_dwell_as_animation() {
        let zero = Instant::now();
        let mut s = Session::new(zero);
        s.hero = Some(Hero { id: 8, at: zero, requested: false, reused: false, visible: false, first: false, done: false });
        s.request(7,zero+ms(130),true,ms(20));
        s.request(8,zero+ms(170),false,ms(20));
        s.request(8,zero+ms(200),true,ms(50));
        assert_eq!((s.warm,s.cold,s.dwell.worst,s.row.worst),(0,1,150000,20000));
        s.frame = Some(PageFrame::new(false, false, true));
        s.submit(zero+ms(300),None,false);
        assert_eq!(s.visible.count,0);
        s.hero.as_mut().unwrap().first = true;
        s.frame = Some(PageFrame::new(true, false, true));
        s.submit(zero+ms(318),None,false);
        s.hero.as_mut().unwrap().done = true;
        s.frame = Some(PageFrame::new(false, false, true));
        s.submit(zero+ms(557),None,false);
        assert_eq!((s.frames.count,s.visible.worst,s.complete.worst),(1,318000,557000));
        assert!(s.hero.is_none());
        s.interrupt();
        assert_eq!(s.abandoned,0);
    }

    fn moves(s: &Session) -> (u64, u64, u64, u64) {
        (s.moves, s.timely, s.dropped_before, s.dropped_after)
    }

    #[test]
    fn every_move_counts_once_whether_or_not_it_reached_a_submission() {
        let zero = Instant::now();
        let mut s = Session::new(zero);
        for press in 0..100 {
            let start = zero + ms(press * 100);
            s.input(start, false);
            if press < 9 { continue }
            s.frame = Some(PageFrame::new(press == 9, press == 9, true));
            s.submit(start + ms(16), None, false);
        }
        assert_eq!(moves(&s), (100, 91, 9, 1));
        assert_eq!((s.first.count, s.finish.count, s.changed), (91, 90, 10));
        let lines = s.summary();
        assert!(lines.contains(&"Observed focus moves 100 · visible within 50 ms 91".to_string()));
        assert!(lines.contains(&"Moves interrupted before submission 9 · after 1".to_string()));
    }

    #[test]
    fn fifty_milliseconds_is_timely_once_and_a_waiting_move_stays_counted() {
        let zero = Instant::now();
        let mut s = Session::new(zero);
        for (n, wait) in [(0, ms(50)), (1, ms(50) + Duration::from_nanos(1))] {
            let start = zero + ms(n * 100);
            s.input(start, false);
            for frame in [wait, wait + ms(1)] {
                s.frame = Some(PageFrame::new(true, true, true));
                s.submit(start + frame, None, false);
            }
        }
        assert_eq!(moves(&s), (2, 1, 0, 1));
        s.input(zero + ms(300), false);
        assert_eq!(moves(&s), (3, 1, 0, 2));
        // Late visibility and a clipped destination are never timely.
        s.frame = Some(PageFrame::new(true, true, false));
        s.submit(zero + ms(310), None, false);
        s.interrupt();
        assert_eq!(moves(&s), (3, 1, 1, 2));
    }

    #[test]
    fn reversals_displacements_and_visibility_boundaries_keep_one_count_each() {
        let zero = Instant::now();
        let mut s = Session::new(zero);
        s.input(zero, false);
        s.frame = Some(PageFrame::new(true, true, true));
        s.submit(zero + ms(8), None, false);
        s.input(zero + ms(9), false); // reversed after it was seen
        s.input(zero + ms(10), false); // and again before a frame
        s.interrupt();
        s.interrupt();
        assert_eq!(moves(&s), (3, 1, 2, 1));
        s.displaced(3);
        s.input(zero + ms(20), true);
        s.present(zero + ms(30), None, true, false, false);
        s.replace_focus(true);
        assert_eq!(moves(&s), (7, 2, 5, 1));
        assert_eq!(s.changed, 6);
        // A key from before the page came back into view is not observed.
        s.since = zero + ms(100);
        s.input(zero + ms(99), false);
        assert_eq!(s.moves, 7);
    }

    #[test]
    fn a_long_gap_adds_the_refreshes_it_missed() {
        let zero = Instant::now();
        let mut s = Session::new(zero);
        let period = Duration::from_nanos(16_666_667);
        for i in 0..=20 {
            let slot = if i < 20 { i } else { 25 };
            s.frame = Some(PageFrame::new(true, true, true));
            s.submit(zero + period * slot, Some(period), false);
        }
        assert_eq!((s.frames.count, s.late), (20, 1));
        assert_eq!((s.fresh, s.slots, s.unpaced), (20, 25, 0));
        assert!(s.summary().contains(&"Moving refreshes with a new submission · 20 of 25".to_string()));
    }

    #[test]
    fn refreshes_round_to_the_nearest_period_with_the_tie_going_down() {
        for period in [ms(20), Duration::from_nanos(16_666_667)] {
            let half = period / 2;
            let tick = Duration::from_nanos(1);
            assert_eq!(refreshes(Duration::ZERO, period), 0);
            assert_eq!(refreshes(period, period), 1);
            assert_eq!(refreshes(period + half, period), 1);
            assert_eq!(refreshes(period + half + tick * 2, period), 2);
        }
        assert_eq!(refreshes(ms(30), ms(20)), 1);
        assert_eq!(refreshes(ms(30) + Duration::from_nanos(1), ms(20)), 2);
    }

    #[test]
    fn refreshes_are_only_counted_while_one_surface_moves_at_a_stable_period() {
        let zero = Instant::now();
        let mut s = Session::new(zero);
        let draw = |s: &mut Session, at: u64, view: Surface, active: bool, period: Option<u64>| {
            s.view = view;
            s.frame = Some(PageFrame::new(active, active, true));
            s.submit(zero + ms(at), period.map(ms), false);
        };
        draw(&mut s, 0, Surface::Home, true, Some(20));
        draw(&mut s, 20, Surface::Home, true, Some(20));
        draw(&mut s, 25, Surface::Home, true, Some(20)); // same refresh
        assert_eq!((s.fresh, s.slots), (1, 1));
        s.interrupt(); // hidden
        draw(&mut s, 5_000, Surface::Home, true, Some(20));
        draw(&mut s, 5_020, Surface::Home, false, Some(20)); // settles
        draw(&mut s, 9_000, Surface::Home, true, Some(20)); // after idle
        draw(&mut s, 9_020, Surface::Menu, true, Some(20)); // other surface
        assert_eq!((s.fresh, s.slots, s.unpaced), (2, 2, 0));
        draw(&mut s, 9_040, Surface::Menu, true, Some(10)); // period changes
        draw(&mut s, 9_060, Surface::Menu, true, None); // unknown
        draw(&mut s, 9_080, Surface::Menu, true, Some(500)); // invalid
        assert_eq!((s.fresh, s.slots, s.unpaced), (2, 2, 3));
        let unknown = Session::new(zero).summary();
        assert!(unknown.contains(&"Moving refreshes unknown · no stable display period".to_string()));
    }
}
