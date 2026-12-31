//! Timing of the OSD interrupt, never a measurement of panel scanout.
//! Only the bounded counter vector and monotonic sample times leave the reader.
use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

const PERIOD: Duration = Duration::from_secs(1);
const MAX_GAP: Duration = Duration::from_millis(2500);
const MAX_READ: Duration = Duration::from_millis(40);
const DEADLINE: Duration = Duration::from_millis(500);
const MIN_SPAN: Duration = Duration::from_secs(4);
const MAX_SPAN: Duration = Duration::from_secs(120);
const MAX_BYTES: usize = 256 * 1024;
const MAX_CPUS: usize = 64;

#[derive(Clone, Debug)]
struct Count {
    irq: u32,
    cpus: Vec<(u16, u64)>,
    total: u64,
}

fn number(s: &str) -> Option<u64> {
    if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) { s.parse().ok() } else { None }
}

fn parse(input: &str) -> Option<Count> {
    if !input.ends_with('\n') || input.as_bytes().contains(&0) { return None }
    let mut lines = input.lines();
    let mut ids = Vec::new();
    for token in lines.next()?.split_ascii_whitespace() {
        let id = u16::try_from(number(token.strip_prefix("CPU")?)?).ok()?;
        if ids.len() >= MAX_CPUS || ids.last().is_some_and(|&last| last >= id) { return None }
        ids.push(id);
    }
    if ids.is_empty() { return None }
    let mut found = None;
    for line in lines {
        // A shared IRQ is not a dedicated OSD counter. A substring in an
        // unrelated driver name must never be treated as the action.
        if !line.split(|c: char| c.is_ascii_whitespace() || c == ',').any(|s| s == "osd_irq") { continue }
        if found.is_some() || line.contains(',') { return None }
        let (prefix, rest) = line.split_once(':')?;
        let irq = u32::try_from(number(prefix.trim())?).ok()?;
        let mut fields = rest.split_ascii_whitespace();
        let mut cpus = Vec::with_capacity(ids.len());
        let mut total = 0u64;
        for &id in &ids {
            let n = number(fields.next()?)?;
            total = total.checked_add(n)?;
            cpus.push((id, n));
        }
        let mut field = fields.next()?;
        // A controller name may be followed by a numeric hardware IRQ.
        // Another numeric column before the name means a mismatched header.
        if !field.starts_with(|c: char| c.is_ascii_alphabetic()) { return None }
        for item in fields {
            if field == "osd_irq" { return None }
            field = item;
        }
        if field != "osd_irq" { return None }
        found = Some(Count { irq, cpus, total });
    }
    found
}

fn read_counter(mut file: impl Read) -> Option<Count> {
    let mut bytes = Vec::with_capacity(4096);
    let mut buf = [0; 4096];
    loop {
        // Fail closed on EINTR and truncated or oversized reads.
        let n = file.read(&mut buf).ok()?;
        if n == 0 { break }
        if bytes.len() + n > MAX_BYTES { return None }
        bytes.extend_from_slice(&buf[..n]);
    }
    parse(std::str::from_utf8(&bytes).ok()?)
}

#[derive(Clone)]
struct Point {
    count: Count,
    at: Instant,
    read: Duration,
}

fn measure<R: Read>(open: impl FnOnce() -> std::io::Result<R>) -> Option<Point> {
    let start = Instant::now();
    let count = read_counter(open().ok()?)?;
    let read = Instant::now().checked_duration_since(start)?;
    if read > MAX_READ { return None }
    Some(Point { count, at: start + read / 2, read })
}

impl Point {
    fn follows(&self, earlier: &Self) -> bool {
        let (a,b) = (&earlier.count, &self.count);
        if a.irq != b.irq || a.cpus.len() != b.cpus.len()
            || a.cpus.iter().zip(&b.cpus).any(|(&(id,x),&(next,y))| id != next || y < x) {
            return false
        }
        let Some(gap) = self.at.checked_duration_since(earlier.at) else { return false };
        if gap < PERIOD / 2 || gap > MAX_GAP { return false }
        let Some(ticks) = b.total.checked_sub(a.total) else { return false };
        (1.0..=1000.0).contains(&(ticks as f64 / gap.as_secs_f64()))
    }
}

