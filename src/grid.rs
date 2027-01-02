//! Every wall of posters: a library, a collection, the viewer's lists, a person's titles, Search.
//! Places are the web app's (`web/browse*.json`, `collection*.json`, `watchlist.json`, `search*.json`). The keyboard is this program's own.
use crate::action::Action;
use crate::draw::*;
use crate::localize::{label as tr, Key as K};
use crate::pages::{Did, Screen};
use crate::pictures::{Fit, PageArt};
use crate::start::{cap, near, Act, Box4};
use crate::view::{Data, Grid, Look, PosterSize};
use crate::{voice, Key};
use plx_gfx::gfx;
use std::time::Instant;

const DARK: Ink = rgb(8, 9, 10);
/// Under the bar.
const TOP: f32 = 144.0;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Zone { Field, Keys, Words, Pills, Cards, Letters, Bio, Tabs }
/// Where the pointer is, by the zone's number. What went wrong is where the cards would be.
fn on(zone: Zone, n: usize) -> Spot { (zone as u8, n) }
/// A card's size, the step to the next, the first one's place, the step between rows and how a card grows.
struct Shape { size: (f32, f32), step: f32, x: f32, y: f32, row: f32, grow: Grow }

impl Shape {
    fn row_y(&self, row: usize, up: f32) -> f32 { self.y + row as f32 * self.row - up }

    fn drawn_rows(&self, rows: usize, up: f32) -> std::ops::Range<usize> {
        // Keep the original inclusive warm-up boundaries and their rounding
        // at every scroll position. Search the rows using the same coordinates.
        let start = first_row(rows, |row| self.row_y(row, up) + self.row < -self.row);
        let end = first_row(rows, |row| self.row_y(row, up) <= 1080.0 + self.row);
        start..end
    }
}

fn first_row(rows: usize, mut skip: impl FnMut(usize) -> bool) -> usize {
    let (mut low, mut high) = (0, rows);
    while low < high {
        let middle = low + (high - low) / 2;
        if skip(middle) { low = middle + 1; } else { high = middle; }
    }
    low
}

fn shape(look: Look) -> Shape {
    match look {
        Look::Browse => Shape { size: (240.0, 360.0), step: 280.0, x: 104.0, y: 347.0, row: 510.0, grow: (8.0, 12.0) },
        Look::Collection => Shape { size: (256.0, 384.0), step: 296.0, x: 104.0, y: 340.0, row: 534.0, grow: (8.0, 12.0) },
        Look::Collections => Shape { size: (256.0, 384.0), step: 296.0, x: 88.0, y: 196.0, row: 490.0, grow: (6.0, 9.0) },
        Look::Personal => Shape { size: (256.0, 384.0), step: 296.0, x: 88.0, y: 373.0, row: 534.0, grow: (8.0, 12.0) },
        // Its place is under the person's words: `Page::shape`.
        Look::Person => Shape { size: (256.0, 384.0), step: 296.0, x: 88.0, y: 482.0, row: 534.0, grow: (8.0, 12.0) },
        Look::Search => Shape { size: (266.0, 399.0), step: 294.0, x: 88.0, y: 369.0, row: 529.0, grow: (8.0, 12.0) },
    }
}
const LETTERS: [&str; 4] = ["1234567890", "qwertyuiop", "asdfghjkl'", "zxcvbnm-&."];
/// The keyboard's left edge and top.
const KEYS: (f32, f32) = (555.0, 712.0);

