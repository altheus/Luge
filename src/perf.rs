//! Opt-in, local measurements. Only distributions and counts survive a
//! submission. Times still in flight are discarded across visibility changes.
//! A window swap is a submission, never evidence of panel presentation.
use std::sync::{Mutex, atomic::{AtomicU64, Ordering}};
use std::time::{Duration, Instant};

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
        if let Some(h) = s.hero.as_ref().filter(|h| h.requested) { id = h.id }
    });
    id
}
pub fn stage(id: u64, phase: Phase, duration: Duration) {
    if id != 0 { record(ticket(), |s| s.stage(id, phase, duration)) }
}
pub fn hide_artwork() { record(ticket(), Session::cancel_hero) }
pub fn player_displaced(n: u32) {
    if n > 0 { record(ticket(), |s| s.changed += u64::from(n)) }
}
pub fn focus_replaced(player: bool) { record(ticket(), |s| s.replace_focus(player)) }

pub fn input(at: Instant, player: bool) {
    record(ticket(), |s| s.input(at, player));
}
pub fn drawn(active: bool, focus: bool) {
    record(ticket(), |s| s.frame = Some((active, focus)));
}
pub fn submitted(now: Instant, interval: Option<Duration>, hud_active: bool) {
    record(ticket(), |s| s.submit(now, interval, hud_active));
}
pub fn hero_start(at: Instant) -> u64 {
    let mut id = 0;
    record(ticket(), |s| {
        if at >= s.since {
            id = serial();
            s.cancel_hero();
            s.hero = Some(Hero { id, at, requested: false, visible: false, first: false, done: false });
        }
    });
    id
}
pub fn hero_request(id: u64, now: Instant, cached: bool, hold: Duration) {
    if id != 0 { record(ticket(), |s| s.request(id, now, cached, hold)) }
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
        Self { bins: vec![0; 1537].into_boxed_slice(), count: 0, worst: 0 }
    }
}
impl Times {
    fn bin(us: u64) -> usize {
        match us {
            0..=32_000 => us.div_ceil(100) as usize,
            32_001..=512_000 => 320 + (us - 32_000).div_ceil(1_000) as usize,
            512_001..=4_096_000 => 800 + (us - 512_000).div_ceil(8_000) as usize,
            _ => 1248 + (us - 4_096_000).div_ceil(100_000).min(288) as usize,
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
    fn percentile(&self, p: u64) -> u64 {
        let wanted = (self.count * p).div_ceil(100);
        let mut total = 0;
        for (i, &n) in self.bins.iter().enumerate() {
            total += u64::from(n);
            if total >= wanted {
                let bound = match i as u64 {
                    i @ 0..=320 => i * 100,
                    i @ 321..=800 => 32_000 + (i - 320) * 1_000,
                    i @ 801..=1248 => 512_000 + (i - 800) * 8_000,
                    i @ 1249..=1535 => 4_096_000 + (i - 1248) * 100_000,
                    _ => self.worst,
                };
                return bound.min(self.worst)
            }
        }
        self.worst
    }
    // When SDL cannot report a screen interval, still compare each run
    // with its own observed submission cadence without calling it refresh.
    fn stalls(&self, label: &str) -> String {
        if self.count < 8 { return format!("{label} slow intervals · need 8 samples") }
        let median = self.percentile(50);
        let limit = Self::bin(median.saturating_add(median / 2));
        let late: u64 = self.bins[limit+1..].iter().map(|&n| u64::from(n)).sum();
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
    visible: bool,
    first: bool,
    done: bool,
}
struct Session {
    running: bool,
    since: Instant,
    frame: Option<(bool, bool)>,
    previous: Option<(Instant, bool, Option<Duration>)>,
    pending: Option<(Instant, bool, bool)>,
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
}

impl Session {
    fn new(since: Instant) -> Self {
        Self {
            running: true, since, frame: None, previous: None, pending: None, hero: None,
            frames: Times::default(), hud: Times::default(), first: Times::default(), finish: Times::default(),
            dwell: Times::default(), row: Times::default(), art: Default::default(), visible: Times::default(),
            complete: Times::default(), cadence: Times::default(), late: 0, changed: 0, abandoned: 0, warm: 0, cold: 0,
        }
    }
    fn cancel_hero(&mut self) {
        if self.hero.take().is_some() { self.abandoned += 1 }
    }
    fn stage(&mut self, id: u64, phase: Phase, duration: Duration) {
        if self.hero.as_ref().is_some_and(|h| h.id == id && h.requested) {
            self.art[phase as usize].add(duration)
        }
    }
    fn replace_focus(&mut self, player: bool) {
        if player && self.previous.is_some_and(|(_, hud, _)| hud) { self.previous = None }
        if self.pending.is_some_and(|(_, _, from_player)| from_player == player) {
            self.pending = None;
            self.changed += 1;
        }
    }
    fn interrupt(&mut self) {
        self.previous = None;
        self.frame = None;
        if self.pending.take().is_some() { self.changed += 1 }
        self.cancel_hero();
    }
    fn input(&mut self, at: Instant, player: bool) {
        if at < self.since { return }
        if self.pending.replace((at, false, player)).is_some() { self.changed += 1 }
    }
    fn request(&mut self, id: u64, now: Instant, cached: bool, hold: Duration) {
        let Some(h) = self.hero.as_mut().filter(|h| h.id == id && !h.requested) else { return };
        h.requested = true;
        let elapsed = now.saturating_duration_since(h.at);
        self.dwell.add(elapsed.saturating_sub(hold));
        self.row.add(hold.min(elapsed));
        if cached { self.warm += 1 } else { self.cold += 1 }
    }
    fn submit(&mut self, now: Instant, interval: Option<Duration>, hud_active: bool) {
        let frame = self.frame.take();
        if let Some((at, reported, player)) = self.pending.as_mut() {
            if *player == frame.is_none() {
                let elapsed = now.saturating_duration_since(*at);
                if !*reported { self.first.add(elapsed); *reported = true }
                if !frame.map_or(hud_active, |(_, focus)| focus) {
                    self.finish.add(elapsed);
                    self.pending = None;
                }
            } else {
                self.pending = None;
                self.changed += 1;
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
        let active = frame.map_or(hud_active, |(active, _)| active);
        let period = interval.filter(|t| (Duration::from_millis(2)..=Duration::from_millis(100)).contains(t));
        if let Some((last, was_hud, prior)) = self.previous.take() {
            if was_hud == hud && now > last {
                let elapsed = now - last;
                if hud { self.hud.add(elapsed) } else { self.frames.add(elapsed) }
                if let Some(p) = period.filter(|p| Some(*p) == prior) {
                    self.cadence.add(p);
                    // Allow half an interval for swap jitter. This counts
                    // late submissions, not dropped display frames.
                    if elapsed > p + p / 2 { self.late += 1 }
                }
            }
        }
        if active { self.previous = Some((now, hud, period)); }
    }
    fn summary(&self) -> Vec<String> {
        let pace = if self.cadence.count > 0 {
            format!("Late submissions (>1.5 intervals) · {} of {}", self.late, self.cadence.count)
        } else { "Display refresh unavailable · submission times only".into() };
        vec![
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
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ms(n: u64) -> Duration { Duration::from_millis(n) }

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
    fn submissions_exclude_idle_background_and_unrendered_interruptions() {
        let zero = Instant::now();
        let mut s = Session::new(zero);
        let at = |n| zero + ms(n);
        s.input(at(2), false);
        s.input(at(4), false);
        for (t, active) in [(12,true),(32,true),(64,false),(62000,false),(81000,true)] {
            s.frame = Some((active,active));
            s.submit(at(t), Some(ms(20)), false);
        }
        assert_eq!((s.first.count, s.first.worst, s.finish.worst, s.changed), (1,8000,60000,1));
        assert_eq!((s.frames.count, s.frames.worst, s.late), (2,32000,1));
        s.input(at(81001),false);
        s.interrupt();
        s.frame = Some((false,false));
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
        s.hero = Some(Hero { id: 9, at: start, requested: true, visible: false, first: false, done: false });
        s.input(start, false);
        s.stage(9, Phase::Queue, ms(5));
        s.replace_focus(false); // OK to open another page before the frame
        s.cancel_hero();
        s.stage(9, Phase::Fetch, ms(8000));
        s.frame = Some((false, false));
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
        s.hero = Some(Hero { id: 8, at: zero, requested: false, visible: false, first: false, done: false });
        s.request(7,zero+ms(130),true,ms(20));
        s.request(8,zero+ms(170),false,ms(20));
        s.request(8,zero+ms(200),true,ms(50));
        assert_eq!((s.warm,s.cold,s.dwell.worst,s.row.worst),(0,1,150000,20000));
        s.frame = Some((false,false));
        s.submit(zero+ms(300),None,false);
        assert_eq!(s.visible.count,0);
        s.hero.as_mut().unwrap().first = true;
        s.frame = Some((true,false));
        s.submit(zero+ms(318),None,false);
        s.hero.as_mut().unwrap().done = true;
        s.frame = Some((false,false));
        s.submit(zero+ms(557),None,false);
        assert_eq!((s.frames.count,s.visible.worst,s.complete.worst),(1,318000,557000));
        assert!(s.hero.is_none());
        s.interrupt();
        assert_eq!(s.abandoned,0);
    }
}
