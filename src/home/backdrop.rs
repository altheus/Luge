//! Home textures already contain the opaque shade. Keep the base opaque and
//! composite the incoming image over it, including on an interrupted swap.
use crate::draw::{picture, reduced, Move, Ui};
use crate::perf;
use crate::pictures::Fit;
use std::time::{Duration, Instant};

pub(super) const W: u32 = 1228;
pub(super) const H: u32 = 626;
pub(super) const REST: Duration = Duration::from_millis(150);
const CAP: Duration = Duration::from_millis(320);
const SWAP: Duration = Duration::from_millis(180);
const WASH: Duration = Duration::from_millis(700);

fn smooth(elapsed: Duration, length: Duration) -> f32 {
    let t = (elapsed.as_secs_f32() / length.as_secs_f32()).min(1.0);
    t * t * (3.0 - 2.0 * t)
}

// Measure the actual overlap, even when the first eligible frame was late.
// The band is a single uninterrupted Move since the latest focus event.
pub(super) fn eligibility(since: Instant, now: Instant, moving: impl Fn(Instant) -> bool) -> Option<Duration> {
    let elapsed = now.saturating_duration_since(since);
    if elapsed < REST || (elapsed < CAP && moving(now)) { return None }
    if !moving(since + REST) { return Some(Duration::ZERO) }
    let (mut lo, mut hi) = (REST.as_millis() as u64, CAP.as_millis() as u64);
    while hi - lo > 1 {
        let mid = (lo + hi) / 2;
        if moving(since + Duration::from_millis(mid)) { lo = mid } else { hi = mid }
    }
    Some(Duration::from_millis(hi) - REST)
}

struct Layer {
    url: String,
    alpha: f32,
}

struct Request {
    id: u64,
    since: Instant,
    requested: bool,
    coalesce: bool,
    cached_at_start: Option<bool>,
    visible: bool,
}

#[derive(Default)]
pub(super) struct Backdrop {
    url: String,
    request: Option<Request>,
    layers: Vec<Layer>,
    fade: Option<Instant>,
    compact: Option<(Instant, f32)>,
    ambient: Ambient,
}

impl Drop for Backdrop {
    fn drop(&mut self) { self.cancel() }
}

impl Backdrop {
    pub(super) fn wanted(&self) -> &str { &self.url }

    fn cancel(&mut self) {
        if let Some(old) = self.request.take() { perf::hero_cancel(old.id) }
    }

    pub(super) fn focus(&mut self, url: String, since: Instant, coalesce: bool) {
        self.cancel();
        self.url = url;
        // Freeze at the last drawn blend. Never promote a zero-opacity layer
        // or a result which arrived after its focus was lost.
        self.fade = None;
        self.layers.retain(|l| l.alpha > 0.0);
        self.compact = None;
        // There is no request to time when the new card has no art.
        if self.url.is_empty() { return }
        if self.layers.len() == 1 && self.layers[0].url == self.url { return }
        self.request = Some(Request {
            id: perf::hero_start(since), since, requested: false, coalesce, cached_at_start: None, visible: false,
        });
        if self.layers.len() == 3 {
            self.compact = Some((since, self.layers[1].alpha));
        }
    }

    fn clear(&mut self) {
        self.cancel();
        self.restore();
    }

    pub(super) fn restore(&mut self) {
        self.layers.clear();
        self.fade = None;
        self.compact = None;
        self.ambient = Ambient::default();
    }

    // Only on a second interruption, resolve the less visible of the two
    // bottom layers during dwell. This leaves room for the next image without
    // a discontinuity, an unbounded texture stack or a framebuffer copy.
    fn compact(&mut self, now: Instant) {
        let Some((start, alpha)) = self.compact else { return };
        let elapsed = now.saturating_duration_since(start);
        if elapsed >= REST {
            self.layers.remove(if alpha >= 0.5 { 0 } else { 1 });
            self.layers[0].alpha = 1.0;
            self.compact = None;
        } else {
            self.layers[1].alpha = alpha + (alpha.round() - alpha) * smooth(elapsed, REST);
        }
    }

