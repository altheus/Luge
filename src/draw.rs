//! Small words over the player's drawing library: text by the web app's places, wrapping, icons, movement.
use crate::pictures::{Fit, Picture, Pictures};
use plx_gfx::{gfx::{self, Zoom}, svg, text};
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::ffi::{CStr, CString};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::{Duration, Instant};

pub type Ink = [f32; 4];
pub const fn white(a: f32) -> Ink { [1.0, 1.0, 1.0, a] }
pub const fn rgb(r: u8, g: u8, b: u8) -> Ink { [r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, 1.0] }
pub const fn faint(c: Ink, a: f32) -> Ink { [c[0], c[1], c[2], a] }
pub const TEXT: Ink = rgb(244, 244, 242);
pub const GREY: Ink = rgb(146, 147, 152);

/// The original Inter weight and its pixel size.
pub const fn face(px: i32, weight: i32) -> i32 { text::fit::face(px, weight) }
pub const fn clock(px: i32, weight: i32) -> i32 { text::fit::clock(px, weight) }

fn c(s: &str) -> CString { CString::new(s.replace('\0', "")).unwrap_or_default() }
pub fn wide(s: &str, f: i32) -> f32 { text::text_width(c(s).as_ptr(), f, 0) }
/// Faces under 32 px stand a pixel lower in their box here than in the web app (measured by `place.py`).
fn top(y: f32, f: i32) -> f32 { y.round() - (text::fit::px(f) < 32) as i32 as f32 }
/// `y`: the top of the line's box, as the web app measures it.
pub fn put(s: &str, x: f32, y: f32, f: i32, ink: Ink) -> f32 {
    if s.is_empty() { return 0.0 }
    put_line(&c(s), x, y, f, ink)
}

fn put_line(s: &CStr, x: f32, y: f32, f: i32, ink: Ink) -> f32 {
    #[cfg(test)]
    PAINTED_TEXT.with(|painted| {
        if let Some(runs) = painted.borrow_mut().as_mut() {
            runs.push(PaintedText { alpha: ink[3], text: s.to_string_lossy().into_owned(), font: f, x, y });
        }
    });
    text::draw_text(s.as_ptr(), x.round(), top(y, f), f, ink.as_ptr(), 0, 0, Zoom::NONE)
}

#[cfg(test)]
#[derive(Debug)]
pub(crate) struct PaintedText {
    pub alpha: f32,
    pub text: String,
    pub font: i32,
    pub x: f32,
    pub y: f32,
}

#[cfg(test)]
thread_local! {
    static PAINTED_TEXT: RefCell<Option<Vec<PaintedText>>> = const { RefCell::new(None) };
}

#[cfg(test)]
pub(crate) fn paint_text(draw: impl FnOnce()) -> Vec<PaintedText> {
    use std::rc::Rc;
    let sources = Rc::new(RefCell::new(gfx::backdrop::Sources::default()));
    sources.borrow_mut().begin(vec![]);
    let _record = gfx::backdrop::discover(sources);
    PAINTED_TEXT.with(|painted| *painted.borrow_mut() = Some(Vec::new()));
    draw();
    PAINTED_TEXT.with(|painted| painted.borrow_mut().take().unwrap())
}
pub fn spaced(s: &str, x: f32, y: f32, f: i32, ink: Ink, gap: f32) { text::draw_text_tracked(c(s).as_ptr(), x.round(), top(y, f), f, ink.as_ptr(), 0, 0, Zoom::NONE, gap); }
pub fn spaced_wide(s: &str, f: i32, gap: f32) -> f32 { text::text_width_tracked(c(s).as_ptr(), f, 0, gap) }
pub fn centred(s: &str, mid: f32, y: f32, f: i32, ink: Ink) { put(s, (mid - (wide(s, f) + 1.0) / 2.0).floor(), y, f, ink); }

/// Keep the same control and hit target for every language. Measure the
/// rendered string in the real face before shortening it as a last resort.
pub(crate) fn control_face(word: &str, room: f32, px: i32, weight: i32) -> i32 {
    for size in (19..=px).rev() {
        let f = face(size, weight);
        if wide(word, f) <= room { return f; }
    }
    face(18, weight)
}

pub(crate) fn control_centre(word: &str, centre: f32, y: f32, room: f32, px: i32, weight: i32, ink: Ink) {
    let f = control_face(word, room, px, weight);
    if wide(word, f) <= room {
        centred(word, centre, y, f, ink);
    } else {
        centred(&cut(word, room, f), centre, y, f, ink);
    }
}

/// Keep a space before the ellipsis when it fits.
pub fn cut(s: &str, room: f32, f: i32) -> String {
    if wide(s, f) <= room { return s.to_string() }
    let ends: Vec<usize> = s.char_indices().map(|(i, _)| i).collect();
    let fits = ends.partition_point(|&i| wide(&format!("{}…", &s[..i]), f) <= room);
    format!("{}…", &s[..ends[fits.saturating_sub(1)]])
}
/// At most `most` lines; the last one ends in "…" where there was more. A word breaks after its hyphens too.
pub fn wrap(s: &str, room: f32, f: i32, most: usize) -> Vec<String> {
    let mut words: Vec<&str> = Vec::new();
    for word in s.split_inclusive([' ', '\n']) { words.extend(word.split_inclusive('-')) }
    let (mut lines, mut line) = (Vec::new(), String::new());
    for word in words {
        if !line.is_empty() && wide(format!("{line}{word}").trim_end(), f) > room {
            if lines.len() + 1 == most {
                // The line keeps the words it had, as in a browser, and gives letters only where the dots don't fit after them.
                let line = line.trim_end();
                let whole = format!("{line}…");
                lines.push(if wide(&whole, f) <= room { whole } else { cut(&whole, room, f) });
                return lines;
            }
            lines.push(std::mem::take(&mut line).trim_end().to_string());
        }
        line += word;
    }
    if !line.trim().is_empty() { lines.push(cut(line.trim_end(), room, f)) }
    lines
}

