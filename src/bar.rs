//! The bar at the top: search, the sections with what lies under them, the clock and the viewer's own menu.
//! Places are the web app's (`web/bar-focus.json`, `web/menu*.json`).
use crate::action::Action;
use crate::draw::*;
use crate::pages::Did;
use crate::view::{Bar as Data, Go, Open};
use crate::Key;
use plx_gfx::gfx;

mod motion;

const DARK: Ink = rgb(8, 9, 10);
const MENU: (f32, f32, f32) = (1452.0, 128.0, 380.0);
const LIST: f32 = 320.0;

/// Where the pointer is: an item, a line under it, a line of the list beside that, a line of the viewer's menu.
pub const ITEM: u8 = 100;
const LINE: u8 = 101;
const PART: u8 = 102;
const VIEWER: u8 = 103;

pub struct Bar {
    data: Option<Data>,
    motion: motion::Motion,
    flyout_hit: Option<usize>,
    spots_current: bool,
    /// The item with the focus; one past the last is the viewer.
    at: usize,
    /// The way into what hangs under it: nothing, a line, a line of the list beside it.
    deep: Vec<usize>,
    /// The viewer's menu is open.
    menu: bool,
}
impl Go {
    // Library names are viewer data, even when they happen to match a menu label.
    // Keep the original label and destination untouched for focus and navigation.
    fn caption(&self) -> &str {
        use crate::localize::Key as K;
        let key = match (self.call.as_deref(), self.show.as_ref()) {
            (Some("openSettings"), _) => K::NavSettings,
            (Some("openInbox"), _) => K::NotificationsInboxTitle,
            (Some("openWatchTogether"), _) => K::WatchPartyPickerWatchTogether,
            (Some("switchProfile"), _) => K::MenuSwitchProfile,
            (Some("changeAccount"), _) => K::MenuChangeAccount,
            (Some("signOut"), _) => K::MenuSignOut,
            (None, Some((kind, id))) => match (kind.as_str(), id.as_str(), self.icon.as_str()) {
                ("rails", "home", "") => K::NavHome,
                ("rails", "movies", "") => K::TopBarMovies,
                ("rails", "series", "") => K::TopBarSeries,
                ("rails", "foryou", "") => K::TopBarForYou,
                ("rails", "foryou", "sparkles") => K::ForYouRecommendations,
                ("rails", "requests", "requests") => K::MenuRequests,
                ("rails", _, "sparkles") => K::LibraryRecommended,
                ("grid", "history", "history") => K::MenuHistory,
                ("grid", "favorites", "heart") => K::MenuFavorites,
                ("grid", "watchlist", "bookmark") => K::MenuWatchlist,
                ("grid", _, "grid") if id.starts_with("browse:") => K::NavBrowse,
                ("grid", _, "collections") => K::LibraryCollections,
                ("calendar", "", "") => K::TopBarCalendar,
                ("settings", "", "settings") => K::NavSettings,
                _ => return &self.label,
            },
            _ => return &self.label,
        };
        crate::localize::active().caption(key, &self.label)
    }
}

// Reserve the clock independently of its current digits. Anchor shorter
// rows at the original position and give longer translations the free area
// after the logo. Focus and hit testing use the same measured tab widths.
fn tab_geometry(items: &[Go]) -> (f32, f32, i32) {
    if crate::localize::active().tag() == "en" { return (547.0, 29.0, 27); }
    for (pad, px) in [(29.0,27), (20.0,27), (16.0,25), (14.0,23), (12.0,21), (8.0,21)] {
        let span: f32 = items.iter().map(|item| tab_width(item, pad, px) + 8.0).sum();
        let start = (1600.0 - span).min(547.0);
        if start >= 314.0 { return (start, pad, px); }
    }
    (314.0, 8.0, 20)
}

fn tab_width(item: &Go, pad: f32, px: i32) -> f32 {
    if item.label.is_empty() { return 60.0; }
    let text = item.caption();
    let mut w = wide(text, face(px, 500));
    if crate::localize::active().tag() != "en" {
        w = w.max(wide(text, face(px, 600)));
    }
    (w / 2.0).ceil() * 2.0 + 2.0 * pad
}

