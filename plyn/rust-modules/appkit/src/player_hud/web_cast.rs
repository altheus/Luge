//! **The cast under Info in Spool's look**, as the web player has it: round photos in a row the shared
//! [`Shelf`](plx_ui::cards::Shelf) slides, its focused card in the middle, with a name and a role under each. The cards
//! follow Info's text in the same focus group. OK does nothing on one, and Back closes Info.
use std::marker::PhantomData;
use std::sync::Arc;

use plx_machine::machine::{Host, Measure};
use plx_media::spool::Person;
use plx_ui::cards::{CardSource, RowStyle, SectionFrame, Tile, TileLabel};
use plx_ui::geom::IndexElem;
use plx_ui::label::HAlign;
use plx_ui::screen::{ClipScope, DrawFrame};
use plx_ui::text_view::TextView;
use plx_ui::theme::{self, spool};
use plx_ui::widgets::{resolve_tex_wh_on, Art};
use plx_ui::{Crop, Painter, Rect};

use super::geometry::section_elem;
use super::motion::HudMotion;
use super::state::ELEM_SECTION_BASE;
use super::web_look::{at, text, text_top, Look, WEB_K_SCROLL};

/// A card's cell: the photo stands in its middle, the first at the page's margin.
const CARD: Rect = Rect { x: 58.0, y: 816.0, w: 200.0, h: PHOTO };
const PHOTO: f32 = 124.0;
const GAP: f32 = 16.0;
/// What the row keeps free at its far end.
const END: f32 = 96.0;
/// The web player centres words with half a tab after them, which keeps them on whole pixels.
const CENTRED: f32 = -0.5;
const RING: f32 = 4.0;
const HEADING: (f32, f32) = (780.0, 24.0);
const NAME: (f32, f32) = (952.0, 28.0);
const NAME_LINES: usize = 2;
const ROLE_GAP: f32 = 2.0;
const ROLE_LINE: f32 = 26.0;
/// The row's place on the screen, the ring and the words with it.
pub const ROW: Rect = Rect { x: 0.0, y: 808.0, w: 1920.0, h: 232.0 };

pub fn style() -> RowStyle {
    RowStyle { w: CARD.w, h: CARD.h, gap: GAP, margin_x: CARD.x, radius: PHOTO * 0.5, focus_scale: 1.0, k_scroll: WEB_K_SCROLL, ..RowStyle::HOME }
        .with_label_drop(0.0)
        .with_centred_focus(END)
}

pub const fn frame() -> SectionFrame {
    SectionFrame::new(CARD.y, ROW)
}

/// The cast as the Shelf's cards.
pub struct People<E> {
    people: Arc<Vec<Person>>,
    /// the server the photos live on
    sid: u16,
    elem: PhantomData<fn() -> E>,
}

/// What the order's answer says of the cast, `None` until it is there and where there is none.
pub fn people<E>(look: &Look, ps: &plx_media::route::PlaybackSession) -> Option<People<E>> {
    let people = look.said().cast.as_ref().filter(|people| !people.is_empty())?.clone();
    Some(People { people, sid: plx_media::route::item_sid(plx_media::route::cur_sid(ps)).raw(), elem: PhantomData })
}

/// Card `i`'s element: Info's text is the group's first.
pub fn person_elem(i: usize) -> u32 {
    section_elem(1 + i as u32)
}

/// The card `elem` names, whether or not the cast has it.
pub fn person_of(elem: u32) -> Option<usize> {
    elem.checked_sub(ELEM_SECTION_BASE + 1).map(|i| i as usize)
}

impl<H: Host> CardSource<H> for People<H::Elem>
where
    H::Elem: IndexElem,
{
    fn len(&self) -> usize {
        self.people.len()
    }
    fn elem(&self, i: usize) -> H::Elem {
        H::Elem::of_index(person_elem(i))
    }
    fn index_of(&self, e: &H::Elem) -> Option<usize> {
        e.index().and_then(person_of).filter(|&i| i < self.people.len())
    }
    fn art(&self, i: usize) -> Art<'_> {
        Art::Thumb { sid: self.sid, key: &self.people[i].photo, res: (PHOTO as i32, PHOTO as i32) }
    }
    fn label(&self, _i: usize) -> TileLabel {
        TileLabel::default()
    }
    fn a11y_title(&self, i: usize) -> Option<std::borrow::Cow<'_, str>> {
        Some(self.people[i].name.as_str().into())
    }
    fn holdable(&self, _i: usize) -> bool {
        false
    }
    fn draws_itself(&self) -> bool {
        true
    }
    fn overlay(&self, p: Painter, i: usize, tile: &Tile, measure: &dyn Measure) {
        // a press does nothing here, so the card does not dip under it
        let card = tile.rect.scaled(1.0 / tile.scale);
        draw_person(p, card, &self.people[i], self.sid, tile.focused, measure);
    }
    fn compose(&self, p: Painter, i: usize, tile: &Tile, measure: &dyn Measure, _: Option<&TileLabel>, _: impl FnMut(Painter, &TileLabel)) {
        CardSource::<H>::overlay(self, p, i, tile, measure);
    }
}

