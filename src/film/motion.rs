//! Detail-only motion. The shared Move controls geometry, including reversals.
use crate::draw::{ease, reduced, Move};
use std::time::{Duration, Instant};

const DELAY: Duration = Duration::from_millis(60);
const ENTER: Duration = Duration::from_millis(180);
const LEAVE: Duration = Duration::from_millis(80);

/// The opacity has an asymmetric clock. Reverse the shared ease-out for dismissal.
#[derive(Clone, Copy)]
pub(super) struct Title {
    from: f32,
    expanded: bool,
    start: Option<Instant>,
    epoch: u32,
}

impl Title {
    pub(super) const fn at(expanded: bool) -> Self {
        Self { from: expanded as u8 as f32, expanded, start: None, epoch: 0 }
    }

    pub(super) fn snap(&mut self) {
        *self = Self::at(self.expanded);
    }

    pub(super) fn go(&mut self, expanded: bool, now: Instant) {
        if reduced() {
            *self = Self::at(expanded);
        } else if self.expanded != expanded {
            let from = self.opacity(now);
            *self = Self::at(expanded);
            if from != self.from {
                self.from = from;
                self.epoch = crate::draw::epoch();
                self.start = Some(if expanded { now + DELAY } else { now });
            }
        }
    }

    pub(super) fn moving(&self, now: Instant) -> bool {
        self.epoch == crate::draw::epoch() && !reduced() && self.start.is_some_and(|start| {
            now.saturating_duration_since(start) < if self.expanded { ENTER } else { LEAVE }
        })
    }

    pub(super) fn opacity(&self, now: Instant) -> f32 {
        if !self.moving(now) { return self.expanded as u8 as f32 }
        let elapsed = now.saturating_duration_since(self.start.unwrap()).as_secs_f32();
        if self.expanded {
            self.from + (1.0 - self.from) * ease(elapsed / ENTER.as_secs_f32())
        } else {
            self.from * ease(1.0 - elapsed / LEAVE.as_secs_f32())
        }
    }
}

const PRESS_MS: u64 = 120;

/// Only the capsule and its ring contract. Leave text, icons and hit boxes alone.
pub(super) fn capsule(x: f32, y: f32, w: f32, main: bool, press: f32) -> (f32, f32, f32, f32) {
    let fraction = press * if main { 0.02 } else { 0.05 };
    let dw = w - (w * (1.0 - fraction)).round();
    let dh = 50.0 - (50.0 * (1.0 - fraction)).round();
    (x + (dw * 0.5).floor(), y + (dh * 0.5).floor(), w - dw, 50.0 - dh)
}

impl super::Page {
    pub(super) fn press(&mut self, held: bool, now: Instant) {
        let button = (held && self.zone == super::Zone::Buttons).then_some(self.button as usize);
        for (n, m) in self.presses.iter_mut().enumerate() {
            m.go((Some(n) == button) as u8 as f32, PRESS_MS, now);
        }
        let episode = (held && self.zone == super::Zone::Episodes).then_some(self.episode);
        for lift in &mut self.lifts.0 {
            lift.press.go((Some(lift.index) == episode) as u8 as f32, PRESS_MS, now);
        }
    }
}

struct Lift {
    index: usize,
    size: Move,
    press: Move,
}

/// Keep only focused and receding artwork. A rapid reversal can pick up any
/// still-visible lift without allocating a clock for every episode in a season.
#[derive(Default)]
pub(super) struct Lifts(Vec<Lift>);

impl Lifts {
    pub(super) fn retain(&mut self, keep: impl Fn(usize) -> bool) {
        self.0.retain(|l| keep(l.index));
    }

    pub(super) fn focus(&mut self, on: Option<usize>, now: Instant) {
        self.0.retain(|l| l.size.to != 0.0 || l.size.moving(now) || l.press.to != 0.0 || l.press.moving(now));
        if let Some(n) = on {
            if !self.0.iter().any(|l| l.index == n) {
                self.0.push(Lift { index: n, size: Move::at(0.0), press: Move::at(0.0) });
            }
        }
        for l in &mut self.0 {
            l.size.go_smooth((Some(l.index) == on) as u8 as f32, 300, now);
        }
    }