impl Bar {
    pub fn new() -> Bar { Bar { data: None, motion: motion::Motion::new(), flyout_hit: None, spots_current: false, at: 1, deep: vec![], menu: false } }
    /// Return whether this is still the same control after the refresh.
    /// Action identity stays in the bar. No labels or calls leave it.
    pub fn renew(&mut self, data: Data) -> bool {
        let selection = (self.menu, self.deep.len());
        // Never reinterpret a displayed row index against a new list.
        self.flyout_hit = None;
        self.spots_current = false;
        self.motion.reset_follow();
        let viewer_changed = self.data.as_ref().is_some_and(|d| d.name != data.name || d.initial != data.initial || d.image != data.image);
        if viewer_changed {
            self.leave();
            self.motion = motion::Motion::new();
        }
        let previous = self.at;
        let on = self.data.as_ref().and_then(|d| d.items.get(self.at)).map(|i| i.label.clone());
        let last = self.data.as_ref().is_some_and(|d| self.at >= d.items.len());
        self.at = if last { data.items.len() } else { on.and_then(|l| data.items.iter().position(|i| i.label == l)).unwrap_or(1) };
        let same = |a: &Go, b: &Go| a.label == b.label && a.show == b.show && a.call == b.call;
        let anchor = if last { !viewer_changed } else {
            self.items().get(previous).zip(data.items.get(self.at)).is_some_and(|(a,b)| same(a,b))
        };
        // A server can add or remove a screen while the viewer menu is
        // open. Never move a pending OK to a different action, e.g. Sign Out.
        if self.menu {
            let selected = self.deep.first().and_then(|n| self.data.as_ref()?.menu.iter().flatten().nth(*n));
            match selected.and_then(|old| data.menu.iter().flatten().position(|g| same(g, old))) {
                Some(index) => self.deep = vec![index],
                None => self.leave(),
            }
        }
        if !self.menu && !self.deep.is_empty() {
            let mut old = self.items().get(previous);
            let mut new = data.items.get(self.at);
            let mut valid = true;
            for &n in &self.deep {
                old = old.and_then(|g| g.more.get(n));
                new = new.and_then(|g| g.more.get(n));
                if !matches!((old, new), (Some(a), Some(b)) if same(a,b)) {
                    valid = false;
                    break;
                }
            }
            if !valid { self.deep.clear() }
        }
        self.data = Some(data);
        // The list may have changed under the focus.
        while !self.deep.is_empty() && self.deep.last().is_some_and(|n| *n >= self.lines(self.deep.len() - 1).len()) { self.deep.pop(); }
        anchor && selection == (self.menu, self.deep.len())
    }
    fn items(&self) -> &[Go] { self.data.as_ref().map_or(&[], |d| &d.items) }
    /// What the list at this depth holds.
    fn lines(&self, depth: usize) -> Vec<&Go> {
        if self.menu { return self.data.iter().flat_map(|d| d.menu.iter().flatten()).collect() }
        let Some(item) = self.items().get(self.at) else { return vec![] };
        if depth == 0 { item.more.iter().collect() } else { self.deep.first().and_then(|n| item.more.get(*n)).map_or(vec![], |l| l.more.iter().collect()) }
    }
    /// The focus comes up from the page: to the section it belongs to.
    pub fn enter(&mut self, open: &Open) { self.leave(); self.at = self.belongs(open) }
    /// Home, whether Back came from its page or from another item.
    pub fn home(&mut self) { self.leave(); self.at = 1 }
    pub fn at_home(&self) -> bool { self.at == 1 && self.deep.is_empty() && !self.menu }
    /// Only the viewer menu and a focused section with lines extend over the page.
    pub fn covers_page(&self, focused: bool) -> bool {
        self.menu || focused && (self.motion.preview.open == Some(self.at)
            || self.motion.preview.eligible(self.at) && self.items().get(self.at).is_some_and(|item| !item.more.is_empty()))
    }
    pub fn leave(&mut self) {
        self.deep.clear();
        self.menu = false;
        self.motion.preview = motion::Preview::default();
        self.motion.clear_labels();
        self.flyout_hit = None;
    }
    fn close(&mut self) {
        self.leave();
        self.motion.preview.close(self.at);
    }

