//! Per-playback observations. The stream clock, decoder and compositor
//! answer different questions. None establishes physical refresh or film lock.

mod osd;

use super::{About, Diag, PlaybackSession, PlayerAdapter, Row};
use plx_media::player;
use plx_media::spool::{SignalDelivery, SignalRate};
use plx_os::tv::signal::Picture;
use plx_playback_contract::feed::{VideoObservation, VideoSignal};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

const UNKNOWN: &str = "Unknown";
const GAP: Duration = Duration::from_millis(2500);
const SAMPLE: Duration = Duration::from_secs(4);
const READ_TIMEOUT: Duration = Duration::from_millis(1500);
const REFRESH: Duration = Duration::from_millis(2500);
const EXPIRY: Duration = Duration::from_secs(4);
type Key = (u32, u64);

fn key(f: VideoSignal) -> Key { (f.epoch, f.revision) }

pub(super) fn rate(value: Option<SignalRate>) -> String {
    match value {
        Some(SignalRate::Ratio(n, d)) if n > 0 && d > 0 && n as u64 <= d as u64 * 1000 => {
            if d == 1 { format!("{n} fps") } else { format!("{n}/{d} fps") }
        }
        Some(SignalRate::Decimal { units, places }) if units > 0 && places <= 18 => {
            let divisor = 10u64.pow(places as u32);
            let whole = units / divisor;
            if whole > 1000 { return UNKNOWN.into() }
            if places == 0 { return format!("{units} fps") }
            let tail = units % divisor;
            format!("{whole}.{tail:0width$} fps", width=places as usize)
        }
        Some(SignalRate::Variable) => "Variable".into(),
        _ => UNKNOWN.into(),
    }
}

fn recent(now: Instant, at: Option<Instant>) -> bool {
    at.and_then(|t| now.checked_duration_since(t)).is_some_and(|age| age <= GAP)
}

pub(super) fn drops(f: VideoSignal, now: Instant) -> String {
    if f.bound && f.drop_events > 0 && recent(now, f.last_drop) {
        format!("{} reported", f.drops)
    } else {
        UNKNOWN.into()
    }
}

// Compare clocks only. Even an exact multiple cannot establish panel
// timing, the TV's motion processing or the number of frames repeated.
fn osd_cadence(f: VideoSignal, stream: SignalRate, displayed: &Reading,
               (hz, error): (f64, f64)) -> Option<String> {
    let (n, d) = f.declared?;
    if n == 0 || d == 0 { return None }
    let (num, den) = match stream {
        SignalRate::Ratio(a, b) if a > 0 && b > 0 => (u128::from(a), u128::from(b)),
        SignalRate::Decimal { units, places } if places <= 18 => (u128::from(units), 10u128.pow(places.into())),
        _ => return None,
    };
    // Never round a decimal report to the nearest standard film rate.
    if num * u128::from(d) != den * u128::from(n) { return None }
    let fps = f64::from(n) / f64::from(d);
    if f.decoder_milli? != (fps * 1000.0).round() as i64 { return None }
    let expected = fps * displayed.interval.as_secs_f64();
    if (displayed.frames as f64 - expected).abs() > 2.0 { return None }
    if f.drops > 0 && f.last?.checked_duration_since(f.last_drop?)? <= displayed.interval {
        return None;
    }
    // Require enough precision to separate 120 from 120000/1001
    // (and equivalent pairs) before reporting an integer match.
    if hz <= 0.0 || error * 2.0 >= (hz / 1001.0).min(fps) { return None }
    let multiple = (hz / fps).round();
    if multiple >= 1.0 && (hz - multiple * fps).abs() <= error {
        Some(format!("{multiple:.0}:{multiple:.0} compatible"))
    } else {
        Some("No integer match".into())
    }
}

pub(super) struct Reading {
    pub(super) frames: u64,
    pub(super) interval: Duration,
}

impl Reading {
    pub(super) fn text(&self) -> String {
        let seconds = self.interval.as_secs_f64();
        format!("~{:.3} fps ({} in {:.2} s)", self.frames as f64 / seconds, self.frames, seconds)
    }
}

/// A rolling window of positive display callbacks. Retain the supplied frame
/// sums at the two endpoints, never substitute callback counts for frames.
#[derive(Default)]
pub(super) struct Window {
    // At most one anchor per half second, plus the endpoint at or before
    // the four-second cutoff. Busy redraws can be much faster than polling.
    anchors: std::collections::VecDeque<VideoSignal>,
    previous: Option<VideoSignal>,
}

