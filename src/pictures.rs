//! Artwork: fetched and decoded away from the drawing thread, cut to exactly the size it is drawn at, and uploaded
//! a few at a time. The two backdrops get their shade worked in there too, so each is one layer on the screen.
use crate::http;
use image::{imageops, RgbaImage};
use plx_gfx::gfx;
use std::collections::HashMap;
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

pub const GROUND: [u8; 3] = [7, 8, 9];
const WORKERS: usize = 4;
/// Pictures not drawn lately go once all of them together pass this.
const KEEP: u64 = 72 << 20;
const PER_FRAME: usize = 2;
pub const REVEAL: Duration = Duration::from_millis(160);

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
    Asked,
    Failed,
    Ready { tex: u32, w: u32, h: u32, since: Instant },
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
type Done = (Key, Option<RgbaImage>);

pub struct Pictures {
    all: HashMap<Key, Entry>,
    /// Newest wish first: what is on the screen now goes before what was passed.
    wishes: Arc<(Mutex<Vec<Key>>, Condvar)>,
    done: Receiver<Done>,
    frame: u64,
    /// Something is still coming or appearing.
    pub busy: bool,
}

impl Pictures {
    pub fn start() -> Pictures {
        let wishes: Arc<(Mutex<Vec<Key>>, Condvar)> = Arc::default();
        let (tx, done) = channel();
        for n in 0..WORKERS {
            let (wishes, tx) = (wishes.clone(), tx.clone());
            let work = move || loop {
                let key = {
                    let mut list = wishes.0.lock().unwrap();
                    loop {
                        if let Some(k) = list.pop() { break k }
                        list = wishes.1.wait(list).unwrap();
                    }
                };
                let made = make(&key);
                if tx.send((key, made)).is_err() { return }
            };
            std::thread::Builder::new().name(format!("art{n}")).stack_size(1 << 20).spawn(work).expect("a picture thread");
        }
        Pictures { all: HashMap::new(), wishes, done, frame: 0, busy: false }
    }

    pub fn begin(&mut self, now: Instant) {
        self.frame += 1;
        for (key, made) in self.done.try_iter().take(PER_FRAME).collect::<Vec<_>>() {
            let state = made.map_or(State::Failed, |m| {
                let tex = gfx::upload_rgba(0, m.width() as i32, m.height() as i32, m.as_raw().as_ptr());
                State::Ready { tex, w: m.width(), h: m.height(), since: now }
            });
            if let Some(e) = self.all.get_mut(&key) { e.state = state }
        }
        let size = |e: &Entry| if let State::Ready { w, h, .. } = e.state { w as u64 * h as u64 * 4 } else { 0 };
        let mut total: u64 = self.all.values().map(size).sum();
        while total > KEEP {
            let frame = self.frame;
            let old = self.all.iter().filter(|(_, e)| e.used + 1 < frame && matches!(e.state, State::Ready { .. })).min_by_key(|(_, e)| e.used).map(|(k, _)| k.clone());
            let Some(e) = old.and_then(|k| self.all.remove(&k)) else { break };
            total -= size(&e);
            if let State::Ready { tex, .. } = e.state { gfx::delete_tex(tex) }
        }
        self.busy = self.all.values().any(|e| match e.state {
            State::Asked => true,
            State::Ready { since, .. } => now - since < REVEAL,
            State::Failed => false,
        });
    }

    /// The picture if it is there; asks for it if not.
    pub fn get(&mut self, url: &str, w: u32, h: u32, fit: Fit, now: Instant) -> Option<Picture> {
        if url.is_empty() { return None }
        self.ask(Key::Remote(url.to_string(), w, h, fit), now)
    }

    pub fn settings(&mut self, now: Instant) -> Option<Picture> { self.ask(Key::Settings, now) }

    fn ask(&mut self, key: Key, now: Instant) -> Option<Picture> {
        let frame = self.frame;
        if let Some(e) = self.all.get_mut(&key) {
            e.used = frame;
            return match e.state {
                State::Ready { tex, w, h, since } => Some(Picture { tex, w: w as f32, h: h as f32, shown: ((now - since).as_secs_f32() / REVEAL.as_secs_f32()).min(1.0) }),
                _ => None,
            };
        }
        self.busy = true;
        self.all.insert(key.clone(), Entry { state: State::Asked, used: frame });
        self.wishes.0.lock().unwrap().push(key);
        self.wishes.1.notify_one();
        None
    }
    /// The picture if it is there, asking for nothing.
    pub fn there(&self, url: &str, w: u32, h: u32, fit: Fit) -> Option<(u32, f32, f32)> {
        match self.all.get(&Key::Remote(url.to_string(), w, h, fit))?.state { State::Ready { tex, w, h, .. } => Some((tex, w as f32, h as f32)), _ => None }
    }
    /// Whether it can never come, so words may take its place.
    pub fn failed(&self, url: &str, w: u32, h: u32, fit: Fit) -> bool {
        matches!(self.all.get(&Key::Remote(url.to_string(), w, h, fit)), Some(Entry { state: State::Failed, .. }))
    }
    /// Pictures and their bytes on the graphics side.
    pub fn held(&self) -> (usize, u64) {
        let sizes = self.all.values().filter_map(|e| if let State::Ready { w, h, .. } = e.state { Some(w as u64 * h as u64 * 4) } else { None });
        sizes.fold((0, 0), |(n, b), s| (n + 1, b + s))
    }
}

fn make(key: &Key) -> Option<RgbaImage> {
    let Key::Remote(url, w, h, fit) = key else {
        let pixels = plx_gfx::svg::rasterize(include_str!("settings.svg"), 1920, 1080)?;
        return RgbaImage::from_raw(1920, 1080, pixels);
    };
    let got = http::ask("GET", url, "", "").filter(|a| a.status == 200)?;
    let at = Instant::now();
    let raw = decoded(&got.body)?;
    let read = at.elapsed();
    let made = match fit {
        Fit::Cover => cover(raw, *w as f32, *h as f32, *w, *h, 0.5),
        Fit::Whole => {
            let s = (*w as f32 / raw.width() as f32).min(*h as f32 / raw.height() as f32);
            let to = |v: u32| ((v as f32 * s).round() as u32).max(1);
            scaled(raw.to_rgba8(), to(raw.width()), to(raw.height()))
        }
        Fit::Home => shaded(cover(raw, *w as f32, *h as f32, *w, *h, 0.5), 1.0, |x, y| home_shade(x + 692.0, y)),
        Fit::Series => shaded(cover(raw, *w as f32, *h as f32, *w, *h, 0.35), 1.0, series_shade),
        Fit::Film => shaded(cover(raw, *w as f32 * 1.03, *h as f32 * 1.03, *w, *h, 0.5), 0.72, film_shade),
    };
    crate::STATS.picture(read, at.elapsed());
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

/// The middle `w` x `h` of the picture made to fill `full_w` x `full_h`; `down`: how far down it is taken from.
fn cover(raw: image::DynamicImage, full_w: f32, full_h: f32, w: u32, h: u32, down: f32) -> RgbaImage {
    let (rw, rh) = (raw.width() as f32, raw.height() as f32);
    let s = (full_w / rw).max(full_h / rh);
    let (cw, ch) = ((w as f32 / s).min(rw), (h as f32 / s).min(rh));
    let part = raw.crop_imm(((rw - cw) / 2.0).round() as u32, ((rh - ch) * down).round() as u32, (cw.round() as u32).max(1), (ch.round() as u32).max(1));
    scaled(part.to_rgba8(), w, h)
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