pub struct Page {
    data: Grid,
    zone: Zone,
    at: usize,
    pill: usize,
    letter: usize,
    word: usize,
    key: Act,
    /// What is typed, ahead of what the engine says back.
    typed: String,
    scroll: Move,
    /// How many cards there were when more were asked for.
    wanted: usize,
    barred: bool,
    /// Which of a person's choices, over all rows of them.
    tab: usize,
    /// Nothing was pressed yet: a person's page opens on its choices, however late they come.
    fresh: bool,
    /// A person's words as lines, short and whole, once there are fonts.
    bio: Option<(Vec<String>, Vec<String>)>,
    whole: bool,
    /// How far down in whole words that are taller than the screen.
    read: f32,
    /// The pointer chose what has the focus: nothing moves under it.
    pointed: bool,
    saved_list_focus: Option<String>,
}
impl Page {
    pub fn new(data: Grid, barred: bool) -> Page {
        let zone = if data.look == Look::Search { Zone::Keys }
            else if data.pills.first().is_some_and(|p| p.what == "box-play") { Zone::Pills }
            else { Zone::Cards };
        let mut p = Page { tab: 0, fresh: data.look == Look::Person, bio: None, whole: false, read: 0.0, pointed: false, saved_list_focus: None, zone, at: 0, pill: 0, letter: data.letter, word: 0, key: Act::Type("t".into()), typed: data.query.clone(), scroll: Move::at(0.0), wanted: 0, barred, data };
        p.settle();
        p
    }
    /// A person's page before the first key: on the choice in force, else the first card, else the words.
    fn settle(&mut self) {
        if !self.fresh { return }
        self.zone = self.zones().into_iter().find(|z| *z == Zone::Tabs).unwrap_or(if self.data.cards.is_empty() { Zone::Bio } else { Zone::Cards });
        self.tab = self.chosen();
    }
    fn chosen(&self) -> usize { self.data.tabs.iter().flatten().position(|t| t.on).unwrap_or(0) }
    fn lines(&self) -> &[String] { self.bio.as_ref().map_or(&[], |b| if self.whole { &b.1 } else { &b.0 }) }
    /// The foot of a person's words, and where "Filmography" stands.
    fn heading(&self) -> f32 {
        let Some(p) = &self.data.person else { return 0.0 };
        let words = 103.0 + if p.facts.is_empty() { 0.0 } else { 26.0 } + if self.lines().is_empty() { 0.0 } else { 22.0 + 35.0 * self.lines().len() as f32 };
        words.max(248.0) + 28.0
    }
    fn shape(&self) -> Shape {
        let mut s = shape(self.data.look);
        let scale = self.data.poster_size.scale();
        s.row += (scale - 1.0) * s.size.1;
        s.size = (s.size.0 * scale, s.size.1 * scale);
        s.step *= scale;
        if self.data.look != Look::Person { return s }
        Shape { y: self.heading() + if self.data.tabs.is_empty() { 64.0 } else { 128.0 }, ..s }
    }
    /// The keys are on the screen. They make room while somebody speaks.
    fn typing(&self) -> bool { self.zone == Zone::Keys && !voice::busy() }
    fn boxes(&self) -> Vec<Box4> {
        let b = |x: f32, r: usize, w: f32, act: Act| Box4 { x: KEYS.0 + x, y: KEYS.1 + r as f32 * 68.0, w, h: 58.0, act };
        let mut all: Vec<Box4> = LETTERS.iter().enumerate().flat_map(|(r, line)| line.chars().enumerate().map(move |(c, ch)| b(c as f32 * 82.0, r, 72.0, Act::Type(ch.into())))).collect();
        for (x, w, act) in [(0.0, 318.0, Act::Type(" ".into())), (328.0, 72.0, Act::Mic), (410.0, 113.0, Act::Erase), (533.0, 113.0, Act::Clear), (656.0, 154.0, Act::Go)] { all.push(b(x, 4, w, act)) }
        all
    }
    fn columns(&self) -> usize {
        match self.data.poster_size { PosterSize::Compact => 7, PosterSize::Standard => 6, PosterSize::Large => 5 }
    }
    fn rows(&self) -> usize { self.data.cards.len().div_ceil(self.columns()) }
    /// Where the page stands for the row with the focus: near the middle, as far as the ends allow.
    fn follow(&mut self, now: Instant, ms: u64) {
        if self.pointed { return }
        let s = self.shape();
        let row = self.at / self.columns();
        let to = if self.data.look == Look::Person {
            match self.zone {
                Zone::Cards if row > 0 || s.y + s.size.1 + 90.0 > 1080.0 => {
                    let last = s.y + self.rows().saturating_sub(1) as f32 * s.row;
                    (s.y + row as f32 * s.row - 373.0).min(last + s.size.1 + 122.0 - 996.0).max(0.0)
                }
                Zone::Tabs if self.heading() + 130.0 > 1080.0 => self.heading() - 480.0,
                Zone::Bio => self.read,
                _ => 0.0,
            }
        } else if self.zone != Zone::Cards || row == 0 { 0.0 } else {
            let last = s.y + self.rows().saturating_sub(1) as f32 * s.row;
            (s.y + row as f32 * s.row - 364.0).min(last + s.size.1 + 122.0 - 996.0).max(0.0)
        };
        self.scroll.go(to, ms, now);
    }
    /// The parts of the page from its top down.
    fn zones(&self) -> Vec<Zone> {
        let mut z = vec![];
        if self.data.look == Look::Search { z.push(Zone::Field); if self.typed.is_empty() && !self.data.words.is_empty() { z.push(Zone::Words) } }
        if self.data.person.as_ref().is_some_and(|p| !p.bio.is_empty()) { z.push(Zone::Bio) }
        if !self.data.tabs.is_empty() { z.push(Zone::Tabs) }
        if !self.data.pills.is_empty() { z.push(Zone::Pills) }
        if !self.data.cards.is_empty() || !self.data.error.is_empty() { z.push(Zone::Cards) }
        z
    }
    fn typed(&mut self) -> Did {
        self.data.cards.clear();
        self.data.tabs.clear();
        self.data.more = false;
        self.data.error.clear();
        self.data.awaiting_search = true;
        Did::Call(Action::one("gridType", self.typed.as_str()))
    }
    fn step(&mut self, key: Key) -> Did {
        let zones = self.zones();
        let z = zones.iter().position(|z| *z == self.zone);
        match (key, self.zone) {
            (Key::Back, Zone::Keys) if zones.len() > 1 => self.zone = zones[1],
            (Key::Back, _) => return Did::Nothing,
            (_, Zone::Keys) => return self.keyboard(key, &zones),
            (Key::Ok, Zone::Field) => self.zone = Zone::Keys,
            (Key::Ok, zone) if zone != Zone::Pills && !self.data.error.is_empty() => return Did::Call(Action::new("gridRetry")),
            (Key::Ok, Zone::Words) => {
                let Some(word) = self.data.words.get(self.word) else { self.zone = Zone::Keys; return Did::Call(Action::new("gridClearWords")) };
                self.typed = word.clone();
                self.zone = Zone::Keys;
                return self.typed();
            }
            (Key::Ok, Zone::Pills) => return self.data.pills.get(self.pill).map_or(Did::Nothing, |p| Did::Call(Action::one("gridPill", p.what.as_str()))),
            (Key::Ok, Zone::Bio) => { self.whole = !self.whole; self.read = 0.0 }
            // Whole words taller than the screen are read on before they are left.
            (Key::Down, Zone::Bio) if self.heading() - self.read > 1080.0 => { self.read += 350.0; return Did::Scrolled }
            (Key::Up, Zone::Bio) if self.read > 0.0 => { self.read = (self.read - 350.0).max(0.0); return Did::Scrolled }
            (Key::Ok, Zone::Tabs) => return self.data.tabs.iter().flatten().nth(self.tab).map_or(Did::Nothing, |t| Did::Call(Action::one("gridTab", t.what.as_str()))),
            (Key::Left, Zone::Tabs) if self.tab > 0 => self.tab -= 1,
            (Key::Right, Zone::Tabs) if self.tab + 1 < self.data.tabs.iter().flatten().count() => self.tab += 1,
            (Key::Ok, Zone::Letters) => { self.at = 0; return Did::Call(Action::one("gridLetter", self.letter.to_string())) }
            (Key::Ok, Zone::Cards) => return self.data.cards.get(self.at).map_or(Did::Nothing, Did::card),
            (Key::Up, Zone::Letters) if self.letter > 0 => self.letter -= 1,
            (Key::Down, Zone::Letters) if self.letter + 1 < self.data.letters.len() => self.letter += 1,
            (Key::Left, Zone::Letters) => self.zone = if self.data.cards.is_empty() { Zone::Pills } else { Zone::Cards },
            (_, Zone::Letters) => return Did::Nothing,
            (Key::Up, Zone::Cards) if self.at >= self.columns() => self.at -= self.columns(),
            (Key::Down, Zone::Cards) if self.at / self.columns() + 1 < self.rows() => self.at = (self.at + self.columns()).min(self.data.cards.len() - 1),
            (Key::Left, Zone::Cards) if self.at % self.columns() > 0 => self.at -= 1,
            (Key::Right, Zone::Cards) if self.at % self.columns() + 1 < self.columns() && self.at + 1 < self.data.cards.len() => self.at += 1,
            (Key::Right, Zone::Cards) if !self.data.letters.is_empty() => { self.zone = Zone::Letters; self.letter = self.data.letter }
            (Key::Up, Zone::Words) if self.word > 0 => self.word -= 1,
            (Key::Down, Zone::Words) if self.word < self.data.words.len() => self.word += 1,
            (Key::Left, Zone::Pills) if self.pill > 0 => self.pill -= 1,
            (Key::Right, Zone::Pills) if self.pill + 1 < self.data.pills.len() => self.pill += 1,
            (Key::Right, Zone::Pills) if !self.data.letters.is_empty() => { self.zone = Zone::Letters; self.letter = self.data.letter }
            (Key::Up, _) => match z { Some(n) if n > 0 => self.zone = zones[n - 1], _ if z.is_none() && !zones.is_empty() => self.zone = zones[zones.len() - 1], _ => return Did::Up },
            (Key::Down, _) => match z.and_then(|n| zones.get(n + 1)) { Some(next) => self.zone = *next, None if self.zone == Zone::Field => self.zone = Zone::Keys, None => return Did::Nothing },
            _ => return Did::Nothing,
        }
        // The choices are entered at the one in force.
        if self.zone == Zone::Tabs && matches!(key, Key::Up | Key::Down) { self.tab = self.chosen() }
        Did::Moved
    }
    fn keyboard(&mut self, key: Key, zones: &[Zone]) -> Did {
        let all = self.boxes();
        let on = all.iter().position(|b| b.act == self.key).unwrap_or(0);
        if key != Key::Ok {
            match near(&all, on, key) {
                Some(to) => self.key = all[to].act.clone(),
                // What was found, or the words of before, are over the keys.
                None if key == Key::Up => self.zone = zones.get(1).copied().unwrap_or(Zone::Field),
                None => return Did::Nothing,
            }
            return Did::Moved;
        }
        match self.key.clone() {
            Act::Type(c) if c == " " && (self.typed.is_empty() || self.typed.ends_with(' ')) => return Did::Nothing,
            Act::Type(c) if self.typed.len() < 80 => self.typed += &c,
            Act::Erase if self.typed.pop().is_some() => {}
            Act::Clear if !self.typed.is_empty() => self.typed.clear(),
            Act::Mic => { voice::listen(); return Did::Moved }
            Act::Go if !self.data.error.is_empty() => return Did::Call(Action::new("gridRetry")),
            Act::Go if zones.len() > 1 => { self.zone = zones[1]; return Did::Moved }
            _ => return Did::Nothing,
        }
        (self.at, self.word) = (0, 0);
        self.typed()
    }