impl Window {
    pub(super) fn observe(&mut self, f: VideoSignal, now: Instant) -> Option<Reading> {
        if !f.bound || f.shown == 0 || !recent(now, f.last) {
            self.anchors.clear();
            self.previous = None;
            return None;
        }
        let last = f.last?;
        if self.previous.as_ref().is_some_and(|p| {
            key(*p) != key(f) || f.shown < p.shown || f.batches < p.batches ||
                !recent(last, p.last)
        }) {
            self.anchors.clear();
        }
        self.previous = Some(f);
        if self.anchors.back().and_then(|v| v.last)
            .is_none_or(|t| last.saturating_duration_since(t) >= Duration::from_millis(500)) {
            self.anchors.push_back(f);
        }
        while self.anchors.get(1).and_then(|v| v.last)
            .is_some_and(|t| last.saturating_duration_since(t) >= SAMPLE) {
            self.anchors.pop_front();
        }
        let first = self.anchors.front()?;
        let interval = last.checked_duration_since(first.last?)?;
        let frames = f.shown.checked_sub(first.shown)?;
        let batches = f.batches.checked_sub(first.batches)?;
        (interval >= SAMPLE && batches >= 3 && frames > 0).then_some(Reading { frames, interval })
    }
}

// Keep bus registration, all reads and teardown off the rendering thread.
// Even if the platform blocks inside registration, there is at most one worker.
// Replacing the receiver discards a late result without joining the thread.
static READING: AtomicBool = AtomicBool::new(false);
struct ReadingGuard;
impl Drop for ReadingGuard {
    fn drop(&mut self) { READING.store(false, Ordering::Release); }
}

#[derive(Default)]
pub(super) struct Panel {
    window: Window,
    osd: osd::Timing,
    timing: Option<(Option<(u32,u32)>, Option<i64>, Option<u32>)>,
    feed: Option<Key>,
    busy: bool,
    speed: Option<i32>,
    pending: Option<(Key, Instant, Receiver<Option<Picture>>)>,
    sample: Option<(Key, Instant, Picture)>,
    polled: Option<Instant>,
    dirty: bool,
}

impl Panel {
    pub(super) fn clear(&mut self) {
        // A reset invalidates all values, not the limit on new bus calls.
        let mut osd = std::mem::take(&mut self.osd);
        osd.reset();
        *self = Self { polled: self.polled, osd, ..Self::default() };
    }
    pub(super) fn dirty(&self) -> bool { self.dirty }

    pub(super) fn frame(&mut self, ps: &PlaybackSession, pa: &PlayerAdapter, wait: bool) -> Option<VideoSignal> {
        let speed = player::effective_playback_rate(ps);
        let wait = wait || player::seek_pending(ps).is_some();
        let value = self.observe(pa.video_signal(), speed, wait);
        if let Some(k) = self.feed.filter(|_| !self.busy) {
            let now = Instant::now();
            self.dirty |= self.osd.poll(now);
            self.poll(k, now);
        }
        value
    }

    fn observe(&mut self, snapshot: VideoObservation, speed: Option<i32>, wait: bool) -> Option<VideoSignal> {
        let busy = snapshot.is_err() && !wait && self.speed == speed;
        if self.busy != busy {
            self.busy = busy;
            self.dirty = true;
        }
        // A concurrent callback supplies no sample. Hide live readings until
        // the next successful snapshot proves the epoch is still current.
        // Leave the timed window, receiver and last poll intact meanwhile.
        if busy { return None }
        let v = snapshot.ok().flatten();
        let next = v.filter(|v| !wait && v.bound).map(key);
        if self.feed != next || self.speed != speed {
            self.clear();
            self.dirty = true;
            self.feed = next;
            self.speed = speed;
        }
        let timing = v.filter(|_| next.is_some()).map(|f| (f.declared, f.decoder_milli, f.limit));
        if self.timing != timing {
            self.osd.reset();
            self.timing = timing;
            self.dirty = true;
        }
        v
    }

    pub(super) fn accept(&mut self, k: Key, at: Instant, value: Option<Picture>, current: Key, now: Instant) {
        let prior = self.sample.and_then(|(_,_,p)| p.rate);
        self.sample = value.filter(|_| k == current &&
            now.checked_duration_since(at).is_some_and(|age| age <= READ_TIMEOUT))
            .map(|p| (k, at, p));
        if let (Some(a), Some(b)) = (prior, self.sample.and_then(|(_,_,p)| p.rate)) {
            if a != b { self.osd.reset(); }
        }
        self.dirty = true;
    }