pub fn fill(x: f32, y: f32, w: f32, h: f32, r: f32, ink: Ink) { gfx::draw_rrect(x, y, w, h, r, r, ink.as_ptr()) }
/// A box with a line of `line` px inside its edge.
pub fn outline(x: f32, y: f32, w: f32, h: f32, r: f32, line: f32, ink: Ink, inside: Ink) { gfx::draw_rrect_sheened(x, y, w, h, r, r, inside.as_ptr(), line, ink.as_ptr(), 0.0, 1.0) }
/// White over white, as the web app's borders lie on their own ground: `edge` over `ground`.
pub fn framed(x: f32, y: f32, w: f32, h: f32, r: f32, line: f32, edge: f32, ground: f32) { outline(x, y, w, h, r, line, white(edge + ground - edge * ground), white(ground)) }
/// A box that goes from one colour at its top to another at its foot, with a line of white at its edge.
pub fn slope(x: f32, y: f32, w: f32, h: f32, r: f32, top: Ink, foot: Ink, line: f32) { gfx::draw_rect_sheened(x, y, w, h, r, top.as_ptr(), foot.as_ptr(), 1.0, white(line).as_ptr(), 0.0, 1.0) }
/// The ring of what has the focus, with its light.
pub fn ring(x: f32, y: f32, w: f32, h: f32, r: f32) {
    gfx::draw_shadow(x, y, w, h, r, 24.0, 0.0, r, white(0.28).as_ptr());
    outline(x - 4.0, y - 4.0, w + 8.0, h + 8.0, r + 4.0, 4.0, white(0.94), white(0.0));
}
/// The thinner ring of a row or a key.
pub fn thin_ring(x: f32, y: f32, w: f32, h: f32, r: f32) {
    gfx::draw_shadow(x, y, w, h, r, 24.0, 0.0, r, white(0.28).as_ptr());
    outline(x - 2.0, y - 2.0, w + 4.0, h + 4.0, r + 2.0, 2.0, white(0.88), white(0.0));
}
/// A row of choices in one rounded box, as wide as its words: the chosen one is grey, the one with the focus white.
pub fn capsule(tabs: &[crate::view::Tab], x: f32, y: f32, on: Option<usize>, first: Spot) -> f32 {
    let wides: Vec<f32> = tabs.iter().map(|t| wide(&t.label, face(22, 500)).ceil() + 38.0).collect();
    let all = wides.iter().sum::<f32>() + 6.0 * (tabs.len() as f32 + 1.0);
    fill(x, y, all, 58.0, 29.0, white(0.06));
    let mut at = x + 6.0;
    for (n, (tab, w)) in tabs.iter().zip(wides).enumerate() {
        let on = on == Some(n);
        spot(at, y, w, 58.0, (first.0, first.1 + n));
        if on { thin_ring(at, y + 6.0, w, 46.0, 23.0) }
        if on || tab.on { fill(at, y + 6.0, w, 46.0, 23.0, if on { TEXT } else { white(0.2) }) }
        put(&tab.label, at + 19.0, y + 16.0, face(22, 500), if on { rgb(8, 9, 10) } else if tab.on { white(1.0) } else { GREY });
        at += w + 6.0;
    }
    all
}
pub fn glow(x: f32, y: f32, w: f32, h: f32, r: f32) { gfx::draw_shadow(x, y, w, h, r, 24.0, 0.0, r, white(0.16).as_ptr()) }
pub fn picture(p: Picture, x: f32, y: f32, w: f32, h: f32, r: f32, a: f32) { gfx::draw_tex(p.tex, x, y, w, h, r, white(a).as_ptr()) }

pub fn ease(t: f32) -> f32 { 1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3) }
/// A scalar animation. Reversals start at the value already reached,
/// even on a frame that was skipped by the compositor.
#[derive(Clone, Copy)]
pub struct Move {
    from: f32, pub to: f32, since: Option<Instant>, took: Duration, settle: Duration, curve: Curve, epoch: u32,
}
#[derive(Clone, Copy)]
enum Curve { Out, Smooth, Spring(f32) }
impl Curve {
    fn sample(self, t: f32) -> f32 {
        match self {
            Self::Out => ease(t),
            Self::Smooth => t * t * (3.0 - 2.0 * t),
            // Damped unit step, t in response periods. The response is
            // the natural period, not the end of the animation.
            Self::Spring(d) => {
                let x = t * std::f32::consts::TAU;
                let q = (1.0 - d * d).sqrt();
                let (s, c) = (x * q).sin_cos();
                1.0 - (-d * x).exp() * (c + d * s / q)
            }
        }
    }
    fn settle(self, response: Duration, distance: f32) -> Duration {
        let Self::Spring(d) = self else { return response };
        // Finish only once the remaining envelope cannot move a whole
        // pixel or contribute a full tint step, including after reversal.
        let q = (1.0 - d * d).sqrt();
        let periods = ((distance.abs() * 2.0).max(255.0) / q).ln() / (d * std::f32::consts::TAU);
        response.mul_f32(periods)
    }
}

