//! A grant lives only in this runtime. Neither a saved switch nor a remote
//! request creates one. The primary profile proof follows the login lifetime.
use super::{Session, Ui};
use plx_base::diag::timing::{Snapshot, Ticket, TIMELINE};

impl Ui {
    pub(crate) fn debug_owner(&self, who: &Session) -> bool {
        #[cfg(feature = "player")]
        { self.lossless().primary(self, who) }
        #[cfg(not(feature = "player"))]
        { let _ = who; false }
    }

    pub(crate) fn end_debug(&self) { self.0.debug.take(); }

    pub(crate) fn start_debug(&self, who: &Session) {
        self.end_debug();
        if self.debug_owner(who) { self.0.debug.replace(TIMELINE.enable()); }
    }

    /// Called by the owner after draining callbacks. The idle path reads
    /// only the local Option, never the account store or the clock.
    pub(crate) fn debug_expired(&self) -> bool {
        let ended = self.0.debug.borrow().as_ref().is_some_and(|grant| !grant.active());
        if ended { self.end_debug(); }
        ended
    }

    pub(crate) fn debug_active(&self) -> bool {
        if self.0.debug.borrow().is_none() { return false }
        if self.session().is_ok_and(|who| self.debug_owner(&who))
            && self.0.debug.borrow().as_ref().is_some_and(|grant| grant.active()) {
            return true;
        }
        self.end_debug();
        false
    }

    pub(crate) fn debug_snapshot(&self) -> Option<Snapshot> {
        if !self.debug_active() { return None }
        self.0.debug.borrow().as_ref()?.snapshot()
    }

    pub(crate) fn debug_play(&self) -> Option<Ticket> {
        if !self.debug_active() { return None }
        self.0.debug.borrow().as_ref()?.play()
    }
}
