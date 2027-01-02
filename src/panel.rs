//! A panel presents sorting, filters, title actions or a question over a page.
use crate::action::Action;
use crate::draw::*;
use crate::pages::Did;
use crate::view::{Line, List};
use crate::Key;
use plx_gfx::gfx;
use std::time::Instant;

const X: f32 = 720.0;
const W: f32 = 480.0;
const MOST: f32 = 560.0;
const INK: Ink = rgb(17, 18, 20);

// Keep the old value allowance when the name needs all of its column.
// A shorter name leaves room for the rest of the track or subtitle choice.
fn value_width(available: f32, label: f32) -> f32 {
    let columns = (available - 12.0).max(0.0);
    (columns - label.ceil()).max(200.0).min(columns)
}

// Keep the full item name available on a held OK before an action
// such as removing an episode. Only the action menu gets extra lines.
fn action_title(name: &str, fit: impl Fn(&str) -> String) -> Vec<String> {
    let mut rest = name.trim();
    let mut lines = Vec::new();
    for line in 0..3 {
        let clipped = fit(rest);
        if clipped == rest || line == 2 {
            lines.push(clipped);
            break
        }
        let prefix = clipped.strip_suffix('…').unwrap_or(&clipped);
        if prefix.is_empty() { lines.push(clipped); break }
        let end = if rest[prefix.len()..].starts_with(char::is_whitespace) { prefix.len() }
            else { prefix.rfind(char::is_whitespace).filter(|n| *n > 0).unwrap_or(prefix.len()) };
        lines.push(rest[..end].trim_end().to_owned());
        rest = rest[end..].trim_start();
    }
    lines
}