// Retain scalar checkpoints only. Every prefix and suffix must admit a
// common rate. One noisy one-second delta cannot distinguish 119.88 from
// 120, but a sustained change separates the two ranges over longer spans.
#[derive(Clone, Copy)]
struct Stamp {
    at: Instant,
    total: u64,
    read: Duration,
}

impl From<&Point> for Stamp {
    fn from(p: &Point) -> Self { Self { at: p.at, total: p.count.total, read: p.read } }
}

impl Stamp {
    fn constrain(self, earlier: Self, low: &mut f64, high: &mut f64) -> bool {
        let span = self.at.duration_since(earlier.at).as_secs_f64();
        let delta = (self.total - earlier.total) as f64;
        let margin = (self.read + earlier.read).as_secs_f64() / 2.0;
        // A periodic count can straddle either boundary. The combined
        // phase difference is less than one tick, plus the time to read.
        *low = low.max((delta - 1.0) / (span + margin));
        *high = high.min((delta + 1.0) / (span - margin));
        *low <= *high + 1e-9
    }
}

#[derive(Default)]
struct Series {
    history: std::collections::VecDeque<Stamp>,
    last: Option<Point>,
    estimate: Option<(f64, f64)>,
}

impl Series {
    fn clear(&mut self) {
        self.history.clear();
        self.last = None;
        self.estimate = None;
    }

    fn consistent(&self, end: Stamp) -> bool {
        let Some(&first) = self.history.front() else { return true };
        let (mut low, mut high) = (0.0, f64::INFINITY);
        self.history.iter().all(|&part| {
            (part.at == first.at || part.constrain(first, &mut low, &mut high))
                && end.constrain(part, &mut low, &mut high)
        })
    }

    fn observe(&mut self, value: Option<Point>, now: Instant) {
        let Some(p) = value.filter(|p| p.read <= MAX_READ &&
            now.checked_duration_since(p.at).is_some_and(|d| d < DEADLINE)) else {
            return self.clear()
        };
        let next = Stamp::from(&p);
        if self.last.as_ref().is_some_and(|prev| !p.follows(prev)) {
            self.clear();
        }
        // Minimum gap and expiry bound this to 241 small scalar checkpoints.
        while self.history.front().is_some_and(|a| next.at.duration_since(a.at) > MAX_SPAN) {
            self.history.pop_front();
        }
        if !self.consistent(next) { self.clear(); }
        self.history.push_back(next);
        self.estimate = self.history.front().and_then(|first| {
            let span = next.at.duration_since(first.at);
            if span < MIN_SPAN || self.history.len() < 5 { return None }
            let elapsed = span.as_secs_f64();
            let uncertainty = (next.read + first.read).as_secs_f64() / 2.0;
            let rate = (next.total - first.total) as f64 / elapsed;
            let error = (2.0 + rate * uncertainty) / (elapsed - uncertainty);
            Some((rate, error))
        });
        self.last = Some(p);
    }

    fn sample(&self, now: Instant) -> Option<(f64, f64)> {
        if now.checked_duration_since(self.last.as_ref()?.at)? >= MAX_GAP { return None }
        self.estimate
    }

    fn label(&self, now: Instant) -> Option<String> {
        let (hz, error) = self.sample(now)?;
        let places = if error < 0.1 { 2 } else { 1 };
        let scale = if places == 2 { 100.0 } else { 10.0 };
        let bound = (error * scale).ceil() / scale;
        Some(format!("{hz:.places$} ± {bound:.places$} Hz"))
    }
}


static READING: AtomicBool = AtomicBool::new(false);

struct Guard;
impl Drop for Guard {
    fn drop(&mut self) { READING.store(false, Ordering::Release); }
}

