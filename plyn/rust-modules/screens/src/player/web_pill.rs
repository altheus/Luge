//! **Spool's skip pill on the page**: when there is one, who has the focus, and what the remote does to it, as in the
//! web player (`PlayerScreen.tsx`'s `pill`). The app offers a part in the row's place ([`ControlSlot::Skip`]); in this
//! look the row holds it only while the pill has the focus, and the buttons at any other time.
use super::*;
use player_hud::web_pill::Pill;

impl PlayerScreen {
    pub(super) fn pill_held(&self) -> bool {
        self.pill.is_some_and(|pill| pill.held) && matches!(self.slot, ControlSlot::Skip(_))
    }

    /// Nothing but the pill is on the picture.
    pub(super) fn pill_alone(&self) -> bool {
        self.pill.is_some_and(|pill| pill.alone)
    }

    /// What the row holds, for what the app offers now.
    pub(super) fn pill_slot(&mut self, slot: ControlSlot, ps: &plx_media::route::PlaybackSession, now: u32) -> ControlSlot {
        if !self.web() {
            return slot;
        }
        match slot {
            ControlSlot::Skip(prompt) if !self.pill.is_some_and(|pill| pill.is_for(prompt)) => {
                let busy = self.hud.sections.any() || self.model.covered || self.scrub.is_live();
                // behind the start screen the controls may be up already, and not seen
                let alone = !busy && !self.hud.veiled && !self.hud.visible(ps, now, self.model.paused);
                self.pill = Some(Pill::new(prompt, !busy, alone));
            }
            ControlSlot::Skip(_) => {}
            // the app offers nothing while the film stands still or seeks, and the pill waits with it
            ControlSlot::Discs(_) if !self.model.advancing
                && self.pill.is_some_and(|pill| !pill.taken && pill.covers(self.model.playpos_ns)) => {}
            _ => self.pill = None,
        }
        match (self.pill, slot) {
            (Some(pill), _) if pill.held => ControlSlot::Skip(pill.prompt),
            (Some(_), ControlSlot::Skip(_)) => ControlSlot::Discs(self.model.controls),
            _ => slot,
        }
    }

    /// The focus goes to the pill.
    pub(super) fn hold_pill<H: AppLike>(&mut self, alone: bool, now: u32, fx: &mut Effects<'_, H>) {
        let Some(pill) = &mut self.pill else { return };
        (pill.held, pill.alone) = (true, alone);
        self.slot = ControlSlot::Skip(pill.prompt);
        self.hud.was_standin = true;
        self.hud.last_offer = self.slot.offer();
        self.hud.nav = HudNav { focus: GROUP_ROW, btn: 0, ..HudNav::HOME };
        self.scrub.cancel();
        self.hud.dismissed = false;
        self.hud.extend(now, input::HUD_LINGER_MS);
        Self::repair_focus(fx, GROUP_ROW);
        self.publish();
    }

    /// The focus goes from it to the button it rests on, or to the bar. The pill stays.
    fn leave_pill<H: AppLike>(&mut self, to_bar: bool, fx: &mut Effects<'_, H>) {
        if let Some(pill) = &mut self.pill {
            (pill.held, pill.alone) = (false, false);
        }
        self.slot = ControlSlot::Discs(self.model.controls);
        self.hud.was_standin = false;
        self.hud.nav = if to_bar { HudNav { focus: GROUP_SCRUB, ..HudNav::HOME } } else { self.home_nav() };
        Self::repair_focus(fx, self.hud.nav.focus);
    }

    /// The controls go, now.
    fn drop_controls(&mut self) {
        self.hud.until = 0;
        self.publish();
    }

