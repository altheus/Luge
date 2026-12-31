//! Reads one large remote file ahead of a player, over several connections at once.
//!
//! The file is a row of 1 MiB blocks: small, so that after a skip every connection works on what is
//! needed next. Workers, each with its own connection, fill the blocks from
//! the reading position forward, and [`ReadAhead::read`] hands out bytes the moment they arrive,
//! including from a block that is still coming in.
//!
//! * A skip lets requests that are nearly done finish, because a connection in full flow is worth
//!   more than the bytes they waste.
//! * One more connection than is used is kept open and idle, so a skip starts on a live connection.
//! * A connection that goes quiet, or falls far behind the others while the player waits, is
//!   dropped, and another carries on from the byte it reached.
//! * Blocks behind the position, and the start of the file, stay until their memory is needed, so
//!   small jumps back and the index lookup that opens a Matroska file cost no download.
//! * Every reply must carry the same strong ETag, so bytes of two versions of a file never mix.
use std::collections::VecDeque;
use std::ffi::{c_char, c_int, c_void, CString};
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

mod curl;
mod detector;
pub use detector::{Suspect, SuspectReason};
pub mod plan;
pub use curl::{curl, same_origin, Curl, Request, HOPS};
pub mod raw {
    pub use crate::curl::*;
}

pub const BLOCK: usize = 1 << 20;
/// Read this much at a new position before opening the other connections: an index lookup or a
/// file header doesn't need them.
const WIDEN_AFTER: u64 = 256 << 10;
/// A request that a jump made useless may still finish if it takes no longer than this.
const DRAIN: Duration = Duration::from_millis(250);
const RATE_STEP: Duration = Duration::from_millis(100);
const RATE_STEPS: usize = 20;

#[derive(Clone)]
pub struct Config {
    pub url: String,
    /// Whole header lines, such as the authorization of a session.
    pub headers: Vec<String>,
    pub user_agent: String,
    pub ca_file: Option<String>,
    /// Downloads at once. One more connection is kept in reserve.
    pub connections: usize,
    /// Most bytes held. Rounded down to whole blocks, at least two more than `connections`.
    pub memory: usize,
    /// Of `memory`, what is kept behind the position.
    pub behind: usize,
    /// How long nothing at all may arrive before a waiting read fails.
    pub give_up: Duration,
}

