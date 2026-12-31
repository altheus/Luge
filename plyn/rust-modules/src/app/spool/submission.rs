//! Only an embedded, opted-in host receives samples. No new present demand.
use super::{App, Pages, Phase, Spool};
use plx_machine::machine::GroupId;
use plx_ui::consts::Key;
use std::time::Instant;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Focus {
    Hud(GroupId, i32, i32),
    Picker(plx_machine::machine::EntryId, u32),
}

#[derive(Default)]
pub(super) struct Measurement {
    checked: bool,
    hidden: bool,
    // Control before this turn’s dispatch. Only committed moves can be timed.
    pending: Option<Focus>,
    // One currently visible control, never a sequence of actions.
    last: Option<Focus>,
}

impl Measurement {
    fn boundary(&mut self, hidden: bool) -> bool {
        if self.hidden == hidden {
            return false;
        }
        self.hidden = hidden;
        self.last = None;
        self.pending = None;
        let _ = plx_base::motion::take_moves();
        true
    }

    fn changed(&mut self, drawn: Option<Focus>, committed: Option<Instant>) -> Option<Instant> {
        let previous = self.pending.take()?;
        let current = drawn?;
        let same_control = match (previous, current) {
            (Focus::Hud(..), Focus::Hud(..)) => true,
            (Focus::Picker(a, _), Focus::Picker(b, _)) => a == b,
            _ => false,
        };
        committed.filter(|_| same_control && previous != current)
    }

    fn admit(&mut self, previous: Focus, at: Instant, ms: u32) {
        plx_base::motion::observe_moves(at, ms);
        self.pending = Some(previous);
    }

    fn measured(&mut self, drawn: Option<Focus>, active: bool) -> Frame {
        let (moves, committed) = plx_base::motion::take_moves();
        let input = self.changed(drawn, committed);
        let displaced = moves.saturating_sub(u32::from(input.is_some()));
        let interrupted = input.is_none() && (displaced > 0 || (self.last.is_some() && self.last != drawn));
        self.last = drawn;
        Frame { input, active, focus: false, picker: false, interrupted, displaced }
    }
}

fn observing(spool: &Spool) -> bool {
    spool.pages.as_ref().is_some_and(|pages| pages.measuring())
}

fn visible(flags: u32) -> bool {
    // SDL_WINDOW_SHOWN, without SDL_WINDOW_HIDDEN or SDL_WINDOW_MINIMIZED.
    flags & (0x04 | 0x08 | 0x40) == 0x04
}

pub(in crate::app) fn check_window(app: &mut App) {
    let Some(spool) = app.spool.as_mut().filter(|s| observing(s)) else { return };
    spool.measurement.checked = true;
    let win = app.surface.window();
    let hidden = !app.window_activity.allow_present(true) || win.is_null()
        || !visible(plx_shell_sdl::text::window_flags(win));
    if spool.measurement.boundary(hidden) {
        if let Some(pages) = spool.pages.as_mut() {
            pages.suspended(hidden);
        }
    }
}

pub(in crate::app) fn begin_measurement(app: &mut App) {
    if let Some(spool) = app.spool.as_mut() {
        let (unused, _) = plx_base::motion::take_moves();
        if unused > 0 && observing(spool) && !spool.measurement.hidden {
            if let Some(pages) = spool.pages.as_deref_mut() {
                pages.player_interrupted();
                pages.player_displaced(unused);
            }
        }
        spool.measurement.pending = None;
        if !observing(spool) {
            spool.measurement.checked = false;
            spool.measurement.last = None;
        } else if !spool.measurement.checked {
            check_window(app);
        }
    }
}

fn playing(spool: &Spool) -> bool {
    matches!(spool.phase, Phase::Playing) && !spool.recovery.covers()
}

pub(in crate::app) fn received(app: &App, key: Key) -> Option<Instant> {
    if !matches!(key, Key::Left { alt: false } | Key::Right { alt: false } | Key::Up | Key::Down) {
        return None;
    }
    let spool = app.spool.as_ref()?;
    (!spool.measurement.hidden && playing(spool) && observing(spool)
        && (!app.pages.surface_up() || picker(app).is_some())).then(plx_base::clock::monotonic_now)
}

fn focus(player: &plx_screens::player::PlayerScreen) -> Focus {
    let nav = &player.hud.nav;
    Focus::Hud(nav.focus, nav.btn, nav.tab)
}

