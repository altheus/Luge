//! Home, a library's Recommended and For You: the hero of the card that has the focus, and the rows. Places are the web app's (`web/home*.json`).
use crate::draw::*;
use crate::pictures::Fit;
use crate::pages::{Did, Screen};
use crate::view::{Data, Rails, Row};
use std::time::{Duration, Instant};

const LEFT: f32 = 88.0;
const RIGHT: f32 = 1832.0;
/// Where the heading of the row with the focus stands.
const BAND: f32 = 596.0;
const HEAD: f32 = 84.0;
const BELOW: f32 = 132.0;
/// Focus rests this long before the backdrop changes, as in the web app; a logo waits less.
const SETTLE: Duration = Duration::from_millis(450);
const LOGO: Duration = Duration::from_millis(200);

pub struct Page {
    pub data: Rails,
    row: usize,
    cols: Vec<usize>,
    slides: Vec<Move>,
    band: Move,
    /// Since when this card has the focus.
    since: Instant,
    /// The backdrop on the screen, and how much of it.
    back: (String, Move),
    first: bool,
    /// The pointer chose the card: nothing moves under it.
    pointed: bool,
}

/// Size of a card, its step, how much it grows.
fn shape(wide: bool) -> (f32, f32, f32, (f32, f32)) { if wide { (352.0, 198.0, 392.0, (8.0, 5.0)) } else { (176.0, 264.0, 216.0, (6.0, 9.0)) } }
fn count(row: &Row) -> usize { row.cards.len() + row.explore.is_some() as usize }
/// How far a row is moved so that card `n` stands in the middle, as far as its ends allow.
fn slide(row: &Row, n: usize) -> f32 {
    let (w, _, step, _) = shape(row.wide);
    let most = (count(row) as f32 * step - (step - w) - (RIGHT - LEFT)).max(0.0);
    (n as f32 * step + w / 2.0 - (RIGHT - LEFT) / 2.0).clamp(0.0, most)
}
impl Page {
    pub fn new(data: Rails, now: Instant) -> Page {
        let rows = data.rows.len();
        Page { data, row: 0, cols: vec![0; rows], slides: vec![Move::at(0.0); rows], band: Move::at(0.0), since: now, back: (String::new(), Move::at(0.0)), first: true, pointed: false }
    }
    /// The same place in newer rows, where it still is.
    fn take(&mut self, data: Rails, now: Instant) {
        let title = self.data.rows.get(self.row).map(|r| r.title.clone());
        let mut next = Page::new(data, self.since);
        next.pointed = self.pointed && next.data.rows.len() == self.data.rows.len();
        next.row = title.and_then(|t| next.data.rows.iter().position(|r| r.title == t)).unwrap_or(self.row.min(next.data.rows.len().saturating_sub(1)));
        for (n, row) in next.data.rows.iter().enumerate() {
            let Some(old) = self.data.rows.iter().position(|r| r.title == row.title) else { continue };
            let (was, col) = (&self.data.rows[old].cards, self.cols[old]);
            // From a card to a card, not to "Explore all" when the last one goes.
            next.cols[n] = col.min(if col < was.len() { row.cards.len() } else { count(row) }.saturating_sub(1));
            // A remote follows the same title when its neighbours change.
            // A pointer stays at the same place on the screen.
            if !next.pointed {
                if let Some(card) = was.get(col).filter(|c| !c.id.is_empty()) {
                    let same = |other: &crate::view::Card| other.id == card.id && other.open == card.open;
                    if !row.cards.get(col).is_some_and(same) {
                        if let Some(at) = row.cards.iter().position(same) { next.cols[n] = at }
                    }
                }
            }
            next.slides[n] = if next.pointed && self.slides[old].to <= slide(row, count(row)) { self.slides[old] } else { Move::at(slide(row, next.cols[n])) };
        }
        next.band = if next.pointed { self.band } else { Move::at(next.top(next.row)) };
        next.back = std::mem::replace(&mut self.back, (String::new(), Move::at(0.0)));
        next.first = false;
        next.since = now;
        *self = next;
    }
    fn top(&self, row: usize) -> f32 { self.data.rows[..row.min(self.data.rows.len())].iter().map(|r| HEAD + shape(r.wide).1 + BELOW).sum() }