    fn preview(&mut self, focus: bool, now: std::time::Instant) -> bool {
        let eligible = self.data.as_ref().is_some_and(|d| {
            if self.at == d.items.len() { d.menu.iter().any(|g| !g.is_empty()) }
            else { d.items.get(self.at).is_some_and(|g| !g.more.is_empty()) }
        });
        let target = (focus && eligible).then_some(self.at);
        if self.motion.preview.open.is_some() && self.motion.preview.open != target && target.is_some() {
            self.motion.reset_follow();
        }
        self.motion.preview.update(target, !self.deep.is_empty(), now)
    }

    /// Check before routing a pointer press to OK, including between frames.
    pub fn accepts(&self, (kind, n): Spot) -> bool {
        if !self.spots_current { return false }
        let open = self.motion.preview.open == Some(self.at);
        match kind {
            ITEM => n <= self.items().len(),
            VIEWER => open && self.at == self.items().len()
                && self.data.iter().flat_map(|d| d.menu.iter().flatten()).nth(n).is_some(),
            LINE => open && self.items().get(self.at).is_some_and(|g| n < g.more.len()),
            PART => open && self.flyout_hit.and_then(|row| self.items().get(self.at)?.more.get(row))
                .is_some_and(|g| n < g.more.len()),
            _ => false,
        }
    }

    fn belongs(&self, open: &Open) -> usize {
        fn holds(go: &Go, open: &Open) -> bool { go.show.as_ref() == Some(open) || go.more.iter().any(|m| holds(m, open)) }
        self.items().iter().position(|i| holds(i, open)).unwrap_or(usize::MAX)
    }
    /// A press beside a floating menu closes it without activating the page.
    pub fn beside(&self, on: Option<Spot>) -> bool {
        self.menu && on.is_none_or(|s| s.0 != VIEWER && s != WALL)
            || (self.motion.preview.open == Some(self.at) || !self.deep.is_empty())
                && on.is_none_or(|s| s.0 < ITEM)
    }
    /// The viewer's own picture is there.
    pub fn viewers(&self, on: Option<Spot>) -> bool { on == Some((ITEM, self.items().len())) }
    pub fn point(&mut self, (part, n): Spot) -> bool {
        let was = (self.at, self.deep.clone(), self.menu);
        match part {
            ITEM => (self.at, self.deep, self.menu) = (n, vec![], false),
            LINE => self.deep = vec![n],
            VIEWER => { self.menu = true; self.deep = vec![n] }
            PART if !self.deep.is_empty() => {
                if let Some(row) = self.flyout_hit { self.deep[0] = row }
                self.deep.truncate(1);
                self.deep.push(n)
            }
            _ => {}
        }
        if was.0 != self.at { self.motion.preview.moved() }
        was != (self.at, self.deep.clone(), self.menu)
    }
    /// `Did::Nothing` for Back means that nothing here was open.
    pub fn key(&mut self, key: Key) -> Did {
        let items = self.items().len();
        if items == 0 { return Did::Nothing }
        self.at = self.at.min(items);
        let previous = self.at;
        let depth = self.deep.len();
        let lines = if depth > 0 { self.lines(depth - 1).len() } else { 0 };
        match (key, depth) {
            (Key::Back, 0) if self.motion.preview.open == Some(self.at) => self.close(),
            (Key::Back, 1) => self.close(),
            (Key::Back, 1..) => { self.deep.pop(); }
            (Key::Left, 0) if self.at > 0 => self.at -= 1,
            (Key::Right, 0) if self.at < items => self.at += 1,
            (Key::Down | Key::Ok, 0) if self.at == items && self.data.as_ref().is_some_and(|d| d.menu.iter().any(|g| !g.is_empty())) => {
                self.menu = true;
                self.deep = vec![0];
            }
            (Key::Down, 0) => {
                if self.lines(0).is_empty() { return Did::Down }
                self.deep.push(0)
            }
            (Key::Ok, _) => {
                let go = if depth == 0 { self.items().get(self.at).cloned() } else { self.lines(depth - 1).get(self.deep[depth - 1]).map(|g| (*g).clone()) };
                let Some(go) = go else { return Did::Nothing };
                if let Some(open) = go.show { self.leave(); return Did::Open(open) }
                if let Some(call) = go.call { self.leave(); return Did::Call(Action::new(call)) }
                return Did::Nothing;
            }
            (Key::Down, _) if self.deep[depth - 1] + 1 < lines => self.deep[depth - 1] += 1,
            // Past the last line the page follows.
            (Key::Down, 1) if !self.menu => { self.leave(); return Did::Down }
            (Key::Up, _) if depth > 0 && self.deep[depth - 1] > 0 => self.deep[depth - 1] -= 1,
            (Key::Up, 1) => self.close(),
            (Key::Right, 1) if !self.menu && !self.lines(1).is_empty() => self.deep.push(0),
            (Key::Left, 2) => { self.deep.pop(); }
            _ => return Did::Nothing,
        }
        if self.at != previous { self.motion.preview.moved() }
        Did::Moved
    }

