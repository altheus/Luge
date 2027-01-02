//! Opacity and focus in the dressed transport. No navigation or playback state.
use super::{geometry::MAX_ROW_ITEMS, web_pill::Pill};
use plx_ui::Rect;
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
    segment: Option<(plx_data::metadata::MarkerKind, i64)>,
    pub lift: f32,
    pub plate: Option<Rect>,
    pub scrim: Option<Rect>,
    pub focus_frame: Option<u32>,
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
            lift: 0.0, plate: None, scrim: None, focus_frame: None,
            skip_focus: Fade::OFF, pill_light: 0.0,
            focus: [Fade::OFF; MAX_ROW_ITEMS], picker: [Fade::OFF; MAX_ROW_ITEMS],
            bar: Fade::OFF, mounted: false, bar_drawn: false, active: false,
        }
    }
}

impl Presentation {
    pub fn begin(&mut self, pill: Option<Pill>, now: u32, reduced: bool) -> (f32, f32) {
        self.mounted = true;
        self.frame(pill, !pill.is_some_and(|p| p.alone), now, reduced)
    }

    pub fn frame(&mut self, pill: Option<Pill>, hud: bool, now: u32, reduced: bool) -> (f32, f32) {
        self.bar_drawn = false;
        self.active = false;
        self.focus_frame = None;
        if let Some(p) = pill {
            let marker = p.prompt.marker;
            let key = (marker.kind, marker.start_ms);
            let fresh = self.segment != Some(key);
            if fresh {
                self.skip = Fade::OFF;
                self.skip_focus = Fade::OFF;
                self.segment = Some(key);
            }
            // A new segment arrives at its own position. Only a surviving offer
            // travels when the controls change, independently of its countdown.
            self.lift = self.controls.follow(!p.alone, now, CONTROLS, reduced || fresh);
            self.active |= self.controls.0.busy(now);
            self.pill_light = self.skip_focus.follow(p.held, now, FAST, reduced);
            self.note_focus(self.skip_focus.0.busy(now), now);
        } else {
            self.skip_focus = Fade::OFF;
            self.pill_light = 0.0;
        }
        let skip = self.skip.follow(pill.is_some(), now, SKIP, reduced);
        let alpha = self.hud.follow(hud, now, FAST, reduced);
        if hud {
            // The walk below records the actual scrim. Info may have none.
            self.scrim = None;
        } else {
            self.clear_focus();
        }
        if skip == 0.0 && pill.is_none() {
            self.segment = None;
            self.plate = None;
        }
        if alpha == 0.0 && !hud {
            self.scrim = None;
        }
        self.active |= (pill.is_some() || self.plate.is_some()) && self.skip.0.busy(now);
        self.active |= (hud || self.scrim.is_some()) && self.hud.0.busy(now);
        (alpha, skip)
    }

    fn note_focus(&mut self, moving: bool, now: u32) {
        if moving {
            self.focus_frame = Some(now);
            self.active = true;
        }
    }

    fn clear_focus(&mut self) {
        self.focus.fill(Fade::OFF);
        self.picker.fill(Fade::OFF);
        self.bar = Fade::OFF;
    }

    pub fn button(&mut self, i: usize, focused: bool, open: bool, now: u32, reduced: bool) -> (f32, f32) {
        let focus = self.focus[i].follow(focused, now, FAST, reduced);
        let picker = self.picker[i].follow(open, now, FAST, reduced);
        self.note_focus(self.focus[i].0.busy(now), now);
        self.active |= self.picker[i].0.busy(now);
        (focus, picker)
    }