impl Config {
    pub fn new(url: &str) -> Self {
        Config {
            url: url.into(),
            headers: Vec::new(),
            user_agent: "Mozilla/5.0".into(),
            ca_file: None,
            // Four are too few on a line that loses packets: `start-rule/connections.log`.
            connections: 6,
            memory: 96 << 20,
            behind: 8 << 20,
            give_up: Duration::from_secs(60),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Error {
    /// The server refused: an expired link, a missing file. [`ReadAhead::renew`] recovers.
    Status(i32),
    /// The server doesn't serve parts of files. Use an ordinary download.
    NoRanges,
    /// The file was replaced while it was being read.
    Changed,
    /// Nothing arrived for `give_up`.
    Silent,
    /// No connection could be made: curl's own code. Reported at once for the first request, and
    /// at any time for a certificate that isn't trusted. Later failures are retried.
    Connect(i32),
    NoCurl,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Stats {
    /// Bytes ready to read from the position without a gap.
    pub ready: i64,
    /// Bytes a second, over the last two seconds in which anything was being downloaded.
    pub rate: i64,
    pub downloaded: u64,
    pub requests: u32,
    /// Connections dropped for being stuck or far slower than the others.
    pub dropped: u32,
    pub retries: u32,
}

#[derive(Clone)]
struct Slot {
    block: i64,
    /// Bytes `start..filled` of the block are here; `end` is the block's length.
    start: usize,
    filled: usize,
    end: usize,
    /// The worker filling it. It alone writes past `filled`, and the slot isn't reused meanwhile.
    owner: Option<usize>,
    cancel: bool,
    /// Not wanted since a jump, but so nearly done that finishing it keeps a fast connection.
    drain: bool,
    used: u64,
    retry_at: Instant,
    fails: u32,
}

struct State {
    detector: Option<detector::Detector>,
    // At most one unread renewal wake per worker, even during a renewal burst.
    renewal_wake: Vec<bool>,
    url: String,
    /// Where `url` led, to save following the same redirect for every block.
    landed: Option<String>,
    renewals: u32,
    size: i64,
    etag: Option<String>,
    slots: Vec<Slot>,
    pos: i64,
    /// Bytes read since the last jump to somewhere not held.
    since_jump: u64,
    wide: bool,
    seeking: bool,
    clock: u64,
    active: usize,
    idle_warm: usize,
    waiting: Option<Instant>,
    last_byte: Instant,
    last_read: Instant,
    steps: VecDeque<u64>,
    step_at: Instant,
    /// Each worker's bytes in the current and last whole second.
    speeds: Vec<(Instant, u64, u64)>,
    error: Option<Error>,
    closed: bool,
    stats: Stats,
}

struct Shared {
    monitored: bool,
    config: Config,
    base: *mut u8,
    state: Mutex<State>,
    data: Condvar,
    work: Condvar,
    wake: Vec<std::io::PipeWriter>,
}
unsafe impl Send for Shared {}
unsafe impl Sync for Shared {}

struct Job {
    // Observation epoch and whether this attempt requires a new socket.
    watch: Option<(u64, bool)>,
    probe: Option<Instant>,
    slot: usize,
    from: i64,
    to: i64,
    url: String,
    /// The address the headers belong to; `url` may be where it led.
    home: String,
    etag: Option<String>,
    renewals: u32,
}
enum Task {
    Fetch(Job),
    /// Open a connection for later.
    Warm(String, String, u32),
    Probe(Job),
}

pub struct ReadAhead {
    shared: Arc<Shared>,
    workers: Vec<JoinHandle<()>>,
    layout: std::alloc::Layout,
}

impl ReadAhead {
    pub fn open(config: Config, at: i64) -> Result<Self, Error> {
        Self::open_inner(config, at, false)
    }

    fn open_inner(config: Config, at: i64, monitored: bool) -> Result<Self, Error> {
        curl().ok_or(Error::NoCurl)?;
        let (mut reader, ends) = Self::allocate(config, at, monitored);
        reader.workers = ends
            .into_iter()
            .enumerate()
            .map(|(id, end)| {
                let shared = reader.shared.clone();
                std::thread::Builder::new()
                    .name(format!("read-ahead-{id}"))
                    .stack_size(512 << 10)
                    .spawn(move || worker(id, &shared, end))
                    .expect("thread")
            })
            .collect();
        Ok(reader)
    }

    fn allocate(mut config: Config, at: i64, monitored: bool) -> (Self, Vec<std::io::PipeReader>) {
        config.connections = config.connections.max(1);
        let count = (config.memory / BLOCK).max(config.connections + 2);
        config.behind = config.behind.min((count - config.connections - 1) * BLOCK);
        // Untouched pages of a large allocation cost nothing until a block lands in them.
        let layout = std::alloc::Layout::from_size_align(count * BLOCK, 4096).unwrap();
        let base = unsafe { std::alloc::alloc(layout) };
        if base.is_null() {
            std::alloc::handle_alloc_error(layout);
        }
        let now = Instant::now();
        let workers = config.connections + 1;
        let empty = Slot { block: -1, start: 0, filled: 0, end: 0, owner: None, cancel: false, drain: false, used: 0, retry_at: now, fails: 0 };
        let (ends, wake): (Vec<_>, Vec<_>) = (0..workers).map(|_| std::io::pipe().expect("pipe")).unzip();
        let shared = Arc::new(Shared {
            monitored,
            base,
            state: Mutex::new(State {
                detector: monitored.then(detector::Detector::default),
                renewal_wake: if monitored { vec![false; workers] } else { Vec::new() },
                url: config.url.clone(),
                landed: None,
                renewals: 0,
                size: -1,
                etag: None,
                slots: vec![empty; count],
                pos: at,
                since_jump: 0,
                wide: false,
                seeking: false,
                clock: 0,
                active: 0,
                idle_warm: 0,
                waiting: None,
                last_byte: now,
                last_read: now,
                steps: VecDeque::new(),
                step_at: now,
                speeds: vec![(now, 0, 0); workers],
                error: None,
                closed: false,
                stats: Stats::default(),
            }),
            data: Condvar::new(),
            work: Condvar::new(),
            wake,
            config,
        });
        (ReadAhead { shared, workers: Vec::new(), layout }, ends)
    }

    /// Bytes at the position, as soon as there are any: 0 at the end of the file, `None` if
    /// `deadline` passes first. After an error, what is already held is still handed out.
    pub fn read(&self, out: &mut [u8], deadline: Option<Instant>) -> Result<Option<usize>, Error> {
        let mut st = self.shared.lock();
        st.last_read = Instant::now();
        loop {
            if out.is_empty() || (st.size >= 0 && st.pos >= st.size) {
                return Ok(Some(0));
            }
            let (block, off) = split(st.pos);
            if let Some(i) = st.find(block) {
                let s = &st.slots[i];
                if s.start <= off && off < s.filled {
                    let n = out.len().min(s.filled - off);
                    // Bytes below `filled` are never written again while the block is held, and
                    // only this side, under the lock, gives a block at the position away.
                    unsafe { std::ptr::copy_nonoverlapping(self.shared.base.add(i * BLOCK + off), out.as_mut_ptr(), n) };
                    st.pos += n as i64;
                    st.since_jump += n as u64;
                    st.clock += 1;
                    st.slots[i].used = st.clock;
                    st.waiting = None;
                    if (!st.seeking && !st.wide && st.since_jump >= WIDEN_AFTER) || split(st.pos).0 != block {
                        st.wide |= !st.seeking && st.since_jump >= WIDEN_AFTER;
                        self.shared.work.notify_all();
                    }
                    return Ok(Some(n));
                }
            }
            if let Some(e) = &st.error {
                return Err(e.clone());
            }
            let now = Instant::now();
            let since = *st.waiting.get_or_insert(now);
            if now - since.max(st.last_byte) > self.shared.config.give_up {
                return Err(Error::Silent);
            }
            if deadline.is_some_and(|d| now >= d) {
                return Ok(None);
            }
            let wait = deadline.map_or(RATE_STEP * 5, |d| (d - now).min(RATE_STEP * 5));
            st = self.shared.data.wait_timeout(st, wait).unwrap().0;
        }
    }

    /// Waits until `deadline` at most for bytes at the position, taking none.
    pub fn wait(&self, deadline: Instant) -> Result<(), Error> {
        let mut st = self.shared.lock();
        loop {
            if let Some(e) = &st.error {
                return Err(e.clone());
            }
            let now = Instant::now();
            let (block, off) = split(st.pos);
            let here = st.find(block).is_some_and(|i| st.slots[i].start <= off && off < st.slots[i].filled);
            if here || now >= deadline || (st.size >= 0 && st.pos >= st.size) {
                return Ok(());
            }
            let since = *st.waiting.get_or_insert(now);
            if now - since.max(st.last_byte) > self.shared.config.give_up {
                return Err(Error::Silent);
            }
            st = self.shared.data.wait_timeout(st, deadline - now).unwrap().0;
        }
    }

    /// Index probes read a few disjoint ranges. Keep filling the current
    /// block but do not turn each range into a full playback window.
    pub fn set_seeking(&self, seeking: bool) {
        let mut st = self.shared.lock();
        st.seeking = seeking;
        st.wide = false;
        st.since_jump = 0;
        self.shared.work.notify_all();
    }

    /// Moves the position. Costs nothing when the bytes there are held.
    pub fn seek(&self, to: i64) {
        let mut st = self.shared.lock();
        let (old, now) = (split(st.pos).0, Instant::now());
        let (block, off) = split(to);
        st.pos = to;
        if let Some(d) = &mut st.detector {
            d.invalidate();
        }
        st.waiting = None;
        // Held, or about to be: the block is coming in and is nearly there.
        let near = st.find(block).is_some_and(|i| {
            let s = &st.slots[i];
            s.start <= off && (off < s.filled || (s.owner.is_some() && !s.cancel && off - s.filled < BLOCK / 4))
        });
        if !near {
            st.since_jump = 0;
            st.wide = false;
            let range = st.window(self.shared.config.behind);
            for i in 0..st.slots.len() {
                let s = &st.slots[i];
                let Some(owner) = s.owner.filter(|_| !s.cancel) else { continue };
                let (target, draining, left) = (s.block == block, s.drain, (s.end - s.filled) as u64);
                if draining && !target {
                    continue;
                }
                // The start of the file is read again as soon as a Matroska index has been.
                let returning = s.block == 0 && old == 0;
                if target || !(range.contains(&s.block) || returning) {
                    st.active -= !draining as usize;
                    let (_, a, b) = *st.speed(owner, now);
                    if !target && left < a.max(b) * DRAIN.as_millis() as u64 / 1000 {
                        st.slots[i].drain = true;
                        continue;
                    }
                    st.slots[i].cancel = true;
                    let _ = (&self.shared.wake[owner]).write(&[1]);
                }
            }
        }
        self.shared.work.notify_all();
    }

    pub fn position(&self) -> i64 {
        self.shared.lock().pos
    }

    /// The file's length, once the first reply is in.
    pub fn size(&self) -> Option<i64> {
        Some(self.shared.lock().size).filter(|s| *s >= 0)
    }

    pub fn stats(&self) -> Stats {
        let st = self.shared.lock();
        let mut ready = 0;
        loop {
            let (block, off) = split(st.pos + ready);
            match st.find(block).map(|i| &st.slots[i]) {
                Some(s) if s.start <= off && off < s.filled => ready += (s.filled - off) as i64,
                _ => break,
            }
        }
        let rate = match st.steps.len() {
            0 => 0,
            n => (st.steps.iter().sum::<u64>() as i64 * 10) / n as i64,
        };
        Stats { ready, rate, ..st.stats }
    }

    /// The most `Stats::ready` can reach.
    pub fn capacity(&self) -> i64 {
        ((self.layout.size() / BLOCK - self.shared.config.behind / BLOCK - 1) * BLOCK) as i64
    }

    /// Carries on from a new link to the same file, keeping everything held.
    /// Monitored readers interrupt old transfers, even for an identical URL.
    /// The caller must verify the original file and compatible request headers.
    /// Established media requires a strong validator or reads report Error::Changed.
    pub fn renew(&self, url: &str) {
        let mut st = self.shared.lock();
        st.url = url.into();
        st.landed = None;
        st.renewals += 1;
        if let Some(d) = &mut st.detector {
            d.invalidate();
        }
        st.error = None;
        let now = Instant::now();
        let monitored = st.detector.is_some();
        for s in &mut st.slots {
            s.retry_at = now;
            if monitored {
                s.fails = 0;
                // Keep ownership through settlement. An old callback may still
                // be copying into the unpublished tail outside the state lock.
                if s.owner.is_some() {
                    s.cancel = true;
                }
            }
        }
        if monitored {
            st.active = 0;
            if st.size >= 0 && !st.etag.as_deref().is_some_and(strong_etag) {
                st.error = Some(Error::Changed);
            }
            for (pending, wake) in st.renewal_wake.iter_mut().zip(&self.shared.wake) {
                if !*pending {
                    *pending = (&*wake).write(&[1]).is_ok();
                }
            }
            self.shared.data.notify_all();
        }
        self.shared.work.notify_all();
    }
}

impl Drop for ReadAhead {
    fn drop(&mut self) {
        self.shared.lock().closed = true;
        self.shared.work.notify_all();
        for w in &self.shared.wake {
            let _ = (&*w).write(&[1]);
        }
        for w in self.workers.drain(..) {
            let _ = w.join();
        }
        unsafe { std::alloc::dealloc(self.shared.base, self.layout) };
    }
}

fn split(pos: i64) -> (i64, usize) {
    (pos / BLOCK as i64, (pos % BLOCK as i64) as usize)
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

// Keep the quoted tag intact for If-Range. Reject weak, incomplete or
// combined validators, including lossy UTF-8 substitutions.
fn strong_etag(tag: &str) -> bool {
    tag.strip_prefix('"').and_then(|s| s.strip_suffix('"')).is_some_and(|s| {
        s.bytes().all(|b| b == 0x21 || (0x23..=0x7e).contains(&b))
    })
}

impl State {
    fn superseded(&self, job: &Job) -> bool {
        self.detector.is_some() && self.renewals != job.renewals
    }

    fn find(&self, block: i64) -> Option<usize> {
        self.slots.iter().position(|s| s.block == block)
    }

    /// The blocks wanted, first to last.
    fn window(&self, behind: usize) -> std::ops::Range<i64> {
        let first = split(self.pos).0;
        first..first + (self.slots.len() - behind / BLOCK) as i64
    }

    fn block_len(&self, block: i64) -> usize {
        match self.size {
            s if s < 0 => BLOCK,
            s => (s - block * BLOCK as i64).clamp(0, BLOCK as i64) as usize,
        }
    }

    /// The next piece to download, nearest the position first.
    fn pick(&mut self, id: usize, warm: bool, config: &Config, now: Instant) -> Option<Job> {
        if self.active >= config.connections || self.error.is_some() {
            return None;
        }
        let range = self.window(config.behind);
        let (first, off) = split(self.pos);
        for block in if self.wide { range.clone() } else { first..first + 1 } {
            let len = self.block_len(block);
            let from = if block == first { off } else { 0 };
            if len == 0 || from >= len {
                break;
            }
            let i = match self.find(block) {
                Some(i) => {
                    let s = &self.slots[i];
                    if s.owner.is_some() || now < s.retry_at {
                        continue;
                    }
                    let gap = from < s.start || from > s.filled;
                    if !gap && s.filled >= len {
                        continue;
                    }
                    if gap {
                        self.slots[i].start = from;
                        self.slots[i].filled = from;
                    }
                    i
                }
                None => {
                    let i = self.evict(&range, config.behind)?;
                    self.slots[i] = Slot { block, start: from, filled: from, used: self.clock, retry_at: now, fails: 0, ..self.slots[i].clone() };
                    i
                }
            };
            // A connection that is already open answers a round trip or three sooner.
            if block == first && !warm && self.idle_warm > 0 {
                return None;
            }
            let url = self.landed.clone().unwrap_or_else(|| self.url.clone());
            let s = &mut self.slots[i];
            s.end = len;
            s.owner = Some(id);
            s.cancel = false;
            s.drain = false;
            self.active += 1;
            self.stats.requests += 1;
            let base = block * BLOCK as i64;
            let watch = self.detector.as_mut().map(|d| d.start(now));
            return Some(Job { watch, probe: None, slot: i, from: base + s.filled as i64, to: base + len as i64 - 1, url, home: self.url.clone(), etag: self.etag.clone(), renewals: self.renewals });
        }
        None
    }

    /// A slot to fill: an empty one, else the longest unused outside the window.
    fn evict(&self, range: &std::ops::Range<i64>, behind: usize) -> Option<usize> {
        let near = range.start - (behind / BLOCK) as i64..range.start;
        let free = |s: &Slot| s.owner.is_none() && !range.contains(&s.block);
        let by_use = |(_, s): &(usize, &Slot)| (near.contains(&s.block), s.block >= 0, s.used);
        self.slots.iter().enumerate().filter(|(_, s)| free(s)).min_by_key(by_use).map(|(i, _)| i)
    }

    fn arrived(&mut self, id: usize, n: usize, now: Instant) {
        self.last_byte = now;
        self.stats.downloaded += n as u64;
        // A pause in downloading isn't a slow connection, so its empty steps are left out.
        if now - self.step_at > RATE_STEP * 3 && self.active <= 1 {
            self.step_at = now;
        }
        while self.steps.is_empty() || now - self.step_at >= RATE_STEP {
            if !self.steps.is_empty() {
                self.step_at += RATE_STEP;
            }
            self.steps.push_back(0);
            if self.steps.len() > RATE_STEPS {
                self.steps.pop_front();
            }
        }
        *self.steps.back_mut().unwrap() += n as u64;
        self.speed(id, now).1 += n as u64;
    }

    /// Rolls a worker's one-second counter forward.
    fn speed(&mut self, id: usize, now: Instant) -> &mut (Instant, u64, u64) {
        let s = &mut self.speeds[id];
        let age = now - s.0;
        if age >= Duration::from_secs(1) {
            *s = (now, 0, if age < Duration::from_secs(2) { s.1 } else { 0 });
        }
        s
    }
}

/// One request in progress. curl's callbacks get a pointer to it.
struct Transfer<'a> {
    shared: &'a Shared,
    id: usize,
    job: &'a Job,
    status: i32,
    range: Option<(i64, i64)>,
    etag: Option<String>,
    checked: bool,
    verdict: Option<Error>,
    last: Instant,
    started: Instant,
}

extern "C" fn on_header(data: *mut c_char, size: usize, n: usize, t: *mut c_void) -> usize {
    let t = unsafe { &mut *(t as *mut Transfer) };
    let line = String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(data as *const u8, size * n) });
    let line = line.trim();
    if line.starts_with("HTTP/") {
        // Each hop of a redirect starts again.
        t.status = line.split(' ').nth(1).and_then(|s| s.parse().ok()).unwrap_or(0);
        if t.job.watch.is_some() && matches!(t.status, 401 | 403 | 404 | 410) {
            // An error body may itself stall. Give renewal priority immediately.
            let mut st = t.shared.lock();
            if t.job.probe.is_none() || st.probing(t.job) {
                if let Some(d) = &mut st.detector {
                    if d.current(t.job) {
                        d.invalidate();
                    }
                }
            }
        }
        t.range = None;
        t.etag = None;
    } else if let Some((name, value)) = line.split_once(':') {
        let value = value.trim();
        if name.eq_ignore_ascii_case("content-range") {
            t.range = value.strip_prefix("bytes ").and_then(|v| {
                let (span, size) = v.split_once('/')?;
                Some((span.split_once('-')?.0.parse().ok()?, size.parse().ok()?))
            });
        } else if name.eq_ignore_ascii_case("etag") && value.starts_with('"') {
            t.etag = Some(value.into());
        }
    }
    size * n
}

extern "C" fn on_body(data: *mut c_char, size: usize, n: usize, t: *mut c_void) -> usize {
    let t = unsafe { &mut *(t as *mut Transfer) };
    let len = size * n;
    let now = Instant::now();
    t.last = now;
    if t.job.probe.is_some() {
        // A probe never contributes file data. Stop even if Range was ignored.
        let mut st = t.shared.lock();
        if len != 0 && t.status == 206 && st.probing(t.job) {
            st.detector.as_mut().unwrap().progress(now);
        }
        return 0;
    }
    if t.status != 206 {
        // The body of an error page. A whole file instead of a part would never end.
        if t.status == 200 {
            // Asked for a part of a version it no longer has, a server sends the new one whole.
            t.verdict = Some(if t.job.etag.is_some() { Error::Changed } else { Error::NoRanges });
            return 0;
        }
        return len;
    }
    let slot = t.job.slot;
    let (filled, take) = {
        let mut st = t.shared.lock();
        if st.superseded(t.job) {
            return 0;
        }
        if !t.checked {
            let Some((from, size)) = t.range else { t.verdict = Some(Error::NoRanges); return 0 };
            if from != t.job.from {
                return 0;
            }
            if st.size >= 0 && (st.size != size || st.etag != t.etag) {
                t.verdict = Some(Error::Changed);
                return 0;
            }
            if st.size < 0 {
                st.size = size;
                st.etag = t.etag.take();
                st.slots[slot].end = st.block_len(st.slots[slot].block);
            }
            t.checked = true;
        }
        let s = &st.slots[slot];
        if s.cancel || s.filled >= s.end {
            return 0;
        }
        // Some origins honour the start but extend a 206 to EOF. Keep
        // exactly our final bytes or a non-aligned block can retry forever.
        // A short callback return tells curl to stop this response.
        (s.filled, len.min(s.end - s.filled))
    };
    unsafe { std::ptr::copy_nonoverlapping(data as *const u8, t.shared.base.add(slot * BLOCK + filled), take) };
    publish(t, take, now)
}

fn publish(t: &Transfer, len: usize, now: Instant) -> usize {
    let slot = t.job.slot;
    let mut st = t.shared.lock();
    // Renewal can race the unlocked copy. Never publish its bytes,
    // progress or retry state under a newer generation.
    if st.superseded(t.job) {
        return 0;
    }
    st.slots[slot].filled += len;
    st.slots[slot].fails = 0;
    if len != 0 {
        if let Some(d) = &mut st.detector {
            d.bytes(t.job, now);
        }
    }
    st.arrived(t.id, len, now);
    if st.waiting.is_some() {
        t.shared.data.notify_all();
    }
    len
}

fn worker(id: usize, sh: &Shared, mut wake: std::io::PipeReader) {
    let c = curl().unwrap();
    let multi = unsafe { (c.multi_init)() };
    let mut warm_at: Option<Instant> = None;
    let mut warm_after = Instant::now();
    loop {
        let task = {
            let mut st = sh.lock();
            loop {
                if st.closed {
                    drop(st);
                    unsafe { (c.multi_cleanup)(multi) };
                    return;
                }
                let now = Instant::now();
                // Servers close idle connections after a minute or more.
                let warm = warm_at.is_some_and(|t| now - t < Duration::from_secs(45));
                if let Some(job) = st.pick(id, warm, &sh.config, now) {
                    break Task::Fetch(job);
                }
                if let Some(job) = st.probe(now) {
                    break Task::Probe(job);
                }
                let playing = now - st.last_read < Duration::from_secs(60);
                if !warm && now >= warm_after && playing && st.wide && st.idle_warm == 0 && st.error.is_none() {
                    break Task::Warm(st.landed.clone().unwrap_or_else(|| st.url.clone()), st.url.clone(), st.renewals);
                }
                st.idle_warm += warm as usize;
                st = sh.work.wait_timeout(st, RATE_STEP).unwrap().0;
                st.idle_warm -= warm as usize;
            }
        };
        let ok = match task {
            Task::Fetch(job) => {
                let ok = fetch(id, sh, c, multi, &mut wake, &job);
                // Whoever waits may now have a free connection, a block to resume, or an error.
                sh.work.notify_all();
                sh.data.notify_all();
                ok
            }
            Task::Probe(job) => {
                transfer(id, sh, c, multi, &mut wake, &job);
                let mut st = sh.lock();
                if st.probing(&job) {
                    st.detector.as_mut().unwrap().probe_ended(Instant::now());
                }
                false
            }
            Task::Warm(url, home, renewals) => {
                let job = Job { watch: None, probe: None, slot: usize::MAX, from: 0, to: 0, url, home, etag: None, renewals };
                let ok = transfer(id, sh, c, multi, &mut wake, &job).0 == Some(0);
                if !ok {
                    warm_after = Instant::now() + RATE_STEP * 5;
                }
                ok
            }
        };
        warm_at = ok.then(Instant::now);
    }
}

/// Downloads one piece and settles what became of its block. True if the connection is still good.
fn fetch(id: usize, sh: &Shared, c: &Curl, multi: *mut c_void, wake: &mut std::io::PipeReader, job: &Job) -> bool {
    let (result, status, verdict, landed) = transfer(id, sh, c, multi, wake, job);
    settle(&mut sh.lock(), job, result, status, verdict, landed, Instant::now());
    result == Some(0)
}

fn settle(st: &mut State, job: &Job, result: Option<i32>, status: i32, verdict: Option<Error>, landed: Option<String>, now: Instant) {
    let s = &mut st.slots[job.slot];
    s.owner = None;
    let cancelled = std::mem::take(&mut s.cancel) | std::mem::take(&mut s.drain);
    let done = s.filled >= s.end;
    if !cancelled {
        if !done {
            // At once the first time; then 100 ms, 200 ms, up to 1.6 s.
            s.retry_at = now + if s.fails == 0 { Duration::ZERO } else { RATE_STEP * (1 << (s.fails - 1).min(4)) };
            s.fails += 1;
        }
        st.active -= 1;
        if let Some(d) = &mut st.detector {
            d.finish(job, result, status, now);
        }
        if done {
            if job.url == st.url {
                st.landed = landed;
            }
        } else {
            st.stats.retries += 1;
            let refused = (400..500).contains(&status) && !matches!(status, 408 | 425 | 429);
            // 23 is this side ending a transfer; the rest of the list is about certificates.
            let connect = result.filter(|r| match r {
                0 | 23 => false,
                51 | 58 | 59 | 60 | 77 | 83 => true,
                _ => st.size < 0,
            });
            if (refused || connect.is_some()) && st.landed.take().is_some() {
                // The address it led to has expired. The original can lead to a new one.
            } else if st.renewals == job.renewals && st.error.is_none() {
                st.error = verdict.or(refused.then_some(Error::Status(status))).or(connect.map(Error::Connect));
            }
        }
    }
}

/// Runs one request, and what it leads to, until it ends, is cancelled, or its connection is judged stuck.
fn transfer(id: usize, sh: &Shared, c: &Curl, multi: *mut c_void, wake: &mut std::io::PipeReader, job: &Job) -> (Option<i32>, i32, Option<Error>, Option<String>) {
    let now = Instant::now();
    let warming = job.slot == usize::MAX;
    let mut t = Transfer { shared: sh, id, job, status: 0, range: None, etag: None, checked: false, verdict: None, last: now, started: now };
    let tp = &mut t as *mut Transfer as *mut c_void;
    extern "C" fn discard(_: *mut c_char, size: usize, n: usize, _: *mut c_void) -> usize {
        size * n
    }
    let mut url = job.url.clone();
    for _ in 0..=HOPS {
        // Warm-up and probe jobs own no slot. Check every redirect hop too.
        if sh.monitored && sh.lock().superseded(job) {
            return (None, 0, None, None);
        }
    unsafe {
        let easy = (c.easy_init)();
        let mut headers = if same_origin(&job.home, &url) { sh.config.headers.clone() } else { Vec::new() };
        if let Some(tag) = &job.etag {
            headers.push(format!("If-Range: {tag}"));
        }
        let list = c.prepare(easy, &Request { url: &url, user_agent: &sh.config.user_agent, ca_file: sh.config.ca_file.as_deref(), headers: &headers });
        if job.watch.is_some_and(|(_, fresh)| fresh) {
            // CURLOPT_FRESH_CONNECT. A new easy handle can still reuse the multi pool.
            (c.setopt)(easy, 74, 1 as std::ffi::c_long);
        }
        (c.setopt)(easy, raw::RANGE, CString::new(format!("{}-{}", job.from, job.to)).unwrap().as_ptr());
        let body = if warming && job.probe.is_none() { discard } else { on_body };
        (c.setopt)(easy, raw::WRITEFUNCTION, body as extern "C" fn(*mut c_char, usize, usize, *mut c_void) -> usize);
        (c.setopt)(easy, raw::WRITEDATA, tp);
        (c.setopt)(easy, raw::HEADERFUNCTION, on_header as extern "C" fn(*mut c_char, usize, usize, *mut c_void) -> usize);
        (c.setopt)(easy, raw::HEADERDATA, tp);
        (c.multi_add)(multi, easy);
        let mut result = None;
        while result.is_none() {
            let (mut running, mut left) = (0, 0);
            (c.multi_perform)(multi, &mut running);
            loop {
                let m = (c.multi_info)(multi, &mut left);
                if m.is_null() {
                    break;
                }
                if (*m).msg == 1 {
                    result = Some((*m).data as usize as i32);
                }
            }
            if result.is_some() || stop(id, sh, &*(tp as *const Transfer), warming) {
                break;
            }
            let mut fd = raw::WaitFd { fd: wake.as_raw_fd(), events: 1, revents: 0 };
            (c.multi_wait)(multi, &mut fd, 1, 200, &mut left as *mut c_int);
            if fd.revents != 0 {
                let _ = wake.read(&mut [0; 64]);
                if sh.monitored {
                    sh.lock().renewal_wake[id] = false;
                }
            }
        }
        let next = if result == Some(0) { c.redirect(easy, &url) } else { None };
        (c.multi_remove)(multi, easy);
        (c.easy_cleanup)(easy);
        (c.slist_free)(list);
        match next {
            Some(next) => url = next,
            // A redirect that may not be followed is no answer.
            None if result == Some(0) && matches!(t.status, 301 | 302 | 303 | 307 | 308) => break,
            None => return (result, t.status, t.verdict, (result == Some(0)).then_some(url)),
        }
    }
    }
    // curl's own code for too many redirects.
    (Some(47), t.status, t.verdict, None)
}

/// Whether to abandon a request: cancelled, silent, or much slower than the rest while the player
/// is waiting for exactly this block.
fn stop(id: usize, sh: &Shared, t: &Transfer, warming: bool) -> bool {
    let mut st = sh.lock();
    let now = Instant::now();
    let silent = now - t.last;
    if st.closed || st.superseded(t.job) || (warming && silent > Duration::from_secs(5)) {
        return true;
    }
    if warming {
        return t.job.probe.is_some() && !st.probing(t.job);
    }
    let s = &st.slots[t.job.slot];
    if s.cancel {
        return true;
    }
    let first = s.block == split(st.pos).0;
    let patience = Duration::from_millis(1500) * (1 + s.fails.min(4));
    let left = (s.end - s.filled) as u64;
    // Others receiving while this one isn't points at the connection, not the network.
    let others = now - st.last_byte < Duration::from_millis(500);
    let stuck = silent > patience * 4 || (others && silent > patience);
    let starved = first && st.waiting.is_some_and(|w| now - w > Duration::from_millis(500));
    let slow = starved && now - t.started > patience && {
        let mine = st.speed(id, now).2;
        let best = (0..st.speeds.len()).map(|i| st.speed(i, now).2).max().unwrap_or(0);
        mine * 4 < best && left > mine
    };
    if stuck || slow {
        st.stats.dropped += 1;
    }
    stuck || slow
}