    fn backdrop(&mut self, ui: &mut Ui) {
        let now = ui.now;
        let wanted = self.focused().and_then(|h| h.backdrop.clone()).unwrap_or_default();
        let size = (1228, 626);
        if self.back.0 != wanted {
            if !self.first { self.back.1.go(0.0, 140, now) }
            let rested = self.first || now - self.since >= SETTLE;
            if rested && (ui.art.get(&wanted, size.0, size.1, Fit::Home, now).is_some() || wanted.is_empty()) && !self.back.1.moving(now) {
                self.back = (wanted, Move::at(0.0));
                self.back.1.go(1.0, if self.first { 160 } else { 900 }, now);
                self.first = false;
            }
        } else if self.back.1.to == 0.0 && now - self.since >= SETTLE {
            self.back.1.go(1.0, 900, now);
        }
        let a = self.back.1.now(now);
        if a > 0.0 {
            if let Some(p) = ui.art.get(&self.back.0, size.0, size.1, Fit::Home, now) { picture(p, 692.0, 0.0, p.w, p.h, 0.0, a) }
        }
    }

    fn focused(&self) -> Option<&crate::view::Hero> {
        let row = self.data.rows.get(self.row)?;
        // The card before "Explore all" keeps the hero.
        row.cards.get(self.cols[self.row].min(row.cards.len().saturating_sub(1)))?.hero.as_ref()
    }

    fn hero(&mut self, ui: &mut Ui) {
        let Some(hero) = self.focused().cloned() else { return };
        let soft: Ink = faint(rgb(237, 237, 237), 0.75);
        let title = wrap(&hero.title, 880.0, face(76, 900), 2);
        let about = wrap(&hero.overview, 780.0, face(27, 400), 2);
        let logo = hero.logo.as_deref().unwrap_or("");
        let named = logo.is_empty() || ui.art.failed(logo, 880, 162, Fit::Whole);
        let head = if named { title.len() as f32 * 85.12 + 6.08 } else { 162.0 };
        let y = 260.0f32.min(520.0 - head - 12.0 - 30.0 - 12.0 - about.len() as f32 * 36.0);
        if named {
            for (n, line) in title.iter().enumerate() { put(line, LEFT, (y - 4.0 + n as f32 * 85.12).floor(), face(76, 900), TEXT); }
        } else if ui.now - self.since >= LOGO {
            if let Some(p) = ui.art.get(logo, 880, 162, Fit::Whole, ui.now) { picture(p, LEFT, y + 162.0 - p.h, p.w, p.h, 0.0, p.shown) }
        }
        let y = (y + head + 12.0).round();
        let mut x = LEFT;
        if !hero.chip.is_empty() {
            let w = wide(&hero.chip, face(22, 500)).round() + 12.0;
            outline(x, y, w, 30.0, 3.0, 1.0, white(0.42), white(0.0));
            put(&hero.chip, x + 6.0, y + 2.0, face(22, 500), white(0.82));
            x += w + 10.0;
        }
        let how = Facts { plain: soft, score: soft, dot: white(0.44), mark: soft, before: 10.0, after: 10.0, logo: (129, 17), logo_gap: 10.0, dot_face: face(24, 500) };
        let left = hero.left.as_ref().map_or(0.0, |l| 8.0 + 28.0 + 8.0 + wide(&l.text, face(24, 600)) + 27.0);
        x = facts(ui, &how, &hero.parts, x, y + 1.0, LEFT + 880.0 - left);
        if let Some(l) = &hero.left {
            if !hero.parts.is_empty() { x += 10.0 + put("·", x + 10.0, y + 1.0, how.dot_face, how.dot) + 10.0 + 8.0 }
            ui.icon(Icon::Ring((l.part * 100.0).round() as u8), x, y, 28, 28, white(1.0));
            put(&l.text, x + 36.0, y + 1.0, face(24, 600), white(1.0));
        }
        for (n, line) in about.iter().enumerate() { put(line, LEFT, y + 43.0 + n as f32 * 36.0, face(27, 400), soft); }
    }