    pub fn bar(&mut self, focused: bool, now: u32, reduced: bool) -> f32 {
        self.bar_drawn = true;
        let value = self.bar.follow(focused, now, FAST, reduced);
        self.note_focus(self.bar.0.busy(now), now);
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pill(alone: bool) -> Pill {
        use plx_data::metadata::{Marker, MarkerKind};
        Pill::new(crate::skip_pill::prompt_for(Marker {
            kind: MarkerKind::Intro, start_ms: 10_000, end_ms: 90_000, final_seg: false,
        }), false, alone)
    }

    #[test]
    fn presentation_and_pill_position_finish_independently_across_wrap() {
        let mut p = Presentation::default();
        let start = u32::MAX - 80;
        p.begin(Some(pill(true)), start.wrapping_sub(250), false);
        assert_eq!(p.begin(Some(pill(false)), start, false), (0.0, 1.0));
        assert_eq!(p.lift, 0.0);
        assert_eq!(p.begin(Some(pill(false)), 39, false), (1.0, 1.0));
        assert!(p.lift < 1.0 && p.active);
        p.begin(Some(pill(false)), 139, false);
        assert_eq!(p.lift, 1.0);
        assert!(!p.active);
    }

    #[test]
    fn position_reverses_at_the_current_pixel_without_moving_the_stop() {
        let mut p = Presentation::default();
        let measure = plx_ui::fixture::FixtureMeasure;
        let _serial = plx_base::testlock::serial();
        let lower = pill(true);
        let upper = pill(false);
        p.begin(Some(upper), 0, false);
        assert_eq!(p.lift, 1.0);
        p.begin(Some(lower), 200, false);
        p.begin(Some(lower), 310, false);
        assert_eq!(p.lift, 0.125);
        let y = lower.paint_rect(&measure, p.lift).y;
        assert_eq!(y, 820.0);
        p.begin(Some(upper), 310, false);
        assert_eq!(upper.paint_rect(&measure, p.lift).y, y);
        assert_eq!(upper.rect(&measure).y, 619.0, "nearer the lower timeline");
        p.begin(Some(upper), 530, false);
        assert_eq!(p.lift, 1.0);
        p.begin(Some(lower), 540, false);
        p.begin(Some(lower), 760, false);
        assert_eq!(p.lift, 0.0);
        assert!(!p.active);
    }

    #[test]
    fn exit_only_keeps_backing_geometry_and_reverses_without_restarting() {
        let mut p = Presentation::default();
        p.begin(Some(pill(false)), 0, false);
        p.begin(Some(pill(false)), 200, false);
        p.scrim = Some(Rect::default());
        p.plate = Some(Rect::default());
        assert_eq!(p.frame(None, false, 210, false), (1.0, 1.0));
        assert_eq!(p.frame(None, false, 270, false).0, 0.125);
        assert_eq!(p.frame(None, false, 310, false).1, 0.125);
        assert_eq!(p.begin(Some(pill(false)), 310, false).1, 0.125);
        p.begin(Some(pill(false)), 510, false);
        p.scrim = Some(Rect::default());
        p.frame(None, false, 520, false);
        assert_eq!(p.frame(None, false, 640, false).0, 0.0);
        assert!(p.scrim.is_none() && p.active);
        assert_eq!(p.frame(None, false, 720, false).1, 0.0);
        assert!(p.plate.is_none() && p.segment.is_none() && !p.active);
    }

    #[test]
    fn pill_motion_alone_does_not_count_as_focus() {
        let mut p = Presentation::default();
        p.begin(Some(pill(true)), 0, false);
        p.begin(Some(pill(false)), 200, false);
        p.begin(Some(pill(false)), 330, false);
        assert!(p.active && p.focus_frame.is_none());
        let mut selected = pill(false);
        selected.held = true;
        p.begin(Some(selected), 350, false);
        assert_eq!(p.focus_frame, Some(350));
        p.begin(Some(selected), 470, false);
        assert!(!p.active && p.focus_frame.is_none());
    }

    #[test]
    fn focus_sample_excludes_presentation_and_picker_light() {
        let mut row = super::super::motion::HudMotion::new();
        row.presentation.begin(Some(pill(false)), 0, false);
        row.presentation.button(0, false, true, 0, false);
        assert!(row.visual_motion_active(0));
        assert!(!row.focus_motion_active(0));
        row.presentation.button(1, true, false, 20, false);
        assert!(row.focus_motion_active(20));
        row.presentation.begin(Some(pill(false)), 140, false);
        row.presentation.button(1, true, false, 140, false);
        assert!(!row.focus_motion_active(140) && row.visual_motion_active(140));
        row.presentation.bar(true, 150, false);
        assert!(row.focus_motion_active(150));
        row.reset_title();
        assert!(!row.focus_motion_active(150));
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
        p.begin(Some(pill(true)), u32::MAX - 250, false);
        p.begin(Some(pill(false)), 0, false);
        assert_eq!(p.lift, 0.0);
        p.bar(true, 0, false);
        p.button(0, true, false, 0, false);
        assert!(p.active);
        assert_eq!(p.begin(Some(pill(false)), 20, true), (1.0, 1.0));
        assert_eq!(p.lift, 1.0);
        assert_eq!(p.bar(true, 20, true), 1.0);
        assert_eq!(p.button(0, false, true, 20, true), (0.0, 1.0));
        assert!(!p.active);
        p.begin(Some(pill(false)), 21, false);
        assert_eq!(p.lift, 1.0);
        assert!(p.focus_frame.is_none());
        assert_eq!(p.frame(None, false, 22, true), (0.0, 0.0));
        assert!(!p.active);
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