fn picker(app: &App) -> Option<Focus> {
    let (entry, cursor) = crate::app::bridge::player_overlay(&app.pages)?.picker_cursor()?;
    Some(Focus::Picker(entry, cursor))
}

pub(in crate::app) fn direction(app: &mut App, received: Option<Instant>, ms: u32) {
    let Some(at) = received else { return };
    let before = if app.pages.surface_up() {
        picker(app)
    } else {
        crate::app::bridge::player(&app.pages).map(focus)
    };
    if let Some(spool) = &mut app.spool {
        if let Some(previous) = before {
            spool.measurement.admit(previous, at, ms);
        }
    }
}

pub(in crate::app) struct Frame {
    input: Option<Instant>,
    active: bool,
    focus: bool,
    picker: bool,
    interrupted: bool,
    displaced: u32,
}

pub(in crate::app) fn after_draw(app: &mut App, player_route: bool, now: u32) -> Option<Frame> {
    // A session can start in Settings during this very turn.
    let session = app.spool.as_ref()?;
    if !observing(session) {
        return None;
    }
    if !session.measurement.checked {
        check_window(app);
    }
    let spool = app.spool.as_mut()?;
    if spool.measurement.hidden || app.surface.window().is_null()
        || !app.window_activity.allow_present(true) || matches!(spool.phase, Phase::Leaving { .. })
    {
        return None;
    }
    let mut drawn = None;
    let (mut active, mut focus_active, mut in_picker) = (false, false, false);
    if player_route && playing(spool) && !app.pages.surface_up() {
        if let Some(player) = crate::app::bridge::player(&app.pages) {
            match player.painted_controls(now) {
                Some(true) => {
                    drawn = Some(focus(player));
                    focus_active = player.shelf_focus_active(now) || player.row.focus_motion_active(now);
                    active = focus_active || player.row.visual_motion_active(now);
                }
                Some(false) => active = true, // backing only, no input owner
                None => {}
            }
        }
    }
    if player_route && playing(spool) && app.pages.surface_up() {
        // The input owner already changed while the outgoing picker fades.
        // Inspect only the front visible surface, after the visible draw.
        if let Some(surface) = app.pages.nav.modals.top() {
            if surface.phase != plx_ui::containers::modal::Phase::Hidden {
                if let Some(page) = surface.entry.inst.as_ref()
                    .and_then(|i| i.screen.as_any())
                    .and_then(|s| s.downcast_ref::<plx_screens::player::overlay::PlayerOverlayScreen>())
                    .filter(|p| p.picker_visible())
                {
                    drawn = page.picker_cursor().map(|(entry, cursor)| Focus::Picker(entry, cursor));
                    in_picker = true;
                    focus_active = page.picker_focus_active();
                    active = surface.motion.picker_motion_active() || focus_active;
                }
            }
        }
    }
    let mut frame = spool.measurement.measured(drawn, active);
    frame.focus = focus_active;
    frame.picker = in_picker;
    Some(frame)
}

pub(in crate::app) fn submitted(app: &mut App, frame: Frame, now: Instant) {
    if let Some(pages) = app.spool.as_mut().and_then(|s| s.pages.as_deref_mut()) {
        deliver(pages, frame, now);
    }
}

fn deliver(pages: &mut dyn Pages, frame: Frame, now: Instant) {
    if frame.interrupted { pages.player_interrupted() }
    if frame.displaced > 0 { pages.player_displaced(frame.displaced) }
    if let Some(at) = frame.input {
        pages.player_direction(at);
    }
    // SDL's void swap and the requested vsync setting provide no measured display period.
    pages.submitted_motion(now, None, frame.active, frame.focus, frame.picker);
}

#[cfg(test)]
mod tests {
    use super::*;
    use plx_machine::machine::Edge;
    use plx_shell_sdl::event::PointerEdge;
    use std::time::Duration;

    #[test]
    fn hide_minimise_and_restore_split_a_run() {
        assert!(visible(0x04 | 0x200));
        for flags in [0, 0x08, 0x04 | 0x08, 0x04 | 0x40] {
            assert!(!visible(flags));
        }
        let mut m = Measurement::default();
        m.admit(Focus::Hud(GroupId(1), 0, 0), Instant::now(), 100);
        plx_base::motion::delivering(100);
        plx_base::motion::moved();
        assert!(m.boundary(true));
        assert!(!m.boundary(true));
        assert!(m.boundary(false));
        assert!(!m.boundary(false));
        assert_eq!(plx_base::motion::take_moves(), (0, None));
        assert_eq!(m.changed(Some(Focus::Hud(GroupId(1), 1, 0)), Some(Instant::now())), None);
    }

