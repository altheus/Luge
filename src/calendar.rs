//! The release calendar (`src/runtime/calendar.rs`): a filter, a week, the releases of one day. Places are the web app's (`web/cal*.json`).
use crate::action::Action;
use crate::draw::*;
use crate::pages::{Did, Screen};
use crate::view::{Calendar, Data};
use crate::Key;
use std::time::Instant;

const DARK: Ink = rgb(8, 9, 10);
const COLUMNS: usize = 6;
const LEFT: f32 = 88.0;
const STEP: f32 = 296.0;
const SIZE: (f32, f32) = (256.0, 384.0);
/// The first row of cards, and under a card's top what is said of its release.
const FIRST: f32 = 451.0;
const MARKS: f32 = 494.0;
/// The days, between the two arrows; the button back to today is after them.
const DAY: f32 = 158.0;
const DAYS: f32 = 182.0;
const BACK: usize = 0;
const ON: usize = 8;
const TODAY: usize = 9;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Zone { Filters, Week, /** The cards, or Try Again in their place. */ Cards }

/// Where the pointer is: Try Again is where the cards would be.
const FILTER: u8 = 0;
const WEEK: u8 = 1;
const CARD: u8 = 2;

pub struct Page {
    data: Calendar,
    zone: Zone,
    filter: usize,
    /// In the week: the arrow back, the seven days, the arrow on, Today.
    week: usize,
    at: usize,
    /// Today was chosen: its day takes the focus once it is there.
    home: bool,
    scroll: Move,
    /// Where each row of cards stands and where the last one ends, once their marks were measured.
    rows: Vec<f32>,
    /// The pointer chose what has the focus: nothing moves under it.
    pointed: bool,
}
impl Page {
    pub fn new(data: Calendar) -> Page {
        let mut p = Page { zone: Zone::Filters, filter: 0, week: 1, at: 0, home: false, scroll: Move::at(0.0), rows: vec![], pointed: false, data };
        (p.filter, p.week) = (p.chosen(), p.day());
        p
    }
    fn chosen(&self) -> usize { self.data.filters.iter().position(|f| f.on).unwrap_or(0) }
    fn day(&self) -> usize { self.data.days.iter().position(|d| d.on).unwrap_or(0) + 1 }
    fn last(&self) -> usize { if self.data.today { TODAY } else { ON } }
    /// The card under what has the focus in the week.
    fn under(&self) -> usize {
        let mid = match self.week { BACK => 116.0, ON => 1460.0, TODAY => 1558.0, n => DAY + (n - 1) as f32 * DAYS + 84.0 };
        (((mid - LEFT - SIZE.0 / 2.0) / STEP).round().max(0.0) as usize).min(COLUMNS - 1).min(self.data.cards.len().saturating_sub(1))
    }
    fn step(&mut self, key: Key) -> Did {
        let count = self.data.cards.len();
        match (key, self.zone) {
            (Key::Back, _) => return Did::Nothing,
            (Key::Ok, Zone::Filters) => return self.data.filters.get(self.filter).map_or(Did::Nothing, |f| Did::Call(Action::one("calFilter", f.what.as_str()))),
            (Key::Ok, Zone::Week) => return match self.week {
                BACK => Did::Call(Action::one("calWeek", -1)),
                ON => Did::Call(Action::one("calWeek", 1)),
                TODAY => { self.home = true; Did::Call(Action::new("calToday")) }
                n => self.data.days.get(n - 1).map_or(Did::Nothing, |d| Did::Call(Action::one("calDay", d.what.as_str()))),
            },
            (Key::Ok, Zone::Cards) if !self.data.error.is_empty() => return Did::Call(Action::new("calRetry")),
            (Key::Ok, Zone::Cards) => return self.data.cards.get(self.at).map_or(Did::Nothing, |c| Did::tap_card(&c.card)),
            (Key::Up, Zone::Filters) => return Did::Up,
            (Key::Down, Zone::Filters) => { self.zone = Zone::Week; self.week = self.day() }
            (Key::Left, Zone::Filters) if self.filter > 0 => self.filter -= 1,
            (Key::Right, Zone::Filters) if self.filter + 1 < self.data.filters.len() => self.filter += 1,
            (Key::Up, Zone::Week) => { self.zone = Zone::Filters; self.filter = self.chosen() }
            (Key::Down, Zone::Week) if count > 0 || !self.data.error.is_empty() => { self.at = self.under(); self.zone = Zone::Cards }
            (Key::Left, Zone::Week) if self.week > 0 => self.week -= 1,
            (Key::Right, Zone::Week) if self.week < self.last() => self.week += 1,
            (Key::Up, Zone::Cards) if self.at >= COLUMNS => self.at -= COLUMNS,
            (Key::Up, Zone::Cards) => { self.zone = Zone::Week; self.week = self.day() }
            (Key::Down, Zone::Cards) if self.at / COLUMNS + 1 < count.div_ceil(COLUMNS) => self.at = (self.at + COLUMNS).min(count - 1),
            (Key::Left, Zone::Cards) if self.at % COLUMNS > 0 => self.at -= 1,
            (Key::Right, Zone::Cards) if self.at % COLUMNS + 1 < COLUMNS && self.at + 1 < count => self.at += 1,
            _ => return Did::Nothing,
        }
        Did::Moved
    }
    fn follow(&mut self, now: Instant, ms: u64) {
        if self.pointed { return }
        let to = match (self.zone, self.rows.get(self.at / COLUMNS), self.rows.last()) {
            (Zone::Cards, Some(top), Some(end)) => (top - 373.0).min(end + 84.0 - 1080.0).max(0.0),
            _ => 0.0,
        };
        self.scroll.go(to, ms, now);
    }
    /// The rows are as tall as their marks need, so they are only known once there are fonts.
    fn measure(&mut self, now: Instant) {
        if !self.rows.is_empty() || self.data.cards.is_empty() { return }
        let mut y = FIRST;
        for row in self.data.cards.chunks(COLUMNS) {
            self.rows.push(y);
            let lines = row.iter().map(|c| marks(&c.marks).last().map_or(0, |m| m.1 + 1)).max().unwrap_or(0) as f32;
            y += MARKS + (41.0 * lines - 7.0).max(0.0) + 60.0;
        }
        self.rows.push(y - 60.0);
        self.follow(now, 0);
    }
    fn week(&self, ui: &Ui, up: f32) {
        let on = |n: usize| !ui.away && self.zone == Zone::Week && self.week == n;
        for (n, x, sign) in [(BACK, 88.0, "‹"), (ON, 1432.0, "›")] {
            spot(x, 290.0 - up, 56.0, 56.0, (WEEK, n));
            if on(n) { thin_ring(x, 290.0 - up, 56.0, 56.0, 28.0) }
            fill(x, 290.0 - up, 56.0, 56.0, 28.0, if on(n) { TEXT } else { white(0.08) });
            centred(sign, x + 28.0, 298.0 - up, face(32, 400), if on(n) { DARK } else { white(0.7) });
        }
        for (n, d) in self.data.days.iter().enumerate() {
            let (x, y, on) = (DAY + n as f32 * DAYS, 266.0 - up, on(n + 1));
            spot(x, y, 168.0, 104.0, (WEEK, n + 1));
            if on { thin_ring(x, y, 168.0, 104.0, 16.0); fill(x, y, 168.0, 104.0, 16.0, TEXT) } else { framed(x, y, 168.0, 104.0, 16.0, 1.0, 0.1, if d.on { 0.2 } else { 0.043 }) }
            let (ink, dim) = if on { (DARK, [0.0, 0.0, 0.0, 0.68]) } else if d.on { (white(1.0), white(0.8)) } else { (TEXT, GREY) };
            centred(&d.name, x + 84.0, y + 6.0, face(22, 400), ink);
            centred(&d.number, x + 84.0, y + 36.0, face(27, 600), ink);
            centred(&d.count, x + 84.0, y + 73.0, face(22, 400), dim);
        }
        if self.data.today {
            let w = wide("Today", face(22, 600)).ceil() + 48.0;
            spot(1502.0, 290.0 - up, w, 56.0, (WEEK, TODAY));
            if on(TODAY) { thin_ring(1502.0, 290.0 - up, w, 56.0, 28.0) }
            fill(1502.0, 290.0 - up, w, 56.0, 28.0, if on(TODAY) { TEXT } else { white(0.08) });
            put("Today", 1526.0, 305.0 - up, face(22, 600), if on(TODAY) { DARK } else { white(0.82) });
        }
        put(&self.data.month, 1832.0 - wide(&self.data.month, face(22, 600)).ceil(), 305.0 - up, face(22, 600), white(0.6));
    }
}
/// Where each mark stands under its card: from the left, its line, its width.
fn marks(words: &[String]) -> Vec<(f32, usize, f32)> {
    let (mut x, mut line, mut all) = (0.0, 0, vec![]);
    for word in words {
        let w = (wide(word, face(22, 400)).ceil() + 16.0).min(SIZE.0);
        if x > 0.0 && x + w > SIZE.0 { x = 0.0; line += 1 }
        all.push((x, line, w));
        x += w + 7.0;
    }
    all
}

