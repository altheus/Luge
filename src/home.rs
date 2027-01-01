//! Home, a library's Recommended and For You: the hero of the card that has the focus, and the rows. Places are the web app's (`web/home*.json`).
use crate::draw::*;
use crate::localize::{label as tr, Key as K};
use crate::pictures::Fit;
use crate::pages::{Did, Screen};
use crate::view::{Data, Rails, Row};
use std::time::Instant;

mod backdrop;

const LEFT: f32 = 88.0;
const RIGHT: f32 = 1832.0;
/// Where the heading of the row with the focus stands.
const BAND: f32 = 596.0;
const HEAD: f32 = 84.0;
const BELOW: f32 = 132.0;

// Prefer word boundaries, with UTF-8 character boundaries for unspaced names.
fn title_line(s: &str, room: f32, measure: impl Fn(&str) -> f32) -> (&str, &str) {
    let s = s.trim();
    if measure(s) <= room { return (s, "") }
    let ends: Vec<_> = s.char_indices().map(|(i, _)| i).collect();
    let n = ends.partition_point(|&i| measure(&s[..i]) <= room);
    let at = ends.get(n.saturating_sub(1).max(1)).copied().unwrap_or(s.len());
    let prefix = &s[..at];
    let split = if s[at..].starts_with(char::is_whitespace) || prefix.ends_with('-') {
        at
    } else {
        prefix.rfind([' ', '-']).map_or(at, |i| i + 1)
    };
    (s[..split].trim_end(), s[split..].trim_start())
}

#[test]
fn hero_lines_keep_words_and_split_long_tokens_without_losing_text() {
    let width = |s: &str| s.chars().count() as f32;
    assert_eq!(title_line("Harbour Lights", 7., width), ("Harbour", "Lights"));
    assert_eq!(title_line("The Quiet Harbour", 11., width), ("The Quiet", "Harbour"));
    assert_eq!(title_line("東京の夜明け", 3., width), ("東京の", "夜明け"));
    assert_eq!(title_line("Été-à-Paris", 6., width), ("Été-à-", "Paris"));
    assert_eq!(title_line("  ", 7., width), ("", ""));
}

struct Heading<S> {
    first: S,
    last: S,
    font: i32,
    step: f32,
}

impl<S: AsRef<str>> Heading<S> {
    fn height(&self) -> f32 {
        self.step * if self.last.as_ref().is_empty() { 1.0 } else { 2.0 } + 6.0
    }
}

// Use existing title sizes and at most two lines in the existing hero box.
// Normal names keep the original face. A very long second line gets an ellipsis.
fn hero_heading(title: &str) -> Heading<String> {
    let h = fit_heading(title, |s, px| wide(s, face(px, 900)));
    Heading {
        first: h.first.to_owned(),
        last: if h.last.is_empty() { String::new() } else { cut(h.last, 880.0, h.font) },
        font: h.font,
        step: h.step,
    }
}

fn fit_heading(title: &str, width: impl Fn(&str, i32) -> f32) -> Heading<&str> {
    let title = title.trim();
    for px in [76, 52, 40, 36] {
        let (first, last) = title_line(title, 880.0, |s| width(s, px));
        if last.is_empty() || px == 36 || width(last, px) <= 880.0 {
            let step = (px as f32 * 1.12).round();
            return Heading { first, last, font: face(px, 900), step };
        }
    }
    unreachable!()
}

#[test]
fn hero_keeps_regular_names_and_fits_long_names_in_two_lines() {
    let measure = |s: &str, px: i32| s.chars().count() as f32 * px as f32 * 0.53;
    let short = fit_heading("Harbour Lights", measure);
    assert_eq!((short.font, short.first, short.last), (face(76, 900), "Harbour Lights", ""));
    let name = "The Extraordinarily Long and Winding Journey of the Lighthouse Keeper’s Daughter";
    let longer = fit_heading(name, measure);
    assert!(longer.height() <= 176.0);
    assert_eq!(format!("{} {}", longer.first, longer.last), name);
    assert!([face(40, 900), face(36, 900)].contains(&longer.font));
    let name = "夜".repeat(160);
    let unbroken = fit_heading(&name, |s,px| s.chars().count() as f32 * px as f32);
    assert_eq!(unbroken.font, face(36, 900));
    assert_eq!(unbroken.first.chars().count(), 24);
    assert_eq!(unbroken.last.chars().count(), 136);
}

