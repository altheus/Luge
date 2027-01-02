//! A single drawing-thread visit. The detached adapter shares no state with another Spool.
use super::{App, Pages, Spool};
use crate::host::{ShelfId, ShelfKind, ShelfPermit, ShelfPick, ShelfReply, ShelfRequest, ShelfRow};
use plx_media::route::RouteStartAttempt;
use std::{cell::RefCell, rc::{Rc, Weak}, sync::{
    Arc, atomic::{AtomicU64, Ordering}, mpsc::{sync_channel, Receiver, SyncSender, TryRecvError},
}};

pub(in crate::app) enum ShelfView {
    Opening,
    Ready { kind: ShelfKind, revision: u64, rows: Arc<[ShelfRow]> },
    Preparing,
    Committing,
    Empty(ShelfKind),
    Refused(ShelfKind),
    Retired,
}

enum Phase {
    Open(SyncSender<ShelfReply>),
    Opening,
    Ready(u64, Arc<[ShelfRow]>),
    Select(ShelfPick),
    Preparing(ShelfPick),
    Committing,
    Empty,
    Refused,
}

struct Visit {
    id: ShelfId,
    kind: ShelfKind,
    returning: Option<u64>,
    permit: ShelfPermit,
    replies: Receiver<ShelfReply>,
    phase: Phase,
}

impl Drop for Visit {
    fn drop(&mut self) { self.permit.revoke(); }
}

#[derive(Default)]
pub(super) struct Slot {
    mount: Option<(RouteStartAttempt, Option<ShelfKind>, String)>,
    // The destination is known only after Core accepts a switch. Keep the two
    // observed instants so a late publication cannot restart either deadline.
    switched: Option<(u64, u32, ShelfKind)>,
    source: Option<(u64, ShelfKind)>,
    pub(super) picture: Option<(RouteStartAttempt, u32)>,
    offer: Option<(RouteStartAttempt, u64, Arc<str>)>,
    visit: Option<Visit>,
    cancel: Option<ShelfId>,
}

impl Slot {
    fn retire(&mut self) {
        if let Some(v) = self.visit.take() {
            v.permit.revoke();
            // An undelivered Open never acquired host state. Preserve any older cancellation.
            if !matches!(v.phase, Phase::Open(_)) { self.cancel = Some(v.id); }
        }
    }

    fn flush_cancel(&mut self, pages: Option<&dyn Pages>) {
        if let (Some(id), Some(pages)) = (self.cancel.take(), pages) {
            pages.shelf(ShelfRequest::Cancel(id));
        }
    }
}

/// Held by the app while Spool is detached. A screen only needs the ID and display data.
#[derive(Clone)]
pub(in crate::app) struct ShelfInput(Weak<RefCell<Slot>>);

impl ShelfInput {
    /// Last confirmed mount. Open and the drain both check the actual attempt.
    pub(in crate::app) fn available(&self) -> Option<(RouteStartAttempt, ShelfKind)> {
        self.0.upgrade()?.borrow().mount.as_ref().and_then(|(attempt, kind, _)| Some((*attempt, (*kind)?)))
    }

    pub(in crate::app) fn open(&self, attempt: RouteStartAttempt) -> Option<ShelfId> {
        self.begin(attempt, None)
    }

    pub(in crate::app) fn return_offer(&self) -> Option<(RouteStartAttempt, u64, Arc<str>)> {
        self.0.upgrade()?.borrow().offer.clone()
    }

    // The status overlay remembers the switch source. It must not publish
    // that source as a new picker on the destination.
    pub(in crate::app) fn return_source(&self, key: u64) -> Option<ShelfKind> {
        self.0.upgrade()?.borrow().source.filter(|s| s.0 == key).map(|s| s.1)
    }

    pub(in crate::app) fn return_to(&self, attempt: RouteStartAttempt, key: u64) -> Option<ShelfId> {
        let (bound, current, _) = self.return_offer()?;
        if bound != attempt || current != key { return None }
        self.begin(attempt, Some(key))
    }

