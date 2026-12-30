use crate::draw::*;
use std::time::{Duration, Instant};

pub(super) struct Motion {
    tabs: Vec<(Move, Move)>,
    pub brightness: Move,
    pub panel: Surface,
    owner: Option<usize>,
    previous: Option<(usize, Surface)>,
    pub flyout: Surface,
    follow: Follow,
    pub preview: Preview,
}

impl Motion {
    pub fn new() -> Self {
        Self {
            tabs: vec![],
            brightness: Move::at(0.7),
            panel: Surface::new(),
            owner: None,
            previous: None,
            flyout: Surface::new(),
            follow: Follow::default(),
            preview: Preview::default(),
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
        (lit.sample(now, lit.to > 0.0), active.decorative(now))
    }

    // A sideways replacement opens immediately, with independent 120 ms
    // transitions. Reverse onto the still-fading shell when possible.
    pub fn switch(&mut self, now: Instant) {
        if let Some(at) = self.preview.open {
            if self.owner != Some(at) {
                let next = self.previous.take().filter(|(n, _)| *n == at)
                    .map_or_else(Surface::new, |(_, shell)| shell);
                let old = std::mem::replace(&mut self.panel, next);
                self.previous = self.owner.replace(at).map(|n| (n, old));
            }
        }
        if let Some((_, shell)) = self.previous.as_mut() {
            shell.hide(false, now);
            if !shell.amount.moving(now) { self.previous = None }
        }
    }

    pub fn clear_labels(&mut self) { self.follow = Follow::default() }

    pub fn reset_follow(&mut self) {
        self.clear_labels();
        self.flyout = Surface::new();
    }

    pub fn labels(&self, now: Instant, entered: bool) -> Labels { self.follow.labels(now, entered) }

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

// A passive preview never takes keyboard focus. Suppress reopening on
// the same anchor after Back until the user actually moves away.
#[derive(Default)]
pub(super) struct Preview {
    pub open: Option<usize>,
    pub pending: Option<(usize, Instant)>,
    suppressed: Option<usize>,
}

impl Preview {
    pub fn eligible(&self, at: usize) -> bool { self.suppressed != Some(at) }

    pub fn moved(&mut self) {
        self.suppressed = None;
        self.pending = None;
    }

    pub fn close(&mut self, at: usize) {
        *self = Self { suppressed: Some(at), ..Self::default() };
    }

    pub fn update(&mut self, target: Option<usize>, entered: bool, now: Instant) -> bool {
        let Some(at) = target else {
            *self = Self::default();
            return false;
        };
        if !entered && self.suppressed == target { return false }
        self.suppressed = None;
        if !entered && self.open.is_none() {
            if self.pending.map(|p| p.0) != target { self.pending = Some((at, now)) }
            if self.pending.is_some_and(|(_, since)| now.saturating_duration_since(since) < Duration::from_millis(120)) {
                return false;
            }
        }
        self.open = target;
        self.pending = None;
        true
    }
}

// Indices refer only to the current bar data. Reset on menu replacement.
pub(super) struct Labels {
    pub current: Option<usize>,
    pub outgoing: Option<usize>,
    pub alpha: f32,
}

#[derive(Default)]
struct Follow {
    offset: Option<Move>,
    row: Option<usize>,
    outgoing: Option<usize>,
    blend: Option<Move>,
    pending: Option<(usize, Instant)>,
}

impl Follow {
    fn labels(&self, now: Instant, entered: bool) -> Labels {
        let alpha = self.blend.map_or(1.0, |m| m.sample(now, entered));
        Labels { current: self.row, outgoing: self.outgoing.filter(|_| alpha < 1.0), alpha }
    }

    fn accept(&mut self, row: usize, now: Instant) {
        if self.row == Some(row) { return }
        if let Some(old) = self.row {
            let from = if self.outgoing == Some(row) { 1.0 - self.labels(now, false).alpha } else { 0.0 };
            self.outgoing = Some(old);
            let mut blend = Move::at(from);
            blend.go_smooth(1.0, 160, now);
            self.blend = Some(blend);
        }
        self.row = Some(row);
    }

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
        // Dwell and follow run independently while the parent remains
        // selected. Only entry into the flyout moves the selection with it.
        let px = offset.sample(now, immediate).round();
        if self.pending.is_none() { self.accept(row, now) }
        px
    }
}

pub(super) enum Layer { List, Viewer, Flyout }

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