// One layout per immutable page, for the current card only. A renewal
// constructs a new Page even when the selected ID has not changed.
// Faces, pixel size and column width are fixed in the native 1920-wide UI.
struct HeroLayout {
    at: (usize, usize),
    lines: Vec<String>,
    heading: Option<Heading<String>>,
}

impl HeroLayout {
    fn for_card(previous: Option<Self>, at: (usize, usize), lines: impl FnOnce() -> Vec<String>) -> Self {
        previous.filter(|old| old.at == at)
            .unwrap_or_else(|| Self { at, lines: lines(), heading: None })
    }
}

pub struct Page {
    data: Rails,
    layout: Option<HeroLayout>,
    row: usize,
    cols: Vec<usize>,
    slides: Vec<Move>,
    band: Move,
    /// Since when this card has the focus.
    since: Instant,
    direction: Option<crate::Key>,
    warmed: bool,
    /// The backdrop on the screen, and how much of it.
    back: backdrop::Backdrop,
    /// The pointer chose the card: nothing moves under it.
    pointed: bool,
}

/// Size of a card, its step, how much it grows.
fn shape(wide: bool) -> (f32, f32, f32, (f32, f32)) { if wide { (352.0, 198.0, 392.0, (8.0, 5.0)) } else { (176.0, 264.0, 216.0, (6.0, 9.0)) } }
// Invert the inclusive clipping test, including one extra card on each
// side. Keep the final coordinate check below for fractional edge cases.
fn visible_cards(from: f32, w: f32, step: f32, count: usize) -> std::ops::Range<usize> {
    let first = ((-step - w - from) / step).ceil() as usize;
    let end = (1.0 + ((1920.0 + step - from) / step).floor()) as usize;
    first.min(count)..end.min(count)
}

fn count(row: &Row) -> usize { row.cards.len() + row.explore.is_some() as usize }
/// How far a row is moved so that card `n` stands in the middle, as far as its ends allow.
fn slide(row: &Row, n: usize) -> f32 {
    let (w, _, step, _) = shape(row.wide);
    let most = (count(row) as f32 * step - (step - w) - (RIGHT - LEFT)).max(0.0);
    (n as f32 * step + w / 2.0 - (RIGHT - LEFT) / 2.0).clamp(0.0, most)
}
fn neighbour_index(col: usize, direction: Option<crate::Key>, count: usize) -> Option<usize> {
    match direction? {
        crate::Key::Left => col.checked_sub(1),
        crate::Key::Right => col.checked_add(1),
        _ => None,
    }.filter(|&n| n < count)
}