    pub(super) fn picture(&self, k: Key, now: Instant) -> Option<Picture> {
        let (seen, at, value) = self.sample?;
        (seen == k && now.checked_duration_since(at)? < EXPIRY).then_some(value)
    }

    fn poll(&mut self, current: Key, now: Instant) {
        if let Some((k, at, rx)) = self.pending.take() {
            match rx.try_recv() {
                Ok(value) => self.accept(k, at, value, current, now),
                Err(TryRecvError::Empty) if now.saturating_duration_since(at) < READ_TIMEOUT => {
                    self.pending = Some((k, at, rx));
                }
                Err(_) => self.accept(k, at, None, current, now),
            }
        }
        if self.sample.is_some() && self.picture(current, now).is_none() {
            self.sample = None;
            self.dirty = true;
        }
        if self.pending.is_some() || self.polled.is_some_and(|t| now.saturating_duration_since(t) < REFRESH) {
            return;
        }
        self.polled = Some(now);
        if READING.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).is_err() { return }
        let guard = ReadingGuard;
        let (tx, rx) = mpsc::sync_channel(1);
        let started = std::thread::Builder::new().name("video-info".into()).spawn(move || {
            let _guard = guard;
            let _ = tx.try_send(plx_os::tv::signal::read());
        });
        if started.is_ok() { self.pending = Some((current, now, rx)); }
    }

    pub(super) fn rows(&mut self, about: Option<&About>, v: Option<VideoSignal>, d: &Diag) -> Vec<Vec<Row>> {
        self.rows_at(about, v, d, Instant::now())
    }

    fn rows_at(&mut self, about: Option<&About>, v: Option<VideoSignal>, d: &Diag, now: Instant) -> Vec<Vec<Row>> {
        self.dirty = false;
        let src = about.and_then(|a| a.words.signal);
        let label = |v: Option<&'static str>| v.unwrap_or(UNKNOWN).to_owned();
        let delivery = src.map(|s| match s.delivery {
            SignalDelivery::Direct => "Direct play",
            SignalDelivery::Remux => "Silo remux",
            SignalDelivery::Transcode => "Silo transcode",
            SignalDelivery::Unknown => UNKNOWN,
        });
        let source_size = src.filter(|s| s.width > 0 && s.height > 0)
            .map(|s| format!("{} × {}", s.width, s.height)).unwrap_or_else(|| UNKNOWN.into());
        let declared = v.and_then(|f| f.declared).map(|(n, den)| SignalRate::Ratio(n, den));
        let limit = v.and_then(|f| f.limit).map(|v| format!("{v} fps max")).unwrap_or_else(|| UNKNOWN.into());
        let active = v.filter(|f| self.feed == Some(key(*f)));
        let pts = if active.is_some() && d.fed_v > 0 && d.fed_v_pts >= 0 {
            format!("{} ns", d.fed_v_pts)
        } else { UNKNOWN.into() };
        let report = active.and_then(|f| f.decoder_milli)
            .map(|milli| format!("{}.{:03} fps", milli / 1000, milli % 1000))
            .unwrap_or_else(|| UNKNOWN.into());
        let reading = active.and_then(|f| self.window.observe(f, now));
        let cadence = active.filter(|_| self.speed == Some(1000)).and_then(|f| {
            osd_cadence(f, src?.stream?, reading.as_ref()?, self.osd.sample(now)?)
        });
        let shown = reading.map(|v| v.text()).unwrap_or_else(|| UNKNOWN.into());
        let lost = active.map(|v| drops(v, now)).unwrap_or_else(|| UNKNOWN.into());
        let matched = active.and_then(|f| self.picture(key(f), now)).filter(|p| {
            (d.video_w <= 0 || p.width == d.video_w as u32) &&
            (d.video_h <= 0 || p.height == d.video_h as u32)
        });
        let tv = matched.unwrap_or_default();
        let main = matched.map(|p| format!("{} × {} · {}", p.width, p.height, label(p.range)))
            .unwrap_or_else(|| UNKNOWN.into());
        let fps = tv.rate.map(|v| format!("{v} fps")).unwrap_or_else(|| UNKNOWN.into());
        let mut picture = vec![
            ("Main video", main), ("Main rate", fps), ("Picture", label(tv.mode)),
            ("Real Cinema", label(tv.cinema)), ("TruMotion", label(tv.motion)),
        ];
        if tv.motion == Some("User") {
            let value = |x: Option<u8>| x.map(|n| n.to_string()).unwrap_or_else(|| UNKNOWN.into());
            picture.push(("Judder/Blur", format!("{} / {}", value(tv.judder), value(tv.blur))));
        }
        picture.push(("Motion Pro", label(tv.pro)));
        vec![
            vec![("Source size", source_size), ("Source rate", rate(src.and_then(|s| s.source))),
                 ("Delivery", label(delivery)), ("Stream rate", rate(src.and_then(|s| s.stream)))],
            vec![("Sent to LG", rate(declared)), ("Decoder limit", limit), ("Feed PTS", pts),
                 ("Decoder", report), ("Displayed", shown), ("Dropped", lost)],
            picture,
            vec![("OSD timing (est.)", active.and_then(|_| self.osd.label(now))
                        .unwrap_or_else(|| UNKNOWN.into())),
                 ("Cadence at OSD", cadence.unwrap_or_else(|| UNKNOWN.into())),
                 ("Actual repeats", "Unverified".into()),
                 ("Panel refresh", UNKNOWN.into())],
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use plx_playback_contract::feed::SignalBusy;

    #[test]
    fn video_signal_osd_follows_active_session_timing_and_resets_on_pause_or_seek() {
        let t=Instant::now()+Duration::from_secs(8);
        let d=Diag::default();
        for change in 0..10 {
            let mut panel=Panel::default();
            let mut v=VideoSignal { epoch:8, revision:1, bound:true, declared:Some((24000,1001)),
                decoder_milli:Some(23976), ..VideoSignal::default() };
            let frame=panel.observe(Ok(Some(v)),Some(1000),false);
            panel.osd=osd::fixture(t);
            let rows=panel.rows_at(None,frame,&d,t);
            let read=|rows:Vec<Vec<Row>>| rows.into_iter().flatten().find(|row| row.0=="OSD timing (est.)").unwrap().1;
            assert_eq!(rows.last().unwrap().last().unwrap().1,UNKNOWN);
            assert!(read(rows).starts_with("100.0 ±"));
            let mut speed=Some(1000);
            let mut wait=false;
            match change {
                0=>v.epoch+=1,
                1=>v.revision+=1,
                2=>v.declared=Some((24,1)),
                3=>v.decoder_milli=Some(24000),
                4=>v.bound=false,
                5=>speed=Some(500),
                6=>wait=true,
                7=>panel.clear(),
                8=>v.limit=Some(60),
                _=>{
                    let mut p=Picture{rate:Some(24.0),..Picture::default()};
                    panel.accept(key(v),t,Some(p),key(v),t);
                    p.rate=Some(25.0);
                    panel.accept(key(v),t,Some(p),key(v),t);
                }
            };
            let frame=panel.observe(Ok(Some(v)),speed,wait);
            assert_eq!(read(panel.rows_at(None,frame,&d,t)),UNKNOWN,"case {change}");
            assert!(panel.osd.label(t).is_none());
        }
    }

    #[test]
    fn video_signal_osd_hides_on_contention_and_rechecks_when_observation_returns() {
        let t=Instant::now()+Duration::from_secs(8);
        let mut panel=Panel::default();
        let mut v=VideoSignal { epoch:9,revision:0,bound:true,..VideoSignal::default() };
        panel.observe(Ok(Some(v)),Some(1000),false);
        panel.osd=osd::fixture(t);
        let read=|rows:Vec<Vec<Row>>| rows.into_iter().flatten().find(|row| row.0=="OSD timing (est.)").unwrap().1;
        let frame=panel.observe(Err(SignalBusy),Some(1000),false);
        assert_eq!(read(panel.rows_at(None,frame,&Diag::default(),t)),UNKNOWN);
        v.revision+=1;
        let frame=panel.observe(Ok(Some(v)),Some(1000),false);
        assert_eq!(read(panel.rows_at(None,frame,&Diag::default(),t)),UNKNOWN);
    }

    #[test]
    fn video_signal_osd_estimate_is_separate_from_panel_refresh_and_unknown_before_sampling() {
        let t = Instant::now();
        let mut panel = Panel::default();
        let v = VideoSignal { epoch: 5, revision: 1, bound: true, ..VideoSignal::default() };
        let frame = panel.observe(Ok(Some(v)), Some(1000), false);
        let rows = panel.rows_at(None, frame, &Diag::default(), t);
        let read = |key| rows.iter().flatten().find(|row| row.0 == key).map(|row| row.1.as_str());
        assert_eq!(read("OSD timing (est.)"), Some("Unknown"));
        assert_eq!(read("Panel refresh"), Some("Unknown"));
    }

    #[test]
    fn video_signal_frequent_busy_redraws_preserve_four_seconds_of_displayed_frames() {
        let start = Instant::now();
        let mut panel = Panel::default();
        let d = Diag::default();
        let displayed = |panel: &mut Panel, snapshot, t| {
            let frame = panel.observe(snapshot, Some(1000), false);
            assert!(panel.dirty());
            let rows = panel.rows_at(None, frame, &d, t);
            assert!(!panel.dirty());
            rows.into_iter().flatten().find(|row| row.0 == "Displayed").unwrap().1
        };
        panel.polled = Some(start);
        for i in 0..=30 {
            let t = start + Duration::from_millis(i * 200);
            let f = VideoSignal { bound: true, epoch: 1, revision: 1, last: Some(t),
                shown: 5 * (i + 1), batches: i + 1, ..VideoSignal::default() };
            if i > 0 {
                assert_eq!(displayed(&mut panel, Err(SignalBusy), t), UNKNOWN);
            }
            let rate = displayed(&mut panel, Ok(Some(f)), t);
            if i < 20 {
                assert_eq!(rate, UNKNOWN);
            } else {
                assert!(rate.starts_with("~25.000 fps"), "frame batch {i}: {rate}");
            }
            assert_eq!(panel.polled, Some(start));
        }
    }

    #[test]
    fn video_signal_baselines_are_bounded_and_gaps_use_the_latest_observation() {
        let start = Instant::now();
        let mut window = Window::default();
        let mut f = VideoSignal { bound: true, epoch: 1, revision: 1, ..VideoSignal::default() };
        for ms in 0..=10_400 {
            let at = start + Duration::from_millis(ms);
            f.last = Some(at);
            f.shown += 1;
            f.batches += 1;
            let rate = window.observe(f, at);
            assert!(window.anchors.len() <= 9);
            assert_eq!(rate.is_some(), ms >= 4000);
        }
        // The last anchor is 2.8 s old, but the latest observation is only 2.4 s old.
        for (ms, live) in [(12_800, true), (15_301, false)] {
            let at = start + Duration::from_millis(ms);
            f.last = Some(at);
            f.shown += 1;
            f.batches += 1;
            assert_eq!(window.observe(f, at).is_some(), live);
        }
        assert_eq!(window.anchors.len(), 1);
    }

    #[test]
    fn video_signal_contention_keeps_the_window_but_cannot_extend_a_stale_sample() {
        let start = Instant::now();
        let mut panel = Panel::default();
        let mut f = VideoSignal { epoch: 1, revision: 3, bound: true, ..VideoSignal::default() };
        let report = Picture { width: 1920, height: 1080, ..Picture::default() };
        for s in 0..=4 {
            let at = start + Duration::from_secs(s);
            f.last = Some(at);
            f.shown = 3 + s * 24;
            f.batches = 1 + s * 5;
            let sample = panel.observe(Ok(Some(f)), Some(1000), false).unwrap();
            let reading = panel.window.observe(sample, at);
            if s == 0 {
                panel.polled = Some(start);
                panel.accept(key(f), start, Some(report), key(f), start);
            }
            if s == 4 { assert_eq!(reading.unwrap().frames, 96) }
            assert!(panel.observe(Err(SignalBusy), Some(1000), false).is_none());
            assert_eq!(panel.polled, Some(start));
            assert_eq!(panel.picture(key(f), at).is_some(), s < 4);
        }
        f.revision += 1;
        panel.observe(Ok(Some(f)), Some(1000), false);
        assert!(panel.window.anchors.is_empty() && panel.window.previous.is_none() && panel.sample.is_none());
        assert_eq!(panel.polled, Some(start));
        panel.observe(Err(SignalBusy), Some(1000), true);
        assert!(panel.feed.is_none());
        panel.observe(Ok(Some(f)), Some(1000), false);
        panel.observe(Ok(None), Some(1000), false);
        assert!(panel.feed.is_none());
    }

    fn measured_rows(n: u32, d: u32, ticks: u64, step: u64, samples: u64,
                     change: &str) -> Vec<Vec<Row>> {
        let start = Instant::now();
        let now = start + Duration::from_secs(130);
        let mut panel = Panel::default();
        let mut about = About::default();
        let rate = SignalRate::Ratio(n, d);
        let stream = match change {
            "missing" => None,
            "variable" => Some(SignalRate::Variable),
            "different" => Some(SignalRate::Ratio(30000, 1001)),
            "decimal" => Some(SignalRate::Decimal { units: 23976, places: 3 }),
            "exact decimal" => Some(SignalRate::Decimal { units: 24000, places: 3 }),
            _ => Some(rate),
        };
        about.words.signal = Some(plx_media::spool::SourceSignal {
            source: Some(SignalRate::Ratio(30, 1)), stream,
            delivery: SignalDelivery::Transcode, width: 1920, height: 1080,
        });
        let mut f = VideoSignal { epoch: 5, revision: 1, bound: true,
            declared: Some((n, d)), decoder_milli: Some((i64::from(n) * 1000 + i64::from(d) / 2) / i64::from(d)),
            ..VideoSignal::default() };
        match change {
            "decoder" => f.decoder_milli = Some(25_000),
            "no decoder" => f.decoder_milli = None,
            "no declaration" => f.declared = None,
            "drops" => { f.drop_events = 1; f.drops = 3; f.last_drop = Some(now - Duration::from_secs(3)); }
            _ => {}
        }
        let speed = if change == "speed" { Some(1500) } else { Some(1000) };
        let mut frame = None;
        for i in 0..=4 {
            let at = now - Duration::from_secs(4 - i);
            f.batches = 1 + i;
            f.shown = 1 + if change == "slow" { i * 18 } else { i * u64::from(n) / u64::from(d) };
            f.last = Some(at);
            frame = panel.observe(Ok(Some(f)), speed, false);
            if i < 4 { panel.rows_at(Some(&about), frame, &Diag::default(), at); }
        }
        let at = if change == "stale" { now - Duration::from_secs(3) } else { now };
        panel.osd = osd::clock_fixture(at, ticks, step, samples);
        if change == "busy" { frame = panel.observe(Err(SignalBusy), speed, false); }
        if change == "seek" { frame = panel.observe(Ok(Some(f)), speed, true); }
        if change == "revision" { f.revision += 1; frame = panel.observe(Ok(Some(f)), speed, false); }
        panel.rows_at(Some(&about), frame, &Diag::default(), now)
    }

    fn assert_timing(rows: Vec<Vec<Row>>, expected: &str) {
        let read = |key| rows.iter().flatten().find(|r| r.0 == key).map(|r| r.1.as_str());
        assert_eq!(read("Cadence at OSD"), Some(expected));
        assert_eq!(read("Actual repeats"), Some("Unverified"));
        assert_eq!(read("Panel refresh"), Some(UNKNOWN));
    }

    #[test]
    fn video_signal_clock_ratio_uses_the_delivered_stream_and_never_promises_panel_repeats() {
        for (n, d, ticks, step, expected) in [
            (24_000, 1001, 120, 1001, "5:5 compatible"),
            (24, 1, 120, 1000, "5:5 compatible"),
            (25, 1, 100, 1000, "4:4 compatible"),
            (50, 1, 100, 1000, "2:2 compatible"),
            (60_000, 1001, 120, 1001, "2:2 compatible"),
            (24, 1, 60, 1000, "No integer match"),
            (24, 1, 120, 1001, "No integer match"),
            (24_000, 1001, 120, 1000, "No integer match"),
        ] {
            assert_timing(measured_rows(n, d, ticks, step, 100, ""), expected);
        }
        assert_timing(measured_rows(24, 1, 120, 1000, 100, "exact decimal"), "5:5 compatible");
    }

    #[test]
    fn video_signal_clock_ratio_requires_fresh_unambiguous_normal_playback() {
        assert_timing(measured_rows(24, 1, 120, 1000, 4, ""), UNKNOWN);
        for case in ["missing", "variable", "different", "decoder", "no decoder", "no declaration",
                     "speed", "stale", "busy", "seek", "revision", "slow", "drops", "decimal"] {
            assert_timing(measured_rows(24_000, 1001, 120, 1001, 100, case), UNKNOWN);
        }
    }
}