    fn ready(&mut self, now: Instant, still: bool, colour: [f32; 3]) {
        let insert = still || self.layers.is_empty();
        if insert { self.layers.clear(); self.compact = None; }
        self.fade = (!insert).then_some(now);
        self.layers.push(Layer { url: self.url.clone(), alpha: if insert { 1.0 } else { 0.0 } });
        self.ambient.go(colour, now, insert);
    }

    fn advance(&mut self, now: Instant, still: bool) {
        let Some(start) = self.fade else { return };
        let elapsed = now.saturating_duration_since(start);
        if still || elapsed >= SWAP {
            self.layers.drain(..self.layers.len() - 1);
            self.layers[0].alpha = 1.0;
            self.fade = None;
        } else {
            self.layers.last_mut().unwrap().alpha = smooth(elapsed, SWAP);
        }
    }

    pub(super) fn moving(&self, now: Instant) -> bool {
        !reduced() && (self.fade.is_some_and(|s| now.saturating_duration_since(s) < SWAP)
            || self.compact.is_some_and(|(s, _)| now.saturating_duration_since(s) < REST)
            || self.ambient.moving(now))
    }

    pub(super) fn request(&mut self, art: &mut crate::pictures::Pictures, now: Instant, band: &Move) -> Option<crate::pictures::Picture> {
        if self.url.is_empty() || art.failed(&self.url, W, H, Fit::Home) { return None }
        if self.request.is_none() && art.there(&self.url, W, H, Fit::Home).is_none() {
            self.layers.retain(|l| l.url != self.url);
            self.request = Some(Request { id: perf::hero_start(now), since: now,
                requested: false, coalesce: false, cached_at_start: None, visible: false });
        }
        let Some(req) = &mut self.request else { return art.get(&self.url, W, H, Fit::Home, now) };
        let resident = art.there(&self.url, W, H, Fit::Home).is_some();
        if !req.requested {
            let at_rest = if self.layers.is_empty() || (!req.coalesce && !band.moving(now)) {
                Some(Duration::ZERO)
            } else {
                eligibility(req.since, now, |at| band.moving(at))
            };
            let cached = *req.cached_at_start.get_or_insert(resident);
            if let Some(extra) = at_rest {
                perf::hero_request(req.id, now, cached, extra);
                req.requested = true;
            }
        }
        if req.requested || !req.coalesce || band.moving(req.since) || resident {
            art.get(&self.url, W, H, Fit::Home, now)
        } else {
            None
        }
    }

    pub(super) fn update(&mut self, art: &mut crate::pictures::Pictures, now: Instant,
        still: bool, show: bool, ready: bool, failed: bool,
    ) {
        // Keep a frozen blend while the next title is waiting. Resolve the
        // bottom of a three-layer blend before adding a fourth layer.
        if show {
            if still {
                if let Some((start, _)) = self.compact { self.compact(start + REST); }
            } else {
                self.compact(now);
            }
        }
        if self.fade.is_some() && art.there(&self.url, W, H, Fit::Home).is_none() {
            self.layers.pop();
            self.fade = None;
        }
        if show {
            if self.url.is_empty() || failed {
                self.clear();
            } else if ready && self.fade.is_none() && self.layers.last().is_none_or(|last| last.url != self.url || last.alpha < 1.0)
                && self.layers.len() < 3 {
                let colour = art.ambient(&self.url, W, H).unwrap_or_default();
                self.ready(now, still, colour);
            }
        }
        self.advance(now, still);
    }

    #[cfg(test)]
    pub(super) fn opacity(&self, url: &str) -> f32 {
        self.layers.iter().rev().find(|layer| layer.url == url).map_or(0.0, |layer| layer.alpha)
    }

