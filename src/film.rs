//! A film's page, and a series' with its seasons and episodes. Places are the web app's (`web/film*.json`, `web/series*.json`);
//! on a film's page a part that is missing closes the gap, as there.
mod motion;
mod synopsis;
use motion::{Lifts, Title};
use crate::action::Action;
use crate::draw::*;
use crate::localize::{label as tr, Key as K};
use crate::pages::{Did, Screen};
use crate::pictures::{Fit, Picture};
use crate::view::{Data, Episode, Film, Left, Part};
use crate::Key;
use std::time::{Duration, Instant};

const LEFT: f32 = 100.0;
const PANEL: Ink = rgb(16, 17, 19);
const PILL: Ink = rgb(27, 28, 30);
/// The lowest a focused part may end: the page moves up until it does.
const LOWEST: f32 = 842.0;
const TOGETHER: Duration = Duration::from_millis(300);
const ART_FADE: u64 = 120;

struct ArtMotion {
    first: Option<Instant>,
    resident_logo: bool,
    check_logo_residency: bool,
    logo: Move,
    picture: Move,
}

impl Default for ArtMotion {
    fn default() -> Self {
        Self { first: None, resident_logo: false, check_logo_residency: true, logo: Move::at(0.0), picture: Move::at(0.0) }
    }
}

impl ArtMotion {
    fn update(&mut self, now: Instant, returning: bool, still: bool,
        logo: Option<Picture>, picture: Option<Picture>, logo_missing: bool, picture_missing: bool,
    ) -> bool {
        let first = self.first.is_none() || returning;
        if first { self.first = Some(now); }
        if returning { self.resident_logo = logo.is_some(); }
        let together = (logo.is_some() || logo_missing) && (picture.is_some() || picture_missing);
        let expired = now.saturating_duration_since(self.first.unwrap()) >= TOGETHER;
        let due = together || expired || self.resident_logo;
        for (fade, ready, snap) in [
            (&mut self.logo, logo.is_some(), returning),
            (&mut self.picture, picture.is_some(), first),
        ] {
            if !ready { *fade = Move::at(0.0); }
            else if snap || (still && due) { *fade = Move::at(1.0); }
            else if due { fade.go(1.0, ART_FADE, now); }
        }
        !due
    }