pub struct Panel { data: List, title: Vec<String>, action_entry: Option<u64>, on: usize, slide: Move, /** The pointer chose the line: nothing moves under it. */ pointed: bool, input: Option<crate::start::Page> }
fn under(line: &Line) -> Vec<String> {
    if line.under.is_empty() { return vec![] }
    let room = if line.tick > 0 { 384.0 } else { 420.0 };
    wrap(&line.under, room, face(22, 400), 2)
}
fn extra_height(px: i32, weight: i32) -> f32 {
    (plx_gfx::text::fit::px(face(px, weight)) - px).max(0) as f32
}
fn row_extra() -> f32 { extra_height(22, 400) }
fn title_step() -> f32 { 30.0 + extra_height(24, 600) }
fn tall(line: &Line) -> f32 {
    if line.heading { 50.0 + extra_height(22, 600) }
    else { 48.0 + row_extra() + under(line).len() as f32 * (26.0 + row_extra()) }
}
impl Panel {
    pub fn new(data: List) -> Panel {
        let on = if data.at >= 0 { data.at as usize } else { 0 };
        let action_entry = data.action_menu.then_some(data.revision);
        let fit = |s: &str| cut(s, 426.0, face(24, 600));
        let title = if data.action_menu { action_title(&data.title, fit) } else { Vec::new() };
        let input = data.input.as_ref().map(|step| crate::start::Page::new(step.clone()));
        let mut p = Panel { action_entry, title, on: 0, slide: Move::at(0.0), pointed: false, data, input };
        p.on = p.from(on.min(p.data.lines.len().saturating_sub(1)), 1).or(p.from(0, 1)).unwrap_or(0);
        p.slide = Move::at(p.wanted());
        p
    }
    /// The same list with news, or another in its place.
    pub fn renew(&mut self, data: List, now: Instant) {
        let same = !data.reset && self.data.action_menu == data.action_menu && self.data.title == data.title && self.data.eyebrow == data.eyebrow;
        let (on, slide, pointed) = (self.on, self.slide, self.pointed);
        let keep = same && (data.at < 0 || data.at == self.data.at);
        let entry = self.action_entry;
        *self = Panel::new(data);
        // Membership arrives as a new revision of the same visible menu.
        if same && entry.is_some() && self.action_entry.is_some() { self.action_entry = entry }
        if keep { self.on = self.from(on.min(self.data.lines.len().saturating_sub(1)), 1).unwrap_or(self.on); self.slide = slide; self.pointed = pointed; if !pointed { self.slide.go(self.wanted(), 110, now) } }
    }
    /// The next line from `n` on that can have the focus.
    fn from(&self, n: usize, step: i32) -> Option<usize> {
        let mut n = n as i32;
        while let Some(line) = usize::try_from(n).ok().and_then(|n| self.data.lines.get(n)) { if !line.heading { return Some(n as usize) } n += step }
        None
    }
    fn words(&self) -> Vec<String> { if self.data.text.is_empty() { vec![] } else { wrap(&self.data.text, 426.0, face(22, 400), 4) } }
    fn title_extra(&self) -> f32 { self.title.len().saturating_sub(1) as f32 * title_step() }
    /// From the box's top to its first line.
    fn head(&self) -> f32 {
        let eyebrow = if self.data.eyebrow.is_empty() { 0.0 } else { 26.0 + extra_height(22, 600) };
        58.0 + eyebrow + extra_height(24, 600) + self.title_extra()
            + self.words().len() as f32 * (28.0 + row_extra())
            + if self.data.text.is_empty() { 0.0 } else { 8.0 }
    }
    fn all(&self) -> f32 { self.data.lines.iter().map(tall).sum() }
    fn high(&self) -> f32 { (self.head() + 9.0 + self.all() + 10.0).min(MOST) }
    fn wanted(&self) -> f32 {
        let room = self.high() - self.head() - 19.0;
        let top: f32 = self.data.lines[..self.on.min(self.data.lines.len())].iter().map(tall).sum();
        let centre = self.data.lines.get(self.on).map_or(24.0, |line| tall(line) / 2.0);
        (top + centre - room / 2.0).clamp(0.0, (self.all() - room).max(0.0)).round()
    }
    pub fn point(&mut self, n: usize) -> bool {
        if let Some(input) = &mut self.input { return input.point(n) }
        self.pointed = true;
        std::mem::replace(&mut self.on, n.min(self.data.lines.len().saturating_sub(1))) != self.on
    }
    pub fn key(&mut self, key: Key, now: Instant) -> Did {
        if let Some(input) = &mut self.input {
            return match input.key(key) {
                crate::start::Did::Moved => Did::Moved,
                crate::start::Did::Call("typed", Some(value)) => Did::Call(Action::two("panelText", self.data.revision, value)),
                crate::start::Did::Call("typeBack", _) => Did::Call(Action::one("panelBack", self.data.revision)),
                _ => Did::Nothing,
            }
        }
        self.pointed &= key == Key::Ok;
        let to = match key {
            Key::Ok => return Did::Call(Action::two("choose", self.data.revision, self.on)),
            Key::Back | Key::Left => return Did::Call(Action::one("panelBack", self.data.revision)),
            Key::Right if self.data.lines.get(self.on).is_some_and(|l| l.more) => return Did::Call(Action::two("choose", self.data.revision, self.on)),
            Key::Up if self.on > 0 => self.from(self.on - 1, -1),
            Key::Down => self.from(self.on + 1, 1),
            _ => None,
        };
        let Some(to) = to else { return Did::Nothing };
        self.on = to;
        self.slide.go(self.wanted(), 110, now);
        Did::Moved
    }
    pub fn moving(&self, now: Instant) -> bool { self.slide.moving(now) }

