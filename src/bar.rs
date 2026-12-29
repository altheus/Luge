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
    /// The item with the focus; one past the last is the viewer.
    at: usize,
    /// The way into what hangs under it: nothing, a line, a line of the list beside it.
    deep: Vec<usize>,
    /// The viewer's menu is open.
    menu: bool,
}
impl Bar {
    pub fn new() -> Bar { Bar { data: None, motion: motion::Motion::new(), at: 1, deep: vec![], menu: false } }
    pub fn renew(&mut self, data: Data) {
        let on = self.data.as_ref().and_then(|d| d.items.get(self.at)).map(|i| i.label.clone());
        let last = self.data.as_ref().is_some_and(|d| self.at >= d.items.len());
        self.at = if last { data.items.len() } else { on.and_then(|l| data.items.iter().position(|i| i.label == l)).unwrap_or(1) };
        // A server can add or remove a screen while the viewer menu is
        // open. Never move a pending OK to a different action, e.g. Sign Out.
        if self.menu {
            let selected = self.deep.first().and_then(|n| self.lines(0).get(*n).map(|go| go.label.clone()));
            match selected.and_then(|label| data.menu.iter().flatten().position(|g| g.label == label)) {
                Some(index) => self.deep = vec![index],
                None => self.leave(),
            }
        }
        self.data = Some(data);
        // The list may have changed under the focus.
        while !self.deep.is_empty() && self.deep.last().is_some_and(|n| *n >= self.lines(self.deep.len() - 1).len()) { self.deep.pop(); }
    }
    fn items(&self) -> &[Go] { self.data.as_ref().map_or(&[], |d| &d.items) }
    /// What the list at this depth holds.
    fn lines(&self, depth: usize) -> Vec<&Go> {
        if self.menu { return self.data.iter().flat_map(|d| d.menu.iter().flatten()).collect() }
        let Some(item) = self.items().get(self.at) else { return vec![] };
        if depth == 0 { item.more.iter().collect() } else { self.deep.first().and_then(|n| item.more.get(*n)).map_or(vec![], |l| l.more.iter().collect()) }
    }
    /// The focus comes up from the page: to the section it belongs to.
    pub fn enter(&mut self, open: &Open) { (self.at, self.deep, self.menu) = (self.belongs(open), vec![], false) }
    /// Home, whether Back came from its page or from another item.
    pub fn home(&mut self) { (self.at, self.deep, self.menu) = (1, vec![], false) }
    pub fn at_home(&self) -> bool { self.at == 1 && self.deep.is_empty() && !self.menu }
    /// Only the viewer menu and a focused section with lines extend over the page.
    pub fn covers_page(&self, focused: bool) -> bool {
        self.menu || focused && self.items().get(self.at).is_some_and(|item| !item.more.is_empty())
    }
    pub fn leave(&mut self) { self.deep.clear(); self.menu = false }

    fn belongs(&self, open: &Open) -> usize {
        fn holds(go: &Go, open: &Open) -> bool { go.show.as_ref() == Some(open) || go.more.iter().any(|m| holds(m, open)) }
        self.items().iter().position(|i| holds(i, open)).unwrap_or(usize::MAX)
    }
    /// The viewer's menu, which a press opened, is open and the pointer is beside it: only another press closes it.
    pub fn beside(&self, on: Option<Spot>) -> bool { self.menu && on.is_none_or(|s| s.0 != VIEWER && s != WALL) }
    /// The viewer's own picture is there.
    pub fn viewers(&self, on: Option<Spot>) -> bool { on == Some((ITEM, self.items().len())) }
    pub fn point(&mut self, (part, n): Spot) -> bool {
        let was = (self.at, self.deep.clone(), self.menu);
        match part {
            ITEM => (self.at, self.deep, self.menu) = (n, vec![], false),
            LINE | VIEWER => self.deep = vec![n],
            PART if !self.deep.is_empty() => { self.deep.truncate(1); self.deep.push(n) }
            _ => {}
        }
        was != (self.at, self.deep.clone(), self.menu)
    }
    /// `Did::Nothing` for Back means that nothing here was open.
    pub fn key(&mut self, key: Key) -> Did {
        let items = self.items().len();
        if items == 0 { return Did::Nothing }
        self.at = self.at.min(items);
        let depth = self.deep.len();
        let lines = if depth > 0 { self.lines(depth - 1).len() } else { 0 };
        match (key, depth) {
            (Key::Back, _) if self.menu => { self.menu = false; self.deep.clear() }
            (Key::Back, 1..) => { self.deep.pop(); }
            (Key::Left, 0) if self.at > 0 => self.at -= 1,
            (Key::Right, 0) if self.at < items => self.at += 1,
            (Key::Down, 0) => {
                if self.lines(0).is_empty() { return Did::Down }
                self.deep.push(0)
            }
            (Key::Ok, 0) if self.at == items => { self.menu = true; self.deep = vec![0] }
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
            (Key::Up, 1) => { self.menu = false; self.deep.clear() }
            (Key::Right, 1) if !self.menu && !self.lines(1).is_empty() => self.deep.push(0),
            (Key::Left, 2) => { self.deep.pop(); }
            _ => return Did::Nothing,
        }
        Did::Moved
    }