    fn begin(&self, attempt: RouteStartAttempt, returning: Option<u64>) -> Option<ShelfId> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let (current, kind) = if let Some(key) = returning {
            (attempt, self.return_source(key)?)
        } else { self.available()? };
        if current != attempt { return None }
        let owner = self.0.upgrade()?;
        let mut slot = owner.borrow_mut();
        if slot.visit.is_some() { return None }
        let visit = NEXT.try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1)).ok()?;
        let id = ShelfId { visit, request: 1 };
        let (reply, replies) = sync_channel(1);
        slot.visit = Some(Visit { id, kind, returning, permit: ShelfPermit::default(), replies, phase: Phase::Open(reply) });
        Some(id)
    }

    pub(in crate::app) fn select(&self, pick: ShelfPick) -> bool {
        let Some(owner) = self.0.upgrade() else { return false };
        let mut slot = owner.borrow_mut();
        let Some(v) = slot.visit.as_mut().filter(|v| v.id == pick.id && v.permit.live()) else { return false };
        let Phase::Ready(revision, rows) = &v.phase else { return false };
        if *revision != pick.revision || !rows.iter().any(|row| row.key == pick.key) { return false }
        v.phase = Phase::Select(pick);
        true
    }

    pub(in crate::app) fn cancel(&self, id: ShelfId) {
        let Some(owner) = self.0.upgrade() else { return };
        let mut slot = owner.borrow_mut();
        if slot.visit.as_ref().is_some_and(|v| v.id == id) { slot.retire(); }
    }

    pub(in crate::app) fn view(&self, id: ShelfId) -> ShelfView {
        let Some(owner) = self.0.upgrade() else { return ShelfView::Retired };
        let slot = owner.borrow();
        let Some(v) = slot.visit.as_ref().filter(|v| v.id == id) else { return ShelfView::Retired };
        match &v.phase {
            Phase::Open(_) if v.returning.is_some() => ShelfView::Preparing,
            Phase::Open(_) | Phase::Opening => ShelfView::Opening,
            Phase::Ready(revision, rows) if v.permit.live() =>
                ShelfView::Ready { kind: v.kind, revision: *revision, rows: rows.clone() },
            Phase::Ready(..) => ShelfView::Retired,
            Phase::Select(_) | Phase::Preparing(_) => ShelfView::Preparing,
            Phase::Committing => ShelfView::Committing,
            Phase::Empty => ShelfView::Empty(v.kind),
            Phase::Refused => ShelfView::Refused(v.kind),
        }
    }
}

// Check once on receipt. Ready frames only clone the shared slice.
fn valid_rows(kind: ShelfKind, rows: &[ShelfRow]) -> bool {
    (1..=kind.limit()).contains(&rows.len()) && rows.iter().enumerate().all(|(i, row)| {
        row.key != 0 && (!row.main.trim().is_empty() || !row.sub.trim().is_empty())
            && !rows[..i].iter().any(|prior| prior.key == row.key)
    })
}

impl Visit {
    fn drain(&mut self, pages: &dyn Pages, order: &str,
        commit: impl FnOnce(ShelfPick, Option<u64>) -> bool) -> bool {
        let id = self.id;
        let live = self.permit.live();
        match &self.phase {
            Phase::Open(reply) if self.returning.is_some() => {
                let key = self.returning.unwrap();
                if !live || !pages.shelf(ShelfRequest::Return {
                    id, key, order: order.to_owned(), permit: self.permit.clone(), reply: reply.clone(),
                }) { return false }
                self.phase = Phase::Preparing(ShelfPick { id, revision: id.visit, key: 1 });
            }
            Phase::Open(reply) => {
                if !live || !pages.shelf(ShelfRequest::Open {
                    id, kind: self.kind, order: order.to_owned(), permit: self.permit.clone(), reply: reply.clone(),
                }) { return false }
                self.phase = Phase::Opening;
            }
            Phase::Select(pick) => {
                if !live || !pages.shelf(ShelfRequest::Select(*pick)) { return false }
                self.phase = Phase::Preparing(*pick);
            }
            Phase::Empty | Phase::Refused => return true,
            _ => {}
        }
        // Play sends Refused before dropping its permit. Observe the channel before
        // retiring a revoked visit, but never accept live data from a revoked host.
        let accepts = |kind| kind == self.kind || (self.kind == ShelfKind::Episodes && matches!(self.phase, Phase::Opening));
        match self.replies.try_recv() {
            Ok(ShelfReply::Empty(got, kind)) if got == id && accepts(kind) && matches!(self.phase, Phase::Opening) => {
                self.kind = kind;
                self.permit.revoke();
                self.phase = Phase::Empty;
            }
            Ok(ShelfReply::Refused(got, kind)) if got == id && accepts(kind) && matches!(self.phase, Phase::Opening | Phase::Preparing(_)) => {
                self.kind = kind;
                self.permit.revoke();
                self.phase = Phase::Refused;
            }
            Ok(ShelfReply::Ready { id: got, kind, revision, rows })
                if got == id && matches!(self.phase, Phase::Opening) && self.permit.live()
                    && accepts(kind) && valid_rows(kind, &rows) => {
                self.kind = kind;
                self.phase = Phase::Ready(revision, rows.into());
            }
            Ok(ShelfReply::Prepared(pick)) if matches!(self.phase, Phase::Preparing(p) if p == pick)
                && self.permit.live() && commit(pick, self.returning) => {
                self.phase = Phase::Committing;
            }
            Err(TryRecvError::Empty) => return live,
            _ => return false,
        }
        true
    }
}