// An old clock must stay settled after a brief Reduce Motion toggle,
// even if its control was offscreen the entire time.
static PREFERENCE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
pub fn epoch() -> u32 { PREFERENCE.load(std::sync::atomic::Ordering::Relaxed) }
pub fn reduced() -> bool { epoch() & 1 != 0 }
pub fn set_reduced(value: bool) {
    use std::sync::atomic::Ordering::Relaxed;
    let _ = PREFERENCE.try_update(Relaxed, Relaxed, |old|
        ((old & 1 != 0) != value).then(|| old.wrapping_add(1)));
}

// A pending lookup, menu dwell or toast needs another opportunity to draw,
// but it is not an animated frame. Only values sampled during paint count.
#[derive(Clone, Copy, Default)]
struct Paint { drawing: bool, wake: bool, motion: bool, focus: bool, clipped: bool }
thread_local! { static PAINT: std::cell::Cell<Paint> = const { std::cell::Cell::new(Paint {
    drawing: false, wake: false, motion: false, focus: false, clipped: false
}) }; }
fn mark(active: bool, focus: bool) {
    PAINT.with(|clock| {
        let mut frame = clock.get();
        if frame.drawing {
            frame.wake = true;
            frame.motion |= active;
            frame.focus |= focus;
            clock.set(frame);
        }
    })
}
// Only the front layer can own a focus sample. Artwork and layers behind
// it may still be moving. A scrolling control must intersect its real clip.
pub fn foreground() {
    PAINT.with(|clock| clock.set(Paint { focus: false, clipped: false, ..clock.get() }))
}
pub fn expect_cue() {
    PAINT.with(|clock| clock.set(Paint { clipped: true, ..clock.get() }))
}
pub fn cue(x: f32, y: f32, w: f32, h: f32, top: f32, bottom: f32) {
    if x < 1920.0 && x + w > 0.0 && y < bottom && y + h > top {
        PAINT.with(|clock| clock.set(Paint { clipped: false, ..clock.get() }));
    }
}
#[cfg(test)]
pub fn motion_while(draw: impl FnOnce()) -> (bool, bool) {
    PAINT.with(|clock| {
        let prev = clock.replace(Paint { drawing: true, ..Paint::default() });
        draw();
        let frame = clock.replace(prev);
        (frame.motion, frame.focus)
    })
}

pub fn another_frame() -> bool { PAINT.with(|clock| clock.get().wake) }

impl Move {
    pub const fn at(v: f32) -> Move {
        Move { from: v, to: v, since: None, took: Duration::ZERO, settle: Duration::ZERO, curve: Curve::Out, epoch: 0 }
    }
    pub fn go(&mut self, to: f32, ms: u64, now: Instant) { self.target(to, ms, now, Curve::Out) }
    pub fn go_smooth(&mut self, to: f32, ms: u64, now: Instant) { self.target(to, ms, now, Curve::Smooth) }
    pub fn go_spring(&mut self, to: f32, response_ms: u64, damping: f32, now: Instant) {
        debug_assert!(damping > 0.0 && damping < 1.0);
        self.target(to, response_ms, now, Curve::Spring(damping))
    }
    fn target(&mut self, to: f32, ms: u64, now: Instant, curve: Curve) {
        if reduced() {
            *self = Self::at(to);
        } else if to != self.to {
            let from = self.value(now);
            *self = if from == to || ms == 0 { Self::at(to) }
                else {
                    let took = Duration::from_millis(ms);
                    Move { from, to, since: Some(now), took, curve, settle: curve.settle(took, to - from), epoch: epoch() }
                };
        }
    }
    pub fn moving(&self, now: Instant) -> bool {
        self.since.is_some_and(|s| self.epoch == epoch() && now.saturating_duration_since(s) < self.settle)
    }
    pub fn px(&self, now: Instant) -> f32 { self.now(now).round() }
    pub fn now(&self, now: Instant) -> f32 { self.sample(now, true) }
    pub fn decorative(&self, now: Instant) -> f32 { self.sample(now, false) }
    pub fn sample(&self, now: Instant, focus: bool) -> f32 {
        if !self.moving(now) { return self.to }
        mark(true, focus);
        self.interpolate(now)
    }
    fn value(&self, now: Instant) -> f32 {
        if self.moving(now) { self.interpolate(now) } else { self.to }
    }
    fn interpolate(&self, now: Instant) -> f32 {
        let t = now.saturating_duration_since(self.since.unwrap()).as_secs_f32() / self.took.as_secs_f32();
        self.from + (self.to - self.from) * self.curve.sample(t)
    }
}

#[derive(Default)]
#[derive(Clone)]
struct Lifts {
    // At most the visible cards that are growing or returning to rest.
    active: Vec<(Spot, Move, bool)>,
    pressed: bool,
}
impl Lifts {
    fn sample(&mut self, slot: Spot, on: bool, now: Instant) -> f32 {
        let target = if !on { 0.0 } else if self.pressed { -0.32 } else { 1.0 };
        let idx = match self.active.iter().position(|v| v.0 == slot) {
            Some(i) => i,
            None if !on => return 0.0,
            None => {
                self.active.push((slot, Move::at(0.0), true));
                self.active.len() - 1
            }
        };
        let (_, lift, seen) = &mut self.active[idx];
        *seen = true;
        lift.go(target, 120, now);
        lift.sample(now, on)
    }
}