struct Worker {
    request: SyncSender<Instant>,
    reply: Receiver<Option<Point>>,
    live: Arc<AtomicBool>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        // Closing the request channel wakes an idle reader. Never join a
        // blocked platform read from the playback thread.
        self.live.store(false, Ordering::Release);
    }
}

impl Worker {
    fn start() -> Option<Self> {
        if !cfg!(all(target_os = "linux", target_arch = "arm", not(test))) { return None }
        Self::spawn(|| measure(|| std::fs::File::open("/proc/interrupts")))
    }

    fn spawn(read: impl Fn() -> Option<Point> + Send + 'static) -> Option<Self> {
        READING.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).ok()?;
        let guard = Guard;
        let (request, work) = mpsc::sync_channel::<Instant>(1);
        let (response, reply) = mpsc::sync_channel(1);
        let live = Arc::new(AtomicBool::new(true));
        let running = live.clone();
        std::thread::Builder::new().name("osd-timing".into()).spawn(move || {
            let _guard = guard;
            while let Ok(asked) = work.recv() {
                if !running.load(Ordering::Acquire) || asked.elapsed() >= DEADLINE { break }
                let point = read();
                if response.try_send(point).is_err() { break }
            }
        }).ok()?;
        Some(Self { request, reply, live })
    }
}

#[derive(Default)]
pub(super) struct Timing {
    worker: Option<Worker>,
    requested: Option<Instant>,
    pending: bool,
    series: Series,
}

impl Timing {
    pub(super) fn reset(&mut self) {
        // Dropping both endpoints also invalidates a late reply from the
        // previous session, video timing, or playback speed.
        *self = Self { requested: self.requested, ..Self::default() };
    }

    pub(super) fn label(&self, now: Instant) -> Option<String> { self.series.label(now) }

    pub(super) fn sample(&self, now: Instant) -> Option<(f64, f64)> { self.series.sample(now) }

