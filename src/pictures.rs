//! Artwork: fetched and decoded away from the drawing thread, cut to exactly the size it is drawn at, and uploaded
//! a few at a time. The two backdrops get their shade worked in there too, so each is one layer on the screen.
use crate::{http, perf};
use image::{imageops, ImageDecoder, RgbaImage};
use plx_gfx::gfx;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

pub const GROUND: [u8; 3] = [7, 8, 9];
const WORKERS: usize = 4;
// Artwork is drawn at up to 1920×1080. Leave room for 4K RGBA sources
// while bounding the raw decode separately from the resized output budget.
const MAX_SOURCE_EDGE: u32 = 4096;
const MAX_DECODE_BYTES: u64 = 36 << 20;
const MAX_LOGO_DECODE_BYTES: u64 = 48 << 20;
static LARGE_LOGO: Mutex<()> = Mutex::new(());
/// Pictures not drawn lately go once all of them together pass this.
const KEEP: u64 = 72 << 20;
// Two visible rails, up to three backdrop layers and a title logo on Home.
// The grid covers three visible rows at the largest poster dimensions for
// each setting, plus room for a portrait. Upper bounds in MiB:
// compact 12.53 + 6.49, standard 12.89 + 7.52, large 13.92 + 8.95.
// Leave space for a resolved hero the Home draw is about to show.
const KEEP_FOR_BACK: u64 = 28 << 20;
const PER_FRAME: usize = 2;
const CARD_LOGO_REST: Duration = Duration::from_millis(150);
pub const REVEAL: Duration = Duration::from_millis(120);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Reveal { Regular, Immediate }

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
            Self::Immediate => return 1.0,
        };
        if elapsed >= duration { return 1.0 }
        let t = elapsed.as_secs_f32() / duration.as_secs_f32();
        match self {
            Self::Regular => 1.0 - (1.0 - t).powi(3),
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
    Asked { reveal: Reveal, origin: u64, optional: bool, focused: bool, cancel: Arc<AtomicBool> },
    Failed,
    Ready { tex: u32, w: u32, h: u32, since: Instant, reveal: Reveal, ambient: Option<[f32; 3]> },
}
struct Entry {
    state: State,
    used: u64,
}
impl Entry {
    fn bytes(&self) -> Option<u64> {
        match self.state {
            State::Ready { w, h, .. } => Some(w as u64 * h as u64 * 4),
            _ => None,
        }
    }
}

#[derive(Default)]
pub struct PageArt(Vec<Key>);

impl PageArt {
    pub(crate) fn retain(&mut self, mut visible: impl FnMut(&str, u32, u32, Fit) -> bool) {
        self.0.retain(|key| match key {
            Key::Remote(url, w, h, fit) => visible(url, *w, *h, *fit),
            Key::Settings => false,
        });
    }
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
    fn logo(&self) -> bool { matches!(self, Self::Remote(_, _, _, Fit::Whole)) }

    fn bytes(&self) -> u64 {
        let (w, h) = match self {
            Self::Remote(_, w, h, _) => (*w, *h),
            Self::Settings => (1920, 1080),
        };
        (w as u64 * h as u64).saturating_mul(4)
    }
}

// A hero gets the first free worker so the logo cannot delay its start.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Priority { Background, Visible, Logo, Hero }

struct Wish {
    key: Key,
    run: u64,
    queued: Option<Instant>,
    speculative: bool,
    priority: Priority,
    frame: u64,
    launch_order: usize,
    /// Started ahead of a picture that did not fit.
    passed: bool,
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
    frame: u64,
    focus_submitted: bool,
    pending: Vec<Wish>,
    done: Vec<Done>,
    reserved: u64,
    active: usize,
    /// A logo that passed is still holding its reservation.
    passing: bool,
    closed: bool,
    paused: bool,
}

impl Queue {
    fn take(&mut self) -> Option<Wish> {
        if self.paused || self.active == MAX_RESULTS { return None }
        let free = OUTPUT_BYTES - self.reserved;
        let mut next = self.best(|_| true)?;
        if self.pending[next].key.bytes() > free {
            // One logo at a time may pass. Recheck the head on every take,
            // so the blocked picture starts as soon as its reservation fits.
            if self.passing { return None }
            next = self.best(|w| {
                self.rank(w).1 >= Priority::Visible
                    && w.key.logo() && !w.speculative && w.key.bytes() <= free
            })?;
            self.pending[next].passed = true;
            self.passing = true;
        }
        let job = self.pending.remove(next);
        self.reserved += job.key.bytes();
        self.active += 1;
        Some(job)
    }

    fn best(&self, eligible: impl Fn(&Wish) -> bool) -> Option<usize> {
        // max_by_key takes the last match on a tie, keeping newest first.
        self.pending.iter().enumerate()
            .filter(|(_, job)| !job.cancelled() && eligible(job))
            .max_by_key(|(_, job)| self.rank(job))
            .map(|(i, _)| i)
    }

    fn rank(&self, job: &Wish) -> (bool, Priority, bool, usize) {
        if job.frame == self.frame {
            return (job.priority >= Priority::Logo, job.priority, true, job.launch_order)
        }
        // Uploads can wake workers before the new draw submits its requests.
        // Carry over the previous frame, but give newly submitted title art
        // precedence over both carried-over title requests.
        if job.frame == self.frame.saturating_sub(1)
            && (!self.focus_submitted || job.priority < Priority::Logo)
        {
            return (false, job.priority, false, job.launch_order)
        }
        (false, Priority::Background, false, 0)
    }

    fn reprioritise(&mut self, key: &Key, priority: Priority) -> bool {
        let Some(i) = self.pending.iter().position(|job| &job.key == key) else { return false };
        let job = &mut self.pending[i];
        // A visible use of a shared URL wins over a hidden use in the same frame.
        // On the next frame a picture can move either up or down.
        let current = job.frame == self.frame;
        let promoted = priority > job.priority;
        if !current || promoted {
            if !current { job.launch_order = 0; }
            job.priority = priority;
            if priority > Priority::Background { job.speculative = false; }
            job.frame = self.frame;
            if promoted {
                let job = self.pending.remove(i);
                self.pending.push(job);
            }
            return true;
        }
        false
    }

    fn release(&mut self, job: &Wish) {
        self.reserved -= job.key.bytes();
        self.active -= 1;
        if job.passed { self.passing = false }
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

/// Sleeps until there is a job to start. None once the pictures are gone.
fn next_job(wishes: &(Mutex<Queue>, Condvar)) -> Option<Wish> {
    let mut q = wishes.0.lock().unwrap();
    loop {
        if q.closed { return None }
        if let Some(job) = q.take() { return Some(job) }
        q = wishes.1.wait(q).unwrap();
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

    // Keep the first visible covers in row order during launch.
    pub fn prioritise(&self, art: &Pictures) {
        if self.waiting.is_empty() { return; }
        let mut queue = art.wishes.0.lock().unwrap();
        let frame = queue.frame;
        for wish in &mut queue.pending {
            if wish.frame != frame || wish.priority != Priority::Visible { continue }
            wish.launch_order = self.waiting.iter().position(|k| k == &wish.key)
                .map_or(0, |i| self.waiting.len() - i);
        }
    }
}

pub struct Pictures {
    all: HashMap<Key, Entry>,
    /// The focused cover offered by the shared card painter during the draw.
    pub(crate) return_card: Option<u32>,
    drawing: Option<PageArt>,
    returning: bool,
    card_logo: Option<(Key, Instant, bool)>,
    card_logo_seen: bool,
    clipped_cover: bool,
    front: PageArt,
    protected: HashMap<Key, usize>,
    wishes: Arc<(Mutex<Queue>, Condvar)>,
    frame: u64,
    offscreen_cover: bool,
    animating: bool,
    paint_only: bool,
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
                let Some(job) = next_job(&wishes) else { return };
                stage(job.run, perf::Phase::Queue, job.queued);
                let mut ambient = None;
                let made = make(&job, &mut ambient);
                wishes.0.lock().unwrap().finish(job, made, ambient);
                wishes.1.notify_all();
            };
            std::thread::Builder::new().name(format!("art{n}")).stack_size(1 << 20).spawn(work).expect("a picture thread");
        }
        Self::new(wishes)
    }

    fn new(wishes: Arc<(Mutex<Queue>, Condvar)>) -> Self {
        Self { all: HashMap::new(), return_card: None, drawing: None, returning: false, card_logo: None,
            card_logo_seen: false, clipped_cover: false,
            front: PageArt::default(), protected: HashMap::new(), wishes, frame: 0,
            offscreen_cover: false, animating: false, paint_only: false, busy: false }
    }

    pub(crate) fn pause_jobs(&self, paused: bool) {
        let mut queue = self.wishes.0.lock().unwrap();
        if queue.paused == paused { return }
        queue.paused = paused;
        if !paused { self.wishes.1.notify_all(); }
    }

    pub(crate) fn paint_only(&mut self, enabled: bool) { self.paint_only = enabled; }
    pub(crate) fn painting_only(&self) -> bool { self.paint_only }

