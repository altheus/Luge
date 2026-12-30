//! **Spool's skip pill**, as the web player has it (`.skip-pill`): Skip Intro, Credits or Recap at the right edge, over
//! the picture alone or over the controls. It takes the focus when it comes and counts ten seconds of the film; then
//! it is back without a time whenever the controls are up, until its part is over. The buttons keep their row.
//!
//! The page (`screens::player`) owns the one there is and moves the focus; the time and the drawing are here.
use super::web_look::{at, text};
use crate::skip_pill::Prompt;
use plx_machine::machine::Measure;
use plx_ui::screen::ClipScope;
use plx_ui::{theme, theme::spool, Painter, Rect};

/// How long an offer has its time (`SKIP_PROMPT_SECONDS`).
const TIME_US: u32 = 10_000_000;
const RIGHT: f32 = 1856.0;
const H: f32 = 119.0;
/// The foot of the pill, alone and over the controls.
const FOOT: (f32, f32) = (968.0, 680.0);
/// From the pill's side to its words.
const PAD: f32 = 68.0;
const LINE: (f32, f32) = (40.0, 39.0);
const EDGE: f32 = 4.0;
const RADIUS: f32 = 56.0;
/// Where the row's one stop is while the pill has the focus: the widest of the three. A click asks [`Pill::rect`].
pub const STOP: Rect = Rect { x: 1520.0, y: 561.0, w: 336.0, h: H };

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pill {
    pub prompt: Prompt,
    left_us: u32,
    /// It has the focus.
    pub held: bool,
    /// The controls are not up: it stands alone, lower.
    pub alone: bool,
    /// It was pressed, and goes with its part.
    pub taken: bool,
}

/// Only the inert backing can outlive a dismissed offer.
pub(super) fn backing(p: Painter, r: Rect) {
    let ground = theme::scrim_black(0.65);
    p.rect(r, RADIUS, ground, ground, 0.0);
}

impl Pill {
    pub fn new(prompt: Prompt, held: bool, alone: bool) -> Pill {
        Pill { prompt, left_us: TIME_US, held, alone, taken: false }
    }

    pub fn is_for(&self, prompt: Prompt) -> bool {
        (self.prompt.marker.kind, self.prompt.marker.start_ms) == (prompt.marker.kind, prompt.marker.start_ms)
    }

    /// The film is in its part.
    pub fn covers(&self, at_ns: i64) -> bool {
        (self.prompt.marker.start_ms..self.prompt.marker.end_ms).contains(&(at_ns / 1_000_000))
    }

    pub fn timed(&self) -> bool {
        self.left_us > 0
    }

    /// `dt_us` more of the film; true when that was the last of its time.
    pub fn tick(&mut self, dt_us: u32) -> bool {
        let timed = self.timed();
        self.left_us = self.left_us.saturating_sub(dt_us);
        timed && !self.timed()
    }

    pub fn rect(&self, measure: &dyn Measure) -> Rect {
        let w = measure.width_str(self.prompt.label(), spool::MENU_ROW, false).round() + 2.0 * PAD;
        Rect::new(RIGHT - w, if self.alone { FOOT.0 } else { FOOT.1 } - H, w, H)
    }

    fn filled(&self, w: f32) -> f32 {
        (w * (1.0 - self.left_us as f32 / TIME_US as f32)).round()
    }

    /// What is seen of it: another value owes a frame. The time counts by the pixel, so that is some 34 a second.
    pub fn fingerprint(&self) -> u64 {
        (self.filled(STOP.w) as u64) << 3 | u64::from(self.timed()) << 2 | u64::from(self.held) << 1 | u64::from(self.alone)
    }

    pub fn draw(&self, p: Painter, measure: &dyn Measure) {
        self.draw_focus(p, self.rect(measure), if self.held { 1.0 } else { 0.0 });
    }

    /// The pointer and remote continue to use rect() and STOP at their fixed endpoints.
    pub(super) fn paint_rect(&self, measure: &dyn Measure, lift: f32) -> Rect {
        let y = (FOOT.0 + (FOOT.1 - FOOT.0) * lift).round() - H;
        Rect { y, ..self.rect(measure) }
    }

    pub(super) fn draw_focus(&self, p: Painter, r: Rect, focus: f32) {
        backing(p, r);
        if self.timed() {
            let inside = Rect::new(r.x + EDGE, r.y + EDGE, r.w - 2.0 * EDGE, r.h - 2.0 * EDGE);
            let w = self.filled(inside.w);
            if w > 0.0 {
                let _so_far = ClipScope::open_in(p, Rect { w, ..inside });
                let ink = at(spool::LIFT, 0.14 + 0.26 * focus);
                p.rect(inside, RADIUS - EDGE, ink, ink, 0.0);
            }
        }
        p.rring(r, RADIUS, EDGE, at(spool::LIFT, 0.25 + 0.75 * focus));
        text(p, self.prompt.label(), r.x + PAD, (r.y + LINE.0, LINE.1), spool::MENU_ROW, at(spool::LIFT, 0.55 + 0.45 * focus), 0.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use plx_data::metadata::{Marker, MarkerKind};

    fn pill(kind: MarkerKind) -> Pill {
        Pill::new(crate::skip_pill::prompt_for(Marker { kind, start_ms: 60_000, end_ms: 90_000, final_seg: false }), true, true)
    }

    #[test]
    fn its_time_runs_out_once() {
        let mut p = pill(MarkerKind::Intro);
        assert!(p.timed() && !p.tick(9_999_999));
        assert!(p.tick(16_000));
        assert!(!p.timed() && !p.tick(16_000));
    }

    #[test]
    fn it_covers_its_part_and_not_the_end_of_it() {
        let p = pill(MarkerKind::Recap);
        assert!(p.covers(60_000_000_000) && p.covers(89_999_000_000));
        assert!(!p.covers(59_999_000_000) && !p.covers(90_000_000_000));
    }

    #[test]
    fn the_fill_grows_by_whole_pixels_over_its_width() {
        let mut p = pill(MarkerKind::Intro);
        assert_eq!(p.filled(272.0), 0.0);
        p.tick(5_000_000);
        assert_eq!(p.filled(272.0), 136.0);
        p.tick(5_000_000);
        assert_eq!(p.filled(272.0), 272.0);
    }

    #[test]
    fn every_label_fits_its_stop() {
        use plx_base::fontcov::advances::ShippedMeasure;
        let _serial = plx_base::testlock::serial();
        let _en = plx_os::i18n::language_on_this_thread_for_test(plx_os::i18n::Preference::En);
        for kind in [MarkerKind::Intro, MarkerKind::Credits, MarkerKind::Recap] {
            let w = ShippedMeasure.width_str(pill(kind).prompt.label(), plx_gfx::text::fit::px(spool::MENU_ROW), true);
            assert!(w + 2.0 * PAD <= STOP.w, "{kind:?}: {w}");
        }
    }
}