impl Screen for Page {
    fn key(&mut self, key: Key, now: Instant) -> Did {
        self.pointed &= key == Key::Ok;
        let did = self.step(key);
        self.follow(now, 170);
        did
    }
    fn point(&mut self, (part, n): Spot, _: bool, _: Instant) -> Did {
        match part { FILTER => (self.zone, self.filter) = (Zone::Filters, n), WEEK => (self.zone, self.week) = (Zone::Week, n), _ => (self.zone, self.at) = (Zone::Cards, n) }
        self.pointed = true;
        Did::Moved
    }
    fn moving(&self, now: Instant) -> bool { self.scroll.moving(now) }
    fn renew(&mut self, data: Data, now: Instant) {
        let Data::Calendar(data) = data else { return };
        let (was, failed) = (self.data.cards.get(self.at).map(|c| c.card.id.clone()), !self.data.error.is_empty());
        self.data = *data;
        self.rows.clear();
        let cards = &self.data.cards;
        self.at = was.and_then(|id| cards.iter().position(|c| c.card.id == id)).unwrap_or(self.at).min(cards.len().saturating_sub(1));
        if self.home && self.data.days.iter().any(|d| d.on) { (self.home, self.week) = (false, self.day()) }
        self.week = self.week.min(self.last());
        // Try Again takes the focus, and what it brought has it afterwards.
        if !self.data.error.is_empty() { if !failed { self.zone = Zone::Cards } } else if self.zone == Zone::Cards && self.data.cards.is_empty() { self.zone = Zone::Week; self.week = self.day() }
        if self.zone != Zone::Cards { self.follow(now, 0) }
    }
    fn draw(&mut self, ui: &mut Ui) {
        self.measure(ui.now);
        let up = self.scroll.px(ui.now);
        clip(0.0, 144.0, 1920.0, 936.0);
        capsule(&self.data.filters, 88.0, 188.0 - up, (!ui.away && self.zone == Zone::Filters).then_some(self.filter), (FILTER, 0));
        self.week(ui, up);
        put(&self.data.heading, 88.0, 402.0 - up, face(24, 600), TEXT);
        for (n, c) in self.data.cards.iter().enumerate() {
            let (x, y) = (LEFT + (n % COLUMNS) as f32 * STEP, self.rows[n / COLUMNS] - up);
            if y > 1080.0 || y + 700.0 < 0.0 { continue }
            spot(x, y, SIZE.0, MARKS, (CARD, n));
            card(ui, (CARD, n), &c.card, x, y, SIZE, (8.0, 12.0), !ui.away && self.zone == Zone::Cards && n == self.at);
            for (word, (mx, line, w)) in c.marks.iter().zip(marks(&c.marks)) {
                let my = y + MARKS + line as f32 * 41.0;
                fill(x + mx, my, w, 34.0, 17.0, white(0.08));
                put(&cut(word, w - 16.0, face(22, 400)), x + mx + 8.0, my + 4.0, face(22, 400), GREY);
            }
        }
        unclip();
        let d = &self.data;
        if !d.error.is_empty() {
            centred("Couldn't load the release calendar", 961.0, 450.0, face(27, 600), TEXT);
            centred(&cut(&d.error, 1500.0, face(24, 400)), 961.0, 493.0, face(24, 400), GREY);
            let on = !ui.away && self.zone == Zone::Cards;
            spot(840.0, 554.0, 240.0, 54.0, (CARD, 0));
            fill(840.0, 554.0, 240.0, 54.0, 27.0, if on { TEXT } else { rgb(27, 28, 30) });
            centred(if d.busy { "Trying again…" } else { "Try Again" }, 961.0, 568.0, face(22, 600), if on { DARK } else { TEXT });
        } else if d.busy { centred("Loading release calendar", 960.0, 497.0, face(22, 400), GREY) } else if d.cards.is_empty() {
            centred("No releases for this day", 960.0, 461.0, face(22, 600), TEXT);
            centred("Choose another day or calendar filter.", 961.0, 497.0, face(22, 400), GREY);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::{Card, Day, Release, Tab};
    fn data(cards: usize, today: bool) -> Calendar {
        let tab = |what: &str, on| Tab { what: what.into(), label: what.into(), on };
        let day = |n: usize| Day { what: format!("d{n}"), name: String::new(), number: n.to_string(), count: String::new(), on: n == 4 };
        let release = |n: usize| Release { card: Card { library: None, episode: false, id: n.to_string(), open: ("film".into(), n.to_string()), title: String::new(), meta: String::new(), image: None, media_badge: None, progress: 0.0, watched: false, logo: None, hero: None, hold: None }, marks: vec![] };
        Calendar { filters: vec![tab("following", false), tab("trending", false), tab("all", true)], days: (0..7).map(day).collect(), today, month: String::new(), heading: String::new(), cards: (0..cards).map(release).collect(), busy: false, error: String::new() }
    }
    fn keys(p: &mut Page, keys: &[Key]) -> Did { keys.iter().map(|k| p.key(*k, Instant::now())).last().unwrap() }
    #[test]
    fn week_arrows_send_signed_numbers() {
        let mut p = Page::new(data(0, false));
        p.zone = Zone::Week;
        for (week, by) in [(BACK, -1), (ON, 1)] {
            p.week = week;
            assert_eq!(keys(&mut p, &[Key::Ok]), Did::Call(Action::one("calWeek", by)));
        }
    }

    #[test]
    fn each_row_is_entered_at_what_is_chosen() {
        let mut p = Page::new(data(9, false));
        assert_eq!(keys(&mut p, &[Key::Left, Key::Ok]), Did::Call(Action::one("calFilter", "trending")));
        assert_eq!(keys(&mut p, &[Key::Down, Key::Ok]), Did::Call(Action::one("calDay", "d4")));
        assert_eq!(keys(&mut p, &[Key::Down, Key::Ok]), Did::Title(("film".into(), "3".into()), None, None), "the card under Friday");
        assert_eq!(keys(&mut p, &[Key::Down, Key::Ok]), Did::Title(("film".into(), "8".into()), None, None), "a short last row");
        assert_eq!(keys(&mut p, &[Key::Up, Key::Up, Key::Up]), Did::Moved);
        assert_eq!((p.zone, p.filter), (Zone::Filters, 2));
        assert_eq!(keys(&mut p, &[Key::Up]), Did::Up);
    }
    #[test]
    fn today_goes_away_with_its_own_press_and_leaves_the_focus_on_its_day() {
        let mut p = Page::new(data(0, true));
        keys(&mut p, &[Key::Down]);
        assert_eq!(keys(&mut p, &[Key::Right; 9]), Did::Nothing);
        assert_eq!(keys(&mut p, &[Key::Ok]), Did::Call(Action::new("calToday")));
        p.renew(Data::Calendar(Box::new(data(0, false))), Instant::now());
        assert_eq!(p.week, 5);
        assert_eq!(keys(&mut p, &[Key::Down]), Did::Nothing, "nothing is under an empty day");
    }
    #[test]
    fn a_failed_week_offers_to_try_again_and_the_cards_have_the_focus_after() {
        let mut p = Page::new(data(9, false));
        let failed = || Data::Calendar(Box::new(Calendar { error: "no".into(), ..data(0, false) }));
        p.renew(failed(), Instant::now());
        assert_eq!(keys(&mut p, &[Key::Ok]), Did::Call(Action::new("calRetry")));
        keys(&mut p, &[Key::Up]);
        p.renew(failed(), Instant::now());
        assert_eq!(p.zone, Zone::Week, "it doesn't take the focus twice");
        keys(&mut p, &[Key::Down]);
        p.renew(Data::Calendar(Box::new(data(2, false))), Instant::now());
        assert!(matches!(keys(&mut p, &[Key::Ok]), Did::Title(_, None, None)));
    }
}
