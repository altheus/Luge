//! Local playback controls belong to one mounted film. No target, queue ACK or
//! spinner transition is sufficient evidence for the return action.
use crate::route::PlaybackSession;
use plx_playback_contract::{AttemptId, CommandId};
pub use spool_handoff::SleepChoice;
use spool_handoff::{Event, SleepMenu};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UndoReceipt {
    pub playback: u32,
    pub epoch: u32,
    pub from_ns: i64,
    pub auto_intro: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SleepState {
    /// Opaque token for this exact menu revision. Keep it with the displayed action.
    pub playback: u32,
    pub choice: SleepChoice,
    pub can_end_episode: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Witness {
    Feed { epoch: u32, abandoned: u32 },
    Uri(CommandId),
    UriPosition,
    UriLanded(Instant),
}

struct Seek {
    attempt: AttemptId,
    witness: Witness,
    // Preserve the first origin across consecutive relative jumps only.
    prior: Option<i64>,
    offer: Option<UndoReceipt>,
}

pub(super) struct Controls {
    playback: u32,
    epoch: u32,
    solo: bool,
    seek: Option<Seek>,
    timer: Option<(u32, SleepMenu)>,
}

fn attempt(ps: &PlaybackSession) -> Option<AttemptId> {
    ps.attempt_view().attempt().map(|a| a.contract_id())
}

fn next_token() -> u32 {
    static NEXT: AtomicU32 = AtomicU32::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

impl Controls {
    pub(super) fn new(timer: Option<SleepMenu>) -> Self {
        Self { playback: next_token(), epoch: 0, solo: false, seek: None, timer: timer.map(|m| (next_token(), m)) }
    }

    fn begin(&mut self, attempt: AttemptId, witness: Witness) {
        let prior = self.seek.take().filter(|s| s.attempt == attempt)
            .and_then(|s| s.offer).filter(|r| !r.auto_intro).map(|r| r.from_ns);
        self.epoch = self.epoch.wrapping_add(1);
        self.seek = self.solo.then_some(Seek { attempt, witness, prior, offer: None });
    }

    fn note(&mut self, from_ns: Option<i64>, continued: bool, auto_intro: bool) {
        let Some(seek) = &mut self.seek else { return };
        // The input burst may outlive an interruption or a change of room. Never
        // substitute a later, possibly speculative position for a missing origin.
        let origin = if continued { seek.prior } else { from_ns };
        seek.offer = origin.filter(|ns| *ns >= 0).map(|from_ns| UndoReceipt {
            playback: self.playback, epoch: self.epoch, from_ns, auto_intro,
        });
    }

    fn receipt(&self, ps: &PlaybackSession, now: Instant) -> Option<UndoReceipt> {
        let seek = self.seek.as_ref()?;
        let facts = ps.attempt_view().facts();
        if attempt(ps)? != seek.attempt || ps.finished || crate::route::failure(ps).is_some()
            || facts.ended == Some(true) || facts.runtime_failure.is_some() { return None }
        let landed = match seek.witness {
            Witness::UriLanded(at) => at,
            Witness::Feed { epoch, abandoned } => {
                let read = ps.readout();
                let (picture, at) = read.raw().seek_picture?;
                if picture != epoch || read.seek_epoch() != epoch || read.seeks_abandoned() != abandoned
                    || read.raw().seek_landed_epoch != epoch { return None }
                at
            }
            _ => return None,
        };
        if now.checked_duration_since(landed)? >= Duration::from_secs(10) { return None }
        seek.offer
    }
}

fn current<T>(f: impl FnOnce(&mut Controls) -> Option<T>) -> Option<T> {
    if !super::on() { return None }
    let mut film = super::film();
    f(&mut film.as_mut().filter(|film| !film.closed)?.controls)
}

pub fn solo_playback(solo: bool) {
    current(|c| {
        c.solo = solo;
        if !solo { c.seek = None; }
        Some(())
    });
}

pub(crate) fn feed_seek(ps: &PlaybackSession) {
    current(|c| {
        c.begin(attempt(ps)?, Witness::Feed {
            epoch: ps.readout().seek_epoch(), abandoned: ps.readout().seeks_abandoned(),
        });
        Some(())
    });
}

pub(crate) fn uri_seek(attempt: AttemptId, command: CommandId) {
    current(|c| { c.begin(attempt, Witness::Uri(command)); Some(()) });
}

pub(crate) fn uri_landing(attempt: AttemptId, command: Option<CommandId>, positioned: bool) {
    current(|c| {
        let seek = c.seek.as_mut()?;
        if seek.attempt == attempt && seek.witness == command.map_or(Witness::UriPosition, Witness::Uri) {
            seek.witness = if positioned { Witness::UriLanded(Instant::now()) } else { Witness::UriPosition };
        }
        Some(())
    });
}

pub(crate) fn cancel_undo() {
    current(|c| { c.seek = None; Some(()) });
}

/// Compare around dispatch. Only a new local request advances this token.
pub fn undo_epoch(ps: &PlaybackSession) -> u32 {
    current(|c| { attempt(ps)?; Some(c.epoch) }).unwrap_or(0)
}

pub fn note_jump(ps: &PlaybackSession, from_ns: Option<i64>, continued: bool) {
    current(|c| {
        if c.seek.as_ref()?.attempt == attempt(ps)? { c.note(from_ns, continued, false); }
        Some(())
    });
}

pub fn note_auto_intro(ps: &PlaybackSession, start_ns: i64) {
    current(|c| {
        if c.seek.as_ref()?.attempt == attempt(ps)? { c.note(Some(start_ns), false, true); }
        Some(())
    });
}

pub fn undo_receipt(ps: &PlaybackSession) -> Option<UndoReceipt> {
    current(|c| c.receipt(ps, Instant::now()))
}

/// Call after rechecking room permission. An obsolete action cannot consume a newer offer.
pub fn take_undo(ps: &PlaybackSession, playback: u32, epoch: u32) -> Option<UndoReceipt> {
    current(|c| {
        let receipt = c.receipt(ps, Instant::now())?;
        if (receipt.playback, receipt.epoch) != (playback, epoch) { return None }
        c.seek = None;
        Some(receipt)
    })
}

// Keep the token check and the revision used to address the host under one film lock.
fn with_timer<T>(ps: &PlaybackSession, read: impl FnOnce(&str, u32, SleepMenu) -> Option<T>) -> Option<T> {
    attempt(ps)?;
    if !super::on() || ps.finished || crate::route::failure(ps).is_some() { return None }
    let film = super::film();
    let film = film.as_ref().filter(|f| !f.closed)?;
    let (token, menu) = film.controls.timer?;
    read(&film.id, token, menu)
}

/// Only the host's confirmed selection. A local press cannot move the check mark.
pub fn sleep_state(ps: &PlaybackSession) -> Option<SleepState> {
    with_timer(ps, |_, playback, menu| {
        Some(SleepState { playback, choice: menu.choice, can_end_episode: menu.can_end_episode })
    })
}

pub fn sleep_press(ps: &PlaybackSession, order: &str, playback: u32, choice: SleepChoice) -> Option<Event> {
    with_timer(ps, |id, token, menu| {
        if id != order || token != playback || !choice.allowed(menu.can_end_episode) { return None }
        Some(Event::SetSleep { order_id: id.to_owned(), revision: menu.revision, choice })
    })
}

pub fn sleep_changed(order: &str, menu: SleepMenu, auto_next: bool) -> bool {
    let mut film = super::film();
    let Some(film) = film.as_mut().filter(|f| !f.closed && f.id == order) else { return false };
    let Some((_, old)) = film.controls.timer else { return false };
    if old.revision.checked_add(1) != Some(menu.revision) || old.can_end_episode != menu.can_end_episode
        || !menu.choice.allowed(menu.can_end_episode) { return false }
    film.controls.timer = Some((next_token(), menu));
    if let Some(next) = &mut film.up_next { next.auto = auto_next; }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::player::{attempt_view::Backend, readout::ReadoutEvent};
    use plx_playback_contract::feed::FeedRaw;

    fn start() -> PlaybackSession {
        let mut ps = PlaybackSession::IDLE;
        ps.begin_attempt_view(crate::route::RouteStartAttempt::fixture(), Backend::Feed);
        super::super::open(&super::super::announced("one".into(), Default::default(), vec![]));
        solo_playback(true);
        ps
    }

    fn seek(ps: &mut PlaybackSession) {
        ps.step_readout(ReadoutEvent::SeekRequested { target_ns: 500, display_ns: 500 });
        feed_seek(ps);
        ps.step_readout(ReadoutEvent::SeekTaken);
    }

    fn picture(ps: &mut PlaybackSession, epoch: u32, at: Instant) {
        ps.step_readout(ReadoutEvent::FactsIngested(FeedRaw {
            seek_landed_epoch: ps.readout().seek_epoch(), seek_picture: Some((epoch, at)), ..FeedRaw::IDLE
        }));
    }

    #[test]
    fn only_a_matching_picture_returns_the_first_origin_once() {
        let _lock = plx_base::testlock::serial();
        let _on = super::super::OnForTest::new();
        let mut ps = start();
        seek(&mut ps);
        note_jump(&ps, Some(100), false);
        seek(&mut ps);
        note_jump(&ps, Some(200), true);
        let at = Instant::now();
        picture(&mut ps, 1, at);
        assert!(undo_receipt(&ps).is_none());
        picture(&mut ps, 2, at);
        let receipt = undo_receipt(&ps).unwrap();
        assert_eq!(receipt.from_ns, 100);
        assert!(!receipt.auto_intro);
        assert!(take_undo(&ps, receipt.playback, receipt.epoch - 1).is_none());
        assert!(take_undo(&ps, receipt.playback + 1, receipt.epoch).is_none());
        assert_eq!(take_undo(&ps, receipt.playback, receipt.epoch), Some(receipt));
        assert!(take_undo(&ps, receipt.playback, receipt.epoch).is_none());
    }

    #[test]
    fn intro_expires_from_landing_and_cannot_cross_room_or_playback_changes() {
        let _lock = plx_base::testlock::serial();
        let _on = super::super::OnForTest::new();
        let mut ps = start();
        seek(&mut ps);
        note_auto_intro(&ps, 57);
        let at = Instant::now();
        picture(&mut ps, 1, at);
        let receipt = current(|c| c.receipt(&ps, at + Duration::from_millis(9999))).unwrap();
        assert_eq!((receipt.from_ns, receipt.auto_intro), (57, true));
        assert!(current(|c| c.receipt(&ps, at + Duration::from_secs(10))).is_none());
        solo_playback(false);
        solo_playback(true);
        assert!(undo_receipt(&ps).is_none());
        seek(&mut ps);
        note_jump(&ps, None, false);
        picture(&mut ps, 2, at);
        assert!(undo_receipt(&ps).is_none());
        seek(&mut ps);
        note_jump(&ps, Some(90), false);
        ps.step_readout(ReadoutEvent::SeekAbandoned);
        picture(&mut ps, 3, at);
        assert!(undo_receipt(&ps).is_none());
        seek(&mut ps);
        note_jump(&ps, Some(400), false);
        picture(&mut ps, 4, at);
        assert!(undo_receipt(&ps).is_some());
        super::super::open(&super::super::announced("two".into(), Default::default(), vec![]));
        assert!(undo_receipt(&ps).is_none());
    }

    #[test]
    fn uri_only_accepts_the_matching_attempt_and_command_and_rejects_stale_positions() {
        let _lock = plx_base::testlock::serial();
        let _on = super::super::OnForTest::new();
        let mut ps = start();
        ps.begin_attempt_view(crate::route::RouteStartAttempt::fixture(), Backend::Uri);
        let id = attempt(&ps).unwrap();
        let old = CommandId::for_test(1);
        let new = CommandId::for_test(2);
        uri_seek(id, old);
        note_jump(&ps, Some(41), false);
        uri_seek(id, new);
        note_jump(&ps, Some(42), true);
        uri_landing(id, Some(old), true);
        uri_landing(AttemptId::new(1, 2), Some(new), true);
        uri_landing(id, None, true);
        assert!(undo_receipt(&ps).is_none());
        uri_landing(id, Some(new), true);
        assert_eq!(undo_receipt(&ps).unwrap().from_ns, 41);
        uri_seek(id, CommandId::for_test(3)); // an unrelated scrub
        assert!(undo_receipt(&ps).is_none());
        uri_seek(id, CommandId::for_test(4));
        note_auto_intro(&ps, 57);
        cancel_undo();
        uri_landing(id, Some(CommandId::for_test(4)), true);
        assert!(undo_receipt(&ps).is_none());
    }

    #[test]
    fn timer_waits_for_current_order_confirmation() {
        let _lock = plx_base::testlock::serial();
        let _on = super::super::OnForTest::new();
        let ps = start();
        assert!(sleep_state(&ps).is_none());
        let mut order = super::super::announced("one".into(), Default::default(), vec![]);
        order.sleep = Some(SleepMenu { revision: 0, choice: SleepChoice::Off, can_end_episode: false });
        super::super::open(&order);
        let before = sleep_state(&ps).unwrap();
        let choice = SleepChoice::Minutes(5);
        assert!(sleep_press(&ps, "one", before.playback, SleepChoice::EndOfEpisode).is_none());
        assert!(sleep_press(&ps, "one", before.playback, choice).is_some());
        assert_eq!(sleep_state(&ps), Some(before));
        let menu = SleepMenu { revision: 1, choice, can_end_episode: false };
        assert!(!sleep_changed("old", menu, false));
        assert!(sleep_changed("one", menu, false));
        assert!(!sleep_changed("one", menu, false));
        assert_eq!(sleep_state(&ps).unwrap().choice, choice);
        super::super::open(&order);
        assert!(sleep_press(&ps, "one", before.playback, choice).is_none());
    }

    #[test]
    fn returning_to_off_does_not_revive_an_old_timer_press_or_change_the_jump_receipt() {
        let _lock = plx_base::testlock::serial();
        let _on = super::super::OnForTest::new();
        let mut ps = start();
        let mut order = super::super::announced("one".into(), Default::default(), vec![]);
        let off = SleepMenu { revision: 0, choice: SleepChoice::Off, can_end_episode: false };
        order.sleep = Some(off);
        super::super::open(&order);
        solo_playback(true);
        seek(&mut ps);
        note_jump(&ps, Some(41), false);
        picture(&mut ps, 1, Instant::now());
        let jump = undo_receipt(&ps).unwrap();

        let initial = sleep_state(&ps).unwrap();
        let five = SleepMenu { revision: 1, choice: SleepChoice::Minutes(5), ..off };
        assert!(sleep_changed("one", five, false));
        let active = sleep_state(&ps).unwrap();
        assert!(sleep_changed("one", SleepMenu { revision: 2, ..off }, false));
        let fresh = sleep_state(&ps).unwrap();
        assert_eq!(initial.choice, fresh.choice);
        let press = |state: SleepState| sleep_press(&ps, "one", state.playback, five.choice);
        assert!(press(initial).is_none());
        assert!(press(active).is_none());
        assert!(!sleep_changed("one", five, false));
        assert!(!sleep_changed("one", SleepMenu { revision: 4, ..five }, false));
        assert!(!sleep_changed("one", SleepMenu { revision: 3, choice: SleepChoice::EndOfEpisode, ..off }, false));
        assert!(!sleep_changed("old", SleepMenu { revision: 3, ..five }, false));
        assert_eq!(sleep_state(&ps), Some(fresh));
        assert_eq!(press(fresh), Some(Event::SetSleep { order_id: order.id, revision: 2, choice: five.choice }));
        assert_eq!(take_undo(&ps, jump.playback, jump.epoch), Some(jump));
    }
}
