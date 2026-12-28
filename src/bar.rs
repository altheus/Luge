//! The bar at the top: search, the sections with what lies under them, the clock and the viewer's own menu.
//! Places are the web app's (`web/bar-focus.json`, `web/menu*.json`).
use crate::action::Action;
use crate::draw::*;
use crate::pages::Did;
use crate::view::{Bar as Data, Go, Open};
use crate::Key;
use plx_gfx::gfx;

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
    /// The item with the focus; one past the last is the viewer.
    at: usize,
    /// The way into what hangs under it: nothing, a line, a line of the list beside it.
    deep: Vec<usize>,
    /// The viewer's menu is open.
    menu: bool,
}
impl Bar {
    pub fn new() -> Bar { Bar { data: None, at: 1, deep: vec![], menu: false } }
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

    pub fn draw(&self, ui: &mut Ui, open: &Open, focus: bool) {
        ui.icon(Icon::Mark, 85.0, 65.0, 48, 48, white(1.0));
        put(crate::APP, 143.0, 69.0, face(32, 700), TEXT);
        let (mut x, here) = (547.0, self.belongs(open));
        let mut under = None;
        for (n, item) in self.items().iter().enumerate() {
            let w = if item.label.is_empty() { 60.0 } else { (wide(&item.label, face(27, 500)) / 2.0).ceil() * 2.0 + 58.0 };
            spot(x, 58.0, w, 60.0, (ITEM, n));
            let (on, active) = (focus && self.at == n && !self.menu, here == n);
            if on {
                gfx::draw_shadow(x, 58.0, w, 60.0, 30.0, 24.0, 0.0, 30.0, white(0.28).as_ptr());
                fill(x - 2.0, 56.0, w + 4.0, 64.0, 32.0, white(0.88));
                fill(x, 58.0, w, 60.0, 30.0, TEXT);
                under = Some(x + w / 2.0);
            } else if active { outline(x, 58.0, w, 60.0, 30.0, 1.0, white(0.19), white(0.08)) }
            let ink = if on { DARK } else { white(if active { 0.9 } else { 0.62 }) };
            if item.label.is_empty() { ui.icon(Icon::Search, x + 15.0, 73.0, 30, 30, ink) } else { put(&item.label, x + 29.0, 72.0, face(27, if on || active { 600 } else { 500 }), ink); }
            x += w + 8.0;
        }
        let time = time();
        put(&time, 1754.0 - wide(&time, clock(27, 500)), 72.0, clock(27, 500), white(0.62));
        let Some(data) = &self.data else { return };
        spot(1776.0, 60.0, 56.0, 56.0, (ITEM, data.items.len()));
        if focus && self.at >= data.items.len() { ring(1776.0, 60.0, 56.0, 56.0, 28.0) }
        person(ui, data, 1776.0, 60.0, 56, 28.0, 15.0);
        if self.menu { self.viewer(ui, data) } else if let Some(mid) = under { self.lists(ui, mid) }
    }

    /// What hangs under a section: its list, and beside it the parts of one library of several.
    fn lists(&self, ui: &mut Ui, mid: f32) {
        // As wide as its longest line wants.
        let room = |lines: &[&Go]| -> f32 { lines.iter().map(|l| wide(&l.label, face(22, 600)).ceil() + if l.more.is_empty() { 66.0 } else { 94.0 }).fold(LIST, f32::max).min(460.0) };
        let mut x = (mid - room(&self.lines(0)) / 2.0).round();
        let mut y = 124.0;
        for depth in 0..2 {
            let lines = self.lines(depth);
            if lines.is_empty() || depth == 1 && self.deep.is_empty() { return }
            let w = room(&lines);
            let h = lines.len() as f32 * 45.0 + 13.0;
            for (up, blur, dark) in [(8.0, 18.0, 0.36), (24.0, 44.0, 0.46)] { gfx::draw_shadow(x, y + up, w, h, 11.0, blur, 0.0, -1.0, [0.0, 0.0, 0.0, dark].as_ptr()) }
            spot(x, y, w, h, WALL);
            slope(x, y, w, h, 11.0, rgb(29, 31, 36), rgb(23, 24, 27), 0.12);
            for (n, line) in lines.iter().enumerate() {
                let (top, on) = (y + 8.0 + n as f32 * 45.0, self.deep.get(depth) == Some(&n));
                spot(x, top, w, 45.0, (if depth == 0 { LINE } else { PART }, n));
                // The line that led to the list beside it stays marked.
                let led = on && self.deep.len() > depth + 1;
                if on { fill(x + 8.0, top, w - 16.0, 42.0, 8.0, if led { white(0.12) } else { TEXT }) }
                let ink = if on && !led { DARK } else { white(0.9) };
                if let Some(i) = Icon::named(&line.icon) { ui.icon(i, x + 17.0, top + 12.0, 18, 18, ink) }
                put(&cut(&line.label, w - if line.more.is_empty() { 60.0 } else { 88.0 }, face(22, 600)), x + 44.0, top + 8.0, face(22, 600), ink);
                if !line.more.is_empty() { ui.icon(Icon::Chevron, x + w - 35.0, top + 12.0, 18, 18, faint(ink, 0.6)) }
            }
            x += w + 8.0;
            y += self.deep.first().map_or(0.0, |n| *n as f32 * 45.0);
        }
    }

