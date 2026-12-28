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

pub struct Panel { data: List, on: usize, slide: Move, /** The pointer chose the line: nothing moves under it. */ pointed: bool }
fn under(line: &Line) -> Vec<String> { if line.under.is_empty() { vec![] } else { wrap(&line.under, 420.0, face(22, 400), 2) } }
fn tall(line: &Line) -> f32 { if line.heading { 50.0 } else { 48.0 + under(line).len() as f32 * 26.0 } }
impl Panel {
    pub fn new(data: List) -> Panel {
        let on = if data.at >= 0 { data.at as usize } else { 0 };
        let mut p = Panel { on: 0, slide: Move::at(0.0), pointed: false, data };
        p.on = p.from(on.min(p.data.lines.len().saturating_sub(1)), 1).or(p.from(0, 1)).unwrap_or(0);
        p.slide = Move::at(p.wanted());
        p
    }
    /// The same list with news, or another in its place.
    pub fn renew(&mut self, data: List, now: Instant) {
        let same = !data.reset && self.data.title == data.title && self.data.eyebrow == data.eyebrow;
        let (on, slide, pointed) = (self.on, self.slide, self.pointed);
        let keep = same && (data.at < 0 || data.at == self.data.at);
        *self = Panel::new(data);
        if keep { self.on = self.from(on.min(self.data.lines.len().saturating_sub(1)), 1).unwrap_or(self.on); self.slide = slide; self.pointed = pointed; if !pointed { self.slide.go(self.wanted(), 110, now) } }
    }
    /// The next line from `n` on that can have the focus.
    fn from(&self, n: usize, step: i32) -> Option<usize> {
        let mut n = n as i32;
        while let Some(line) = usize::try_from(n).ok().and_then(|n| self.data.lines.get(n)) { if !line.heading { return Some(n as usize) } n += step }
        None
    }
    fn words(&self) -> Vec<String> { if self.data.text.is_empty() { vec![] } else { wrap(&self.data.text, 426.0, face(22, 400), 4) } }
    /// From the box's top to its first line.
    fn head(&self) -> f32 { (if self.data.eyebrow.is_empty() { 58.0 } else { 84.0 }) + self.words().len() as f32 * 28.0 + if self.data.text.is_empty() { 0.0 } else { 8.0 } }
    fn all(&self) -> f32 { self.data.lines.iter().map(tall).sum() }
    fn high(&self) -> f32 { (self.head() + 9.0 + self.all() + 10.0).min(MOST) }
    fn wanted(&self) -> f32 {
        let room = self.high() - self.head() - 19.0;
        let top: f32 = self.data.lines[..self.on.min(self.data.lines.len())].iter().map(tall).sum();
        (top + 24.0 - room / 2.0).clamp(0.0, (self.all() - room).max(0.0)).round()
    }
    pub fn point(&mut self, n: usize) -> bool {
        self.pointed = true;
        std::mem::replace(&mut self.on, n.min(self.data.lines.len().saturating_sub(1))) != self.on
    }
    pub fn key(&mut self, key: Key, now: Instant) -> Did {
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

    pub fn draw(&self, ui: &mut Ui) {
        fill(0.0, 0.0, 1920.0, 1080.0, 0.0, [0.0, 0.0, 0.0, 0.55]);
        let (h, d) = (self.high().round(), &self.data);
        let y = ((1080.0 - h) / 2.0).floor();
        gfx::draw_shadow(X, y + 20.0, W, h, 14.0, 70.0, 0.0, -1.0, [0.0, 0.0, 0.0, 0.55].as_ptr());
        spot(X, y, W, h, WALL);
        slope(X, y, W, h, 14.0, rgb(36, 38, 43), rgb(23, 25, 29), 0.1);
        let mut top = y + 20.0;
        if !d.eyebrow.is_empty() { spaced(&d.eyebrow, X + 27.0, y + 17.0, face(22, 600), white(0.6), 3.0); top = y + 46.0 }
        put(&cut(&d.title, 426.0, face(24, 600)), X + 27.0, top, face(24, 600), white(1.0));
        for (n, line) in self.words().iter().enumerate() { put(line, X + 27.0, top + 36.0 + n as f32 * 28.0, face(22, 400), white(0.7)); }
        let from = y + self.head();
        fill(X + 17.0, from, 446.0, 1.0, 0.0, white(0.12));
        let (first, last) = (from + 5.0, y + h - 6.0);
        clip(X, first, W, last - first);
        let mut top = from + 9.0 - self.slide.px(ui.now);
        for (n, line) in d.lines.iter().enumerate() {
            let next = top + tall(line);
            if next > first && top < last { if !line.heading { spot(X, top, W, tall(line), (0, n)) } self.line(ui, line, n == self.on, top) }
            top = next;
        }
        unclip();
    }
    fn line(&self, ui: &mut Ui, line: &Line, on: bool, y: f32) {
        if line.heading { return spaced(&line.label, X + 30.0, y + 18.0, face(22, 600), white(0.6), 3.0) }
        let h = tall(line);
        if on { fill(X + 15.0, y - 2.0, 450.0, h + 4.0, 10.0, white(0.3)); fill(X + 17.0, y, 446.0, h, 8.0, TEXT) }
        let ink = if on { INK } else if line.danger { rgb(255, 188, 193) } else { white(0.92) };
        let mut x = X + 30.0;
        if line.tick > 0 {
            let r = if line.round { 11.0 } else { 5.0 };
            outline(x, y + 13.0, 22.0, 22.0, r, 2.0, faint(ink, if line.tick == 2 { 1.0 } else { 0.4 }), faint(ink, 0.0));
            if line.tick == 2 { if line.round { fill(x + 6.0, y + 19.0, 10.0, 10.0, 5.0, ink) } else { ui.icon(Icon::Check, x + 2.0, y + 15.0, 18, 18, ink) } }
            x += 36.0;
        }
        let mut end = X + 450.0;
        if line.more { end = X + 427.0; ui.icon(Icon::Chevron, X + 434.0, y + 15.0, 18, 18, faint(ink, 0.55)) }
        if !line.value.is_empty() {
            let value = cut(&line.value, 200.0, face(22, 400));
            end -= wide(&value, face(22, 400)).round();
            put(&value, end, y + 11.0, face(22, 400), faint(ink, 0.68));
            end -= 12.0;
        }
        put(&cut(&line.label, end - x, face(22, 400)), x, y + 11.0, face(22, 400), ink);
        for (n, words) in under(line).iter().enumerate() { put(words, x, y + 39.0 + n as f32 * 26.0, face(22, 400), faint(ink, 0.65)); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn line(label: &str, heading: bool) -> Line { Line { label: label.into(), heading, value: String::new(), more: false, tick: 0, round: false, danger: false, under: String::new() } }
    fn list(at: i32) -> List { List { revision: 1, reset: false, eyebrow: String::new(), title: "t".into(), text: String::new(), at, lines: vec![line("a", false), line("H", true), line("b", false)] } }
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