    fn contents(&self, ui: &mut Ui, y: f32, h: f32, alpha: f32) {
        let dim = |v| white(v * alpha);
        let d = &self.data;
        spot(X, y, W, h, WALL);
        let mut top = y + 20.0;
        if !d.eyebrow.is_empty() { spaced(&d.eyebrow, X + 27.0, y + 17.0, face(22, 600), dim(0.6), 3.0); top = y + 46.0 + extra_height(22, 600) }
        if !d.action_menu {
            put(&cut(&d.title, 426.0, face(24, 600)), X + 27.0, top, face(24, 600), dim(1.0));
        }
        for (n, line) in self.title.iter().enumerate() {
            put(line, X + 27.0, top + n as f32 * title_step(), face(24, 600), dim(1.0));
        }
        top += self.title_extra() + extra_height(24, 600);
        for (n, line) in self.words().iter().enumerate() { put(line, X + 27.0, top + 36.0 + n as f32 * (28.0 + row_extra()), face(22, 400), dim(0.7)); }
        let from = y + self.head();
        fill(X + 17.0, from, 446.0, 1.0, 0.0, dim(0.12));
        let (first, last) = (from + 5.0, y + h - 6.0);
        expect_cue();
        clip(X, first, W, last - first);
        let mut top = from + 9.0 - self.slide.px(ui.now);
        for (n, line) in d.lines.iter().enumerate() {
            let next = top + tall(line);
            if n == self.on && !line.heading && alpha > 0.0 { cue(X, top, W, tall(line), first, last) }
            if next > first && top < last { if !line.heading { spot(X, top, W, tall(line), (0, n)) } self.line(ui, line, n == self.on, top, alpha) }
            top = next;
        }
        unclip();
    }
    fn line(&self, ui: &mut Ui, line: &Line, on: bool, y: f32, alpha: f32) {
        let dim = |v| white(v * alpha);
        if line.heading { return spaced(&line.label, X + 30.0, y + 18.0, face(22, 600), dim(0.6), 3.0) }
        let h = tall(line);
        if on { fill(X + 15.0, y - 2.0, 450.0, h + 4.0, 10.0, dim(0.3)); fill(X + 17.0, y, 446.0, h, 8.0, faint(TEXT, alpha)) }
        let ink = if on { faint(INK, alpha) } else if line.danger { faint(rgb(255, 188, 193), alpha) } else { dim(0.92) };
        let mut x = X + 30.0;
        let middle = y + (row_extra() / 2.0).round();
        if line.tick > 0 {
            if line.tick == 4 {
                ui.icon(Icon::Check, x, middle + 13.0, 22, 22, ink);
            } else if line.tick <= 2 {
                let r = if line.round { 11.0 } else { 5.0 };
                outline(x, middle + 13.0, 22.0, 22.0, r, 2.0, faint(ink, alpha * if line.tick == 2 { 1.0 } else { 0.4 }), faint(ink, 0.0));
                if line.tick == 2 {
                    if line.round { fill(x + 6.0, middle + 19.0, 10.0, 10.0, 5.0, ink) }
                    else { ui.icon(Icon::Check, x + 2.0, middle + 15.0, 18, 18, ink) }
                }
            }
            x += 36.0;
        }
        let mut end = X + 450.0;
        if line.more { end = X + 427.0; ui.icon(Icon::Chevron, X + 434.0, middle + 15.0, 18, 18, faint(ink, alpha * 0.55)) }
        if !line.value.is_empty() {
            let room = value_width(end - x, wide(&line.label, face(22, 400)));
            let value = cut(&line.value, room, face(22, 400));
            end -= wide(&value, face(22, 400)).round();
            put(&value, end, y + 9.0, face(22, 400), faint(ink, alpha * 0.68));
            end -= 12.0;
        }
        put(&cut(&line.label, end - x, face(22, 400)), x, y + 9.0, face(22, 400), ink);
        for (n, words) in under(line).iter().enumerate() { put(words, x, y + 37.0 + row_extra() + n as f32 * (26.0 + row_extra()), face(22, 400), faint(ink, alpha * 0.65)); }
    }
}


// Keep only the shell dimensions on dismissal. Only the live Panel owns
// actions, hits and text, even when a new one interrupts the fade.
pub struct Overlay {
    menu: Move,
    scrim: Move,
    height: f32,
    action_entry: Option<u64>,
}
impl Overlay {
    pub(crate) fn moving(&self, now: Instant) -> bool { self.menu.moving(now) || self.scrim.moving(now) }

    pub fn new() -> Self {
        Self { menu: Move::at(0.0), scrim: Move::at(0.0), height: 0.0, action_entry: None }
    }

    pub(crate) fn show_root(&mut self, panel: &mut Panel) {
        if panel.action_entry.is_some() || panel.input.is_some() { return }
        panel.slide = Move::at(panel.wanted());
        self.action_entry = None;
        self.menu = Move::at(1.0);
        self.scrim = Move::at(1.0);
    }

    fn sample(&mut self, height: Option<f32>, now: Instant) -> (f32, f32) {
        if let Some(h) = height { self.height = h }
        let target = if height.is_some() { 1.0 } else { 0.0 };
        self.menu.go(target, 180, now);
        self.scrim.go(target, 150, now);
        (self.menu.decorative(now), self.scrim.decorative(now))
    }

