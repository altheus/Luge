//! Artwork: fetched and decoded away from the drawing thread, cut to exactly the size it is drawn at, and uploaded
//! a few at a time. The two backdrops get their shade worked in there too, so each is one layer on the screen.
use crate::{http, perf};
use image::{imageops, RgbaImage};
use plx_gfx::gfx;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

pub const GROUND: [u8; 3] = [7, 8, 9];
const WORKERS: usize = 4;
/// Pictures not drawn lately go once all of them together pass this.
const KEEP: u64 = 72 << 20;
const PER_FRAME: usize = 2;
pub const REVEAL: Duration = Duration::from_millis(120);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Reveal { Regular, Logo, Immediate }

impl Reveal {
    fn sample(&mut self, requested: Self, elapsed: Duration, continuous: bool, reduced: bool) -> f32 {
        if !continuous || *self != requested || reduced { *self = Self::Immediate }
        let shown = self.opacity(elapsed);
        if shown >= 1.0 { *self = Self::Immediate }
        shown
    }

    fn opacity(self, elapsed: Duration) -> f32 {
        let duration = match self {
            Self::Regular => REVEAL,
            Self::Logo => Duration::from_millis(200),
            Self::Immediate => return 1.0,
        };
        if elapsed >= duration { return 1.0 }
        let t = elapsed.as_secs_f32() / duration.as_secs_f32();
        match self {
            Self::Regular => 1.0 - (1.0 - t).powi(3),
            Self::Logo => t * t * (3.0 - 2.0 * t),
            Self::Immediate => 1.0,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Fit {
    /// Fills the box, centred, the rest cut off.
    Cover,
    /// Whole, inside the box.
    Whole,
    /// Home's backdrop under its shade.
    Home,
    /// The film page's, 3 % enlarged under its shade.
    Film,
    /// A series' page: its upper part, under its shade.
    Series,
}
#[derive(Clone, PartialEq, Eq, Hash)]
enum Key {
    Remote(String, u32, u32, Fit),
    /// Settings' full-size gradients take longer than a frame to draw on first use.
    Settings,
}
enum State {
    Asked { reveal: Reveal, origin: u64, optional: bool, cancel: Arc<AtomicBool> },
    Failed,
    Ready { tex: u32, w: u32, h: u32, since: Instant, reveal: Reveal, ambient: Option<[f32; 3]> },
}
struct Entry {
    state: State,
    used: u64,
}
#[derive(Clone, Copy)]
pub struct Picture {
    pub tex: u32,
    pub w: f32,
    pub h: f32,
    /// 0..1 since it came.
    pub shown: f32,
}
// Keep the worker ticket immutable. A later hero can join even unmeasured work.
fn reused_ticket(origin: u64, current: u64) -> Option<u64> {
    (current != 0 && current != origin).then_some(current)
}

impl Key {
    fn home(&self) -> bool { matches!(self, Self::Remote(_, _, _, Fit::Home)) }

    fn bytes(&self) -> u64 {
        let (w, h) = match self {
            Self::Remote(_, w, h, _) => (*w, *h),
            Self::Settings => (1920, 1080),
        };
        (w as u64 * h as u64).saturating_mul(4)
    }
}

struct Wish {
    key: Key,
    run: u64,
    queued: Option<Instant>,
    speculative: bool,
    cancel: Arc<AtomicBool>,
}

impl Wish {
    fn cancelled(&self) -> bool { self.cancel.load(Relaxed) }
}

struct Done {
    job: Wish,
    made: Option<RgbaImage>,
    ambient: Option<[f32; 3]>,
}

// Reserve the maximum transformed RGBA size before starting any I/O. The
// reservation covers active, completed and uploading work, not decoder scratch.
const OUTPUT_BYTES: u64 = 24 << 20;
const MAX_PENDING: usize = 64;
const MAX_RESULTS: usize = 12;
const UPLOAD_BUDGET: Duration = Duration::from_millis(3);

#[derive(Default)]
struct Queue {
    pending: Vec<Wish>,
    done: Vec<Done>,
    reserved: u64,
    active: usize,
    closed: bool,
}

impl Queue {
    fn take(&mut self) -> Option<Wish> {
        if self.active == MAX_RESULTS { return None }
        let job = self.pending.last()?;
        if job.key.bytes() > OUTPUT_BYTES - self.reserved { return None }
        self.reserved += job.key.bytes();
        self.active += 1;
        self.pending.pop()
    }

    fn release(&mut self, job: &Wish) {
        self.reserved -= job.key.bytes();
        self.active -= 1;
    }

    fn finish(&mut self, job: Wish, made: Option<RgbaImage>, ambient: Option<[f32; 3]>) {
        if job.cancelled() || self.closed {
            self.release(&job);
        } else {
            self.done.push(Done { job, made, ambient });
        }
    }

    fn cancel(&mut self, key: &Key) {
        self.pending.retain(|w| &w.key != key);
        if let Some(i) = self.done.iter().position(|d| &d.job.key == key) {
            let done = self.done.remove(i);
            self.release(&done.job);
        }
    }
}

fn stage(run: u64, phase: perf::Phase, start: Option<Instant>) {
    if let Some(start) = start { perf::stage(run, phase, Instant::now() - start) }
}

/// Only artwork that a visible Home card asked to paint in this frame.
/// A missing URL, a failed fetch, an avatar or an offscreen prefetch cannot
/// delay the first usable page. The window owner also enforces a deadline.
#[derive(Default)]
pub(crate) struct LaunchPosters {
    left: u8,
    waiting: Vec<Key>,
}

impl LaunchPosters {
    pub fn begin(&mut self, home: bool) {
        self.left = if home { 10 } else { 0 };
        self.waiting.clear();
    }

    pub fn observe(&mut self, art: &Pictures, url: &str, size: (u32, u32),
                   (x, y, w, h): (f32, f32, f32, f32), got: Option<Picture>) {
        if self.left == 0 || url.is_empty() || x >= 1920. || y >= 1080. || x + w <= 0. || y + h <= 0. {
            return;
        }
        self.left -= 1;
        // An uploaded texture is ready. Its own reveal may run under
        // the opening fade and must never restart the poster wait.
        if got.is_none() {
            let key = Key::Remote(url.to_owned(), size.0, size.1, Fit::Cover);
            if matches!(art.all.get(&key).map(|e| &e.state), Some(State::Asked { .. })) {
                self.waiting.push(key);
            }
        }
    }

    pub fn ready(&self) -> bool { self.waiting.is_empty() }

    // An opaque frame can service a completed request without visiting
    // every card again. Return true only on the last visible completion.
    pub fn refresh(&mut self, art: &Pictures) -> bool {
        if self.ready() { return false }
        self.waiting.retain(|key| matches!(art.all.get(key).map(|e| &e.state), Some(State::Asked { .. })));
        self.ready()
    }

    // Workers take the last entry. Move visible covers above cache warming,
    // preserving the usual newest-first policy for everything else.
    pub fn prioritise(&self, art: &Pictures) {
        if self.waiting.is_empty() { return; }
        let mut queue = art.wishes.0.lock().unwrap();
        queue.pending.sort_by_key(|wish| self.waiting.iter().position(|k| k == &wish.key)
            .map_or(0, |i| self.waiting.len() - i));
    }
}

pub struct Pictures {
    all: HashMap<Key, Entry>,
    /// One resident opener, still counted in KEEP and evictable as a last resort.
    pub(crate) return_card: Option<u32>,
    /// Newest wish first: what is on the screen now goes before what was passed.
    wishes: Arc<(Mutex<Queue>, Condvar)>,
    frame: u64,
    animating: bool,
    /// Something is still coming or appearing.
    pub busy: bool,
}

impl Drop for Pictures {
    fn drop(&mut self) {
        let mut q = self.wishes.0.lock().unwrap();
        q.closed = true;
        for e in self.all.values() {
            if let State::Asked { cancel, .. } = &e.state { cancel.store(true, Relaxed); }
        }
        self.wishes.1.notify_all();
    }
}

impl Pictures {
    pub fn start() -> Pictures {
        let wishes: Arc<(Mutex<Queue>, Condvar)> = Arc::default();
        for n in 0..WORKERS {
            let wishes = wishes.clone();
            let work = move || loop {
                let job = {
                    let mut q = wishes.0.lock().unwrap();
                    loop {
                        if q.closed { return }
                        if let Some(job) = q.take() { break job }
                        q = wishes.1.wait(q).unwrap();
                    }
                };
                stage(job.run, perf::Phase::Queue, job.queued);
                let mut ambient = None;
                let made = make(&job, &mut ambient);
                wishes.0.lock().unwrap().finish(job, made, ambient);
                wishes.1.notify_all();
            };
            std::thread::Builder::new().name(format!("art{n}")).stack_size(1 << 20).spawn(work).expect("a picture thread");
        }
        Pictures { all: HashMap::new(), return_card: None, wishes, frame: 0, animating: false, busy: false }
    }

    // Retire the cache entry together with the job. A cancelled worker can
    // finish after the same URL is requested again, even on a different profile.
    fn retire(&mut self, key: &Key) {
        if let Some(Entry { state: State::Asked { cancel, .. }, .. }) = self.all.remove(key) {
            cancel.store(true, Relaxed);
            self.wishes.0.lock().unwrap().cancel(key);
            self.wishes.1.notify_all();
        }
    }

    pub(crate) fn leave_home(&mut self) { self.select_home("", None); }

    pub(crate) fn select_home(&mut self, url: &str, neighbour: Option<&str>) {
        let mut stale = Vec::new();
        for (key, e) in &mut self.all {
            let Key::Remote(name, _, _, Fit::Home) = key else { continue };
            if let State::Asked { optional, .. } = &mut e.state {
                if name == url {
                    if *optional {
                        let mut q = self.wishes.0.lock().unwrap();
                        if let Some(i) = q.pending.iter().position(|job| &job.key == key) {
                            let job = q.pending.remove(i);
                            q.pending.push(job);
                        }
                    }
                    *optional = false;
                } else if !*optional || Some(name.as_str()) != neighbour {
                    stale.push(key.clone());
                    continue;
                }
                e.used = self.frame;
            }
        }
        // A rapid reversal can return to an already resident image while
        // the next one is in flight. Let one started fetch finish in the
        // spare slot. Never keep queued work, compete with a cold target,
        // or carry a pending reply beyond Home or a profile change.
        let mut spare = !url.is_empty();
        for key in stale {
            if let Key::Remote(_, w, h, Fit::Home) = &key {
                let ready = |name: &str| self.there(name, *w, *h, Fit::Home).is_some();
                if spare && ready(url) && neighbour.is_none_or(ready)
                    && !self.wishes.0.lock().unwrap().pending.iter().any(|job| job.key == key)
                {
                    if let Some(Entry { state: State::Asked { optional, .. }, used }) = self.all.get_mut(&key) {
                        *optional = true;
                        *used = self.frame;
                        spare = false;
                        continue;
                    }
                }
            }
            self.retire(&key);
        }
    }

    pub(crate) fn warm_home(&mut self, url: &str, w: u32, h: u32) -> bool {
        let key = Key::Remote(url.into(), w, h, Fit::Home);
        if url.is_empty() || self.all.contains_key(&key) { return true }
        self.enqueue(key, Reveal::Immediate, true)
    }

    fn oldest_ready(&self) -> Option<Key> {
        self.all.iter().filter_map(|(key, entry)| {
            let State::Ready { tex, .. } = entry.state else { return None };
            (entry.used + 1 < self.frame).then_some((key, tex, entry.used))
        }).min_by_key(|(_, tex, used)| (Some(*tex) == self.return_card, *used))
            .map(|(key, _, _)| key.clone())
    }

    pub fn begin(&mut self, now: Instant) { self.begin_limited(now, PER_FRAME); }

    pub(crate) fn begin_limited(&mut self, now: Instant, limit: usize) {
        self.frame += 1;
        // Standalone checks busy after begin, embedded checks it before begin.
        self.busy = std::mem::take(&mut self.animating);
        // Keep a failed URL only while its fallback is visible. A new visit can
        // retry after an outage without waking the UI or polling a broken URL.
        let stale: Vec<_> = self.all.iter().filter(|(key, e)| e.used + 1 < self.frame
            && (matches!(e.state, State::Asked { .. })
                || matches!((key, &e.state), (Key::Remote(..), State::Failed))))
            .map(|(k, _)| k.clone()).collect();
        for key in stale { self.retire(&key); }
        self.pump(now, limit);
    }

    // Upload-only turns must not age requests or retire visible textures.
    pub(crate) fn pump(&mut self, now: Instant, limit: usize) {
        let start = Instant::now();
        for _ in 0..limit {
            let Done { job, made, ambient } = {
                let mut q = self.wishes.0.lock().unwrap();
                let index = self.upload_index(&q.done, start.elapsed());
                let Some(i) = index else { break };
                q.done.remove(i)
            };
            self.busy = true;
            self.upload(&job, made, ambient, now);
            self.wishes.0.lock().unwrap().release(&job);
            self.wishes.1.notify_all();
        }
        let size = |e: &Entry| if let State::Ready { w, h, .. } = e.state { w as u64 * h as u64 * 4 } else { 0 };
        let mut total: u64 = self.all.values().map(size).sum();
        while total > KEEP {
            let Some(key) = self.oldest_ready() else { break };
            let Some(e) = self.all.remove(&key) else { break };
            total -= size(&e);
            if let State::Ready { tex, .. } = e.state {
                if self.return_card == Some(tex) { self.return_card = None; }
                gfx::delete_tex(tex)
            }
        }
        self.busy |= self.all.values().any(|e| matches!(e.state, State::Asked { .. }));
    }

    // Current hero first, then ordinary work, then speculation. The deadline
    // limits starting another upload. A GL call already issued cannot be preempted.
    fn upload_index(&self, done: &[Done], elapsed: Duration) -> Option<usize> {
        done.iter().position(|d| d.job.key.home() && !self.optional(&d.job.key)).or_else(|| {
            if elapsed >= UPLOAD_BUDGET || done.is_empty() { return None }
            done.iter().position(|d| !self.optional(&d.job.key)).or(Some(0))
        })
    }

    fn optional(&self, key: &Key) -> bool {
        matches!(self.all.get(key).map(|e| &e.state), Some(State::Asked { optional: true, .. }))
    }

    fn upload(&mut self, job: &Wish, made: Option<RgbaImage>, ambient: Option<[f32; 3]>, now: Instant) {
        let Some(e) = self.all.get_mut(&job.key) else { return };
        let State::Asked { reveal, .. } = e.state else { return };
        let run = job.run;
        e.state = made.map_or(State::Failed, |m| {
            let start = (run != 0).then(Instant::now);
            let tex = gfx::upload_rgba(0, m.width() as i32, m.height() as i32, m.as_raw().as_ptr());
            stage(run, perf::Phase::Upload, start);
            if tex == 0 { return State::Failed }
            State::Ready { tex, w: m.width(), h: m.height(), since: now, reveal, ambient }
        });
        // A speculative failure must never suppress a later visible request.
        if job.speculative && matches!(e.state, State::Failed) { self.all.remove(&job.key); }
    }

    fn enqueue(&mut self, key: Key, reveal: Reveal, speculative: bool) -> bool {
        if key.bytes() > OUTPUT_BYTES { return false }
        let mut q = self.wishes.0.lock().unwrap();
        if speculative && (q.active != 0 || !q.pending.is_empty()) { return false }
        self.busy = true;
        // Keep a slot for a visible backdrop. Rejected keys have no Asked
        // entry, so the next draw can try again after workers make room.
        if q.pending.len() >= MAX_PENDING - usize::from(!key.home()) { return false }
        let run = if key.home() && !speculative { perf::artwork_ticket() } else { 0 };
        let cancel = Arc::new(AtomicBool::new(false));
        let state = State::Asked { reveal, origin: run, optional: speculative, cancel: cancel.clone() };
        self.all.insert(key.clone(), Entry { state, used: self.frame });
        let job = Wish { key, run, queued: (run != 0).then(Instant::now), speculative, cancel };
        let at = if job.key.home() { q.pending.len() }
            else { q.pending.iter().rposition(|w| w.key.home() && !w.speculative).unwrap_or(q.pending.len()) };
        q.pending.insert(at, job);
        self.wishes.1.notify_one();
        true
    }

    /// Only visual work requested during this draw, never pending I/O.
    pub fn animating(&self) -> bool { self.animating }

    pub fn get(&mut self, url: &str, w: u32, h: u32, fit: Fit, now: Instant) -> Option<Picture> {
        if url.is_empty() { return None }
        let reveal = if fit == Fit::Home { Reveal::Immediate } else { Reveal::Regular };
        self.ask(Key::Remote(url.to_string(), w, h, fit), now, reveal)
    }

    /// Cache warming and callers that supply their own opacity.
    pub fn ready(&mut self, url: &str, w: u32, h: u32, fit: Fit, now: Instant) -> Option<Picture> {
        if url.is_empty() { return None }
        if fit == Fit::Whole {
            return self.logo(url, w, h, now, Reveal::Immediate)
        }
        self.ask(Key::Remote(url.to_string(), w, h, fit), now, Reveal::Immediate)
    }

    pub fn detail_logo(&mut self, url: &str, w: u32, h: u32, now: Instant) -> Option<Picture> {
        if url.is_empty() { return None }
        self.logo(url, w, h, now, Reveal::Logo)
    }

    fn logo(&mut self, url: &str, w: u32, h: u32, now: Instant, reveal: Reveal) -> Option<Picture> {
        let mut key = Key::Remote(url.to_string(), w, h, Fit::Whole);
        // Keep a resident detail texture stable. Otherwise borrow Home's texture
        // directly, with one owner for eviction and one entry in the byte budget.
        if w == 500 && matches!(h, 120 | 156)
            && !matches!(self.all.get(&key), Some(Entry { state: State::Ready { .. }, .. })) {
            // Reuse the lookup string on every frame.
            if let Key::Remote(_, x, y, _) = &mut key { (*x, *y) = (880, 162) }
            let home = self.all.get_mut(&key);
            if let Key::Remote(_, x, y, _) = &mut key { (*x, *y) = (w, h) }
            if let Some(Entry { state: State::Ready { tex, w: tw, h: th, .. }, used }) = home {
                *used = self.frame;
                let scale = (w as f64 / *tw as f64).min(h as f64 / *th as f64);
                let fit = |v: u32| (v as f64 * scale).round().max(1.0) as f32;
                let picture = Picture { tex: *tex, w: fit(*tw), h: fit(*th), shown: 1.0 };
                // A previously queued detail decode must not fade over visible art.
                if let Some(Entry { state: State::Asked { reveal, .. }, .. }) = self.all.get_mut(&key) {
                    *reveal = Reveal::Immediate;
                }
                return Some(picture)
            }
        }
        self.ask(key, now, reveal)
    }

    pub fn settings(&mut self, now: Instant) -> Option<Picture> { self.ask(Key::Settings, now, Reveal::Regular) }

    fn ask(&mut self, key: Key, now: Instant, requested: Reveal) -> Option<Picture> {
        let frame = self.frame;
        if let Some(e) = self.all.get_mut(&key) {
            let previous = std::mem::replace(&mut e.used, frame);
            return match &mut e.state {
                State::Ready { tex, w, h, since, reveal, .. } => {
                    // A return after a gap or a different consumer is a memory hit.
                    let shown = reveal.sample(requested, now.saturating_duration_since(*since), previous + 1 >= frame, crate::draw::reduced());
                    if shown < 1.0 {
                        self.animating = true;
                        self.busy = true;
                    }
                    Some(Picture { tex: *tex, w: *w as f32, h: *h as f32, shown })
                }
                State::Asked { reveal, origin, optional, .. } => {
                    *reveal = requested;
                    *optional = false;
                    if matches!(key, Key::Remote(_, _, _, Fit::Home)) {
                        if let Some(id) = reused_ticket(*origin, perf::artwork_ticket()) { perf::hero_reused(id) }
                    }
                    None
                }
                State::Failed => None,
            };
        }
        self.enqueue(key, requested, false);
        None
    }

    pub fn ambient(&self, url: &str, w: u32, h: u32) -> Option<[f32; 3]> {
        match self.all.get(&Key::Remote(url.to_string(), w, h, Fit::Home))?.state {
            State::Ready { ambient, .. } => ambient,
            _ => None,
        }
    }

    /// The picture if it is there, asking for nothing.
    pub fn there(&self, url: &str, w: u32, h: u32, fit: Fit) -> Option<(u32, f32, f32)> {
        match self.all.get(&Key::Remote(url.to_string(), w, h, fit))?.state { State::Ready { tex, w, h, .. } => Some((tex, w as f32, h as f32)), _ => None }
    }
    /// A page drawing fallback text may skip the regular image lookup.
    pub fn failed(&mut self, url: &str, w: u32, h: u32, fit: Fit) -> bool {
        if let Some(Entry { state: State::Failed, used }) = self.all.get_mut(&Key::Remote(url.to_string(), w, h, fit)) {
            *used = self.frame;
            return true;
        }
        false
    }
    /// Pictures and their bytes on the graphics side.
    pub fn held(&self) -> (usize, u64) {
        let sizes = self.all.values().filter_map(|e| if let State::Ready { w, h, .. } = e.state { Some(w as u64 * h as u64 * 4) } else { None });
        sizes.fold((0, 0), |(n, b), s| (n + 1, b + s))
    }
}

fn average(art: &RgbaImage) -> [f32; 3] {
    let mut sum = [0u64; 3];
    for pixel in art.pixels() {
        for c in 0..3 { sum[c] += pixel[c] as u64 }
    }
    let scale = 255.0 * (art.width() as f32 * art.height() as f32).max(1.0);
    sum.map(|v| v as f32 / scale)
}

fn make(job: &Wish, ambient: &mut Option<[f32; 3]>) -> Option<RgbaImage> {
    if job.cancelled() { return None }
    let (key, run) = (&job.key, job.run);
    let Key::Remote(url, w, h, fit) = key else {
        let pixels = plx_gfx::svg::rasterize(include_str!("settings.svg"), 1920, 1080)?;
        return RgbaImage::from_raw(1920, 1080, pixels);
    };
    let start = (run != 0).then(Instant::now);
    let response = http::ask("GET", url, "", "");
    stage(run, perf::Phase::Fetch, start);
    if job.cancelled() { return None }
    let got = response.filter(|a| a.status == 200)?;
    let at = Instant::now();
    let Some(raw) = decoded(&got.body) else {
        stage(run, perf::Phase::Decode, (run != 0).then_some(at));
        return None;
    };
    if job.cancelled() { return None }
    let read = at.elapsed();
    let made = match fit {
        Fit::Cover => cover(raw, *w as f32, *h as f32, *w, *h, 0.5),
        Fit::Whole => {
            let s = (*w as f32 / raw.width() as f32).min(*h as f32 / raw.height() as f32);
            let to = |v: u32| ((v as f32 * s).round() as u32).max(1);
            scaled(raw.to_rgba8(), to(raw.width()), to(raw.height()))
        }
        Fit::Home => home_image(raw, *w, *h),
        Fit::Series => shaded(cover(raw, *w as f32, *h as f32, *w, *h, 0.35), 1.0, series_shade),
        Fit::Film => shaded(cover(raw, *w as f32 * 1.03, *h as f32 * 1.03, *w, *h, 0.5), 0.72, film_shade),
    };
    let elapsed = at.elapsed();
    if run != 0 { perf::stage(run, perf::Phase::Decode, elapsed) }
    crate::STATS.picture(read, elapsed);
    if job.cancelled() { return None }
    if *fit == Fit::Home { *ambient = Some(average(&made)) }
    Some(made)
}

/// The picture, or one line for the log about a kind that can't be read: what it is and its size, never where it
/// came from. Once for each kind, so a server full of them doesn't fill the log.
fn decoded(body: &[u8]) -> Option<image::DynamicImage> {
    static SAID: Mutex<Vec<String>> = Mutex::new(Vec::new());
    image::load_from_memory(body)
        .map_err(|_| {
            let kind = image::guess_format(body).map_or_else(|_| "unknown".to_string(), |f| format!("{f:?}"));
            let mut said = SAID.lock().unwrap();
            if said.contains(&kind) { return }
            let first: String = body.iter().take(6).map(|b| format!("{b:02x}")).collect();
            crate::say(&format!("picture not decoded: {kind}, first bytes {first}, {} bytes", body.len()));
            said.push(kind);
        })
        .ok()
}

fn scaled(raw: RgbaImage, w: u32, h: u32) -> RgbaImage {
    if raw.dimensions() == (w, h) { raw } else { imageops::resize(&raw, w, h, imageops::FilterType::Triangle) }
}

// Sample the shade in screen coordinates even when the GPU stretches
// a small crop. Keep enough samples for the shade on thumbnail originals.
fn home_image(raw: image::DynamicImage, w: u32, h: u32) -> RgbaImage {
    let factor = (raw.width() as f32 / w as f32).min(raw.height() as f32 / h as f32).clamp(0.25, 1.0);
    let tw = (w as f32 * factor).round().max(1.0) as u32;
    let th = (h as f32 * factor).round().max(1.0) as u32;
    let art = scaled(centre_crop(raw, w as f32, h as f32, w, h, 0.5), tw, th);
    shaded(art, 1.0, |x, y| home_shade(692.0 + x * w as f32 / tw as f32, y * h as f32 / th as f32))
}

/// The middle `w` x `h` of the picture made to fill `full_w` x `full_h`; `down`: how far down it is taken from.
fn cover(raw: image::DynamicImage, full_w: f32, full_h: f32, w: u32, h: u32, down: f32) -> RgbaImage {
    scaled(centre_crop(raw, full_w, full_h, w, h, down), w, h)
}

fn centre_crop(raw: image::DynamicImage, full_w: f32, full_h: f32, w: u32, h: u32, down: f32) -> RgbaImage {
    let (rw, rh) = (raw.width() as f32, raw.height() as f32);
    let s = (full_w / rw).max(full_h / rh);
    let (cw, ch) = ((w as f32 / s).min(rw), (h as f32 / s).min(rh));
    let part = raw.crop_imm(((rw - cw) / 2.0).round() as u32, ((rh - ch) * down).round() as u32, (cw.round() as u32).max(1), (ch.round() as u32).max(1));
    part.into_rgba8()
}

/// The value at `at` of a line through `stops`.
fn ramp(at: f32, stops: &[(f32, f32)]) -> f32 {
    if at <= stops[0].0 { return stops[0].1 }
    for pair in stops.windows(2) {
        let ((a, va), (b, vb)) = (pair[0], pair[1]);
        if at <= b { return va + (vb - va) * (at - a) / (b - a) }
    }
    stops[stops.len() - 1].1
}

// How much of the art a shade leaves, by place on the screen. It is lines along x times lines along y,
// all in the ground's colour, so it is worked out once per column and once per row.

/// Home (`.tv-backdrop-shade`).
fn home_shade(x: f32, y: f32) -> (f32, f32) {
    let across = (1.0 - ramp(x / 1920.0, &[(0.0, 1.0), (0.24, 0.72), (0.52, 0.28), (0.78, 0.0)]))
        * (1.0 - ramp((1920.0 - x) / 1920.0, &[(0.0, 0.38), (0.22, 0.0)]))
        * (1.0 - ramp((1920.0 - x) / 1228.8, &[(0.68, 0.0), (1.0, 1.0)]));
    let down = (1.0 - ramp(y, &[(0.0, 0.77), (100.0, 0.74), (144.0, 0.52), (200.0, 0.24), (254.0, 0.07), (294.0, 0.0)]))
        * (1.0 - ramp(y / 1080.0, &[(0.0, 0.08), (0.28, 0.0), (0.43, 0.46), (0.58, 0.78), (0.82, 1.0)]))
        * (1.0 - ramp(y / 626.4, &[(0.58, 0.0), (1.0, 1.0)]));
    (across, down)
}
/// The film page (`.details-scrim`).
fn film_shade(x: f32, y: f32) -> (f32, f32) {
    (1.0 - ramp(x / 1920.0, &[(0.0, 0.98), (0.43, 0.82), (0.76, 0.12)]), 1.0 - ramp((1080.0 - y) / 1080.0, &[(0.0, 0.92), (0.49, 0.0)]))
}

/// A series' page (`.series-hero-scrim`), 608 px high.
fn series_shade(x: f32, y: f32) -> (f32, f32) {
    (1.0 - ramp(x / 1920.0, &[(0.0, 0.98), (0.48, 0.72), (1.0, 0.12)]), 1.0 - ramp((608.0 - y) / 608.0, &[(0.0, 1.0), (0.42, 0.0)]))
}

fn shaded(mut art: RgbaImage, strength: f32, shade: impl Fn(f32, f32) -> (f32, f32)) -> RgbaImage {
    let across: Vec<f32> = (0..art.width()).map(|x| shade(x as f32 + 0.5, 0.0).0).collect();
    for (y, row) in art.rows_mut().enumerate() {
        let down = shade(0.0, y as f32 + 0.5).1 * strength;
        for (p, x) in row.zip(&across) {
            let keep = down * x;
            for c in 0..3 { p.0[c] = (GROUND[c] as f32 + (p.0[c] as f32 - GROUND[c] as f32) * keep).round() as u8 }
            p.0[3] = 255;
        }
    }
    art
}

#[cfg(test)]
mod tests {
    use super::*;
    pub(super) fn logo_cache(now: Instant, w: u32, h: u32) -> Pictures {
        let mut art = Pictures { all: HashMap::new(), return_card: None, wishes: Arc::default(), frame: 7, animating: false, busy: false };
        let state = State::Ready { tex: 9, w, h, since: now, reveal: Reveal::Immediate, ambient: None };
        art.all.insert(Key::Remote("logo".into(), 880, 162, Fit::Whole), Entry { state, used: 1 });
        art
    }

    #[test]
    fn return_card_has_last_priority_for_eviction_but_still_counts_against_the_limit() {
        let now = Instant::now();
        let mut art = logo_cache(now, 300, 90);
        let opener = art.oldest_ready().unwrap();
        let other = Key::Remote("other".into(), 176, 264, Fit::Cover);
        let state = State::Ready { tex: 10, w: 176, h: 264, since: now, reveal: Reveal::Immediate, ambient: None };
        art.all.insert(other.clone(), Entry { state, used: 2 });
        assert!(art.oldest_ready() == Some(opener.clone()));
        art.return_card = Some(9);
        assert_eq!(art.held(), (2, (300 * 90 + 176 * 264) * 4));
        assert!(art.oldest_ready() == Some(other.clone()));
        art.all.get_mut(&other).unwrap().used = art.frame - 1;
        assert!(art.oldest_ready() == Some(opener.clone()));
        art.all.get_mut(&opener).unwrap().used = art.frame;
        assert!(art.oldest_ready().is_none());
    }

    #[test]
    fn launch_posters_prioritise_the_first_visible_row_and_reset_on_navigation() {
        let now = Instant::now();
        let mut art = logo_cache(now, 300, 90);
        let mut row = LaunchPosters::default();
        let rect = (88., 550., 176., 264.);
        let size = (176, 264);
        row.begin(true);
        for (url, x) in [("card", 88.), ("outside", 1920.), ("empty", -176.), ("second", 304.)] {
            let got = art.get(url, size.0, size.1, Fit::Cover, now);
            row.observe(&art, url, size, (x, rect.1, rect.2, rect.3), got);
        }
        art.ready("prefetch", 176, 264, Fit::Cover, now);
        assert_eq!(row.waiting.len(), 2);
        row.prioritise(&art);
        let mut queue = art.wishes.0.lock().unwrap();
        for url in ["card", "second", "prefetch"] {
            assert!(queue.pending.pop().unwrap().key == Key::Remote(url.to_owned(), 176, 264, Fit::Cover));
        }
        drop(queue);
        assert!(!row.ready());
        assert!(!row.refresh(&art));
        for (i, url) in ["card", "second"].into_iter().enumerate() {
            art.all.get_mut(&Key::Remote(url.into(), 176, 264, Fit::Cover)).unwrap().state = State::Failed;
            assert_eq!(row.refresh(&art), i == 1);
        }
        assert!(!row.refresh(&art));
        row.begin(false);
        row.observe(&art, "card", size, rect, None);
        assert!(row.ready());
    }

    #[test]
    fn launch_posters_ignore_fallbacks_but_await_the_last_visible_upload() {
        let now = Instant::now();
        let mut art = logo_cache(now, 300, 90);
        let mut row = LaunchPosters::default();
        let rect = (88., 550., 176., 264.);
        let size = (176, 264);
        let broken = Key::Remote("broken".to_owned(), 176, 264, Fit::Cover);
        art.all.insert(broken, Entry { state: State::Failed, used: 0 });
        row.begin(true);
        row.observe(&art, "", size, rect, None);
        row.observe(&art, "broken", size, rect, None);
        assert!(row.ready());
        let pic = Picture { tex: 1, w: 176., h: 264., shown: 0.3 };
        row.observe(&art, "card", size, rect, Some(pic));
        assert!(row.ready());
        row.begin(true);
        row.observe(&art, "card", size, rect, Some(Picture { shown: 1., ..pic }));
        assert!(row.ready());
    }

    #[test]
    fn home_logo_is_borrowed_at_integer_detail_sizes_without_a_second_texture() {
        let now = Instant::now();
        let mut art = logo_cache(now, 405, 162);
        for (height, width) in [(120, 300.0), (156, 390.0)] {
            let p = art.detail_logo("logo", 500, height, now).unwrap();
            assert_eq!((p.tex, p.w, p.h, p.shown), (9, width, height as f32, 1.0));
        }
        assert_eq!(art.all.values().next().unwrap().used, art.frame);
        assert_eq!(art.held(), (1, 405 * 162 * 4));
        assert!(art.wishes.0.lock().unwrap().pending.is_empty());
        assert!(!art.busy && !art.animating());
        let mut wide = logo_cache(now, 880, 162);
        let p = wide.ready("logo", 500, 120, Fit::Whole, now).unwrap();
        assert_eq!((p.w, p.h, p.shown), (500.0, 92.0, 1.0));
        assert!(wide.detail_logo("other", 500, 120, now).is_none());
        assert!(wide.detail_logo("logo", 500, 121, now).is_none());
        assert_eq!(wide.wishes.0.lock().unwrap().pending.len(), 2);
    }

    #[test]
    fn late_home_hit_settles_pending_detail_and_existing_detail_wins() {
        let now = Instant::now();
        let mut art = logo_cache(now, 405, 162);
        let key = Key::Remote("logo".into(), 500, 120, Fit::Whole);
        let state = State::Asked { reveal: Reveal::Logo, origin: 0, optional: false, cancel: Arc::default() };
        art.all.insert(key.clone(), Entry { state, used: 6 });
        assert_eq!(art.detail_logo("logo", 500, 120, now).unwrap().tex, 9);
        let State::Asked { reveal, .. } = art.all[&key].state else { panic!() };
        assert!(reveal == Reveal::Immediate);
        art.all.get_mut(&key).unwrap().state = State::Ready { tex: 4, w: 300, h: 120, since: now, reveal, ambient: None };
        let p = art.detail_logo("logo", 500, 120, now).unwrap();
        assert_eq!((p.tex, p.shown), (4, 1.0));
        assert!(art.wishes.0.lock().unwrap().pending.is_empty());
        assert!(!art.animating());
    }

    #[test]
    fn returning_to_an_inflight_hero_reports_only_a_different_active_ticket() {
        assert_eq!(reused_ticket(7, 7), None);
        assert_eq!(reused_ticket(7, 0), None);
        assert_eq!(reused_ticket(0, 0), None);
        assert_eq!(reused_ticket(0, 9), Some(9));
        assert_eq!(reused_ticket(7, 9), Some(9));
    }

    #[test]
    fn new_art_eases_out_and_detail_logos_ease_both_ways() {
        let ms = Duration::from_millis;
        for (kind, end, quarter, half) in [(Reveal::Regular, 120, 0.578125, 0.875), (Reveal::Logo, 200, 0.15625, 0.5)] {
            assert_eq!(kind.opacity(ms(0)), 0.0);
            assert_eq!(kind.opacity(ms(end / 4)), quarter);
            assert_eq!(kind.opacity(ms(end / 2)), half);
            assert!(kind.opacity(ms(end - 1)) < 1.0);
            assert_eq!(kind.opacity(ms(end)), 1.0);
            assert_eq!(kind.opacity(ms(end + 1)), 1.0);
        }
    }

    #[test]
    fn cache_hits_and_reduced_motion_settle_permanently() {
        for kind in [Reveal::Regular, Reveal::Logo] {
            for (continuous, reduced) in [(false, false), (true, true)] {
                let mut reveal = kind;
                assert_eq!(reveal.sample(kind, Duration::ZERO, true, false), 0.0);
                assert_eq!(reveal.sample(kind, Duration::from_millis(10), continuous, reduced), 1.0);
                assert_eq!(reveal.sample(kind, Duration::from_millis(20), true, false), 1.0);
            }
        }
        let mut cached = Reveal::Regular;
        assert_eq!(cached.sample(Reveal::Logo, Duration::ZERO, true, false), 1.0);
    }

    #[test]
    fn visible_failure_waits_for_a_new_visit_before_loading_the_same_url() {
        let now = Instant::now();
        for fit in [Fit::Home, Fit::Cover, Fit::Whole, Fit::Series, Fit::Film] {
            let mut art = logo_cache(now, 300, 90);
            art.get("offline", 8, 4, fit, now);
            {
                let mut queue = art.wishes.0.lock().unwrap();
                let job = queue.take().unwrap();
                queue.finish(job, None, None);
            }
            art.begin(now);
            for _ in 0..15 {
                // Some callers draw the fallback immediately, without asking for the texture.
                assert!(art.failed("offline", 8, 4, fit));
                art.begin(now);
            }
            assert!(art.wishes.0.lock().unwrap().pending.is_empty());
            assert!(!art.busy && !art.animating());
            // A complete frame without this picture ends the visit.
            art.begin(now);
            assert!(!art.failed("offline", 8, 4, fit));
            art.get("offline", 8, 4, fit, now);
            art.get("offline", 8, 4, fit, now);
            assert_eq!(art.wishes.0.lock().unwrap().pending.len(), 1);
            assert!(art.there("logo", 880, 162, Fit::Whole).is_some());
        }
    }

    #[test]
    fn a_failed_image_does_not_accumulate_urls_on_long_outages() {
        let now = Instant::now();
        let mut art = logo_cache(now, 300, 90);
        for n in 0..200 {
            let url = format!("unavailable-{n}");
            art.get(&url, 12, 12, Fit::Cover, now);
            {
                let mut queue = art.wishes.0.lock().unwrap();
                let job = queue.take().unwrap();
                queue.finish(job, None, None);
            }
            art.begin(now);
            assert!(art.failed(&url, 12, 12, Fit::Cover));
            assert!(art.all.len() <= 3);
            assert_eq!(art.wishes.0.lock().unwrap().reserved, 0);
        }
    }

    #[test]
    fn waiting_failure_and_hidden_art_do_not_count_as_motion() {
        let mut art = Pictures { all: HashMap::new(), return_card: None, wishes: Arc::default(), frame: 0, animating: false, busy: false };
        let now = Instant::now();
        for _ in 0..2 { assert!(art.detail_logo("test", 4, 2, now).is_none()) }
        assert_eq!(art.wishes.0.lock().unwrap().pending.len(), 1);
        assert!(art.busy && !art.animating());
        let key = Key::Remote("test".into(), 4, 2, Fit::Whole);
        {
            let mut queue = art.wishes.0.lock().unwrap();
            let job = queue.take().unwrap();
            queue.finish(job, None, None);
        }
        art.begin(now);
        assert!(art.failed("test", 4, 2, Fit::Whole) && art.busy && !art.animating());
        art.begin(now);
        assert!(!art.busy && !art.animating());
        let state = State::Ready { tex: 1, w: 4, h: 2, since: now, reveal: Reveal::Logo, ambient: None };
        art.all.insert(key, Entry { state, used: art.frame });
        art.begin(now);
        assert!(!art.busy && !art.animating());
        art.begin(now);
        assert_eq!(art.detail_logo("test", 4, 2, now).unwrap().shown, 1.0);
        assert!(!art.busy && !art.animating());
    }

    #[test]
    fn ambient_is_normalised_rgb_without_changing_pixels() {
        let art = RgbaImage::from_raw(2, 1, vec![255, 0, 255, 255, 0, 0, 255, 255]).unwrap();
        assert_eq!(average(&art), [0.5, 0.0, 1.0]);
        assert_eq!(art.get_pixel(0, 0).0, [255, 0, 255, 255]);
    }

    #[test]
    fn a_ramp_holds_its_ends_and_runs_straight_between() {
        let r = [(0.2, 1.0), (0.4, 0.0)];
        assert_eq!((ramp(0.0, &r), ramp(1.0, &r)), (1.0, 0.0));
        assert!((ramp(0.3, &r) - 0.5).abs() < 1e-5);
    }
    #[test]
    fn a_covered_picture_has_exactly_the_size_asked() {
        let raw = image::DynamicImage::new_rgb8(300, 169);
        assert_eq!(cover(raw, 352.0, 198.0, 352, 198, 0.5).dimensions(), (352, 198));
    }
    /// 16 x 16, lossy: red on the left, blue on the right.
    const LOSSY: &[u8] = b"\x52\x49\x46\x46\x40\x00\x00\x00\x57\x45\x42\x50\x56\x50\x38\x20\x34\x00\x00\x00\xd0\x01\x00\x9d\x01\x2a\x10\x00\x10\x00\x00\xc0\x12\x25\xa0\x02\x74\xba\x01\xf8\x00\x03\xb0\x00\xfe\xf9\xda\x7f\xfe\xbf\x77\xff\xe8\xc3\xfd\x6c\x1f\x86\x1f\xfe\xb6\x0f\xff\xda\x96\x01\xbf\x6a\x59\xd1\x50\x00";
    /// 16 x 16, lossy with transparency: nothing on the left, green on the right.
    const CLEAR: &[u8] = b"\x52\x49\x46\x46\x64\x00\x00\x00\x57\x45\x42\x50\x56\x50\x38\x58\x0a\x00\x00\x00\x10\x00\x00\x00\x0f\x00\x00\x0f\x00\x00\x41\x4c\x50\x48\x12\x00\x00\x00\x01\x0f\x30\xff\x11\x11\x42\x2c\x98\xcc\x5f\xba\x3b\x83\x88\xfe\x87\x2e\x56\x50\x38\x20\x2c\x00\x00\x00\x30\x01\x00\x9d\x01\x2a\x10\x00\x10\x00\x00\xc0\x12\x25\xa0\x00\x03\x70\x00\xfe\xfb\xa5\x7f\xff\xe9\xae\x07\xff\xfe\xef\x31\xff\xf7\x3e\x1f\xff\xf5\x1a\xff\xff\xa8\x3c\x00\x00";
    #[test]
    fn webp_is_read_lossy_and_with_transparency() {
        let a = decoded(LOSSY).expect("lossy WebP").to_rgba8();
        assert_eq!(a.dimensions(), (16, 16));
        let [l, r] = [a.get_pixel(2, 8).0, a.get_pixel(13, 8).0];
        assert!(l[0] > 150 && l[2] < 90 && r[2] > 150 && r[0] < 90 && l[3] == 255, "{l:?} {r:?}");
        let b = decoded(CLEAR).expect("WebP with transparency").to_rgba8();
        assert_eq!((b.dimensions(), b.get_pixel(2, 8).0[3], b.get_pixel(13, 8).0[3]), ((16, 16), 0, 255));
        assert!(b.get_pixel(13, 8).0[1] > 150);
    }
    #[test]
    fn the_shade_is_the_ground_at_the_left_of_home() {
        let art = shaded(RgbaImage::from_pixel(4, 4, image::Rgba([255; 4])), 1.0, |x, y| home_shade(x, y));
        assert_eq!(art.get_pixel(0, 0).0, [7, 8, 9, 255]);
    }
}

#[cfg(test)]
mod home_work_tests {
    use super::*;

    fn home(url: &str) -> Key { Key::Remote(url.into(), 1228, 626, Fit::Home) }

    #[test]
    fn warm_reversal_reuses_the_running_neighbour_but_exit_or_a_cold_target_cancels() {
        let now = Instant::now();
        for next in ["", "cold"] {
            let mut art = super::tests::logo_cache(now, 300, 90);
            let (_, entry) = art.all.drain().next().unwrap();
            art.all.insert(home("warm"), entry);
            art.warm_home("next", 1228, 626);
            let job = art.wishes.0.lock().unwrap().take().unwrap();
            art.select_home("warm", None);
            art.begin(now);
            art.select_home("next", None);
            art.get("next", 1228, 626, Fit::Home, now);
            art.select_home("warm", None);
            assert!(!job.cancelled() && art.optional(&home("next")));
            assert!(art.wishes.0.lock().unwrap().pending.is_empty());
            art.select_home(next, None);
            assert!(job.cancelled());
            assert!(!art.all.contains_key(&home("next")));
            art.wishes.0.lock().unwrap().finish(job, None, None);
            assert_eq!(art.wishes.0.lock().unwrap().reserved, 0);
        }
    }

    #[test]
    fn warm_reversal_never_keeps_queued_work_or_delays_a_new_neighbour() {
        let mut art = super::tests::logo_cache(Instant::now(), 300, 90);
        let (_, entry) = art.all.drain().next().unwrap();
        art.all.insert(home("warm"), entry);
        art.warm_home("next", 1228, 626);
        art.select_home("warm", None);
        assert!(art.wishes.0.lock().unwrap().pending.is_empty());
        art.warm_home("next", 1228, 626);
        let job = art.wishes.0.lock().unwrap().take().unwrap();
        art.select_home("warm", Some("new"));
        assert!(job.cancelled());
        art.wishes.0.lock().unwrap().finish(job, None, None);
        assert!(art.warm_home("new", 1228, 626));
    }

    #[test]
    fn full_queue_keeps_visible_home_and_retries_rejected_cards() {
        let now = Instant::now();
        let mut art = super::tests::logo_cache(now, 300, 90);
        for n in 0..100 { art.get(&n.to_string(), 176, 264, Fit::Cover, now); }
        art.get("current", 1228, 626, Fit::Home, now);
        assert!(art.all.len() <= 65);
        assert!(art.all.contains_key(&home("current")));
        let last = Key::Remote("99".into(), 176, 264, Fit::Cover);
        assert!(!art.all.contains_key(&last));
        art.begin(now);
        art.begin(now);
        art.get("99", 176, 264, Fit::Cover, now);
        assert!(art.all.contains_key(&last));
        assert!(!art.all.contains_key(&home("current")));
    }

    #[test]
    fn focus_promotes_one_neighbour_and_exit_retires_inflight_work() {
        let now = Instant::now();
        let mut art = super::tests::logo_cache(now, 300, 90);
        art.warm_home("next", 1228, 626);
        art.warm_home("other", 1228, 626);
        assert!(!art.all.contains_key(&home("other")));
        let job = art.wishes.0.lock().unwrap().take().unwrap();
        assert!(job.speculative);
        art.select_home("next", None);
        art.get("next", 1228, 626, Fit::Home, now);
        assert!(!job.cancelled());
        assert!(art.wishes.0.lock().unwrap().pending.is_empty());
        art.leave_home();
        assert!(job.cancelled());
        art.get("next", 1228, 626, Fit::Home, now);
        art.wishes.0.lock().unwrap().finish(job, None, None);
        art.begin(now);
        assert!(!art.failed("next", 1228, 626, Fit::Home));
        assert!(art.all.contains_key(&home("next")));
        assert_eq!(art.wishes.0.lock().unwrap().reserved, 0);
    }

    #[test]
    fn backpressure_counts_active_and_completed_pixels_until_consumed() {
        let now = Instant::now();
        let mut art = super::tests::logo_cache(now, 300, 90);
        for url in ["a", "b", "c", "d"] { art.get(url, 1920, 1080, Fit::Film, now); }
        let mut q = art.wishes.0.lock().unwrap();
        for _ in 0..3 {
            let job = q.take().unwrap();
            q.finish(job, None, None);
        }
        assert_eq!(q.reserved, 3 * 1920 * 1080 * 4);
        assert!(q.take().is_none());
        drop(q);
        art.begin(now);
        assert!(art.wishes.0.lock().unwrap().take().is_some());
    }

    #[test]
    fn tiny_home_preserves_centre_crop_and_opaque_shade() {
        let raw = image::DynamicImage::new_rgb8(640, 360);
        let made = home_image(raw, 1228, 626);
        assert_eq!(made.dimensions(), (640, 326));
        assert_eq!(made.get_pixel(0, 0).0, [7, 8, 9, 255]);
        assert_eq!(made.get_pixel(639, 325).0, [7, 8, 9, 255]);
    }
}

#[test]
fn visible_hero_bypasses_optional_upload_deadline() {
    let now = Instant::now();
    let mut art = tests::logo_cache(now, 300, 90);
    art.get("poster", 176, 264, Fit::Cover, now);
    art.warm_home("idle-only", 1228, 626);
    assert_eq!(art.all.len(), 2);
    art.get("main", 1228, 626, Fit::Home, now);
    let mut q = art.wishes.0.lock().unwrap();
    let visible = q.take().unwrap();
    assert!(visible.key.home());
    let card = q.take().unwrap();
    q.finish(card, None, None);
    q.finish(visible, None, None);
    assert_eq!(art.upload_index(&q.done, UPLOAD_BUDGET), Some(1));
    q.done.pop();
    assert_eq!(art.upload_index(&q.done, UPLOAD_BUDGET), None);
    assert_eq!(art.upload_index(&q.done, Duration::ZERO), Some(0));
}

#[test]
fn reversing_direction_discards_completed_speculation_and_failed_warm_can_retry_visible() {
    let now = Instant::now();
    let mut art = tests::logo_cache(now, 300, 90);
    for url in ["abandoned", "retry"] {
        art.warm_home(url, 1228, 626);
        let mut q = art.wishes.0.lock().unwrap();
        let job = q.take().unwrap();
        q.finish(job, None, None);
        drop(q);
        if url == "abandoned" { art.select_home("different", None); }
        else { art.begin(now); }
        assert_eq!(art.wishes.0.lock().unwrap().reserved, 0);
        assert!(!art.failed(url, 1228, 626, Fit::Home));
    }
    art.get("retry", 1228, 626, Fit::Home, now);
    assert_eq!(art.wishes.0.lock().unwrap().pending.len(), 1);
}