    pub fn draw(&mut self, ui: &mut Ui, open: &Open, focus: bool) {
        // The 616 × 210 signature fits the tab height exactly. Its visible left edge lands at 88.
        ui.icon(Icon::Wordmark, 86.0, 58.0, 176, 60, white(1.0));
        let (mut x, here) = (547.0, self.belongs(open));
        let count = self.items().len();
        let target = focus.then_some(self.at.min(count));
        self.motion.update(count, target, here, ui.now);
        let mut under = None;
        for (n, item) in self.items().iter().enumerate() {
            let w = if item.label.is_empty() { 60.0 } else { (wide(&item.label, face(27, 500)) / 2.0).ceil() * 2.0 + 58.0 };
            spot(x, 58.0, w, 60.0, (ITEM, n));
            let (on, active) = (focus && self.at == n && !self.menu, here == n);
            let (lit, selected) = self.motion.tab(n, ui.now);
            if on { under = Some(x + w / 2.0) }
            if selected > 0.0 && lit < 1.0 {
                let a = selected * (1.0 - lit);
                outline(x, 58.0, w, 60.0, 30.0, 1.0, white(0.19 * a), white(0.08 * a));
            }
            if lit > 0.0 || on {
                gfx::draw_shadow(x, 58.0, w, 60.0, 30.0, 24.0, 0.0, 30.0, white(0.28 * lit).as_ptr());
                // Mark the new owner immediately, even at frame zero.
                if lit == 1.0 {
                    fill(x - 2.0, 56.0, w + 4.0, 64.0, 32.0, white(0.88));
                } else {
                    outline(x - 2.0, 56.0, w + 4.0, 64.0, 32.0, 2.0, white(if on { 0.88 } else { 0.88 * lit }), white(0.0));
                }
                fill(x, 58.0, w, 60.0, 30.0, faint(TEXT, lit));
            }
            let ink = if lit >= 0.5 { DARK } else { white(if selected == 1.0 { 0.9 } else { 0.62 + 0.28 * selected }) };
            if item.label.is_empty() { ui.icon(Icon::Search, x + 15.0, 73.0, 30, 30, ink) } else { put(&item.label, x + 29.0, 72.0, face(27, if on || active { 600 } else { 500 }), ink); }
            x += w + 8.0;
        }
        let time = time();
        put(&time, 1754.0 - wide(&time, clock(27, 500)), 72.0, clock(27, 500), white(0.62));
        let Some(data) = &self.data else { return };
        spot(1776.0, 60.0, 56.0, 56.0, (ITEM, data.items.len()));
        let viewer = self.motion.tab(count, ui.now).0;
        if viewer > 0.0 {
            gfx::draw_shadow(1776.0, 60.0, 56.0, 56.0, 28.0, 24.0, 0.0, 28.0, white(0.28 * viewer).as_ptr());
            outline(1772.0, 56.0, 64.0, 64.0, 32.0, 4.0, white(0.94 * viewer), white(0.0));
        }
        person(ui, data, 1776.0, 60.0, 56, 28.0, 15.0, 1.0);
        let item = under.and_then(|_| data.items.get(self.at)).filter(|i| !i.more.is_empty());
        let child = item.and_then(|i| self.deep.first().copied().filter(|&n| i.more.get(n).is_some_and(|l| !l.more.is_empty())));
        let offset = self.motion.anchor(ui, child, self.deep.len() > 1);
        if child.is_none() { self.motion.flyout.hide(true, ui.now) }
        if self.menu {
            Self::viewer(ui, data, &self.deep, &mut self.motion.panel)
        } else if let (Some(mid), Some(item)) = (under, item) {
            Self::lists(ui, mid, item, &self.deep, offset, &mut self.motion)
        } else {
            self.motion.panel.hide(false, ui.now)
        }
    }