    // The destination is visible on the first frame, even when its lift
    // starts from zero. The previous ring can continue fading out.
    fn viewer_outline(selected: bool, lift: f32) -> f32 {
        if selected { 1.0 } else { lift }
    }

    pub fn draw(&mut self, ui: &mut Ui, open: &Open, focus: bool) {
        self.spots_current = true;
        self.motion.brightness.go_smooth(if focus { 1.0 } else { 0.7 }, 200, ui.now);
        let light = self.motion.brightness.decorative(ui.now);
        // The 616 × 210 signature fits the tab height exactly. Its visible left edge lands at 88.
        ui.icon(Icon::Wordmark, 86.0, 58.0, 176, 60, white(light));
        let (mut x, pad, px) = tab_geometry(self.items());
        let here = self.belongs(open);
        let count = self.items().len();
        let visible = self.preview(focus, ui.now);
        self.motion.switch(ui.now);
        if self.motion.preview.pending.is_some() { ui.wake() }
        // Page spots were submitted before the bar. Leave only the live
        // anchor and menu spots available while a preview covers the page.
        if visible { no_spots() }
        // Preview shells, dimmed parent rows and departing labels do not
        // count as the first frame of the selected control.
        if focus { expect_cue() }
        let target = (focus && self.deep.is_empty()).then_some(self.at.min(count));
        self.motion.update(count, target, here, ui.now);
        let mut under = None;
        for (n, item) in self.items().iter().enumerate() {
            let w = tab_width(item, pad, px);
            spot(x, 58.0, w, 60.0, (ITEM, n));
            let (on, active) = (focus && self.at == n && !self.menu, here == n);
            let (lit, selected) = self.motion.tab(n, ui.now);
            if on && visible { under = Some(x + w / 2.0) }
            if selected > 0.0 && lit < 1.0 {
                let a = light * selected * (1.0 - lit);
                outline(x, 58.0, w, 60.0, 30.0, 1.0, white(0.19 * a), white(0.08 * a));
            }
            if target == Some(n) { cue(x, 58., w, 60., 0., 1080.) }
            if lit > 0.0 || target == Some(n) {
                gfx::draw_shadow(x, 58.0, w, 60.0, 30.0, 24.0, 0.0, 30.0, white(0.28 * lit * light).as_ptr());
                // Mark the new owner immediately, even at frame zero.
                if lit == 1.0 {
                    fill(x - 2.0, 56.0, w + 4.0, 64.0, 32.0, white(0.88 * light));
                } else {
                    outline(x - 2.0, 56.0, w + 4.0, 64.0, 32.0, 2.0, white(light * if target == Some(n) { 0.88 } else { 0.88 * lit }), white(0.0));
                }
                fill(x, 58.0, w, 60.0, 30.0, faint(TEXT, lit * light));
            }
            let ink = if lit >= 0.5 { DARK } else { white(if selected == 1.0 { 0.9 } else { 0.62 + 0.28 * selected }) };
            let ink = faint(ink, ink[3] * light);
            if item.label.is_empty() { ui.icon(Icon::Search, x + 15.0, 73.0, 30, 30, ink) } else { put(item.caption(), x + pad, 72.0 + ((27 - px) / 2) as f32, face(px, if on || active { 600 } else { 500 }), ink); }
            x += w + 8.0;
        }
        let time = time();
        put(&time, 1754.0 - wide(&time, clock(27, 500)), 72.0, clock(27, 500), white(0.62 * light));
        let Some(data) = &self.data else { return };
        spot(1776.0, 60.0, 56.0, 56.0, (ITEM, data.items.len()));
        let viewer = self.motion.tab(count, ui.now).0;
        let ring = Self::viewer_outline(target == Some(count), viewer);
        if target == Some(count) && ring > 0. { cue(1772., 56., 64., 64., 0., 1080.) }
        if ring > 0.0 {
            gfx::draw_shadow(1776.0, 60.0, 56.0, 56.0, 28.0, 24.0, 0.0, 28.0, white(0.28 * viewer * light).as_ptr());
            outline(1772.0, 56.0, 64.0, 64.0, 32.0, 4.0, white(0.94 * ring * light), white(0.0));
        }
        person(ui, data, 1776.0, 60.0, 56, 28.0, 15.0, light);
        let item = under.and_then(|_| data.items.get(self.at)).filter(|i| !i.more.is_empty());
        let child = item.and_then(|i| self.deep.first().copied().filter(|&n| i.more.get(n).is_some_and(|l| !l.more.is_empty())));
        let offset = self.motion.anchor(ui, child, self.deep.len() > 1);
        if child.is_none() { self.motion.flyout.hide(true, ui.now) }
        self.flyout_hit = None;
        if visible && self.at == count {
            Self::viewer(ui, data, &self.deep, &mut self.motion.panel)
        } else if let (Some(mid), Some(item)) = (under, item) {
            self.flyout_hit = Self::lists(ui, mid, item, &self.deep, offset, &mut self.motion)
        } else {
            self.motion.panel.hide(false, ui.now)
        }
    }