    pub(super) fn moving(&self, now: Instant) -> bool {
        self.0.iter().any(|l| l.size.moving(now) || l.press.moving(now))
    }

    pub(super) fn opacity(&self, n: usize, now: Instant, on: bool) -> f32 {
        self.0.iter().find(|l| l.index == n).map_or(1.0, |l| 1.0 - 0.04 * l.press.sample(now, on))
    }

    pub(super) fn bounds(&self, n: usize, x: f32, y: f32, now: Instant, on: bool) -> (f32, f32, f32, f32) {
        let t = self.0.iter().find(|l| l.index == n).map_or(0.0, |l| l.size.sample(now, on));
        let dx = (8.0 * t).round();
        (x - dx, y - (5.0 * t).round(), 352.0 + 2.0 * dx, 198.0 + (9.0 * t).round())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::{focus_tests::series, Button, Did, Key, Page, Screen, EPISODE};

    #[test]
    fn only_a_selected_episode_owns_focus_while_the_art_resizes() {
        let mut lifts = Lifts::default();
        let now = Instant::now();
        let at = |ms| now + Duration::from_millis(ms);
        let frame = |lifts: &Lifts, ms, on| crate::draw::motion_while(|| {
            let _ = lifts.bounds(0, 784.0, 696.0, at(ms), on);
            let _ = lifts.opacity(0, at(ms), on);
        });
        lifts.focus(Some(0), now);
        assert_eq!(frame(&lifts, 140, true), (true, true));
        assert_eq!(frame(&lifts, 300, true), (false, false));
        lifts.focus(None, at(300));
        assert_eq!(frame(&lifts, 440, false), (true, false));
        assert_eq!(frame(&lifts, 600, false), (false, false));
    }

    #[test]
    fn button_focus_changes_immediately_and_resize_outlasts_title() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut page = Page::new(series(&[("One", &["first"], 0)], 0), start);
        assert_eq!(page.key(Key::Right, start), Did::Moved);
        assert_eq!(page.button, Button::List);
        assert_eq!(page.titles[0].opacity(at(40)), 0.875);
        assert!(!page.titles[0].moving(at(80)));
        assert_eq!(page.titles[0].opacity(at(80)), 0.0);
        assert_eq!(page.titles[2].opacity(at(60)), 0.0);
        assert_eq!(page.titles[2].opacity(at(150)), 0.875);
        assert!(page.titles[2].moving(at(239)));
        assert_eq!(page.titles[2].opacity(at(240)), 1.0);
        assert!(page.open[2].moving(at(279)));
        assert_eq!(page.open[2].now(at(280)), 1.0);
        assert!(!page.moving(at(280)));
    }