    pub(super) fn step_pill<H: AppLike>(&mut self, ps: &plx_media::route::PlaybackSession, tick: plx_machine::machine::Tick, fx: &mut Effects<'_, H>) {
        // behind the start screen nothing is seen of it, and its time waits
        if self.hud.veiled {
            return;
        }
        let paused = self.model.paused;
        let Some(pill) = self.pill.as_mut().filter(|pill| !pill.taken) else { return };
        let ran_out = !paused && pill.tick(tick.dt_us);
        // a pause brings the controls
        pill.alone &= !paused;
        let pill = *pill;
        if ran_out && pill.held {
            self.leave_pill(!pill.alone, fx);
            if pill.alone {
                self.drop_controls();
            }
        } else if pill.alone {
            self.hud.extend(tick.ms, input::HUD_LINGER_MS);
        } else if pill.timed() && !self.hud.sections.any() && !self.model.covered && !self.hud.visible(ps, tick.ms, paused) {
            // the controls went before its time did
            self.hold_pill(true, tick.ms, fx);
        } else if pill.held && !self.hud.visible(ps, tick.ms, paused) {
            self.leave_pill(false, fx);
        }
    }

    /// `None`: the key means what it always does.
    pub(super) fn pill_key<H: AppLike>(&mut self, ps: &plx_media::route::PlaybackSession, key: consts::Key, edge: Edge, now: u32,
        interval: plx_plex::plex::session::SkipInterval, fx: &mut Effects<'_, H>) -> Option<Handled> {
        let pill = self.pill.filter(|pill| !pill.taken && !self.hud.sections.any())?;
        let down = edge == Edge::Down;
        match key {
            consts::Key::Back if down && pill.timed() && !self.scrub.is_live() => {
                self.pill = None;
                self.dismiss_offer(pill.prompt.marker, now, fx);
                if pill.alone {
                    self.hud.nav = self.home_nav();
                    self.drop_controls();
                }
            }
            // without a time it leaves Back alone
            consts::Key::Back if down && pill.held => {
                self.leave_pill(false, fx);
                return None;
            }
            _ if !self.pill_held() => return None,
            consts::Key::Down if down => {
                self.leave_pill(false, fx);
                self.hud.extend(now, input::HUD_LINGER_MS);
                self.publish();
            }
            consts::Key::Up | consts::Key::Down => {}
            consts::Key::Left { .. } | consts::Key::Right { .. } => {
                if down {
                    let step = player_hud::skip_step_ns(matches!(key, consts::Key::Right { .. }), interval);
                    let forward = matches!(key, consts::Key::Right { .. });
                    if let Some(target) = self.jump_by(ps, if forward { step } else { -step }, true, now) {
                        Self::ask(fx, PlayerReq::CommitSeek(target));
                    }
                }
            }
            _ => return None,
        }
        Some(Handled::Yes)
    }

    /// The pointer went over the controls: they are there for it, and can be clicked. Over the pill the focus stays.
    pub(super) fn pill_pointer<H: AppLike>(&mut self, y: f32, fx: &mut Effects<'_, H>) {
        if let Some(pill) = &mut self.pill {
            pill.alone = false;
        }
        if self.pill_held() && y > player_hud::web_pill::STOP.y + player_hud::web_pill::STOP.h {
            self.leave_pill(false, fx);
        }
    }

    /// True when the click was on the pill, which it presses.
    pub(super) fn pill_click<H: AppLike>(&mut self, ps: &plx_media::route::PlaybackSession, measure: &dyn plx_machine::machine::Measure,
        (x, y): (f32, f32), now: u32, fx: &mut Effects<'_, H>) -> bool {
        let shown = self.hud_drawn(ps, now) && !self.hud.sections.any() && !self.model.covered && !player_hud::readout_owns_frame(self.busy);
        let Some(pill) = self.pill.filter(|pill| shown && !pill.taken && {
            let r = pill.rect(measure);
            (r.x..r.x + r.w).contains(&x) && (r.y..r.y + r.h).contains(&y)
        }) else { return false };
        self.hold_pill(pill.alone, now, fx);
        self.row_pressed(Some(player_hud::control_elem(0)), now, fx);
        true
    }
}
