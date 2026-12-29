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
}

impl Title {
    pub(super) const fn at(expanded: bool) -> Self {
        Self { from: expanded as u8 as f32, expanded, start: None }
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
                self.start = Some(if expanded { now + DELAY } else { now });
            }
        }
    }

    pub(super) fn moving(&self, now: Instant) -> bool {
        !reduced() && self.start.is_some_and(|start| {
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

/// Keep only focused and receding artwork. A rapid reversal can pick up any
/// still-visible lift without allocating a clock for every episode in a season.
#[derive(Default)]
pub(super) struct Lifts(Vec<(usize, Move)>);

impl Lifts {
    pub(super) fn retain(&mut self, keep: impl Fn(usize) -> bool) {
        self.0.retain(|(n, _)| keep(*n));
    }

    pub(super) fn focus(&mut self, on: Option<usize>, now: Instant) {
        self.0.retain(|(_, m)| m.to != 0.0 || m.moving(now));
        if let Some(n) = on {
            if !self.0.iter().any(|(i, _)| *i == n) {
                self.0.push((n, Move::at(0.0)));
            }
        }
        for (n, m) in &mut self.0 {
            m.go_smooth((Some(*n) == on) as u8 as f32, 300, now);
        }
    }

    pub(super) fn moving(&self, now: Instant) -> bool {
        self.0.iter().any(|(_, m)| m.moving(now))
    }

    pub(super) fn bounds(&self, n: usize, x: f32, y: f32, now: Instant) -> (f32, f32, f32, f32) {
        let t = self.0.iter().find(|(i, _)| *i == n).map_or(0.0, |(_, m)| m.now(now));
        let dx = (8.0 * t).round();
        (x - dx, y - (5.0 * t).round(), 352.0 + 2.0 * dx, 198.0 + (9.0 * t).round())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::{focus_tests::series, Button, Did, Key, Page, Screen, EPISODE};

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
        let bounds = |page: &Page, ms| page.lifts.bounds(1, 784.0, 696.0, at(ms));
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
}
