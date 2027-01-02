//! Home, a library's Recommended and For You: the hero of the card that has the focus, and the rows. Places are the web app's (`web/home*.json`).
use crate::draw::*;
use crate::action::Action;
use crate::localize::{label as tr, Key as K};
use crate::pictures::{Fit, PageArt, Picture};
use crate::pages::{Did, Screen};
use crate::view::{Data, Hero, PosterSize, Rails, Row};
use std::time::{Duration, Instant};

mod backdrop;

const LEFT: f32 = 88.0;
const RIGHT: f32 = 1832.0;
/// Where the heading of the row with the focus stands.
const BAND: f32 = 596.0;
const HEAD: f32 = 84.0;
const BELOW: f32 = 132.0;
const TOGETHER: Duration = Duration::from_millis(200);
const TITLE_HEIGHT: f32 = 162.0;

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
        let step = (px as f32 * 1.12).round();
        if last.is_empty() || px == 36 || (step * 2.0 + 6.0 <= TITLE_HEIGHT && width(last, px) <= 880.0) {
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

// The layout belongs to the displayed hero and stays in place at a logo swap.
struct HeroLayout {
    lines: Vec<String>,
    heading: Option<Heading<String>>,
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
    warmed: [bool; 8],
    shown: Option<Hero>,
    shown_logo: bool,
    pending: bool,
    first_frame: bool,
    last_press: Option<Instant>,
    coalesce: bool,
    /// The backdrop on the screen, and how much of it.
    back: backdrop::Backdrop,
    /// The pointer chose the card: nothing moves under it.
    pointed: bool,
}

/// Size of a card, its step, how much it grows.
fn shape(wide: bool, poster_size: PosterSize) -> (f32, f32, f32, (f32, f32)) {
    if wide { return (352.0, 198.0, 392.0, (8.0, 5.0)) }
    let scale = poster_size.scale();
    (176.0 * scale, 264.0 * scale, 176.0 * scale + 40.0, (6.0, 9.0))
}
// Invert the inclusive clipping test, including one extra card on each
// side. Keep the final coordinate check below for fractional edge cases.
fn visible_cards(from: f32, w: f32, step: f32, count: usize) -> std::ops::Range<usize> {
    let first = ((-step - w - from) / step).ceil() as usize;
    let end = (1.0 + ((1920.0 + step - from) / step).floor()) as usize;
    first.min(count)..end.min(count)
}

fn count(row: &Row) -> usize { row.cards.len() + row.explore.is_some() as usize }
/// How far a row is moved so that card `n` stands in the middle, as far as its ends allow.
fn slide(row: &Row, n: usize, poster_size: PosterSize) -> f32 {
    let (w, _, step, _) = shape(row.wide,poster_size);
    let most = (count(row) as f32 * step - (step - w) - (RIGHT - LEFT)).max(0.0);
    (n as f32 * step + w / 2.0 - (RIGHT - LEFT) / 2.0).clamp(0.0, most)
}
fn title_top(lines: usize) -> f32 {
    260.0f32.min(520.0 - TITLE_HEIGHT - 12.0 - 30.0 - 12.0 - lines as f32 * 29.0)
}

fn card_logo(card: &crate::view::Card) -> Option<&str> {
    card.hero.as_ref().and_then(|hero| hero.logo.as_deref()).or(card.logo.as_deref())
}

impl Page {
    pub fn new(data: Rails, now: Instant) -> Page {
        let rows = data.rows.len();
        Page { data, layout: None, row: 0, cols: vec![0; rows], slides: vec![Move::at(0.0); rows], band: Move::at(0.0), since: now, direction: None, warmed: [false; 8], shown: None, shown_logo: false, pending: true, first_frame: true, last_press: None, coalesce: false, back: backdrop::Backdrop::default(), pointed: false }
    }
    /// The same place in newer rows, where it still is.
    fn take(&mut self, data: Rails, now: Instant) -> bool {
        let mut next = Page::new(data, self.since);
        next.pointed = self.pointed && next.data.rows.len() == self.data.rows.len();
        next.row = if next.data.rows.is_empty() && self.data.rows.is_empty() {
            self.row.min(usize::from(next.data.empty.as_ref().is_some_and(|e| e.settings)))
        } else if self.data.rows.is_empty() { 0 }
        else { self.row.min(next.data.rows.len().saturating_sub(1)) };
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
            next.slides[n] = if next.pointed && self.slides[old].to <= slide(row, count(row), next.data.poster_size) { self.slides[old] } else { Move::at(slide(row, next.cols[n], next.data.poster_size)) };
        }
        next.band = if next.pointed { self.band } else { Move::at(next.top(next.row)) };
        next.back = std::mem::take(&mut self.back);
        let same = self.same_target(&next);
        next.first_frame = self.first_frame;
        next.last_press = self.last_press;
        next.shown = self.shown.take();
        next.shown_logo = self.shown_logo;
        if same {
            next.direction = self.direction;
            next.coalesce = self.coalesce;
            next.pending = self.pending;
            if !next.pending {
                next.shown = next.focused_snapshot();
            }
        } else {
            next.since = now;
        }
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
    fn top(&self, row: usize) -> f32 { self.data.rows[..row.min(self.data.rows.len())].iter().map(|r| HEAD + shape(r.wide,self.data.poster_size).1 + BELOW).sum() }

    fn art_url(&self) -> &str {
        self.focused().and_then(|h| h.backdrop.as_deref()).unwrap_or_default()
    }

    fn neighbours(&self) -> ([Option<&str>; 2], [Option<&str>; 6]) {
        let Some(row) = self.data.rows.get(self.row) else { return ([None; 2], [None; 6]) };
        let direction = if self.direction == Some(crate::Key::Left) { -1 } else { 1 };
        let beside = |steps: isize| row.cards.get(self.cols[self.row].checked_add_signed(direction * steps)?);
        let next = beside(1);
        let down = self.card_at_row(self.row + 1);
        let up = self.row.checked_sub(1).and_then(|n| self.card_at_row(n));
        let backdrops = [next, down].map(|card| {
            card?.hero.as_ref()?.backdrop.as_deref()
                .filter(|url| !url.is_empty() && *url != self.art_url())
        });
        (backdrops, [next, beside(-1), down, beside(2), beside(3), up].map(|card| card.and_then(card_logo)))
    }

    fn card_at_row(&self, n: usize) -> Option<&crate::view::Card> {
        let row = self.data.rows.get(n)?;
        // The card before "Explore all" keeps the hero.
        row.cards.get(self.cols[n].min(row.cards.len().saturating_sub(1)))
    }

    fn focused_card(&self) -> Option<&crate::view::Card> { self.card_at_row(self.row) }

    fn focused(&self) -> Option<&Hero> { self.focused_card()?.hero.as_ref() }

    fn focused_snapshot(&self) -> Option<Hero> {
        let card = self.focused_card()?;
        Some(card.hero.clone().unwrap_or_else(|| Hero {
            title: card.title.clone(), logo: card.logo.clone(), chip: String::new(),
            parts: Vec::new(), overview: String::new(), backdrop: None, left: None,
        }))
    }

    fn focused_logo(&self) -> &str {
        self.focused_card().and_then(card_logo).unwrap_or_default()
    }

    fn change_focus(&mut self, now: Instant) {
        self.coalesce = self.last_press.is_some_and(|last| now.saturating_duration_since(last) < backdrop::REST);
        self.last_press = Some(now);
        self.since = now;
        self.pending = true;
        self.warmed = [false; 8];
    }

    fn show_hero(&mut self) {
        self.shown = self.focused_snapshot();
        self.layout = None;
    }

    // Resolve the complete title before offering anything to the painter.
    // The title can advance at the deadline even if the old picture remains.
    fn offer_hero(&mut self, art: &mut crate::pictures::Pictures, now: Instant, still: bool) -> (Option<Picture>, bool) {
        let returning = art.returning();
        let initial = std::mem::take(&mut self.first_frame);
        if initial || returning {
            self.show_hero();
            self.shown_logo = false;
            self.since = now;
            self.pending = !returning;
            if returning { self.back.restore(); }
        } else if self.shown.is_none() && self.focused_card().is_some() {
            // Waiting for the artwork pair can only hold a title that exists.
            self.show_hero();
            self.shown_logo = false;
        }
        let (pictures, logos) = self.neighbours();
        art.select_home(self.art_url(), &pictures);
        art.select_home_logos(self.focused_logo(), &logos);
        if self.back.wanted() != self.art_url() {
            let url = self.art_url().to_owned();
            self.back.focus(url, self.since, self.coalesce);
        }
        let image = self.back.request(art, now, &self.band);
        let logo = art.title_logo(self.focused_logo(), 880, 162, now, true);
        let picture_missing = self.art_url().is_empty() || art.failed(self.art_url(), backdrop::W, backdrop::H, Fit::Home);
        let logo_landed = logo.is_some() || self.focused_logo().is_empty() || art.failed(self.focused_logo(), 880, 162, Fit::Whole);
        let rested = (!self.coalesce && !self.band.moving(now))
            || backdrop::eligibility(self.since, now, |at| self.band.moving(at)).is_some();
        let elapsed = now.saturating_duration_since(self.since);
        if self.pending && (elapsed >= TOGETHER || (rested && logo_landed && (picture_missing || image.is_some()))) {
            self.show_hero();
            self.pending = false;
        }
        self.back.update(art, now, still || returning, !self.pending, image.is_some(), picture_missing);
        let logo = if !self.pending {
            self.shown_logo = logo.is_some();
            logo
        } else if self.shown_logo {
            self.shown.as_ref().and_then(|hero| hero.logo.as_deref())
                .and_then(|url| art.visible_logo(url, 880, 162, now))
        } else {
            None
        };
        (logo, self.pending)
    }

    fn warm_neighbours(&mut self, art: &mut crate::pictures::Pictures, now: Instant, away: bool) -> bool {
        if away || self.pointed { return false }
        let (pictures, logos) = self.neighbours();
        let [sideways, down] = if art.there(self.art_url(), backdrop::W, backdrop::H, Fit::Home).is_some() {
            pictures
        } else {
            [None; 2]
        };
        let mut warmed = self.warmed;
        let resting = now.saturating_duration_since(self.since) < backdrop::REST;
        let wake = {
            let mut loads = std::iter::once((sideways, true))
                .chain(logos.map(|url| (url, false)))
                .chain([(down, true)]);
            if !resting {
                for (n, (url, backdrop)) in loads.clone().enumerate() {
                    if let Some(url) = url.filter(|url| !url.is_empty()) {
                        if !warmed[n] {
                            warmed[n] = if backdrop { art.warm_home(url, backdrop::W, backdrop::H) } else { art.warm_logo(url) };
                        }
                    }
                }
            }
            resting && loads.any(|(url, _)| url.is_some_and(|url| !url.is_empty()))
        };
        self.warmed = warmed;
        wake
    }

    fn hero(&mut self, ui: &mut Ui, ready: Option<Picture>) {
        let previous = self.layout.take();
        let Some(hero) = &self.shown else { return };
        let soft: Ink = faint(rgb(237, 237, 237), 0.75);
        let mut layout = previous.unwrap_or_else(|| HeroLayout {
            lines: wrap(&hero.overview, 780.0, face(22, 400), 2), heading: None,
        });
        let about = &layout.lines;
        // The logo can arrive or be evicted during a fade. Its readiness
        // changes what is drawn, never the selection or the measured text.
        let heading = ready.is_none().then(|| layout.heading.get_or_insert_with(|| hero_heading(&hero.title)));
        let y = title_top(about.len());
        if let Some(p) = ready {
            picture(p, LEFT, (y + TITLE_HEIGHT - p.h).round(), p.w, p.h, 0.0, 1.0);
        } else if let Some(h) = heading {
            let title_y = y + ((TITLE_HEIGHT - h.height()) / 2.0).floor();
            put(&h.first, LEFT, title_y, h.font, TEXT);
            if !h.last.is_empty() {
                put(&h.last, LEFT, title_y + h.step, h.font, TEXT);
            }
        }
        let y = (y + TITLE_HEIGHT + 12.0).round();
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
            let (w, h, step, grow) = shape(row.wide,self.data.poster_size);
            let (top, next) = (y + HEAD, y + HEAD + h + BELOW);
            if next > 560.0 {
                if ui.admit() { put(&row.title, LEFT, y - 1.0, face(32, 600), TEXT); }
                let from = LEFT - self.slides[r].sample(now, r == self.row).round();
                for n in visible_cards(from, w, step, count(row)) {
                    let x = from + n as f32 * step;
                    // One card more on each side is asked for, so it is there when it slides in.
                    if x + w < -step || x > 1920.0 + step { continue }
                    let visible = x < 1920.0 && x + w > 0.0 && top < 1080.0 && top + h > 576.0;
                    if !ui.admit() {
                        // Start and retain the same poster requests even
                        // while their badges and captions wait for a slice.
                        if let Some(card) = row.cards.get(n) {
                            ui.art.set_cover_visible(visible);
                            ui.art.get(card.image.as_deref().unwrap_or(""), w as u32, h as u32, Fit::Cover, now);
                            ui.art.set_cover_visible(true);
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
                    ui.art.set_cover_visible(visible || on);
                    ui.art.clip_cover(!visible);
                    crate::draw::card(ui, (r as u8, n), card, x, top, (w, h), grow, on);
                    ui.art.clip_cover(false);
                    ui.art.set_cover_visible(true);
                }
            }
            y = next;
        }
        unclip();
    }
}

impl Screen for Page {
    fn surface(&self) -> crate::perf::Surface { crate::perf::Surface::Home }
    fn focused_play(&mut self) -> Did {
        self.data.rows.get(self.row).and_then(|r| r.cards.get(*self.cols.get(self.row)?))
            .map_or(Did::Nothing, Did::play_card)
    }
    fn title_art_pending(&self) -> bool { self.data.title_art_pending }
    fn has_rails(&self) -> bool { self.data.rows.iter().any(|row| !row.cards.is_empty()) }
    fn key(&mut self, key: crate::Key, now: Instant) -> Did {
        use crate::Key::*;
        self.pointed &= key == Ok;
        let Some(row) = self.data.rows.get(self.row) else {
            let Some(empty) = &self.data.empty else { return Did::Nothing };
            let rtl = crate::localize::active().rtl();
            let previous = if rtl { Right } else { Left };
            let next = if rtl { Left } else { Right };
            return match key {
                Up => Did::Up,
                key if key == previous && self.row > 0 => { self.row = 0; Did::Moved }
                key if key == next && empty.settings && self.row == 0 => { self.row = 1; Did::Moved }
                Ok if self.row == 1 => Did::Call(Action::new("openSettings")),
                Ok => Did::Call(Action::new("railsRetry")),
                _ => Did::Nothing,
            };
        };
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
        self.slides[r].go(slide(&self.data.rows[r], self.cols[r], self.data.poster_size), 110, now);
        self.direction = Some(key);
        self.band.go(self.top(r), 170, now);
        self.change_focus(now);
        Did::Moved
    }
    fn point(&mut self, (r, n): Spot, _: bool, now: Instant) -> Did {
        if self.data.rows.is_empty() && r == 253 && self.data.empty.as_ref().is_some_and(|e| n <= usize::from(e.settings)) {
            self.row = n;
            return Did::Moved;
        }
        let r = r as usize;
        if r >= self.cols.len() || n >= count(&self.data.rows[r]) { return Did::Nothing }
        if (self.row, self.cols[r]) != (r, n) { self.change_focus(now); self.direction = None; }
        (self.row, self.cols[r], self.pointed) = (r, n, true);
        Did::Moved
    }
    fn moving(&self, now: Instant) -> bool {
        self.band.moving(now) || self.back.moving(now) || self.slides.iter().any(|s| s.moving(now))
    }

    fn draw(&mut self, ui: &mut Ui) {
        let (logo, waiting) = self.offer_hero(&mut ui.art, ui.now, reduced());
        if waiting { ui.wake() }
        self.back.draw(ui);
        ui.art.finish_focus();
        if self.data.rows.is_empty() {
            if let Some(empty) = &self.data.empty {
                centred(&cut(&empty.title, 1400.0, face(32, 600)), 960.0, 448.0, face(32, 600), TEXT);
                let retry = tr(K::CommonRetry, "Retry");
                let settings = tr(K::NavSettings, "Settings");
                let labels = if empty.settings { &[retry, settings][..] } else { &[retry][..] };
                let rtl = crate::localize::active().rtl();
                for (n, label) in labels.iter().enumerate() {
                    let x = if empty.settings {
                        708.0 + 264.0 * (if rtl { 1 - n } else { n }) as f32
                    } else { 840.0 };
                    let on = n == self.row && !ui.away;
                    let ink = if on { rgb(17, 18, 20) } else { TEXT };
                    fill(x, 528.0, 240.0, 64.0, 32.0, if on { TEXT } else { white(0.10) });
                    control_centre(label, x + 120.0, 545.0, 208.0, 24, 600, ink);
                    spot(x, 528.0, 240.0, 64.0, (253, n));
                }
            }
            return
        }
        if ui.admit() { self.hero(ui, logo); }
        self.rows(ui);
        if self.warm_neighbours(&mut ui.art, ui.now, ui.away) { ui.wake() }
    }
    fn keep_art(&self, saved: &mut PageArt, now: Instant) {
        saved.retain(|url, w, h, fit| match fit {
            Fit::Home => url == self.art_url() || (self.back.wanted() == self.art_url()
                && self.data.rows.iter().flat_map(|row| &row.cards).any(|card|
                    card.hero.as_ref().and_then(|hero| hero.backdrop.as_deref()) == Some(url))),
            Fit::Whole => self.focused_logo() == url || self.shown.as_ref().and_then(|hero| hero.logo.as_deref()) == Some(url),
            Fit::Cover => {
                let mut top = BAND + HEAD - self.band.px(now);
                for (r, row) in self.data.rows.iter().enumerate() {
                    let (width, height, step, _) = shape(row.wide, self.data.poster_size);
                    let y = top;
                    if y >= 1080.0 { break }
                    top += height + BELOW + HEAD;
                    if y + height <= 576.0 || (w, h) != (width as u32, height as u32) { continue }
                    let from = LEFT - self.slides[r].sample(now, r == self.row).round();
                    if visible_cards(from, width, step, row.cards.len()).any(|n| {
                        let x = from + n as f32 * step;
                        x < 1920.0 && x + width > 0.0 && row.cards[n].image.as_deref() == Some(url)
                    }) { return true }
                }
                false
            }
            _ => false,
        });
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
        Row { id: None, title: "r".into(), wide, explore: None, cards: (0..cards).map(|n| crate::view::Card { library: None, episode: false, id: n.to_string(), open: ("film".into(), n.to_string()), title: String::new(), meta: String::new(), image: None, media_badge: None, progress: 0.0, watched: false, logo: None, hero: None, hold: None }).collect() }
    }
    fn artwork_page(now: Instant) -> Page {
        let mut titles = row(4, false);
        for (n, card) in titles.cards.iter_mut().enumerate() {
            card.hero = Some(Hero {
                title: n.to_string(), logo: Some(format!("logo{n}")), chip: String::new(),
                parts: vec![], overview: n.to_string(), backdrop: Some(format!("image{n}")), left: None,
            });
        }
        Page::new(Rails { rows: vec![titles], ..Default::default() }, now)
    }

    #[test]
    fn home_keeps_the_old_title_until_both_land_or_the_deadline() {
        use crate::pictures::Pictures;
        for (logo_at, picture_at) in [(0u64, 0u64), (130, 0), (400, 0), (0, 400), (400, 600), (2500, 9999)] {
            let start = Instant::now();
            let at = |ms| start + Duration::from_millis(ms);
            let mut page = artwork_page(start);
            let mut art = Pictures::fixture();
            art.seed("logo0", 880, 162, Fit::Whole, Some(1), start);
            art.seed("image0", backdrop::W, backdrop::H, Fit::Home, Some(1), start);
            assert_eq!(page.offer_hero(&mut art, start, false).0.unwrap().tex, 1);
            page.key(crate::Key::Right, at(500));
            let go = logo_at.max(picture_at).min(200);
            let swap = go.max(picture_at);
            let mut frames = vec![0, 199, 200, 400, 599, 600, 1999, 2000, 2500];
            frames.extend([go.saturating_sub(1), go, logo_at, swap, swap + 45, swap + 90, swap + 135, swap + 180]);
            frames.sort_unstable();
            frames.dedup();
            let (mut logo_seeded, mut picture_seeded) = (false, false);
            for ms in frames {
                let now = at(500 + ms);
                if ms >= logo_at && !logo_seeded {
                    art.seed("logo1", 880, 162, Fit::Whole, Some(2), now);
                    logo_seeded = true;
                }
                if ms >= picture_at && !picture_seeded {
                    art.seed("image1", backdrop::W, backdrop::H, Fit::Home, Some(2), now);
                    picture_seeded = true;
                }
                let (logo, _) = page.offer_hero(&mut art, now, false);
                let newer = ms >= go;
                let shown = page.shown.as_ref().unwrap();
                assert_eq!(shown.title, if newer { "1" } else { "0" }, "at {ms}");
                assert_eq!(shown.overview, shown.title);
                assert_eq!(logo.map(|p| p.tex), if !newer { Some(1) } else if ms >= logo_at { Some(2) } else { None });
                assert!(logo.is_some() || !shown.title.is_empty());
                let elapsed = ms.saturating_sub(swap);
                let t = (elapsed as f32 / 180.0).min(1.0);
                assert!((page.back.opacity("image1") - t * t * (3.0 - 2.0 * t)).abs() <= 0.01);
                if ms < swap { assert_eq!(page.back.opacity("image0"), 1.0); }
            }
        }
    }

    #[test]
    fn home_quick_presses_keep_the_displayed_title_until_the_last_rest() {
        use crate::pictures::Pictures;
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut page = artwork_page(start);
        let mut art = Pictures::fixture();
        for n in 0..4 {
            art.seed(&format!("logo{n}"), 880, 162, Fit::Whole, Some(n), start);
            art.seed(&format!("image{n}"), backdrop::W, backdrop::H, Fit::Home, Some(n), start);
        }
        page.offer_hero(&mut art, start, false);
        for (press, shown) in [(500, 1), (600, 1), (700, 1)] {
            page.key(crate::Key::Right, at(press));
            assert_eq!(page.offer_hero(&mut art, at(press), false).0.unwrap().tex, shown);
        }
        assert_eq!(page.offer_hero(&mut art, at(849), false).0.unwrap().tex, 1);
        assert_eq!(page.offer_hero(&mut art, at(850), false).0.unwrap().tex, 3);
    }

    #[test]
    fn home_refilled_rows_show_the_title_when_the_previous_selection_is_gone() {
        let start = Instant::now();
        let mut page = artwork_page(start);
        let mut art = crate::pictures::Pictures::fixture();
        page.offer_hero(&mut art, start, false);
        assert!(page.shown.is_some());

        let empty = start + Duration::from_secs(1);
        let _ = page.renew_front(Data::Rails(Rails::default()), empty);
        page.offer_hero(&mut art, empty + TOGETHER, false);
        assert!(page.shown.is_none());

        let refilled = empty + Duration::from_secs(1);
        let _ = page.renew_front(Data::Rails(artwork_page(refilled).data), refilled);
        let (logo, waiting) = page.offer_hero(&mut art, refilled, false);
        assert!(logo.is_none() && waiting);
        assert_eq!(page.shown.as_ref().map(|hero| hero.title.as_str()), Some("0"));
    }

    #[test]
    fn home_warms_both_neighbours_only_after_resting() {
        use crate::pictures::Pictures;
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut page = artwork_page(start);
        let mut art = Pictures::fixture();
        page.first_frame = false;
        page.key(crate::Key::Right, start);
        art.seed("image1", backdrop::W, backdrop::H, Fit::Home, Some(0), start);
        page.warm_neighbours(&mut art, at(149), false);
        assert!(!art.requested("logo2", 880, 162, Fit::Whole));
        assert!(!art.requested("logo0", 880, 162, Fit::Whole));
        page.warm_neighbours(&mut art, at(150), false);
        assert!(art.requested("image2", backdrop::W, backdrop::H, Fit::Home));
        art.seed("image2", backdrop::W, backdrop::H, Fit::Home, Some(0), at(160));
        page.warm_neighbours(&mut art, at(160), false);
        assert!(art.requested("logo2", 880, 162, Fit::Whole));
        art.seed("logo2", 880, 162, Fit::Whole, Some(0), at(170));
        page.warm_neighbours(&mut art, at(170), false);
        assert!(art.requested("logo0", 880, 162, Fit::Whole));
        page.key(crate::Key::Right, at(180));
        page.offer_hero(&mut art, at(180), false);
        assert!(!art.requested("logo0", 880, 162, Fit::Whole));
    }

    fn logo_rail(prefix: &str, count: usize) -> Row {
        let mut rail = row(count, false);
        for (n, card) in rail.cards.iter_mut().enumerate() {
            card.hero = Some(Hero {
                title: n.to_string(), logo: Some(format!("{prefix}{n}")), chip: String::new(),
                parts: vec![], overview: String::new(), backdrop: None, left: None,
            });
        }
        rail
    }

    #[test]
    fn home_warms_the_initial_right_backdrop_and_keeps_the_200_ms_rule() {
        use crate::pictures::Pictures;
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut page = artwork_page(start);
        let mut art = Pictures::fixture();
        art.seed("logo0", 880, 162, Fit::Whole, Some(1), start);
        art.seed("image0", backdrop::W, backdrop::H, Fit::Home, Some(1), start);
        page.offer_hero(&mut art, start, false);
        page.warm_neighbours(&mut art, at(149), false);
        assert!(!art.requested("image1", backdrop::W, backdrop::H, Fit::Home));
        page.warm_neighbours(&mut art, at(150), false);
        assert!(art.requested("image1", backdrop::W, backdrop::H, Fit::Home));
        art.seed("image1", backdrop::W, backdrop::H, Fit::Home, Some(2), at(240));
        page.warm_neighbours(&mut art, at(240), false);
        art.seed("logo1", 880, 162, Fit::Whole, Some(2), at(320));
        page.key(crate::Key::Right, at(500));
        assert_eq!(page.offer_hero(&mut art, at(500), false).0.unwrap().tex, 2);
    }

    #[test]
    fn home_warms_three_ahead_and_remembered_rows_in_idle_order() {
        use crate::{pictures::Pictures, Key};
        let now = Instant::now();
        let at = |ms| now + Duration::from_millis(ms);
        let mut down = logo_rail("down", 3);
        down.explore = Some(("grid".into(), "fixture".into()));
        let mut page = Page::new(Rails { rows: vec![logo_rail("up", 3), logo_rail("card", 7), down],
            ..Default::default() }, now);
        page.row = 1;
        page.cols = vec![1, 2, 3];
        page.direction = Some(Key::Right);
        let mut art = Pictures::fixture();
        let order = ["card3", "card1", "down2", "card4", "card5", "up1"];

        page.warm_neighbours(&mut art, at(149), false);
        assert!(order.iter().all(|url| !art.requested(url, 880, 162, Fit::Whole)));
        art.get("visible", 176, 264, Fit::Cover, at(150));
        page.warm_neighbours(&mut art, at(150), false);
        assert!(order.iter().all(|url| !art.requested(url, 880, 162, Fit::Whole)));
        art.seed("visible", 176, 264, Fit::Cover, Some(0), at(160));

        for (i, url) in order.into_iter().enumerate() {
            let frame = at(160 + i as u64);
            page.warm_neighbours(&mut art, frame, false);
            assert!(art.requested(url, 880, 162, Fit::Whole), "expected warm logo {url}");
            assert!(order[i + 1..].iter().all(|url| !art.requested(url, 880, 162, Fit::Whole)));
            art.seed(url, 880, 162, Fit::Whole, Some(0), frame);
        }
        page.key(Key::Down, at(500));
        assert_eq!(page.focused_logo(), "down2", "Explore all keeps the last card");
        page.key(Key::Up, at(800));
        assert_eq!(page.focused_logo(), "card2");
        page.key(Key::Up, at(1100));
        assert_eq!(page.focused_logo(), "up1");
    }

    #[test]
    fn home_row_edges_skip_missing_logos_and_drop_old_work() {
        use crate::{pictures::Pictures, Key};
        let now = Instant::now();
        let at = |ms| now + Duration::from_millis(ms);
        let mut no_art = row(1, false);
        no_art.cards[0].hero = None;
        let top = logo_rail("top", 1);
        let bottom = logo_rail("bottom", 2);
        let mut page = Page::new(Rails { rows: vec![top, no_art, bottom], ..Default::default() }, now);
        let mut art = Pictures::fixture();
        page.warm_neighbours(&mut art, at(150), false);
        // No Up from the top, and Down's row has no logo.
        assert!(!art.requested("bottom0", 880, 162, Fit::Whole));
        assert_eq!(art.held(), (0, 0));
        page.key(Key::Down, at(500));
        page.key(Key::Down, at(590));
        page.warm_neighbours(&mut art, at(739), false);
        assert!(!art.requested("bottom1", 880, 162, Fit::Whole));
        page.warm_neighbours(&mut art, at(740), false);
        assert!(art.requested("bottom1", 880, 162, Fit::Whole));
        assert!(!art.requested("top0", 880, 162, Fit::Whole));
        page.key(Key::Up, at(800));
        page.offer_hero(&mut art, at(800), false);
        page.key(Key::Up, at(890));
        page.offer_hero(&mut art, at(890), false);
        assert!(!art.requested("bottom1", 880, 162, Fit::Whole));
        art.seed("top0", 880, 162, Fit::Whole, Some(0), at(891));
        // A pending row logo is retired on exit and on a viewer reset.
        page.key(Key::Down, at(1100));
        page.warm_neighbours(&mut art, at(1250), false);
        assert!(art.requested("bottom0", 880, 162, Fit::Whole));
        art.leave_home();
        assert!(!art.requested("bottom0", 880, 162, Fit::Whole));
        assert!(art.warm_logo("bottom0"));
        art.reset_viewer();
        assert!(!art.requested("bottom0", 880, 162, Fit::Whole));
    }

    #[test]
    fn home_warms_downs_picture_after_all_logos() {
        use crate::{pictures::Pictures, Key};
        let now = Instant::now();
        let at = |ms| now + Duration::from_millis(ms);
        let mut page = artwork_page(now);
        let mut down = logo_rail("down", 1);
        down.cards[0].hero.as_mut().unwrap().backdrop = Some("down-picture".into());
        page.data.rows.push(down);
        page.cols.push(0);
        page.slides.push(Move::at(0.0));
        let mut art = Pictures::fixture();
        art.seed("logo0", 880, 162, Fit::Whole, Some(1), now);
        art.seed("image0", backdrop::W, backdrop::H, Fit::Home, Some(1), now);
        art.seed("image1", backdrop::W, backdrop::H, Fit::Home, Some(0), now);
        page.offer_hero(&mut art, now, false);
        for (i, url) in ["logo1", "down0", "logo2", "logo3"].into_iter().enumerate() {
            let frame = at(150 + i as u64);
            page.warm_neighbours(&mut art, frame, false);
            assert!(art.requested(url, 880, 162, Fit::Whole));
            assert!(!art.requested("down-picture", backdrop::W, backdrop::H, Fit::Home));
            art.seed(url, 880, 162, Fit::Whole, Some(2), frame);
        }
        page.warm_neighbours(&mut art, at(160), false);
        assert!(art.requested("down-picture", backdrop::W, backdrop::H, Fit::Home));
        art.seed("down-picture", backdrop::W, backdrop::H, Fit::Home, Some(2), at(300));

        page.key(Key::Down, at(500));
        assert_eq!(page.offer_hero(&mut art, at(669), false).0.unwrap().tex, 1);
        assert_eq!(page.offer_hero(&mut art, at(670), false).0.unwrap().tex, 2);
    }

    #[test]
    fn home_warms_the_right_picture_after_down_only_when_the_current_picture_is_ready() {
        use crate::{pictures::Pictures, Key};
        let now = Instant::now();
        let at = |ms| now + Duration::from_millis(ms);
        let mut page = artwork_page(now);
        let mut down = logo_rail("down", 2);
        for (n, card) in down.cards.iter_mut().enumerate() {
            card.hero.as_mut().unwrap().backdrop = Some(format!("down-picture{n}"));
        }
        page.data.rows.push(down);
        page.cols.push(0);
        page.slides.push(Move::at(0.0));
        let mut art = Pictures::fixture();
        page.key(Key::Down, now);
        page.warm_neighbours(&mut art, at(150), false);
        assert!(!art.requested("down-picture1", backdrop::W, backdrop::H, Fit::Home));
        art.seed("down-picture0", backdrop::W, backdrop::H, Fit::Home, Some(1), at(190));
        art.seed("down0", 880, 162, Fit::Whole, Some(1), at(190));
        art.seed("down1", 880, 162, Fit::Whole, Some(2), at(190));
        page.offer_hero(&mut art, at(190), false);
        page.warm_neighbours(&mut art, at(350), false);
        assert!(art.requested("down-picture1", backdrop::W, backdrop::H, Fit::Home));
        art.seed("down-picture1", backdrop::W, backdrop::H, Fit::Home, Some(2), at(450));

        page.key(Key::Right, at(600));
        assert_eq!(page.offer_hero(&mut art, at(600), false).0.unwrap().tex, 2);
    }

    #[test]
    fn home_failure_reduced_motion_and_back_are_full_strength() {
        use crate::pictures::{PageArt, Pictures};
        let now = Instant::now();
        let mut page = artwork_page(now);
        let mut art = Pictures::fixture();
        art.seed("logo0", 880, 162, Fit::Whole, Some(1), now);
        art.seed("image0", backdrop::W, backdrop::H, Fit::Home, Some(1), now);
        page.offer_hero(&mut art, now, false);
        let moved = now + Duration::from_secs(1);
        art.seed("logo1", 880, 162, Fit::Whole, None, moved);
        art.seed("image1", backdrop::W, backdrop::H, Fit::Home, Some(2), moved);
        page.key(crate::Key::Right, moved);
        assert!(page.offer_hero(&mut art, moved, true).0.is_none());
        assert_eq!(page.shown.as_ref().unwrap().title, "1");
        assert_eq!(page.back.opacity("image1"), 1.0);
        let moved = moved + Duration::from_secs(1);
        art.seed("logo2", 880, 162, Fit::Whole, Some(3), moved);
        art.seed("image2", backdrop::W, backdrop::H, Fit::Home, None, moved);
        page.key(crate::Key::Right, moved);
        assert_eq!(page.offer_hero(&mut art, moved, false).0.unwrap().tex, 3);
        assert_eq!(page.back.opacity("image1"), 0.0);
        let again = moved + Duration::from_secs(1);
        art.start_page(Some(&PageArt::default()));
        assert_eq!(page.offer_hero(&mut art, again, false).0.unwrap().tex, 3);
    }

    #[test]
    fn refreshing_the_same_displayed_title_replaces_its_words_and_layout() {
        let now = Instant::now();
        let mut page = artwork_page(now);
        page.first_frame = false;
        page.pending = false;
        page.show_hero();
        page.layout = Some(HeroLayout { lines: vec!["Before".into()], heading: None });
        let mut data = page.data.clone();
        data.rows[0].cards[0].hero.as_mut().unwrap().overview = "After".into();
        assert!(page.take(data, now));
        assert_eq!(page.shown.as_ref().unwrap().overview, "After");
        assert!(page.layout.is_none());
        assert!(!page.pending);
    }

    #[test]
    fn title_words_keep_the_same_position_with_or_without_a_logo() {
        for lines in 0..=2 {
            let words = (title_top(lines) + TITLE_HEIGHT + 12.0).round();
            assert!(words + 30.0 + 12.0 + lines as f32 * 29.0 <= 520.0);
        }
    }

    #[test]
    fn visible_cards_preserve_edge_prefetch_and_focus_on_long_rails() {
        for wide in [false, true] {
            let (w, _, step, _) = shape(wide,PosterSize::Standard);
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
        let mut p = Page::new(Rails { rows: vec![row(3, true)], ..Default::default() }, now);
        assert_eq!(p.key(crate::Key::Right, now), Did::Moved);
        let mut moved = row(3, true);
        moved.cards.remove(0);
        assert!(p.take(Rails { rows: vec![moved], ..Default::default() }, now));
        assert_eq!(p.cols[0], 0);
        let mut removed = row(3, true);
        removed.cards.drain(..2);
        assert!(!p.take(Rails { rows: vec![removed], ..Default::default() }, now));
        assert_eq!(p.cols[0], 0);
    }
    #[test]
    fn nothing_moves_under_the_pointer_until_an_arrow_does() {
        let now = Instant::now();
        let rows = || vec![row(20, true), Row { title: "s".into(), ..row(20, false) }];
        let mut p = Page::new(Rails { rows: rows(), ..Default::default() }, now);
        assert_eq!(p.point((1, 7), true, now), Did::Moved);
        assert!(matches!(p.key(crate::Key::Ok, now), Did::Title((_, id), None, None) if id == "7"));
        p.renew(Data::Rails(Rails { rows: rows(), ..Default::default() }), now);
        assert_eq!((p.row, p.cols[1], p.band.to, p.slides[1].to), (1, 7, 0.0, 0.0));
        p.key(crate::Key::Right, now);
        assert_eq!((p.band.to, p.slides[1].to), (p.top(1), slide(&p.data.rows[1], 8, p.data.poster_size)));
    }
    #[test]
    fn a_card_that_goes_leaves_the_focus_beside_it_and_one_that_comes_back_doesnt_take_it() {
        let now = Instant::now();
        let without = |gone: &[&str]| { let mut r = Row { explore: Some(("grid".into(), "x".into())), ..row(4, true) }; r.cards.retain(|c| !gone.contains(&c.id.as_str())); vec![r, Row { title: "s".into(), ..row(2, false) }] };
        let mut p = Page::new(Rails { rows: without(&[]), ..Default::default() }, now);
        let id = |p: &Page| p.data.rows[p.row].cards[p.cols[p.row]].id.clone();
        for _ in 0..3 { p.key(crate::Key::Right, now); }
        p.renew(Data::Rails(Rails { rows: without(&["3"]), ..Default::default() }), now);
        assert_eq!(id(&p), "2");
        p.key(crate::Key::Left, now);
        p.renew(Data::Rails(Rails { rows: without(&["3", "1"]), ..Default::default() }), now);
        assert_eq!(id(&p), "2");
        p.renew(Data::Rails(Rails { rows: without(&["3"]), ..Default::default() }), now);
        assert_eq!(id(&p), "2");
        p.key(crate::Key::Down, now);
        p.renew(Data::Rails(Rails { rows: without(&[]).split_off(1), ..Default::default() }), now);
        assert_eq!((p.row, id(&p).as_str()), (0, "0"));
    }
    #[test]
    fn a_card_before_the_selection_can_leave_without_changing_the_remote_target() {
        let now = Instant::now();
        for refill in [false, true] {
            let mut page = Page::new(Rails { rows: vec![row(3, true)], ..Default::default() }, now);
            page.key(crate::Key::Right, now);
            let mut remaining = row(if refill { 4 } else { 3 }, true);
            remaining.cards.remove(0);
            page.renew(Data::Rails(Rails { rows: vec![remaining], ..Default::default() }), now);
            assert!(matches!(page.key(crate::Key::Ok, now), Did::Title((_, id), None, None) if id == "1"));
        }
    }

    #[test]
    fn a_pointer_stays_at_the_same_position_as_the_row_shrinks() {
        let now = Instant::now();
        let mut page = Page::new(Rails { rows: vec![row(3, true)], ..Default::default() }, now);
        page.point((0, 1), true, now);
        let mut remaining = row(3, true);
        remaining.cards.remove(0);
        page.renew(Data::Rails(Rails { rows: vec![remaining], ..Default::default() }), now);
        assert!(matches!(page.key(crate::Key::Ok, now), Did::Title((_, id), None, None) if id == "2"));
    }

    #[test]
    fn a_row_stands_still_at_its_ends_and_centres_between() {
        let r = row(20, false);
        assert_eq!(slide(&r, 0, PosterSize::Standard), 0.0);
        assert_eq!(slide(&r, 8, PosterSize::Standard), 8.0 * 216.0 + 88.0 - 872.0);
        assert_eq!(slide(&r, 19, PosterSize::Standard), slide(&r, 18, PosterSize::Standard));
        assert_eq!(slide(&row(3, true), 2, PosterSize::Standard), 0.0);
    }
    #[test]
    fn row_steps_and_pointer_do_not_predict_horizontal_art() {
        let now = Instant::now();
        let mut p = Page::new(Rails { rows: vec![row(2, true), row(2, false)], ..Default::default() }, now);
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
        let mut p = Page::new(Rails { rows: vec![row(2,true),row(2,true),row(2,true)], ..Default::default() }, now);
        assert!(p.key(Key::Down, now).moves_focus());
        assert!(p.key(Key::Down, now).moves_focus());
        let y = |at| BAND + HEAD + p.top(p.row) - p.band.px(at);
        assert!(y(now) >= 1080.0);
        assert_eq!(y(now + std::time::Duration::from_millis(170)), BAND + HEAD);
    }

    #[test]
    fn keys_move_the_focus_and_each_row_keeps_its_card() {
        let now = Instant::now();
        let mut p = Page::new(Rails { rows: vec![row(3, true), row(4, false)], ..Default::default() }, now);
        for k in [crate::Key::Right, crate::Key::Right, crate::Key::Right, crate::Key::Down, crate::Key::Right, crate::Key::Up] { p.key(k, now); }
        assert_eq!((p.row, p.cols.clone()), (0, vec![2, 1]));
        assert!(matches!(p.key(crate::Key::Ok, now), Did::Title((_, id), None, None) if id == "2"));
    }

    #[test]
    fn home_followup_reordered_watched_repaint_keeps_the_current_remote_target() {
        let now = Instant::now();
        let recent = || Row { title: "Recent".into(), ..row(4, false) };
        let mut page = Page::new(Rails { rows: vec![row(2, true), recent()], ..Default::default() }, now);
        page.key(crate::Key::Down, now);
        page.key(crate::Key::Right, now);
        page.key(crate::Key::Right, now);
        let mut changed = recent();
        changed.cards[0].watched = true;
        changed.cards[2].watched = true;
        changed.cards.remove(1);
        page.renew(Data::Rails(Rails { rows: vec![changed, row(2, true)], ..Default::default() }), now);
        assert_eq!((page.row, page.cols[0]), (0, 1));
        assert!(matches!(page.key(crate::Key::Ok, now), Did::Title((_, id), None, None) if id == "2"));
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
    fn empty_home_direction_follows_locale_and_rows_restore_first_card() {
        let now = Instant::now();
        for (locale, toward_settings, toward_retry) in [
            ("de", crate::Key::Right, crate::Key::Left),
            ("ar", crate::Key::Left, crate::Key::Right),
        ] {
            crate::localize::set_viewer(Some(crate::localize::Language::resolve_for_test(locale)));
            let mut page = Page::new(Rails { rows:vec![], empty:Some(crate::view::EmptyRails {
                title:"Fixture".into(), settings:true,
            }), ..Default::default() },now);
            assert_eq!(page.key(toward_settings, now), Did::Moved);
            assert_eq!(page.key(crate::Key::Ok, now), Did::Call(Action::new("openSettings")));
            assert_eq!(page.key(toward_retry, now), Did::Moved);
            assert_eq!(page.key(crate::Key::Ok, now), Did::Call(Action::new("railsRetry")));
            assert_eq!(page.key(toward_settings, now), Did::Moved);
            page.take(rail_frame("home",&[("a","One",&["first"]),("b","Two",&["second"])]),now);
            assert_eq!(page.key(crate::Key::Ok, now), Did::Title(("film".into(), "first".into()), None, None));
        }
        crate::localize::set_viewer(None);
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
        assert_eq!(page.key(crate::Key::Ok, now), Did::Title(("film".into(), "b".into()), None, None));
        assert_eq!(page.key(crate::Key::Down, now), Did::Moved);
        assert_eq!(page.key(crate::Key::Ok, now), Did::Title(("film".into(), "a".into()), None, None));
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
        assert_eq!(page.key(crate::Key::Ok, now), Did::Title(("film".into(), "z".into()), None, None));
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
        assert_eq!(page.key(crate::Key::Ok, now), Did::Title(("film".into(), "x".into()), None, None));
    }
}

