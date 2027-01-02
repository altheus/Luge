//! Page stack, navigation bar, dialogs and sign-in screens.
use crate::action::Action;
use crate::bar::{self, Bar};
use crate::core::Core;
use crate::draw::{self, white, Spot, Ui};
use crate::panel::Panel;
use crate::pictures::PageArt;
use crate::view::{Card, Data, Message, Open};
use crate::{arrange, calendar, film, grid, home, pick, say, settings, start, voice, Key};
use plx_gfx::gfx;
use std::time::{Duration, Instant};

/// What came of a key.
#[derive(Debug, PartialEq)]
pub enum Did {
    Nothing,
    Moved,
    /// Repaint text without assigning focus to another control.
    Scrolled,
    /// The focus leaves the page at its top, or the bar at its foot.
    Up,
    Down,
    /// As the key does.
    Back,
    Open(Open),
    /// A title card selects an exact library copy, including the global copy.
    Title(Open, Option<String>, Option<Action>),
    /// A short press opens the card. A long press asks for its menu.
    Hold(Open, Action),
    /// On release dispatch the original action, or enter the season's episodes.
    HoldAction(Option<Action>, Action),
    Call(Action),
    /// Retry the last row's request without advancing to a new card.
    Retry(Action),
    Say(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FocusChange { Move, Keep, Replace }

impl Did {
    // A direction may ask for the next page of cards or the selected
    // episode's options in the same step as moving the visible focus.
    fn focus_change(&self) -> FocusChange {
        match self {
            Self::Moved | Self::Up | Self::Down => FocusChange::Move,
            Self::Call(action) if matches!(action.name.as_str(), "gridMore" | "seriesOn" | "settingsAppearance") => FocusChange::Move,
            Self::Scrolled | Self::Nothing | Self::Retry(_) => FocusChange::Keep,
            _ => FocusChange::Replace,
        }
    }

    #[cfg(test)]
    pub(crate) fn moves_focus(&self) -> bool { self.focus_change() == FocusChange::Move }

    /// Keep both targets from this press even if the row is reordered.
    pub fn play_card(card: &Card) -> Self {
        if card.open.1 != card.id || !matches!(card.open.0.as_str(), "film" | "series") { return Self::Nothing }
        Self::Call(Action::two("focusedPlay", card.id.as_str(), card.library.as_deref()))
    }

    pub fn tap_card(card: &Card) -> Self {
        if card.episode { Self::Call(Action::two("openEpisode", card.id.as_str(), card.library.as_deref())) }
        else if matches!(card.open.0.as_str(), "film" | "series") {
            Self::Title(card.open.clone(), card.library.clone(), None)
        } else { Self::Open(card.open.clone()) }
    }

    pub fn card(card: &Card) -> Self {
        let tap = Self::tap_card(card);
        let Some(mut menu) = card.hold.clone() else { return tap };
        if menu.name == "titleMenu" {
            menu = Action::two("titleMenu", card.id.as_str(), card.library.as_deref());
        } else if menu.name == "cardMenu" {
            // No third argument means the global copy, never any library.
            if let Some(library) = &card.library { menu.args.push(library.clone().into()); }
        }
        match tap {
            Self::Call(action) => Self::HoldAction(Some(action), menu),
            Self::Title(open, library, _) => Self::Title(open, library, Some(menu)),
            Self::Open(open) => Self::Hold(open, menu),
            other => other,
        }
    }
}

/// One kind of page.
pub trait Screen: Send {
    /// Back comes here too: `Did::Nothing` leaves the page.
    fn key(&mut self, key: Key, now: Instant) -> Did;
    fn focused_play(&mut self) -> Did { Did::Nothing }
    fn covered(&mut self) {}
    /// The pointer is on one of the spots of the last drawing. `press`: OK comes next.
    fn point(&mut self, at: Spot, press: bool, now: Instant) -> Did;
    fn moving(&self, now: Instant) -> bool;
    /// Resolve cache residency before this frame drains any completed uploads.
    fn prepare_art(&mut self, _art: &crate::pictures::Pictures) {}
    fn draw(&mut self, ui: &mut Ui);
    /// The same page with news.
    fn renew(&mut self, data: Data, now: Instant);
    /// After an update, keep only the old pictures that still belong on this page.
    fn keep_art(&self, saved: &mut PageArt, _now: Instant) { *saved = PageArt::default(); }
    /// A focused screen may need to report a selection changed by the update.
    fn renew_front(&mut self, data: Data, now: Instant) -> Did {
        self.renew(data, now);
        Did::Nothing
    }
    /// The picture behind it, for a film's start to begin with: a film page's backdrop.
    fn still(&self) -> Option<&str> { None }
    /// It has a place for words.
    fn writes(&self) -> bool { false }
    /// Words that weren't typed with its own keys. `None` takes back one character, `anew` replaces what is there.
    fn write(&mut self, _text: Option<&str>, _anew: bool) -> Did { Did::Nothing }
    fn surface(&self) -> crate::perf::Surface { crate::perf::Surface::Browse }
    fn has_rails(&self) -> bool { false }
    fn title_art_pending(&self) -> bool { false }
    fn awaiting_search(&self) -> bool { false }
    fn search_failed(&mut self, _words: String) {}
    /// The bar stands over it.
    fn barred(&self) -> bool { true }
}
fn screen(open: &Open, data: Data, now: Instant) -> Box<dyn Screen> {
    match data {
        Data::Rails(d) => Box::new(home::Page::new(d, now)),
        Data::Film(d) => Box::new(film::Page::new(*d, now)),
        Data::Settings(d) => Box::new(settings::Page::new(*d)),
        Data::Arrange(d) => Box::new(arrange::Page::new(d)),
        Data::Calendar(d) => Box::new(calendar::Page::new(*d)),
        Data::Pick(d) => Box::new(pick::Page::new(d)),
        Data::Grid(d) => Box::new(grid::Page::new(*d, !open.1.starts_with("person:"))),
    }
}

struct Level {
    open: Open,
    screen: Option<Box<dyn Screen>>,
    words: String,
    empty_series: bool,
    art: PageArt,
    returning: bool,
}
impl Level {
    fn new(open: Open) -> Level {
        Level { open, screen: None, words: String::new(), empty_series: false, art: PageArt::default(), returning: false }
    }
}

// A gap can have a title and artwork but cannot play. Any season with a
// real episode is a usable fallback when a later read fails.
fn empty_series(data: &Data) -> bool {
    matches!(data, Data::Film(film) if film.series.as_ref().is_some_and(|series|
        series.seasons.iter().all(|season| season.episodes.iter().all(|episode| episode.id.is_empty()))))
}

// A replacement may arrive during a reveal. Keep only the amount
// already shown, never a snapshot or a reference to the outgoing page.
struct SectionReveal {
    amount: draw::Move,
    shown: f32,
}
impl SectionReveal {
    fn new() -> Self { Self { amount: draw::Move::at(1.0), shown: 1.0 } }
    fn replace(&mut self) {
        if self.shown == 1.0 { self.shown = 0.0 }
        self.amount = draw::Move::at(self.shown);
    }
    fn shade(&mut self, now: Instant) -> f32 {
        self.amount.go_smooth(1.0, 200, now);
        self.shown = self.amount.decorative(now);
        1.0 - self.shown
    }
}

/// After an arrow the pointer counts again once it has come this far: a hand that presses also shakes.
const WAKES: f32 = 120.0;
/// So long OK is held for a card's menu, as in the web app.
const HELD: Duration = Duration::from_millis(500);
/// OK, or the pointer's button, is down on a card that has a menu.
struct Hold { since: Instant, tap: Option<Did>, menu: Action, /** The spot the pointer pressed. */ at: Option<Spot> }
const NOTICE: Duration = Duration::from_secs(6);
fn first() -> Open { ("rails".into(), "home".into()) }

pub struct App {
    pub core: Core,
    pub group: Option<String>,
    #[cfg(feature = "player")]
    pub recovery: Option<plxnative_modules::host::Recovery>,
    /** Signing in, or who is watching: over everything else. */
    start: Option<start::Page>,
    bar: Bar,
    /// The bar has the focus.
    up: bool,
    panel: Option<Panel>,
    overlay: crate::panel::Overlay,
    section_reveal: SectionReveal,
    /// The first is a section, each after it was opened from the one before.
    stack: Vec<Level>,
    /// The page that was asked for and isn't there yet.
    asked: Option<(Open, Instant)>,
    /// A sentence at the foot of the page, its start and an optional owning page.
    notice: Option<(String, Instant, Option<Open>)>,
    /// Back at the very first page: the television's own Home is wanted.
    pub leave: bool,
    focus_change: FocusChange,
    /// Where the pointer was, how far it came since the last arrow, and what it was on.
    pointer: Option<(f32, f32)>,
    consent_pointer: Option<(Instant, Option<(f32, f32)>, bool)>,
    came: f32,
    on: Option<Spot>,
    // Visual state only. The existing card hold owns short and long actions.
    depressed: bool,
    hold: Option<Hold>,
    /// Remote OK owns the current press until release or replacement by another input.
    spent: bool,
    drawing_rails: bool,
    retire_art: bool,
    reset_viewer_art: bool,
}
impl App {
    pub fn new(core: Core) -> App { crate::localize::set_viewer(None); App { core, group: None, #[cfg(feature = "player")] recovery: None, start: None, bar: Bar::new(), up: false, panel: None, overlay: crate::panel::Overlay::new(), section_reveal: SectionReveal::new(), stack: vec![], asked: None, notice: None, leave: false, focus_change: FocusChange::Keep, pointer: None, consent_pointer: None, came: WAKES, on: None, depressed: false, hold: None, spent: false, drawing_rails: false, retire_art: false, reset_viewer_art: false } }
    fn top(&self) -> Option<&dyn Screen> { self.stack.last()?.screen.as_deref() }
    fn barred(&self) -> bool { self.top().map_or(self.stack.len() < 2, |s| s.barred()) }
    pub fn still(&self) -> Option<&str> { self.top()?.still() }
    /// A page is on its way, or nothing is there yet.
    pub fn waiting(&self) -> bool {
        self.asked.is_some() || self.start.is_none() && self.stack.last().is_none_or(|level| {
            level.screen.as_ref().map_or_else(|| level.words.is_empty(), |screen| screen.awaiting_search())
        })
    }
    pub fn there(&self) -> bool { self.top().is_some() }
    /// Leave the launch screen once a page can take over, including sign-in,
    /// profile selection, an empty library or a recoverable connection error.
    /// The intermediate sign-in wait and an empty Home request are still loading.
    // Discard pending backdrops before draining uploads. A full account
    // change can begin and finish between two frames on the same screen.
    pub fn prepare_art(&mut self, ui: &mut Ui) {
        let rails = !self.leave && self.start.is_none() && self.top().is_some_and(|s| s.has_rails());
        if std::mem::take(&mut self.retire_art) || (self.drawing_rails && !rails) {
            ui.art.leave_home();
        }
        self.drawing_rails = rails;
        if std::mem::take(&mut self.reset_viewer_art) {
            ui.art.reset_viewer();
            for level in &mut self.stack { level.art = PageArt::default(); }
        }
        let Some((front, behind)) = self.stack.split_last_mut().filter(|_| !self.leave) else {
            ui.art.prepare_pages(None, []);
            return
        };
        let (back, deeper) = behind.split_last().map_or((None, &[][..]), |(back, deeper)| (Some(back), deeper));
        let home = deeper.first().filter(|level| level.open.0 == "rails" && level.open.1 == "home");
        let others = &deeper[usize::from(home.is_some())..];
        ui.art.prepare_pages(Some(&front.art), back.into_iter().chain(home).chain(others.iter().rev()).map(|level| &level.art));
        if self.start.is_none() {
            if let Some(screen) = &mut front.screen { screen.prepare_art(&ui.art); }
        }
    }

    pub fn launch_ready(&self) -> bool {
        // On startup the account chooser owns input above an empty Wait page.
        if self.panel.is_some() { return true }
        if let Some(page) = &self.start {
            return page.data.kind != start::Kind::Wait || !page.data.error.is_empty()
        }
        self.notice.is_some() || !self.waiting()
    }
    #[cfg(feature = "player")]
    pub fn launch_usable(&self) -> bool {
        self.launch_ready()
            && !(self.home_visible() && self.top().is_some_and(|screen| screen.title_art_pending()))
    }
    pub fn mark_home(&self, reported: &mut bool) -> bool {
        if *reported || !self.home_visible() { return false }
        *reported = true;
        true
    }
    pub fn home_visible(&self) -> bool {
        !self.leave && !self.waiting() && self.notice.is_none()
            && self.start.is_none() && self.panel.is_none() && !self.bar.covers_page(self.up)
            && self.stack.last().is_some_and(|level| level.open.0 == "rails" && level.open.1 == "home"
                && level.screen.as_ref().is_some_and(|screen| screen.has_rails()))
    }
    #[cfg(feature = "player")]
    pub fn free_for_playback(&self) -> bool {
        self.start.is_none() && self.panel.is_none() && self.there() && !self.leave && !voice::busy() && !voice::keyboard()
    }

    /// The pointer moved, or was pressed: what is under it gets the focus, a press is OK there.
    pub fn point(&mut self, x: f32, y: f32, press: bool, now: Instant) -> bool {
        let moved = self.point_action(x, y, press, now);
        if moved { crate::perf::focus_replaced(false) }
        moved
    }
    fn point_action(&mut self, x: f32, y: f32, press: bool, now: Instant) -> bool {
        // A provider press must not click through to the returned account.
        // Require independent motion, not coordinates from the second press.
        if let Some((ready, origin, moved)) = &mut self.consent_pointer {
            if self.panel.is_some() {
                if !press && origin.is_none_or(|(a,b)| (x-a).abs() + (y-b).abs() >= 8.0) { *moved = true; }
                if !*moved || now < *ready { return false; }
                self.came = WAKES;
                self.on = None;
            }
            self.consent_pointer = None;
        }
        if let Some((a, b)) = self.pointer.replace((x, y)) { self.came += (x - a).abs() + (y - b).abs() }
        if press { self.fresh() } else if let Some(h) = &self.hold {
            // The hand that holds also shakes; off the card it is no press any more.
            if h.at.is_none() || draw::spot_at(x, y) == h.at { return false }
            self.forget();
        }
        // The arrows have the focus: a press is theirs, wherever the pointer was left.
        if self.came < WAKES { return press && self.press(Key::Ok, now) }
        let on = draw::spot_at(x, y);
        if !press && on == self.on { return false }
        self.on = on;
        if self.start.is_none() && self.panel.is_none() && self.bar.beside(on) {
            if !press { return false }
            // Another item of the bar is pressed as ever; anywhere else, its own picture too, closes the menu.
            if self.bar.viewers(on) || on.is_none_or(|s| s.0 != bar::ITEM) { return self.press(Key::Back, now) }
        }
        match on {
            Some(at) if at != draw::WALL => {
                if at.0 >= bar::ITEM && (self.start.is_some() || self.panel.is_some() || !self.bar.accepts(at)) { return false }
                let moved = self.to(at, press, now);
                if moved && !press { self.depressed = false }
                if !press { return moved }
                self.on = None;
                let pressed = self.press(Key::Ok, now);
                if let Some(h) = &mut self.hold { h.at = on }
                pressed || moved
            }
            // Beside a list closes it.
            None if press && self.panel.is_some() => self.press(Key::Back, now),
            None if press && self.start.is_none() && self.stack.last().is_some_and(|l| l.screen.is_none() && !l.words.is_empty()) => self.press(Key::Ok, now),
            _ => false,
        }
    }
    fn to(&mut self, at: Spot, press: bool, now: Instant) -> bool {
        if let Some(p) = &mut self.panel { return p.point(at.1) }
        if let Some(s) = &mut self.start { return s.point(at.1) }
        if at.0 >= bar::ITEM { return self.bar.point(at) | !std::mem::replace(&mut self.up, true) }
        let left = std::mem::take(&mut self.up);
        if left { self.bar.leave() }
        let Some(s) = self.stack.last_mut().and_then(|l| l.screen.as_mut()) else { return left };
        let did = s.point(at, press, now);
        self.did(did, now) || left
    }
    /// One step of the wheel.
    pub fn wheel(&mut self, down: bool, now: Instant) -> bool {
        self.on = None;
        self.fresh();
        let moved = self.press(if down { Key::Down } else { Key::Up }, now);
        if moved { crate::perf::focus_replaced(false) }
        moved
    }
    pub fn focused_play(&mut self) -> bool {
        if self.up || self.asked.is_some() || self.start.is_some() || self.panel.is_some()
            || self.hold.is_some() || self.leave || voice::busy() || voice::keyboard() { return false }
        let Some(screen) = self.stack.last_mut().and_then(|l| l.screen.as_mut()) else { return false };
        let did = screen.focused_play();
        self.did(did, Instant::now())
    }

    pub fn key(&mut self, key: Key, now: Instant) -> bool {
        if !matches!(key, Key::Ok | Key::Back) { (self.came, self.on) = (0.0, None) }
        self.fresh();
        self.spent = key == Key::Ok;
        self.focus_change = FocusChange::Replace;
        let handled = self.press(key, now);
        if handled && self.focus_change == FocusChange::Move && matches!(key, Key::Left | Key::Right | Key::Up | Key::Down) {
            crate::perf::app_input(now, self.surface());
        } else if handled && self.focus_change != FocusChange::Keep {
            crate::perf::focus_replaced(false);
        }
        handled
    }
    /// Another press: whatever was held is over, even where its release never came.
    fn fresh(&mut self) { (self.hold, self.spent, self.depressed) = (None, false, false) }
    /// A repeat can cancel a hold without covering the page.
    pub fn forget(&mut self) {
        self.depressed = false;
        self.hold = None;
    }
    /// The player or an overlay can cover the page between draws.
    pub fn conceal_start(&mut self) { if let Some(page) = &mut self.start { page.conceal(); } }
    pub fn covered(&mut self) {
        if let Some(level) = self.stack.last_mut() { level.returning = true; }
        self.cover_page();
    }
    fn cover_page(&mut self) {
        self.conceal_start();
        if let Some(screen) = self.stack.last_mut().and_then(|l| l.screen.as_mut()) { screen.covered(); }
        self.forget();
        self.notice.take_if(|(_, _, owner)| owner.is_some());
    }
    /// Only the owner can release a card, even when pointer and remote overlap.
    pub fn spent(&self, key: Key) -> bool { key == Key::Ok && self.spent }
    /// OK or the pointer's button was let go: a short press on a card opens it.
    pub fn release(&mut self, now: Instant) -> bool {
        self.spent = false;
        let repaint = std::mem::take(&mut self.depressed);
        let Some(h) = self.hold.take().filter(|_| self.start.is_none() && self.panel.is_none()) else { return repaint };
        match h.tap {
            Some(did) => self.did(did, now),
            None => self.press(Key::Down, now),
        }
    }
    /// Once a frame: held long enough, its menu comes.
    pub fn held(&mut self, now: Instant) -> bool {
        let Some(h) = self.hold.take_if(|h| now - h.since >= HELD) else { return false };
        self.depressed = false;
        self.start.is_none() && self.panel.is_none() && self.did(Did::Call(h.menu), now)
    }
    /// Once a frame: what was said goes where there is a place for words, and nobody listens anywhere else.
    pub fn hear(&mut self, now: Instant) -> bool {
        let new = voice::news();
        let Some(s) = self.stack.last_mut().and_then(|l| l.screen.as_mut()) else { return new };
        if !s.writes() || self.start.is_some() { voice::stop(); return new }
        match voice::take() {
            Some(Ok(words)) => { let did = s.write(Some(&words), true); self.did(did, now); }
            Some(Err(why)) => self.notice = Some((why.into(), now, None)),
            None => return new,
        }
        true
    }
    /// The television's own keyboard wrote this.
    #[cfg(feature = "player")]
    pub fn write(&mut self, text: Option<&str>, now: Instant) -> bool {
        let Some(s) = self.stack.last_mut().and_then(|l| l.screen.as_mut()).filter(|_| self.start.is_none()) else { return false };
        let did = s.write(text, false);
        self.did(did, now)
    }
    fn press(&mut self, key: Key, now: Instant) -> bool {
        // This one only closes the television's keyboard, or ends the listening.
        if voice::no_keyboard() && matches!(key, Key::Ok | Key::Back) { return true }
        if voice::busy() { voice::stop(); return true }
        if let Some(page) = self.start.as_mut().filter(|_| self.panel.is_none()) {
            match page.key(key) {
                start::Did::Nothing => return false,
                start::Did::Moved => {}
                start::Did::Call(what, with) => self.core.start_action(page.data.revision, what, with.as_deref()),
            }
            return true;
        }
        if let Some(panel) = &mut self.panel {
            let did = panel.key(key, now);
            return self.did(did, now);
        }
        // The outstanding push owns Back even when its source (such as
        // Pick) has a Back action of its own.
        if key == Key::Back && self.asked.is_some() { return self.back() }
        if self.up {
            let did = self.bar.key(key);
            if key == Key::Back && did == Did::Nothing { return self.back_in_bar() }
            return self.did(did, now);
        }
        let depth = self.stack.len();
        let alone = depth < 2;
        let Some(level) = self.stack.last_mut() else { return false };
        let did = match &mut level.screen {
            Some(s) => s.key(key, now),
            None if key == Key::Ok && !level.words.is_empty() => { level.words.clear(); self.core.show(&level.open, depth, true); return true }
            None if key == Key::Up && alone => Did::Up,
            None => Did::Nothing,
        };
        if key == Key::Back && did == Did::Nothing { return self.back() }
        self.depressed = key == Key::Ok && matches!(did, Did::Open(_) | Did::Title(..) | Did::Call(_) | Did::Hold(..) | Did::HoldAction(..));
        self.did(did, now)
    }
    fn did(&mut self, did: Did, now: Instant) -> bool {
        self.focus_change = did.focus_change();
        match did {
            Did::Nothing => return false,
            Did::Moved | Did::Scrolled => {}
            Did::Up if self.barred() => { self.up = true; self.bar.enter(&self.stack[0].open) }
            Did::Up => return false,
            Did::Back => return self.back(),
            Did::Down => { self.up = false; self.bar.leave() }
            // Request cards open a panel without pushing a page.
            Did::Open((kind, id)) if kind == "request" => self.core.action(Action::one("request", id)),
            Did::Open(open) if self.up => self.section(open),
            Did::Open(open) => { self.core.show(&open, self.stack.len() + 1, false); self.asked = Some((open, now)) }
            Did::Title(open, library, Some(menu)) => self.hold = Some(Hold {
                since: now, tap: Some(Did::Title(open, library, None)), menu, at: None,
            }),
            Did::Title(open, library, None) => {
                self.core.show_title(&open, self.stack.len() + 1, library);
                self.asked = Some((open, now));
            }
            Did::Hold(open, menu) => self.hold = Some(Hold { since: now, tap: Some(Did::Open(open)), menu, at: None }),
            Did::HoldAction(action, menu) => self.hold = Some(Hold { since: now, tap: action.map(Did::Call), menu, at: None }),
            Did::Call(action) | Did::Retry(action) => self.core.action(action),
            Did::Say(words) => self.notice = Some((words, now, None)),
        }
        true
    }
    /// Another section in place of all pages.
    fn section(&mut self, open: Open) {
        crate::perf::focus_replaced(false);
        crate::perf::hide_artwork();
        self.up = false;
        self.bar.leave();
        self.asked = None;
        if open == ("grid".into(), "search".into()) { voice::listen() }
        // Its page stays while it asks for news, as with Back.
        if self.stack.len() == 1 && self.stack[0].open == open { return self.core.show(&open, 1, true) }
        self.core.show(&open, 1, false);
        // Wait for the replacement page to have something to draw.
        self.section_reveal.replace();
        self.stack = vec![Level::new(open)];
    }
    fn back(&mut self) -> bool {
        crate::perf::focus_replaced(false);
        // A pending destination has no level on the stack yet. One Back
        // cancels that request and leaves its source on screen.
        if self.asked.take().is_none() {
            if self.stack.len() < 2 {
                if self.stack[0].open != first() { self.section(first()) }
                self.up = true;
                self.bar.home();
                return true;
            }
            self.stack.pop();
            self.stack.last_mut().unwrap().returning = true;
        }
        self.core.show(&self.stack.last().unwrap().open, self.stack.len(), true);
        true
    }
    fn back_in_bar(&mut self) -> bool {
        if self.stack.len() == 1 && self.stack[0].open == first() && self.bar.at_home() { self.leave = true; return false }
        if self.stack.first().is_none_or(|l| l.open != first()) || self.stack.len() > 1 { self.section(first()) }
        self.up = true;
        self.bar.home();
        true
    }

    fn empty_series_in_front(&self, open: &Open) -> bool {
        open.0 == "series" && self.asked.is_none() && self.start.is_none() && self.panel.is_none()
            && !self.leave && !self.up && !self.bar.covers_page(self.up)
            && self.stack.last().is_some_and(|l| l.open == *open && l.empty_series)
            && !voice::busy() && !voice::keyboard() && plx_base::task::watchdog::foreground()
    }

    pub fn take(&mut self, message: Message, now: Instant) {
        match message {
            Message::Language(choice) => crate::localize::set_viewer(choice),
            Message::Start(step) if step.kind == start::Kind::None => { self.start = None; if self.stack.is_empty() { self.stack.push(Level::new(first())) } }
            Message::Start(step) => {
                self.retire_art = true;
                self.reset_viewer_art |= !step.over;
                crate::perf::reset();
                // The overlay can arrive and leave between two frames.
                self.cover_page();
                say(&format!("start page: {:?}{}", step.kind, if step.error.is_empty() { String::new() } else { format!(", {}", step.error) }));
                // Whoever comes next sees nothing of the one before.
                self.overlay = crate::panel::Overlay::new();
                self.section_reveal = SectionReveal::new();
                if step.over { self.panel = None } else {
                    self.stack.clear();
                    (self.asked, self.panel, self.up, self.bar) = (None, None, false, Bar::new());
                }
                match &mut self.start { Some(p) => p.renew(step), None => self.start = Some(start::Page::new(step)) }
            }
            Message::Group(order) => self.group = order,
            #[cfg(feature = "player")]
            Message::Recovery(message) => crate::inside::update_offer(&mut self.recovery, &message),
            Message::Bar(data) => {
                if !self.bar.renew(data) { crate::perf::target_replaced(crate::perf::Surface::Navigation) }
            }
            Message::Panel(None) => {
                self.consent_pointer = None;
                if self.panel.take().is_some() { crate::perf::focus_replaced(false) }
            }
            Message::Panel(Some(list)) => {
                self.consent_pointer = (list.action_menu && list.reset &&
                    self.start.as_ref().is_some_and(|p| p.data.kind == start::Kind::Wait))
                    .then_some((now + Duration::from_millis(450), self.pointer, false));
                crate::perf::focus_replaced(false);
                self.cover_page();
                match &mut self.panel { Some(p) => p.renew(list, now), None => self.panel = Some(Panel::new(list)) }
                // A root chooser is the page itself. Present the focused row
                // immediately, even when the opening freezes the paint clock.
                if self.start.as_ref().is_some_and(|p| p.data.kind == start::Kind::Wait) {
                    if let Some(panel) = &mut self.panel { self.overlay.show_root(panel); }
                }
            }
            Message::Page(open, data) => {
                let empty_series = empty_series(&data);
                // The one asked for goes on top, even where the same title is further down.
                if let Some((_, at)) = self.asked.take_if(|a| a.0 == open) {
                    crate::perf::focus_replaced(false);
                    crate::perf::hide_artwork();
                    say(&format!("{} page there after {:.1} ms", open.0, (Instant::now() - at).as_secs_f64() * 1e3));
                    self.depressed = false;
                    let mut level = Level::new(open);
                    level.screen = Some(screen(&level.open, data, now));
                    level.empty_series = empty_series;
                    self.stack.push(level);
                    return;
                }
                // Back may have been faster: then it is nowhere, and nobody needs it.
                let front = self.asked.is_none() && self.start.is_none() && self.stack.last().is_some_and(|l| l.open == open);
                let Some(level) = self.stack.iter_mut().rev().find(|l| l.open == open) else { return };
                level.words.clear();
                level.empty_series = empty_series;
                match &mut level.screen {
                    Some(s) if front => {
                        let action = s.renew_front(data, now);
                        s.keep_art(&mut level.art, now);
                        self.did(action, now);
                    }
                    Some(s) => {
                        s.renew(data, now);
                        s.keep_art(&mut level.art, now);
                    }
                    None => level.screen = Some(screen(&open, data, now)),
                }
            }
            Message::Lead(from, to) => {
                if let Some(a) = self.asked.as_mut().filter(|a| a.0 == from) { a.0 = to } else if let Some(l) = self.stack.last_mut().filter(|l| l.open == from) { *l = Level::new(to) }
            }
            Message::Leave => { self.back(); }
            // From the bar it is a section like any other.
            Message::Go(open) if self.up => self.section(open),
            Message::Go(open) => { self.core.show(&open, self.stack.len() + 1, false); self.asked = Some((open, now)) }
            Message::Notice(words) => {
                // Check the simulator fixture without writing viewer-facing text to a log.
                #[cfg(feature = "sim")]
                if std::env::var("LUGE_EXPECT_NOTICE").is_ok_and(|expected| expected == words) {
                    say("expected notice received");
                }
                self.notice = Some((words, now, None));
            }
            Message::Failed(open, words) => {
                say(&format!("{} page failed: {words}", open.0));
                if self.asked.take_if(|a| a.0 == open).is_some() {
                    self.notice = Some((words, now, None));
                    if let Some(l) = self.stack.last() { self.core.show(&l.open, self.stack.len(), true) }
                } else if self.empty_series_in_front(&open) {
                    self.notice = Some((words, now, Some(open)));
                } else if let Some(level) = self.stack.last_mut().filter(|l| l.open == open) {
                    match &mut level.screen {
                        None => level.words = words,
                        Some(screen) if screen.awaiting_search() => screen.search_failed(words),
                        _ => {}
                    }
                }
            }
        }
    }
    pub fn moving(&self, now: Instant) -> bool {
        self.notice.is_some() || self.panel.as_ref().is_some_and(|p| p.moving(now)) || self.start.is_none() && self.top().is_some_and(|s| s.moving(now))
    }
    fn expire_notice(&mut self, now: Instant) {
        if self.notice.as_ref().is_some_and(|(_, since, owner)| now - *since > NOTICE
            || owner.as_ref().is_some_and(|open| !self.empty_series_in_front(open))) {
            self.notice = None;
        }
    }
    fn surface(&self) -> crate::perf::Surface {
        use crate::perf::Surface;
        if self.panel.is_some() { Surface::Menu }
        else if self.up { Surface::Navigation }
        else { self.top().map_or(Surface::Browse, Screen::surface) }
    }
    pub fn draw(&mut self, ui: &mut Ui) {
        if crate::perf::ticket() != 0 && (self.start.is_some() ||
            !self.stack.last().and_then(|l| l.screen.as_ref()).is_some_and(|s| s.has_rails())) {
            crate::perf::hide_artwork();
        }
        ui.begin_motion(self.depressed || self.hold.is_some());
        if !ui.art.painting_only() { self.expire_notice(ui.now); }
        ui.notice = self.notice.is_some();
        gfx::frame_clear(7.0 / 255.0, 8.0 / 255.0, 9.0 / 255.0);
        draw::no_spots();
        let waiting_at_start = !self.launch_ready() && self.stack.last().is_none_or(|level| level.screen.is_none());
        if waiting_at_start {
            if !ui.hide_loading {
                let loading = crate::localize::active().word(crate::localize::Key::CommonLoading);
                draw::centred(loading, 960.0, 524.0, draw::face(27, 400), draw::faint(draw::TEXT, 0.7));
            }
        } else if let Some(s) = &mut self.start {
            s.draw(ui);
        } else {
            ui.away = self.up || self.panel.is_some();
            let barred = self.barred();
            if let Some(level) = self.stack.last_mut() {
                match &mut level.screen {
                    Some(s) => {
                        if ui.art.painting_only() {
                            s.draw(ui);
                        } else {
                            let returning = std::mem::take(&mut level.returning);
                            ui.art.start_page(returning.then_some(&level.art));
                            s.draw(ui);
                            ui.art.warm_card_logo(ui.now);
                            let art = ui.art.finish_page();
                            if !ui.partial() { level.art = art; }
                        }
                    }
                    None if !level.words.is_empty() => {
                        draw::centred(&level.words, 960.0, 490.0, draw::face(27, 400), draw::TEXT);
                        draw::centred("Press OK to try again", 960.0, 544.0, draw::face(24, 400), draw::GREY);
                    }
                    None => {}
                }
            }
            if self.stack.len() == 1 && (self.there() || !self.stack[0].words.is_empty()) {
                let shade = self.section_reveal.shade(ui.now);
                if shade > 0.0 {
                    draw::fill(0.0, 0.0, 1920.0, 1080.0, 0.0, draw::faint(draw::rgb(7, 8, 9), shade));
                }
            }
            if self.up { draw::foreground() }
            if barred && !self.stack.is_empty() && ui.admit() { self.bar.draw(ui, &self.stack[0].open, self.up && self.panel.is_none()) }
        }
        if self.panel.is_some() { draw::foreground() }
        self.overlay.draw(ui, self.panel.as_mut());
        if let Some((words, _, _)) = &self.notice {
            let words = draw::cut(words, 1600.0, draw::face(24, 500));
            let w = (draw::wide(&words, draw::face(24, 500)) / 2.0).ceil() * 2.0 + 56.0;
            draw::outline(960.0 - w / 2.0, 976.0, w, 60.0, 30.0, 1.0, white(0.12), draw::rgb(38, 39, 42));
            draw::centred(&words, 960.0, 991.0, draw::face(24, 500), draw::TEXT);
        }
        ui.end_motion(self.surface());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::start::{Kind, Step};
    use serde_json::json;

    const ITEM: &str = "item \"two\", \\ 雪";

    fn press(now: Instant) -> App {
        let mut app = App::new(Core::fixture());
        app.take(Message::Start(Step { kind: Kind::None, ..Default::default() }), now);
        let home = json!({"rows":[{"title":"Continue", "wide":true, "cards":[{
            "id":ITEM, "open":["film",ITEM], "title":"", "meta":"", "progress":0, "watched":false,
            "hold":{"name":"cardMenu","args":["row:7",ITEM]}
        }]}]});
        app.take(Message::read("rails", "home".into(), &home.to_string()).unwrap(), now);
        assert!(app.key(Key::Ok, now));
        assert!(app.spent(Key::Ok));
        app
    }

    #[test]
    fn held_ok_cannot_answer_a_later_sign_in_step() {
        let now = Instant::now();
        for kind in [Kind::Profiles, Kind::Code, Kind::Pin, Kind::Type, Kind::Server, Kind::Ask, Kind::None] {
            let mut app = App::new(Core::fixture());
            app.take(Message::Start(Step { kind: Kind::Wait, ..Default::default() }), now);
            app.key(Key::Ok, now);
            assert!(app.spent(Key::Ok));
            app.take(Message::Start(Step { kind, ..Default::default() }), now);
            assert!(app.spent(Key::Ok));
            assert!(!app.spent(Key::Back));
            app.release(now);
            assert!(!app.spent(Key::Ok));
        }
    }

    #[test]
    fn consent_pointer_needs_motion_and_time_but_remote_is_immediate() {
        let now = Instant::now();
        for motion in [false,true] {
            let mut app = App::new(Core::fixture());
            app.take(Message::Start(Step { kind: Kind::Wait, ..Default::default() }), now);
            let line = json!({"label":"Cancel","heading":false,"value":"","more":false,"tick":0,
                "round":false,"danger":false,"under":""});
            let list = json!({"action_menu":true,"revision":7,"reset":true,"eyebrow":"","title":"Viewer",
                "text":"","at":0,"lines":[line,line]});
            app.pointer = Some((900.,600.));
            app.take(Message::read("panel",String::new(),&list.to_string()).unwrap(),now);
            if motion { app.point(920.,600.,false,now); }
            assert!(!app.point(900.,600.,true,now));
            app.point(900.,600.,true,now + Duration::from_secs(1));
            assert_eq!(app.consent_pointer.is_none(),motion);
        }
    }

    #[test]
    fn startup_account_panel_takes_precedence_over_the_initial_wait() {
        let now = Instant::now();
        let mut app = App::new(Core::fixture());
        app.take(Message::Start(Step { kind: Kind::Wait, ..Default::default() }), now);
        assert!(!app.launch_ready());
        let list = json!({"revision":1,"reset":true,"eyebrow":"","title":"Change account","text":"","at":0,
            "lines":[{"label":"Test","heading":false,"value":"","more":false,"tick":0,
                "round":false,"danger":false,"under":""}]});
        app.take(Message::read("panel", String::new(), &list.to_string()).unwrap(), now);
        assert!(app.launch_ready());
        app.take(Message::Panel(None), now);
        assert!(!app.launch_ready());
    }

    #[test]
    fn launch_waits_for_a_page_but_never_covers_login_or_recovery() {
        let now = Instant::now();
        let mut app = App::new(Core::fixture());
        assert!(!app.launch_ready());
        for kind in [Kind::Wait, Kind::Server, Kind::Code, Kind::Profiles, Kind::Pin, Kind::Type, Kind::Ask, Kind::None] {
            app.take(Message::Start(Step { kind, ..Default::default() }), now);
            assert_eq!(app.launch_ready(), !matches!(kind, Kind::Wait | Kind::None));
        }
        app.take(Message::Failed(first(), "Try again".into()), now);
        assert!(app.launch_ready());
        app.take(Message::Page(first(), Data::Rails(Default::default())), now);
        assert!(app.launch_ready());
        assert!(!app.home_visible());
        assert!(press(now).launch_ready());
    }

    #[test]
    fn immediate_ok_feedback_never_delays_or_replays_the_open() {
        let now = Instant::now();
        let mut app = App::new(Core::fixture());
        app.take(Message::Start(Step { kind: Kind::None, ..Default::default() }), now);
        let doc = json!({"rows":[{"title":"Continue", "wide":true, "cards":[{
            "id":ITEM, "open":["film",ITEM], "title":"", "meta":"", "progress":0, "watched":false
        }]}]});
        app.take(Message::read("rails", "home".into(), &doc.to_string()).unwrap(), now);
        assert!(app.key(Key::Ok, now));
        assert!(app.depressed && app.hold.is_none());
        assert_eq!(app.asked.take().unwrap().0, ("film".into(), ITEM.into()));
        assert!(app.release(now + HELD));
        assert!(!app.depressed && app.asked.is_none());
        assert!(!app.release(now + HELD));
        assert!(app.key(Key::Ok, now));
        app.key(Key::Right, now);
        assert!(!app.depressed);
        assert!(app.key(Key::Ok, now));
        app.covered();
        assert!(!app.depressed);
    }

    #[test]
    fn section_replacement_waits_for_content_and_resumes_at_the_last_frame() {
        let start = Instant::now();
        let ms = |n| start + Duration::from_millis(n);
        let mut reveal = SectionReveal::new();
        assert_eq!(reveal.shade(start), 0.0);
        reveal.replace();
        assert_eq!(reveal.shade(ms(500)), 1.0);
        let halfway = reveal.shade(ms(600));
        assert!(halfway > 0.0 && halfway < 1.0);
        reveal.replace();
        assert_eq!(reveal.shade(ms(900)), halfway);
        assert_eq!(reveal.shade(ms(1100)), 0.0);
        assert!(!reveal.amount.moving(ms(1100)));
    }

    #[test]
    fn short_press_opens_the_original_card_after_a_redraw() {
        let now = Instant::now();
        let mut app = press(now);
        app.take(Message::Page(first(), Data::Rails(Default::default())), now);
        assert!(!app.held(now + Duration::from_millis(499)));
        assert!(app.release(now + Duration::from_millis(499)));
        assert_eq!(app.asked.as_ref().unwrap().0, ("film".into(), ITEM.into()));
        assert!(!app.spent(Key::Ok));
        assert!(!app.held(now + HELD));
    }

    #[test]
    fn long_press_sends_one_menu_and_consumes_repeats_until_release() {
        let now = Instant::now();
        let mut app = press(now);
        assert_eq!(app.hold.as_ref().unwrap().menu, Action::two("cardMenu", "row:7", ITEM));
        assert!(!app.held(now + Duration::from_millis(499)));
        assert!(app.held(now + Duration::from_millis(500)));
        assert!(!app.held(now + Duration::from_secs(1)));
        assert!(app.spent(Key::Ok));
        assert!(!app.spent(Key::Left));
        assert!(!app.release(now + Duration::from_secs(1)));
        assert!(!app.spent(Key::Ok));
        assert!(app.asked.is_none());
    }

    #[test]
    fn cancellation_and_fresh_input_discard_both_card_targets() {
        let now = Instant::now();
        for player in [false, true] {
            let mut app = press(now);
            if player { app.covered(); } else { app.key(Key::Right, now); }
            assert_eq!(app.spent(Key::Ok), player);
            assert!(!app.held(now + HELD));
            assert!(!app.release(now + HELD));
            assert!(app.asked.is_none());
        }
    }

    #[test]
    fn held_ok_on_a_menu_action_cannot_accept_the_following_dialog() {
        let now = Instant::now();
        let mut app = App::new(Core::fixture());
        let menu = |revision, title: &str| {
            let list = serde_json::json!({"revision":revision,"reset":true,"eyebrow":"","title":title,"text":"","at":0,
                "lines":[{"label":"Confirm","heading":false,"value":"","more":false,"tick":0,
                    "round":false,"danger":false,"under":""}]});
            Message::read("panel", String::new(), &list.to_string()).unwrap()
        };
        app.take(menu(7, "Remove"), now);
        assert!(app.key(Key::Ok, now));
        app.take(Message::Panel(None), now);
        app.take(menu(8, "Removed from Home"), now);
        assert!(app.spent(Key::Ok));
        assert!(!app.spent(Key::Down));
        assert!(!app.release(now + HELD));
        assert!(!app.spent(Key::Ok));
        assert!(app.key(Key::Ok, now + HELD));
    }

    #[test]
    fn a_dismissed_overlay_cannot_replay_the_card_press_underneath() {
        let now = Instant::now();
        for panel in [false, true] {
            for long in [false, true] {
                let mut app = press(now);
                if panel {
                    let list = r#"{"revision":7,"reset":true,"eyebrow":"","title":"","text":"","at":0,"lines":[]}"#;
                    app.take(Message::read("panel", String::new(), list).unwrap(), now);
                    app.take(Message::Panel(None), now);
                } else {
                    app.take(Message::Start(Step { kind: Kind::Profiles, over: true, ..Default::default() }), now);
                    app.take(Message::Start(Step { kind: Kind::None, ..Default::default() }), now);
                }
                assert!(app.spent(Key::Ok));
                if long { assert!(!app.held(now + HELD)); }
                assert!(!app.release(if long { now + HELD } else { now }));
                assert!(!app.spent(Key::Ok));
                assert!(app.asked.is_none());
            }
        }
    }

    #[test]
    fn back_and_the_player_mark_the_level_whose_artwork_will_return() {
        let mut app = App::new(Core::fixture());
        app.stack.push(Level::new(first()));
        app.stack.push(Level::new(("grid".into(), "wall".into())));
        app.stack.push(Level::new(("film".into(), "detail".into())));

        app.covered();
        assert!(app.stack[2].returning);
        assert!(app.back());
        assert!(app.stack[1].returning);
        assert!(!app.stack[0].returning);
        assert!(app.back());
        assert!(app.stack[0].returning);
    }

    #[test]
    fn back_cancels_the_loading_destination_before_leaving_the_current_title() {
        let now = Instant::now();
        let mut app = App::new(Core::fixture());
        app.take(Message::Start(Step { kind: Kind::None, ..Default::default() }), now);
        let film = ("film".to_string(), ITEM.to_string());
        app.stack.push(Level::new(film.clone()));
        let target = ("grid".to_string(), "person".to_string());
        assert!(app.did(Did::Open(target.clone()), now));
        assert!(app.key(Key::Back, now));
        assert!(app.asked.is_none());
        assert_eq!(app.stack.last().unwrap().open, film);
        app.take(Message::Page(target, Data::Rails(Default::default())), now);
        assert_eq!(app.stack.len(), 2);
        assert!(app.key(Key::Back, now));
        assert_eq!(app.stack.len(), 1);
        assert_eq!(app.stack[0].open, first());
    }

    #[test]
    fn back_during_pick_navigation_cancels_the_destination_before_the_pick_handler_runs() {
        let now = Instant::now();
        let mut app = App::new(Core::fixture());
        app.take(Message::Start(Step { kind: Kind::None, ..Default::default() }), now);
        let pick = ("pick".to_string(), String::new());
        assert!(app.did(Did::Open(pick.clone()), now));
        let data = json!({"why":"", "title":"One", "text":"", "at":0, "options":[]});
        app.take(Message::read("pick", String::new(), &data.to_string()).unwrap(), now);
        assert!(app.did(Did::Open(("film".into(), ITEM.into())), now));
        assert!(app.key(Key::Back, now));
        assert!(app.asked.is_none());
        assert_eq!(app.stack.last().unwrap().open, pick);
        app.take(Message::Page(("film".into(), ITEM.into()), Data::Rails(Default::default())), now);
        assert_eq!(app.stack.len(), 2);
    }

    fn series_frame(ids: &[&str]) -> Message {
        let seasons = ids.iter().map(|id| json!({"label":"", "at":0, "episodes":[{
            "id":id, "title":"Episode", "meta":"", "progress":0, "watched":false,
            "badge":"", "parts":[], "overview":"", "play":"", "resume":false
        }]})).collect::<Vec<_>>();
        let data = json!({"id":"s", "title":"Series", "chip":"", "parts":[], "tagline":"",
            "overview":"", "rating":0, "credit":"", "choices":[], "resume":false,
            "listed":false, "options":false, "cast":[], "trailers":[], "facts":[],
            "series":{"started":false, "season":0, "seasons":seasons}});
        Message::read("series", "s".into(), &data.to_string()).unwrap()
    }

    fn open_series(now: Instant, ids: &[&str]) -> App {
        let mut app = App::new(Core::fixture());
        app.take(Message::Start(Step { kind: Kind::None, ..Default::default() }), now);
        app.take(Message::Page(first(), Data::Rails(Default::default())), now);
        app.take(Message::Go(("series".into(), "s".into())), now);
        app.take(series_frame(ids), now);
        assert!(app.there() && !app.waiting());
        app
    }

    #[test]
    fn short_season_press_enters_episodes_and_a_hold_never_starts_playback() {
        let now = Instant::now();
        let mut app = open_series(now, &["first", "second"]);
        assert!(app.key(Key::Down, now));
        assert!(app.key(Key::Ok, now));
        assert!(!app.focused_play());
        assert!(app.release(now));
        assert!(app.key(Key::Ok, now));
        let hold = app.hold.as_ref().unwrap();
        assert_eq!(hold.menu, Action::two("episodeMenu", "s", "first"));
        assert_eq!(hold.tap, Some(Did::Call(Action::two("playEpisode", "first", false))));
        assert!(app.held(now + HELD));
        assert!(!app.release(now + HELD));
        assert!(app.asked.is_none());
        assert!(app.key(Key::Up, now));
        assert!(app.key(Key::Ok, now));
        assert_eq!(app.hold.as_ref().unwrap().menu, Action::two("seasonMenu", "s", "first"));
        assert!(app.held(now + HELD));
        assert!(!app.release(now + HELD));
    }

    fn series_failure() -> Message {
        Message::Failed(("series".into(), "s".into()), "This page couldn't be loaded. Try again later.".into())
    }

    #[test]
    fn back_from_show_keeps_the_episode_card_or_detail_button_focused() {
        let now = Instant::now();
        for detail in [false, true] {
            let mut app = App::new(Core::fixture());
            app.take(Message::Start(Step { kind: Kind::None, ..Default::default() }), now);
            let cards = ["a","e"].map(|id| json!({"id":id,"open":["film",id],
                "title":id,"meta":"","progress":0,"watched":false}));
            let home = json!({"rows":[{"title":"Continue Watching","wide":true,"cards":cards}]});
            app.take(Message::read("rails", "home".into(), &home.to_string()).unwrap(), now);
            assert!(app.key(Key::Right, now));
            if detail {
                app.take(Message::Go(("film".into(),"e".into())), now);
                let film = json!({"id":"e","title":"Episode","chip":"","parts":[],"tagline":"",
                    "overview":"","rating":0,"credit":"","choices":[],"resume":false,"listed":false,
                    "options":false,"cast":[],"trailers":[],"facts":[]});
                app.take(Message::read("film","e".into(),&film.to_string()).unwrap(), now);
                assert!(app.key(Key::Right, now)); // Watchlist
                assert!(app.key(Key::Right, now)); // More
            }
            let source = app.stack.last().unwrap().open.clone();
            app.take(Message::Go(("series".into(),"s".into())), now);
            app.take(series_frame(&["e"]), now);
            assert!(app.key(Key::Back, now));
            assert_eq!(app.stack.last().unwrap().open, source);
            assert!(!app.key(Key::Right, now));
            assert!(app.key(Key::Left, now));
        }
    }

    #[test]
    fn series_read_failure_after_first_paint_shows_a_notice_and_preserves_focus_and_back() {
        let now = Instant::now();
        for ids in [&[][..], &[""][..]] {
            let mut app = open_series(now, ids);
            assert!(app.key(Key::Right, now));
            app.take(series_failure(), now);
            assert_eq!(app.notice.as_ref().map(|n| n.0.as_str()), Some("This page couldn't be loaded. Try again later."));
            assert!(app.there() && !app.waiting());
            assert!(app.key(Key::Left, now), "focus stayed on Watchlist");
            assert!(app.key(Key::Back, now));
            assert_eq!(app.stack.last().unwrap().open, first());
        }
    }

    #[test]
    fn series_read_failure_respects_usable_rows_on_initial_and_later_frames() {
        let now = Instant::now();
        for initial in [true, false] {
            let mut app = open_series(now, if initial { &["", "e"] } else { &[] });
            if !initial { app.take(series_frame(&["", "e"]), now); }
            app.take(series_failure(), now);
            assert!(app.notice.is_none());
        }
    }

    #[test]
    fn series_read_failure_arrow_repeats_keep_the_original_expiry_frame() {
        let now = Instant::now();
        for (key, moved) in [(Key::Left, false), (Key::Right, true)] {
            let mut app = open_series(now, &[]);
            assert_eq!(app.key(key, now), moved);
            app.take(series_failure(), now);
            let repeat = now + Duration::from_secs(1);
            // Inside::key delivers the repeat and cancels any hold it began.
            assert!(!app.spent(key));
            assert_eq!(app.key(key, repeat), moved);
            app.forget();
            assert_eq!(app.notice.as_ref().map(|n| n.1), Some(now));
            app.expire_notice(now + NOTICE);
            assert!(app.notice.is_some());
            let expiry = now + NOTICE + Duration::from_millis(1);
            assert!(app.moving(expiry), "the last frame must erase the notice even without key damage");
            app.expire_notice(expiry);
            assert!(app.notice.is_none());
            assert!(!app.moving(expiry));
        }
    }

    #[test]
    fn series_read_failure_notice_is_retired_by_overlays_even_between_frames() {
        let now = Instant::now();
        for panel in [true, false] {
            let mut app = open_series(now, &[]);
            app.take(series_failure(), now);
            assert!(app.notice.is_some());
            if panel {
                app.take(Message::read("panel", String::new(),
                    r#"{"revision":7,"reset":true,"eyebrow":"","title":"","text":"","at":0,"lines":[]}"#).unwrap(), now);
                app.take(Message::Panel(None), now);
            } else {
                app.take(Message::Start(Step { kind: Kind::Profiles, over: true, ..Default::default() }), now);
                app.take(Message::Start(Step { kind: Kind::None, ..Default::default() }), now);
            }
            assert!(app.notice.is_none());
        }
    }

    #[test]
    fn series_read_failure_stays_silent_behind_another_page_or_overlay() {
        let now = Instant::now();
        for cover in ["pending", "other", "panel", "account", "player"] {
            let mut app = open_series(now, &[]);
            match cover {
                "pending" => app.take(Message::Go(("grid".into(), "person:p".into())), now),
                "other" => {
                    let destination = ("rails".to_string(), "movies".to_string());
                    app.take(Message::Go(destination.clone()), now);
                    app.take(Message::Page(destination, Data::Rails(Default::default())), now);
                }
                "panel" => app.take(Message::read("panel", String::new(),
                    r#"{"revision":7,"reset":true,"eyebrow":"","title":"","text":"","at":0,"lines":[]}"#).unwrap(), now),
                "account" => app.take(Message::Start(Step { kind: Kind::Profiles, over: true, ..Default::default() }), now),
                _ => {}
            }
            app.take(series_failure(), now);
            // Inside drains messages before handing the frame to the player.
            if cover == "player" { app.covered(); }
            assert!(app.notice.is_none(), "{cover}");
            if cover == "pending" { assert!(app.waiting()); }
        }
    }

    #[test]
    fn request_cards_do_not_wait_for_a_page_or_replace_the_section() {
        let now = Instant::now();
        let mut app = App::new(Core::fixture());
        let id = format!("request:{ITEM}");
        app.up = true;
        assert!(app.did(Did::Open(("request".into(), id)), now));
        assert!(app.up && app.stack.is_empty() && app.asked.is_none());
    }

    #[test]
    fn a_card_accepts_only_the_two_native_menu_shapes_or_no_menu() {
        let mut doc = json!({"id":ITEM, "open":["film",ITEM], "title":"", "meta":"", "progress":0, "watched":false});
        let decode = |doc: &serde_json::Value| serde_json::from_value::<Card>(doc.clone());
        assert!(decode(&doc).unwrap().hold.is_none());
        doc["hold"] = json!(null);
        assert!(decode(&doc).unwrap().hold.is_none());
        doc["hold"] = json!({"name":"titleMenu","args":[ITEM]});
        let card = decode(&doc).unwrap();
        assert_eq!(card.hold, Some(Action::one("titleMenu", ITEM)));
        for invalid in [json!("titleMenu"), json!({"name":"titleMenu","args":[false]}),
            json!({"name":"cardMenu","args":[ITEM]}), json!({"name":"signOut","args":[]})] {
            doc["hold"] = invalid;
            assert!(decode(&doc).is_err());
        }
    }
}