    pub fn show(&mut self, bounds: [f32; 4], layer: Layer, selected: bool, now: Instant) -> f32 {
        self.bounds = bounds;
        self.viewer = matches!(layer, Layer::Viewer);
        self.paint(true, matches!(layer, Layer::Flyout), selected, now)
    }

    pub fn hide(&mut self, child: bool, now: Instant) {
        self.paint(false, child, false, now);
    }

    fn paint(&mut self, visible: bool, child: bool, selected: bool, now: Instant) -> f32 {
        if child {
            self.amount.go_smooth(flag(visible), 160, now);
        } else {
            self.amount.go(flag(visible), 120, now);
        }
        // A preview can keep drawing after the tab itself has settled.
        let a = self.amount.sample(now, selected);
        if a == 0.0 { return a }
        let [x, y, w, h] = self.bounds;
        // Top anchored chrome grows without moving the label or hit grid.
        let inset = if child { 0.0 } else { 0.04 * (1.0 - a) };
        let dw = (w * inset).round();
        let x = x + if self.viewer { dw } else { (dw / 2.0).round() };
        let (w, h) = (w - dw, h - (h * inset).round());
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
    fn only_a_selected_row_owns_an_opening_shell_and_its_follow() {
        let start = Instant::now();
        for selected in [false, true] {
            let mut shell = Surface::new();
            assert_eq!(motion_while(|| {
                let a = shell.show([0., 0., 100., 100.], Layer::List, selected, start);
                assert_eq!(a, 0.);
            }), (true, selected));
            let mut follow = Follow::default();
            follow.offset(Some(0), false, start);
            follow.offset(Some(1), true, start);
            let now = start + Duration::from_millis(80);
            assert_eq!(motion_while(|| {
                follow.offset(Some(1), selected, now);
                let labels = follow.labels(now, selected);
                assert!(labels.alpha > 0. && labels.alpha < 1.);
            }), (true, selected));
        }
    }

    #[test]
    fn preview_waits_only_for_first_open_and_suppresses_reopen() {
        let mut p = Preview::default();
        let start = Instant::now();
        let ms = |n| start + Duration::from_millis(n);
        assert!(!p.update(Some(2), false, start));
        assert!(!p.update(Some(3), false, ms(100)));
        assert!(!p.update(Some(3), false, ms(219)));
        assert!(p.update(Some(3), false, ms(220)));
        assert!(p.update(Some(2), false, ms(221)));
        p.close(2);
        assert!(!p.update(Some(2), false, ms(500)));
        assert!(p.pending.is_none());
        assert!(p.update(Some(2), true, ms(501)));
        assert!(!p.update(None, false, ms(502)));
        assert!(!p.update(Some(2), false, ms(503)));
    }

    #[test]
    fn labels_wait_then_crossfade_and_reverse_at_current_opacity() {
        let mut f = Follow::default();
        let start = Instant::now();
        let ms = |n| start + Duration::from_millis(n);
        f.offset(Some(0), false, start);
        f.offset(Some(1), false, ms(1));
        assert_eq!(f.labels(ms(150), false).current, Some(0));
        f.offset(Some(1), false, ms(151));
        let labels = f.labels(ms(191), false);
        assert_eq!((labels.outgoing, labels.current), (Some(0), Some(1)));
        assert!(labels.alpha > 0.0 && labels.alpha < 0.5);
        f.offset(Some(0), true, ms(191));
        assert_eq!(f.labels(ms(191), false).alpha, 1.0 - labels.alpha);
        assert_eq!(f.labels(ms(351), false).outgoing, None);
        f.offset(None, false, ms(352));
        assert_eq!(f.labels(ms(352), false).current, None);
    }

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