    fn pills(&self, ui: &mut Ui, x: f32, y: f32) {
        let mut x = x;
        for (n, p) in self.data.pills.iter().enumerate() {
            let detail = cut(&p.dim, 540.0, face(22, 500));
            let dim = if detail.is_empty() { 0.0 } else { 7.0 + wide(&detail, face(22, 500)).round() };
            let words = wide(&p.label, face(24, 500)).round();
            let w = 52.0 + words + dim + 29.0;
            spot(x, y, w, 59.0, self::on(Zone::Pills, n));
            let on = !ui.away && self.zone == Zone::Pills && self.pill == n;
            if on { ring(x, y, w, 59.0, 29.5); fill(x, y, w, 59.0, 29.5, white(0.94)) } else { outline(x, y, w, 59.0, 29.5, 1.0, white(0.16), white(0.08)) }
            let ink = if on { DARK } else { white(0.92) };
            if let Some(i) = if p.what == "box-play" { Some(Icon::Play) } else { Icon::named(&p.icon) } {
                ui.icon(i, x + 24.0, y + 20.0, 20, 20, ink);
            }
            put(&p.label, x + 52.0, y + 15.0, face(24, 500), ink);
            put(&detail, x + 59.0 + words, y + 16.0, face(22, 500), if on { faint(DARK, 0.6) } else { white(0.6) });
            x += w + 16.0;
        }
    }
    /// What is over the wall, and moves away with it.
    fn head(&self, ui: &mut Ui, up: f32) {
        let d = &self.data;
        match d.look {
            Look::Browse => self.pills(ui, 104.0, 228.0 - up),
            Look::Collection => {
                put(&cut(&d.title, 1500.0, face(27, 700)), 104.0, 170.0 - up, face(27, 700), TEXT);
                self.pills(ui, 104.0, 221.0 - up);
                put(&d.note, 1832.0 - wide(&d.note, face(22, 400)).round(), 238.0 - up, face(22, 400), GREY);
            }
            Look::Collections => {}
            Look::Personal => {
                spaced(&d.eyebrow, 88.0, 158.0 - up, face(22, 700), GREY, 2.0);
                put(&cut(&d.title, 1700.0, face(52, 900)), 88.0, 186.0 - up, face(52, 900), TEXT);
                self.pills(ui, 88.0, 282.0 - up);
            }
            Look::Search => {
                self.field(ui, up);
                if !voice::keyboard() { self.pills(ui, 1160.0, 186.0 - up); }
            }
            Look::Person => self.person(ui, up),
        }
    }
    fn person(&self, ui: &mut Ui, up: f32) {
        let Some(p) = &self.data.person else { return };
        let y = 48.0 - up;
        // The top of a portrait in a circle.
        fill(88.0, y, 200.0, 200.0, 100.0, rgb(16, 17, 19));
        if p.photo.is_empty() { centred(&p.initial, 188.0, y + 71.0, face(48, 700), GREY) } else {
            gfx::rclip_set(Some(gfx::RClip { x0: 88.0, y0: y, x1: 288.0, y1: y + 200.0, radius: 100.0 }));
            ui.art(&p.photo, (200, 300), (88.0, y, 200.0, 300.0), 0.0, rgb(16, 17, 19));
            gfx::rclip_set(None);
        }
        put(&cut(&self.data.title, 1500.0, face(40, 700)), 324.0, y, face(40, 700), TEXT);
        put(&cut(&p.facts, 1500.0, face(22, 400)), 324.0, y + 55.0, face(22, 400), faint(TEXT, 0.72));
        let lines = self.lines();
        if !lines.is_empty() {
            let top = y + 65.0 + if p.facts.is_empty() { 0.0 } else { 26.0 };
            spot(324.0, top, 820.0, 12.0 + 35.0 * lines.len() as f32, on(Zone::Bio, 0));
            if !ui.away && self.zone == Zone::Bio {
                thin_ring(324.0, top, 820.0, 12.0 + 35.0 * lines.len() as f32, 8.0);
                fill(324.0, top, 820.0, 12.0 + 35.0 * lines.len() as f32, 8.0, white(0.08));
            }
            for (n, line) in lines.iter().enumerate() { put(line, 332.0, top + 9.0 + 35.0 * n as f32, face(24, 400), faint(TEXT, 0.94)); }
        }
        let head = self.heading() - up;
        put(&cut(tr(K::PersonFilmography, "Filmography"), 1670.0, face(22, 600)), 88.0, head, face(22, 600), TEXT);
        let (mut x, mut from) = (88.0, 0);
        for row in &self.data.tabs {
            let on = (!ui.away && self.zone == Zone::Tabs && (from..from + row.len()).contains(&self.tab)).then(|| self.tab - from);
            x += capsule(row, x, head + 40.0, on, self::on(Zone::Tabs, from)) + 24.0;
            from += row.len();
        }
    }
    fn field(&self, ui: &mut Ui, up: f32) {
        let (y, on) = (164.0 - up, !ui.away && matches!(self.zone, Zone::Field | Zone::Keys));
        spot(88.0, y, 1040.0, 104.0, self::on(Zone::Field, 0));
        if on { fill(86.0, y - 2.0, 1044.0, 108.0, 30.0, white(0.12)) }
        outline(88.0, y, 1040.0, 104.0, 28.0, 1.0, white(if on { 0.45 } else { 0.14 }), if on { rgb(17, 18, 20) } else { rgb(16, 17, 19) });
        let f = face(32, 400);
        let words = match voice::ear() { voice::Ear::Listening(_) => "Listening…", voice::Ear::Thinking => "One moment…", _ => "" };
        if !words.is_empty() {
            let loud = match voice::ear() { voice::Ear::Listening(n) => 2.0 * (n.min(40) as f32 / 4.0).round(), _ => 0.0 };
            fill(131.0 - 22.0 - loud / 2.0, y + 52.0 - 22.0 - loud / 2.0, 44.0 + loud, 44.0 + loud, 22.0 + loud / 2.0, white(0.16));
            ui.icon(Icon::Mic, 116.0, y + 37.0, 30, 30, TEXT);
            put(words, 174.0, y + 33.0, f, TEXT);
            return;
        }
        // LG draws the keyboard over the lower half, including our usual notices.
        if voice::keyboard() {
            put(&cut(tr(K::SearchVoiceUnavailableTv, "Voice search is unavailable. Type instead."), 670.0, face(24, 500)), 1160.0, y + 37.0, face(24, 500), TEXT);
        }
        ui.icon(Icon::Search, 116.0, y + 37.0, 30, 30, white(0.62));
        let mut from = 0;
        while wide(&self.typed[from..], f) > 900.0 { from += self.typed[from..].chars().next().map_or(1, char::len_utf8) }
        let end = if self.typed.is_empty() { put(&cut(tr(K::SearchInitialBodyPeople, "Movies, series, episodes and people"), 915.0, f), 174.0, y + 33.0, f, white(0.4)); 0.0 } else { put(&self.typed[from..], 166.0, y + 33.0, f, TEXT) };
        if self.typing() && !ui.away { fill((167.0 + end).round(), y + 34.0, 2.0, 38.0, 0.0, TEXT) }
        if self.typed.is_empty() { return }
        if let Some(tabs) = self.data.tabs.first() {
            let focus = (!ui.away && self.zone == Zone::Tabs).then_some(self.tab);
            capsule(tabs, 88.0, 286.0 - up, focus, self::on(Zone::Tabs, 0));
        } else {
            let words = if self.data.note.is_empty() { tr(K::WebItemMatchResults, "Results") } else { &self.data.note };
            let width = put(words, 88.0, 307.0 - up, face(32, 600), TEXT);
            if !self.data.cards.is_empty() { put(&self.data.cards.len().to_string(), 100.0 + width.round(), 315.0 - up, face(24, 600), GREY); }
        }
    }
    fn words(&self, ui: &Ui) {
        put(&cut(tr(K::LugeRecentSearches, "Recent Searches"), 1640.0, face(32, 600)), 88.0, 307.0, face(32, 600), TEXT);
        for (n, word) in self.data.words.iter().map(String::as_str).chain(["Clear recent searches"]).take(6).enumerate() {
            let (y, on) = (362.0 + n as f32 * 56.0, !ui.away && self.zone == Zone::Words && self.word == n);
            spot(74.0, y, 640.0, 56.0, self::on(Zone::Words, n));
            if on { fill(74.0, y, 640.0, 52.0, 10.0, TEXT) }
            put(&cut(word, 600.0, face(24, 500)), 88.0, y + 12.0, face(24, 500), if on { DARK } else if n == self.data.words.len() { GREY } else { white(0.92) });
        }
    }
    fn letters(&self, ui: &Ui) {
        let on = !ui.away && self.zone == Zone::Letters;
        if on { gfx::draw_shadow(1758.0, 132.0, 76.0, 872.0, 38.0, 40.0, 0.0, -1.0, [0.0, 0.0, 0.0, 0.5].as_ptr()); outline(1758.0, 132.0, 76.0, 872.0, 38.0, 1.0, white(0.1), rgb(23, 25, 29)) }
        for (n, letter) in self.data.letters.iter().enumerate() {
            let y = (156.0 + n as f32 * 30.6667).round();
            spot(1758.0, y - 15.0, 76.0, 31.0, self::on(Zone::Letters, n));
            if on {
                if n == self.letter { fill(1766.0, y - 18.0, 60.0, 36.0, 18.0, TEXT) }
                centred(letter, 1796.0, y - 13.0, face(22, if n == self.data.letter || n == self.letter { 700 } else { 500 }), if n == self.letter { DARK } else { white(if n == self.data.letter { 1.0 } else { 0.62 }) });
            } else if n == self.data.letter { fill(1793.0, y - 3.0, 6.0, 6.0, 3.0, white(0.9)) } else { fill(1794.0, y - 2.0, 4.0, 4.0, 2.0, white(0.35)) }
        }
    }
    fn keys(&self, ui: &mut Ui) {
        gfx::draw_shadow(506.0, KEYS.1 - 32.0, 908.0, 440.0, 28.0, 60.0, 0.0, -1.0, [0.0, 0.0, 0.0, 0.6].as_ptr());
        outline(506.0, KEYS.1 - 32.0, 908.0, 440.0, 28.0, 1.0, white(0.1), rgb(17, 19, 24));
        spot(506.0, KEYS.1 - 32.0, 908.0, 440.0, WALL);
        for (n, b) in self.boxes().into_iter().enumerate() {
            spot(b.x, b.y, b.w, b.h, on(Zone::Keys, n));
            let word = match &b.act {
                Act::Type(s) if s == " " => tr(K::LugeSpace, "Space"),
                Act::Type(s) => s.as_str(),
                Act::Clear => tr(K::ShellFieldClear, "Clear"),
                Act::Go if !self.data.error.is_empty() => tr(K::CommonRetry, "Retry"),
                Act::Go => tr(K::CommonDone, "Done"),
                _ => "",
            };
            cap(ui, &b, word, !ui.away && b.act == self.key);
        }
    }
    /// A sentence where the wall would be.
    fn middle(&self, title: &str, text: &str) {
        let y = if self.typing() { 420.0 } else if self.data.look == Look::Person { self.shape().y + 100.0 } else { 500.0 };
        centred(title, 960.0, y, face(32, 600), TEXT);
        centred(&cut(text, 1500.0, face(24, 400)), 960.0, y + 54.0, face(24, 400), GREY);
    }
}