    /// What hangs under a section: its list, and beside it the parts of one library of several.
    fn lists(ui: &mut Ui, mid: f32, item: &Go, deep: &[usize], offset: f32, motion: &mut motion::Motion) -> Option<usize> {
        // As wide as its longest line wants.
        let room = |lines: &[Go]| -> f32 { lines.iter().map(|l| wide(l.caption(), face(22, 600)).ceil() + if l.more.is_empty() { 66.0 } else { 94.0 }).fold(LIST, f32::max).min(460.0) };
        let w = room(&item.more);
        let x = (mid - w / 2.0).round();
        let h = item.more.len() as f32 * 45.0 + 13.0;
        let a = motion.panel.show([x, 124.0, w, h], motion::Layer::List, deep.len() == 1, ui.now);
        spot(x, 124.0, w, h, WALL);
        Self::rows(ui, &item.more, deep, 0, [x, 124.0, w], a, true);

        let labels = motion.labels(ui.now, deep.len() > 1);
        let row = labels.current?;
        let lines = &item.more.get(row)?.more;
        let (x, y, w) = (x + w + 8.0, 124.0 + offset, room(lines));
        let h = lines.len() as f32 * 45.0 + 13.0;
        let a = motion.flyout.show([x, y, w, h], motion::Layer::Flyout, deep.len() > 1, ui.now);
        spot(x, y, w, h, WALL);
        // The outgoing layer never owns a hit. During dwell the displayed
        // row remains the pointer target. Right always follows the D-pad.
        if let Some(old) = labels.outgoing.and_then(|i| item.more.get(i)) {
            clip(x, y, w, h);
            Self::rows(ui, &old.more, deep, 1, [x, y, w], a * (1.0 - labels.alpha), false);
            unclip();
        }
        Self::rows(ui, lines, deep, 1, [x, y, w], a * labels.alpha, true);
        Some(row)
    }

