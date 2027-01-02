//! Pick Something for Us shows a question and its answers or one full-screen title.
use crate::action::Action;
use crate::draw::*;
use crate::pages::{Did, Screen};
use crate::pictures::Fit;
use crate::view::{Data, Pick};
use crate::Key;
use std::time::Instant;

const LEFT: f32 = 110.0;
const HIGH: f32 = 60.0;

pub struct Page { data: Pick, on: usize }
impl Page {
    pub fn new(data: Pick) -> Page { Page { on: data.at.min(data.options.len().saturating_sub(1)), data } }
    /// Where each button is, in lines of at most 1240.
    fn buttons(&self) -> Vec<(f32, f32, f32)> {
        let (mut x, mut y) = (LEFT, 0.0);
        self.data.options.iter().map(|o| {
            let w = wide(o, face(24, 600)).round() + 60.0;
            if x > LEFT && x + w > LEFT + 1240.0 { (x, y) = (LEFT, y + HIGH + 18.0) }
            let at = (x, y, w);
            x += w + 18.0;
            at
        }).collect()
    }
}
impl Screen for Page {
    fn key(&mut self, key: Key, _: Instant) -> Did {
        let all = self.buttons();
        let Some(&(x, y, w)) = all.get(self.on) else { return if key == Key::Back { Did::Call(Action::new("pickBack")) } else { Did::Nothing } };
        let line = |to: f32| (0..all.len()).filter(|n| all[*n].1 == to).min_by(|a, b| (all[*a].0 + all[*a].2 / 2.0 - x - w / 2.0).abs().total_cmp(&(all[*b].0 + all[*b].2 / 2.0 - x - w / 2.0).abs()));
        let to = match key {
            Key::Back => return Did::Call(Action::new("pickBack")),
            Key::Ok => return Did::Call(Action::one("pickDo", self.on)),
            Key::Left => self.on.checked_sub(1).filter(|n| all[*n].1 == y),
            Key::Right => Some(self.on + 1).filter(|n| all.get(*n).is_some_and(|b| b.1 == y)),
            Key::Up => line(y - HIGH - 18.0),
            Key::Down => line(y + HIGH + 18.0),
        };
        let Some(to) = to else { return Did::Nothing };
        self.on = to;
        Did::Moved
    }
    fn point(&mut self, (_, n): Spot, _: bool, _: Instant) -> Did { self.on = n.min(self.data.options.len().saturating_sub(1)); Did::Moved }
    fn moving(&self, _: Instant) -> bool { false }
    fn barred(&self) -> bool { false }
    fn still(&self) -> Option<&str> { self.data.hero.as_ref()?.backdrop.as_deref() }
    fn renew(&mut self, data: Data, _: Instant) {
        let Data::Pick(data) = data else { return };
        // The same title or question with news keeps its focus.
        let on = self.on;
        let same = data.title == self.data.title;
        *self = Page::new(data);
        if same { self.on = on.min(self.data.options.len().saturating_sub(1)) }
    }
    fn draw(&mut self, ui: &mut Ui) {
        let d = &self.data;
        let all = self.buttons();
        let tall = all.last().map_or(0.0, |b| b.1 + HIGH);
        let top;
        if let Some(h) = &d.hero {
            if let Some(p) = h.backdrop.as_deref().and_then(|b| ui.art.get(b, 1920, 1080, Fit::Film, ui.now)) { picture(p, 0.0, 0.0, 1920.0, 1080.0, 0.0, p.shown) }
            let logo = h.logo.as_deref().unwrap_or("");
            let fallback = logo.is_empty() || ui.art.failed(logo, 880, 162, Fit::Whole);
            let art = if fallback { None } else { ui.art.title_logo(logo, 880, 162, ui.now, false) };
            ui.art.finish_focus();
            top = 968.0 - tall;
            let about = wrap(&h.overview, 900.0, face(24, 400), 3);
            let mut y = top - 36.0 - about.len() as f32 * 36.0;
            for (n, line) in about.iter().enumerate() { put(line, LEFT, y + n as f32 * 36.0, face(24, 400), white(0.86)); }
            y -= 44.0;
            let mut x = LEFT;
            if !h.chip.is_empty() {
                let w = wide(&h.chip, face(22, 500)).round() + 12.0;
                outline(x, y, w, 30.0, 3.0, 1.0, white(0.42), white(0.0));
                put(&h.chip, x + 6.0, y + 2.0, face(22, 500), white(0.82));
                x += w + 10.0;
            }
            let soft = white(0.86);
            facts(ui, &Facts { plain: soft, score: soft, dot: white(0.44), mark: soft, before: 10.0, after: 10.0, logo: (129, 17), logo_gap: 10.0, dot_face: face(24, 500) }, &h.parts, x, y + 1.0, LEFT + 900.0);
            let title = wrap(&d.title, 900.0, face(76, 900), 2);
            if fallback {
                y -= 26.0 + title.len() as f32 * 85.0;
                for (n, line) in title.iter().enumerate() { put(line, LEFT, y + n as f32 * 85.0, face(76, 900), TEXT); }
            } else {
                y -= 18.0 + 162.0;
                if let Some(p) = art { picture(p, LEFT, y + 162.0 - p.h, p.w, p.h, 0.0, p.shown); y += 162.0 - p.h }
            }
            put(&d.why, LEFT, y - 44.0, face(22, 600), white(0.78));
        } else {
            ui.art.finish_focus();
            let title = wrap(&d.title, 1240.0, face(52, 900), 2);
            let text = wrap(&d.text, 820.0, face(24, 400), 3);
            // A question's hint is under its answers, what went wrong above them.
            let whole = 44.0 + title.len() as f32 * 60.0 + 36.0 + tall + text.len() as f32 * 34.0 + 30.0;
            let mut y = ((1080.0 - 86.0 - whole) / 2.0).round();
            put(&d.why, LEFT, y, face(22, 600), white(0.78));
            y += 44.0;
            for line in &title { put(line, LEFT, y, face(52, 900), TEXT); y += 60.0 }
            y += 36.0;
            top = y;
            for (n, line) in text.iter().enumerate() { put(line, LEFT, top + tall + 30.0 + n as f32 * 34.0, face(24, 400), white(0.78)); }
        }
        for (n, (x, y, w)) in all.iter().enumerate() {
            let on = n == self.on && !ui.away;
            let y = top + y;
            spot(*x, y, *w, HIGH, (0, n));
            if on { glow(*x, y, *w, HIGH, HIGH / 2.0) }
            fill(*x, y, *w, HIGH, HIGH / 2.0, if on { TEXT } else { white(0.14) });
            centred(&d.options[n], x + w / 2.0, y + 15.0, face(24, 600), if on { rgb(8, 9, 10) } else { TEXT });
        }
    }
}