impl Ui {
    pub fn pressed(&self) -> bool { self.lifts.pressed && !self.away }
    pub fn begin_motion(&mut self, pressed: bool) {
        PAINT.with(|clock| clock.set(Paint { drawing: true, ..Paint::default() }));
        self.captions.language(crate::localize::active());
        self.lifts.pressed = pressed;
        for lift in &mut self.lifts.active { lift.2 = false }
    }
    pub fn end_motion(&mut self, view: crate::perf::Surface) {
        self.lifts.active.retain(|(_, lift, seen)| *seen && (lift.to != 0.0 || lift.moving(self.now)));
        let frame = PAINT.with(|clock| {
            let mut end = clock.get();
            end.drawing = false;
            clock.set(end);
            end
        });
        if self.saved_lifts.is_none() {
            crate::perf::drawn(view, frame.motion || self.art.animating(), frame.focus, !frame.clipped);
        }
    }
    pub fn animate(&self) { mark(true, true) }
    pub fn animate_art(&self) { mark(true, false) }
    pub fn wake(&self) { mark(false, false) }
}

#[cfg(test)]
mod motion_tests {
    use super::*;
    #[test]
    fn only_a_visible_destination_on_the_front_layer_counts() {
        let prior = PAINT.with(|c| c.replace(Paint {drawing: true, ..Paint::default()}));
        expect_cue();
        cue(88.0, 1508.0, 352.0, 198.0, 576.0, 1080.0);
        cue(-352.0, 650.0, 352.0, 198.0, 576.0, 1080.0);
        cue(88.0, 378.0, 352.0, 198.0, 576.0, 1080.0);
        assert!(PAINT.with(|c| c.get().clipped));
        cue(88.0, 1079.0, 352.0, 198.0, 576.0, 1080.0);
        assert!(!PAINT.with(|c| c.get().clipped));
        mark(true, true);
        foreground();
        let delivered = PAINT.with(|c| c.replace(prior));
        assert!(delivered.motion && !delivered.focus);
    }

    #[test]
    fn response_curves_land_and_reversals_keep_position() {
        let zero = Instant::now();
        for curve in [Curve::Out,Curve::Smooth] {
            assert_eq!(curve.sample(0.0),0.0);
            assert_eq!(curve.sample(1.0),1.0);
            assert!((1..=100).all(|n|curve.sample(n as f32/100.0)>=curve.sample((n-1) as f32/100.0)));
            let mut v = Move::at(0.0);
            v.target(44.0,120,zero,curve);
            let midway = zero + Duration::from_millis(45);
            let old = v.now(midway);
            v.target(-20.0,120,midway,curve);
            assert_eq!(v.now(midway),old);
            assert_eq!(v.now(midway + Duration::from_millis(120)),-20.0);
        }
    }
    #[test]
    fn response_is_a_period_and_old_moves_cannot_restart() {
        let zero = Instant::now();
        for (ms, damping) in [(220, 0.82), (280, 0.84)] {
            let at = |n| zero + Duration::from_millis(n);
            let mut knob = Move::at(0.0);
            knob.go_spring(100.0, ms, damping, zero);
            assert_eq!(knob.now(zero), 0.0);
            assert!(knob.now(at(ms / 2)) > 80.0 && knob.now(at(ms / 2)) < 100.0);
            assert!(knob.now(at(ms)) > 100.0 && knob.moving(at(ms)));
            assert_eq!(knob.now(at(2 * ms)), 100.0);
            let old = knob.now(at(ms / 3));
            knob.go_spring(0.0, ms, damping, at(ms / 3));
            assert_eq!(knob.now(at(ms / 3)), old);
            // Represent two toggles without changing another test's preference.
            knob.epoch = knob.epoch.wrapping_sub(2);
            assert!(!knob.moving(at(ms / 2)));
            assert_eq!(knob.now(at(ms / 2)), 0.0);
        }
    }
    #[test]
    fn press_and_focus_do_not_share_motion_across_cards() {
        let mut lifts=Lifts::default();
        let zero=Instant::now();
        lifts.sample((1,2),true,zero);
        let now=zero+Duration::from_millis(120);
        assert_eq!(lifts.sample((1,2),true,now),1.0);
        assert_eq!(lifts.sample((2,2),false,now),0.0);
        lifts.pressed=true;
        lifts.sample((1,2),true,now);
        assert!(lifts.sample((1,2),true,now+Duration::from_millis(120))<0.0);
    }
}