impl Page {
    pub fn new(data: Rails, now: Instant) -> Page {
        let rows = data.rows.len();
        Page { data, layout: None, row: 0, cols: vec![0; rows], slides: vec![Move::at(0.0); rows], band: Move::at(0.0), since: now, direction: None, warmed: false, back: backdrop::Backdrop::default(), pointed: false }
    }
    /// The same place in newer rows, where it still is.
    fn take(&mut self, data: Rails, now: Instant) -> bool {
        let mut next = Page::new(data, self.since);
        next.pointed = self.pointed && next.data.rows.len() == self.data.rows.len();
        next.row = self.row.min(next.data.rows.len().saturating_sub(1));
        // Pair each row once. A missing section must never lend its column
        // to a new section that happens to have the same heading.
        let mut used = vec![false; self.data.rows.len()];
        for (n, row) in next.data.rows.iter().enumerate() {
            let old = if next.pointed {
                n
            } else {
                let Some(old) = self.data.rows.iter().enumerate().position(|(i, previous)| {
                    !used[i] && previous.id == row.id && (row.id.is_some() || previous.title == row.title)
                }) else { continue };
                used[old] = true;
                if old == self.row { next.row = n; }
                old
            };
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
        next.back = std::mem::take(&mut self.back);
        let same = self.same_target(&next);
        if !same || next.art_url() != self.art_url() { next.since = now; }
        else { next.direction = self.direction; }
        // Releasing thousands of strings in a replaced rail set can
        // occupy several refreshes. Only owned data, never UI or GL state,
        // leaves this thread. Bound outstanding retirements to one.
        if self.data.rows.iter().map(|r| r.cards.len()).sum::<usize>() >= 128 {
            use std::sync::atomic::{AtomicBool, Ordering};
            static RETIRING: AtomicBool = AtomicBool::new(false);
            if !RETIRING.swap(true, Ordering::AcqRel) {
                let old = std::mem::take(&mut self.data);
                if !plx_base::task::spawn_small("rails-retire", move || {
                    drop(old);
                    RETIRING.store(false, Ordering::Release);
                }) {
                    RETIRING.store(false, Ordering::Release);
                }
            }
        }
        *self = next;
        same
    }

    // Only compare the two live page values. No title identifier belongs
    // in the aggregate performance session.
    fn same_target(&self, next: &Self) -> bool {
        let (Some(a), Some(b)) = (self.data.rows.get(self.row), next.data.rows.get(next.row)) else { return false };
        if a.id != b.id || (a.id.is_none() && a.title != b.title) { return false }
        match (a.cards.get(self.cols[self.row]), b.cards.get(next.cols[next.row])) {
            (Some(x), Some(y)) => !x.id.is_empty() && x.id == y.id && x.open == y.open,
            (None, None) => a.explore.is_some() && a.explore == b.explore,
            _ => false,
        }
    }
    fn top(&self, row: usize) -> f32 { self.data.rows[..row.min(self.data.rows.len())].iter().map(|r| HEAD + shape(r.wide).1 + BELOW).sum() }

    fn art_url(&self) -> &str {
        self.focused().and_then(|h| h.backdrop.as_deref()).unwrap_or_default()
    }

    fn backdrop(&mut self, ui: &mut Ui) {
        if self.back.wanted() != self.art_url() {
            let url = self.art_url().to_owned();
            self.back.focus(url, self.since);
        }
        let neighbour = self.neighbour(ui);
        if self.art_url().is_empty() { ui.art.leave_home(); }
        else { ui.art.select_home(self.art_url(), neighbour); }
        self.back.draw(ui, &self.band);
    }

    fn neighbour(&self, ui: &Ui) -> Option<&str> {
        if ui.away || self.pointed || ui.now.saturating_duration_since(self.since) < backdrop::REST { return None }
        let row = self.data.rows.get(self.row)?;
        let n = neighbour_index(self.cols[self.row], self.direction, row.cards.len())?;
        row.cards[n].hero.as_ref()?.backdrop.as_deref().filter(|url| !url.is_empty() && *url != self.art_url())
    }

    fn focused(&self) -> Option<&crate::view::Hero> {
        let row = self.data.rows.get(self.row)?;
        // The card before "Explore all" keeps the hero.
        row.cards.get(self.cols[self.row].min(row.cards.len().saturating_sub(1)))?.hero.as_ref()
    }

    fn hero(&mut self, ui: &mut Ui) {
        let previous = self.layout.take();
        let Some(hero) = self.focused() else { return };
        let soft: Ink = faint(rgb(237, 237, 237), 0.75);
        let at = (self.row, self.cols[self.row]);
        let mut layout = HeroLayout::for_card(previous, at, || wrap(&hero.overview, 780.0, face(22, 400), 2));
        let about = &layout.lines;
        let logo = hero.logo.as_deref().unwrap_or("");
        let ready = ui.art.ready(logo, 880, 162, Fit::Whole, ui.now);
        // The logo can arrive or be evicted during a fade. Its readiness
        // changes what is drawn, never the selection or the measured text.
        let heading = ready.is_none().then(|| layout.heading.get_or_insert_with(|| hero_heading(&hero.title)));
        let head = heading.as_ref().map_or(162.0, |h| h.height());
        let y = 260.0f32.min(520.0 - head - 12.0 - 30.0 - 12.0 - about.len() as f32 * 29.0);
        if let Some(p) = ready {
            picture(p, LEFT, (y + 162.0 - p.h).round(), p.w, p.h, 0.0, 1.0);
        } else if let Some(h) = heading {
            put(&h.first, LEFT, y - 4.0, h.font, TEXT);
            if !h.last.is_empty() {
                put(&h.last, LEFT, y - 4.0 + h.step, h.font, TEXT);
            }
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
        for (n, line) in about.iter().enumerate() { put(line, LEFT, y + 43.0 + n as f32 * 29.0, face(22, 400), soft); }
        self.layout = Some(layout);
    }

    fn rows(&mut self, ui: &mut Ui) {
        let now = ui.now;
        clip(0.0, 576.0, 1920.0, 504.0);
        if !ui.away { expect_cue() }
        let mut y = BAND - self.band.px(now);
        for (r, row) in self.data.rows.iter().enumerate() {
            if y >= 1080.0 { break }
            let (w, h, step, grow) = shape(row.wide);
            let (top, next) = (y + HEAD, y + HEAD + h + BELOW);
            if next > 560.0 {
                if ui.admit() { put(&row.title, LEFT, y - 1.0, face(32, 600), TEXT); }
                let from = LEFT - self.slides[r].sample(now, r == self.row).round();
                for n in visible_cards(from, w, step, count(row)) {
                    let x = from + n as f32 * step;
                    // One card more on each side is asked for, so it is there when it slides in.
                    if x + w < -step || x > 1920.0 + step { continue }
                    if !ui.admit() {
                        // Start and retain the same poster requests even
                        // while their badges and captions wait for a slice.
                        if let Some(card) = row.cards.get(n) {
                            ui.art(card.image.as_deref().unwrap_or(""), (w as u32, h as u32),
                                (x, top, w, h), 13., rgb(26, 29, 39));
                        }
                        continue;
                    }
                    spot(x, top, w, h + 76.0, (r as u8, n));
                    let on = !ui.away && r == self.row && n == self.cols[r];
                    if on { cue(x, top, w, h, 576.0, 1080.0) }
                    let Some(card) = row.cards.get(n) else {
                        let (gx, gy) = if on { grow } else { (0.0, 0.0) };
                        let (ax, ay, aw, ah) = (x - gx, top - gy, w + 2.0 * gx, h + if row.wide { 1.8 * gy } else { 2.0 * gy });
                        if on { outline(ax - 3.0, ay - 3.0, aw + 6.0, ah + 6.0, 16.0, 3.0, white(0.92), white(0.0)) }
                        fill(ax, ay, aw, ah, 13.0, white(0.08));
                        let (cx, cy) = ((x + w / 2.0).round(), (top + h / 2.0 - 18.0).round());
                        fill(cx - 22.0, cy - 22.0, 44.0, 44.0, 22.0, white(if on { 0.24 } else { 0.14 }));
                        ui.icon(Icon::Arrow, cx - 12.0, cy - 12.0, 24, 24, white(1.0));
                        control_centre(tr(K::RowsExploreAll, "Explore all"), cx, cy + 32.0, w - 12.0, 22, 600, white(1.0));
                        continue;
                    };
                    crate::draw::card(ui, (r as u8, n), card, x, top, (w, h), grow, on);
                }
            }
            y = next;
        }
        unclip();
    }
}

impl Screen for Page {
    fn surface(&self) -> crate::perf::Surface { crate::perf::Surface::Home }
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
        self.direction = Some(key);
        self.warmed = false;
        self.band.go(self.top(r), 170, now);
        self.since = now;
        Did::Moved
    }
    fn point(&mut self, (r, n): Spot, _: bool, now: Instant) -> Did {
        let r = r as usize;
        if r >= self.cols.len() || n >= count(&self.data.rows[r]) { return Did::Nothing }
        if (self.row, self.cols[r]) != (r, n) { self.since = now; self.direction = None; }
        (self.row, self.cols[r], self.pointed) = (r, n, true);
        Did::Moved
    }
    fn moving(&self, now: Instant) -> bool {
        self.band.moving(now) || self.back.moving(now) || self.slides.iter().any(|s| s.moving(now))
    }

    fn draw(&mut self, ui: &mut Ui) {
        self.backdrop(ui);
        if ui.admit() { self.hero(ui); }
        self.rows(ui);
        // Give visible covers and the logo first refusal on every draw.
        if let Some(url) = self.neighbour(ui) {
            if !self.warmed && ui.art.there(self.art_url(), backdrop::W, backdrop::H, Fit::Home).is_some() {
                self.warmed = ui.art.warm_home(url, backdrop::W, backdrop::H);
            }
        }
    }
    fn renew(&mut self, data: Data, now: Instant) { if let Data::Rails(d) = data { self.take(d, now); } }
    fn renew_front(&mut self, data: Data, now: Instant) -> Did {
        let owner = self.surface();
        if let Data::Rails(d) = data {
            if !self.take(d, now) {
                crate::perf::target_replaced(owner);
                crate::perf::hide_artwork();
            }
        }
        Did::Nothing
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row(cards: usize, wide: bool) -> Row {
        Row { id: None, title: "r".into(), wide, explore: None, cards: (0..cards).map(|n| crate::view::Card { id: n.to_string(), open: ("film".into(), n.to_string()), title: String::new(), meta: String::new(), image: None, media_badge: None, progress: 0.0, watched: false, hero: None, hold: None }).collect() }
    }
    #[test]
    fn hero_layout_is_scoped_to_the_current_page_and_position() {
        let now = Instant::now();
        let data = Rails { rows: vec![row(2, false), row(2, true)] };
        let mut p = Page::new(data.clone(), now);
        let text = HeroLayout::for_card(None, (0, 0), || vec!["Old text".into()]);
        let saved = HeroLayout::for_card(Some(text), (0, 0), || panic!("measured twice"));
        assert_eq!(saved.lines, ["Old text"]);
        let across = HeroLayout::for_card(Some(saved), (0, 1), || vec!["Another".into()]);
        let down = HeroLayout::for_card(Some(across), (1, 1), || vec!["Translated".into()]);
        assert_eq!(down.lines, ["Translated"]);
        p.layout = Some(HeroLayout::for_card(Some(down), (0, 0), Vec::new));
        // A refresh may change the language or text without changing the card ID.
        p.take(data, now);
        assert!(p.layout.is_none());
    }

    #[test]
    fn visible_cards_preserve_edge_prefetch_and_focus_on_long_rails() {
        for wide in [false, true] {
            let (w, _, step, _) = shape(wide);
            for count in [0usize, 1, 5, 13, 20, 101, 1000] {
                for col in [0, 1, count / 2, count.saturating_sub(1)] {
                    for edge in [-w - step, 1920.0 + step, LEFT] {
                        for dx in [-1.0, 0.0, 1.0] {
                            let from = edge + dx - step * col as f32;
                            let before = (0..count).filter(|&n| {
                                let x = from + n as f32 * step;
                                x + w >= -step && x <= 1920.0 + step
                            });
                            let after = visible_cards(from, w, step, count);
                            assert!(after.len() <= 13);
                            assert!(before.eq(after));
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_reordered_card_keeps_the_focus_measurement_but_a_replacement_cannot_finish_it() {
        let now = Instant::now();
        let mut p = Page::new(Rails { rows: vec![row(3, true)] }, now);
        assert_eq!(p.key(crate::Key::Right, now), Did::Moved);
        let mut moved = row(3, true);
        moved.cards.remove(0);
        assert!(p.take(Rails { rows: vec![moved] }, now));
        assert_eq!(p.cols[0], 0);
        let mut removed = row(3, true);
        removed.cards.drain(..2);
        assert!(!p.take(Rails { rows: vec![removed] }, now));
        assert_eq!(p.cols[0], 0);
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
    fn row_steps_and_pointer_do_not_predict_horizontal_art() {
        let now = Instant::now();
        let mut p = Page::new(Rails { rows: vec![row(2, true), row(2, false)] }, now);
        assert!(p.direction.is_none());
        assert_eq!(p.key(crate::Key::Down, now), Did::Moved);
        assert!(matches!(p.direction, Some(crate::Key::Up | crate::Key::Down)));
        assert_eq!(p.key(crate::Key::Down, now), Did::Nothing);
        assert!(matches!(p.direction, Some(crate::Key::Up | crate::Key::Down)));
        p.key(crate::Key::Right, now);
        assert_eq!(p.direction, Some(crate::Key::Right));
        p.key(crate::Key::Up, now);
        assert!(matches!(p.direction, Some(crate::Key::Up | crate::Key::Down)));
        p.point((1, 0), false, now);
        assert!(p.direction.is_none());
    }

    #[test]
    fn two_downs_before_one_frame_begin_beyond_the_visible_band() {
        use crate::Key;
        let now = Instant::now();
        let mut p = Page::new(Rails { rows: vec![row(2,true),row(2,true),row(2,true)] }, now);
        assert!(p.key(Key::Down, now).moves_focus());
        assert!(p.key(Key::Down, now).moves_focus());
        let y = |at| BAND + HEAD + p.top(p.row) - p.band.px(at);
        assert!(y(now) >= 1080.0);
        assert_eq!(y(now + std::time::Duration::from_millis(170)), BAND + HEAD);
    }

    #[test]
    fn keys_move_the_focus_and_each_row_keeps_its_card() {
        let now = Instant::now();
        let mut p = Page::new(Rails { rows: vec![row(3, true), row(4, false)] }, now);
        for k in [crate::Key::Right, crate::Key::Right, crate::Key::Right, crate::Key::Down, crate::Key::Right, crate::Key::Up] { p.key(k, now); }
        assert_eq!((p.row, p.cols.clone()), (0, vec![2, 1]));
        assert!(matches!(p.key(crate::Key::Ok, now), Did::Open((_, id)) if id == "2"));
    }

    #[test]
    fn home_followup_reordered_watched_repaint_keeps_the_current_remote_target() {
        let now = Instant::now();
        let recent = || Row { title: "Recent".into(), ..row(4, false) };
        let mut page = Page::new(Rails { rows: vec![row(2, true), recent()] }, now);
        page.key(crate::Key::Down, now);
        page.key(crate::Key::Right, now);
        page.key(crate::Key::Right, now);
        let mut changed = recent();
        changed.cards[0].watched = true;
        changed.cards[2].watched = true;
        changed.cards.remove(1);
        page.renew(Data::Rails(Rails { rows: vec![changed, row(2, true)] }), now);
        assert_eq!((page.row, page.cols[0]), (0, 1));
        assert!(matches!(page.key(crate::Key::Ok, now), Did::Open((_, id)) if id == "2"));
    }

    // Exercise the controller-to-screen boundary, including older frames without IDs.
    fn rail_frame(route: &str, rows: &[(&str, &str, &[&str])]) -> Rails {
        use crate::view::Message;
        use serde_json::json;
        let rows: Vec<_> = rows.iter().map(|&(id, title, items)| {
            let cards: Vec<_> = items.iter().map(|item| json!({
                "id": item, "open": ["film", item], "title": item, "meta": "",
                "progress": 0, "watched": false
            })).collect();
            let mut row = json!({"title":title, "wide":false, "cards":cards});
            if !id.is_empty() { row["id"] = json!(id); }
            row
        }).collect();
        let frame = json!({"rows":rows}).to_string();
        let Message::Page(_, Data::Rails(data)) = Message::read("rails", route.into(), &frame).unwrap() else { panic!() };
        data
    }

    #[test]
    fn home_identity_follows_both_renamed_sections_and_their_cards() {
        let now = Instant::now();
        let mut page = Page::new(rail_frame("home", &[
            ("a", "Recent", &["x", "a", "b"]), ("b", "Recent", &["x", "a", "b"]),
        ]), now);
        for key in [crate::Key::Right, crate::Key::Down, crate::Key::Right, crate::Key::Right] {
            page.key(key, now);
        }
        page.renew(Data::Rails(rail_frame("home", &[
            ("b", "New name", &["b", "x", "a"]), ("a", "Recent", &["b", "x", "a"]),
        ])), now);
        assert_eq!(page.data.rows[0].title, "New name");
        assert_eq!((page.row, page.band.to), (0, 0.0));
        assert_eq!(page.key(crate::Key::Ok, now), Did::Open(("film".into(), "b".into())));
        assert_eq!(page.key(crate::Key::Down, now), Did::Moved);
        assert_eq!(page.key(crate::Key::Ok, now), Did::Open(("film".into(), "a".into())));
    }

    #[test]
    fn home_identity_removed_section_clamps_without_transferring_its_column() {
        let now = Instant::now();
        let mut page = Page::new(rail_frame("home", &[
            ("a", "First", &["x"]), ("b", "Recent", &["x", "y"]),
        ]), now);
        page.key(crate::Key::Down, now);
        page.key(crate::Key::Right, now);
        page.renew(Data::Rails(rail_frame("home", &[
            ("c", "Recent", &["x", "y"]), ("a", "First", &["x"]),
        ])), now);
        assert_eq!((page.row, &page.cols[..]), (1, &[0, 0][..]));
        page.renew(Data::Rails(Rails::default()), now);
        assert_eq!(page.key(crate::Key::Ok, now), Did::Nothing);
    }

    #[test]
    fn home_identity_pointer_keeps_screen_position_when_sections_swap() {
        let now = Instant::now();
        let mut page = Page::new(rail_frame("home", &[
            ("a", "First", &["x", "y"]), ("b", "Second", &["z"]),
        ]), now);
        page.point((0, 1), true, now);
        page.renew(Data::Rails(rail_frame("home", &[
            ("b", "Second", &["x", "z"]), ("a", "First", &["x", "y"]),
        ])), now);
        assert_eq!(page.key(crate::Key::Ok, now), Did::Open(("film".into(), "z".into())));
        assert_eq!(page.key(crate::Key::Down, now), Did::Moved);
        assert_eq!(page.row, 1);
    }

    #[test]
    fn home_identity_unkeyed_duplicates_keep_separate_columns() {
        let now = Instant::now();
        let rows = || rail_frame("home", &[("", "Recent", &["x", "y"]), ("", "Recent", &["x", "y"])]);
        let mut page = Page::new(rows(), now);
        page.key(crate::Key::Down, now);
        page.key(crate::Key::Right, now);
        page.renew(Data::Rails(rows()), now);
        assert_eq!((page.row, page.cols), (1, vec![0, 1]));
    }

    #[test]
    fn home_identity_for_you_position_ids_do_not_override_titles() {
        let now = Instant::now();
        let mut page = Page::new(rail_frame("foryou", &[
            ("pick-0", "First", &["x"]), ("pick-1", "Second", &["y"]),
        ]), now);
        page.renew(Data::Rails(rail_frame("foryou", &[
            ("pick-0", "Second", &["y"]), ("pick-1", "First", &["x"]),
        ])), now);
        assert_eq!(page.row, 1);
    }

    #[test]
    fn home_identity_library_scope_and_card_action_both_matter() {
        let now = Instant::now();
        let mut page = Page::new(rail_frame("movies", &[
            ("1-recent", "Recent", &["x"]), ("2-recent", "Recent", &["y", "x"]),
        ]), now);
        page.key(crate::Key::Down, now);
        page.key(crate::Key::Right, now);
        let mut update = rail_frame("movies", &[
            ("2-recent", "Recent", &["x", "x"]), ("1-recent", "Recent", &["x"]),
        ]);
        update.rows[0].cards[1].open = ("series".into(), "x".into());
        page.renew(Data::Rails(update), now);
        assert_eq!((page.row, page.cols[0]), (0, 0));
        assert_eq!(page.key(crate::Key::Ok, now), Did::Open(("film".into(), "x".into())));
    }
}

#[test]
fn neighbour_follows_horizontal_input_and_stops_at_row_edges() {
    assert_eq!(neighbour_index(1, Some(crate::Key::Right), 3), Some(2));
    assert_eq!(neighbour_index(1, Some(crate::Key::Left), 3), Some(0));
    assert_eq!(neighbour_index(0, Some(crate::Key::Left), 3), None);
    assert_eq!(neighbour_index(2, Some(crate::Key::Right), 3), None);
    assert_eq!(neighbour_index(1, Some(crate::Key::Down), 3), None);
    assert_eq!(neighbour_index(1, None, 3), None);
}