    fn rows(&mut self, ui: &mut Ui) {
        let now = ui.now;
        clip(0.0, 576.0, 1920.0, 504.0);
        let mut y = BAND - self.band.px(now);
        for (r, row) in self.data.rows.iter().enumerate() {
            let (w, h, step, grow) = shape(row.wide);
            let (top, next) = (y + HEAD, y + HEAD + h + BELOW);
            if next > 560.0 && y < 1080.0 {
                put(&row.title, LEFT, y - 1.0, face(32, 600), TEXT);
                let from = LEFT - self.slides[r].px(now);
                for n in 0..count(row) {
                    let x = from + n as f32 * step;
                    // One card more on each side is asked for, so it is there when it slides in.
                    if x + w < -step || x > 1920.0 + step { continue }
                    spot(x, top, w, h + 76.0, (r as u8, n));
                    let on = !ui.away && r == self.row && n == self.cols[r];
                    let Some(card) = row.cards.get(n) else {
                        let (gx, gy) = if on { grow } else { (0.0, 0.0) };
                        let (ax, ay, aw, ah) = (x - gx, top - gy, w + 2.0 * gx, h + if row.wide { 1.8 * gy } else { 2.0 * gy });
                        if on { outline(ax - 3.0, ay - 3.0, aw + 6.0, ah + 6.0, 16.0, 3.0, white(0.92), white(0.0)) }
                        fill(ax, ay, aw, ah, 13.0, white(0.08));
                        let (cx, cy) = ((x + w / 2.0).round(), (top + h / 2.0 - 18.0).round());
                        fill(cx - 22.0, cy - 22.0, 44.0, 44.0, 22.0, white(if on { 0.24 } else { 0.14 }));
                        ui.icon(Icon::Arrow, cx - 12.0, cy - 12.0, 24, 24, white(1.0));
                        centred("Explore all", cx, cy + 32.0, face(22, 600), white(1.0));
                        continue;
                    };
                    crate::draw::card(ui, card, x, top, (w, h), grow, on);
                }
            }
            y = next;
        }
        unclip();
    }
}

impl Screen for Page {
    fn has_rails(&self) -> bool { self.data.rows.iter().any(|row| !row.cards.is_empty()) }
    fn key(&mut self, key: crate::Key, now: Instant) -> Did {
        use crate::Key::*;
        self.pointed &= key == Ok;
        let Some(row) = self.data.rows.get(self.row) else { return Did::Nothing };
        let (r, c) = (self.row, self.cols[self.row]);
        match key {
            Left if c > 0 => self.cols[r] -= 1,
            Right if c + 1 < count(row) => self.cols[r] += 1,
            Up if r > 0 => self.row -= 1,
            Down if r + 1 < self.data.rows.len() => self.row += 1,
            Up => return Did::Up,
            Ok => return match row.cards.get(c) {
                Some(card) => Did::card(card),
                None => row.explore.clone().map_or(Did::Nothing, Did::Open),
            },
            _ => return Did::Nothing,
        }
        let r = self.row;
        self.slides[r].go(slide(&self.data.rows[r], self.cols[r]), 110, now);
        self.band.go(self.top(r), 170, now);
        self.since = now;
        Did::Moved
    }
    fn point(&mut self, (r, n): Spot, _: bool, now: Instant) -> Did {
        let r = r as usize;
        if r >= self.cols.len() || n >= count(&self.data.rows[r]) { return Did::Nothing }
        (self.row, self.cols[r], self.pointed, self.since) = (r, n, true, now);
        Did::Moved
    }
    fn moving(&self, now: Instant) -> bool {
        self.band.moving(now) || self.back.1.moving(now) || self.slides.iter().any(|s| s.moving(now)) || now - self.since < SETTLE + Duration::from_millis(40)
    }