impl Screen for Page {
    fn focused_play(&mut self) -> Did {
        if self.zone != Zone::Cards { return Did::Nothing }
        self.data.cards.get(self.at).map_or(Did::Nothing, Did::play_card)
    }
    fn key(&mut self, key: Key, now: Instant) -> Did {
        self.fresh = false;
        self.pointed &= key == Key::Ok;
        let did = self.step(key);
        self.follow(now, 170);
        // The next titles before the last ones are reached.
        let end = key == Key::Down && self.zone == Zone::Cards && did == Did::Nothing;
        if (did == Did::Moved || end) && self.data.more && self.wanted != self.data.cards.len() && self.at / self.columns() + 4 > self.rows() {
            self.wanted = self.data.cards.len();
            let fetch = Action::new("gridMore");
            return if end { Did::Retry(fetch) } else { Did::Call(fetch) };
        }
        did
    }
    fn point(&mut self, (part, n): Spot, press: bool, _: Instant) -> Did {
        let is = |z: Zone| z as u8 == part;
        // The keyboard stays while the pointer only passes.
        if voice::busy() || self.typing() && !press && !is(Zone::Keys) { return Did::Nothing }
        self.fresh = false;
        let d = &self.data;
        let (zone, at, count) = if is(Zone::Keys) {
            let Some(act) = self.boxes().into_iter().nth(n).map(|b| b.act) else { return Did::Nothing };
            (self.zone, self.key) = (Zone::Keys, act);
            return Did::Moved;
        } else if is(Zone::Field) || is(Zone::Bio) { self.zone = if is(Zone::Bio) { Zone::Bio } else { Zone::Field }; return Did::Moved }
        else if is(Zone::Words) { (Zone::Words, &mut self.word, d.words.len() + 1) } else if is(Zone::Pills) { (Zone::Pills, &mut self.pill, d.pills.len()) }
        else if is(Zone::Letters) { (Zone::Letters, &mut self.letter, d.letters.len()) } else if is(Zone::Tabs) { (Zone::Tabs, &mut self.tab, d.tabs.iter().flatten().count()) }
        else { (Zone::Cards, &mut self.at, if d.error.is_empty() { d.cards.len() } else { 1 }) };
        if n >= count { return Did::Nothing }
        *at = n;
        (self.zone, self.pointed) = (zone, true);
        Did::Moved
    }
    fn moving(&self, now: Instant) -> bool { self.scroll.moving(now) }
    fn awaiting_search(&self) -> bool { self.data.awaiting_search }
    fn search_failed(&mut self, words: String) {
        self.data.awaiting_search = false;
        self.data.busy = false;
        self.data.error = words;
    }
    fn barred(&self) -> bool { self.barred }
    fn writes(&self) -> bool { self.data.look == Look::Search }
    fn write(&mut self, text: Option<&str>, anew: bool) -> Did {
        if !self.writes() { return Did::Nothing }
        // What was said is whole: its results are in front, not the keys.
        if anew { self.typed.clear(); self.zone = Zone::Field }
        match text { Some(t) => self.typed.extend(t.chars().filter(|c| !c.is_control())), None => { self.typed.pop(); } }
        while self.typed.len() > 80 { self.typed.pop(); }
        (self.at, self.word) = (0, 0);
        self.typed()
    }
    fn renew_front(&mut self, data: Data, now: Instant) -> Did {
        let owner = self.surface();
        if self.zone != Zone::Cards || crate::perf::ticket() == 0 {
            self.renew(data, now);
            return Did::Nothing;
        }
        let previous = self.data.cards.get(self.at).map(|c| c.id.clone());
        self.renew(data, now);
        if self.zone != Zone::Cards || self.data.cards.get(self.at).map(|c| &c.id) != previous.as_ref() {
            crate::perf::target_replaced(owner);
        }
        Did::Nothing
    }
    fn renew(&mut self, data: Data, now: Instant) {
        let Data::Grid(data) = data else { return };
        // A focused card follows its title through a refresh. From the sort and filter
        // controls, Down enters the new list at the top, even if the old title is far below.
        let mut on = self.data.cards.get(self.at).map(|c| c.id.clone());
        if self.data.look == Look::Personal && data.look == Look::Personal && self.zone == Zone::Cards {
            if data.busy && data.cards.is_empty() {
                if on.is_some() { self.saved_list_focus = on.clone(); }
            } else {
                on = self.saved_list_focus.take().or(on);
            }
        } else {
            self.saved_list_focus = None;
        }
        let first = self.data.cards.first().map(|c| c.id.clone());
        self.data = *data;
        if first.is_none() && self.zone == Zone::Cards
            && self.data.pills.first().is_some_and(|p| p.what == "box-play") {
            self.zone = Zone::Pills;
        }
        // A continuation can finish without adding a card. Let the next move retry.
        if self.data.more { self.wanted = 0; }
        if self.data.cards.first().map(|c| &c.id) != first.as_ref() { (self.wanted, self.pointed) = (0, false) }
        if self.data.cards.get(self.at).map(|c| &c.id) != on.as_ref() {
            self.at = if self.zone == Zone::Pills || self.data.look == Look::Search && self.zone == Zone::Tabs { 0 } else {
                on.and_then(|id| self.data.cards.iter().position(|c| c.id == id)).unwrap_or(self.at).min(self.data.cards.len().saturating_sub(1))
            };
        }
        self.settle();
        self.tab = self.tab.min(self.data.tabs.iter().flatten().count().saturating_sub(1));
        if self.data.look == Look::Search && self.zone == Zone::Tabs && self.data.tabs.is_empty() { self.zone = Zone::Field }
        if self.data.look == Look::Person && !self.zones().contains(&self.zone) { self.zone = self.zones().last().copied().unwrap_or(Zone::Cards) }
        if self.data.cards.is_empty() { (self.at, self.wanted) = (0, 0) }
        self.pill = self.pill.min(self.data.pills.len().saturating_sub(1));
        self.word = self.word.min(self.data.words.len());
        if self.zone == Zone::Words && !self.zones().contains(&Zone::Words) { self.zone = Zone::Keys }
        self.follow(now, 0);
    }