    fn moving(&self, now: Instant) -> bool { self.logo.moving(now) || self.picture.moving(now) }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Zone { Synopsis, EpisodePart, Rating, Buttons, Seasons, Episodes, Cast, Trailers, FranchiseHeading, Franchise, Similar, Details }
#[derive(Clone, Copy, PartialEq, Debug)]
enum Button { Play, Restart, List, Options, More, Retry }

// Borrow identities for a single page refresh. Only the fact that a target
// changed can reach the local timing session.
#[derive(PartialEq)]
enum Target<'a> {
    Synopsis, EpisodePart(&'a str), Rating,
    Button(Button),
    Season(&'a str),
    Episode(&'a str),
    Gap(&'a str, &'a str, &'a str),
    Person(&'a str, &'a str),
    Trailer(&'a str, &'a str),
    FranchiseHeading(&'a crate::view::Open),
    Poster(Zone, &'a str, &'a (String, String)),
    Details,
}

pub struct Page {
    pub data: Film,
    art_motion: ArtMotion,
    zone: Zone,
    /// The button by what it does, so one that comes later doesn't take the focus.
    button: Button,
    /// A revalidated row may return in a different order after Back.
    return_movie: Option<String>,
    /// Cast, trailers, similar and the movie box set, in pointer-ID order.
    at: [usize; 4],
    slides: [Move; 4],
    open: [Move; 6],
    presses: [Move; 6],
    titles: [Title; 6],
    lifts: Lifts,
    scroll: Move,
    /// The season shown and the episode it stands at.
    season: usize,
    episode: usize,
    span_pick: Option<usize>,
    /// The viewer went to the seasons: what the server says later moves them nowhere.
    chosen: bool,
    /// An episode had the focus: the page is about it.
    met: bool,
    draft: Option<u8>,
    reading: Option<synopsis::Reader>,
    tabs: Move,
    tiles: Move,
    /// The pointer chose what has the focus: nothing moves under it.
    pointed: bool,
}
/// Where the pointer is. The three rows follow `ROW` in the order of `Page::at`.
const SYNOPSIS: u8 = 8;
const RATING: u8 = 9;
const FRANCHISE_HEADING: u8 = 10;
const EPISODE_PART: u8 = 11;
const BUTTON: u8 = 0;
const SEASON: u8 = 1;
const EPISODE: u8 = 2;
const ROW: u8 = 3;
/// Episode width and distance between neighbouring left edges.
const TILE: (f32, f32) = (352.0, 392.0);

fn episode_offset(count: usize, index: usize) -> f32 {
    let (width, step) = TILE;
    let viewport = 1920.0 - 2.0 * LEFT;
    let end = (count.saturating_sub(1) as f32 * step + width - viewport).max(0.0);
    (index as f32 * step - (viewport - width) / 2.0).clamp(0.0, end).round()
}

/// Where each part begins on the unscrolled page.
struct Places { tagline: f32, overview: Vec<String>, over: f32, stars: f32, credit: f32, choices: f32, buttons: f32, cast: f32, trailers: f32, franchise: f32, similar: f32, details: f32 }

const ROWS: [Zone; 4] = [Zone::Cast, Zone::Trailers, Zone::Similar, Zone::Franchise];
const STEPS: [(f32, f32); 4] = [(200.0, 244.0), (464.0, 512.0), (176.0, 216.0), (176.0, 216.0)];

impl Page {
    pub fn new(data: Film, now: Instant) -> Page {
        let mut p = Page { data, art_motion: ArtMotion::default(), season: 0, episode: 0, span_pick:None, chosen: false, met: false, draft: None, reading: None, tabs: Move::at(0.0), tiles: Move::at(0.0), zone: Zone::Buttons, button: Button::Play, return_movie: None, at: [0; 4], slides: [Move::at(0.0); 4], open: [Move::at(0.0); 6], presses: [Move::at(0.0); 6], titles: [Title::at(false); 6], lifts: Lifts::default(), scroll: Move::at(0.0), pointed: false };
        p.open[0] = Move::at(1.0);
        p.titles[0] = Title::at(true);
        p.settle(None, now);
        p.restore_movie();
        p
    }
    /// The season and episode the page stands at: the ones the viewer is on, else what the server offers.
    fn settle(&mut self, previous: Option<&Film>, now: Instant) {
        let Some(s) = self.data.series.as_ref().filter(|s| !s.seasons.is_empty()) else {
            if matches!(self.zone, Zone::Seasons | Zone::Episodes) { self.zone = Zone::Buttons }
            self.chosen = false;
            return
        };
        let old = previous.and_then(|d| d.series.as_ref()).and_then(|series| series.seasons.get(self.season));
        let same = old.filter(|_| self.chosen).and_then(|season| {
            let on = season.episodes.get(self.episode);
            if let Some(item) = on.filter(|e| !e.id.is_empty()) {
                return s.seasons.iter().enumerate().find_map(|(n, row)| {
                    row.episodes.iter().position(|e| e.id == item.id).map(|at| (n, at))
                });
            }
            // An empty season and an unavailable tile have no episode ID.
            // Keep a deliberate pick only while that same gap is present.
            let n = s.seasons.iter().position(|row| row.label == season.label)?;
            let rows = &s.seasons[n].episodes;
            match on {
                None => rows.is_empty().then_some((n, 0)),
                Some(gap) if gap.gap_run.is_some() => rows.iter().position(|e|
                    e.gap_run == gap.gap_run && e.gap_tail == gap.gap_tail)
                    .or_else(|| rows.iter().position(|e| e.gap_run == gap.gap_run))
                    .map(|at| (n, at)),
                Some(gap) => rows.iter().position(|e| e.id.is_empty() && e.title == gap.title && e.meta == gap.meta).map(|at| (n, at)),
            }
        });
        (self.season, self.episode) = same.unwrap_or_else(|| {
            let n = s.season.min(s.seasons.len() - 1);
            let season = &s.seasons[n];
            (n, season.at.min(season.episodes.len().saturating_sub(1)))
        });
        if s.focus_episode && old.is_none() && self.zone == Zone::Buttons && self.button == Button::Play
            && !self.pointed && !self.chosen && self.on().is_some_and(|e| !e.id.is_empty()) {
            self.zone = Zone::Episodes;
            self.met = true;
            self.chosen = true;
        }
        if self.zone == Zone::Episodes && s.seasons[self.season].episodes.is_empty() { self.zone = Zone::Seasons }
        if !self.pointed || same.is_none() { self.tiles.go(episode_offset(s.seasons[self.season].episodes.len(), self.episode), 0, now) }
    }
    fn on(&self) -> Option<&Episode> { self.data.series.as_ref()?.seasons.get(self.season)?.episodes.get(self.episode) }
    /// The facts, the words and the rest of a run: the episode's or the title's own.
    fn about(&self) -> (&[Part], &str, Option<&Left>) {
        let d = &self.data;
        match self.on() {
            Some(e) if self.met || (self.zone != Zone::Seasons && d.series.as_ref().is_some_and(|s| s.started)) => {
                let episode = self.span_pick.and_then(|n| e.spans.get(n)).map_or(e.overview.as_str(), |span| span.overview.as_str());
                (if e.parts.is_empty() { &d.parts } else { &e.parts },
                    if self.met && !episode.is_empty() { episode } else { &d.overview }, e.left.as_ref())
            }
            _ => (&d.parts, &d.overview, d.left.as_ref()),
        }
    }
    /// The engine reads what this episode would play with.
    fn told(&mut self) -> Did {
        // The remote can enter a season before its first episode arrives.
        // That blank selection needs the same recovery as a pointer pick.
        self.chosen = true;
        Did::Call(Action::one("seriesOn", self.on().map_or("", |e| e.id.as_str())))
    }
    fn target<'a>(&self, data: &'a Film) -> Option<Target<'a>> {
        let season = || data.series.as_ref()?.seasons.get(self.season);
        Some(match self.zone {
            Zone::Synopsis => Target::Synopsis,
            Zone::EpisodePart => Target::EpisodePart(&season()?.episodes.get(self.episode)?.spans.get(self.span_pick.unwrap_or_default())?.id),
            Zone::Rating => Target::Rating,
            Zone::Buttons => Target::Button(self.button),
            Zone::Seasons => Target::Season(&season()?.label),
            Zone::Episodes => {
                let row = season()?;
                let e = row.episodes.get(self.episode)?;
                if e.id.is_empty() { Target::Gap(&row.label, &e.title, &e.meta) }
                else { Target::Episode(&e.id) }
            }
            Zone::Cast => {
                let person = data.cast.get(self.at[0])?;
                Target::Person(&person.id, &person.name)
            }
            Zone::Trailers => {
                let t = data.trailers.get(self.at[1])?;
                Target::Trailer(&t.title, &t.length)
            }
            Zone::FranchiseHeading => Target::FranchiseHeading(data.franchise.as_ref()?.explore.as_ref()?),
            Zone::Similar | Zone::Franchise => {
                let row = if self.zone == Zone::Similar { &data.similar } else { &data.franchise };
                let card = row.as_ref()?.cards.get(self.at[self.row()?])?;
                Target::Poster(self.zone, &card.id, &card.open)
            }
            Zone::Details => Target::Details,
        })
    }

    fn take(&mut self, data: Film, now: Instant) -> bool {
        let prior_description = self.reading.as_ref().map(|_| self.about().1.to_owned());
        let previous = std::mem::replace(&mut self.data, data);
        let before = self.target(&previous);
        if previous.id != self.data.id || previous.series.is_some() != self.data.series.is_some() {
            self.art_motion = ArtMotion::default();
        } else {
            if previous.logo != self.data.logo {
                self.art_motion.logo = Move::at(0.0);
                self.art_motion.resident_logo = false;
                self.art_motion.check_logo_residency = true;
            }
            if previous.backdrop != self.data.backdrop { self.art_motion.picture = Move::at(0.0); }
        }
        if previous.id != self.data.id || previous.rating != self.data.rating { self.draft = None }
        if previous.id != self.data.id || previous.overview != self.data.overview { self.reading = None }
        let old_season = self.season;
        let old_part = previous.series.as_ref().and_then(|s| s.seasons.get(self.season))
            .and_then(|s| s.episodes.get(self.episode))
            .zip(self.span_pick)
            .and_then(|(e,n)| e.spans.get(n).map(|p| (&e.id,&p.id)));
        self.settle(Some(&previous), now);
        self.span_pick = old_part.and_then(|(episode,part)| {
            self.on().filter(|e| &e.id == episode)?.spans.iter().position(|p| &p.id == part)
        });
        if prior_description.as_deref().is_some_and(|prior| prior != self.about().1) {
            self.reading = None;
        }
        let old = previous.series.as_ref().and_then(|s| s.seasons.get(old_season));
        let new = self.data.series.as_ref().and_then(|s| s.seasons.get(self.season));
        self.lifts.retain(|n| {
            old.zip(new).filter(|(a, b)| a.label == b.label)
                .and_then(|(a, b)| a.episodes.get(n).zip(b.episodes.get(n)))
                .is_some_and(|(a, b)| a.id == b.id && (!a.id.is_empty() || (a.title == b.title && a.meta == b.meta)))
        });
        if !self.buttons().iter().any(|b| b.0 == self.button) { self.button = Button::Play }
        if let Some(old) = previous.franchise.as_ref().and_then(|row| row.cards.get(self.at[3])) {
            self.return_movie = Some(old.id.clone());
        }
        self.restore_movie();
        for r in 0..ROWS.len() { self.at[r] = self.at[r].min(self.count(r).saturating_sub(1)) }
        // A pending box set restores its movie on the next reply. Other
        // vanished rows have no item to scroll to or accept a press.
        let waiting = self.zone == Zone::Franchise && self.data.box_pending && self.data.franchise.is_none();
        if !waiting && !self.zones().contains(&self.zone) {
            self.zone = Zone::Buttons;
            self.button = Button::Play;
            self.pointed = false;
        }
        self.follow(now);
        previous.id == self.data.id && before.is_some() && before == self.target(&self.data)
    }
    fn restore_movie(&mut self) {
        if self.data.box_pending && self.data.franchise.is_none() { return }
        let saved = self.return_movie.take();
        let Some(row) = &self.data.franchise else {
            if self.zone == Zone::Franchise {
                self.zone = Zone::Buttons;
                self.pointed = false;
            }
            return;
        };
        let wanted = saved.as_deref().unwrap_or(&self.data.id);
        self.at[3] = row.cards.iter().position(|c| c.id == wanted)
            .or_else(|| row.cards.iter().position(|c| c.id == self.data.id)).unwrap_or_default();
    }

    fn posters(&self, r: usize) -> Option<&crate::view::Row> {
        match r {
            2 => self.data.similar.as_ref(),
            3 => self.data.franchise.as_ref(),
            _ => None,
        }
    }

    fn count(&self, r: usize) -> usize {
        match r {
            0 => self.data.cast.len(),
            1 => self.data.trailers.len(),
            _ => self.posters(r).map_or(0, |s| s.cards.len()),
        }
    }
    fn buttons(&self) -> Vec<(Button, Icon, &str)> {
        let d = &self.data;
        let (words, resume) = self.on().filter(|e| !e.play.is_empty()).map_or((if d.resume { tr(K::DetailResume,"Resume") } else { tr(K::CommonPlay,"Play") }, d.resume), |e| (&e.play, e.resume));
        let mut all = vec![(Button::Play, Icon::Play, words)];
        if resume { all.push((Button::Restart, Icon::Restart, tr(K::DetailStartOver,"Start Over"))) }
        all.push(if d.listed { (Button::List, Icon::Bookmarked, tr(K::LugeInWatchlist,"In Watchlist")) } else { (Button::List, Icon::Bookmark, tr(K::DetailWatchlist,"Watchlist")) });
        if d.options { all.push((Button::Options, Icon::Gear, tr(K::FiltersOptions,"Options"))) }
        all.push((Button::More, Icon::More, tr(K::DetailMore,"More")));
        if d.series.as_ref().is_some_and(|s| s.seasons_failed) {
            all.push((Button::Retry, Icon::Restart, tr(K::CommonRetry,"Retry")));
        }
        all
    }
    fn zones(&self) -> Vec<Zone> {
        let mut z = Vec::new();
        if !self.about().1.trim().is_empty() { z.push(Zone::Synopsis) }
        if self.met && self.on().is_some_and(|e| e.spans.len() > 1) { z.push(Zone::EpisodePart) }
        if self.data.rating >= 0.0 { z.push(Zone::Rating) }
        z.push(Zone::Buttons);
        if let Some(s) = self.data.series.as_ref().filter(|s| !s.seasons.is_empty()) { z.push(Zone::Seasons); if s.seasons.get(self.season).is_some_and(|s| !s.episodes.is_empty()) { z.push(Zone::Episodes) } }
        for r in [0, 1, 3, 2] {
            if r == 3 && self.data.franchise.as_ref().is_some_and(|row| row.explore.is_some()) {
                z.push(Zone::FranchiseHeading);
            }
            if self.count(r) > 0 { z.push(ROWS[r]) }
        }
        if !self.data.facts.is_empty() { z.push(Zone::Details) }
        z
    }
    fn row(&self) -> Option<usize> { ROWS.iter().position(|zone| *zone == self.zone) }

    fn places(&self) -> Places {
        let d = &self.data;
        // A series' page keeps its height: nothing under the hero moves as the focus goes from episode to episode.
        if d.series.is_some() {
            let cast = 1022.0;
            let trailers = cast + if d.cast.is_empty() { 0.0 } else { 442.0 };
            let similar = trailers + if d.trailers.is_empty() { 0.0 } else { 425.0 };
            return Places { tagline: 0.0, overview: wrap(self.about().1, 1080.0, face(22, 400), 3), over: 259.0, stars: 381.0, credit: 429.0, choices: 472.0, buttons: 538.0, cast, trailers, franchise: similar, similar, details: similar + if self.count(2) == 0 { 0.0 } else { 499.0 } };
        }
        let tagline = 336.0;
        let over = tagline + if d.tagline.is_empty() { 0.0 } else { 42.0 };
        let overview = wrap(&d.overview, 1080.0, face(22, 400), 3);
        let stars = over + if overview.is_empty() { 0.0 } else { overview.len() as f32 * 30.0 + 16.0 };
        let credit = stars + if d.rating >= 0.0 { 64.0 } else { 0.0 };
        let choices = credit + if d.credit.is_empty() { 0.0 } else { 44.0 };
        let buttons = choices + if d.choices.is_empty() { 0.0 } else { 74.0 };
        let cast = buttons + 114.0;
        let trailers = cast + if d.cast.is_empty() { 0.0 } else { 442.0 };
        let franchise = trailers + if d.trailers.is_empty() { 0.0 } else { 425.0 };
        let similar = franchise + if self.count(3) == 0 { 0.0 } else { 499.0 };
        let details = similar + if self.count(2) == 0 { 0.0 } else { 499.0 };
        Places { tagline, overview, over, stars, credit, choices, buttons, cast, trailers, franchise, similar, details }
    }
    /// Moves the page and the row to the part with the focus.
    fn follow(&mut self, now: Instant) {
        self.lifts.focus((self.zone == Zone::Episodes).then_some(self.episode), now);
        if self.pointed { return }
        let p = self.places();
        let low = match self.zone {
            Zone::Synopsis | Zone::EpisodePart | Zone::Rating | Zone::Buttons | Zone::Seasons | Zone::Episodes => 0.0,
            Zone::Cast => {
                let who = &self.data.cast[self.at[0]];
                let lines = wrap(&who.name, 200.0, face(24, 600), 2).len() + wrap(&who.role, 200.0, face(24, 400), 2).len();
                p.cast + 285.0 + lines.min(3) as f32 * 31.0
            }
            Zone::Trailers => p.trailers + 361.0,
            Zone::FranchiseHeading => p.franchise + 60.0,
            Zone::Franchise => p.franchise + 430.0,
            Zone::Similar => p.similar + 430.0,
            Zone::Details => p.details + 77.0 * self.data.facts.len() as f32 + 60.0,
        };
        self.scroll.go((low - LOWEST).max(0.0), 170, now);
        if let Some(r) = self.row() {
            let (w, step) = STEPS[r];
            let most = (self.count(r) as f32 * step - (step - w) - 1720.0).max(0.0);
            self.slides[r].go((self.at[r] as f32 * step + w / 2.0 - 860.0).clamp(0.0, most).round(), 110, now);
        }
        if let Some(row) = self.data.series.as_ref().and_then(|s| s.seasons.get(self.season)) {
            self.tiles.go(episode_offset(row.episodes.len(), self.episode), 110, now);
        }
        let tabs = self.tab_places();
        if let Some((x, w)) = tabs.get(self.season) {
            let all = tabs.last().map_or(0.0, |t| t.0 + t.1);
            self.tabs.go((x + w / 2.0 - 860.0).clamp(0.0, (all - 1720.0).max(0.0)).round(), 110, now);
        }
        // Play says which episode it starts while the focus is on one.
        let on = match self.zone { Zone::Buttons => Some(self.button), Zone::Episodes => Some(Button::Play), _ => None };
        for b in [Button::Play, Button::Restart, Button::List, Button::Options, Button::More, Button::Retry] {
            let n = b as usize;
            let expanded = on == Some(b);
            self.open[n].go_smooth(expanded as u8 as f32, 280, now);
            self.titles[n].go(expanded, now);
        }
    }

    fn tab_places(&self) -> Vec<(f32, f32)> {
        let mut x = 0.0;
        self.data.series.iter().flat_map(|s| &s.seasons).map(|s| { let w = wide(&s.label, face(24, 600)).round() + 48.0; x += w + 14.0; (x - w - 14.0, w) }).collect()
    }

    fn step(&mut self, key: Key, now: Instant) -> Did {
        if let Some(reader) = &mut self.reading {
            if reader.step(key) { self.reading = None }
            return Did::Scrolled
        }
        self.pointed &= key == Key::Ok;
        if self.zone == Zone::Rating {
            match key {
                Key::Left | Key::Right => {
                    let old = self.draft.unwrap_or(self.data.rating as u8);
                    self.draft = Some(if key == Key::Left { old.saturating_sub(1) } else { old.saturating_add(1).min(10) });
                    return Did::Scrolled
                }
                Key::Back if self.draft.take().is_some() => return Did::Scrolled,
                Key::Ok => {
                    if let Some(value) = self.draft.take() {
                        return Did::Call(Action::two("inlineRating", self.data.id.as_str(), value))
                    }
                    return Did::Nothing
                }
                _ => self.draft = None,
            }
        }
        if self.zone == Zone::Synopsis && key == Key::Ok {
            self.reading = Some(synopsis::Reader::new(self.about().1));
            return Did::Scrolled
        }
        if self.zone == Zone::EpisodePart {
            let at = self.span_pick.unwrap_or_default();
            if let Some(episode) = self.on() {
                let next = match key {
                    Key::Left => at.checked_sub(1),
                    Key::Right => (at + 1 < episode.spans.len()).then_some(at + 1),
                    Key::Ok => {
                        let description = self.about().1;
                        if description.is_empty() { return Did::Nothing }
                        self.reading = Some(synopsis::Reader::new(description));
                        return Did::Scrolled
                    }
                    _ => None,
                };
                if matches!(key,Key::Left | Key::Right) {
                    if next.is_none() { return Did::Nothing }
                    self.span_pick = next;
                    return Did::Moved
                }
            }
        }
        let zones = self.zones();
        let z = zones.iter().position(|z| *z == self.zone).unwrap_or(0);
        match (key, self.row()) {
            (Key::Left | Key::Right, None) if self.zone == Zone::Seasons => {
                let seasons = &self.data.series.as_ref().unwrap().seasons;
                let n = self.season as i32 + if key == Key::Right { 1 } else { -1 };
                let Some(season) = seasons.get(n.max(-1) as usize).filter(|_| n >= 0) else { return Did::Nothing };
                self.lifts = Lifts::default();
                self.met = false;
                self.span_pick = None;
                (self.season, self.episode, self.chosen) = (n as usize, season.at.min(season.episodes.len().saturating_sub(1)), true);
                self.tiles = Move::at(episode_offset(season.episodes.len(), self.episode));
                self.follow(now);
                return self.told();
            }
            (Key::Left | Key::Right, None) if self.zone == Zone::Episodes => {
                let most = self.data.series.as_ref().unwrap().seasons[self.season].episodes.len();
                match key { Key::Left if self.episode > 0 => self.episode -= 1, Key::Right if self.episode + 1 < most => self.episode += 1, _ => return Did::Nothing }
                self.chosen = true;
                self.span_pick = None;
                self.follow(now);
                return self.told();
            }
            (Key::Ok, None) if self.zone == Zone::Seasons => {
                if !zones.contains(&Zone::Episodes) { return self.told() }
                if let Some(e) = self.on().filter(|e| !e.id.is_empty()) {
                    return Did::HoldAction(None, Action::two("seasonMenu", self.data.id.as_str(), e.id.as_str()))
                }
                self.zone = Zone::Episodes
            }
            (Key::Ok, None) if self.zone == Zone::Episodes => {
                if let Some(e) = self.on().filter(|e| e.id.is_empty()) {
                    let toggle = e.gap_run.as_deref().map(|key| Action::two("toggleGap", self.data.id.as_str(), key));
                    if let Some(season) = &e.request_season {
                        let menu = Action::two("seasonRequest", self.data.id.as_str(), season.as_str());
                        return Did::HoldAction(toggle.or_else(|| Some(menu.clone())), menu)
                    }
                    if let Some(toggle) = toggle { return Did::Call(toggle) }
                }
                return match self.play(false) {
                    Did::Call(play) if play.name == "playEpisode" =>
                        Did::HoldAction(Some(play), Action::two("episodeMenu", self.data.id.as_str(), self.on().unwrap().id.as_str())),
                    other => other,
                }
            }
            (Key::Up, _) if z == 0 => return Did::Up,
            (Key::Down, _) if z + 1 < zones.len() => self.zone = zones[z + 1],
            (Key::Up, _) if z > 0 => self.zone = zones[z - 1],
            (Key::Left, Some(r)) if self.at[r] > 0 => self.at[r] -= 1,
            (Key::Right, Some(r)) if self.at[r] + 1 < self.count(r) => self.at[r] += 1,
            (Key::Left | Key::Right, None) if self.zone == Zone::Buttons => {
                let all = self.buttons();
                let n = all.iter().position(|b| b.0 == self.button).unwrap_or(0) as i32 + if key == Key::Right { 1 } else { -1 };
                match all.get(n.max(-1) as usize) { Some(b) if n >= 0 => self.button = b.0, _ => return Did::Nothing }
            }
            (Key::Ok, None) if self.zone == Zone::Buttons => return match self.button {
                Button::List => {
                    self.data.listed = !self.data.listed;
                    let name = if self.data.series.is_some() { "seriesList" } else { "watchlist" };
                    Did::Call(Action::two(name, self.data.id.as_str(), self.data.listed))
                }
                Button::Play => self.play(false),
                Button::Restart => self.play(true),
                Button::Options => Did::Call(Action::one(if self.data.series.is_some() { "seriesOptions" } else { "options" }, self.data.id.as_str())),
                Button::More => Did::Call(Action::one(if self.data.series.is_some() { "seriesMore" } else { "more" }, self.data.id.as_str())),
                Button::Retry => Did::Call(Action::one("seriesRetry", self.data.id.as_str())),
            },
            (Key::Ok, None) if self.zone == Zone::FranchiseHeading => {
                return self.data.franchise.as_ref().and_then(|row| row.explore.clone()).map_or(Did::Nothing, Did::Open)
            }
            (Key::Ok, Some(0)) => return self.data.cast.get(self.at[0]).filter(|p| !p.id.is_empty()).map_or(Did::Nothing, |p| Did::Open(("grid".into(), format!("person:{}", p.id)))),
            (Key::Ok, Some(1)) => return Did::Call(Action::two("trailer", self.data.id.as_str(), self.at[1])),
            (Key::Ok, Some(r)) => {
                let Some(card) = self.posters(r).and_then(|row| row.cards.get(self.at[r])) else { return Did::Nothing };
                // The current film is an anchor, never another copy on the Back stack.
                if r == 3 && card.id == self.data.id { return Did::Nothing }
                return Did::tap_card(card)
            }
            _ => return Did::Nothing,
        }
        if self.zone == Zone::Episodes { (self.met, self.chosen) = (true, true) }
        if self.zone == Zone::Seasons && self.on().is_none_or(|episode| episode.spans.len() < 2) { self.met = false; }
        self.follow(now);
        if matches!(self.zone, Zone::Seasons | Zone::Episodes) && self.on().is_none_or(|e| e.id.is_empty()) {
            return self.told()
        }
        Did::Moved
    }
    /// The seasons only answer a press: they are on the way from the buttons to the episodes.
    fn at_spot(&mut self, (part, n): Spot, press: bool) -> Did {
        if let Some(reader) = &mut self.reading {
            if press { reader.pointer = Some(n) }
            return Did::Nothing
        }
        if part != RATING { self.draft = None }
        let seasons = self.data.series.as_ref().map_or(&[][..], |s| &s.seasons);
        match part {
            RATING if n <= 10 && self.data.rating >= 0.0 => {
                self.zone = Zone::Rating;
                if press { self.draft = Some(n as u8) }
            }
            SYNOPSIS => self.zone = Zone::Synopsis,
            EPISODE_PART => {
                if self.on().is_none_or(|e| n >= e.spans.len()) { return Did::Nothing }
                self.met = true;
                self.span_pick = Some(n);
                self.zone = Zone::EpisodePart;
            }
            FRANCHISE_HEADING => {
                if self.data.franchise.as_ref().is_none_or(|row| row.explore.is_none()) { return Did::Nothing }
                self.zone = Zone::FranchiseHeading;
            }
            BUTTON => { let Some(b) = self.buttons().get(n).map(|b| b.0) else { return Did::Nothing }; (self.zone, self.button) = (Zone::Buttons, b) }
            SEASON if press => {
                self.met = false;
                let Some(season) = seasons.get(n) else { return Did::Nothing };
                if n != self.season {
                    self.lifts = Lifts::default();
                    self.span_pick = None;
                    self.episode = season.at.min(season.episodes.len().saturating_sub(1));
                    self.tiles = Move::at(episode_offset(season.episodes.len(), self.episode));
                }
                (self.zone, self.season, self.chosen, self.pointed) = (Zone::Seasons, n, true, true);
                return self.told();
            }
            EPISODE => {
                if seasons.get(self.season).is_none_or(|s| n >= s.episodes.len()) { return Did::Nothing }
                if self.episode != n { self.span_pick = None; }
                (self.zone, self.episode, self.met, self.chosen, self.pointed) = (Zone::Episodes, n, true, true, true);
                return self.told();
            }
            ROW.. => {
                let r = (part - ROW) as usize;
                if r >= ROWS.len() || n >= self.count(r) { return Did::Nothing }
                self.at[r] = n;
                self.zone = ROWS[r];
            }
            _ => return Did::Nothing,
        }
        self.pointed = true;
        Did::Moved
    }
    /// `again`: from the start.
    fn play(&self, again: bool) -> Did {
        if self.data.series.is_none() { return Did::Call(Action::two("play", self.data.id.as_str(), again)) }
        match self.on() {
            Some(e) if !e.id.is_empty() => Did::Call(Action::two("playEpisode", e.id.as_str(), again)),
            Some(e) if e.request_season.is_some() && self.zone == Zone::Episodes =>
                Did::Call(Action::two("seasonRequest",self.data.id.as_str(),e.request_season.as_deref())),
            Some(_) => Did::Say("The server doesn't have this episode.".into()),
            None => Did::Nothing,
        }
    }
}
impl Screen for Page {
    fn surface(&self) -> crate::perf::Surface { if self.zone == Zone::Episodes { crate::perf::Surface::Episodes } else { crate::perf::Surface::Detail } }
    fn covered(&mut self) { self.draft = None; }
    fn focused_play(&mut self) -> Did {
        if self.reading.is_some() { return Did::Nothing }
        match self.zone {
            Zone::Buttons | Zone::Episodes | Zone::Seasons if self.data.series.is_none() ||
                self.on().is_some_and(|e| !e.id.is_empty()) => self.play(false),
            Zone::Franchise | Zone::Similar => self.row().and_then(|r| self.posters(r)?.cards.get(self.at[r]))
                .map_or(Did::Nothing, Did::play_card),
            _ => Did::Nothing,
        }
    }
    fn key(&mut self, key: Key, now: Instant) -> Did { self.step(key, now) }
    fn point(&mut self, at: Spot, press: bool, now: Instant) -> Did {
        let did = self.at_spot(at, press);
        self.lifts.focus((self.zone == Zone::Episodes).then_some(self.episode), now);
        did
    }
    fn renew(&mut self, data: Data, now: Instant) { if let Data::Film(d) = data { self.take(*d, now); } }
    fn renew_front(&mut self, data: Data, now: Instant) -> Did {
        let owner = self.surface();
        let gap = self.chosen && self.on().is_none_or(|episode| episode.id.is_empty());
        if let Data::Film(d) = data {
            if !self.take(*d, now) { crate::perf::target_replaced(owner) }
        }
        if gap && self.on().is_some_and(|episode| !episode.id.is_empty()) { self.told() }
        else { Did::Nothing }
    }
    fn barred(&self) -> bool { false }
    fn still(&self) -> Option<&str> { self.data.backdrop.as_deref().filter(|_| self.data.series.is_none()) }
    fn moving(&self, now: Instant) -> bool { self.art_motion.moving(now) || self.lifts.moving(now) || self.titles.iter().any(|t| t.moving(now)) || self.scroll.moving(now) || self.slides.iter().chain(&self.open).chain(&self.presses).chain([&self.tabs, &self.tiles]).any(|m| m.moving(now)) }

    fn prepare_art(&mut self, art: &crate::pictures::Pictures) {
        if !std::mem::take(&mut self.art_motion.check_logo_residency) { return }
        let Some(url) = self.data.logo.as_deref().filter(|url| !url.is_empty()) else { return };
        let height = if self.data.series.is_some() { 120 } else { 156 };
        if art.there(url, 500, height, Fit::Whole).is_some()
            || art.there(url, crate::TITLE_LOGO_WIDTH, 162, Fit::Whole).is_some()
        {
            self.art_motion.resident_logo = true;
            self.art_motion.logo = Move::at(1.0);
        }
    }

    fn draw(&mut self, ui: &mut Ui) {
        let now = ui.now;
        if let Some(reader) = &self.reading {
            ui.art.finish_focus();
            return reader.draw(ui, &self.data.title)
        }
        if !ui.away && self.zone != Zone::Details { expect_cue() }
        self.lifts.focus((self.zone == Zone::Episodes && !ui.away).then_some(self.episode), now);
        self.press(!ui.away && ui.pressed(), now);
        if reduced() {
            for title in &mut self.titles { title.snap() }
        }
        let up = self.scroll.px(now);
        let series = self.data.series.is_some();
        let image_height = if series { 608 } else { 1080 };
        let baseline = if series { 195.0 } else { 272.0 };
        let (image, mut title_art, waiting) = self.offer_art(&mut ui.art, now, reduced(), up);
        if waiting { ui.wake() }
        if let Some(p) = image.filter(|_| !series || up < image_height as f32) {
            let strength = self.art_motion.picture.decorative(now);
            if strength > 0.0 {
                picture(p, 0.0, if series { -up } else { 0.0 }, 1920.0, image_height as f32, 0.0, strength);
            }
        }
        if let Some(p) = &mut title_art { p.shown = self.art_motion.logo.decorative(now); }
        ui.art.finish_focus();
        if series && up < 1000.0 { self.seasons(ui, up) }
        let p = self.places();
        if up < 700.0 { self.top(ui, &p, up, title_art, baseline) }
        self.cast(ui, p.cast - up);
        self.trailers(ui, p.trailers - up);
        self.poster_row(ui, 3, p.franchise - up);
        self.poster_row(ui, 2, p.similar - up);
        self.details(p.details - up);
    }
}
impl Page {
    fn seasons(&self, ui: &mut Ui, up: f32) {
        let Some(series) = &self.data.series else { return };
        let from = LEFT - self.tabs.sample(ui.now, self.zone == Zone::Seasons).round();
        for (n, ((x, w), season)) in self.tab_places().into_iter().zip(&series.seasons).enumerate() {
            let (x, y, here) = (from + x, 618.0 - up, n == self.season);
            if !(-400.0..1920.0).contains(&x) { continue }
            spot(x, y, w, 52.0, (SEASON, n));
            let on = here && self.zone == Zone::Seasons && !ui.away;
            if on { cue(x, y, w, 52.0, 0.0, 1080.0); glow(x, y, w, 52.0, 26.0); fill(x - 2.0, y - 2.0, w + 4.0, 56.0, 28.0, white(0.88)) }
            fill(x, y, w, 52.0, 26.0, if on { TEXT } else if here { white(0.2) } else { PANEL });
            put(&season.label, x + 24.0, y + 12.0, face(24, if here { 600 } else { 500 }), if on { rgb(8, 9, 10) } else if here { white(1.0) } else { GREY });
        }
        let Some(season) = series.seasons.get(self.season) else { return };
        let from = LEFT - self.tiles.sample(ui.now, self.zone == Zone::Episodes).round();
        for (n, e) in season.episodes.iter().enumerate() {
            let (x, y) = (from + n as f32 * TILE.1, 696.0 - up);
            if !(-352.0 - TILE.1..1920.0 + TILE.1).contains(&x) { continue }
            let here = n == self.episode;
            spot(x, y, 352.0, 270.0, (EPISODE, n));
            let on = here && self.zone == Zone::Episodes && !ui.away;
            let b = self.lifts.bounds(n, x, y, ui.now, on);
            if on { cue(b.0, b.1, b.2, b.3, 0.0, 1080.0); glow(b.0, b.1, b.2, b.3, 16.0); fill(b.0 - 3.0, b.1 - 3.0, b.2 + 6.0, b.3 + 6.0, 19.0, white(0.92)) }
            ui.art.set_cover_visible(on || cover_visible(b));
            ui.art(e.image.as_deref().unwrap_or(""), (352, 198), b, 16.0, rgb(26, 29, 39));
            ui.art.set_cover_visible(true);
            // The others step back.
            let opacity = self.lifts.opacity(n, ui.now, on);
            let light = opacity * if here { 1.0 } else { 0.78 };
            over(e.progress, e.watched, b.0, b.1, b.2, b.3);
            if !here { fill(b.0, b.1, b.2, b.3, 16.0, [7.0 / 255.0, 8.0 / 255.0, 9.0 / 255.0, 0.42]) }
            if !e.badge.is_empty() {
                let w = wide(&e.badge, face(22, 600)).round() + 20.0;
                fill(x + 10.0, y + 10.0, w, 34.0, 17.0, [0.0, 0.0, 0.0, 0.72]);
                put(&e.badge, x + 20.0, y + 14.0, face(22, 600), TEXT);
            }
            // The rail sits on the solid page ground. Fade the composed still,
            // badge and progress together without another texture or fetch.
            if opacity < 1.0 {
                let edge = if on { 3.0 } else { 0.0 };
                fill(b.0 - edge, b.1 - edge, b.2 + 2.0 * edge, b.3 + 2.0 * edge, 16.0 + edge, faint(rgb(7, 8, 9), 1.0 - opacity));
            }
            put(&cut(&e.title, 352.0, face(22, 600)), x, y + 211.0, face(22, 600), white(light));
            put(&cut(&e.meta, 352.0, face(22, 400)), x, y + 240.0, face(22, 400), faint(GREY, light));
        }
    }

    fn offer_art(&mut self, art: &mut crate::pictures::Pictures, now: Instant, still: bool, up: f32)
        -> (Option<Picture>, Option<Picture>, bool)
    {
        let series = self.data.series.is_some();
        let (h, fit, logo_h, baseline) = if series { (608, Fit::Series, 120, 195.0) }
            else { (1080, Fit::Film, 156, 272.0) };
        let backdrop = self.data.backdrop.as_deref().unwrap_or("");
        let logo = self.data.logo.as_deref().unwrap_or("");
        let image = if series && up >= h as f32 { art.ready(backdrop, 1920, h, fit, now) }
            else { art.detail_backdrop(backdrop, 1920, h, fit, now) };
        let title = if up >= baseline { art.ready(logo, 500, logo_h, Fit::Whole, now) }
            else { art.title_logo(logo, 500, logo_h, now, true) };
        let missing_image = backdrop.is_empty() || art.failed(backdrop, 1920, h, fit);
        let missing_logo = logo.is_empty() || art.failed(logo, 500, logo_h, Fit::Whole);
        let waiting = self.art_motion.update(now, art.returning(), still, title, image, missing_logo, missing_image);
        (image, title, waiting)
    }

    fn top(&self, ui: &mut Ui, p: &Places, up: f32, art: Option<Picture>, baseline: f32) {
        let d = &self.data;
        let soft = faint(TEXT, 0.88);
        let (parts, _, rest) = self.about();
        // The line of facts of a series is higher up.
        let (line, top, font) = if d.series.is_some() { (77.0, 112.0, face(72, 900)) }
            else { (0.0, 180.0, face(76, 900)) };
        let fallback = 1.0 - art.map_or(0.0, |p| p.shown);
        if fallback > 0.0 {
            put(&cut(&d.title, 1400.0, font), LEFT, top - up, font, faint(TEXT, fallback));
        }
        if let Some(p) = art { picture(p, LEFT, baseline - p.h - up, p.w, p.h, 0.0, p.shown) }
        let mut x = LEFT;
        if !d.chip.is_empty() {
            let w = spaced_wide(&d.chip, face(22, 900), 1.0).round() + 1.0 + 16.0;
            outline(x, 288.0 - line - up, w, 32.0, 3.0, 1.0, white(0.7), white(0.0));
            spaced(&d.chip, x + 8.0, 291.0 - line - up, face(22, 900), soft, 1.0);
            x += w + 12.0;
        }
        let how = Facts { plain: soft, score: white(1.0), dot: white(0.45), mark: white(0.72), before: 12.0, after: 12.0, logo: (129, 17), logo_gap: 10.0, dot_face: face(24, 600) };
        x = facts(ui, &how, parts, x, 289.0 - line - up, 1500.0);
        if let Some(l) = rest {
            ui.icon(Icon::Ring((l.part * 100.0).round() as u8), x + 14.0, 290.0 - line - up, 28, 28, white(1.0));
            put(&l.text, x + 50.0, 289.0 - line - up, face(24, 600), white(1.0));
        }
        put(&cut(&d.tagline, 1080.0, face(24, 400)), LEFT, p.tagline - 1.0 - up, face(24, 400), faint(TEXT, 0.72));
        if !p.overview.is_empty() {
            let h = p.overview.len() as f32 * 30.0 + 8.0;
            spot(LEFT, p.over - up - 4.0, 1080.0, h, (SYNOPSIS, 0));
            if !ui.away && self.zone == Zone::Synopsis {
                cue(LEFT, p.over - up - 4.0, 1080.0, h, 0.0, 1080.0);
                outline(LEFT - 8.0, p.over - up - 4.0, 1096.0, h, 8.0, 2.0, TEXT, white(0.08));
            }
        }
        for (n, line) in p.overview.iter().enumerate() { put(line, LEFT, p.over + 2.0 + n as f32 * 30.0 - up, face(22, 400), TEXT); }
        if d.rating >= 0.0 {
            let rating = self.draft.map(f32::from).unwrap_or(d.rating);
            let stars = LEFT + if d.rating > 0.0 { 52.0 } else { 0.0 };
            if !ui.away && self.zone == Zone::Rating {
                cue(stars, p.stars - up, 174.0, 40.0, 0.0, 1080.0);
                outline(stars, p.stars - up, 174.0, 40.0, 10.0, 2.0, TEXT, white(0.08));
            }
            if d.rating > 0.0 {
                spot(LEFT, p.stars - up, 44.0, 40.0, (RATING, 0));
                ui.icon(Icon::Erase, LEFT + 10.0, p.stars + 8.0 - up, 24, 24, GREY);
            }
            for n in 0..10 { spot(stars + 10.0 + n as f32 * 16.0, p.stars - up, 16.0, 40.0, (RATING, n+1)); }
            // The server counts halves: 1 to 10.
            for n in 0..5 {
                let (x, y, part) = (stars + 14.0 + n as f32 * 32.0, p.stars + 8.0 - up, rating / 2.0 - n as f32);
                if part < 1.0 { ui.icon(Icon::Star, x, y, 24, 24, white(0.28)) }
                if part <= 0.0 { continue }
                if part < 1.0 { plx_gfx::gfx::clip_set(x, y, 12.0, 24.0) }
                ui.icon(Icon::Star, x, y, 24, 24, rgb(245, 200, 76));
                if part < 1.0 { plx_gfx::gfx::clip_clear() }
            }
            put(tr(K::DetailRatingRate, "Rate"), stars + 180.0, p.stars + 7.0 - up, face(22, 500), GREY);
        }
        if let Some(episode) = self.on().filter(|e| self.met && e.spans.len() > 1) {
            let mut x = LEFT + 440.0;
            let y = p.stars - up;
            for (n,part) in episode.spans.iter().enumerate() {
                let label = format!("E{}",part.number);
                let width = (wide(&label, face(22,600)) + 36.0).ceil();
                let selected = n == self.span_pick.unwrap_or_default();
                let on = self.zone == Zone::EpisodePart && selected && !ui.away;
                spot(x,y,width,40.0,(EPISODE_PART,n));
                fill(x,y,width,40.0,20.0,if selected { TEXT } else { PANEL });
                if on {
                    cue(x,y,width,40.0,0.0,1080.0);
                    outline(x-3.0,y-3.0,width+6.0,46.0,23.0,2.0,TEXT,white(0.0));
                }
                put(&label,x+18.0,y+7.0,face(22,600),if selected { rgb(8,9,10) } else { TEXT });
                x += width+12.0;
            }
        }
        put(&d.credit, LEFT, p.credit - 1.0 - up, face(22, 500), white(0.62));
        let mut x = LEFT;
        for (label, value) in &d.choices {
            spaced(label, x, p.choices - up, face(22, 700), faint(TEXT, 0.6), 1.0);
            let value = cut(value, 420.0, face(22, 400));
            put(&value, x, p.choices + 28.0 - up, face(22, 400), faint(TEXT, 0.82));
            x += wide(&value, face(22, 400)).round().max(spaced_wide(label, face(22, 700), 1.0).round() + 1.0).max(120.0) + 44.0;
        }
        let (mut x, y) = (LEFT, p.buttons - up);
        for (at, (b, icon, label)) in self.buttons().into_iter().enumerate() {
            let n = b as usize;
            // A preceding capsule still shifts the focused control while it
            // contracts. Nothing to its right can move that destination.
            let shifts = !ui.away && self.zone == Zone::Buttons && n <= self.button as usize;
            let open = self.open[n].sample(ui.now, shifts);
            let main = b == Button::Play;
            // On a series Play says more, with more room on both sides.
            let room = if main && d.series.is_some() { 14.0 } else { 0.0 };
            let w = (50.0 + (wide(label, face(24, 600)) + 9.0 + 2.0 * room) * open).round();
            let on = !ui.away && self.zone == Zone::Buttons && self.button == b;
            spot(x, y, w, 50.0, (BUTTON, at));
            let (left, top, width, height) = motion::capsule(x, y, w, main, self.presses[n].sample(ui.now, on));
            let radius = (height * 0.5).floor();
            if on {
                cue(left, top, width, height, 0.0, 1080.0);
                glow(left, top, width, height, radius);
                fill(left - 4.0, top - 4.0, width + 8.0, height + 8.0, radius + 4.0, if main { TEXT } else { white(0.94) });
            }
            fill(left, top, width, height, radius, if main { TEXT } else { PILL });
            let ink = if main { rgb(8, 9, 10) } else { TEXT };
            ui.icon(icon, x + 15.0, y + 15.0, 20, 20, ink);
            let title = &self.titles[n];
            if title.moving(ui.now) {
                if on { ui.animate() } else { ui.animate_art() }
            }
            let alpha = title.opacity(ui.now);
            let start = x + 44.0 + room;
            if alpha > 0.0 && start < left + width {
                // Keep the original label metrics while the capsule uncovers it.
                let clip = open < 1.0 || width < w;
                let previous = plx_gfx::gfx::rclip();
                if clip {
                    plx_gfx::gfx::rclip_set(Some(plx_gfx::gfx::RClip {
                        x0: left, y0: top, x1: left + width, y1: top + height, radius,
                    }));
                }
                put(label, start, y + 11.0, face(24, 600), faint(ink, alpha));
                if clip { plx_gfx::gfx::rclip_set(previous) }
            }
            x += w + 18.0;
        }
        if d.series.as_ref().is_some_and(|s| s.seasons_failed) {
            let words = tr(K::LugeBrowseEpisodesFailed, "Couldn’t load episodes");
            let face = face(22, 400);
            put(&cut(words, 1450.0, face), LEFT, y + 54.0, face, GREY);
        }
    }

    fn cast(&self, ui: &mut Ui, y: f32) {
        if self.data.cast.is_empty() || !(-420.0..1080.0).contains(&y) { return }
        put(&cut(tr(K::DetailCast, "Cast & Crew"), 1630.0, face(36, 600)), LEFT, y - 2.0, face(36, 600), TEXT);
        let from = LEFT - self.slides[0].sample(ui.now, self.zone == Zone::Cast).round();
        for (n, who) in self.data.cast.iter().enumerate() {
            let x = from + n as f32 * 244.0;
            if !(-444.0..2164.0).contains(&x) { continue }
            spot(x, y + 69.0, 200.0, 280.0, (ROW, n));
            let on = !ui.away && self.zone == Zone::Cast && self.at[0] == n;
            if on { cue(x, y+69.0, 200.0, 200.0, 0.0, 1080.0); glow(x, y + 69.0, 200.0, 200.0, 100.0); fill(x - 2.0, y + 67.0, 204.0, 204.0, 102.0, white(0.88)) }
            // The web app shows the upper part of a portrait: its top is the circle's top.
            ui.art.set_cover_visible(on || cover_visible((x, y + 69.0, 200.0, 200.0)));
            let photo = ui.art.get(&who.photo, 200, 300, Fit::Cover, ui.now);
            ui.art.set_cover_visible(true);
            match photo {
                Some(p) => { fill(x, y + 69.0, 200.0, 200.0, 100.0, PANEL); plx_gfx::gfx::draw_tex_uv(p.tex, [0.0, 0.0, 1.0, 2.0 / 3.0], x, y + 69.0, 200.0, 200.0, 100.0, white(p.shown).as_ptr()) }
                None => fill(x, y + 69.0, 200.0, 200.0, 100.0, PANEL),
            }
            let mut line = y + 286.0;
            for (words, f, ink) in [(&who.name, face(24, 600), TEXT), (&who.role, face(24, 400), GREY)] {
                for l in wrap(words, 200.0, f, 2) { centred(&l, x + 100.0, line, f, ink); line += 31.0 }
            }
        }
    }

    fn trailers(&self, ui: &mut Ui, y: f32) {
        if self.data.trailers.is_empty() || !(-420.0..1080.0).contains(&y) { return }
        put(&cut(tr(K::DetailTrailers, "Trailers & More"), 1630.0, face(36, 600)), LEFT, y - 2.0, face(36, 600), TEXT);
        let from = LEFT - self.slides[1].sample(ui.now, self.zone == Zone::Trailers).round();
        for (n, t) in self.data.trailers.iter().enumerate() {
            let (x, top) = (from + n as f32 * 512.0, y + 55.0);
            if !(-976.0..2432.0).contains(&x) { continue }
            spot(x, top, 464.0, 310.0, (ROW + 1, n));
            if !ui.away && self.zone == Zone::Trailers && self.at[1] == n { cue(x, top, 464.0, 261.0, 0.0, 1080.0); glow(x, top, 464.0, 261.0, 18.0); fill(x - 2.0, top - 2.0, 468.0, 265.0, 20.0, white(0.88)) }
            ui.art.set_cover_visible(cover_visible((x, top, 464.0, 261.0)));
            ui.art(&t.image, (464, 261), (x, top, 464.0, 261.0), 18.0, PANEL);
            ui.art.set_cover_visible(true);
            if !t.length.is_empty() {
                let w = wide(&t.length, face(22, 400)).round() + 12.0;
                fill(x + 458.0 - w, top + 227.0, w, 28.0, 4.0, [0.0, 0.0, 0.0, 0.7]);
                put(&t.length, x + 464.0 - w, top + 228.0, face(22, 400), TEXT);
            }
            put(&cut(&t.title, 464.0, face(24, 600)), x, top + 276.0, face(24, 600), TEXT);
        }
    }

    fn poster_row(&self, ui: &mut Ui, r: usize, y: f32) {
        let Some(row) = self.posters(r).filter(|_| (-500.0..1080.0).contains(&y)) else { return };
        if r == 3 && row.explore.is_some() {
            let font = face(36, 600);
            let title = cut(&row.title, 1400.0, font);
            let w = wide(&title, font).round() + 52.0;
            spot(LEFT, y - 8.0, w, 57.0, (FRANCHISE_HEADING, 0));
            if self.zone == Zone::FranchiseHeading && !ui.away {
                outline(LEFT - 9.0, y - 8.0, w + 9.0, 57.0, 9.0, 2.0, TEXT, white(0.08));
                cue(LEFT, y - 8.0, w, 57.0, 0.0, 1080.0);
            }
            put(&title, LEFT, y - 2.0, font, TEXT);
            ui.icon(Icon::Chevron, LEFT + w - 34.0, y + 9.0, 24, 24, TEXT);
        } else {
            put(&row.title, LEFT, y - 2.0, face(36, 600), TEXT);
        }
        let from = LEFT - self.slides[r].sample(ui.now, self.zone == ROWS[r]).round();
        for (n, card) in row.cards.iter().enumerate() {
            let (x, top) = (from + n as f32 * 216.0, y + 81.0);
            if !(-392.0..2136.0).contains(&x) { continue }
            spot(x, top, 176.0, 330.0, (ROW + r as u8, n));
            let on = !ui.away && self.zone == ROWS[r] && self.at[r] == n;
            if on { cue(x, top, 176.0, 264.0, 0.0, 1080.0) }
            ui.art.set_cover_visible(on || cover_visible((x, top, 176.0, 264.0)));
            crate::draw::card(ui, (ROW + r as u8, n), card, x, top, (176.0, 264.0), (6.0, 9.0), on);
            ui.art.set_cover_visible(true);
        }
    }

    fn details(&self, y: f32) {
        if self.data.facts.is_empty() || y > 1080.0 { return }
        put(&cut(tr(K::DetailDetails, "Details"), 1630.0, face(36, 600)), LEFT, y - 2.0, face(36, 600), TEXT);
        for (n, (label, value)) in self.data.facts.iter().enumerate() {
            let top = y + 45.0 + n as f32 * 77.0;
            if n > 0 { fill(LEFT, top, 1400.0, 2.0, 0.0, white(0.08)) }
            spaced(label, LEFT, top + 25.0, face(24, 700), GREY, 2.0);
            put(&cut(value, 1056.0, face(24, 400)), 444.0, top + 25.0, face(24, 400), TEXT);
        }
    }
}

fn cover_visible((x, y, w, h): (f32, f32, f32, f32)) -> bool {
    x < 1920.0 && y < 1080.0 && x + w > 0.0 && y + h > 0.0
}

#[cfg(test)]
mod focus_tests {
    use super::*;
    use serde_json::json;

    pub(super) fn series(seasons: &[(&str, &[&str], usize)], season: usize) -> Film {
        let seasons = seasons.iter().map(|(label, ids, at)| {
            let episodes = ids.iter().map(|id| json!({
                "id":id, "title":id, "meta":"", "progress":0, "watched":false, "badge":"",
                "parts":[], "overview":"", "play":"", "resume":false
            })).collect::<Vec<_>>();
            json!({"label":label, "episodes":episodes, "at":at})
        }).collect::<Vec<_>>();
        serde_json::from_value(json!({
            "id":"s", "title":"S", "chip":"", "parts":[], "tagline":"", "overview":"",
            "rating":0, "credit":"", "choices":[], "resume":false, "listed":false, "options":false,
            "cast":[], "trailers":[], "facts":[], "series":{"started":false, "season":season, "seasons":seasons}
        })).unwrap()
    }

    #[test]
    fn detail_art_waits_for_the_pair_then_fades_from_the_first_frame_clock() {
        use crate::pictures::Pictures;
        for (is_series, logo_at, image_at) in [(false, 120, 290), (true, 120, 600), (false, 400, 120),
            (true, 2500, 120), (false, 2500, 2500)]
        {
            let start = Instant::now();
            let (h, fit, logo_h) = if is_series { (608, Fit::Series, 120) } else { (1080, Fit::Film, 156) };
            let mut data = series(&[], 0);
            if !is_series { data.series = None; }
            data.logo = Some("mark".into());
            data.backdrop = Some("image".into());
            let mut page = Page::new(data, start);
            let mut art = Pictures::fixture();
            let together = u64::max(logo_at, image_at).min(300);
            let logo_due = logo_at.max(together);
            let image_due = image_at.max(together);
            let mut frames = vec![0, 289, 299, 300, 1999, 2000, 2120, 2500];
            for due in [logo_due, image_due] {
                frames.extend([due - 1, due, due + 30, due + 60, due + 120]);
            }
            frames.sort_unstable();
            frames.dedup();
            let (mut logo_seeded, mut image_seeded) = (false, false);
            for ms in frames {
                let t = start + Duration::from_millis(ms);
                if ms >= logo_at && !logo_seeded {
                    art.seed("mark", 500, logo_h, Fit::Whole, Some(2), t);
                    logo_seeded = true;
                }
                if ms >= image_at && !image_seeded {
                    art.seed("image", 1920, h, fit, Some(1), t);
                    image_seeded = true;
                }
                let (_, logo, _) = page.offer_art(&mut art, t, false, 0.0);
                let expected = |due| 1.0 - (1.0 - (ms.saturating_sub(due) as f32 / 120.0).min(1.0)).powi(3);
                let title_strength = page.art_motion.logo.decorative(t);
                let text_strength = 1.0 - title_strength;
                assert!((title_strength - expected(logo_due)).abs() <= 0.01, "logo at {ms}");
                assert!((page.art_motion.picture.decorative(t) - expected(image_due)).abs() <= 0.01, "image at {ms}");
                assert!(text_strength > 0.0 || logo.is_some_and(|p| p.tex == 2));
                assert_eq!(page.data.title, "S");
            }
        }
    }

    #[test]
    fn detail_art_in_memory_is_opaque_on_open_and_back_and_missing_art_uses_text() {
        use crate::pictures::{PageArt, Pictures};
        let now = Instant::now();
        let mut data = series(&[], 0);
        data.logo = Some("mark".into());
        data.backdrop = Some("image".into());
        let mut art = Pictures::fixture();
        art.seed("mark", 880, 162, Fit::Whole, Some(2), now);
        let mut page = Page::new(data.clone(), now);
        page.prepare_art(&art);
        let (_, mark, waiting) = page.offer_art(&mut art, now, false, 0.0);
        assert!(!waiting && mark.is_some());
        assert_eq!(page.art_motion.logo.decorative(now), 1.0);
        assert_eq!(page.art_motion.picture.decorative(now), 0.0);

        let landed = now + Duration::from_millis(100);
        art.seed("image", 1920, 608, Fit::Series, Some(1), landed);
        page.offer_art(&mut art, landed, false, 0.0);
        assert_eq!(page.art_motion.picture.decorative(landed), 0.0);
        let half = landed + Duration::from_millis(60);
        page.offer_art(&mut art, half, false, 0.0);
        assert_eq!(page.art_motion.picture.decorative(half), 0.875);
        assert_eq!(page.art_motion.logo.decorative(half), 1.0, "Home's resident logo stays opaque");

        art.start_page(Some(&PageArt::default()));
        page.offer_art(&mut art, half, false, 0.0);
        assert_eq!(page.art_motion.logo.decorative(half), 1.0);
        assert_eq!(page.art_motion.picture.decorative(half), 1.0);

        let mut art = Pictures::fixture();
        let mut page = Page::new(data, now);
        page.offer_art(&mut art, now, true, 0.0);
        let due = now + Duration::from_millis(100);
        art.seed("mark", 500, 120, Fit::Whole, None, due);
        art.seed("image", 1920, 608, Fit::Series, Some(1), due);
        let (_, logo, waiting) = page.offer_art(&mut art, due, true, 0.0);
        assert!(!waiting && logo.is_none());
        assert_eq!(page.art_motion.logo.decorative(due), 0.0);
        assert_eq!(page.art_motion.picture.decorative(due), 1.0);
    }

    #[test]
    fn renewed_detail_uses_the_logo_resident_before_the_frame_uploads() {
        use crate::pictures::Pictures;
        for is_series in [false, true] {
            for resident in [false, true] {
                let start = Instant::now();
                let changed = start + Duration::from_millis(100);
                let mut data = series(&[], 0);
                if !is_series { data.series = None; }
                data.backdrop = Some("backdrop".into());
                if !is_series { data.logo = Some("old-mark".into()); }
                let mut page = Page::new(data.clone(), start);
                let mut art = Pictures::fixture();
                page.prepare_art(&art);
                assert!(page.offer_art(&mut art, start, false, 0.0).1.is_none());
                data.logo = Some("mark".into());
                page.renew(Data::Film(Box::new(data)), changed);

                if resident {
                    let size = if is_series { (500, 120) } else { (crate::TITLE_LOGO_WIDTH, 162) };
                    art.seed("mark", size.0, size.1, Fit::Whole, Some(1), start);
                }
                page.prepare_art(&art);
                if !resident {
                    let height = if is_series { 120 } else { 156 };
                    art.seed("mark", 500, height, Fit::Whole, Some(1), changed);
                }
                let (_, logo, waiting) = page.offer_art(&mut art, changed, false, 0.0);
                assert!(logo.is_some());
                assert_eq!(waiting, !resident);
                assert_eq!(page.art_motion.logo.decorative(changed), if resident { 1.0 } else { 0.0 });
            }
        }
    }

    #[test]
    fn episode_rail_clamps_at_both_margins() {
        let now = Instant::now();
        let long = ["a","b","c","d","e","f","g","h","i","j"];
        let data = || series(&[("One", &long, 0), ("Two", &["k","l","m"], 2), ("Three", &["n"], 0)], 0);
        let mut page = Page::new(data(), now);
        page.key(Key::Down, now);
        page.key(Key::Down, now);
        for (index, offset) in [0., 0., 100., 492., 884., 1276., 1668., 2060., 2160., 2160.].into_iter().enumerate() {
            if index != 0 { page.key(Key::Right, now); }
            assert_eq!((page.episode, page.tiles.to), (index, offset));
        }
        page.take(data(), now);
        assert_eq!((page.episode, page.tiles.to), (9, 2160.));
        page.at_spot((EPISODE, 6), true);
        assert_eq!((page.episode, page.tiles.to), (6, 2160.));
        for (season, episode) in [(1, 2), (2, 0)] {
            page.at_spot((SEASON, season), true);
            assert_eq!((page.episode, page.tiles.to), (episode, 0.));
        }
    }

    #[test]
    fn film_and_series_buttons_keep_ids_and_boolean_flags_distinct() {
        let now = Instant::now();
        let id = "a\"b,\\c\nλ";
        let episode = "e:1";
        for episodic in [false, true] {
            let mut data = series(&[("One", &[episode], 0)], 0);
            if !episodic { data.series = None; }
            data.id = id.into();
            data.resume = true;
            data.options = true;
            let mut page = Page::new(data, now);
            let (play, target, list, options, more) = if episodic {
                ("playEpisode", episode, "seriesList", "seriesOptions", "seriesMore")
            } else { ("play", id, "watchlist", "options", "more") };
            assert_eq!(page.key(Key::Ok, now), Did::Call(Action::two(play, target, false)));
            page.key(Key::Right, now);
            assert_eq!(page.key(Key::Ok, now), Did::Call(Action::two(play, target, true)));
            page.key(Key::Right, now);
            for flag in [true, false] {
                assert_eq!(page.key(Key::Ok, now), Did::Call(Action::two(list, id, flag)));
            }
            for name in [options, more] {
                page.key(Key::Right, now);
                assert_eq!(page.key(Key::Ok, now), Did::Call(Action::one(name, id)));
            }
        }
    }

    #[test]
    fn a_box_set_heading_opens_its_scoped_grid_and_restores_heading_focus() {
        let now = Instant::now();
        let mut data = series(&[], 0);
        data.series = None;
        let route = ("grid".into(), "boxset:4:10:A complete set".into());
        data.franchise = Some(serde_json::from_value(json!({
            "title":"A complete set", "wide":false, "cards":[], "explore":route
        })).unwrap());
        let mut page = Page::new(data.clone(), now);
        assert_eq!(page.key(Key::Down, now), Did::Moved);
        assert_eq!(page.key(Key::Ok, now), Did::Open(route.clone()));
        assert!(page.take(data, now));
        assert_eq!(page.at_spot((FRANCHISE_HEADING, 0), true), Did::Moved);
        assert_eq!(page.key(Key::Ok, now), Did::Open(route));
    }

    #[test]
    fn franchise_remote_pointer_and_back_follow_exact_movie_ids() {
        let now = Instant::now();
        let mut data = series(&[], 0);
        data.series = None;
        let row = |ids: &[&str]| {
            let cards: Vec<_> = ids.iter().map(|id| json!({"id":id, "open":["film",id],
                "library":if *id == "related" { None } else { Some("set") },
                "title":"Same", "meta":"", "progress":0, "watched":false})).collect();
            serde_json::from_value(json!({"title":"Set","wide":false,"cards":cards})).unwrap()
        };
        data.franchise = Some(row(&["z", "s", "a"]));
        data.similar = Some(row(&["related"]));
        let mut page = Page::new(data.clone(), now);
        assert_eq!(page.key(Key::Down, now), Did::Moved);
        assert_eq!(page.key(Key::Ok, now), Did::Nothing);
        page.key(Key::Right, now);
        let selected = Did::Title(("film".into(), "a".into()), Some("set".into()), None);
        assert_eq!(page.key(Key::Ok, now), selected);
        data.franchise = None;
        data.box_pending = true;
        page.take(data.clone(), now);
        assert_eq!(page.key(Key::Ok, now), Did::Nothing);
        data.box_pending = false;
        data.franchise = Some(row(&["a", "s", "z"]));
        page.take(data.clone(), now);
        assert_eq!(page.key(Key::Ok, now), selected);
        assert_eq!(page.at_spot((ROW + 3, 2), true), Did::Moved);
        assert_eq!(page.key(Key::Ok, now), Did::Title(("film".into(), "z".into()), Some("set".into()), None));
        data.franchise = Some(row(&["a", "s"]));
        page.take(data, now);
        assert_eq!(page.key(Key::Ok, now), Did::Nothing);
        page.key(Key::Down, now);
        assert_eq!(page.key(Key::Ok, now), Did::Title(("film".into(), "related".into()), None, None));
    }

    #[test]
    fn trailer_selection_keeps_the_series_id_and_numeric_position() {
        let now = Instant::now();
        let mut data = series(&[("One", &["e1"], 0)], 0);
        data.trailers = vec![crate::view::Trailer { title: String::new(), image: String::new(), length: String::new() }; 2];
        let mut page = Page::new(data, now);
        assert_eq!(page.at_spot((ROW + 1, 1), true), Did::Moved);
        assert_eq!(page.key(Key::Ok, now), Did::Call(Action::two("trailer", "s", 1)));
    }

    #[test]
    fn remote_down_to_empty_season_restores_actions_when_the_episodes_arrive() {
        let now = Instant::now();
        let mut page = Page::new(series(&[("One", &[], 0)], 0), now);
        let down = page.key(Key::Down, now);
        assert_eq!(down, Did::Call(Action::one("seriesOn", "")));
        assert!(down.moves_focus());
        let update = Data::Film(Box::new(series(&[("One", &["e1"], 0)], 0)));
        assert_eq!(page.renew_front(update, now), Did::Call(Action::one("seriesOn", "e1")));
    }

    #[test]
    fn a_removed_start_over_button_moves_focus_back_to_play() {
        let now = Instant::now();
        let mut data = series(&[("One", &["e1"], 0)], 0);
        data.resume = true;
        let mut page = Page::new(data.clone(), now);
        page.key(Key::Right, now);
        assert!(page.button == Button::Restart);
        data.resume = false;
        page.take(data, now);
        assert!(page.button == Button::Play);
    }

    #[test]
    fn refresh_tracks_the_actual_episode_and_falls_back_when_a_cast_row_disappears() {
        let now = Instant::now();
        let mut page = Page::new(series(&[("One", &["e1","e2"], 0)], 0), now);
        page.at_spot((EPISODE, 1), true);
        assert!(page.take(series(&[("One", &["e2","e1"], 0)], 0), now));
        assert_eq!(page.on().unwrap().id, "e2");
        assert!(!page.take(series(&[("One", &["e3","e1"], 0)], 0), now));

        let mut data = series(&[], 0);
        data.series = None;
        data.cast.push(crate::view::Person {
            id: "p1".into(), name: "One".into(), role: "Actor".into(), photo: String::new(),
        });
        let mut page = Page::new(data.clone(), now);
        page.zone = Zone::Cast;
        page.pointed = true;
        data.cast.clear();
        assert!(!page.take(data, now));
        assert!(page.zone == Zone::Buttons && page.button == Button::Play && !page.pointed);
    }

    #[test]
    fn a_gap_becoming_playable_restores_episode_actions_once() {
        let now = Instant::now();
        let mut page = Page::new(series(&[("One", &["e1",""], 0)], 0), now);
        assert_eq!(page.at_spot((EPISODE, 1), true), Did::Call(Action::one("seriesOn", "")));
        let update = || Data::Film(Box::new(series(&[("One", &["e1","e2"], 1)], 0)));
        assert_eq!(page.renew_front(update(), now), Did::Call(Action::one("seriesOn", "e2")));
        assert_eq!(page.renew_front(update(), now), Did::Nothing);
    }

    #[test]
    fn removed_focus_uses_the_offer_instead_of_clamping_the_previous_index() {
        let now = Instant::now();
        let mut page = Page::new(series(&[("One", &["e1","e2","e3"], 0)], 0), now);
        page.at_spot((EPISODE, 2), true);
        page.take(series(&[("One", &["e1","e2"], 0)], 0), now);
        assert_eq!(page.play(false), Did::Call(Action::two("playEpisode", "e1", false)));
    }

    #[test]
    fn a_chosen_episode_follows_its_id_across_seasons_then_uses_the_offered_season() {
        let now = Instant::now();
        let mut page = Page::new(series(&[("One", &["e1","e2"], 0)], 0), now);
        page.at_spot((EPISODE, 1), true);
        page.take(series(&[("One", &["e1"], 0), ("Two", &["e2"], 0)], 0), now);
        assert_eq!(page.on().unwrap().id, "e2");
        page.take(series(&[("One", &["e1"], 0), ("Two", &["e3"], 0)], 0), now);
        assert_eq!(page.on().unwrap().id, "e1");
    }

    #[test]
    fn missing_episode_ok_checks_the_bound_season_without_playing() {
        let now = Instant::now();
        let mut data = series(&[("Two",&["e1",""],0)],0);
        data.series.as_mut().unwrap().seasons[0].episodes[1].request_season = Some("two/a".into());
        let mut page = Page::new(data,now);
        page.at_spot((EPISODE,1),true);
        let menu = Action::two("seasonRequest","s","two/a");
        assert_eq!(page.key(Key::Ok,now),Did::HoldAction(Some(menu.clone()),menu));
    }

    #[test]
    fn a_gap_run_tap_expands_and_a_hold_checks_the_season() {
        let now = Instant::now();
        let mut data = series(&[("Two",&["e1",""],0)],0);
        let gap = &mut data.series.as_mut().unwrap().seasons[0].episodes[1];
        gap.gap_run = Some("gap-run:g2".into());
        gap.request_season = Some("two/a".into());
        let mut page = Page::new(data.clone(),now);
        page.at_spot((EPISODE,1),true);
        let toggle = Action::two("toggleGap","s","gap-run:g2");
        let menu = Action::two("seasonRequest","s","two/a");
        assert_eq!(page.key(Key::Ok,now),Did::HoldAction(Some(toggle.clone()),menu.clone()));
        data.series.as_mut().unwrap().seasons[0].episodes[1].title = "Collapse".into();
        page.take(data,now);
        assert_eq!(page.episode,1);
        assert_eq!(page.key(Key::Ok,now),Did::HoldAction(Some(toggle),menu));
    }

    #[test]
    fn gaps_and_empty_seasons_clear_actions_and_stay_selected_on_refresh() {
        let now = Instant::now();
        let data = series(&[("One", &["e1",""], 0), ("Two", &[], 0)], 0);
        let mut page = Page::new(data.clone(), now);
        let clear = Did::Call(Action::one("seriesOn", ""));
        assert_eq!(page.at_spot((EPISODE, 1), true), clear);
        page.take(data.clone(), now);
        assert!(matches!(page.play(false), Did::Say(_)));
        assert_eq!(page.at_spot((SEASON, 1), true), clear);
        page.take(data, now);
        assert_eq!(page.season, 1);
        assert_eq!(page.play(false), Did::Nothing);
    }
}

#[cfg(test)]
mod browsing_tests {
    use super::*;

    #[test]
    fn part_tabs_change_the_synopsis_but_keep_the_combined_file_target() {
        let now = Instant::now();
        let mut data = super::focus_tests::series(&[("Season 1", &["combined"], 0)], 0);
        let episode = &mut data.series.as_mut().unwrap().seasons[0].episodes[0];
        episode.overview = "First part".into();
        episode.spans = vec![
            crate::view::EpisodeSpan {id:"combined".into(),number:4,overview:"First part".into()},
            crate::view::EpisodeSpan {id:"second".into(),number:5,overview:"Second part".into()}
        ];
        let mut page = Page::new(data.clone(),now);
        page.at_spot((EPISODE,0),true);
        assert!(page.zones().contains(&Zone::EpisodePart));
        for _ in 0..4 {
            assert_eq!(page.key(Key::Up,now),Did::Moved);
        }
        assert_eq!(page.zone,Zone::EpisodePart);
        assert_eq!(page.key(Key::Right,now),Did::Moved);
        assert_eq!(page.about().1,"Second part");
        assert_eq!(page.play(false),Did::Call(Action::two("playEpisode","combined",false)));
        assert_eq!(page.key(Key::Ok,now),Did::Scrolled);
        data.series.as_mut().unwrap().seasons[0].episodes[0].spans[1].overview.clear();
        page.take(data,now);
        assert!(page.reading.is_none());
        assert_ne!(page.about().1,"Second part");
    }

    #[test]
    fn leaving_the_episode_restores_the_show_and_preserves_play_and_hold_targets() {
        let now = Instant::now();
        let mut data = super::focus_tests::series(&[("Season 1", &["e1","e2"], 0)], 0);
        data.overview = "Series".into();
        data.series.as_mut().unwrap().seasons[0].episodes[1].overview = "Episode".into();
        let mut p = Page::new(data, now);
        for key in [Key::Down, Key::Down, Key::Right] { p.key(key, now); }
        assert_eq!(p.about().1, "Episode");
        assert_eq!(p.focused_play(), Did::Call(Action::two("playEpisode","e2",false)));
        p.key(Key::Up, now);
        assert_eq!(p.about().1, "Series");
        assert_eq!(p.key(Key::Ok, now), Did::HoldAction(None,Action::two("seasonMenu","s","e2")));
        p.point((EPISODE, 1), false, now);
        p.point((SEASON, 0), true, now);
        assert_eq!(p.about().1, "Series");
        assert_eq!(p.episode, 1);
    }

    #[test]
    fn rating_draft_cancels_on_focus_loss_and_pointer_picks_half_stars() {
        let now = Instant::now();
        let mut data = super::focus_tests::series(&[("One", &["e"], 0)], 0);
        data.rating = 3.0;
        let mut p = Page::new(data, now);
        p.key(Key::Up, now);
        p.key(Key::Right, now);
        assert_eq!(p.draft, Some(4));
        p.key(Key::Down, now);
        assert_eq!(p.draft, None);
        p.key(Key::Up, now);
        p.key(Key::Left, now);
        assert_eq!(p.key(Key::Back, now), Did::Scrolled);
        assert_eq!(p.draft, None);
        p.point((RATING, 7), true, now);
        assert_eq!(p.key(Key::Ok, now), Did::Call(Action::two("inlineRating","s",7)));
    }
}