    fn presentation(&mut self, height: Option<f32>, entry: Option<u64>, now: Instant) -> (f32, f32) {
        // Action popovers have no backdrop or animated dismissal. Keep
        // the independent dimmer and exit for Luge dialogs and pickers.
        if self.action_entry != entry {
            *self = Self::new();
            self.action_entry = entry;
        }
        if entry.is_some() {
            self.height = height.unwrap_or_default();
            self.menu.go(1.0, 180, now);
            return (self.menu.decorative(now), 0.0);
        }
        self.sample(height, now)
    }

    pub fn draw(&mut self, ui: &mut Ui, mut panel: Option<&mut Panel>) {
        if let Some(input) = panel.as_mut().and_then(|p| p.input.as_mut()) {
            no_spots();
            input.draw(ui);
            return
        }
        let entry = panel.as_ref().and_then(|p| p.action_entry);
        let (alpha, shade) = self.presentation(panel.as_ref().map(|p| p.high().round()), entry, ui.now);
        if shade > 0.0 { fill(0.0, 0.0, 1920.0, 1080.0, 0.0, [0.0, 0.0, 0.0, 0.55 * shade]) }
        if panel.is_none() && alpha == 0.0 { return }
        let h = self.height;
        let y = ((1080.0 - h) / 2.0).floor();
        // Scale only the surface. Type and hit regions stay on their grid.
        let a = 0.02 + 0.98 * alpha;
        let dx = (W * 0.02 * (1.0 - alpha)).round();
        let dy = (h * 0.02 * (1.0 - alpha)).round();
        let (w, high) = (W - dx * 2.0, h - dy * 2.0);
        // The native popover grows from its top leading edge. Keep
        // the final text grid and pointer bounds fixed during the lift.
        let (left, top) = if entry.is_some() { (X, y) } else { (X + dx, y + dy) };
        gfx::draw_shadow(left, top + 20.0, w, high, 14.0, 70.0, 0.0, -1.0, [0.0, 0.0, 0.0, 0.55 * a].as_ptr());
        slope(left, top, w, high, 14.0, faint(rgb(36, 38, 43), a), faint(rgb(23, 25, 29), a), 0.1 * a);
        if let Some(p) = panel {
            no_spots();
            p.contents(ui, y, h, a);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn short_option_names_leave_their_unused_width_for_the_value() {
        assert_eq!(value_width(384.0, 76.2), 295.0);
        assert_eq!(value_width(384.0, 255.0), 200.0);
        assert_eq!(value_width(361.0, 64.0), 285.0);
        assert_eq!(value_width(190.0, 125.0), 178.0);
        assert_eq!(value_width(8.0, 12.0), 0.0);
    }

    #[test]
    fn action_titles_wrap_at_words_or_unicode_boundaries_with_a_bounded_last_line() {
        let fit = |s: &str| if s.chars().count() <= 7 { s.to_owned() }
            else { format!("{}…", s.chars().take(6).collect::<String>()) };
        assert_eq!(action_title("Pilot", fit), ["Pilot"]);
        assert_eq!(action_title("An End Before", fit), ["An End", "Before"]);
        assert_eq!(action_title("Warm Summer Light", fit), ["Warm", "Summer", "Light"]);
        assert_eq!(action_title("冬の海に沈む太陽", fit), ["冬の海に沈む", "太陽"]);
        assert_eq!(action_title("12345678901234567890", fit), ["123456", "789012", "345678…"]);
        assert_eq!(action_title("Spring…", fit), ["Spring…"]);
    }
    #[test]
    fn menu_and_scrim_request_frames_without_owning_focus_latency() {
        for entry in [None, Some(1)] {
            let mut overlay = Overlay::new();
            let start = Instant::now();
            let mut draw = |ms| crate::draw::motion_while(|| {
                overlay.presentation(Some(250.0), entry, start + std::time::Duration::from_millis(ms));
            });
            assert_eq!(draw(0), (true, false));
            assert_eq!(draw(140), (true, false));
            assert_eq!(draw(180), (false, false));
        }
    }

    #[test]
    fn only_action_menus_skip_the_scrim_and_exit() {
        let mut overlay = Overlay::new();
        let start = Instant::now();
        let ms = |n| start + std::time::Duration::from_millis(n);
        let mut panel = Panel::new(List { action_menu: true, ..list(0) });
        let h = Some(250.0);
        assert_eq!(overlay.presentation(h, panel.action_entry, start), (0.0, 0.0));
        panel.renew(List { action_menu: true, revision: 2, ..list(0) }, ms(60));
        let (mid, shade) = overlay.presentation(h, panel.action_entry, ms(60));
        assert!(mid > 0.0 && mid < 1.0);
        assert_eq!(shade, 0.0);
        assert_eq!(overlay.presentation(h, panel.action_entry, ms(180)), (1.0, 0.0));
        assert_eq!(overlay.presentation(None, None, ms(181)), (0.0, 0.0));
        assert!(!overlay.menu.moving(ms(181)) && !overlay.scrim.moving(ms(181)));
        overlay.presentation(h, None, ms(182));
        assert_eq!(overlay.presentation(h, None, ms(362)), (1.0, 1.0));
    }

    #[test]
    fn overlay_reverses_without_restarting_or_retaining_a_list() {
        let mut overlay = Overlay::new();
        let at = Instant::now();
        let ms = |n| at + std::time::Duration::from_millis(n);
        assert_eq!(overlay.sample(Some(280.0), at), (0.0, 0.0));
        let (a, shade) = overlay.sample(Some(300.0), ms(150));
        assert!(a > 0.0 && a < 1.0);
        assert_eq!(shade, 1.0);
        assert_eq!(overlay.sample(None, ms(150)), (a, shade));
        let closing = overlay.sample(None, ms(200));
        assert!(closing.0 < a && closing.1 < shade);
        assert_eq!(overlay.sample(Some(320.0), ms(200)), closing);
        assert_eq!(overlay.height, 320.0);
        assert_eq!(overlay.sample(Some(320.0), ms(380)), (1.0, 1.0));
        overlay.sample(None, ms(380));
        assert_eq!(overlay.sample(None, ms(560)), (0.0, 0.0));
        assert!(!overlay.menu.moving(ms(560)) && !overlay.scrim.moving(ms(560)));
    }

    fn line(label: &str, heading: bool) -> Line { Line { label: label.into(), heading, value: String::new(), more: false, tick: 0, round: false, danger: false, under: String::new() } }
    fn list(at: i32) -> List { List { input: None, action_menu: false, revision: 1, reset: false, eyebrow: String::new(), title: "t".into(), text: String::new(), at, lines: vec![line("a", false), line("H", true), line("b", false)] } }
    #[test]
    fn right_opens_submenus_and_left_returns_the_full_revision() {
        let now = Instant::now();
        let mut data = list(0);
        data.revision = u64::MAX;
        data.lines[0].more = true;
        let mut p = Panel::new(data);
        assert_eq!(p.key(Key::Right, now), Did::Call(Action::two("choose", u64::MAX, 0)));
        assert_eq!(p.key(Key::Left, now), Did::Call(Action::one("panelBack", u64::MAX)));
    }

    #[test]
    fn new_questions_start_on_the_safe_choice_and_send_their_own_number() {
        let now = Instant::now();
        let mut p = Panel::new(list(2));
        assert_eq!(p.key(Key::Up, now), Did::Moved);
        assert_eq!(p.key(Key::Ok, now), Did::Call(Action::two("choose", 1, 0)));
        p.renew(List { revision: 2, reset: true, ..list(2) }, now);
        assert_eq!(p.key(Key::Ok, now), Did::Call(Action::two("choose", 2, 2)));
        assert_eq!(p.key(Key::Back, now), Did::Call(Action::one("panelBack", 2)));
    }
    #[test]
    fn headings_are_passed_over_and_the_same_list_keeps_its_focus() {
        let now = Instant::now();
        let mut p = Panel::new(list(-1));
        assert_eq!(p.key(Key::Down, now), Did::Moved);
        assert_eq!(p.on, 2);
        assert_eq!(p.key(Key::Down, now), Did::Nothing);
        p.renew(list(-1), now);
        assert_eq!(p.key(Key::Ok, now), Did::Call(Action::two("choose", 1, 2)));
        p.renew(list(0), now);
        assert_eq!(p.on, 0);
    }
}
