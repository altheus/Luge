//! Upcoming episode snapshot. The host owns the visit and all playback authority.
use plx_appkit::player_hud::command::ShelfKind;
use plx_machine::machine::{Edge, FocusKey};
use plx_media::route::RouteStartAttempt;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Visit {
    pub visit: u64,
    pub request: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pick {
    pub id: Visit,
    pub revision: u64,
    pub key: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Row {
    pub pick: Pick,
    pub main: String,
    pub sub: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Phase {
    Returning { label: Arc<str>, refused: bool },
    Opening,
    Ready { rows: Arc<[Row]>, focused: Pick },
    Preparing,
    Committing,
    Empty,
    Refused,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub id: Visit,
    pub attempt: RouteStartAttempt,
    /// Retry validates the original offer even when empty Episodes led to On Deck.
    pub offered: ShelfKind,
    pub displayed: ShelfKind,
    pub opener: FocusKey<u32>,
    pub phase: Phase,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    ReturnTitle { attempt: RouteStartAttempt, key: u64, opener: FocusKey<u32> },
    Open { attempt: RouteStartAttempt, offered: ShelfKind, opener: FocusKey<u32> },
    Focus { from: Pick, to: Pick },
    Select(Pick),
    Pointer(Pick),
    Retry(Visit),
    Cancel(Visit),
}

impl Snapshot {
    pub fn offer(&self) -> (RouteStartAttempt, ShelfKind) {
        (self.attempt, self.offered)
    }

    fn status<'a>(&self, words: &'a Words) -> &'a str {
        match self.phase {
            Phase::Returning { refused: true, .. } => &words.on_deck_failed,
            Phase::Empty => &words.empty,
            Phase::Refused if self.displayed == ShelfKind::OnDeck => &words.on_deck_failed,
            Phase::Refused => &words.refused,
            _ => &words.loading,
        }
    }

    pub fn contains(&self, pick: Pick) -> bool {
        pick.id == self.id && matches!(&self.phase, Phase::Ready { rows, .. }
            if rows.iter().any(|row| row.pick == pick))
    }

    /// The pointer carries the pick captured by the displayed row, never its position.
    pub fn pointer(&self, displayed: Pick) -> Option<Input> {
        self.contains(displayed).then_some(Input::Pointer(displayed))
    }

    pub fn press(&self, key: plx_ui::consts::Key, edge: Edge) -> Option<Input> {
        use plx_ui::consts::Key;
        if edge != Edge::Down { return None }
        match (key, &self.phase) {
            (Key::Ok, Phase::Returning { refused: true, .. }) | (Key::Back, _) => Some(Input::Cancel(self.id)),
            (Key::Ok, Phase::Ready { focused, .. }) if self.contains(*focused) => Some(Input::Select(*focused)),
            (Key::Left { alt: false } | Key::Right { alt: false }, Phase::Ready { rows, focused }) => {
                let at = rows.iter().position(|row| row.pick == *focused)?;
                let next = if matches!(key, Key::Left { .. }) { at.checked_sub(1)? } else { at + 1 };
                Some(Input::Focus { from: *focused, to: rows.get(next)?.pick })
            }
            (Key::Ok, Phase::Empty | Phase::Refused) => Some(Input::Retry(self.id)),
            _ => None,
        }
    }
}

use plx_appkit::player_hud::web_words::Words;
use plx_machine::machine::Measure;
use plx_ui::{Painter, Rect, text_view::TextView, theme::spool};

pub(super) const PANEL: Rect = Rect { x: 56.0, y: 734.0, w: 1808.0, h: 288.0 };
const PAGE: usize = 4;
const RETRY: Rect = Rect { x: 104.0, y: 905.0, w: 800.0, h: 66.0 };
const CLOSE: Rect = Rect { x: 1760.0, y: 752.0, w: 80.0, h: 68.0 };
const PREV: Rect = Rect { x: 80.0, y: 838.0, w: 66.0, h: 158.0 };
const NEXT: Rect = Rect { x: 1774.0, ..PREV };

fn card(slot: usize) -> Rect {
    Rect::new(162.0 + slot as f32 * 404.0, 838.0, 388.0, 158.0)
}

fn page(rows: &[Row], focused: Pick) -> Option<usize> {
    Some(rows.iter().position(|row| row.pick == focused)? / PAGE * PAGE)
}

impl Snapshot {
    /// A page stays still under the pointer. The two end caps move a page without selecting.
    pub(super) fn point(&self, x: f32, y: f32, click: bool) -> Option<Input> {
        let hit = |r: Rect| x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h;
        if click && hit(CLOSE) { return Some(Input::Cancel(self.id)) }
        let Phase::Ready { rows, focused } = &self.phase else {
            return (click && hit(RETRY) && matches!(self.phase, Phase::Empty | Phase::Refused))
                .then_some(Input::Retry(self.id))
        };
        let start = page(rows, *focused)?;
        let at = if click && hit(PREV) { start.checked_sub(1)? }
            else if click && hit(NEXT) { start + PAGE }
            else { start + (0..PAGE).find(|&slot| hit(card(slot)))? };
        let to = rows.get(at)?.pick;
        if click && hit(card(at % PAGE)) { return self.pointer(to) }
        (to != *focused).then_some(Input::Focus { from: *focused, to })
    }

    pub(super) fn draw(&self, p: Painter, m: &dyn Measure, words: &Words) {
        let fill = |r, color| p.rect(r, 22.0, color, color, 0.0);
        fill(PANEL, spool::MENU_GROUND);
        let label = |s: &str, x, y, w, size, ink, lines| {
            TextView::new(s, size, ink).with_measure(m).leading(36.0).max_lines(lines)
                .draw(p, Rect::new(x, y, w, 0.0));
        };
        let glyph = |r: Rect, s: &str| {
            let w = m.width_str(s, spool::NOW, false);
            label(s, r.x + (r.w - w) * 0.5, r.y + (r.h - 30.0) * 0.5, w.ceil() + 1.0, spool::NOW, spool::INK, 1);
        };
        let heading = match &self.phase {
            Phase::Returning { label, .. } => label.as_ref(),
            _ => words.shelf(self.displayed),
        };
        label(heading, 104.0, 775.0, 1360.0, spool::NOW, spool::INK, 1);
        glyph(CLOSE, "×");
        if let Phase::Ready { rows, focused } = &self.phase {
            let Some(start) = page(rows, *focused) else { return };
            if start > 0 { glyph(PREV, "‹") }
            if start + PAGE < rows.len() { glyph(NEXT, "›") }
            let at = rows.iter().position(|row| row.pick == *focused).unwrap_or(start);
            label(&format!("{} / {}", at + 1, rows.len()), 1620.0, 779.0, 136.0, spool::CLOCK, spool::INK, 1);
            for (slot, row) in rows[start..].iter().take(PAGE).enumerate() {
                let r = card(slot);
                let selected = row.pick == *focused;
                let ink = if selected { spool::INK_ON_FOCUS } else { spool::INK };
                fill(r, if selected { spool::INK } else { spool::CARD_GROUND });
                let (main, sub) = if row.main.is_empty() { (&row.sub, &row.main) } else { (&row.main, &row.sub) };
                label(main, r.x + 24.0, r.y + 26.0, r.w - 48.0, spool::NAME, ink, 2);
                label(sub, r.x + 24.0, r.y + 108.0, r.w - 48.0, spool::ROW_VALUE, plx_ui::theme::with_a(ink, 0.78), 1);
            }
        } else {
            let message = self.status(words);
            label(message, 104.0, 848.0, 1680.0, spool::CARD, spool::INK, 1);
            if matches!(self.phase, Phase::Empty | Phase::Refused) {
                fill(RETRY, spool::INK);
                label(&words.retry, RETRY.x + 24.0, RETRY.y + 23.0, RETRY.w - 48.0, spool::BUTTON, spool::INK_ON_FOCUS, 1);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inputs::ScreenInputs;
    use plx_machine::machine::EntryId;
    use plx_ui::consts::Key;

    #[test]
    fn returning_never_opens_or_retries_the_catalogue() {
        let id = Visit { visit: 3, request: 1 };
        for refused in [false, true] {
            let view = Snapshot {
                id, attempt: RouteStartAttempt::fixture(), offered: ShelfKind::Episodes, displayed: ShelfKind::Episodes,
                opener: FocusKey { entry: EntryId(1), elem: 2 },
                phase: Phase::Returning { label: "Return to A".into(), refused },
            };
            assert_eq!(view.press(Key::Back, Edge::Down), Some(Input::Cancel(id)));
            assert_eq!(view.press(Key::Ok, Edge::Down), refused.then_some(Input::Cancel(id)));
            assert_eq!(view.press(Key::Ok, Edge::Repeat), None);
            assert_eq!(view.point(750.0, 914.0, true), None);
            assert_eq!(view.point(1800.0, 780.0, true), Some(Input::Cancel(id)));
            if refused { assert_eq!(view.status(&Words::default()), "Something went wrong"); }
        }
    }

    #[test]
    fn only_a_fresh_press_uses_the_published_choice() {
        let id = Visit { visit: 2, request: 1 };
        let pick = Pick { id, revision: 3, key: 4 };
        let mut view = Snapshot {
            offered: ShelfKind::Episodes, displayed: ShelfKind::Episodes,
            id, attempt: RouteStartAttempt::fixture(),
            opener: FocusKey { entry: EntryId(1), elem: 2 },
            phase: Phase::Ready { rows: Arc::from([Row { pick, main: "Series".into(), sub: "التالي".into() }]), focused: pick },
        };
        let mut inputs = ScreenInputs::default();
        let before = inputs.clone();
        inputs.player_shelf = Some(view.clone());
        assert!(!inputs.same_facts(&before));
        assert!(inputs.same_facts(&inputs.clone()));
        assert_eq!(view.press(Key::Ok, Edge::Down), Some(Input::Select(pick)));
        for phase in [Phase::Opening, Phase::Preparing, Phase::Committing, Phase::Empty, Phase::Refused] {
            let retry = matches!(phase, Phase::Empty | Phase::Refused);
            view.phase = phase;
            assert_eq!(view.press(Key::Ok, Edge::Down), retry.then_some(Input::Retry(id)));
            assert_eq!(view.press(Key::Back, Edge::Down), Some(Input::Cancel(id)));
            for edge in [Edge::Repeat, Edge::Up] {
                assert_eq!(view.press(Key::Ok, edge), None);
                assert_eq!(view.press(Key::Back, edge), None);
            }
        }
    }

    #[test]
    fn upcoming_focus_and_pointer_use_displayed_keys_in_order() {
        let id = Visit { visit: 8, request: 2 };
        let pick = |key| Pick { id, revision: 6, key };
        let rows: Arc<[Row]> = [99, 2, 700].map(|key| Row {
            pick: pick(key), main: "Same".into(), sub: String::new(),
        }).into();
        let mut view = Snapshot {
            offered: ShelfKind::Episodes, displayed: ShelfKind::Episodes,
            id, attempt: RouteStartAttempt::fixture(), opener: FocusKey { entry: EntryId(1), elem: 2 },
            phase: Phase::Ready { rows: rows.clone(), focused: pick(99) },
        };
        let left = Key::Left { alt: false };
        let right = Key::Right { alt: false };
        assert_eq!(view.press(left, Edge::Down), None);
        assert_eq!(view.press(right, Edge::Repeat), None);
        assert_eq!(view.press(right, Edge::Down), Some(Input::Focus { from: pick(99), to: pick(2) }));
        assert_eq!(view.pointer(pick(700)), Some(Input::Pointer(pick(700))));
        for stale in [pick(1), Pick { revision: 7, ..pick(99) },
            Pick { id: Visit { request: 1, ..id }, ..pick(99) },
            Pick { id: Visit { visit: 7, ..id }, ..pick(99) }] {
            assert_eq!(view.pointer(stale), None);
        }
        view.phase = Phase::Ready { rows, focused: pick(700) };
        assert_eq!(view.press(right, Edge::Down), None);
        assert_eq!(view.press(left, Edge::Down), Some(Input::Focus { from: pick(700), to: pick(2) }));
        assert_eq!(view.press(Key::Ok, Edge::Down), Some(Input::Select(pick(700))));
    }

    #[test]
    fn picker_pointer_uses_the_visible_page_and_never_activates_a_gap() {
        let id = Visit { visit: 2, request: 1 };
        let pick = |key| Pick { id, revision: 3, key };
        let rows: Arc<[Row]> = (1..=10).map(|key| Row {
            pick: pick(key), main: "الميناء".repeat(12), sub: "S1:E10".into(),
        }).collect();
        let mut view = Snapshot {
            offered: ShelfKind::Episodes, displayed: ShelfKind::Episodes,
            id, attempt: RouteStartAttempt::fixture(), opener: FocusKey { entry: EntryId(1), elem: 2 },
            phase: Phase::Ready { rows: rows.clone(), focused: pick(1) },
        };
        assert_eq!(view.point(110.0, 900.0, true), None);
        assert_eq!(view.point(550.0, 900.0, true), None);
        assert_eq!(view.point(750.0, 900.0, false), Some(Input::Focus { from: pick(1), to: pick(2) }));
        assert_eq!(view.point(1800.0, 900.0, true), Some(Input::Focus { from: pick(1), to: pick(5) }));
        view.phase = Phase::Ready { rows, focused: pick(9) };
        assert_eq!(view.point(110.0, 900.0, true), Some(Input::Focus { from: pick(9), to: pick(8) }));
        assert_eq!(view.point(750.0, 900.0, true), Some(Input::Pointer(pick(10))));
        assert_eq!(view.point(1100.0, 900.0, true), None);
        assert_eq!(view.point(1800.0, 900.0, true), None);
        for phase in [Phase::Empty, Phase::Refused, Phase::Opening, Phase::Preparing, Phase::Committing] {
            let retry = matches!(phase, Phase::Empty | Phase::Refused);
            view.phase = phase;
            assert_eq!(view.point(750.0, 930.0, true), retry.then_some(Input::Retry(id)));
            assert_eq!(view.point(1800.0, 790.0, true), Some(Input::Cancel(id)));
        }
    }

    #[test]
    fn fallback_refusal_names_the_displayed_list_but_retries_the_original_offer() {
        let words = Words::default();
        let id = Visit { visit: 7, request: 1 };
        let attempt = RouteStartAttempt::fixture();
        let mut view = Snapshot {
            id, attempt, offered: ShelfKind::Episodes, displayed: ShelfKind::Episodes,
            opener: FocusKey { entry: EntryId(1), elem: 2 }, phase: Phase::Refused,
        };
        assert_eq!(view.status(&words), words.refused);
        view.displayed = ShelfKind::OnDeck;
        assert_eq!(words.shelf(view.displayed), "On Deck");
        assert_eq!(view.status(&words), words.on_deck_failed);
        assert_eq!(view.offer(), (attempt, ShelfKind::Episodes));
        assert_eq!(view.press(Key::Ok, Edge::Down), Some(Input::Retry(id)));
        assert_eq!(view.point(300.0, 940.0, true), Some(Input::Retry(id)));
        view.offered = ShelfKind::OnDeck;
        assert_eq!(view.offer(), (attempt, ShelfKind::OnDeck));
        assert_eq!(view.press(Key::Back, Edge::Down), Some(Input::Cancel(id)));
    }

    #[test]
    fn on_deck_preserves_twelve_keys_across_three_pages() {
        let id = Visit { visit: 7, request: 1 };
        let rows: Arc<[Row]> = [41,7,30,901,16,96,55,12,100,340,19,4].map(|key| Row {
            pick: Pick { id, revision: 3, key }, main: "الرحلة الأخيرة".into(), sub: "S1 E2".into(),
        }).into();
        let mut view = Snapshot {
            id, attempt: RouteStartAttempt::fixture(), offered: ShelfKind::OnDeck, displayed: ShelfKind::OnDeck,
            opener: FocusKey { entry: EntryId(1), elem: 2 },
            phase: Phase::Ready { focused: rows[0].pick, rows: rows.clone() },
        };
        for (i, row) in rows.iter().enumerate() {
            let r = card(i % PAGE);
            assert_eq!(view.point(r.x + 1.0, r.y + 1.0, true), Some(Input::Pointer(row.pick)));
            assert_eq!(view.press(Key::Ok, Edge::Down), Some(Input::Select(row.pick)));
            assert_eq!(view.press(Key::Ok, Edge::Repeat), None);
            let next = view.press(Key::Right { alt: false }, Edge::Down);
            assert_eq!(next, rows.get(i + 1).map(|other| Input::Focus { from: row.pick, to: other.pick }));
            if let Some(Input::Focus { to, .. }) = next {
                view.phase = Phase::Ready { rows: rows.clone(), focused: to };
            }
        }
        assert_eq!(view.point(NEXT.x + 1.0, NEXT.y + 1.0, true), None);
        assert_eq!(view.point(PREV.x + 1.0, PREV.y + 1.0, true),
            Some(Input::Focus { from: rows[11].pick, to: rows[7].pick }));
    }
}