    #[test]
    fn interrupted_reveal_and_dismissal_keep_the_current_alpha() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut title = Title::at(false);
        title.go(true, start);
        title.go(false, at(30));
        assert!(!title.moving(at(30)));
        title.go(true, at(40));
        let shown = title.opacity(at(150));
        assert!((0.0..1.0).contains(&shown) && shown > 0.0);
        title.go(false, at(150));
        assert_eq!(title.opacity(at(150)), shown);
        let closing = title.opacity(at(190));
        assert!(closing > 0.0 && closing < shown);
        title.go(true, at(190));
        assert_eq!(title.opacity(at(190)), closing);
        title.snap();
        assert_eq!(title.opacity(at(190)), 1.0);
        assert!(!title.moving(at(190)));
    }

    #[test]
    fn pointer_reversal_preserves_lift_and_never_scrolls_the_rail() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut page = Page::new(series(&[("One", &["a", "b"], 0)], 0), start);
        page.point((EPISODE, 1), false, start);
        assert_eq!(page.episode, 1);
        assert_eq!(page.tiles.px(at(150)), 0.0);
        let bounds = |page: &Page, ms| page.lifts.bounds(1, 784.0, 696.0, at(ms), true);
        let halfway = bounds(&page, 150);
        assert!(halfway.2 > 352.0 && halfway.2 < 368.0);
        page.point((EPISODE, 0), false, at(150));
        assert_eq!(bounds(&page, 150), halfway);
        let returning = bounds(&page, 250);
        page.point((EPISODE, 1), false, at(250));
        assert_eq!(bounds(&page, 250), returning);
        for ms in 250..550 {
            let (x, y, w, h) = bounds(&page, ms);
            assert!([x, y, w, h].iter().all(|v| v.fract() == 0.0));
        }
        assert!(page.moving(at(549)));
        assert!(!page.moving(at(550)));
        assert_eq!(bounds(&page, 550), (776.0, 691.0, 368.0, 207.0));
        assert_eq!(page.tiles.px(at(550)), 0.0);
    }

    #[test]
    fn press_changes_only_the_capsule_and_reverses_from_the_current_frame() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut page = Page::new(series(&[("One", &["first"], 0)], 0), start);
        page.press(true, start);
        let play = Button::Play as usize;
        assert_eq!(page.presses[play].now(at(60)), 0.875);
        assert!(page.moving(at(119)));
        assert!(!page.moving(at(120)));
        assert_eq!(capsule(100.0, 538.0, 200.0, true, page.presses[play].now(at(120))),
                   (102.0, 538.0, 196.0, 49.0));
        assert_eq!(page.open[play].now(at(120)), 1.0);
        page.key(Key::Right, at(120));
        page.press(false, at(120));
        let list = Button::List as usize;
        assert_eq!(page.presses[list].now(at(150)), 0.0);
        let releasing = page.presses[play].now(at(150));
        assert!(releasing > 0.0 && releasing < 1.0);
        page.key(Key::Left, at(150));
        page.press(true, at(150));
        assert_eq!(page.presses[play].now(at(150)), releasing);
        assert_eq!(page.presses[play].now(at(270)), 1.0);
        assert_eq!(capsule(100.0, 538.0, 200.0, false, 1.0), (105.0, 539.0, 190.0, 48.0));
        for w in [50.0, 97.0, 201.0] {
            for ms in 150..=270 {
                let (x, y, width, height) = capsule(100.0, 538.0, w, false, page.presses[play].now(at(ms)));
                assert!([x, y, width, height].iter().all(|v| v.fract() == 0.0));
                assert!(x >= 100.0 && y >= 538.0 && x + width <= 100.0 + w && y + height <= 588.0);
            }
        }
    }

    #[test]
    fn episode_press_stays_with_its_tile_and_preserves_both_targets() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut page = Page::new(series(&[("One", &["a", "b"], 0)], 0), start);
        page.point((EPISODE, 1), false, start);
        let before = page.lifts.bounds(1, 784.0, 696.0, at(300), true);
        assert_eq!(page.key(Key::Ok, at(300)), Did::HoldAction(Some(crate::action::Action::two("playEpisode", "b", false)), crate::action::Action::two("episodeMenu", "s", "b")));
        page.press(true, at(300));
        assert!((page.lifts.opacity(1, at(360), true) - 0.965).abs() < 0.00001);
        assert_eq!(page.lifts.opacity(1, at(420), true), 0.96);
        assert_eq!(page.lifts.bounds(1, 784.0, 696.0, at(420), true), before);
        assert!(!page.moving(at(420)));
        page.point((EPISODE, 0), false, at(420));
        page.press(false, at(420));
        assert_eq!(page.lifts.opacity(0, at(480), true), 1.0);
        assert!(page.lifts.opacity(1, at(480), true) > 0.96);
        assert_eq!(page.lifts.opacity(1, at(540), true), 1.0);
        assert!(!page.moving(at(720)));
    }
}
