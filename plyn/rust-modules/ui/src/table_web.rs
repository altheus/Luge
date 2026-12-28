//! **A table in Spool's look**: the rows of the web player's menus ([`crate::menu::Host::Web`]), each measure read
//! off the web's own style sheet and rounded to a whole pixel. Layout, focus and hits stay [`TableView`]'s; this file
//! says how tall a row is and paints it. Nothing springs: the web moves its focus and its scroll at once, so a
//! still menu asks for no frame.

use super::*;
use crate::theme::spool;
use plx_gfx::text::css_cap_drop;
use plx_machine::machine::Measure;

/// The card's line and the padding inside it: above the first row, and beside every row.
pub(super) const PAD: f32 = 26.0;
pub(super) const SIDE: f32 = 22.0;
/// Where a row's words start, from the card's edge.
const TEXT_X: f32 = 42.0;
const ROW: f32 = 68.0;
const ROW_TWO: f32 = 88.0;
const ROW_RADIUS: f32 = 12.0;
/// An eyebrow and the air under it, and the air over one that follows a row.
pub(super) const EYEBROW: f32 = 40.0;
pub(super) const EYEBROW_OVER: f32 = 24.0;
const EYEBROW_LINE: f32 = 28.0;
const EYEBROW_TRACKING: f32 = 3.0;
const NAME_LINE: f32 = 40.0;
const VALUE_LINE: f32 = 36.0;
const VALUE_MAX: f32 = 336.0;
const SECOND_LINE: f32 = 32.0;
/// Between a row's tick, its name and its value.
const GAP: f32 = 16.0;
const TICK: f32 = 38.0;
const TICK_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M5 12.6l4.6 4.6L19.2 7.4" fill="none" stroke="#fff" stroke-width="2.6" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
const NOTE_LINE: f32 = 31.0;
const NOTE_AIR: f32 = 16.0;
/// How far a scroll keeps the focused row from the card's top and foot.
const KEEP_OVER: f32 = 48.0;

pub(super) fn row_h(row: &Row) -> f32 {
    if row.is_note() {
        f32::from(row.note_lines.get()) * NOTE_LINE + 2.0 * NOTE_AIR
    } else if row.sep {
        0.0
    } else if row.detail.is_empty() {
        ROW
    } else {
        ROW_TWO
    }
}

pub(super) fn note_w(frame_w: f32) -> f32 {
    (frame_w - 2.0 * TEXT_X).max(0.0)
}

fn words(p: Painter, s: &str, x: f32, top: f32, line: f32, sz: i32, ink: [f32; 4], tracking: f32) {
    let Ok(s) = CString::new(s) else { return };
    let y = top + css_cap_drop(sz, line, 0.0) - plx_gfx::text::text_cap_band(sz, 0).1;
    p.text_tracked(s.as_ptr(), x, y, sz, ink, 0, 0, tracking);
}

fn cut(s: &str, w: f32, sz: i32, measure: &dyn Measure) -> String {
    plx_gfx::text::elide_by(s, w, false, |t| measure.width_str(t, sz, false))
}

impl TableView {
    /// Wear the web player's rows, for good.
    pub(crate) fn wear_web(&mut self) {
        self.web = true;
    }

    /// The scroll that shows the focused row with the air the web keeps round it.
    pub(super) fn web_scroll(&self, frame_h: f32) -> f32 {
        let seen = (frame_h - 2.0 * PAD).max(0.0);
        let (top, h) = (self.row_top(self.sel), self.row_height(self.sel));
        self.scroll.pos.min(top - KEEP_OVER).max(top + h - seen).clamp(0.0, (self.content_h() - seen).max(0.0))
    }

    pub(super) fn draw_web(&self, p: Painter, frame: Rect, measure: &dyn Measure) {
        self.fit_notes(frame.w, measure);
        let _clip = crate::screen::ClipScope::open_in(p, frame);
        let (left, right) = (frame.x + TEXT_X, frame.x + frame.w - TEXT_X);
        let eyebrow = |y: f32, s: &str| {
            words(p, &s.to_uppercase(), left, y, EYEBROW_LINE, spool::EYEBROW, theme::with_a(spool::INK, 0.6), EYEBROW_TRACKING);
        };
        self.walk(|cy, gi, si| {
            let y = frame.y + PAD + cy - self.scroll.pos;
            if y > frame.y + frame.h {
                return;
            }
            match gi {
                WALK_DIVIDER => {}
                WALK_TITLE => eyebrow(y, self.title.as_deref().unwrap_or_default()),
                _ if gi < 0 => eyebrow(y, &self.sections[si].header),
                _ => {
                    let row = self.rows_at(gi);
                    let r = Rect::new(frame.x + SIDE, y, frame.w - 2.0 * SIDE, row_h(row));
                    if r.y + r.h < frame.y {
                    } else if row.is_note() {
                        crate::text_view::TextView::new(&row.label, spool::ROW_VALUE, theme::with_a(spool::INK, 0.6))
                            .with_measure(measure)
                            .leading(NOTE_LINE)
                            .draw(p, Rect::new(left, y + NOTE_AIR, note_w(frame.w), r.h - 2.0 * NOTE_AIR));
                    } else if !row.sep {
                        self.draw_web_row(p, r, row, self.list_focused && gi == self.sel, (left, right), measure);
                    }
                }
            }
        });
    }