    fn draw(&mut self, ui: &mut Ui) {
        self.backdrop(ui);
        self.hero(ui);
        self.rows(ui);
    }
    fn renew(&mut self, data: Data, now: Instant) { if let Data::Rails(d) = data { self.take(d, now) } }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row(cards: usize, wide: bool) -> Row {
        Row { title: "r".into(), wide, explore: None, cards: (0..cards).map(|n| crate::view::Card { id: n.to_string(), open: ("film".into(), n.to_string()), title: String::new(), meta: String::new(), image: None, media_badge: None, progress: 0.0, watched: false, hero: None, hold: None }).collect() }
    }
    #[test]
    fn nothing_moves_under_the_pointer_until_an_arrow_does() {
        let now = Instant::now();
        let rows = || vec![row(20, true), Row { title: "s".into(), ..row(20, false) }];
        let mut p = Page::new(Rails { rows: rows() }, now);
        assert_eq!(p.point((1, 7), true, now), Did::Moved);
        assert!(matches!(p.key(crate::Key::Ok, now), Did::Open((_, id)) if id == "7"));
        p.renew(Data::Rails(Rails { rows: rows() }), now);
        assert_eq!((p.row, p.cols[1], p.band.to, p.slides[1].to), (1, 7, 0.0, 0.0));
        p.key(crate::Key::Right, now);
        assert_eq!((p.band.to, p.slides[1].to), (p.top(1), slide(&p.data.rows[1], 8)));
    }
    #[test]
    fn a_card_that_goes_leaves_the_focus_beside_it_and_one_that_comes_back_doesnt_take_it() {
        let now = Instant::now();
        let without = |gone: &[&str]| { let mut r = Row { explore: Some(("grid".into(), "x".into())), ..row(4, true) }; r.cards.retain(|c| !gone.contains(&c.id.as_str())); vec![r, Row { title: "s".into(), ..row(2, false) }] };
        let mut p = Page::new(Rails { rows: without(&[]) }, now);
        let id = |p: &Page| p.data.rows[p.row].cards[p.cols[p.row]].id.clone();
        for _ in 0..3 { p.key(crate::Key::Right, now); }
        p.renew(Data::Rails(Rails { rows: without(&["3"]) }), now);
        assert_eq!(id(&p), "2");
        p.key(crate::Key::Left, now);
        p.renew(Data::Rails(Rails { rows: without(&["3", "1"]) }), now);
        assert_eq!(id(&p), "2");
        p.renew(Data::Rails(Rails { rows: without(&["3"]) }), now);
        assert_eq!(id(&p), "2");
        p.key(crate::Key::Down, now);
        p.renew(Data::Rails(Rails { rows: without(&[]).split_off(1) }), now);
        assert_eq!((p.row, id(&p).as_str()), (0, "0"));
    }
    #[test]
    fn a_card_before_the_selection_can_leave_without_changing_the_remote_target() {
        let now = Instant::now();
        for refill in [false, true] {
            let mut page = Page::new(Rails { rows: vec![row(3, true)] }, now);
            page.key(crate::Key::Right, now);
            let mut remaining = row(if refill { 4 } else { 3 }, true);
            remaining.cards.remove(0);
            page.renew(Data::Rails(Rails { rows: vec![remaining] }), now);
            assert!(matches!(page.key(crate::Key::Ok, now), Did::Open((_, id)) if id == "1"));
        }
    }

    #[test]
    fn a_pointer_stays_at_the_same_position_as_the_row_shrinks() {
        let now = Instant::now();
        let mut page = Page::new(Rails { rows: vec![row(3, true)] }, now);
        page.point((0, 1), true, now);
        let mut remaining = row(3, true);
        remaining.cards.remove(0);
        page.renew(Data::Rails(Rails { rows: vec![remaining] }), now);
        assert!(matches!(page.key(crate::Key::Ok, now), Did::Open((_, id)) if id == "2"));
    }

    #[test]
    fn a_row_stands_still_at_its_ends_and_centres_between() {
        let r = row(20, false);
        assert_eq!(slide(&r, 0), 0.0);
        assert_eq!(slide(&r, 8), 8.0 * 216.0 + 88.0 - 872.0);
        assert_eq!(slide(&r, 19), slide(&r, 18));
        assert_eq!(slide(&row(3, true), 2), 0.0);
    }
    #[test]
    fn keys_move_the_focus_and_each_row_keeps_its_card() {
        let now = Instant::now();
        let mut p = Page::new(Rails { rows: vec![row(3, true), row(4, false)] }, now);
        for k in [crate::Key::Right, crate::Key::Right, crate::Key::Right, crate::Key::Down, crate::Key::Right, crate::Key::Up] { p.key(k, now); }
        assert_eq!((p.row, p.cols.clone()), (0, vec![2, 1]));
        assert!(matches!(p.key(crate::Key::Ok, now), Did::Open((_, id)) if id == "2"));
    }
}