    #[test]
    fn only_a_visible_change_consumes_a_direction_as_a_sample() {
        let at = Instant::now();
        let old = Focus::Hud(GroupId(1), 0, 0);
        let new = Focus::Hud(GroupId(1), 1, 0);
        let mut m = Measurement::default();
        for drawn in [None, Some(old)] {
            m.pending = Some(old);
            assert_eq!(m.changed(drawn, Some(at)), None);
            assert_eq!(m.changed(Some(new), Some(at)), None);
        }
        m.pending = Some(old);
        assert_eq!(m.changed(Some(new), Some(at)), Some(at));
        assert_eq!(m.changed(Some(new), Some(at)), None);
    }

    #[test]
    fn only_a_cursor_change_in_the_same_visible_picker_earns_a_sample() {
        use plx_machine::machine::EntryId;
        let at = Instant::now();
        let hud = Focus::Hud(GroupId(7), 2, 0);
        let row = Focus::Picker(EntryId(1), 6);
        let next = Focus::Picker(EntryId(1), 7);
        let mut m = Measurement::default();
        assert!(!m.measured(Some(hud), true).interrupted);
        m.pending = Some(hud);
        let covered = m.measured(Some(row), true);
        assert!(covered.interrupted && covered.input.is_none());
        m.admit(row, at, 100);
        plx_base::motion::delivering(100);
        plx_base::motion::moved();
        let changed = m.measured(Some(next), true);
        assert!(!changed.interrupted && changed.input == Some(at));
        assert!(m.measured(None, true).interrupted);
        assert!(!m.measured(None, false).interrupted);
        m.pending = Some(row);
        assert!(m.measured(Some(Focus::Picker(EntryId(2), 7)), true).input.is_none());
    }

    #[test]
    fn displaced_moves_are_counted_but_blocked_edges_are_not() {
        use plx_machine::machine::EntryId;
        use plx_base::motion::{observe_moves, delivering, moved};
        let at = Instant::now();
        let row = Focus::Picker(EntryId(1), 6);
        let next = Focus::Picker(EntryId(1), 8);
        let mut m = Measurement::default();
        moved(); // disabled
        assert_eq!(m.measured(Some(row), false).displaced, 0);
        observe_moves(at, 100);
        delivering(100);
        m.pending = Some(row);
        let blocked = m.measured(Some(row), false);
        assert!(blocked.input.is_none() && blocked.displaced == 0 && !blocked.interrupted);
        observe_moves(at, 100);
        delivering(100);
        moved();
        m.pending = Some(row);
        let closed = m.measured(None, true);
        assert!(closed.interrupted && closed.input.is_none() && closed.displaced == 1);
        m.measured(Some(row), false);
        observe_moves(at, 100);
        observe_moves(at, 100);
        delivering(100);
        moved();
        delivering(100);
        moved();
        m.pending = Some(row);
        let two = m.measured(Some(next), true);
        assert_eq!(two.input, Some(at));
        assert_eq!(two.displaced, 1);
        assert_eq!(m.measured(Some(next), false).displaced, 0);
    }

    #[test]
    fn only_a_committed_press_can_replace_the_receipt_even_across_tick_wrap() {
        use plx_machine::machine::EntryId;
        use plx_base::motion::{delivering, moved};
        let at = Instant::now();
        let row = Focus::Picker(EntryId(1), 5);
        let next = Focus::Picker(EntryId(1), 6);
        for (blocked, correct) in [(true, at), (false, at + Duration::from_millis(27))] {
            let mut m = Measurement::default();
            let start = u32::MAX - 15;
            m.admit(row, at, start);
            m.admit(row, at + Duration::from_millis(27), 11);
            delivering(start);
            if blocked { moved() }
            delivering(11);
            if !blocked { moved() }
            let frame = m.measured(Some(next), true);
            assert_eq!(frame.input, Some(correct));
            assert_eq!(frame.displaced, 0);
        }
    }