    pub(crate) fn prepare_pages<'a>(&mut self, front: Option<&PageArt>, behind: impl IntoIterator<Item = &'a PageArt>) {
        self.front.0.clear();
        if let Some(front) = front { self.front.0.extend_from_slice(&front.0); }
        self.protected.clear();
        // Pages arrive in return order. Shared textures are charged only once.
        let mut left = KEEP_FOR_BACK;
        for (rank, page) in behind.into_iter().enumerate() {
            for key in &page.0 {
                if self.front.0.contains(key) || self.protected.contains_key(key) { continue }
                let Some(bytes) = self.all.get(key).and_then(Entry::bytes) else { continue };
                if bytes <= left {
                    self.protected.insert(key.clone(), rank);
                    left -= bytes;
                }
            }
        }
    }

    pub(crate) fn start_page(&mut self, restored: Option<&PageArt>) {
        self.returning = restored.is_some();
        self.card_logo_seen = false;
        if let Some(page) = restored {
            for key in &page.0 {
                if let Some(Entry { state: State::Ready { reveal, .. }, .. }) = self.all.get_mut(key) {
                    *reveal = Reveal::Immediate;
                }
            }
        }
        self.return_card = None;
        self.drawing = Some(PageArt::default());
    }

    pub(crate) fn returning(&self) -> bool { self.returning }

    pub(crate) fn visible_logo(&mut self, url: &str, w: u32, h: u32, now: Instant) -> Option<Picture> {
        self.there(url, w, h, Fit::Whole)?;
        self.title_logo(url, w, h, now, true)
    }

    pub(crate) fn finish_page(&mut self) -> PageArt {
        if !self.card_logo_seen { self.clear_card_logo(); }
        let mut page = self.drawing.take().unwrap_or_default();
        if let Some(tex) = self.return_card.take() {
            // Give the opener first claim on any cover space that is left.
            if let Some(i) = page.0.iter().position(|key| matches!(
                self.all.get(key).map(|entry| &entry.state), Some(State::Ready { tex: id, .. }) if *id == tex
            )) {
                let key = page.0.remove(i);
                let first_cover = page.0.iter().position(|key| matches!(key, Key::Remote(_, _, _, Fit::Cover))).unwrap_or(0);
                page.0.insert(first_cover, key);
            }
        }
        page
    }

    pub(crate) fn clip_cover(&mut self, clipped: bool) { self.clipped_cover = clipped; }

    fn record_visible(&mut self, key: Key) {
        if let Some(page) = &mut self.drawing {
            if !page.0.contains(&key) { page.0.push(key); }
        }
    }

    pub(crate) fn reset_viewer(&mut self) {
        self.return_card = None;
        self.card_logo = None;
        self.front.0.clear();
        self.protected.clear();
        self.drawing = None;
        let remote: Vec<_> = self.all.keys().filter(|key| matches!(key, Key::Remote(..))).cloned().collect();
        for key in remote { self.retire(&key); }
    }

    // Retire the cache entry together with the job. A cancelled worker can
    // finish after the same URL is requested again, even on a different profile.
    fn retire(&mut self, key: &Key) {
        match self.all.remove(key).map(|entry| entry.state) {
            Some(State::Asked { cancel, .. }) => {
                cancel.store(true, Relaxed);
                self.wishes.0.lock().unwrap().cancel(key);
                self.wishes.1.notify_all();
            }
            Some(State::Ready { tex, .. }) => gfx::delete_tex(tex),
            _ => {}
        }
    }

    pub(crate) fn leave_home(&mut self) {
        self.select_home("", &[]);
        self.select_home_logos("", &[]);
        self.clear_card_logo();
        // This is also the profile transition hook, before uploads resume.
        let focused: Vec<_> = self.all.iter().filter_map(|(key, entry)| {
            matches!(entry.state, State::Asked { focused: true, .. }).then(|| key.clone())
        }).collect();
        for key in focused { self.retire(&key); }
    }

    pub(crate) fn select_home(&mut self, url: &str, neighbours: &[Option<&str>]) {
        if self.paint_only { return }
        let mut stale = Vec::new();
        for (key, e) in &mut self.all {
            let Key::Remote(name, _, _, Fit::Home) = key else { continue };
            if let State::Asked { optional, .. } = &mut e.state {
                if name == url {
                    if *optional {
                        let promoted = self.wishes.0.lock().unwrap().reprioritise(key, Priority::Hero);
                        if promoted { self.wishes.1.notify_one(); }
                    }
                    *optional = false;
                } else if !*optional || !neighbours.contains(&Some(name.as_str())) {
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
                if spare && ready(url) && neighbours.iter().flatten().all(|name| ready(name))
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
        if self.paint_only { return false }
        let key = Key::Remote(url.into(), w, h, Fit::Home);
        if url.is_empty() || self.all.contains_key(&key) { return true }
        // A budget refusal is final for this focus. Only a busy queue retries.
        if !self.can_warm_home(key.bytes()) { return true }
        self.enqueue(key, Reveal::Immediate, true, Priority::Background)
    }

    pub(crate) fn select_home_logos(&mut self, current: &str, neighbours: &[Option<&str>]) {
        if self.paint_only { return }
        let mut stale = Vec::new();
        for (key, entry) in &mut self.all {
            let Key::Remote(url, 880, 162, Fit::Whole) = key else { continue };
            if let State::Asked { optional: true, .. } = entry.state {
                if url == current || neighbours.contains(&Some(url.as_str())) {
                    entry.used = self.frame;
                } else {
                    stale.push(key.clone());
                }
            }
        }
        for key in stale { self.retire(&key); }
    }

    pub(crate) fn warm_logo(&mut self, url: &str) -> bool {
        if self.paint_only { return false }
        self.warm_logo_key(Key::Remote(url.into(), 880, 162, Fit::Whole))
    }

    fn warm_logo_key(&mut self, key: Key) -> bool {
        self.all.contains_key(&key) || self.enqueue(key, Reveal::Immediate, true, Priority::Background)
    }

    // Only the focused card offers a logo. Wait until it has stayed there,
    // then submit after the page has offered all its visible artwork.
    pub(crate) fn offer_card_logo(&mut self, url: &str, height: u32, now: Instant) -> bool {
        self.card_logo_seen = true;
        let same = self.card_logo.as_ref().is_some_and(|(key, _, _)| {
            matches!(key, Key::Remote(name, 500, h, Fit::Whole) if name == url && *h == height)
        });
        if !same {
            self.clear_card_logo();
            self.card_logo = Some((Key::Remote(url.into(), 500, height, Fit::Whole), now, false));
        }
        self.card_logo.as_ref().is_some_and(|(_, since, sent)| {
            !*sent && now.saturating_duration_since(*since) < CARD_LOGO_REST
        })
    }

    pub(crate) fn warm_card_logo(&mut self, now: Instant) {
        let Some((key, since, sent)) = self.card_logo.as_ref().filter(|_| self.card_logo_seen) else { return };
        if let Some(Entry { state: State::Asked { optional: true, .. }, used }) = self.all.get_mut(key) {
            *used = self.frame;
        }
        if *sent || now.saturating_duration_since(*since) < CARD_LOGO_REST { return }
        let Key::Remote(url, _, _, _) = key else { return };
        let resident_home = self.there(url, 880, 162, Fit::Whole).is_some();
        let key = key.clone();
        let sent = resident_home || self.warm_logo_key(key);
        self.card_logo.as_mut().unwrap().2 = sent;
    }

    fn clear_card_logo(&mut self) {
        if let Some((key, _, _)) = self.card_logo.take() {
            if self.optional(&key) { self.retire(&key); }
        }
    }

    fn ordinary(&self, key: &Key) -> bool {
        !self.front.0.contains(key) && !self.protected.contains_key(key)
    }

    fn can_warm_home(&self, incoming: u64) -> bool {
        let retained: u64 = self.all.iter().filter(|(key, _)| !self.ordinary(key))
            .filter_map(|(_, entry)| entry.bytes()).sum();
        retained + incoming <= KEEP
    }

    fn make_room(&mut self, incoming: u64, ordinary_only: bool) -> bool {
        let mut bytes = self.held().1;
        if bytes + incoming <= KEEP { return true }
        if ordinary_only && !self.can_warm_home(incoming) { return false }
        // Expend the oldest ordinary entries first. Visible work can also
        // reclaim saved pictures in reverse return order if it needs to.
        let mut candidates: Vec<_> = self.all.iter().filter_map(|(key, entry)| {
            if ordinary_only && !self.ordinary(key) { return None }
            let size = entry.bytes()?;
            let protected = self.protected.get(key).map(|rank| std::cmp::Reverse(*rank));
            let priority = (self.front.0.contains(key), protected, entry.used);
            Some((priority, key.clone(), size))
        }).collect();
        candidates.sort_unstable_by_key(|(priority, _, _)| *priority);
        for (_, key, size) in candidates {
            self.retire(&key);
            bytes -= size;
            if bytes + incoming <= KEEP { return true }
        }
        false
    }

    pub fn begin(&mut self, now: Instant) { self.begin_limited(now, PER_FRAME); }

    pub(crate) fn begin_limited(&mut self, now: Instant, limit: usize) {
        self.frame += 1;
        {
            let mut queue = self.wishes.0.lock().unwrap();
            queue.frame = self.frame;
            queue.focus_submitted = false;
        }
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
                if q.paused { break; }
                let index = self.upload_index(&q.done, start.elapsed());
                let Some(i) = index else { break };
                q.done.remove(i)
            };
            self.busy = true;
            self.upload(&job, made, ambient, now);
            self.wishes.0.lock().unwrap().release(&job);
            self.wishes.1.notify_all();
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
        let Some(Entry { state: State::Asked { reveal, .. }, .. }) = self.all.get(&job.key) else { return };
        let reveal = *reveal;
        if let Some(m) = &made {
            let bytes = u64::from(m.width()) * u64::from(m.height()) * 4;
            let ordinary_only = job.key.home() && self.optional(&job.key);
            if !self.make_room(bytes, ordinary_only) {
                // Retention can change while a background backdrop is in flight.
                self.all.remove(&job.key);
                return
            }
        }
        let e = self.all.get_mut(&job.key).unwrap();
        let run = job.run;
        let optional = matches!(e.state, State::Asked { optional: true, .. });
        e.state = made.map_or(State::Failed, |m| {
            let start = (run != 0).then(Instant::now);
            let tex = gfx::upload_rgba(0, m.width() as i32, m.height() as i32, m.as_raw().as_ptr());
            stage(run, perf::Phase::Upload, start);
            if tex == 0 { return State::Failed }
            State::Ready { tex, w: m.width(), h: m.height(), since: now, reveal, ambient }
        });
        // A speculative failure must never suppress a later visible request.
        if optional && matches!(e.state, State::Failed) { self.all.remove(&job.key); }
    }

    fn enqueue(&mut self, key: Key, reveal: Reveal, speculative: bool, priority: Priority) -> bool {
        if key.bytes() > OUTPUT_BYTES { return false }
        let mut q = self.wishes.0.lock().unwrap();
        if speculative && (q.active != 0 || !q.pending.is_empty()) { return false }
        self.busy = true;
        let focused = priority >= Priority::Logo;
        // Leave two slots for the focused pair. If old focused work still
        // occupies those slots, a new focus can discard queued background work.
        if !focused && q.pending.len() >= MAX_PENDING - 2 { return false }
        if q.pending.len() == MAX_PENDING {
            let Some((i, _)) = q.pending.iter().enumerate()
                .filter(|(_, job)| job.frame != q.frame || job.priority < Priority::Logo)
                .min_by_key(|(_, job)| q.rank(job)) else { return false };
            let old = q.pending.remove(i);
            old.cancel.store(true, Relaxed);
            self.all.remove(&old.key);
        }
        let run = if key.home() && !speculative { perf::artwork_ticket() } else { 0 };
        let cancel = Arc::new(AtomicBool::new(false));
        let state = State::Asked { reveal, origin: run, optional: speculative, focused, cancel: cancel.clone() };
        self.all.insert(key.clone(), Entry { state, used: self.frame });
        let job = Wish { key, run, queued: (run != 0).then(Instant::now), speculative,
            priority, frame: q.frame, launch_order: 0, passed: false, cancel };
        q.pending.push(job);
        self.wishes.1.notify_one();
        true
    }

    /// Only visual work requested during this draw, never pending I/O.
    pub fn animating(&self) -> bool { self.animating }

    /// The page has offered its current title artwork, including cache hits
    /// and missing URLs. A title left over from the previous draw can yield now.
    pub(crate) fn finish_focus(&mut self) {
        if self.paint_only { return }
        let mut queue = self.wishes.0.lock().unwrap();
        queue.focus_submitted = true;
        if queue.pending.iter().any(|job| job.frame < queue.frame && job.priority >= Priority::Logo) {
            self.wishes.1.notify_all();
        }
    }

    pub(crate) fn set_cover_visible(&mut self, visible: bool) { self.offscreen_cover = !visible; }

    pub fn get(&mut self, url: &str, w: u32, h: u32, fit: Fit, now: Instant) -> Option<Picture> {
        if url.is_empty() { return None }
        let reveal = if fit == Fit::Home { Reveal::Immediate } else { Reveal::Regular };
        let priority = match fit {
            Fit::Home | Fit::Film | Fit::Series => Priority::Hero,
            Fit::Cover if self.offscreen_cover => Priority::Background,
            _ => Priority::Visible,
        };
        self.ask(Key::Remote(url.to_string(), w, h, fit), now, reveal, priority)
    }

    /// Detail owns the reveal clock, but shares its texture with other users
    /// of the same size, including the still borrowed by the player.
    pub(crate) fn detail_backdrop(&mut self, url: &str, w: u32, h: u32, fit: Fit, now: Instant) -> Option<Picture> {
        if url.is_empty() { return None }
        self.ask(Key::Remote(url.into(), w, h, fit), now, Reveal::Immediate, Priority::Hero)
    }

    /// Cache warming and callers that supply their own opacity.
    pub fn ready(&mut self, url: &str, w: u32, h: u32, fit: Fit, now: Instant) -> Option<Picture> {
        if url.is_empty() { return None }
        if fit == Fit::Whole {
            return self.logo(url, w, h, now, Reveal::Immediate, Priority::Background)
        }
        self.ask(Key::Remote(url.to_string(), w, h, fit), now, Reveal::Immediate, Priority::Background)
    }

    pub(crate) fn title_logo(&mut self, url: &str, w: u32, h: u32, now: Instant, immediate: bool) -> Option<Picture> {
        if url.is_empty() { return None }
        let reveal = if immediate { Reveal::Immediate } else { Reveal::Regular };
        self.logo(url, w, h, now, reveal, Priority::Logo)
    }

    fn logo(&mut self, url: &str, w: u32, h: u32, now: Instant, reveal: Reveal, priority: Priority) -> Option<Picture> {
        let mut key = Key::Remote(url.to_string(), w, h, Fit::Whole);
        // Keep a resident detail texture stable. Otherwise borrow Home's texture
        // directly, with one owner for eviction and one entry in the byte budget.
        if w == 500 && matches!(h, 120 | 156)
            && !matches!(self.all.get(&key), Some(Entry { state: State::Ready { .. }, .. })) {
            // Reuse the lookup string on every frame.
            if let Key::Remote(_, x, y, _) = &mut key { (*x, *y) = (880, 162) }
            if let Some(Entry { state: State::Ready { tex, w: tw, h: th, .. }, used }) = self.all.get_mut(&key) {
                if !self.paint_only { *used = self.frame; }
                let scale = (w as f64 / *tw as f64).min(h as f64 / *th as f64);
                let fit = |v: u32| (v as f64 * scale).round().max(1.0) as f32;
                let picture = Picture { tex: *tex, w: fit(*tw), h: fit(*th), shown: 1.0 };
                if self.paint_only { return Some(picture) }
                // A previously queued detail decode must not fade over visible art.
                if priority >= Priority::Logo && self.drawing.is_some() { self.record_visible(key.clone()); }
                if let Key::Remote(_, x, y, _) = &mut key { (*x, *y) = (w, h) }
                if let Some(Entry { state: State::Asked { reveal, .. }, .. }) = self.all.get_mut(&key) {
                    *reveal = Reveal::Immediate;
                }
                return Some(picture)
            }
            if let Key::Remote(_, x, y, _) = &mut key { (*x, *y) = (w, h) }
        }
        self.ask(key, now, reveal, priority)
    }

    pub fn settings(&mut self, now: Instant) -> Option<Picture> { self.ask(Key::Settings, now, Reveal::Regular, Priority::Visible) }

    fn ask(&mut self, key: Key, now: Instant, requested: Reveal, priority: Priority) -> Option<Picture> {
        if self.paint_only {
            return match &self.all.get(&key)?.state {
                State::Ready { tex, w, h, .. } => Some(Picture { tex: *tex, w: *w as f32, h: *h as f32, shown: 1.0 }),
                _ => None,
            }
        }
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
                    let picture = Picture { tex: *tex, w: *w as f32, h: *h as f32, shown };
                    if priority != Priority::Background && !self.clipped_cover { self.record_visible(key); }
                    Some(picture)
                }
                State::Asked { reveal, origin, optional, focused, .. } => {
                    let reprioritised = self.wishes.0.lock().unwrap().reprioritise(&key, priority);
                    if reprioritised { self.wishes.1.notify_one(); }
                    *focused |= priority >= Priority::Logo;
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
        self.enqueue(key, requested, false, priority);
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
            if !self.paint_only { *used = self.frame; }
            return true;
        }
        false
    }
    /// Pictures and their bytes on the graphics side.
    pub fn held(&self) -> (usize, u64) {
        let sizes = self.all.values().filter_map(Entry::bytes);
        sizes.fold((0, 0), |(n, b), s| (n + 1, b + s))
    }
}