    fn rows(ui: &mut Ui, lines: &[Go], deep: &[usize], depth: usize, [x, y, w]: [f32; 3], a: f32, interactive: bool) {
        for (n, line) in lines.iter().enumerate() {
            let (top, on) = (y + 8.0 + n as f32 * 45.0, interactive && deep.get(depth) == Some(&n));
            if interactive { spot(x, top, w, 45.0, (if depth == 0 { LINE } else { PART }, n)) }
            // The line that led to the list beside it stays marked.
            let led = on && deep.len() > depth + 1;
            if on && !led && a > 0. { cue(x + 8., top, w - 16., 42., 0., 1080.) }
            if on { fill(x + 8.0, top, w - 16.0, 42.0, 8.0, if led { white(0.12 * a) } else { faint(TEXT, a) }) }
            let ink = if on && !led { faint(DARK, a) } else { white(0.9 * a) };
            if let Some(i) = Icon::named(&line.icon) { ui.icon(i, x + 17.0, top + 12.0, 18, 18, ink) }
            put(&cut(line.caption(), w - if line.more.is_empty() { 60.0 } else { 88.0 }, face(22, 600)), x + 44.0, top + 8.0, face(22, 600), ink);
            if !line.more.is_empty() { ui.icon(Icon::Chevron, x + w - 35.0, top + 12.0, 18, 18, faint(ink, 0.6 * a)) }
        }
    }

    fn viewer(ui: &mut Ui, data: &Data, deep: &[usize], surface: &mut motion::Surface) {
        let (x, y, w) = MENU;
        let h = 87.0 + data.menu.iter().map(|g| g.len() as f32 * 42.0 + 16.0).sum::<f32>();
        let a = surface.show([x, y, w, h], motion::Layer::Viewer, !deep.is_empty(), ui.now);
        spot(x, y, w, h, WALL);
        person(ui, data, x + 21.0, y + 21.0, 42, 12.0, 8.0, a);
        put(&cut(&data.name, 284.0, face(22, 900)), x + 75.0, y + 15.0, face(22, 900), white(0.96 * a));
        // Letters with room between them are cut by hand.
        let mut under = data.under.clone();
        while spaced_wide(&under, face(22, 900), 1.0) > 284.0 { under = under.trim_end_matches('…').chars().rev().skip(1).collect::<Vec<_>>().into_iter().rev().collect::<String>() + "…" }
        spaced(&under, x + 75.0, y + 43.0, face(22, 900), white(0.58 * a), 1.0);
        let (mut top, mut n) = (y + 87.0, 0);
        for group in &data.menu {
            fill(x + 15.0, top, w - 30.0, 1.0, 0.0, white(0.09 * a));
            top += 9.0;
            for line in group {
                let on = deep.first() == Some(&n);
                if on && a > 0. { cue(x + 11., top, 358., 42., 0., 1080.) }
                spot(x, top, w, 42.0, (VIEWER, n));
                let out = line.call.as_deref() == Some("signOut");
                if on { fill(x + 11.0, top, 358.0, 42.0, 12.0, faint(if out { rgb(255, 225, 231) } else { TEXT }, a)) }
                let ink = if on { faint(DARK, a) } else if out { [1.0, 188.0 / 255.0, 193.0 / 255.0, 0.96 * a] } else { white(0.9 * a) };
                if let Some(i) = Icon::named(&line.icon) { ui.icon(i, x + 23.0, top + 11.0, 20, 20, ink) }
                put(&cut(line.caption(), 300.0, face(22, 700)), x + 53.0, top + 8.0, face(22, 700), ink);
                top += 42.0;
                n += 1;
            }
            top += 7.0;
        }
    }
}

fn person(ui: &mut Ui, data: &Data, x: f32, y: f32, size: u32, r: f32, down: f32, a: f32) {
    let (url, s) = (data.image.as_deref().unwrap_or(""), size as f32);
    let got = ui.art.get(url, size, size, crate::pictures::Fit::Cover, ui.now);
    if got.is_none_or(|p| p.shown < 1.0) { fill(x, y, s, s, r, faint(rgb(27, 28, 30), a)); if url.is_empty() || ui.art.failed(url, size, size, crate::pictures::Fit::Cover) { centred(&data.initial, x + s / 2.0, y + down, face(22, 700), faint(TEXT, a)) } }
    if let Some(p) = got { picture(p, x, y, s, s, r, p.shown * a) }
}

