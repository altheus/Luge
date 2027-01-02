//! Passive feedback for a committed hidden jump. No focus, hit target or extra input timer.
use super::*;

const SHOW_MS: u32 = 3_000;

impl PlayerScreen {
    /// Only the time of the last jump is reused. Its requested target is never a landing.
    pub(super) fn timeline(&self, ps: &plx_media::route::PlaybackSession, now: u32) -> Option<(i64, i64)> {
        let (_, at) = self.seek_burst.snapshot()?;
        if now.wrapping_sub(at) >= SHOW_MS || !self.hud.dismissed || !self.web()
            || self.hud_policy != HudPolicy::Normal || self.hud.veiled || self.hud_up(ps, now)
            || self.repair_alert.visible() || self.start.covers() || self.model.covered
            || self.model.menu.is_some() || self.model.stats || self.scrub.is_live()
            || self.pill.is_some() || self.slot.marker().is_some() || plx_media::route::is_live(ps)
            || matches!(self.busy, player_hud::Busy::Readout(..)) {
            return None;
        }
        let duration = plx_media::player::duration_ns(ps)?;
        let position = plx_media::player::playpos_ns(ps)?;
        (duration > 0 && position >= 0 && position < duration).then_some((position, duration))
    }

    pub(super) fn clear_timeline(&mut self) {
        if self.hud.dismissed && self.web() {
            self.seek_burst.reset();
        }
    }
}