    pub(super) fn draw(&mut self, ui: &mut Ui) {
        let (now, still) = (ui.now, reduced());
        let mut drawn = false;
        let mut target_drawn = false;
        for layer in &self.layers {
            // A hidden page may have lost textures. Never queue superseded
            // art again or draw a translucent image over an empty base.
            if (layer.url != self.url || self.request.as_ref().is_some_and(|r| !r.requested))
                && ui.art.there(&layer.url, W, H, Fit::Home).is_none() { continue }
            if let Some(p) = ui.art.get(&layer.url, W, H, Fit::Home, now) {
                let alpha = if drawn { layer.alpha } else { 1.0 };
                if alpha <= 0.0 { continue }
                picture(p, 692.0, 0.0, W as f32, H as f32, 0.0, alpha);
                drawn = true;
                if layer.url == self.url {
                    target_drawn = true;
                    if let Some(req) = self.request.as_mut().filter(|r| r.requested) {
                        if !req.visible {
                            perf::hero_visible(req.id);
                            req.visible = true;
                        }
                    }
                }
            }
        }
        if target_drawn && self.fade.is_none() && self.request.as_ref().is_some_and(|r| r.visible) {
            perf::hero_done(self.request.take().unwrap().id);
        }
        self.ambient.draw(now, still);
        if self.moving(now) { ui.animate_art() }
    }
}

// Keep the palette behind the title between swaps. Only the exposed
// left corner needs paint, since the hero texture is already opaque.
#[derive(Default)]
struct Ambient {
    from: [f32; 3],
    to: [f32; 3],
    strength: f32,
    start: Option<Instant>,
}

impl Ambient {
    fn moving(&self, now: Instant) -> bool {
        self.start.is_some_and(|s| now.saturating_duration_since(s) < WASH)
    }

    fn sample(&self, now: Instant) -> ([f32; 3], f32) {
        let opacity = if self.to == [0.0; 3] { 0.0 } else { 0.32 };
        let Some(start) = self.start else { return (self.to, opacity) };
        let t = smooth(now.saturating_duration_since(start), WASH);
        let colour = std::array::from_fn(|i| self.from[i] + (self.to[i] - self.from[i]) * t);
        (colour, self.strength + (opacity - self.strength) * t)
    }

    fn go(&mut self, colour: [f32; 3], now: Instant, instant: bool) {
        (self.from, self.strength) = self.sample(now);
        self.to = colour;
        self.start = (!instant && self.from != colour).then_some(now);
    }

    fn finish(&mut self, now: Instant, still: bool) {
        if still || !self.moving(now) { self.start = None; }
    }