fn time() -> String {
    // SAFETY: both write into `tm`, which is ours.
    let tm = unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        let at = libc::time(std::ptr::null_mut());
        libc::localtime_r(&at, &mut tm);
        tm
    };
    format!("{}:{:02} {}", (tm.tm_hour + 11) % 12 + 1, tm.tm_min, if tm.tm_hour < 12 { "AM" } else { "PM" })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn translated_menu_labels_cannot_rename_a_library_or_change_focus() {
        let home = go("Home", "home", vec![]);
        let mut library = go("Home", "movies:1", vec![]);
        library.icon = "film".into();
        let language = crate::localize::Language::resolve_for_test("de");
        crate::localize::set_viewer(Some(language));
        assert_eq!(library.caption(), "Home");
        assert_eq!(home.caption(), language.word(crate::localize::Key::NavHome));
        assert_ne!(home.caption(), library.caption());
        assert_eq!(home.label, "Home");
        assert_eq!(home.show.as_ref().unwrap().1, "home");
        crate::localize::set_viewer(None);
    }
    #[test]
    fn all_menu_translations_fit_between_the_wordmark_and_clock() {
        let mut items = vec![go("", "search", vec![]), go("Home","home",vec![]),
            go("Movies","movies",vec![]), go("Series","series",vec![]),
            go("For You","foryou",vec![]), go("Calendar","",vec![])];
        items[5].show = Some(("calendar".into(),String::new()));
        for language in crate::localize::available_for_test() {
            crate::localize::set_viewer(Some(language));
            let (left, pad, px) = tab_geometry(&items);
            let span: f32 = items.iter().map(|item| tab_width(item, pad, px) + 8.0).sum();
            assert!(left >= 314.0 && left+span <= 1600.0, "{} {} {}", language.tag(), left, span);
        }
        crate::localize::set_viewer(None);
    }
    fn go(label: &str, id: &str, more: Vec<Go>) -> Go { Go { label: label.into(), icon: String::new(), show: Some(("rails".into(), id.into())), call: None, more } }
    fn bar() -> Bar {
        let mut b = Bar::new();
        let leave = Go { call: Some("signOut".into()), show: None, ..go("Sign Out", "", vec![]) };
        b.renew(Data { items: vec![go("", "search", vec![]), go("Home", "home", vec![]), go("Movies", "movies", vec![go("A", "movies:1", vec![go("Browse", "b1", vec![])]), go("B", "movies:2", vec![])])], menu: vec![vec![leave]], name: String::new(), under: String::new(), image: None, initial: String::new() });
        b
    }
    #[test]
    fn avatar_mark_is_immediate_through_lift_and_reversal() {
        let t = std::time::Instant::now();
        let at = |ms| t + std::time::Duration::from_millis(ms);
        let mut b = bar();
        b.motion.update(3, Some(2), 1, t);
        b.motion.update(3, Some(3), 1, at(200));
        let lift = b.motion.tab(3, at(200)).0;
        assert_eq!(lift, 0.);
        assert_eq!(Bar::viewer_outline(true, lift), 1.);
        let half = b.motion.tab(3, at(260)).0;
        assert!(half > 0. && half < 1.);
        b.motion.update(3, Some(2), 1, at(260));
        assert_eq!(Bar::viewer_outline(false, b.motion.tab(3, at(260)).0), half);
        b.motion.update(3, Some(3), 1, at(300));
        assert_eq!(Bar::viewer_outline(true, b.motion.tab(3, at(300)).0), 1.);
        assert_eq!(b.motion.tab(3, at(420)).0, 1.);
    }

    #[test]
    fn avatar_preview_allows_horizontal_motion_and_down_enters_immediately() {
        let mut b = bar();
        let now = std::time::Instant::now();
        let later = now + std::time::Duration::from_millis(120);
        b.point((ITEM, 3));
        assert!(!b.preview(true, now));
        assert!(b.preview(true, later));
        assert!(!b.menu && b.deep.is_empty());
        assert_eq!(b.key(Key::Left), Did::Moved);
        assert!(b.preview(true, later));
        assert_eq!(b.key(Key::Back), Did::Moved);
        assert!(!b.preview(true, later));
        assert_eq!(b.key(Key::Right), Did::Moved);
        assert_eq!(b.key(Key::Down), Did::Moved);
        assert!(b.preview(true, later));
        assert!(b.menu && b.deep == [0]);
        assert_eq!(b.key(Key::Back), Did::Moved);
        assert!(!b.preview(true, later));
    }

    #[test]
    fn flyout_pointer_uses_the_displayed_library_and_renew_retires_its_hits() {
        let mut b = bar();
        b.point((ITEM, 2));
        b.point((LINE, 1));
        b.spots_current = true;
        b.motion.preview.open = Some(2);
        b.flyout_hit = Some(0);
        assert!(b.accepts((PART, 0)));
        assert!(b.point((PART, 0)));
        assert_eq!(b.deep, [0, 0]);
        let mut replacement = bar().data.unwrap();
        replacement.items[2].more[0].more[0].show = Some(("rails".into(), "other".into()));
        b.renew(replacement);
        assert!(!b.accepts((PART, 0)));
        assert!(b.deep.is_empty());
        assert_eq!(b.key(Key::Ok), Did::Open(("rails".into(), "movies".into())));
    }

    #[test]
    fn an_arriving_or_disappearing_screen_cannot_move_ok_to_sign_out() {
        let mut b = bar();
        b.at = b.items().len();
        b.key(Key::Ok);
        let mut data = b.data.take().unwrap();
        let other = go("Other Screens", "devices", vec![]);
        data.menu[0].insert(0, other);
        b.data = bar().data;
        assert!(b.renew(data));
        assert_eq!(b.deep, [1]);
        b.key(Key::Up);
        assert!(!b.renew(bar().data.unwrap()));
        assert!(!b.menu && b.deep.is_empty());
        assert_eq!(b.key(Key::Ok), Did::Moved);
    }
    #[test]
    fn a_library_of_several_opens_its_own_list() {
        let mut b = bar();
        for k in [Key::Right, Key::Down, Key::Right] { assert_eq!(b.key(k), Did::Moved) }
        assert_eq!(b.key(Key::Ok), Did::Open(("rails".into(), "b1".into())));
        assert_eq!(b.belongs(&("rails".into(), "b1".into())), 2);
    }
    #[test]
    fn the_page_is_below_an_item_without_a_list_and_below_a_lists_end() {
        let mut b = bar();
        assert_eq!(b.key(Key::Down), Did::Down);
        for k in [Key::Right, Key::Down, Key::Down] { assert_eq!(b.key(k), Did::Moved) }
        assert_eq!(b.key(Key::Down), Did::Down);
    }
    #[test]
    fn the_pointer_goes_down_a_list_and_into_the_one_beside_it() {
        let mut b = bar();
        for at in [(ITEM, 2), (LINE, 0), (PART, 0)] { assert!(b.point(at)) }
        assert_eq!(b.key(Key::Ok), Did::Open(("rails".into(), "b1".into())));
        assert!(!b.point((ITEM, 2)), "its list is closed and it has the focus");
    }
    #[test]
    fn the_viewers_menu_stays_while_the_pointer_passes() {
        let mut b = bar();
        assert!(!b.beside(None), "no menu yet");
        b.point((ITEM, 3));
        assert_eq!(b.key(Key::Ok), Did::Moved);
        for on in [None, Some((ITEM, 3)), Some((ITEM, 2)), Some((0, 0))] { assert!(b.beside(on), "{on:?}") }
        for on in [WALL, (VIEWER, 0)] { assert!(!b.beside(Some(on)), "{on:?}") }
        assert!(b.viewers(Some((ITEM, 3))) && !b.viewers(Some((ITEM, 2))));
        assert_eq!(b.key(Key::Back), Did::Moved);
        assert!(!b.beside(None));
    }
    #[test]
    fn the_viewers_menu_closes_before_anything_else() {
        let mut b = bar();
        for k in [Key::Right, Key::Right, Key::Ok, Key::Back] { assert_eq!(b.key(k), Did::Moved) }
        assert_eq!(b.key(Key::Back), Did::Nothing);
        b.key(Key::Ok);
        assert_eq!(b.key(Key::Ok), Did::Call(Action::new("signOut")));
    }
}