// Read the actual attempt at Prepared. Report.at_ms may still be a requested
// start or a stale pre-seek sample. Never make up a zero when the clock is absent.
fn confirmed_position(app: &App) -> Option<u64> {
    let ps = &app.player.session;
    if !app.window_activity.allow_present(true) || plx_media::player::seen_frame(ps) != Some(true) { return None }
    let readout = ps.readout();
    if plx_media::player::seek_pending(ps).is_some() || readout.unconfirmed_seek_target().is_some() { return None }
    if readout.seek_display_ns().is_some()
        && (readout.raw().frames == 0 || readout.raw().seek_landed_epoch != readout.seek_epoch()) { return None }
    u64::try_from(plx_media::player::observed_position_ns(ps)?).ok().map(|ns| ns / 1_000_000)
}

impl Spool {
    pub(in crate::app) fn shelf_input(&self) -> ShelfInput { ShelfInput(Rc::downgrade(&self.shelf)) }

    pub(super) fn retire_shelf(&mut self) {
        let mut slot = self.shelf.borrow_mut();
        slot.mount = None;
        slot.offer = None;
        slot.retire();
        slot.flush_cancel(self.pages.as_deref());
    }

    pub(super) fn shelf_tick(&mut self, app: &App) {
        // An unconnected picker should do no route or queue work.
        if Rc::weak_count(&self.shelf) == 0 {
            if self.shelf.borrow().mount.is_some() { self.retire_shelf(); }
            return
        }
        let order = &self.report.id;
        let Some((pages, attempt)) = self.pages.as_deref().zip(app.player.session.attempt_view().attempt())
            .filter(|(p, a)| self.report.wish.is_none() && self.live_attempt(&app.player.session, *a)
                && !p.grouped(order) && app.runtime.watch_party.driver.seat() == crate::app::watch_party::Seat::Alone)
        else {
            self.retire_shelf();
            return
        };
        let kind = pages.shelf_available(order);
        let back = pages.return_offer(order);
        if kind.is_none() && back.is_none() { self.retire_shelf(); return }
        let mut slot = self.shelf.borrow_mut();
        if !slot.mount.as_ref().is_some_and(|(a, k, o)| *a == attempt && *k == kind && o == order) {
            slot.retire();
            slot.mount = Some((attempt, kind, order.clone()));
        }
        slot.flush_cancel(Some(pages));
        let now = super::super::clock::now();
        slot.offer = back.and_then(|(key, label)| {
            if let (Some((pending, started, source)), Some((bound, picture))) = (slot.switched, slot.picture) {
                if pending == key && bound == attempt {
                    slot.switched = None;
                    slot.source = Some((key, source));
                    self.return_title.arm(started, key);
                    self.return_title.mounted(key, attempt);
                    self.return_title.picture(picture, key, attempt);
                }
            }
            (self.return_title.available(now, attempt) == Some(key)).then_some((attempt, key, label))
        });
        let Some(mut visit) = slot.visit.take() else { return };
        let current = visit.returning.is_none_or(|key| slot.offer.as_ref().is_some_and(|o| o.1 == key)
            || matches!(visit.phase, Phase::Committing | Phase::Refused));
        let source = visit.kind;
        let keep = current && visit.drain(pages, order, |pick, returning| {
            let retain = self.return_title.available(now, attempt);
            if returning.is_some_and(|key| Some(key) != retain) { return false }
            let position_ms = confirmed_position(app);
            if !pages.shelf(ShelfRequest::Commit { pick, position_ms, retain }) { return false }
            if let Some(key) = returning {
                self.return_title.consume(now, key, attempt);
                slot.offer = None;
            } else {
                slot.switched = Some((pick.id.visit, now, source));
            }
            true
        });
        slot.visit = Some(visit);
        if !keep { slot.retire(); slot.flush_cancel(Some(pages)); }
    }
}