    fn draw(&mut self, now: Instant, still: bool) {
        self.finish(now, still);
        let ([r, g, b], alpha) = self.sample(now);
        if alpha <= 0.0 { return }
        let tint = [r, g, b, alpha];
        let clear = [r, g, b, 0.0];
        plx_gfx::gfx::draw_grad4(0.0, 0.0, 1920.0 - W as f32, H as f32,
            tint.as_ptr(), clear.as_ptr(), clear.as_ptr(), clear.as_ptr());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration { Duration::from_millis(n) }

    #[test]
    fn only_actual_vertical_overlap_counts_even_on_late_frames() {
        let start = Instant::now();
        let check = |frame, end| eligibility(start, start + ms(frame), |t| t < start + ms(end));
        assert_eq!(check(149, 0), None);
        assert_eq!(check(150, 0), Some(ms(0)));
        assert_eq!(check(169, 170), None);
        assert_eq!(check(170, 170), Some(ms(20)));
        assert_eq!(check(450, 170), Some(ms(20)));
        assert_eq!(check(319, 800), None);
        assert_eq!(check(320, 800), Some(ms(170)));
    }

    fn initial(now: Instant) -> Backdrop {
        let mut b = Backdrop::default();
        b.focus("a".into(), now, false);
        b.ready(now, false, [0.0; 3]);
        assert_eq!(b.layers[0].alpha, 1.0);
        assert!(b.fade.is_none());
        b
    }

    #[test]
    fn coalesce_only_rapid_focus_changes_and_keep_the_final_deadline() {
        let now = Instant::now();
        let mut b = initial(now);
        for (t, expected) in [(200,false),(290,true),(370,true),(512,true),(662,false)] {
            b.focus(t.to_string(), now + ms(t), expected);
            let next = b.request.as_ref().unwrap();
            assert_eq!(next.coalesce,expected);
            assert_eq!(next.since,now + ms(t));
            assert_eq!(eligibility(next.since,now + ms(t+150), |_| false),Some(Duration::ZERO));
            assert_eq!(b.layers.len(),1);
            assert_eq!(b.layers[0].url,"a");
        }
    }

    #[test]
    fn loading_and_supersession_leave_the_base_opaque_until_actual_readiness() {
        let now = Instant::now();
        let mut b = initial(now);
        b.focus("late".into(), now, false);
        b.focus("c".into(), now + ms(200), false);
        let ready = now + ms(900);
        b.advance(ready, false);
        assert_eq!(b.layers.len(), 1);
        assert_eq!(b.layers[0].url, "a");
        b.ready(ready, false, [1.0; 3]);
        assert_eq!(b.layers[1].alpha, 0.0);
        b.advance(ready + ms(45), false);
        assert_eq!(b.layers[0].alpha, 1.0);
        assert!((b.layers[1].alpha - 0.15625).abs() < 0.0001);
        b.advance(ready + ms(180), false);
        assert_eq!(b.layers.len(), 1);
        assert_eq!(b.layers[0].url, "c");
        assert_eq!(b.layers[0].alpha, 1.0);
        assert!(b.ambient.moving(ready + ms(699)));
        assert!(!b.ambient.moving(ready + ms(700)));
    }

    #[test]
    fn reversals_preserve_the_rendered_blend_and_bound_the_stack() {
        let mut t = Instant::now();
        let mut b = initial(t);
        for n in 0..100 {
            let before: Vec<_> = b.layers.iter().map(|l| l.alpha).collect();
            b.focus(if n % 2 == 0 { "b".into() } else { "a".into() }, t, false);
            b.compact(t);
            assert_eq!(before, b.layers.iter().map(|l| l.alpha).collect::<Vec<_>>());
            t += REST;
            b.compact(t);
            b.ready(t, false, [0.5; 3]);
            assert!(b.layers.len() <= 3);
            t += ms(90);
            b.advance(t, false);
            assert_eq!(b.layers[0].alpha, 1.0);
            assert!((b.layers.last().unwrap().alpha - 0.5).abs() < 0.0001);
        }
    }

    #[test]
    fn missing_failed_and_reduced_art_leave_no_residual_motion() {
        let now = Instant::now();
        let mut b = initial(now);
        b.focus("b".into(), now, false);
        b.ready(now, false, [1.0; 3]);
        b.advance(now + ms(40), true);
        b.ambient.finish(now + ms(40), true);
        assert_eq!(b.layers.len(), 1);
        assert_eq!(b.layers[0].url, "b");
        assert!(!b.moving(now + ms(40)));
        b.focus("c".into(), now, false);
        b.ready(now, true, [0.0; 3]);
        assert!(b.fade.is_none() && b.ambient.start.is_none());
        b.focus("failed".into(), now, false);
        b.clear();
        assert!(b.request.is_none() && b.layers.is_empty());
        b.focus("d".into(), now, false);
        b.ready(now, false, [0.5; 3]);
        b.focus(String::new(), now, false);
        assert!(!b.layers.is_empty());
        b.clear();
        assert!(b.request.is_none() && b.layers.is_empty());
    }

    #[test]
    fn ambient_is_visible_on_first_art_and_remains_after_the_swap() {
        let now = Instant::now();
        let mut wash = Ambient::default();
        wash.go([0.3; 3], now, true);
        let first = wash.sample(now);
        assert!(first.1 > 0.0 && !wash.moving(now));
        wash.go([0.7; 3], now, false);
        assert_eq!(wash.sample(now), first);
        let end = wash.sample(now + WASH);
        assert!(end.1 > 0.0 && !wash.moving(now + WASH));
        assert_eq!(end, wash.sample(now + ms(1200)));
    }

    #[test]
    fn ambient_retargets_from_current_colour_and_opacity() {
        let now = Instant::now();
        let mut wash = Ambient::default();
        wash.go([1.0; 3], now, false);
        let half = now + ms(350);
        let before = wash.sample(half);
        assert_eq!(before.0, [0.5; 3]);
        assert!(before.1 > 0.0);
        wash.go([0.0; 3], half, false);
        assert_eq!(wash.sample(half), before);
        assert_eq!(wash.sample(half + ms(700)), ([0.0; 3], 0.0));
    }
}