#[cfg(test)]
impl Pictures {
    pub(crate) fn fixture() -> Self {
        Self::new(Arc::default())
    }

    pub(crate) fn seed(&mut self, url: &str, w: u32, h: u32, fit: Fit, picture: Option<u32>, now: Instant) {
        let key = Key::Remote(url.into(), w, h, fit);
        self.retire(&key);
        let state = picture.map_or(State::Failed, |tex| State::Ready {
            tex, w, h, since: now, reveal: Reveal::Immediate, ambient: None,
        });
        self.all.insert(key, Entry { state, used: self.frame });
    }

    pub(crate) fn requested(&self, url: &str, w: u32, h: u32, fit: Fit) -> bool {
        self.all.contains_key(&Key::Remote(url.into(), w, h, fit))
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
    let Some((raw, _large_logo)) = decode_picture(&got.body, key.logo()) else {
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
            let (w, h) = (to(raw.width()), to(raw.height()));
            scaled(raw.into_rgba8(), w, h)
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
fn decode_picture(body: &[u8], logo: bool) -> Option<(image::DynamicImage, Option<MutexGuard<'static, ()>>)> {
    static SAID: Mutex<Vec<String>> = Mutex::new(Vec::new());
    image::guess_format(body)
        .and_then(|format| {
            let mut reader = image::ImageReader::with_format(std::io::Cursor::new(body), format);
            let mut limits = image::Limits::default();
            limits.max_image_width = Some(MAX_SOURCE_EDGE);
            limits.max_image_height = Some(MAX_SOURCE_EDGE);
            limits.max_alloc = Some(if logo { MAX_LOGO_DECODE_BYTES } else { MAX_DECODE_BYTES });
            reader.limits(limits.clone());
            if !logo { return reader.decode().map(|pixels| (pixels, None)) }

            let mut decoder = reader.into_decoder()?;
            let bytes = decoder.total_bytes();
            limits.reserve(bytes)?;
            // Hold the permit through resizing, while the full-sized
            // pixels are still live. The ceiling applies to native pixels.
            let permit = (bytes > MAX_DECODE_BYTES)
                .then(|| LARGE_LOGO.lock().unwrap_or_else(|e| e.into_inner()));
            decoder.set_limits(limits)?;
            image::DynamicImage::from_decoder(decoder).map(|pixels| (pixels, permit))
        })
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

#[cfg(test)]
fn decoded(body: &[u8]) -> Option<image::DynamicImage> {
    decode_picture(body, false).map(|(pixels, _)| pixels)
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
        let mut art = Pictures::new(Arc::new((Mutex::new(Queue { frame: 7, ..Queue::default() }), Condvar::new())));
        art.frame = 7;
        let state = State::Ready { tex: 9, w, h, since: now, reveal: Reveal::Immediate, ambient: None };
        art.all.insert(Key::Remote("logo".into(), 880, 162, Fit::Whole), Entry { state, used: 1 });
        art
    }

    // Real cache entries, with texture zero so eviction needs no GL context.
    fn resident(art: &mut Pictures, url: &str, w: u32, h: u32, fit: Fit, now: Instant) -> Key {
        let key = Key::Remote(url.into(), w, h, fit);
        let state = State::Ready { tex: 0, w, h, since: now, reveal: Reveal::Regular, ambient: None };
        art.all.insert(key.clone(), Entry { state, used: art.frame });
        key
    }

    fn detail_pressure(art: &mut Pictures, now: Instant) {
        for n in 0..13 {
            art.make_room(1920 * 1080 * 4, false);
            resident(art, &format!("detail-{n}"), 1920, 1080, Fit::Film, now);
            assert!(art.held().1 <= KEEP);
            art.frame += 1;
        }
    }

    #[test]
    fn home_prefetch_reclaims_the_oldest_ordinary_art_for_both_backdrops() {
        let now = Instant::now();
        let mut art = Pictures::fixture();
        for n in 0..18 {
            resident(&mut art, &format!("old-{n}"), 1024, 1024, Fit::Film, now);
            art.frame += 1;
        }
        assert_eq!(art.held().1, KEEP);
        for (n, url) in ["sideways", "down"].into_iter().enumerate() {
            assert!(art.warm_home(url, 1228, 626));
            assert!(art.requested(url, 1228, 626, Fit::Home), "{url} was refused despite an ordinary cache");
            assert!(art.make_room(1228 * 626 * 4, true));
            art.retire(&Key::Remote(url.into(), 1228, 626, Fit::Home));
            resident(&mut art, url, 1228, 626, Fit::Home, now);
            assert!(art.there(&format!("old-{n}"), 1024, 1024, Fit::Film).is_none());
            assert!(art.there(&format!("old-{}", n + 1), 1024, 1024, Fit::Film).is_some());
        }
    }

    #[test]
    fn home_prefetch_cannot_evict_visible_or_saved_art_when_memory_fills() {
        let now = Instant::now();
        let mut art = Pictures::fixture();
        let saved = resident(&mut art, "saved", 1024, 1024, Fit::Home, now);
        assert!(art.warm_home("down", 1228, 626));
        let job = art.wishes.0.lock().unwrap().take().unwrap();

        // Other uploads can fill the cache while the optional backdrop fetches.
        let front = PageArt((0..17).map(|n| {
            resident(&mut art, &format!("visible-{n}"), 1024, 1024, Fit::Film, now)
        }).collect());
        art.prepare_pages(Some(&front), [&PageArt(vec![saved.clone()])]);
        assert_eq!(art.held().1, KEEP);
        let before = art.held();
        art.upload(&job, Some(RgbaImage::new(1228, 626)), None, now);
        art.wishes.0.lock().unwrap().release(&job);
        assert_eq!(art.held(), before);
        assert!(!art.requested("down", 1228, 626, Fit::Home));
        assert!(art.all.contains_key(&saved));
        assert!(front.0.iter().all(|key| art.all.contains_key(key)));

        art.begin_limited(now, 0);
        for _ in 0..2 {
            assert!(art.warm_home("sideways", 1228, 626), "a budget refusal must finish the warm attempt");
            assert!(!art.requested("sideways", 1228, 626, Fit::Home));
            assert!(!art.busy && !art.animating());
        }
    }

    #[test]
    fn home_prefetch_needs_enough_ordinary_art_to_make_room() {
        let now = Instant::now();
        for (width, fits) in [(1024, true), (1025, false)] {
            let mut art = Pictures::fixture();
            let saved = resident(&mut art, "saved", 1024, 1024, Fit::Home, now);
            let front = PageArt((0..16).map(|n| {
                resident(&mut art, &format!("visible-{n}"), 1024, 1024, Fit::Film, now)
            }).collect());
            let ordinary = resident(&mut art, "ordinary", 1024, 1024, Fit::Cover, now);
            art.prepare_pages(Some(&front), [&PageArt(vec![saved.clone()])]);
            assert_eq!(art.held().1, KEEP);
            assert!(art.warm_home("down", width, 1024));
            assert_eq!(art.requested("down", width, 1024, Fit::Home), fits);
            assert_eq!(art.make_room(u64::from(width) * 1024 * 4, true), fits);
            assert_eq!(art.all.contains_key(&ordinary), !fits);
            assert!(art.all.contains_key(&saved));
            assert!(front.0.iter().all(|key| art.all.contains_key(key)));
        }
    }

    #[test]
    fn first_frame_back_to_home_or_grid_keeps_every_visible_picture_at_full_opacity() {
        let now = Instant::now();
        for is_home in [true, false] {
            let mut art = Pictures::new(Arc::default());
            let (w, h, count) = if is_home { (176, 264, 9) } else { (256, 384, 12) };
            art.start_page(None);
            if is_home {
                resident(&mut art, "hero", 1228, 626, Fit::Home, now);
                resident(&mut art, "title", 880, 162, Fit::Whole, now);
                art.get("hero", 1228, 626, Fit::Home, now).unwrap();
                art.title_logo("title", 880, 162, now, true).unwrap();
            }
            for n in 0..count {
                let url = format!("poster-{n}");
                resident(&mut art, &url, w, h, Fit::Cover, now);
                art.get(&url, w, h, Fit::Cover, now).unwrap();
            }
            let hidden = resident(&mut art, "neighbour", w, h, Fit::Cover, now);
            art.clip_cover(true);
            art.get("neighbour", w, h, Fit::Cover, now).unwrap();
            art.clip_cover(false);
            let page = art.finish_page();
            assert!(!page.0.contains(&hidden));
            art.prepare_pages(None, [&page]);
            detail_pressure(&mut art, now);
            assert!(!art.all.contains_key(&hidden));

            art.prepare_pages(Some(&page), []);
            art.start_page(Some(&page));
            if is_home {
                assert_eq!(art.get("hero", 1228, 626, Fit::Home, now).unwrap().shown, 1.0);
                assert_eq!(art.title_logo("title", 880, 162, now, true).unwrap().shown, 1.0);
            }
            for n in 0..count {
                assert_eq!(art.get(&format!("poster-{n}"), w, h, Fit::Cover, now).unwrap().shown, 1.0);
            }
        }
    }

    #[test]
    fn a_deep_stack_keeps_the_nearest_page_then_home_under_its_own_cap() {
        let now = Instant::now();
        let mut art = Pictures::new(Arc::default());
        let mut page = |name| PageArt(vec![resident(&mut art, name, 2048, 1536, Fit::Film, now)]);
        let (front, back, home, deep) = (page("front"), page("back"), page("home"), page("deep"));
        art.prepare_pages(Some(&front), [&back, &home, &deep]);
        assert_eq!(art.protected.values().copied().min(), Some(0));
        assert!(art.protected.contains_key(&back.0[0]));
        assert!(art.protected.contains_key(&home.0[0]));
        assert!(!art.protected.contains_key(&deep.0[0]));
        let protected: u64 = art.protected.keys().map(|key| art.all[key].bytes().unwrap()).sum();
        assert_eq!(protected, 24 << 20);
        assert!(protected <= KEEP_FOR_BACK);

        art.make_room(24 << 20, false);
        art.frame += 1;
        resident(&mut art, "other", 2048, 3072, Fit::Film, now);
        art.make_room(12 << 20, false);
        resident(&mut art, "new", 2048, 1536, Fit::Film, now);
        assert_eq!(art.held().1, KEEP);
        assert!(art.all.contains_key(&front.0[0]));
        assert!(art.all.contains_key(&back.0[0]));
        assert!(art.all.contains_key(&home.0[0]));
        assert!(!art.all.contains_key(&deep.0[0]));

        // Removing the page releases the protection even if its key still exists.
        art.prepare_pages(Some(&front), []);
        assert!(art.protected.is_empty());
    }

    #[test]
    fn current_art_wins_when_an_upload_needs_space_held_for_the_stack() {
        let now = Instant::now();
        let mut art = Pictures::new(Arc::default());
        let front = PageArt((0..4).map(|n| resident(&mut art, &format!("front-{n}"), 2048, 1536, Fit::Film, now)).collect());
        let back = PageArt(vec![resident(&mut art, "back", 2048, 1536, Fit::Film, now)]);
        let home = PageArt(vec![resident(&mut art, "home", 2048, 1536, Fit::Film, now)]);
        assert_eq!(art.held().1, KEEP);
        art.prepare_pages(Some(&front), [&back, &home]);

        art.make_room(12 << 20, false);
        assert!(front.0.iter().all(|key| art.all.contains_key(key)));
        assert!(art.all.contains_key(&back.0[0]));
        assert!(!art.all.contains_key(&home.0[0]));
        assert_eq!(art.held().1 + (12 << 20), KEEP);
    }

    #[test]
    fn a_hidden_grid_refresh_releases_art_from_the_replaced_content() {
        use crate::pages::Screen;
        use crate::view::{Data, Message};

        let now = Instant::now();
        let grid = |image| {
            let raw = serde_json::json!({"look":"browse","eyebrow":"","title":"","pills":[],
                "letters":[],"letter":0,"query":"","words":[],"note":"","more":false,
                "busy":false,"error":"","empty":["",""],"cards":[{"id":"a","open":["film","a"],
                    "title":"","meta":"","progress":0,"watched":false,"image":image}]});
            let Message::Page(_, Data::Grid(grid)) = Message::read("grid", "wall".into(), &raw.to_string()).unwrap()
                else { panic!("expected grid") };
            grid
        };
        let mut screen = crate::grid::Page::new(*grid("before"), true);
        let mut art = Pictures::new(Arc::default());
        let before = resident(&mut art, "before", 240, 360, Fit::Cover, now);
        let mut saved = PageArt(vec![before.clone()]);
        screen.keep_art(&mut saved, now);
        assert!(saved.0.contains(&before));

        screen.renew(Data::Grid(grid("after")), now);
        screen.keep_art(&mut saved, now);
        art.prepare_pages(None, [&saved]);
        assert!(art.protected.is_empty());
        detail_pressure(&mut art, now);
        assert!(!art.all.contains_key(&before));
    }

    #[test]
    fn a_viewer_change_retires_saved_and_in_flight_art_even_when_the_url_is_reused() {
        let now = Instant::now();
        let mut art = Pictures::new(Arc::default());
        let cover = resident(&mut art, "cover", 240, 360, Fit::Cover, now);
        let saved = PageArt(vec![cover.clone()]);
        art.prepare_pages(None, [&saved]);
        art.get("waiting", 240, 360, Fit::Cover, now);
        let old = art.wishes.0.lock().unwrap().take().unwrap();
        art.reset_viewer();
        assert!(old.cancelled());
        assert_eq!(art.held(), (0, 0));
        assert!(art.protected.is_empty());
        assert!(art.get("cover", 240, 360, Fit::Cover, now).is_none());
        assert!(art.get("waiting", 240, 360, Fit::Cover, now).is_none());
        let mut queue = art.wishes.0.lock().unwrap();
        queue.finish(old, None, None);
        assert!(queue.done.is_empty());
        assert_eq!(queue.pending.len(), 2);
    }

    #[test]
    fn viewer_transitions_clear_art_before_the_next_draw_even_when_they_finish_between_frames() {
        use crate::{core::Core, draw::Ui, pages::App, start::{Kind, Step}, view::Message};

        let now = Instant::now();
        for kind in [Kind::Profiles, Kind::Wait, Kind::Server] {
            let mut app = App::new(Core::fixture());
            let mut ui = Ui::new();
            ui.art = Pictures::new(Arc::default());
            let step = |kind| Message::Start(Step { kind, ..Step::default() });
            app.take(step(Kind::None), now);
            let cover = resident(&mut ui.art, "cover", 240, 360, Fit::Cover, now);
            let detail_logo = resident(&mut ui.art, "shared-logo", 500, 156, Fit::Whole, now);
            let home_logo = resident(&mut ui.art, "shared-logo", crate::TITLE_LOGO_WIDTH, 162, Fit::Whole, now);
            let saved = PageArt(vec![cover, detail_logo, home_logo]);
            ui.art.prepare_pages(None, [&saved]);
            ui.art.get("waiting", 240, 360, Fit::Cover, now);
            let old = ui.art.wishes.0.lock().unwrap().take().unwrap();

            app.take(step(kind), now);
            app.take(step(Kind::None), now);
            let film = serde_json::json!({
                "id":"fixture", "title":"Fixture", "logo":"shared-logo", "chip":"", "parts":[],
                "tagline":"", "overview":"", "rating":-1, "credit":"", "choices":[],
                "resume":false, "listed":false, "options":false, "cast":[], "trailers":[], "facts":[]
            });
            app.take(Message::Go(("film".into(), "fixture".into())), now);
            app.take(Message::read("film", "fixture".into(), &film.to_string()).unwrap(), now);
            app.prepare_art(&mut ui);
            assert!(ui.art.title_logo("shared-logo", 500, 156, now, true).is_none(),
                "the first detail lookup reused a logo from the previous viewer");
            assert!(old.cancelled());
            assert_eq!(ui.art.held(), (0, 0));
            assert!(ui.art.there("cover", 240, 360, Fit::Cover).is_none());
            assert!(ui.art.get("cover", 240, 360, Fit::Cover, now).is_none());
            assert!(ui.art.get("waiting", 240, 360, Fit::Cover, now).is_none());

            {
                let mut queue = ui.art.wishes.0.lock().unwrap();
                queue.finish(old, Some(RgbaImage::new(240, 360)), None);
                assert!(queue.done.is_empty(), "old artwork reached the upload queue");
            }
            ui.art.begin(now);
            assert_eq!(ui.art.held(), (0, 0));
            assert!(ui.art.there("waiting", 240, 360, Fit::Cover).is_none());
            assert!(ui.art.get("waiting", 240, 360, Fit::Cover, now).is_none());
        }
    }

    #[test]
    fn returning_from_a_film_keeps_the_current_wall_and_finishes_its_fade() {
        let now = Instant::now();
        let mut art = Pictures::new(Arc::default());
        let cover = resident(&mut art, "wall", 256, 384, Fit::Cover, now);
        let saved = PageArt(vec![cover]);
        art.prepare_pages(Some(&saved), []);
        detail_pressure(&mut art, now);
        // Even a picture that still counts as continuous should come back opaque.
        art.all.get_mut(&saved.0[0]).unwrap().used = art.frame - 1;
        art.start_page(Some(&saved));
        assert_eq!(art.get("wall", 256, 384, Fit::Cover, now).unwrap().shown, 1.0);
    }

    #[test]
    fn paused_launch_keeps_twelve_finishes_in_order_and_starts_no_new_job() {
        let now = Instant::now();
        let mut art = Pictures::new(Arc::default());
        let keys: Vec<_> = (0..MAX_RESULTS).map(|id| Key::Remote(id.to_string(), 16, 24, Fit::Cover)).collect();
        for key in &keys { assert!(art.enqueue(key.clone(), Reveal::Regular, false, Priority::Visible)); }
        let active: Vec<_> = {
            let mut queue = art.wishes.0.lock().unwrap();
            (0..MAX_RESULTS).map(|_| queue.take().unwrap()).collect()
        };
        let next = Key::Remote("next".into(), 16, 24, Fit::Cover);
        assert!(art.enqueue(next.clone(), Reveal::Regular, false, Priority::Visible));
        art.pause_jobs(true);
        {
            let mut queue = art.wishes.0.lock().unwrap();
            for job in active.into_iter().rev() { queue.finish(job, None, None); }
        }
        // Completed workers can publish while paused, but neither a new job
        // nor a previously completed upload can be taken from the queue.
        art.pump(now, MAX_RESULTS);
        {
            let mut queue = art.wishes.0.lock().unwrap();
            assert!(queue.take().is_none());
            assert!(queue.done.iter().map(|d| &d.job.key).eq(&keys));
        }
        art.pause_jobs(false);
        for (i, key) in keys.iter().enumerate() {
            art.pump(now, 1);
            assert!(matches!(art.all[key].state, State::Failed));
            assert_eq!(art.wishes.0.lock().unwrap().done.len(), MAX_RESULTS - i - 1);
        }
        assert!(art.wishes.0.lock().unwrap().take().unwrap().key == next);
    }

    #[test]
    fn rehearsal_reads_resident_posters_without_touching_their_age_or_reveal() {
        let now = Instant::now();
        let mut art = logo_cache(now, 300, 90);
        let key = resident(&mut art, "ready", 16, 24, Fit::Cover, now);
        art.all.get_mut(&key).unwrap().used = 6;
        art.paint_only(true);
        assert_eq!(art.get("ready", 16, 24, Fit::Cover, now).unwrap().shown, 1.0);
        assert!(art.get("missing", 16, 24, Fit::Cover, now).is_none());
        assert_eq!(art.all[&key].used, 6);
        assert!(!art.animating());
        assert!(art.wishes.0.lock().unwrap().pending.is_empty());
        art.paint_only(false);
        assert_eq!(art.get("ready", 16, 24, Fit::Cover, now).unwrap().shown, 0.0);
    }

    #[test]
    fn launch_posters_prioritise_the_first_visible_row_and_reset_on_navigation() {
        let now = Instant::now();
        let mut art = logo_cache(now, 300, 90);
        let mut row = LaunchPosters::default();
        let rect = (88., 550., 176., 264.);
        let size = (176, 264);
        row.begin(true);
        art.get("opening-hero", 1228, 626, Fit::Home, now);
        art.title_logo("opening-logo", 880, 162, now, true);
        for (url, x) in [("card", 88.), ("outside", 1920.), ("empty", -176.), ("second", 304.)] {
            art.set_cover_visible(x < 1920. && x + rect.2 > 0.);
            let got = art.get(url, size.0, size.1, Fit::Cover, now);
            row.observe(&art, url, size, (x, rect.1, rect.2, rect.3), got);
        }
        art.set_cover_visible(true);
        art.ready("prefetch", 176, 264, Fit::Cover, now);
        assert_eq!(row.waiting.len(), 2);
        row.prioritise(&art);
        let take = || art.wishes.0.lock().unwrap().take().unwrap();
        assert!(take().key == Key::Remote("opening-hero".into(), 1228, 626, Fit::Home));
        assert!(take().key == Key::Remote("opening-logo".into(), 880, 162, Fit::Whole));
        for url in ["card", "second", "prefetch", "empty", "outside"] {
            assert!(take().key == Key::Remote(url.to_owned(), 176, 264, Fit::Cover));
        }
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
            let p = art.title_logo("logo", 500, height, now, true).unwrap();
            assert_eq!((p.tex, p.w, p.h, p.shown), (9, width, height as f32, 1.0));
        }
        assert_eq!(art.all.values().next().unwrap().used, art.frame);
        assert_eq!(art.held(), (1, 405 * 162 * 4));
        assert!(art.wishes.0.lock().unwrap().pending.is_empty());
        assert!(!art.busy && !art.animating());
        let mut wide = logo_cache(now, 880, 162);
        let p = wide.ready("logo", 500, 120, Fit::Whole, now).unwrap();
        assert_eq!((p.w, p.h, p.shown), (500.0, 92.0, 1.0));
        assert!(wide.title_logo("other", 500, 120, now, true).is_none());
        assert!(wide.title_logo("logo", 500, 121, now, true).is_none());
        assert_eq!(wide.wishes.0.lock().unwrap().pending.len(), 2);
    }

    #[test]
    fn late_home_hit_settles_pending_detail_and_existing_detail_wins() {
        let now = Instant::now();
        let mut art = logo_cache(now, 405, 162);
        let key = Key::Remote("logo".into(), 500, 120, Fit::Whole);
        let state = State::Asked { reveal: Reveal::Regular, origin: 0, optional: false, focused: true, cancel: Arc::default() };
        art.all.insert(key.clone(), Entry { state, used: 6 });
        assert_eq!(art.title_logo("logo", 500, 120, now, true).unwrap().tex, 9);
        let State::Asked { reveal, .. } = art.all[&key].state else { panic!() };
        assert!(reveal == Reveal::Immediate);
        art.all.get_mut(&key).unwrap().state = State::Ready { tex: 4, w: 300, h: 120, since: now, reveal, ambient: None };
        let p = art.title_logo("logo", 500, 120, now, true).unwrap();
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
    fn new_art_eases_out() {
        let ms = Duration::from_millis;
        let kind = Reveal::Regular;
        assert_eq!(kind.opacity(ms(0)), 0.0);
        assert_eq!(kind.opacity(ms(30)), 0.578125);
        assert_eq!(kind.opacity(ms(60)), 0.875);
        assert!(kind.opacity(ms(119)) < 1.0);
        assert_eq!(kind.opacity(ms(120)), 1.0);
        assert_eq!(kind.opacity(ms(121)), 1.0);
    }

    #[test]
    fn cache_hits_and_reduced_motion_settle_permanently() {
        let kind = Reveal::Regular;
        for (continuous, reduced) in [(false, false), (true, true)] {
            let mut reveal = kind;
            assert_eq!(reveal.sample(kind, Duration::ZERO, true, false), 0.0);
            assert_eq!(reveal.sample(kind, Duration::from_millis(10), continuous, reduced), 1.0);
            assert_eq!(reveal.sample(kind, Duration::from_millis(20), true, false), 1.0);
        }
        let mut cached = Reveal::Regular;
        assert_eq!(cached.sample(Reveal::Immediate, Duration::ZERO, true, false), 1.0);
    }

    #[test]
    fn pick_something_keeps_the_120_ms_backdrop_fade() {
        let now = Instant::now();
        let mut art = Pictures::fixture();
        // This is the lookup used by the Pick Something result.
        assert!(art.get("pick", 1920, 1080, Fit::Film, now).is_none());
        let key = Key::Remote("pick".into(), 1920, 1080, Fit::Film);
        let entry = art.all.get_mut(&key).unwrap();
        let State::Asked { reveal, .. } = entry.state else { panic!("expected a request") };
        entry.state = State::Ready { tex: 0, w: 1920, h: 1080, since: now, reveal, ambient: None };
        for (elapsed, strength) in [(0, 0.0), (30, 0.578125), (60, 0.875), (120, 1.0)] {
            let at = now + Duration::from_millis(elapsed);
            assert_eq!(art.get("pick", 1920, 1080, Fit::Film, at).unwrap().shown, strength);
        }
        assert!(art.there("pick", 1920, 1080, Fit::Film).is_some());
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
        let mut art = Pictures::new(Arc::default());
        let now = Instant::now();
        for _ in 0..2 { assert!(art.title_logo("test", 4, 2, now, true).is_none()) }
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
        let state = State::Ready { tex: 1, w: 4, h: 2, since: now, reveal: Reveal::Regular, ambient: None };
        art.all.insert(key, Entry { state, used: art.frame });
        art.begin(now);
        assert!(!art.busy && !art.animating());
        art.begin(now);
        assert_eq!(art.title_logo("test", 4, 2, now, true).unwrap().shown, 1.0);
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

    fn png(width: u32, height: u32, color: image::ExtendedColorType) -> Vec<u8> {
        use image::ImageEncoder;
        let pixels = vec![0; (width * height) as usize * (usize::from(color.bits_per_pixel()) / 8)];
        let mut bytes = Vec::new();
        image::codecs::png::PngEncoder::new(&mut bytes)
            .write_image(&pixels, width, height, color).unwrap();
        bytes
    }

    #[test]
    fn picture_decode_limits_each_edge_even_for_a_small_pixel_buffer() {
        let at_limit = png(4096, 1, image::ExtendedColorType::L8);
        assert_eq!(decoded(&at_limit).unwrap().width(), 4096);
        for (w, h) in [(4097, 1), (1, 4097)] {
            let too_long = png(w, h, image::ExtendedColorType::L8);
            assert!(decoded(&too_long).is_none());
        }
    }

    #[test]
    fn picture_decode_limits_compressed_png_by_decoded_bytes() {
        // Both pictures have acceptable dimensions. Only 16-bit RGBA
        // exceeds the decoded-byte limit at 2400 × 2100.
        let rgba = png(2400, 2100, image::ExtendedColorType::Rgba8);
        assert!(decoded(&rgba).is_some());
        let rgba16 = png(2400, 2100, image::ExtendedColorType::Rgba16);
        assert!(rgba16.len() < 1 << 20);
        assert!(decoded(&rgba16).is_none());
        let (logo, permit) = decode_picture(&rgba16, true).expect("a logo below 48 MiB");
        assert_eq!((logo.width(), logo.height()), (2400, 2100));
        assert!(permit.is_some());
        assert!(matches!(LARGE_LOGO.try_lock(), Err(std::sync::TryLockError::WouldBlock)));
        drop(logo);
        drop(permit);
        assert!(LARGE_LOGO.try_lock().is_ok());

        let too_large = png(3000, 2200, image::ExtendedColorType::Rgba16);
        assert!(decode_picture(&too_large, true).is_none());
    }

    #[test]
    fn picture_decode_accepts_jpeg_and_limits_its_edge() {
        for (width, accepted) in [(1920, true), (4097, false)] {
            let mut bytes = Vec::new();
            image::codecs::jpeg::JpegEncoder::new(&mut bytes)
                .encode(&vec![128; width as usize * 8], width, 8, image::ExtendedColorType::L8)
                .unwrap();
            assert_eq!(decoded(&bytes).is_some(), accepted);
        }
    }

    #[test]
    fn picture_decode_limits_a_webp_edge() {
        let mut bytes = Vec::new();
        image::codecs::webp::WebPEncoder::new_lossless(&mut bytes)
            .encode(&vec![128; 4097 * 4], 4097, 1, image::ExtendedColorType::Rgba8)
            .unwrap();
        assert!(decoded(&bytes).is_none());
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
    fn early_logo_waits_for_idle_and_yields_to_new_visible_work() {
        let now = Instant::now();
        let mut art = Pictures::fixture();
        art.get("visible", 176, 264, Fit::Cover, now);
        assert!(!art.warm_logo("ahead"));
        let visible = take(&art).unwrap();
        assert!(!art.warm_logo("ahead"));
        art.retire(&visible.key);
        art.wishes.0.lock().unwrap().finish(visible, None, None);
        assert!(art.warm_logo("ahead"));
        art.get("visible", 176, 264, Fit::Cover, now);
        art.title_logo("title", 880, 162, now, true);
        art.get("hero", 1228, 626, Fit::Home, now);
        for key in [home("hero"), logo("title"),
            Key::Remote("visible".into(), 176, 264, Fit::Cover), logo("ahead")]
        {
            assert!(take(&art).unwrap().key == key);
        }
    }

    #[test]
    fn rested_card_logo_is_promoted_on_open_and_a_viewer_reset_cancels_the_fetch() {
        let now = Instant::now();
        let mut art = Pictures::fixture();
        art.start_page(None);
        assert!(art.offer_card_logo("detail", 156, now));
        art.warm_card_logo(now + Duration::from_millis(149));
        assert!(take(&art).is_none());
        let rested = now + CARD_LOGO_REST;
        assert!(!art.offer_card_logo("detail", 156, rested));
        art.warm_card_logo(rested);
        art.finish_page();
        art.start_page(None);
        art.get("hero", 1920, 1080, Fit::Film, rested);
        art.title_logo("detail", 500, 156, rested, true);
        assert!(take(&art).unwrap().key == Key::Remote("hero".into(), 1920, 1080, Fit::Film));
        let opened = take(&art).unwrap();
        assert!(opened.key == Key::Remote("detail".into(), 500, 156, Fit::Whole));
        assert!(opened.priority == Priority::Logo);
        art.finish_page();
        assert!(!opened.cancelled());
        art.reset_viewer();
        assert!(opened.cancelled());
        assert!(!art.requested("detail", 500, 156, Fit::Whole));
    }

    #[test]
    fn cold_home_starts_hero_and_logo_then_visible_posters() {
        let now = Instant::now();
        let mut art = super::tests::logo_cache(now, 300, 90);
        art.select_home("hero", &[]);
        art.get("hero", 1228, 626, Fit::Home, now);
        art.title_logo("title", 880, 162, now, true);
        for url in ["first", "second"] { art.get(url, 176, 264, Fit::Cover, now); }
        art.set_cover_visible(false);
        art.get("offscreen", 176, 264, Fit::Cover, now);
        art.set_cover_visible(true);
        art.ready("studio-badge", 129, 17, Fit::Whole, now);

        for key in [home("hero"), logo("title"),
            Key::Remote("second".into(), 176, 264, Fit::Cover),
            Key::Remote("first".into(), 176, 264, Fit::Cover),
            Key::Remote("studio-badge".into(), 129, 17, Fit::Whole),
            Key::Remote("offscreen".into(), 176, 264, Fit::Cover)]
        {
            assert!(take(&art).unwrap().key == key);
        }
        assert!(take(&art).is_none());
    }

    #[test]
    fn cold_film_and_series_start_hero_and_logo_before_cast() {
        let now = Instant::now();
        for (fit, hero_h, logo_h) in [(Fit::Film, 1080, 156), (Fit::Series, 608, 120)] {
            let mut art = super::tests::logo_cache(now, 300, 90);
            art.get("hero", 1920, hero_h, fit, now);
            art.title_logo("title", 500, logo_h, now, true);
            art.get("cast", 200, 300, Fit::Cover, now);
            art.ready("hidden-title", 500, logo_h, Fit::Whole, now);
            assert!(take(&art).unwrap().key == Key::Remote("hero".into(), 1920, hero_h, fit));
            assert!(take(&art).unwrap().key == Key::Remote("title".into(), 500, logo_h, Fit::Whole));
            assert!(take(&art).unwrap().key == Key::Remote("cast".into(), 200, 300, Fit::Cover));
        }
    }

    #[test]
    fn workers_keep_focused_order_after_uploads_and_before_the_next_draw() {
        let now = Instant::now();
        let mut art = super::tests::logo_cache(now, 300, 90);
        art.get("upload", 176, 264, Fit::Cover, now);
        finish(&art, take(&art).unwrap());
        art.get("hero", 1228, 626, Fit::Home, now);
        art.title_logo("title", 880, 162, now, true);
        art.get("first", 176, 264, Fit::Cover, now);
        art.get("second", 176, 264, Fit::Cover, now);
        art.finish_focus();

        art.begin(now);
        assert_eq!(reserved(&art), 0);
        assert!(take(&art).unwrap().key == home("hero"));
        assert!(take(&art).unwrap().key == logo("title"));
        assert!(take(&art).unwrap().key == Key::Remote("second".into(), 176, 264, Fit::Cover));
    }

    #[test]
    fn current_focus_wins_during_the_draw_and_old_focus_drops_after_submission() {
        let now = Instant::now();
        let mut art = super::tests::logo_cache(now, 300, 90);
        // Keep the reused logo earlier in the queue than the superseded one.
        art.title_logo("current-title", 880, 162, now, true);
        art.title_logo("old-title", 880, 162, now, true);
        art.get("old-hero", 1920, 1080, Fit::Film, now);
        art.get("poster", 176, 264, Fit::Cover, now);
        art.finish_focus();

        art.begin(now);
        art.get("current-hero", 1920, 1080, Fit::Film, now);
        let hero = take(&art).unwrap();
        assert!(hero.key == Key::Remote("current-hero".into(), 1920, 1080, Fit::Film));
        art.title_logo("current-title", 880, 162, now, true);
        assert!(take(&art).is_some_and(|job| job.key == logo("current-title") && !job.passed));
        art.finish_focus();
        assert!(take(&art).unwrap().key == Key::Remote("poster".into(), 176, 264, Fit::Cover));
        art.begin(now);
        assert!(take(&art).is_none());
    }

    #[test]
    fn a_new_focus_promotes_its_queued_logo_and_ages_the_previous_one() {
        let now = Instant::now();
        let mut art = super::tests::logo_cache(now, 300, 90);
        art.select_home("old-hero", &[]);
        art.get("old-hero", 1228, 626, Fit::Home, now);
        art.title_logo("old-title", 880, 162, now, true);
        art.ready("current-title", 880, 162, Fit::Whole, now);

        art.begin(now);
        art.select_home("current-hero", &[]);
        art.get("current-hero", 1228, 626, Fit::Home, now);
        art.title_logo("current-title", 880, 162, now, true);
        art.finish_focus();
        art.get("visible", 176, 264, Fit::Cover, now);
        assert!(take(&art).unwrap().key == home("current-hero"));
        assert!(take(&art).unwrap().key == logo("current-title"));
        assert!(take(&art).unwrap().key == Key::Remote("visible".into(), 176, 264, Fit::Cover));
        assert!(!art.all.contains_key(&home("old-hero")));
        art.begin(now);
        assert!(take(&art).is_none());
    }

    #[test]
    fn a_profile_transition_retires_the_queued_logo_and_running_hero() {
        let now = Instant::now();
        let mut art = super::tests::logo_cache(now, 300, 90);
        art.get("shared-hero", 1920, 1080, Fit::Film, now);
        art.title_logo("shared-title", 500, 156, now, true);
        let old_hero = take(&art).unwrap();
        art.leave_home();
        assert!(old_hero.cancelled());
        assert!(take(&art).is_none());

        art.get("shared-hero", 1920, 1080, Fit::Film, now);
        art.title_logo("shared-title", 500, 156, now, true);
        finish(&art, old_hero);
        assert_eq!(reserved(&art), 0);
        let hero = take(&art).unwrap();
        let title = take(&art).unwrap();
        assert!(hero.key == Key::Remote("shared-hero".into(), 1920, 1080, Fit::Film));
        assert!(title.key == Key::Remote("shared-title".into(), 500, 156, Fit::Whole));
        assert!(!hero.cancelled() && !title.cancelled());
    }

    #[test]
    fn warm_reversal_reuses_the_running_neighbour_but_exit_or_a_cold_target_cancels() {
        let now = Instant::now();
        for next in ["", "cold"] {
            let mut art = super::tests::logo_cache(now, 300, 90);
            let (_, entry) = art.all.drain().next().unwrap();
            art.all.insert(home("warm"), entry);
            art.warm_home("next", 1228, 626);
            let job = art.wishes.0.lock().unwrap().take().unwrap();
            art.select_home("warm", &[]);
            art.begin(now);
            art.select_home("next", &[]);
            art.get("next", 1228, 626, Fit::Home, now);
            art.select_home("warm", &[]);
            assert!(!job.cancelled() && art.optional(&home("next")));
            assert!(art.wishes.0.lock().unwrap().pending.is_empty());
            art.select_home(next, &[]);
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
        art.select_home("warm", &[]);
        assert!(art.wishes.0.lock().unwrap().pending.is_empty());
        art.warm_home("next", 1228, 626);
        let job = art.wishes.0.lock().unwrap().take().unwrap();
        art.select_home("warm", &[Some("new")]);
        assert!(job.cancelled());
        art.wishes.0.lock().unwrap().finish(job, None, None);
        assert!(art.warm_home("new", 1228, 626));
    }

    #[test]
    fn a_full_queue_reserves_room_for_both_pictures_of_a_new_focus() {
        let now = Instant::now();
        let mut art = super::tests::logo_cache(now, 300, 90);
        for n in 0..MAX_PENDING { art.get(&n.to_string(), 176, 264, Fit::Cover, now); }
        art.get("old-hero", 1228, 626, Fit::Home, now);
        art.title_logo("old-title", 500, 156, now, true);
        let pending = art.wishes.0.lock().unwrap().pending.len();
        assert_eq!(pending, MAX_PENDING);

        art.begin(now);
        art.get("new-hero", 1920, 1080, Fit::Film, now);
        art.title_logo("new-title", 500, 156, now, true);
        let pending = art.wishes.0.lock().unwrap().pending.len();
        assert_eq!(pending, MAX_PENDING);
        assert!(take(&art).unwrap().key == Key::Remote("new-hero".into(), 1920, 1080, Fit::Film));
        assert!(take(&art).unwrap().key == Key::Remote("new-title".into(), 500, 156, Fit::Whole));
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
        art.select_home("next", &[]);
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

    fn logo(url: &str) -> Key { Key::Remote(url.into(), 880, 162, Fit::Whole) }

    /// A hero that does not fit ahead of a logo that does: 832,672 bytes free.
    fn blocked(art: &mut Pictures) -> Vec<Wish> {
        let mut active = Vec::new();
        for (url, w, h, fit) in [("film-a", 1920, 1080, Fit::Film), ("film-b", 1920, 1080, Fit::Film),
                                 ("home-old", 1228, 626, Fit::Home), ("series", 1920, 608, Fit::Series)] {
            assert!(art.enqueue(Key::Remote(url.into(), w, h, fit), Reveal::Regular, false, Priority::Visible));
            active.push(art.wishes.0.lock().unwrap().take().unwrap());
        }
        art.wishes.0.lock().unwrap().finish(active.pop().unwrap(), None, None);
        assert!(art.enqueue(home("hero"), Reveal::Immediate, false, Priority::Hero));
        active
    }

    fn take(art: &Pictures) -> Option<Wish> { art.wishes.0.lock().unwrap().take() }
    fn finish(art: &Pictures, job: Wish) { art.wishes.0.lock().unwrap().finish(job, None, None) }
    fn ask(art: &mut Pictures, key: Key) { assert!(art.enqueue(key, Reveal::Immediate, false, Priority::Visible)) }
    fn reserved(art: &Pictures) -> u64 { art.wishes.0.lock().unwrap().reserved }
    /// Release one result as an upload does, leaving the series result parked.
    fn consume(art: &Pictures, job: Wish) {
        let key = job.key.clone();
        finish(art, job);
        art.wishes.0.lock().unwrap().cancel(&key);
        art.wishes.1.notify_all();
    }

    #[test]
    fn a_fitting_logo_uses_a_free_worker_behind_a_blocked_hero() {
        let mut art = super::tests::logo_cache(Instant::now(), 300, 90);
        let _active = blocked(&mut art);
        ask(&mut art, logo("title"));
        assert_eq!(OUTPUT_BYTES - reserved(&art), 832_672);
        let job = take(&art);
        assert!(job.is_some_and(|job| job.key == logo("title")));
        assert_eq!(OUTPUT_BYTES - reserved(&art), 832_672 - 570_240);
        assert!(art.wishes.0.lock().unwrap().pending.iter().any(|job| job.key == home("hero")));
    }

    #[test]
    fn when_the_focused_hero_is_blocked_the_focused_logo_passes_first() {
        let now = Instant::now();
        let mut art = super::tests::logo_cache(now, 300, 90);
        let mut active = blocked(&mut art);
        art.title_logo("title", 880, 162, now, true);
        art.get("visible-mark", 100, 100, Fit::Whole, now);
        art.get("visible-poster", 176, 264, Fit::Cover, now);
        let title = take(&art).unwrap();
        assert!(title.key == logo("title") && title.passed);
        assert!(take(&art).is_none());

        consume(&art, active.pop().unwrap());
        assert!(take(&art).is_some_and(|job| job.key == home("hero") && !job.passed));
    }

    #[test]
    fn logos_pass_one_at_a_time_and_the_hero_starts_as_soon_as_it_fits() {
        let mut art = super::tests::logo_cache(Instant::now(), 300, 90);
        let mut active = blocked(&mut art);
        let small = |n: u32| Key::Remote(format!("s{n}"), 100, 100, Fit::Whole);
        ask(&mut art, small(0));
        ask(&mut art, small(1));
        let first = take(&art).unwrap();
        // Newest first, as before. The second waits although it fits.
        assert!(first.key == small(1));
        assert!(take(&art).is_none());
        // A steady stream: each release lets exactly one more through.
        let mut passing = first;
        for n in 2..40 {
            ask(&mut art, small(n));
            consume(&art, passing);
            passing = take(&art).unwrap();
            assert!(passing.key == small(n));
            assert!(take(&art).is_none());
        }
        // Room for the hero: it goes before the logos still waiting.
        consume(&art, active.pop().unwrap());
        assert!(take(&art).unwrap().key == home("hero"));
        assert!(take(&art).unwrap().key == small(0));
    }

    #[test]
    fn only_a_visible_logo_that_fits_passes_and_the_head_keeps_its_place() {
        let mut art = super::tests::logo_cache(Instant::now(), 300, 90);
        let _active = blocked(&mut art);
        let big = Key::Remote("big".into(), 880, 300, Fit::Whole);
        ask(&mut art, logo("cancelled"));
        ask(&mut art, logo("speculative"));
        ask(&mut art, big);
        ask(&mut art, Key::Remote("poster".into(), 176, 264, Fit::Cover));
        {
            let mut q = art.wishes.0.lock().unwrap();
            for job in &mut q.pending {
                if job.key == logo("cancelled") { job.cancel.store(true, Relaxed) }
                if job.key == logo("speculative") { job.speculative = true }
            }
        }
        let held = reserved(&art);
        assert!(take(&art).is_none());
        assert_eq!(reserved(&art), held);
        // A head that fits is taken as before, ahead of any logo.
        ask(&mut art, logo("visible"));
        let mut q = art.wishes.0.lock().unwrap();
        q.reserved = 0;
        let head = q.take();
        drop(q);
        assert!(head.is_some_and(|job| job.key == home("hero") && !job.passed));
    }

    #[test]
    fn a_full_result_list_still_stops_logos() {
        let mut art = super::tests::logo_cache(Instant::now(), 300, 90);
        let _active = blocked(&mut art);
        ask(&mut art, logo("title"));
        art.wishes.0.lock().unwrap().active = MAX_RESULTS;
        assert!(take(&art).is_none());
    }

    #[test]
    fn cancelling_a_logo_that_passed_frees_its_turn() {
        let now = Instant::now();
        // Still fetching, then finished and waiting for upload.
        for finished in [false, true] {
            let mut art = super::tests::logo_cache(now, 300, 90);
            let _active = blocked(&mut art);
            let held = reserved(&art);
            ask(&mut art, logo("old"));
            let job = take(&art).unwrap();
            if finished {
                finish(&art, job);
                art.retire(&logo("old"));
            } else {
                art.retire(&logo("old"));
                finish(&art, job);
            }
            assert_eq!(reserved(&art), held);
            ask(&mut art, logo("new"));
            assert!(take(&art).unwrap().key == logo("new"));
        }
    }

    #[test]
    fn a_sleeping_worker_wakes_for_a_passing_logo_and_after_each_release() {
        let mut art = super::tests::logo_cache(Instant::now(), 300, 90);
        let mut active = blocked(&mut art);
        let wishes = art.wishes.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || while let Some(job) = next_job(&wishes) {
            tx.send(job).unwrap();
        });
        let next = || rx.recv_timeout(Duration::from_secs(5)).unwrap();
        ask(&mut art, logo("one"));
        let one = next();
        assert!(one.key == logo("one"));
        ask(&mut art, logo("two"));
        consume(&art, one);
        let two = next();
        assert!(two.key == logo("two"));
        consume(&art, two);
        consume(&art, active.pop().unwrap());
        assert!(next().key == home("hero"));
        drop(art);
        worker.join().unwrap();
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
        if url == "abandoned" { art.select_home("different", &[]); }
        else { art.begin(now); }
        assert_eq!(art.wishes.0.lock().unwrap().reserved, 0);
        assert!(!art.failed(url, 1228, 626, Fit::Home));
    }
    art.get("retry", 1228, 626, Fit::Home, now);
    assert_eq!(art.wishes.0.lock().unwrap().pending.len(), 1);
}
