//! Lifetime of one explicit shelf switch. Engine owns the origin and binds
//! each increasing key to the destination order before reporting its attempt.
use plx_media::route::RouteStartAttempt;

const START_MS: u32 = 60_000;
const OFFER_MS: u32 = 30_000;

#[derive(Default)]
pub(super) struct ReturnTitle {
    // Keep the high-water mark even after dismissal or a successful return.
    key: u64,
    phase: Phase,
}

#[derive(Default, Clone, Copy)]
enum Phase {
    #[default]
    Idle,
    Starting { since: u32, attempt: Option<RouteStartAttempt> },
    Offered { since: u32, attempt: RouteStartAttempt, visible: bool },
    Held(RouteStartAttempt),
}

impl ReturnTitle {
    pub(super) fn arm(&mut self, now: u32, key: u64) {
        if key > self.key {
            self.key = key;
            self.phase = Phase::Starting { since: now, attempt: None };
        }
    }

    pub(super) fn mounted(&mut self, key: u64, attempt: RouteStartAttempt) {
        if key == self.key {
            if let Phase::Starting { attempt: slot @ None, .. } = &mut self.phase {
                *slot = Some(attempt);
            }
        }
    }

    pub(super) fn picture(&mut self, now: u32, key: u64, attempt: RouteStartAttempt) {
        let Phase::Starting { since, attempt: Some(bound) } = self.phase else { return };
        if key == self.key && bound == attempt {
            self.phase = if now.wrapping_sub(since) < START_MS {
                Phase::Offered { since: now, attempt, visible: false }
            } else {
                Phase::Idle
            };
        }
    }

    // Advance before applying a visibility edge. An opening press at the
    // deadline cannot turn a hidden, expired offer into a continuously held one.
    fn advance(&mut self, now: u32) {
        self.phase = match self.phase {
            Phase::Starting { since, .. } if now.wrapping_sub(since) >= START_MS => Phase::Idle,
            Phase::Offered { since, attempt, visible } if now.wrapping_sub(since) >= OFFER_MS => {
                if visible { Phase::Held(attempt) } else { Phase::Idle }
            }
            phase => phase,
        };
    }

    pub(super) fn controls(&mut self, now: u32, visible: bool) {
        self.advance(now);
        match &mut self.phase {
            Phase::Offered { visible: was, .. } => *was = visible,
            Phase::Held(_) if !visible => self.clear(),
            _ => {}
        }
    }

    pub(super) fn live(&mut self, now: u32) -> Option<u64> {
        self.advance(now);
        matches!(self.phase, Phase::Offered { .. } | Phase::Held(_)).then_some(self.key)
    }

    pub(super) fn available(&mut self, now: u32, attempt: RouteStartAttempt) -> Option<u64> {
        let key = self.live(now)?;
        match self.phase {
            Phase::Offered { attempt: bound, .. } | Phase::Held(bound) if bound == attempt => Some(key),
            _ => None,
        }
    }

    pub(super) fn consume(&mut self, now: u32, key: u64, attempt: RouteStartAttempt) -> bool {
        if self.available(now, attempt) != Some(key) {
            return false;
        }
        self.clear();
        true
    }