fn draw_person(p: Painter, card: Rect, person: &Person, sid: u16, focused: bool, measure: &dyn Measure) {
    let photo = Rect::new(card.x + (card.w - PHOTO) * 0.5, card.y, PHOTO, PHOTO);
    if focused {
        let ring = Rect::new(photo.x - RING, photo.y - RING, PHOTO + 2.0 * RING, PHOTO + 2.0 * RING);
        p.rring(ring, ring.w * 0.5, RING, spool::INK);
    }
    let (tex, w, h) = if person.photo.is_empty() { (0, 0.0, 0.0) } else { resolve_tex_wh_on(sid, &person.photo, PHOTO as i32, PHOTO as i32, 0) };
    if tex == 0 {
        let ground = at(spool::LIFT, 0.08);
        p.rect(photo, PHOTO * 0.5, ground, ground, 0.0);
    } else {
        // cut by the clip, as a chapter's picture is
        let _round = ClipScope::open_rounded_in(p, photo, PHOTO * 0.5);
        p.tex_uv(tex, photo.cover_uv(w, h, Crop::Centre), photo, 0.0, theme::TINT_WHITE);
    }
    if person.photo.is_empty() {
        let initial: String = person.name.chars().take(1).flat_map(char::to_uppercase).collect();
        let x = photo.x + ((PHOTO - measure.width_str(&initial, spool::INITIAL, false)) * 0.5).round();
        text(p, &initial, x, (photo.y, PHOTO), spool::INITIAL, spool::PERSON, 0.0);
    }
    let down = card.y - CARD.y;
    let line = NAME.0 + down;
    let name = TextView::new(&person.name, spool::EYEBROW, spool::PERSON).with_measure(measure)
        .leading(NAME.1).max_lines(NAME_LINES).h(HAlign::Center).on_whole_pixels();
    name.draw(p, Rect::new(card.x + CENTRED, text_top((line, NAME.1), spool::EYEBROW), card.w, 0.0));
    if !person.role.is_empty() {
        let (role, w) = measure.fit_line_measured(&person.role, card.w - 2.0, spool::ROLE, false);
        let role = role.to_string_lossy();
        let top = line + name.line_count(card.w) as f32 * NAME.1 + ROLE_GAP;
        // a line cut short starts at the card's edge
        let x = if role == person.role { (card.x + CENTRED + (card.w - w) * 0.5).floor() } else { card.x };
        text(p, &role, x, (top, ROLE_LINE), spool::ROLE, at(spool::INK, if focused { 0.86 } else { 0.6 }), 0.0);
    }
}

/// The heading and the row, `moved` from where they rest. Nothing without a cast: its place under Info stays empty.
pub(super) fn draw<H: Host>(f: &super::render::Frame<'_>, df: &DrawFrame<'_, '_, H>, row: &mut HudMotion, q: Painter, look: &Look, moved: f32)
where
    H::Elem: IndexElem,
{
    let Some(src) = people::<H::Elem>(look, f.ps) else { return };
    text(q, "CAST", 96.0, HEADING, spool::EYEBROW, at(spool::INK, 0.6), super::web_look::EYEBROW_TRACKING);
    // a Shelf stands at the screen y it is given, whatever its painter carries
    let at = SectionFrame::new(CARD.y + moved, ROW);
    let held = row.held_person();
    let shelf = row.cast(f.entry);
    match held {
        Some(card) => shelf.paint_held(df, q, &src, at, Some(card)),
        None => shelf.paint(df, q, &src, at),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The web player's own numbers, from its 12-card row: the first photo at 96, the sixth card at 841, the last at
    /// its end 96 from the screen's.
    #[test]
    fn the_row_rests_where_the_web_players_does() {
        let sty = style();
        let x = |i: usize| CARD.x + i as f32 * (CARD.w + GAP) - sty.rest_scroll(0.0, i, 12);
        assert_eq!([x(0), x(5), x(11)], [58.0, 841.0, 1920.0 - END - CARD.w]);
    }
}