    /// What hangs under a section: its list, and beside it the parts of one library of several.
    fn lists(ui: &mut Ui, mid: f32, item: &Go, deep: &[usize], offset: f32, motion: &mut motion::Motion) {
        // As wide as its longest line wants.
        let room = |lines: &[Go]| -> f32 { lines.iter().map(|l| wide(&l.label, face(22, 600)).ceil() + if l.more.is_empty() { 66.0 } else { 94.0 }).fold(LIST, f32::max).min(460.0) };
        let mut x = (mid - room(&item.more) / 2.0).round();
        let mut y = 124.0;
        for depth in 0..2 {
            let lines = if depth == 0 { &item.more } else {
                let Some(row) = deep.first().and_then(|&n| item.more.get(n)) else { return };
                &row.more
            };
            if lines.is_empty() { return }
            let w = room(&lines);
            let h = lines.len() as f32 * 45.0 + 13.0;
            let surface = if depth == 0 { &mut motion.panel } else { &mut motion.flyout };
            let a = surface.show([x, y, w, h], false, depth == 1, ui.now);
            spot(x, y, w, h, WALL);
            for (n, line) in lines.iter().enumerate() {
                let (top, on) = (y + 8.0 + n as f32 * 45.0, deep.get(depth) == Some(&n));
                spot(x, top, w, 45.0, (if depth == 0 { LINE } else { PART }, n));
                // The line that led to the list beside it stays marked.
                let led = on && deep.len() > depth + 1;
                if on { fill(x + 8.0, top, w - 16.0, 42.0, 8.0, if led { white(0.12 * a) } else { faint(TEXT, a) }) }
                let ink = if on && !led { faint(DARK, a) } else { white(0.9 * a) };
                if let Some(i) = Icon::named(&line.icon) { ui.icon(i, x + 17.0, top + 12.0, 18, 18, ink) }
                put(&cut(&line.label, w - if line.more.is_empty() { 60.0 } else { 88.0 }, face(22, 600)), x + 44.0, top + 8.0, face(22, 600), ink);
                if !line.more.is_empty() { ui.icon(Icon::Chevron, x + w - 35.0, top + 12.0, 18, 18, faint(ink, 0.6 * a)) }
            }
            x += w + 8.0;
            y += offset;
        }
    }

    fn viewer(ui: &mut Ui, data: &Data, deep: &[usize], surface: &mut motion::Surface) {
        let (x, y, w) = MENU;
        let h = 87.0 + data.menu.iter().map(|g| g.len() as f32 * 42.0 + 16.0).sum::<f32>();
        let a = surface.show([x, y, w, h], true, false, ui.now);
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
                spot(x, top, w, 42.0, (VIEWER, n));
                let out = line.call.as_deref() == Some("signOut");
                if on { fill(x + 11.0, top, 358.0, 42.0, 12.0, faint(if out { rgb(255, 225, 231) } else { TEXT }, a)) }
                let ink = if on { faint(DARK, a) } else if out { [1.0, 188.0 / 255.0, 193.0 / 255.0, 0.96 * a] } else { white(0.9 * a) };
                if let Some(i) = Icon::named(&line.icon) { ui.icon(i, x + 23.0, top + 11.0, 20, 20, ink) }
                put(&line.label, x + 53.0, top + 8.0, face(22, 700), ink);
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
    fn go(label: &str, id: &str, more: Vec<Go>) -> Go { Go { label: label.into(), icon: String::new(), show: Some(("rails".into(), id.into())), call: None, more } }
    fn bar() -> Bar {
        let mut b = Bar::new();
        let leave = Go { call: Some("signOut".into()), show: None, ..go("Sign Out", "", vec![]) };
        b.renew(Data { items: vec![go("", "search", vec![]), go("Home", "home", vec![]), go("Movies", "movies", vec![go("A", "movies:1", vec![go("Browse", "b1", vec![])]), go("B", "movies:2", vec![])])], menu: vec![vec![leave]], name: String::new(), under: String::new(), image: None, initial: String::new() });
        b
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
        b.renew(data);
        assert_eq!(b.deep, [1]);
        b.key(Key::Up);
        b.renew(bar().data.unwrap());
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