    fn viewer(&self, ui: &mut Ui, data: &Data) {
        let (x, y, w) = MENU;
        let h = 87.0 + data.menu.iter().map(|g| g.len() as f32 * 42.0 + 16.0).sum::<f32>();
        gfx::draw_shadow(x, y + 26.0, w, h, 18.0, 54.0, 0.0, -1.0, [0.0, 0.0, 0.0, 0.55].as_ptr());
        spot(x, y, w, h, WALL);
        outline(x, y, w, h, 18.0, 1.0, white(0.12), [13.0 / 255.0, 17.0 / 255.0, 24.0 / 255.0, 0.98]);
        person(ui, data, x + 21.0, y + 21.0, 42, 12.0, 8.0);
        put(&cut(&data.name, 284.0, face(22, 900)), x + 75.0, y + 15.0, face(22, 900), white(0.96));
        // Letters with room between them are cut by hand.
        let mut under = data.under.clone();
        while spaced_wide(&under, face(22, 900), 1.0) > 284.0 { under = under.trim_end_matches('…').chars().rev().skip(1).collect::<Vec<_>>().into_iter().rev().collect::<String>() + "…" }
        spaced(&under, x + 75.0, y + 43.0, face(22, 900), white(0.58), 1.0);
        let (mut top, mut n) = (y + 87.0, 0);
        for group in &data.menu {
            fill(x + 15.0, top, w - 30.0, 1.0, 0.0, white(0.09));
            top += 9.0;
            for line in group {
                let on = self.deep.first() == Some(&n);
                spot(x, top, w, 42.0, (VIEWER, n));
                let out = line.call.as_deref() == Some("signOut");
                if on { fill(x + 11.0, top, 358.0, 42.0, 12.0, if out { rgb(255, 225, 231) } else { TEXT }) }
                let ink = if on { DARK } else if out { [1.0, 188.0 / 255.0, 193.0 / 255.0, 0.96] } else { white(0.9) };
                if let Some(i) = Icon::named(&line.icon) { ui.icon(i, x + 23.0, top + 11.0, 20, 20, ink) }
                put(&line.label, x + 53.0, top + 8.0, face(22, 700), ink);
                top += 42.0;
                n += 1;
            }
            top += 7.0;
        }
    }
}

fn person(ui: &mut Ui, data: &Data, x: f32, y: f32, size: u32, r: f32, down: f32) {
    let (url, s) = (data.image.as_deref().unwrap_or(""), size as f32);
    let got = ui.art.get(url, size, size, crate::pictures::Fit::Cover, ui.now);
    if got.is_none_or(|p| p.shown < 1.0) { fill(x, y, s, s, r, rgb(27, 28, 30)); if url.is_empty() || ui.art.failed(url, size, size, crate::pictures::Fit::Cover) { centred(&data.initial, x + s / 2.0, y + down, face(22, 700), TEXT) } }
    if let Some(p) = got { picture(p, x, y, s, s, r, p.shown) }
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
