//! Opacity and focus in the dressed transport. No navigation or playback state.
use super::{geometry::MAX_ROW_ITEMS, web_pill::Pill};
use crate::scrub_preview::{Ease, Ramp};

const FAST: u32 = 120;
const CONTROLS: u32 = 220;
const SKIP: u32 = 200;

#[derive(Clone, Copy)]
struct Fade(Ramp);

impl Fade {
    const OFF: Self = Self(Ramp::rest(0.0));

    fn follow(&mut self, shown: bool, now: u32, duration: u32, reduced: bool) -> f32 {
        let target = if shown { 1.0 } else { 0.0 };
        if reduced || !self.0.busy(now) && self.0.at(now) == target {
            self.0 = Ramp::rest(target);
        } else if self.0.destination() != target {
            self.0 = Ramp::new(self.0.at(now), target, now, duration, Ease::Out);
        }
        self.0.at(now)
    }
}

pub(super) struct Presentation {
    hud: Fade,
    controls: Fade,
    skip: Fade,
    skip_focus: Fade,
    pub pill_light: f32,
    segment: Option<Pill>,
    focus: [Fade; MAX_ROW_ITEMS],
    picker: [Fade; MAX_ROW_ITEMS],
    bar: Fade,
    pub mounted: bool,
    pub bar_drawn: bool,
    pub active: bool,
}

impl Default for Presentation {
    fn default() -> Self {
        Self {
            hud: Fade::OFF, controls: Fade::OFF, skip: Fade::OFF, segment: None,
            skip_focus: Fade::OFF, pill_light: 0.0,
            focus: [Fade::OFF; MAX_ROW_ITEMS], picker: [Fade::OFF; MAX_ROW_ITEMS],
            bar: Fade::OFF, mounted: false, bar_drawn: false, active: false,
        }
    }
}

impl Presentation {
    pub fn begin(&mut self, pill: Option<Pill>, now: u32, reduced: bool) -> (f32, f32) {
        self.mounted = true;
        self.bar_drawn = false;
        self.active = false;
        if !self.segment.zip(pill).is_some_and(|(old, new)| old.is_for(new.prompt)) {
            self.skip = Fade::OFF;
            self.skip_focus = Fade::OFF;
        }
        self.segment = pill;
        let skip = self.skip.follow(pill.is_some(), now, SKIP, reduced);
        self.pill_light = self.skip_focus.follow(pill.is_some_and(|p| p.held), now, FAST, reduced);
        self.active |= self.skip.0.busy(now) || self.skip_focus.0.busy(now);
        if pill.is_some_and(|p| p.alone) {
            self.hud = Fade::OFF;
            self.controls = Fade::OFF;
            self.clear_focus();
            return (0.0, skip);
        }
        let hud = self.hud.follow(true, now, FAST, reduced);
        self.active |= self.hud.0.busy(now);
        (hud, skip)
    }

    fn clear_focus(&mut self) {
        self.focus.fill(Fade::OFF);
        self.picker.fill(Fade::OFF);
        self.bar = Fade::OFF;
    }

    pub fn controls(&mut self, now: u32, reduced: bool) -> f32 {
        let value = self.controls.follow(true, now, CONTROLS, reduced);
        self.active |= self.controls.0.busy(now);
        value
    }

    pub fn button(&mut self, i: usize, focused: bool, open: bool, now: u32, reduced: bool) -> (f32, f32) {
        let focus = self.focus[i].follow(focused, now, FAST, reduced);
        let picker = self.picker[i].follow(open, now, FAST, reduced);
        self.active |= self.focus[i].0.busy(now) || self.picker[i].0.busy(now);
        (focus, picker)
    }

    pub fn bar(&mut self, focused: bool, now: u32, reduced: bool) -> f32 {
        self.bar_drawn = true;
        let value = self.bar.follow(focused, now, FAST, reduced);
        self.active |= self.bar.0.busy(now);
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presentation_and_controls_finish_independently_across_wrap() {
        let mut p = Presentation::default();
        let start = u32::MAX - 80;
        assert_eq!(p.begin(None, start, false).0, 0.0);
        assert_eq!(p.controls(start, false), 0.0);
        assert_eq!(p.begin(None, 39, false).0, 1.0);
        assert!(p.controls(39, false) < 1.0 && p.active);
        p.begin(None, 139, false);
        assert_eq!(p.controls(139, false), 1.0);
        assert!(!p.active);
    }

    #[test]
    fn picker_interrupts_focus_from_the_current_sample() {
        let mut p = Presentation::default();
        p.button(0, true, false, 10, false);
        assert_eq!(p.button(0, false, true, 70, false), (0.875, 0.0));
        assert_eq!(p.button(0, true, false, 130, false), (0.109375, 0.875));
        p.active = false;
        assert_eq!(p.button(0, true, false, 250, false), (1.0, 0.0));
        assert!(!p.active);
    }

    #[test]
    fn reduce_during_a_transition_clears_all_frame_debt() {
        let mut p = Presentation::default();
        p.begin(None, 0, false);
        p.controls(0, false);
        p.bar(true, 0, false);
        p.button(0, true, false, 0, false);
        assert!(p.active);
        assert_eq!(p.begin(None, 20, true).0, 1.0);
        assert_eq!(p.controls(20, true), 1.0);
        assert_eq!(p.bar(true, 20, true), 1.0);
        assert_eq!(p.button(0, false, true, 20, true), (0.0, 1.0));
        assert!(!p.active);
        assert_eq!(p.controls(21, false), 1.0);
    }

    #[test]
    fn pill_follows_the_segment_without_restarting_on_each_countdown_tick() {
        use plx_data::metadata::{Marker, MarkerKind};
        let make = |start_ms| Pill::new(crate::skip_pill::prompt_for(Marker {
            kind: MarkerKind::Intro, start_ms, end_ms: 90_000, final_seg: false,
        }), true, true);
        let mut p = Presentation::default();
        let mut pill = make(10_000);
        assert_eq!(p.begin(Some(pill), 0, false).1, 0.0);
        pill.tick(100_000);
        assert_eq!(p.begin(Some(pill), 100, false).1, 0.875);
        assert_eq!(p.begin(Some(pill), 200, false).1, 1.0);
        assert_eq!(p.pill_light, 1.0);
        assert!(!p.active);
        assert_eq!(p.begin(Some(make(30_000)), 210, false).1, 0.0);
        assert_eq!(p.begin(Some(make(30_000)), 211, true).1, 1.0);
        assert!(!p.active);
    }

    #[test]
    fn reduced_preview_keeps_the_still_and_has_no_exit_or_swap() {
        let mut m = crate::scrub_preview::Motion::new();
        m.step_with_motion(true, 0, false);
        m.observe(Some(1000), 1000, false, 32.0, 0);
        m.step_with_motion(true, 40, true);
        let card = m.observe(Some(2000), 2000, false, 48.0, 40).unwrap();
        assert_eq!((card.ms, card.alpha, card.scale, card.prev), (2000, 1.0, 1.0, None));
        assert!(!m.changing(40));
        assert!(!m.chrome_interactive());
        m.step_with_motion(false, 50, true);
        assert!(m.exit(50).is_none());
        assert!(m.chrome_interactive());
        assert!(!m.animating(50));
    }

    #[test]
    fn intentional_scrub_wait_is_not_animation_time() {
        let mut m = crate::scrub_preview::Motion::new();
        m.step_live(true, 0);
        m.step_live(false, 160);
        assert!(m.animating(200));
        assert!(!m.changing(200));
        assert!(m.changing(311));
        assert!(!m.changing(560));
        assert!(!m.animating(560));
    }
}