    pub(super) fn poll(&mut self, now: Instant) -> bool {
        let mut changed = false;
        if self.series.last.as_ref().is_some_and(|p|
            now.checked_duration_since(p.at).is_none_or(|d| d >= MAX_GAP)) {
            self.series.clear();
            changed = true;
        }
        let elapsed = self.requested.and_then(|t| now.checked_duration_since(t));
        if self.pending {
            if elapsed.is_none_or(|d| d >= DEADLINE) {
                self.reset();
                return true
            }
            if let Some(worker) = &self.worker {
                match worker.reply.try_recv() {
                    Ok(point) => {
                        self.pending = false;
                        self.series.observe(point, now);
                        changed = true;
                    }
                    Err(TryRecvError::Empty) => return changed,
                    Err(TryRecvError::Disconnected) => {
                        self.reset();
                        return true
                    }
                }
            }
        }
        if elapsed.is_some_and(|d| d < PERIOD) { return changed }
        self.requested = Some(now);
        if self.worker.is_none() { self.worker = Worker::start(); }
        if let Some(worker) = &self.worker {
            if worker.request.try_send(now).is_err() {
                self.reset();
                return true
            }
            self.pending = true;
        }
        changed
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{self, ErrorKind};

    fn point(start: Instant, ms: u64, ticks: u64) -> Point {
        let line = format!("  CPU0   CPU3\n  42: {} {} GIC-0 88 Level osd_irq\n", ticks / 2, ticks - ticks / 2);
        Point { at: start + Duration::from_millis(ms), count: parse(&line).unwrap(), read: Duration::ZERO }
    }

    fn observe(s: &mut Series, p: Point) {
        let at = p.at;
        s.observe(Some(p), at)
    }

    fn series(t: Instant, hz: u64, n: u64) -> Series {
        let mut s = Series::default();
        for i in 0..=n { observe(&mut s, point(t, i * 1000, i * hz)); }
        s
    }

    #[test]
    fn video_signal_osd_counts_only_the_exact_dedicated_line_across_cpus() {
        let raw = "CPU0 CPU1 CPU2\n1: 1 101 4 GIC 3 Level osd_irq2\n2: 3 4 5 GIC 4 Level pre_osd_irq\n42: 10 2 300 GIC-0 88 Level osd_irq\n";
        let c = read_counter(raw.as_bytes()).unwrap();
        assert_eq!((c.irq, c.total), (42, 312));
        assert_eq!(c.cpus, [(0,10),(1,2),(2,300)]);
        assert_eq!(parse("CPU0\n7: 434 osd_irq\n").unwrap().total,434);
    }

    #[test]
    fn video_signal_osd_rejects_malformed_ambiguous_truncated_and_overflowing_inputs() {
        for row in [
            "1: 0 7 GIC 42 osd_irq-extra", "1: 0 7 osd_irq, something", "1: 0 7 other, osd_irq",
            "1: 0 7 osd_irq\n9: 2 8 osd_irq", "x: 0 7 osd_irq", "1: 0 7 osd_irq extra",
            "1: 12 osd_irq", "1: 0 7 11 GIC osd_irq", "1: -1 7 osd_irq", "1: 0 bad GIC osd_irq",
            "1: 0 18446744073709551616 osd_irq", "1: 1 18446744073709551615 osd_irq",
            "1: 1 2 GIC osd_irq osd_irq", "1: 0 7 foo_osd_irq",
        ] {
            assert!(parse(&format!("CPU0 CPU1\n{row}\n")).is_none(),"{row}");
        }
        for header in ["", "CPU0 CPU0", "CPU1 CPU0", "CPU0 CPUx", "CPU-1 CPU2", "CPU0 CPU1 CPU2"] {
            assert!(parse(&format!("{header}\n42: 12 23 GIC osd_irq\n")).is_none());
        }
        assert!(parse("CPU0\n7: 434 osd_irq").is_none());
        assert!(read_counter(&[0xff,0xff][..]).is_none());
        let mut big=b"CPU0\n2: 44 osd_irq\n".to_vec();
        big.resize(MAX_BYTES+1,b'\n');
        assert!(read_counter(&big[..]).is_none());
    }

    #[test]
    fn video_signal_osd_denied_missing_and_interrupted_reads_are_unknown() {
        for kind in [ErrorKind::PermissionDenied,ErrorKind::NotFound,ErrorKind::Interrupted] {
            assert!(measure::<io::Empty>(|| Err(kind.into())).is_none());
        }
        struct Interrupted;
        impl Read for Interrupted {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> { Err(ErrorKind::Interrupted.into()) }
        }
        assert!(read_counter(Interrupted).is_none());
        let t=Instant::now();
        let mut s=series(t,120,5);
        let at=t+Duration::from_secs(5);
        assert!(s.label(at).is_some());
        s.observe(None,at);
        assert_eq!(s.label(at),None);
    }

    #[test]
    fn video_signal_osd_measures_elapsed_time_and_never_guesses_a_standard_rate() {
        let t=Instant::now();
        for hz in [50,60,100,120] {
            let mut s=series(t,hz,3);
            assert!(s.label(t+Duration::from_secs(3)).is_none());
            observe(&mut s,point(t,4000,4*hz));
            assert_eq!(s.label(t+Duration::from_secs(4)),Some(format!("{hz}.0 ± 0.5 Hz")));
        }
        let mut s=Series::default();
        for n in 0..=4 { observe(&mut s,point(t,n*1250,n*149)); }
        let (hz,err)=s.estimate.unwrap();
        assert!((hz-119.2).abs()<1e-10 && err>=0.4);
        assert_eq!(s.label(t+Duration::from_secs(5)).unwrap(),"119.2 ± 0.4 Hz");
    }

    #[test]
    fn video_signal_osd_retains_fractional_timing_and_short_window_uncertainty() {
        let t=Instant::now();
        let mut s=Series::default();
        for n in 0..=255 {
            observe(&mut s,point(t,n*1001,n*120));
            if n==4 {
                let (hz,error)=s.estimate.unwrap();
                assert!((hz - 120000.0/1001.0).abs()<1e-9);
                assert!(hz+error>120.0);
                assert!(s.label(t+Duration::from_millis(n*1001)).unwrap().contains('±'));
            }
            if n>=60 {
                let (hz,error)=s.estimate.unwrap();
                assert!((hz - 120000.0/1001.0).abs()<1e-9 && error<0.05);
            }
        }
        assert!(s.label(t+Duration::from_millis(255255)).unwrap().starts_with("119.88 ± "));
    }

    #[test]
    fn video_signal_osd_drops_stale_resets_cpu_changes_and_frozen_counters() {
        let t=Instant::now();
        for change in 0..10 {
            let mut s=series(t,120,5);
            let mut p=point(t,6000,720);
            match change {
                0=>p=point(t,6000,0),
                1=>p=point(t,6000,600),
                2=>p.at=t+Duration::from_secs(8),
                3=>p.at=t+Duration::from_millis(4900),
                4=>p.count.cpus[1].0=4,
                5=>p.count.irq=43,
                6=>p.count.cpus=vec![(0,299),(3,421)],
                7=>p.count.cpus=vec![(0,720)],
                8=>p.read=MAX_READ+Duration::from_millis(1),
                _=>p.at=t+Duration::from_millis(5000),
            }
            let at=p.at;
            observe(&mut s,p);
            assert!(s.label(at).is_none(),"{change}");
        }
        let mut s=series(t,120,5);
        assert!(s.label(t+Duration::from_millis(7500)).is_none());
        s.observe(Some(point(t,6000,720)),t+Duration::from_secs(7));
        assert!(s.label(t+Duration::from_secs(7)).is_none());
    }


    #[test]
    fn video_signal_osd_a_small_sustained_change_is_not_a_precise_average() {
        let start=Instant::now();
        for (from,to) in [(120.0,120000.0/1001.0),(120000.0/1001.0,120.0)] {
            for turn in [60u64, 87, 181] {
                let mut s=Series::default();
                let mut reset=false;
                for i in 0..=turn+60 {
                    let before=(i.min(turn) as f64*from).round() as u64;
                    let after=(i.saturating_sub(turn) as f64*to).round() as u64;
                    observe(&mut s,point(start,i*1000,before+after));
                    if i>turn && s.estimate.is_none() { reset=true; }
                    if let Some((hz,err))=s.estimate {
                        assert!((hz-from).abs()<=err+1e-9 || (hz-to).abs()<=err+1e-9,
                            "{from} to {to} at {turn}, i={i}, misleading {hz} +/- {err}");
                    }
                }
                let (hz,err)=s.estimate.unwrap();
                assert!(reset && (hz-to).abs()<=err && (hz-from).abs()>err);
            }
        }
    }

    #[test]
    fn video_signal_osd_stable_fractional_rounding_and_jitter_do_not_cause_a_reset() {
        let start=Instant::now();
        for rate in [24000.0/1001.0,24.0,25.0,30000.0/1001.0,50.0,60000.0/1001.0,100.0,120000.0/1001.0,120.0] {
            let mut s=Series::default();
            for i in 0..=256u64 {
                let ms=i*1017+(i*29)%17;
                let mut p=point(start,ms,(rate*ms as f64/1000.0).round() as u64);
                p.read=Duration::from_millis(i%3);
                observe(&mut s,p);
                if i>=4 {
                    let (hz,error)=s.estimate.unwrap();
                    assert!((rate-hz).abs()<=error);
                }
            }
        }
    }

    #[test]
    fn video_signal_osd_mode_switch_restarts_instead_of_averaging() {
        let t=Instant::now();
        let mut s=series(t,120,10);
        for n in 1..=5 {
            observe(&mut s,point(t,(10+n)*1000,1200+n*100));
            if n<5 { assert!(s.estimate.is_none()); }
        }
        assert_eq!(s.estimate.unwrap().0,100.0);
    }

    #[test]
    fn video_signal_osd_a_stuck_read_never_spawns_a_second_worker_or_waits_for_close() {
        let (entered, event) = mpsc::sync_channel(1);
        let (release, latch) = mpsc::sync_channel(1);
        let worker = Worker::spawn(move || {
            entered.try_send(()).unwrap();
            let _ = latch.recv_timeout(Duration::from_secs(3));
            None
        }).unwrap();
        let mut meter = Timing { worker: Some(worker), ..Default::default() };
        let at = Instant::now();
        assert!(!meter.poll(at));
        event.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(Worker::spawn(|| None).is_none());
        assert!(meter.poll(at+DEADLINE));
        assert!(meter.worker.is_none());
        assert!(Worker::spawn(|| None).is_none());
        // This would fail if cancellation joined the interrupted worker.
        release.try_send(()).unwrap();
        let until = Instant::now()+Duration::from_secs(2);
        while READING.load(Ordering::Acquire) && Instant::now() < until {
            std::thread::yield_now();
        }
        assert!(!READING.load(Ordering::Acquire));
    }

    #[test]
    fn video_signal_osd_channel_uses_actual_sample_time_and_expires_before_redraw() {
        let base=Instant::now();
        let (request, work)=mpsc::sync_channel(1);
        let (tx, reply)=mpsc::sync_channel(1);
        let worker=Worker{request,reply,live:Arc::new(AtomicBool::new(true))};
        let mut meter=Timing{worker:Some(worker),..Default::default()};
        for n in 0..=4 {
            let at = base+Duration::from_secs(n);
            assert!(!meter.poll(at));
            assert_eq!(work.try_recv().unwrap(),at);
            tx.try_send(Some(point(base,n*1001,n*120))).unwrap();
            assert!(meter.poll(at+Duration::from_millis(100)));
        }
        let hz=meter.series.estimate.unwrap().0;
        assert!((hz-120000.0/1001.0).abs()<1e-9);
        let t=base+Duration::from_millis(6504);
        assert!(meter.label(t).is_none());
        assert!(meter.poll(t));
        assert!(meter.series.history.is_empty());
    }

    #[test]
    fn video_signal_osd_late_or_disconnected_readers_cannot_refresh_an_old_sample() {
        let start=Instant::now();
        for late in [true,false] {
            let (request, work)=mpsc::sync_channel(1);
            let (tx, reply)=mpsc::sync_channel(1);
            let live=Arc::new(AtomicBool::new(true));
            let mut meter=Timing { worker:Some(Worker{request,reply,live:live.clone()}),
                series:series(start,120,5), ..Default::default() };
            let now=start+Duration::from_secs(6);
            assert!(!meter.poll(now));
            assert_eq!(work.try_recv().unwrap(),now);
            assert!(!meter.poll(now+Duration::from_millis(10)));
            assert!(work.try_recv().is_err());
            if late {
                assert!(meter.poll(now+DEADLINE));
                assert!(tx.try_send(Some(point(start,6000,720))).is_err());
            } else {
                drop(tx);
                assert!(meter.poll(now+Duration::from_millis(20)));
            }
            assert!(!live.load(Ordering::Acquire));
            assert!(meter.label(now+DEADLINE).is_none());
        }
    }
}

#[cfg(test)]
pub(super) fn fixture(at: Instant) -> Timing {
    let mut meter=Timing::default();
    for i in 0..=6 {
        let count = parse(&format!("CPU0\n52: {} osd_irq\n",i*100)).unwrap();
        let at=at-Duration::from_secs(6-i);
        meter.series.observe(Some(Point{at,count, read:Duration::ZERO}),at);
    }
    meter
}

#[cfg(test)]
pub(super) fn clock_fixture(at: Instant, ticks: u64, step: u64, samples: u64) -> Timing {
    let mut meter = Timing::default();
    for i in 0..=samples {
        let count = parse(&format!("CPU0\n52: {} osd_irq\n", i * ticks)).unwrap();
        let at = at - Duration::from_millis((samples - i) * step);
        meter.series.observe(Some(Point { at, count, read: Duration::ZERO }), at);
    }
    meter
}