    #[test]
    fn only_a_committed_press_owns_a_submillisecond_receipt() {
        use plx_machine::machine::EntryId;
        use plx_base::motion::{delivering, moved};
        let at = Instant::now();
        let row = Focus::Picker(EntryId(1), 5);
        let next = Focus::Picker(EntryId(1), 6);
        for accepted in 0..3 {
            let mut m = Measurement::default();
            // The input clock is only milliseconds. SDL can deliver more
            // than one fresh direction in a single tick.
            for i in 0..3 { m.admit(row, at + Duration::from_micros(400 * i), 100); }
            for i in 0..3 {
                delivering(100);
                if i == accepted { moved() }
            }
            let frame = m.measured(Some(next), true);
            assert_eq!(frame.input, Some(at + Duration::from_micros(400 * accepted)));
            assert_eq!(frame.displaced, 0);
        }
    }

    #[test]
    fn ambiguous_dispatch_never_uses_a_fallback_receipt() {
        use plx_base::motion::{delivering, moved};
        let at = Instant::now();
        let old = Focus::Hud(GroupId(7), 2, 0);
        let new = Focus::Hud(GroupId(7), 3, 0);
        for (admitted, tick) in [(1, 99), (2, 100), (33, 100)] {
            let mut m = Measurement::default();
            for _ in 0..admitted { m.admit(old, at, 100); }
            delivering(tick);
            moved();
            let frame = m.measured(Some(new), true);
            assert!(frame.input.is_none() && frame.interrupted && frame.displaced == 1);
            m.admit(new, at, 101);
            delivering(101);
            moved();
            assert_eq!(m.measured(Some(old), true).input, Some(at));
        }
    }

    #[test]
    fn idle_and_held_sections_are_not_animation() {
        use plx_appkit::player_hud::{command::Section, motion::HudMotion};
        let mut row = HudMotion::new();
        assert!(!row.visual_motion_active(100));
        row.follow(Section::Chapters.open_bit());
        assert!(row.section_held(Section::Chapters));
        assert!(!row.visual_motion_active(200));
    }

    #[derive(Default)]
    struct Probe {
        interrupted: u32,
        direction: Option<Instant>,
        sample: Option<(Option<Instant>, Instant, Option<Duration>, bool)>,
    }

    impl Pages for Probe {
        fn peer(&mut self) -> Box<dyn spool_handoff::Peer> { unreachable!() }
        fn key(&mut self, _: Key, _: Edge) {}
        fn point(&mut self, _: f32, _: f32, _: PointerEdge) {}
        fn wheel(&mut self, _: bool) {}
        fn tick(&mut self, _: bool) -> bool { false }
        fn draw(&mut self) {}
        fn still(&self) -> Option<plx_media::spool::Still> { None }
        fn settled(&self) -> bool { true }
        fn player_direction(&mut self, at: Instant) { self.direction = Some(at); }
        fn player_interrupted(&mut self) { self.interrupted += 1; }
        fn submitted(&mut self, now: Instant, interval: Option<Duration>, active: bool) {
            self.sample = Some((self.direction.take(), now, interval, active));
        }
    }

    #[test]
    fn departing_backing_interrupts_focus_once_and_keeps_visual_intervals() {
        let mut host = Probe::default();
        let mut m = Measurement { last: Some(Focus::Hud(GroupId(1), 0, 0)), ..Measurement::default() };
        let at = Instant::now();
        for (i, active) in [true, true, false].into_iter().enumerate() {
            let frame = m.measured(None, active);
            assert!(frame.input.is_none() && !frame.focus && !frame.picker);
            assert_eq!(frame.interrupted, i == 0);
            let swap = at + Duration::from_millis(17 * i as u64);
            deliver(&mut host, frame, swap);
            assert_eq!(host.sample, Some((None, swap, None, active)));
            assert_eq!(host.interrupted, 1);
        }
    }

    #[test]
    fn host_defaults_off_and_delivery_preserves_order_and_unknown_cadence() {
        let mut host = Probe::default();
        assert!(!host.measuring());
        let at = Instant::now();
        let swap = at + Duration::from_millis(23);
        deliver(&mut host, Frame { input: Some(at), active: true, focus: false, picker: true, interrupted: false, displaced: 0 }, swap);
        assert_eq!(host.sample, Some((Some(at), swap, None, true)));
        deliver(&mut host, Frame { input: None, active: false, focus: false, picker: false, interrupted: false, displaced: 0 }, swap);
        assert_eq!(host.sample, Some((None, swap, None, false)));
    }
}
