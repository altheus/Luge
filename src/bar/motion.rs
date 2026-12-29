use crate::draw::*;
use std::time::{Duration, Instant};

pub(super) struct Motion {
    tabs: Vec<(Move, Move)>,
    pub panel: Surface,
    pub flyout: Surface,
    follow: Follow,
}

impl Motion {
    pub fn new() -> Self {
        Self {
            tabs: vec![],
            panel: Surface::new(),
            flyout: Surface::new(),
            follow: Follow::default(),
        }
    }

    pub fn update(&mut self, count: usize, focus: Option<usize>, selected: usize, now: Instant) {
        // The extra focus target is the viewer. Initialise the first selection
        // in place, including when a fresh viewer receives their first bar.
        self.tabs.truncate(count + 1);
        for n in self.tabs.len()..=count {
            self.tabs.push((Move::at(0.0), Move::at(flag(n == selected))));
        }
        for (n, (lit, active)) in self.tabs.iter_mut().enumerate() {
            lit.go(flag(Some(n) == focus), 120, now);
            active.go_smooth(flag(n == selected), 180, now);
        }
    }

    pub fn tab(&self, n: usize, now: Instant) -> (f32, f32) {
        let (lit, active) = self.tabs[n];
        (lit.now(now), active.now(now))
    }

    pub fn anchor(&mut self, ui: &Ui, row: Option<usize>, entered: bool) -> f32 {
        let y = self.follow.offset(row, entered || reduced(), ui.now);
        if self.follow.pending.is_some() {
            ui.wake();
        }
        y
    }
}

fn flag(on: bool) -> f32 {
    if on { 1.0 } else { 0.0 }
}

#[derive(Default)]
struct Follow {
    offset: Option<Move>,
    pending: Option<(usize, Instant)>,
}

impl Follow {
    // Only the position waits. Content, hits and Right always belong to
    // the current row. A new row cancels the previous pending destination.
    fn offset(&mut self, row: Option<usize>, immediate: bool, now: Instant) -> f32 {
        let Some(row) = row else {
            *self = Self::default();
            return 0.0;
        };
        let y = row as f32 * 45.0;
        let offset = self.offset.get_or_insert(Move::at(y));
        if immediate || offset.to == y {
            self.pending = None;
            offset.go_smooth(y, 160, now);
        } else {
            match self.pending {
                Some((n, since)) if n == row => {
                    if now.saturating_duration_since(since) >= Duration::from_millis(150) {
                        self.pending = None;
                        offset.go_smooth(y, 160, now);
                    }
                }
                _ => self.pending = Some((row, now)),
            }
        }
        offset.px(now)
    }
}

// No strings, images, rows or action targets survive a dismissal.
pub(super) struct Surface {
    bounds: [f32; 4],
    amount: Move,
    viewer: bool,
}

impl Surface {
    fn new() -> Self {
        Self { bounds: [0.0; 4], amount: Move::at(0.0), viewer: false }
    }

    pub fn show(&mut self, bounds: [f32; 4], viewer: bool, child: bool, now: Instant) -> f32 {
        self.bounds = bounds;
        self.viewer = viewer;
        self.paint(true, child, now)
    }

    pub fn hide(&mut self, child: bool, now: Instant) {
        self.paint(false, child, now);
    }

    fn paint(&mut self, visible: bool, child: bool, now: Instant) -> f32 {
        if child {
            self.amount.go_smooth(flag(visible), 160, now);
        } else {
            self.amount.go(flag(visible), 120, now);
        }
        let a = self.amount.now(now);
        if a == 0.0 { return a }
        let [x, y, w, h] = self.bounds;
        let shadow = |up, blur, dark: f32, radius| {
            plx_gfx::gfx::draw_shadow(x, y + up, w, h, radius, blur, 0.0, -1.0, [0.0, 0.0, 0.0, dark * a].as_ptr());
        };
        if self.viewer {
            shadow(26.0, 54.0, 0.55, 18.0);
            outline(x, y, w, h, 18.0, 1.0, white(0.12 * a), [13.0 / 255.0, 17.0 / 255.0, 24.0 / 255.0, 0.98 * a]);
        } else {
            shadow(8.0, 18.0, 0.36, 11.0);
            shadow(24.0, 44.0, 0.46, 11.0);
            slope(x, y, w, h, 11.0, faint(rgb(29, 31, 36), a), faint(rgb(23, 24, 27), a), 0.12 * a);
        }
        a
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separate_focus_and_selection_clocks_reverse_from_the_frame() {
        let mut m = Motion::new();
        let start = Instant::now();
        let ms = |n| start + Duration::from_millis(n);
        m.update(3, None, 1, start);
        m.update(3, Some(2), 2, start);
        let halfway = m.tab(2, ms(60));
        assert!(halfway.0 > halfway.1 && halfway.1 > 0.0);
        assert_eq!(m.tab(2, ms(120)).0, 1.0);
        assert!(m.tab(2, ms(120)).1 < 1.0);
        let before = m.tab(2, ms(120));
        m.update(3, Some(1), 1, ms(120));
        assert_eq!(m.tab(2, ms(120)), before);
        assert_eq!(m.tab(1, ms(300)), (1.0, 1.0));
        assert_eq!(m.tab(2, ms(300)), (0.0, 0.0));
    }

    #[test]
    fn follow_debounces_repeats_and_right_cancels_the_wait() {
        let mut f = Follow::default();
        let start = Instant::now();
        let ms = |n| start + Duration::from_millis(n);
        assert_eq!(f.offset(Some(1), false, start), 45.0);
        f.offset(Some(2), false, ms(10));
        f.offset(Some(3), false, ms(100));
        assert_eq!(f.offset(Some(3), false, ms(249)), 45.0);
        assert!(f.pending.is_some());
        assert_eq!(f.offset(Some(3), false, ms(250)), 45.0);
        assert!(f.pending.is_none());
        let y = f.offset(Some(3), false, ms(330));
        assert!(y > 45.0 && y < 135.0);
        assert_eq!(f.offset(Some(0), true, ms(330)), y);
        assert_eq!(f.offset(Some(0), true, ms(490)), 0.0);
        f.offset(Some(4), false, ms(500));
        f.offset(None, false, ms(501));
        assert!(f.pending.is_none() && f.offset.is_none());
    }
}