    fn draw_web_row(&self, p: Painter, r: Rect, row: &Row, focused: bool, (left, right): (f32, f32), measure: &dyn Measure) {
        let p = if row.disabled || row.dim { p.alpha(0.35) } else { p };
        let (ink, quiet) = if focused {
            p.shadow(r, ROW_RADIUS, 24.0, 0.0, theme::with_a(spool::LIFT, 0.28));
            let ring = Rect::new(r.x - 2.0, r.y - 2.0, r.w + 4.0, r.h + 4.0);
            let edge = theme::with_a(spool::LIFT, 0.88);
            p.rect(ring, ROW_RADIUS + 2.0, edge, edge, 0.0);
            p.rect(r, ROW_RADIUS, spool::INK, spool::INK, 0.0);
            (spool::INK_ON_FOCUS, theme::with_a(spool::INK_ON_FOCUS, 0.62))
        } else {
            if row.checked {
                let lit = theme::with_a(spool::LIFT, 0.075);
                p.rect(r, ROW_RADIUS, lit, lit, 0.0);
            }
            (spool::LIFT, theme::with_a(spool::INK, 0.66))
        };
        let mut x = left;
        if row.pick {
            if row.checked {
                crate::icons::draw_svg(p, crate::icons::Svg::new(TICK_SVG), Rect::new(x, r.y + (r.h - TICK) * 0.5, TICK, TICK), ink);
            }
            x += TICK + GAP;
        }
        let mut end = right;
        // a badge is a word here, after the value
        let value: Vec<&str> = row.readout().into_iter().chain(row.badges.iter().map(Badge::text)).collect();
        if !value.is_empty() {
            let value = cut(&value.join(" \u{b7} "), VALUE_MAX, spool::CARD, measure);
            let at = right - measure.width_str(&value, spool::CARD, false).round();
            words(p, &value, at, r.y + (r.h - VALUE_LINE) * 0.5, VALUE_LINE, spool::CARD, quiet, 0.0);
            end = at - GAP;
        }
        let name = cut(&row.label, end - x, spool::MENU_ROW, measure);
        if row.detail.is_empty() {
            words(p, &name, x, r.y + (r.h - NAME_LINE) * 0.5, NAME_LINE, spool::MENU_ROW, ink, 0.0);
        } else {
            words(p, &name, x, r.y + 8.0, NAME_LINE, spool::MENU_ROW, ink, 0.0);
            words(p, &cut(&row.detail, end - x, spool::ROW_VALUE, measure), x, r.y + 48.0, SECOND_LINE, spool::ROW_VALUE, quiet, 0.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture::FixtureMeasure;

    fn table() -> TableView {
        let mut t = TableView::new();
        t.wear_web();
        let row = |s: &str| Row::new(s);
        let mut tracks = Section::new("Subtitles");
        tracks.rows = vec![row("Off"), row("English").detail("SDH"), row("French")];
        let mut timing = Section::new("Timing");
        timing.rows = vec![row("Timing").value("0.0 s")];
        t.set_sections(vec![tracks, timing], 0, false);
        t
    }

    /// The web card's own arithmetic: 26 of air, an eyebrow of 40, rows of 68 and 88, 24 more over a later eyebrow.
    #[test]
    fn the_rows_stand_where_the_web_player_puts_them() {
        let t = table();
        assert_eq!(t.rest_tops(), [40.0, 108.0, 196.0, 328.0]);
        assert_eq!(t.measured_height(), 52.0 + 328.0 + 68.0);
        let frame = Rect::new(1184.0, 100.0, 640.0, t.measured_height());
        let second = t.row_frame(frame, 1).unwrap();
        assert_eq!((second.x, second.y, second.w, second.h), (1206.0, 234.0, 596.0, 88.0));
        assert_eq!(t.hit_row(frame, 1300.0, 240.0), Some(1));
    }

    /// A card shorter than its rows scrolls at once, and rests at once.
    #[test]
    fn a_short_card_scrolls_without_a_glide() {
        let mut t = table();
        t.sel = 3;
        t.update(0.016, 300.0);
        assert_eq!(t.scroll_pos(), 396.0 - 248.0);
        t.sel = 0;
        t.update(0.016, 300.0);
        assert_eq!(t.scroll_pos(), 0.0);
        assert!(table().blank_like().web, "a pushed page keeps the look");
    }

    #[test]
    fn a_long_note_takes_the_lines_it_needs() {
        let mut t = table();
        let mut s = Section::new("");
        s.rows = vec![Row::note("word ".repeat(60)), Row::new("Row")];
        t.set_sections(vec![s], 1, false);
        t.fit_notes(640.0, &FixtureMeasure);
        assert!(t.row_top(1) > NOTE_LINE + 2.0 * NOTE_AIR);
        assert_eq!(t.row_top(1).fract(), 0.0);
    }
}