    fn keep_art(&self, saved: &mut PageArt, now: Instant) {
        let s = self.shape();
        let up = self.scroll.px(now);
        let top = if self.barred { TOP } else { 0.0 };
        saved.retain(|url, w, h, fit| {
            if fit != Fit::Cover { return false }
            if (w, h) == (200, 300) && 248.0 - up > top
                && self.data.person.as_ref().is_some_and(|p| p.photo == url) { return true }
            if (w, h) != (s.size.0 as u32, s.size.1 as u32) { return false }
            let columns = self.columns();
            self.data.cards.chunks(columns).enumerate().any(|(row, cards)| {
                let y = s.y + row as f32 * s.row - up;
                y < 1080.0 && y + s.size.1 > top
                    && cards.iter().enumerate().any(|(col, card)| {
                        s.x + col as f32 * s.step < 1920.0 && card.image.as_deref() == Some(url)
                    })
            })
        });
    }

    fn draw(&mut self, ui: &mut Ui) {
        if let (Some(p), None) = (&self.data.person, &self.bio) {
            let lines = |most| wrap(&p.bio, 804.0, face(24, 400), most);
            self.bio = Some((lines(5), lines(200)));
            self.follow(ui.now, 0);
        }
        let s = self.shape();
        let up = self.scroll.px(ui.now);
        let top = if self.barred { TOP } else { 0.0 };
        clip(0.0, top, 1920.0, 1080.0 - top);
        ui.art.clip_cover(248.0 - up <= top);
        self.head(ui, up);
        ui.art.clip_cover(false);
        if !ui.away && self.zone == Zone::Cards { expect_cue() }
        let columns = self.columns();
        let rows = s.drawn_rows(self.rows(), up);
        let first = rows.start * columns;
        let last = (rows.end * columns).min(self.data.cards.len());
        for n in first.min(last)..last {
            let c = &self.data.cards[n];
            let (x, y) = (s.x + (n % columns) as f32 * s.step, s.row_y(n / columns, up));
            // One row more on each side is asked for, so it is there when it comes in.
            if y + s.row < 0.0 || y > 1080.0 { ui.art.ready(c.image.as_deref().unwrap_or(""), s.size.0 as u32, s.size.1 as u32, Fit::Cover, ui.now); continue }
            spot(x, y, s.size.0, s.size.1 + 80.0, on(Zone::Cards, n));
            let focused = !ui.away && self.zone == Zone::Cards && n == self.at;
            if focused { cue(x, y, s.size.0, s.size.1, top, 1080.0) }
            ui.art.clip_cover(x >= 1920.0 || y >= 1080.0 || y + s.size.1 <= top);
            card(ui, on(Zone::Cards, n), c, x, y, s.size, s.grow, focused);
        }
        ui.art.clip_cover(false);
        unclip();
        let d = &self.data;
        if !d.error.is_empty() {
            spot(480.0, 400.0, 960.0, 240.0, on(Zone::Cards, 0));
            self.middle(&d.error, if self.typing() { "Choose Retry on the keyboard" } else { "Press OK to try again" })
        } else if d.busy {
            let key = if d.look == Look::Search { K::SearchSearching } else { K::CommonLoading };
            self.middle(tr(key, "Loading…"), "")
        } else if !d.empty.0.is_empty() {
            self.middle(&d.empty.0, &d.empty.1)
        } else if d.look == Look::Search && self.typed.is_empty() {
            if voice::busy() {
                put("Press Back to stop listening.", 88.0, 290.0, face(24, 400), GREY);
            } else if d.words.is_empty() {
                put(&cut(tr(K::SearchInitialBodyPeople, "Start typing to see matching titles and people."), 1640.0, face(24, 400)), 88.0, 290.0, face(24, 400), GREY);
            } else { self.words(ui) }
        }
        if !d.letters.is_empty() { self.letters(ui) }
        if self.typing() && !voice::keyboard() { self.keys(ui) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::{Card, Pill};

    #[test]
    fn grid_draw_range_keeps_the_same_cards_and_warm_rows() {
        for look in [Look::Browse, Look::Collections, Look::Search, Look::Person] {
            for poster_size in [PosterSize::Compact, PosterSize::Standard, PosterSize::Large] {
                let mut data = wall(look, 4000);
                data.poster_size = poster_size;
                let page = Page::new(data, true);
                let s = page.shape();
                let cols = page.columns();
                let last = s.row_y(page.rows() - 1, 0.0);
                for up in [0.0, s.y + 2.0 * s.row, 7.3 * s.row, last - 1080.0, last + s.row] {
                    let range = s.drawn_rows(page.rows(), up);
                    let found = range.start * cols..(range.end * cols).min(page.data.cards.len());
                    let expected: Vec<_> = (0..page.data.cards.len()).filter(|n| {
                        let y = s.row_y(n / cols, up);
                        y + s.row >= -s.row && y <= 1080.0 + s.row
                    }).collect();
                    assert!(found.clone().eq(expected), "{look:?}, scroll {up}");
                    assert!(found.len() <= 7 * cols);
                }
            }
        }
    }

    #[test]
    fn grid_draw_boundary_search_does_not_visit_each_row() {
        let mut checks = 0;
        assert_eq!(first_row(4000, |row| { checks += 1; row < 1234 }), 1234);
        assert!(checks <= 12, "{checks} row checks");
    }
    fn wall(look: Look, cards: usize) -> Grid {
        let card = |n: usize| Card { library: None, episode: false, id: n.to_string(), open: ("film".into(), n.to_string()), title: String::new(), meta: String::new(), image: None, media_badge: None, progress: 0.0, watched: false, logo: None, hero: None, hold: None };
        let pills = if look == Look::Browse { vec![Pill { what: "sort".into(), icon: "sort".into(), label: String::new(), dim: String::new() }] } else { vec![] };
        Grid { poster_size:PosterSize::Standard, person: None, tabs: vec![], look, eyebrow: String::new(), title: String::new(), pills, letters: if look == Look::Browse { vec!["All".into(), "#".into()] } else { vec![] }, letter: 0, query: String::new(), words: vec![], awaiting_search: false, note: String::new(), cards: (0..cards).map(card).collect(), more: true, busy: false, error: String::new(), empty: Default::default() }
    }
    #[test]
    fn saved_list_refresh_restores_the_same_card_across_its_loading_frame() {
        let now = Instant::now();
        let mut data = wall(Look::Personal, 4);
        data.more = false;
        let mut page = Page::new(data, true);
        assert_eq!(page.key(Key::Right, now), Did::Moved);
        let mut loading = wall(Look::Personal, 0);
        loading.busy = true;
        loading.more = false;
        page.renew(Data::Grid(Box::new(loading)), now);
        assert_eq!(page.key(Key::Ok, now), Did::Nothing);
        let mut refreshed = wall(Look::Personal, 4);
        refreshed.more = false;
        refreshed.cards.reverse();
        page.renew(Data::Grid(Box::new(refreshed)), now);
        assert_eq!(page.key(Key::Ok, now), Did::Title(("film".into(), "1".into()), None, None));
    }

    #[test]
    fn search_keyboard_retries_and_an_edit_removes_old_targets_immediately() {
        let mut data = wall(Look::Search, 0);
        data.error = "Failed".into();
        data.more = false;
        let mut p = Page::new(data, true);
        p.key = Act::Go;
        let now = Instant::now();
        assert_eq!(p.key(Key::Ok, now), Did::Call(Action::new("gridRetry")));
        assert_eq!(p.key(Key::Back, now), Did::Moved);
        assert_eq!(p.key(Key::Ok, now), Did::Call(Action::new("gridRetry")));
        let mut p = Page::new(wall(Look::Search, 2), true);
        p.write(Some("new"), true);
        assert!(!p.zones().contains(&Zone::Cards));
        assert!(!p.data.more);
    }

    #[test]
    fn quoted_search_text_and_letter_indices_stay_strings() {
        let mut p = Page::new(wall(Look::Search, 0), true);
        let query = "雪 \"a,b\" \\ 0";
        assert_eq!(p.write(Some(query), true), Did::Call(Action::one("gridType", query)));
        assert_eq!(p.write(Some(""), true), Did::Call(Action::one("gridType", "")));
        let mut p = Page::new(wall(Look::Browse, 1), true);
        p.zone = Zone::Letters;
        p.letter = 1;
        assert_eq!(p.key(Key::Ok, Instant::now()), Did::Call(Action::one("gridLetter", "1")));
    }

    #[test]
    fn a_grid_press_keeps_the_title_menu_separate_from_the_short_press() {
        let mut data = wall(Look::Browse, 1);
        let menu = Action::one("titleMenu", "0");
        data.cards[0].hold = Some(menu.clone());
        let mut page = Page::new(data, true);
        assert_eq!(page.key(Key::Ok, Instant::now()), Did::Title(("film".into(), "0".into()), None, Some(Action::two("titleMenu", "0", None::<String>))));
    }

    #[test]
    fn down_retries_an_unchanged_last_row_only_once_until_a_reply() {
        let now = Instant::now();
        let mut p = Page::new(wall(Look::Browse, 1),true);
        for _ in 0..2 {
            let retry = p.key(Key::Down, now);
            assert_eq!(retry, Did::Retry(Action::new("gridMore")));
            assert!(!retry.moves_focus());
            assert_eq!(p.key(Key::Down,now),Did::Nothing);
            p.renew(Data::Grid(Box::new(wall(Look::Browse,1))),now);
        }
    }

    #[test]
    fn a_wall_is_walked_and_asks_for_more_once() {
        let now = Instant::now();
        let mut p = Page::new(wall(Look::Browse, 26), true);
        assert_eq!(p.key(Key::Down, now), Did::Moved);
        let next = p.key(Key::Down, now);
        assert_eq!(next, Did::Call(Action::new("gridMore")));
        assert!(next.moves_focus());
        assert_eq!(p.at, 2 * p.columns());
        assert_eq!(p.key(Key::Right, now), Did::Moved);
        for _ in 0..2 { p.key(Key::Down, now); }
        assert_eq!(p.at, 25, "a short last row takes the focus at its end");
        assert_eq!(p.key(Key::Ok, now), Did::Title(("film".into(), "25".into()), None, None));
        for _ in 0..4 { p.key(Key::Up, now); }
        assert_eq!(p.zone, Zone::Cards);
        p.key(Key::Up, now);
        assert_eq!(p.key(Key::Ok, now), Did::Call(Action::one("gridPill", "sort")));
        assert_eq!(p.key(Key::Up, now), Did::Up);
    }
    #[test]
    fn down_from_sort_enters_the_new_top_row_but_a_focused_card_follows_its_title() {
        let now = Instant::now();
        let reversed = || {
            let mut list = wall(Look::Browse, 101);
            list.cards.reverse();
            Data::Grid(Box::new(list))
        };
        let mut p = Page::new(wall(Look::Browse, 101), true);
        p.key(Key::Up, now);
        assert_eq!(p.key(Key::Ok, now), Did::Call(Action::one("gridPill", "sort")));
        p.renew(reversed(), now);
        p.key(Key::Down, now);
        assert_eq!(p.key(Key::Ok, now), Did::Title(("film".into(), "100".into()), None, None));
        p.renew(Data::Grid(Box::new(wall(Look::Browse, 101))), now);
        assert_eq!(p.at, 100);
        assert_eq!(p.key(Key::Ok, now), Did::Title(("film".into(), "100".into()), None, None));
    }
    #[test]
    fn reading_a_long_biography_keeps_focus_while_the_page_scrolls() {
        let now = Instant::now();
        let data = Grid {
            person: Some(crate::view::Who { photo: String::new(), initial: String::new(), facts: String::new(), bio: "Long".into() }),
            ..wall(Look::Person, 0)
        };
        let mut p = Page::new(data, false);
        p.bio = Some((vec!["Short".into()], vec!["Long".into(); 33]));
        p.key(Key::Ok, now);
        for (key, offset) in [(Key::Down, 350.0), (Key::Up, 0.0)] {
            let did = p.key(key, now);
            assert_eq!(did, Did::Scrolled);
            assert!(!did.moves_focus());
            assert_eq!(p.zone, Zone::Bio);
            assert_eq!(p.read, offset);
        }
        assert_eq!(p.key(Key::Up, now), Did::Up);
    }

    #[test]
    fn a_persons_page_opens_on_its_choices_however_late_they_come() {
        let now = Instant::now();
        let tab = |what: &str, on| crate::view::Tab { what: what.into(), label: String::new(), on };
        let who = |cards, late: bool, bio: &str| Grid { person: Some(crate::view::Who { photo: String::new(), initial: String::new(), facts: String::new(), bio: bio.into() }), tabs: if late { vec![vec![tab("all", false), tab("movie", true)], vec![tab("newest", true), tab("title", false)]] } else { vec![] }, ..wall(Look::Person, cards) };
        let mut p = Page::new(who(0, false, "Born."), false);
        assert_eq!(p.zone, Zone::Bio);
        p.renew(Data::Grid(Box::new(who(8, false, "Born."))), now);
        assert_eq!(p.zone, Zone::Cards);
        p.renew(Data::Grid(Box::new(who(8, true, "Born."))), now);
        assert_eq!((p.zone, p.tab), (Zone::Tabs, 1));
        for _ in 0..2 { p.key(Key::Right, now); }
        assert_eq!(p.key(Key::Ok, now), Did::Call(Action::one("gridTab", "title")));
        p.key(Key::Down, now);
        p.renew(Data::Grid(Box::new(who(3, true, "Born."))), now);
        assert_eq!(p.zone, Zone::Cards, "a key was pressed: the focus stays");
        p.key(Key::Up, now);
        assert_eq!(p.tab, 1);
        p.key(Key::Up, now);
        assert_eq!(p.zone, Zone::Bio);
        assert_eq!(p.key(Key::Up, now), Did::Up);
    }
    #[test]
    fn what_was_said_replaces_what_was_typed_and_shows_its_results() {
        let now = Instant::now();
        let mut p = Page::new(wall(Look::Search, 0), true);
        p.key(Key::Ok, now);
        assert_eq!(p.write(Some("Dune"), true), Did::Call(Action::one("gridType", "Dune")));
        assert!(!p.typing());
        assert_eq!(p.write(Some(" 2"), false), Did::Call(Action::one("gridType", "Dune 2")));
        assert_eq!(p.write(None, false), Did::Call(Action::one("gridType", "Dune ")));
        assert_eq!(Page::new(wall(Look::Browse, 3), true).write(Some("x"), true), Did::Nothing);
    }
    #[test]
    fn search_offers_people_beside_titles_and_opens_a_person_without_a_play_menu() {
        let now = Instant::now();
        let mut p = Page::new(wall(Look::Search, 0), true);
        p.write(Some("Theo"), true);
        let mut results = wall(Look::Search, 6);
        let tab = |what: &str, on| crate::view::Tab { what: what.into(), label: what.into(), on };
        results.tabs = vec![vec![tab("titles", true), tab("people", false)]];
        p.renew(Data::Grid(Box::new(results)), now);
        for key in [Key::Down, Key::Down, Key::Right, Key::Right, Key::Up, Key::Right] { p.key(key, now); }
        assert_eq!(p.key(Key::Ok, now), Did::Call(Action::one("gridTab", "people")));
        let mut hits = wall(Look::Search, 3);
        hits.tabs = vec![vec![tab("titles", false), tab("people", true)]];
        hits.cards[0].id = "person:7".into();
        hits.cards[0].open = ("grid".into(), "person:7".into());
        hits.cards[2].id = "person:9".into();
        p.renew(Data::Grid(Box::new(hits)), now);
        p.key(Key::Down, now);
        assert_eq!(p.key(Key::Ok, now), Did::Open(("grid".into(), "person:7".into())));
        p.key(Key::Up, now);
        assert_eq!((p.zone, p.tab), (Zone::Tabs, 1));
        p.renew(Data::Grid(Box::new(wall(Look::Search, 0))), now);
        assert_eq!(p.zone, Zone::Field);
    }

    #[test]
    fn after_voice_results_the_mic_is_below_the_same_column_as_t() {
        let now = Instant::now();
        let mut p = Page::new(wall(Look::Search, 0), true);
        p.write(Some("Dune"), true);
        p.renew(Data::Grid(Box::new(wall(Look::Search, 1))), now);
        assert_eq!(p.zone, Zone::Field);
        for key in [Key::Ok, Key::Down, Key::Down, Key::Down] { p.key(key, now); }
        assert_eq!(p.zone, Zone::Keys);
        assert_eq!(p.key, Act::Mic);
    }

    #[test]
    fn words_are_typed_and_the_results_are_above_the_keys() {
        let now = Instant::now();
        let mut p = Page::new(wall(Look::Search, 0), true);
        assert_eq!(p.key(Key::Ok, now), Did::Call(Action::one("gridType", "t")));
        p.renew(Data::Grid(Box::new(Grid { query: "t".into(), ..wall(Look::Search, 3) })), now);
        p.key(Key::Up, now);
        assert_eq!(p.key(Key::Up, now), Did::Moved);
        assert_eq!(p.zone, Zone::Cards);
        p.key(Key::Up, now);
        assert_eq!(p.zone, Zone::Field);
        assert_eq!(p.key(Key::Up, now), Did::Up);
        assert_eq!(p.key(Key::Back, now), Did::Nothing);
    }
}