/// Luge controls on a 24-unit grid. White masks take the caller's focus colour.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Icon { Requests, Wordmark, Tmdb, Search, Mic, Arrow, Play, Restart, Bookmark, Bookmarked, Gear, More, Star, Erase, Sparkles, Grid, Collections, Heart, Shelf, Series, Film, Chevron, History, Switch, Server, Out, Sort, Filter, Check, Dusk, Settings, General, Playback, Subtitles, Servers, Appearance, Support, Leave, Ticked, Next, Eye, EyeOff, Up, Down, Undo, Ring(u8) }
impl Icon {
    /// By the name the engine's messages use.
    pub fn named(name: &str) -> Option<Icon> {
        Some(match name { "search" => Icon::Search, "requests" => Icon::Requests, "sparkles" => Icon::Sparkles, "grid" => Icon::Grid, "collections" => Icon::Collections, "heart" => Icon::Heart, "bookmark" => Icon::Shelf, "series" => Icon::Series, "film" => Icon::Film, "history" => Icon::History, "switch" => Icon::Switch, "server" => Icon::Server, "out" => Icon::Out, "sort" => Icon::Sort, "filter" => Icon::Filter, "settings" => Icon::Settings, "screens" => Icon::Playback, _ => return None })
    }
    fn svg(self) -> String {
        let outline = |d: &str| format!(r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="{d}" fill="none" stroke="#fff" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/></svg>"##);
        let fill = |d: &str| format!(r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="{d}" fill="#fff"/></svg>"##);
        match self {
            Icon::Wordmark => include_str!("../brand/wordmark.svg").into(),
            Icon::Tmdb => include_str!("../brand/tmdb.svg").into(),
            Icon::General | Icon::Settings | Icon::Gear => outline("M9 5L10 2H14L15 5L18 5L21 9L19 12L21 15L18 19L15 19L14 22H10L9 19L6 19L3 15L5 12L3 9L6 5Z M9 12A3 3 0 1 0 15 12A3 3 0 1 0 9 12Z"),
            Icon::Playback => outline("M3 4H21V17H3Z M9 21H15 M10 8V13L15 10Z"),
            Icon::Subtitles => outline("M2 5H22V19H2Z M6 11H9M13 11H18M6 15H13M17 15H18"),
            Icon::Servers | Icon::Server => outline("M3 4H21V20H3Z M3 12H21M7 8H8M7 16H8M14 8H17M14 16H17"),
            Icon::Appearance => fill("M12 2A10 10 0 1 0 12 22A10 10 0 1 0 12 2Z M12 4A8 8 0 0 1 12 20Z"),
            Icon::Support => outline("M12 2A10 10 0 1 1 12 22A10 10 0 1 1 12 2Z M12 7V8M10 12H12V17H14"),
            Icon::Leave | Icon::Out => outline("M12 8V3H4V21H12V16M9 12H22M18 8L22 12L18 16"),
            Icon::Ticked => outline("M12 2A10 10 0 1 0 12 22A10 10 0 1 0 12 2Z M7 12L11 16L17 9"),
            Icon::Next | Icon::Chevron => outline("M9 5L16 12L9 19"),
            Icon::Eye => outline("M2 12Q12 -1 22 12Q12 25 2 12Z M9 12A3 3 0 1 0 15 12A3 3 0 1 0 9 12"),
            Icon::EyeOff => outline("M3 3L21 21M6 8L2 12Q8 20 15 18M10 6Q16 4 22 12L19 15"),
            Icon::Up => outline("M5 15L12 8L19 15"),
            Icon::Down => outline("M5 9L12 16L19 9"),
            Icon::Undo => outline("M8 4L3 9L8 14M3 9H15A5 5 0 0 1 15 19H11"),
            Icon::Sparkles => fill("M10 2Q11 10 19 11Q11 12 10 21Q9 12 1 11Q9 10 10 2Z M19 13L20 17L23 18L20 19L19 23L18 19L15 18L18 17Z"),
            Icon::Requests => outline("M3 12H8L10 15H14L16 12H21V20H3Z M12 2V10M8 6L12 10L16 6"),
            Icon::Grid => outline("M3 3H10V10H3Z M14 3H21V10H14Z M3 14H10V21H3Z M14 14H21V21H14Z"),
            Icon::Collections => outline("M2 7H22V20H2Z M5 3H19M7 11H17"),
            Icon::Heart => fill("M12 22C8 18 2 14 2 9C2 3 8 1 12 6C16 1 22 3 22 9C22 14 16 18 12 22Z"),
            Icon::Shelf | Icon::Bookmarked => fill("M5 2H19V22L12 17L5 22Z"),
            Icon::Bookmark => outline("M5 3H19V21L12 16L5 21Z"),
            Icon::Series => outline("M2 5H22V18H2Z M7 21H17M17 5V18M20 9V10"),
            Icon::Film => outline("M2 4H22V20H2Z M2 8H22M2 16H22M7 4V8M12 4V8M17 4V8M7 16V20M12 16V20M17 16V20"),
            Icon::History => outline("M3 12A9 9 0 1 1 6 19M3 6V12H8M12 7V12L16 14"),
            Icon::Switch => outline("M3 7H21L17 3M21 17H3L7 21"),
            Icon::Sort => outline("M3 5H14M3 11H11M3 17H8M17 8V21M13 17L17 21L21 17"),
            Icon::Filter => outline("M2 4H22L14 13V19L10 21V13Z"),
            Icon::Check => outline("M3 12L9 18L21 6"),
            Icon::Search => outline("M17 10A7 7 0 1 1 3 10A7 7 0 1 1 17 10Z M15 15L22 22"),
            Icon::Mic => outline("M8 6A4 4 0 0 1 16 6V10A4 4 0 0 1 8 10Z M4 10A8 8 0 0 0 20 10M12 18V22M9 22H15"),
            Icon::Arrow => outline("M2 12H21L14 5M21 12L14 19"),
            Icon::Play => fill("M6 3L21 12L6 21Z"),
            Icon::Restart => outline("M4 10A9 9 0 1 1 5 17M4 4V10H10"),
            Icon::More => fill("M2 10H6V14H2Z M10 10H14V14H10Z M18 10H22V14H18Z"),
            Icon::Erase => outline("M2 12L8 4H22V20H8Z M11 9L17 15M11 15L17 9"),
            Icon::Star => fill("M12 1L15 8L23 9L17 14L19 22L12 18L5 22L7 14L1 9L9 8Z"),
            Icon::Dusk => r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 362 198"><defs><linearGradient id="shade" x2="1" y2="1"><stop stop-color="#3e4452" offset="0"/><stop stop-color="#14161d" offset=".55"/><stop stop-color="#0a0b0f" offset="1"/></linearGradient></defs><rect width="362" height="198" rx="14" fill="url(#shade)"/></svg>"##.into(),
            Icon::Ring(part) => {
                let angle = std::f32::consts::TAU * (part as f32 / 100.0).min(0.9999);
                let end = (10.0 + 8.0 * angle.sin(), 10.0 - 8.0 * angle.cos());
                format!(r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 20 20"><circle cx="10" cy="10" r="8" fill="none" stroke="#fff" stroke-opacity="0.22" stroke-width="2.6"/><path d="M10 2A8 8 0 {} 1 {:.3} {:.3}" fill="none" stroke="#2F54FF" stroke-width="2.6" stroke-linecap="round"/></svg>"##, (part > 50) as u8, end.0, end.1)
            }
        }
    }
}

/// What the pointer can be on: a part of a page, and which of it.
pub type Spot = (u8, usize);
/// The ground of what lies over a page: the pointer doesn't reach through it.
pub const WALL: Spot = (u8::MAX, 0);
type Edges = [f32; 4];
const ALL: Edges = [0.0, 0.0, 1920.0, 1080.0];
/// Every drawing says anew where its spots are, so they are always where the eye sees them.
struct Spots { list: Vec<(Edges, Spot)>, cut: Edges }
thread_local! { static SPOTS: RefCell<Spots> = const { RefCell::new(Spots { list: vec![], cut: ALL }) } }
pub fn spot(x: f32, y: f32, w: f32, h: f32, what: Spot) {
    SPOTS.with_borrow_mut(|s| {
        let c = s.cut;
        let e = [x.max(c[0]), y.max(c[1]), (x + w).min(c[2]), (y + h).min(c[3])];
        if e[0] < e[2] && e[1] < e[3] { s.list.push((e, what)) }
    })
}
/// Whatever was drawn before is out of the pointer's reach.
pub fn no_spots() { SPOTS.with_borrow_mut(|s| s.list.clear()) }
/// The last one drawn is on top.
pub fn spot_at(x: f32, y: f32) -> Option<Spot> {
    SPOTS.with_borrow(|s| s.list.iter().rev().find(|(e, _)| x >= e[0] && x < e[2] && y >= e[1] && y < e[3]).map(|s| s.1))
}
/// Nothing outside is drawn, or found by the pointer.
pub fn clip(x: f32, y: f32, w: f32, h: f32) { gfx::clip_set(x, y, w, h); SPOTS.with_borrow_mut(|s| s.cut = [x, y, x + w, y + h]) }
pub fn unclip() { gfx::clip_clear(); SPOTS.with_borrow_mut(|s| s.cut = ALL) }

// While the opening is opaque, admit cold Home work up to a short
// deadline. Always advance one more item, even if replaying the hot
// prefix used the whole budget. A skipped item keeps the cover opaque.
#[derive(Default)]
struct Preparation {
    deadline: Option<Instant>,
    through: usize,
    index: usize,
    partial: bool,
    warm: usize,
}

impl Preparation {
    fn begin(&mut self, now: Instant, preparing: bool) {
        self.deadline = preparing.then(|| now + Duration::from_millis(4));
        self.index = 0;
        self.partial = false;
    }

    fn admit(&mut self, now: Instant) -> bool {
        let Some(deadline) = self.deadline else { return true };
        self.index += 1;
        if self.partial { return false }
        if self.index > self.through && now >= deadline {
            self.through = self.index;
            self.partial = true;
            return false;
        }
        true
    }

    fn finish(&mut self) {
        self.deadline = None;
    }
}

#[cfg(test)]
#[test]
fn covered_home_eventually_completes_even_when_every_slice_is_late() {
    let now = Instant::now();
    let mut p = Preparation::default();
    for frame in 0..=4 {
        p.begin(now, true);
        let late = now + Duration::from_millis(8);
        for n in 0..4 { assert_eq!(p.admit(late), n < frame); }
        p.finish();
        assert_eq!(p.partial, frame < 4);
    }
    p.begin(now, false);
    assert!((0..20).all(|_| p.admit(now + Duration::from_secs(1))));
}

/// What a page draws with.
pub struct Ui {
    pub now: Instant,
    /// The focus is on something over the page: nothing on the page shows it.
    pub away: bool,
    /// A temporary notice occupies the bottom of the screen.
    pub notice: bool,
    pub art: Pictures,
    posters: crate::pictures::LaunchPosters,
    preparation: Preparation,
    lifts: Lifts,
    captions: Captions,
    saved_lifts: Option<Lifts>,
    pub(crate) hide_loading: bool,
    icons: HashMap<(Icon, i32, i32), u32>,
}
impl Ui {
    pub fn new() -> Ui { Self::with_art(Pictures::start()) }
    fn with_art(art: Pictures) -> Ui { Ui { now: Instant::now(), away: false, notice: false, art, posters: Default::default(), preparation: Default::default(), lifts: Lifts::default(), captions: Captions::default(), saved_lifts: None, hide_loading: false, icons: HashMap::new() } }
    #[cfg(test)]
    pub(crate) fn fixture() -> Ui { Self::with_art(Pictures::fixture()) }
    pub(crate) fn launch_frame(&mut self, home: bool) {
        self.posters.begin(home);
        self.preparation.begin(self.now, home);
    }
    pub(crate) fn launch_upload(&mut self, now: Instant) {
        self.art.pump(now, 1);
        self.posters.refresh(&self.art);
    }
    pub(crate) fn begin_launch_paint(&mut self, hide_loading: bool) {
        self.hide_loading = hide_loading;
        self.saved_lifts = Some(self.lifts.clone());
        self.art.paint_only(true);
    }
    pub(crate) fn end_launch_paint(&mut self) {
        self.art.paint_only(false);
        self.lifts = self.saved_lifts.take().unwrap();
        self.hide_loading = false;
    }
    pub(crate) fn launch_rebuild(&mut self) {
        self.preparation.through = 0;
    }
    // Warm one common resource without painting the loading page.
    pub(crate) fn warm_one(&mut self) {
        let step = self.preparation.warm;
        self.preparation.warm += 1;
        match step {
            0 => { self.icon_texture(Icon::Wordmark, 176, 60); }
            1 => { self.icon_texture(Icon::Search, 30, 30); }
            2..=10 => {
                let f = [face(22, 400), face(22, 600), face(32, 600), face(76, 900),
                    face(27, 500), face(27, 600), clock(27, 500), face(24, 500), face(22, 500)][step-2];
                wide("Ag", f);
            }
            _ => {}
        }
    }
    pub(crate) fn admit(&mut self) -> bool {
        self.preparation.deadline.is_none() || self.preparation.admit(Instant::now())
    }
    pub(crate) fn end_launch_frame(&mut self) { self.preparation.finish(); }
    pub(crate) fn partial(&self) -> bool { self.preparation.partial }
    pub(crate) fn launch_ready(&self) -> bool {
        self.posters.prioritise(&self.art);
        self.posters.ready()
    }
    fn icon_texture(&mut self, icon: Icon, w: i32, h: i32) -> u32 {
        *self.icons.entry((icon, w, h)).or_insert_with(|| svg::rasterize(&icon.svg(), w, h).map_or(0, |px| gfx::upload_rgba(0, w, h, px.as_ptr())))
    }
    pub fn icon(&mut self, icon: Icon, x: f32, y: f32, w: i32, h: i32, ink: Ink) {
        let tex = self.icon_texture(icon, w, h);
        gfx::draw_tex(tex, x.round(), y.round(), w as f32, h as f32, 0.0, ink.as_ptr());
    }
    /// Art in its box: the card's ground until the picture is there. `grown`: the box it is drawn in now.
    pub fn art(&mut self, url: &str, size: (u32, u32), grown: (f32, f32, f32, f32), r: f32, ground: Ink) {
        let _ = self.paint_art(url, size, grown, r, ground);
    }
    fn paint_art(&mut self, url: &str, size: (u32, u32), grown: (f32, f32, f32, f32), r: f32, ground: Ink) -> Option<Picture> {
        let (x, y, w, h) = grown;
        let got = self.art.get(url, size.0, size.1, Fit::Cover, self.now);
        if !self.art.painting_only() { self.posters.observe(&self.art, url, size, grown, got); }
        if got.is_none_or(|p| p.shown < 1.0) { fill(x, y, w, h, r, ground) }
        if let Some(p) = got { picture(p, x, y, w, h, r, p.shown) }
        got
    }
}

/// How a card with the focus stands out: how far it grows on each side.
pub type Grow = (f32, f32);

#[derive(Default)]
struct Captions {
    language: Option<crate::localize::Language>,
    lines: HashMap<u64, CaptionLine>,
    order: VecDeque<u64>,
}

struct CaptionLine {
    text: Box<str>,
    spec: (u32, i32),
    fitted: CString,
}

impl Captions {
    fn language(&mut self, language: crate::localize::Language) {
        if self.language != Some(language) {
            self.language = Some(language);
            self.lines.clear();
            self.order.clear();
        }
    }

    fn line(&mut self, s: &str, width: f32, font: i32, fit: impl FnOnce() -> CString) -> &CStr {
        let spec = (width.to_bits(), font);
        let mut hash = DefaultHasher::new();
        (s, spec).hash(&mut hash);
        let key = hash.finish();
        match self.lines.get(&key) {
            Some(line) if line.spec == spec && line.text.as_ref() == s => {}
            occupied => {
                if occupied.is_none() {
                    if self.order.len() == 512 {
                        self.lines.remove(&self.order.pop_front().unwrap());
                    }
                    self.order.push_back(key);
                }
                self.lines.insert(key, CaptionLine { text: s.into(), spec, fitted: fit() });
            }
        }
        &self.lines[&key].fitted
    }

    fn paint(&mut self, s: &str, x: f32, y: f32, width: f32, font: i32, ink: Ink) {
        if s.is_empty() { return }
        let fit = || c(&cut(s, width, font));
        if s.len() > 1024 {
            put_line(&fit(), x, y, font, ink);
        } else {
            put_line(self.line(s, width, font, fit), x, y, font, ink);
        }
    }
}

#[test]
fn caption_fitting_reuses_work_until_an_input_changes() {
    use crate::localize::Language;
    let mut captions = Captions::default();
    let mut fits = 0;
    let mut check = |cache: &mut Captions, s: &str, width, font| {
        cache.line(s, width, font, || {
            fits += 1;
            c(s)
        });
        fits
    };
    let regular = face(22, 400);
    let semibold = face(22, 600);
    captions.language(Language::resolve_for_test("en"));
    for _ in 0..60 {
        assert_eq!(check(&mut captions, "A long card title", 176.0, semibold), 1);
    }
    assert_eq!(check(&mut captions, "A different card title", 176.0, semibold), 2);
    assert_eq!(check(&mut captions, "A long card title", 240.0, semibold), 3);
    assert_eq!(check(&mut captions, "A long card title", 176.0, regular), 4);
    captions.language(Language::resolve_for_test("fr"));
    assert_eq!(check(&mut captions, "A long card title", 176.0, semibold), 5);
}

// A title stays on its own card even on focus. Longer Home names use the hero.
fn caption(cache: &mut Captions, card: &crate::view::Card, x: f32, y: f32, w: f32, on: bool, portrait: bool) {
    let font = face(22, 600);
    cache.paint(&card.title, x, y + 21.0, w, font, white(if on || card.meta.is_empty() { 1.0 } else { 0.78 }));
    if !portrait && !card.meta.is_empty() {
        let meta = face(22, 400);
        cache.paint(&card.meta, x, y + 50.0, w, meta, white(0.7));
    }
}

/// A card's art, badges, single-line title and optional metadata.
pub fn card(ui: &mut Ui, slot: Spot, card: &crate::view::Card, x: f32, top: f32, size: (f32, f32), grow: Grow, on: bool) {
    // Keep a portrait and its initial at the same size as focus moves.
    let portrait = card.open.0 == "grid" && card.open.1.starts_with("person:");
    let lift = if portrait { 0.0 } else { ui.lifts.sample(slot, on, ui.now) };
    let ((w, h), (gx, gy)) = (size, ((grow.0 * lift).round(), (grow.1 * lift).round()));
    let (ax, ay, aw, ah) = (x - gx, top - gy, w + 2.0 * gx, h + if w > h { (1.8 * gy).round() } else { 2.0 * gy });
    if on { fill(ax - 3.0, ay - 3.0, aw + 6.0, ah + 6.0, 16.0, white(0.92)) }
    let art = ui.paint_art(card.image.as_deref().unwrap_or(""), (w as u32, h as u32), (ax, ay, aw, ah), 13.0, rgb(26, 29, 39));
    if on && !ui.away && !ui.art.painting_only() {
        if ui.art.return_card.is_none() { ui.art.return_card = art.map(|p| p.tex); }
        if let Some(url) = card.logo.as_deref().filter(|url| !url.is_empty()) {
            let height = match card.open.0.as_str() {
                "film" if !card.episode => Some(156),
                "series" => Some(120),
                _ => None,
            };
            if height.is_some_and(|h| ui.art.offer_card_logo(url, h, ui.now)) { ui.wake() }
        }
    }
    if portrait {
        let photo = card.image.as_deref().unwrap_or("");
        if photo.is_empty() || ui.art.failed(photo, w as u32, h as u32, Fit::Cover) {
            let initial = card.title.chars().next().unwrap_or('?').to_uppercase().to_string();
            centred(&initial, x + w / 2.0, top + (h / 2.0).floor() - 24.0, face(40, 600), GREY);
        }
    } else {
        // Lift the artwork only. Reflowing text with each animated pixel
        // changes line breaks, sizes and even which labels fit on that frame.
        badges::draw(ui, card.media_badge.as_ref(), x.round(), top.round(), w, h, card.watched);
        if !card.watched { over(card.progress, false, ax, ay, aw, ah); }
    }
    caption(&mut ui.captions, card, x, top + h, w, on, portrait);
}

mod badges;

/// What lies on a card's art: the line of what is seen, or the mark that all is.
pub fn over(progress: f32, watched: bool, x: f32, y: f32, w: f32, h: f32) {
    if progress > 0.0 && !watched {
        // Cut to the art's round corners: the line lies on its lowest 5 px.
        gfx::rclip_set(Some(gfx::RClip { x0: x, y0: y, x1: x + w, y1: y + h, radius: 13.0 }));
        fill(x, y + h - 5.0, w, 5.0, 0.0, white(0.34));
        fill(x, y + h - 5.0, w * progress.min(1.0), 5.0, 0.0, TEXT);
        gfx::rclip_set(None);
    }
    if watched {
        fill(x + w - 30.0, y + 8.0, 22.0, 22.0, 11.0, white(1.0));
        centred("✓", x + w - 19.0, y + 6.0, face(22, 900), [0.0, 0.0, 0.0, 1.0]);
    }
}

/// A facts line from `x`; gives where it ended. `dot`: room on each side of a dot.
pub struct Facts { pub plain: Ink, pub score: Ink, pub dot: Ink, pub mark: Ink, pub before: f32, pub after: f32, pub logo: (i32, i32), pub logo_gap: f32, pub dot_face: i32 }
pub fn facts(ui: &mut Ui, how: &Facts, parts: &[crate::view::Part], mut x: f32, y: f32, end: f32) -> f32 {
    for (n, p) in parts.iter().enumerate() {
        if n > 0 {
            x += how.before;
            x += put("·", x, y, how.dot_face, how.dot) + how.after;
        }
        let rated = p.tmdb || p.mark.is_some();
        if p.tmdb {
            ui.icon(Icon::Tmdb, x, y + (29.0 - how.logo.1 as f32) / 2.0, how.logo.0, how.logo.1, white(1.0));
            x += how.logo.0 as f32 + how.logo_gap;
        } else if let Some(mark) = &p.mark {
            x += put(mark, x, y, face(24, 600), how.mark) + 8.0;
        }
        let words = cut(&p.text, end - x, if rated { clock(24, 500) } else { face(24, 500) });
        x += put(&words, x, y, if rated { clock(24, 500) } else { face(24, 500) }, if rated { how.score } else { how.plain });
    }
    x
}