    pub(super) fn clear(&mut self) {
        self.phase = Phase::Idle;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const B: RouteStartAttempt = RouteStartAttempt::fixture_n(2);
    const C: RouteStartAttempt = RouteStartAttempt::fixture_n(3);

    fn started() -> ReturnTitle {
        let mut offer = ReturnTitle::default();
        offer.arm(0, 1);
        offer.mounted(1, B);
        offer.picture(100, 1, B);
        offer
    }

    #[test]
    fn only_the_first_matching_mounted_picture_starts_the_window() {
        let mut offer = ReturnTitle::default();
        offer.arm(0, 1);
        offer.picture(10, 1, B);
        offer.mounted(2, C);
        offer.mounted(1, B);
        offer.mounted(1, C);
        offer.picture(20, 1, C);
        offer.picture(30, 2, B);
        assert_eq!(offer.live(59_998), None);
        offer.picture(59_999, 1, B);
        offer.picture(60_500, 1, B);
        assert_eq!(offer.available(89_998, B), Some(1));
        assert_eq!(offer.live(89_999), None);
    }

    #[test]
    fn late_start_cannot_be_rescued_by_refresh_or_mount() {
        for delay in [60_000, 60_001] {
            let mut offer = ReturnTitle::default();
            offer.arm(0, 1);
            offer.mounted(1, B);
            offer.arm(59_999, 1);
            offer.picture(delay, 1, B);
            offer.arm(delay, 1);
            offer.mounted(1, B);
            offer.picture(delay, 1, B);
            assert_eq!(offer.available(delay, B), None);
        }
    }

    #[test]
    fn only_continuously_visible_controls_hold_an_expired_offer() {
        let mut offer = started();
        offer.controls(500, true);
        offer.controls(1_000, false);
        assert_eq!(offer.live(30_098), Some(1));
        offer.controls(30_099, true);
        assert_eq!(offer.available(30_100, B), Some(1));
        offer.controls(90_000, true);
        assert_eq!(offer.available(90_000, B), Some(1));
        offer.controls(90_000, false);
        offer.controls(90_000, true);
        assert!(!offer.consume(90_000, 1, B));
    }

    #[test]
    fn reopening_at_or_after_expiry_cannot_revive_a_hidden_offer() {
        for now in [30_100, 30_101] {
            let mut offer = started();
            offer.controls(29_000, true);
            offer.controls(30_099, false);
            offer.controls(now, true);
            assert_eq!(offer.available(now, B), None);
        }
    }

    #[test]
    fn next_switch_replaces_the_destination_and_return_is_single_use() {
        let mut offer = started();
        assert_eq!(offer.live(30_000), Some(1)); // Engine can retain A.
        offer.arm(30_000, 2);
        offer.mounted(2, C);
        offer.picture(30_001, 1, B);
        assert_eq!(offer.live(30_001), None);
        offer.picture(30_010, 2, C);
        offer.arm(30_011, 1);
        assert!(!offer.consume(30_011, 1, B));
        assert!(!offer.consume(30_011, 1, C));
        assert!(!offer.consume(30_011, 2, B));
        assert!(offer.consume(60_009, 2, C));
        assert!(!offer.consume(60_009, 2, C));
        assert_eq!(offer.available(60_009, B), None);
    }

    #[test]
    fn cancellation_fences_old_keys_even_before_the_picture() {
        let mut offer = ReturnTitle::default();
        for key in [0, 1, 2] {
            offer.arm(0, key);
            offer.mounted(key, B);
            offer.clear();
            offer.arm(10, key);
            offer.mounted(key, B);
            offer.picture(20, key, B);
            assert_eq!(offer.live(20), None);
        }
    }

    #[cfg(all(feature = "sim", feature = "play-feed"))]
    #[test]
    fn mounted_transport_hide_and_reopen_retire_the_held_key() {
        use crate::app::{bridge, run::{lifecycle_rig_support, return_controls_visible}};
        let _serial = plx_base::testlock::serial();
        let mut app = lifecycle_rig_support::app();
        assert!(!return_controls_visible(&app, 0));
        bridge::nav_push(&mut app.pages, plx_screens::registry::AppArg::Player);
        lifecycle_rig_support::frame(&mut app, 16);
        let mut offer = started();
        let hud = &mut bridge::player_mut(&mut app.pages).unwrap().hud;
        hud.extend(100, 60_000);
        hud.dismissed = false;
        offer.controls(100, return_controls_visible(&app, 100));
        assert_eq!(offer.live(30_100), Some(1));
        bridge::player_mut(&mut app.pages).unwrap().hud.hide(false);
        offer.controls(30_101, return_controls_visible(&app, 30_101));
        bridge::player_mut(&mut app.pages).unwrap().hud.dismissed = false;
        assert!(return_controls_visible(&app, 30_102));
        offer.controls(30_102, return_controls_visible(&app, 30_102));
        assert_eq!(offer.live(30_102), None);
    }

    #[test]
    fn frame_clock_rollover_preserves_both_boundaries() {
        let mut offer = ReturnTitle::default();
        offer.arm(u32::MAX - 59_997, 1);
        offer.mounted(1, B);
        offer.picture(1, 1, B);
        assert_eq!(offer.live(30_000), Some(1));
        assert_eq!(offer.live(30_001), None);
    }
}
