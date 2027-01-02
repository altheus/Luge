use super::{mount_next, shelf_fixture, PlaybackState, ShelfView};
use crate::host::{ShelfKind, ShelfPick, ShelfReply, ShelfRequest, ShelfRow};
use plx_media::route::RouteStartAttempt as Attempt;
use std::sync::Arc;

fn row() -> ShelfRow {
    ShelfRow { key: 6, main: "Next".into(), sub: String::new() }
}

#[test]
fn detached_back_cancels_pending_open_and_select_and_preserves_a_newer_visit() {
    let _serial = plx_base::testlock::serial();
    let (app, mut spool, handle, input) = shelf_fixture();
    let detached = handle.clone();
    let attempt = Attempt::fixture();
    assert!(handle.open(Attempt::fixture_n(2)).is_none());
    let first = detached.open(attempt).unwrap();
    assert!(handle.open(attempt).is_none());
    handle.cancel(first);
    spool.shelf_tick(&app);
    assert!(input.try_recv().is_err());
    let id = detached.open(attempt).unwrap();
    spool.shelf_tick(&app);
    let ShelfRequest::Open { permit, reply, .. } = input.try_recv().unwrap() else { panic!() };
    assert!(reply.try_send(ShelfReply::Ready { id, kind: ShelfKind::Episodes, revision: 3, rows: vec![row()] }).is_ok());
    spool.shelf_tick(&app);
    let ShelfView::Ready { revision, rows, .. } = handle.view(id) else { panic!() };
    assert_eq!(revision, 3);
    for _ in 0..60 {
        spool.shelf_tick(&app);
        let ShelfView::Ready { rows: current, .. } = detached.view(id) else { panic!() };
        assert!(Arc::ptr_eq(&rows, &current));
    }
    let pick = ShelfPick { id, revision, key: rows[0].key };
    assert!(!detached.select(ShelfPick { id: first, ..pick }));
    assert!(!detached.select(ShelfPick { revision: 9, ..pick }));
    assert!(detached.select(pick));
    assert!(!handle.select(pick));
    detached.cancel(id);
    assert!(!permit.claim());
    assert!(input.try_recv().is_err());
    let new = handle.open(attempt).unwrap();
    detached.cancel(id);
    assert!(!detached.select(pick));
    spool.shelf_tick(&app);
    assert!(matches!(input.try_recv(), Ok(ShelfRequest::Cancel(old)) if old == id));
    assert!(matches!(input.try_recv(), Ok(ShelfRequest::Open { id: got, .. }) if got == new));
    assert!(input.try_recv().is_err());
    assert!(matches!(handle.view(id), ShelfView::Retired));
}

#[test]
fn detached_terminal_answers_survive_revocation_and_retry_uses_a_fresh_visit() {
    let _serial = plx_base::testlock::serial();
    for empty in [true, false] {
        let (app, mut spool, handle, input) = shelf_fixture();
        let id = handle.open(Attempt::fixture()).unwrap();
        spool.shelf_tick(&app);
        let ShelfRequest::Open { permit, reply, .. } = input.try_recv().unwrap() else { panic!() };
        if empty {
            assert!(reply.try_send(ShelfReply::Empty(id, ShelfKind::Episodes)).is_ok());
        } else {
            assert!(reply.try_send(ShelfReply::Ready { id, kind: ShelfKind::Episodes, revision: 3, rows: vec![row()] }).is_ok());
            spool.shelf_tick(&app);
            let pick = ShelfPick { id, revision: 3, key: 6 };
            assert!(handle.select(pick));
            spool.shelf_tick(&app);
            assert!(matches!(input.try_recv(), Ok(ShelfRequest::Select(p)) if p == pick));
            assert!(reply.try_send(ShelfReply::Refused(id, ShelfKind::Episodes)).is_ok());
        }
        permit.revoke();
        drop(reply);
        for _ in 0..3 {
            spool.shelf_tick(&app);
            assert!(matches!((empty, handle.view(id)), (true, ShelfView::Empty(ShelfKind::Episodes)) | (false, ShelfView::Refused(ShelfKind::Episodes))));
        }
        handle.cancel(id);
        let retry = handle.open(Attempt::fixture()).unwrap();
        assert_ne!(retry.visit, id.visit);
        assert!(matches!(handle.view(id), ShelfView::Retired));
        assert!(matches!(handle.view(retry), ShelfView::Opening));
        spool.shelf_tick(&app);
        assert!(matches!(input.try_recv(), Ok(ShelfRequest::Cancel(old)) if old == id));
        assert!(matches!(input.try_recv(), Ok(ShelfRequest::Open { id: got, .. }) if got == retry));
    }
}

#[test]
fn detached_drain_rechecks_mount_and_rejects_stale_or_oversized_replies() {
    let _serial = plx_base::testlock::serial();
    for case in 0..6 {
        let (mut app, mut spool, handle, input) = shelf_fixture();
        let id = handle.open(Attempt::fixture()).unwrap();
        if case < 2 {
            let order = if case == 0 { "b" } else { "a" };
            let attempt = if case == 0 { Attempt::fixture() } else { Attempt::fixture_n(2) };
            mount_next(&mut spool, &mut app.player.session, order, attempt, PlaybackState::Paused);
            spool.shelf_tick(&app);
            assert!(input.try_recv().is_err());
        } else {
            spool.shelf_tick(&app);
            let ShelfRequest::Open { permit, reply, .. } = input.try_recv().unwrap() else { panic!() };
            let other = crate::host::ShelfId { request: 2, ..id };
            let answer = match case {
                2 => ShelfReply::Refused(other, ShelfKind::Episodes),
                3 => ShelfReply::Empty(other, ShelfKind::Episodes),
                4 => ShelfReply::Ready { id, kind: ShelfKind::Episodes, revision: 3, rows: vec![row(), row()] },
                _ => ShelfReply::Ready { id, kind: ShelfKind::Episodes, revision: 3, rows: vec![row()] },
            };
            assert!(reply.try_send(answer).is_ok());
            spool.shelf_tick(&app);
            if case == 5 {
                assert!(handle.select(ShelfPick { id, revision: 3, key: 6 }));
                mount_next(&mut spool, &mut app.player.session, "b", Attempt::fixture(), PlaybackState::Paused);
                spool.shelf_tick(&app);
            }
            assert!(!permit.claim());
            assert!(matches!(input.try_recv(), Ok(ShelfRequest::Cancel(old)) if old == id));
            assert!(input.try_recv().is_err());
        }
        assert!(matches!(handle.view(id), ShelfView::Retired));
    }
}

#[test]
fn detached_unhook_and_failed_submission_retire_without_another_request() {
    let _serial = plx_base::testlock::serial();
    let (app, mut spool, handle, input) = shelf_fixture();
    let id = handle.open(Attempt::fixture()).unwrap();
    spool.shelf_tick(&app);
    let ShelfRequest::Open { permit, .. } = input.try_recv().unwrap() else { panic!() };
    drop(handle);
    spool.shelf_tick(&app);
    assert!(!permit.claim());
    assert!(matches!(input.try_recv(), Ok(ShelfRequest::Cancel(old)) if old == id));
    drop(input);
    let fresh = spool.shelf_input();
    spool.shelf_tick(&app);
    let retry = fresh.open(Attempt::fixture()).unwrap();
    spool.shelf_tick(&app);
    assert!(matches!(fresh.view(retry), ShelfView::Retired));
}

#[test]
fn detached_membership_is_exact_even_for_noncontiguous_keys_and_repeat() {
    let _serial = plx_base::testlock::serial();
    for size in [0, 2, 10, 11] {
        let (app, mut spool, handle, input) = shelf_fixture();
        let id = handle.open(Attempt::fixture()).unwrap();
        spool.shelf_tick(&app);
        let ShelfRequest::Open { reply, permit, .. } = input.try_recv().unwrap() else { panic!() };
        let rows = (0..size).map(|i| ShelfRow { key: 12 + i * 7, ..row() }).collect();
        assert!(reply.try_send(ShelfReply::Ready { id, kind: ShelfKind::Episodes, revision: 5, rows }).is_ok());
        spool.shelf_tick(&app);
        if matches!(size, 0 | 11) {
            assert!(matches!(handle.view(id), ShelfView::Retired));
            assert!(!permit.live());
            continue
        }
        let ShelfView::Ready { revision, rows, .. } = handle.view(id) else { panic!() };
        for _ in 0..600 {
            spool.shelf_tick(&app);
            let ShelfView::Ready { rows: same, .. } = handle.view(id) else { panic!() };
            assert!(Arc::ptr_eq(&rows, &same));
        }
        assert!(input.try_recv().is_err());
        let pick = ShelfPick { id, revision, key: rows.last().unwrap().key };
        assert!(!handle.select(ShelfPick { key: size, ..pick }));
        assert!(!handle.select(ShelfPick { revision: 4, ..pick }));
        assert!(handle.select(pick));
        assert!(!handle.select(pick));
        spool.shelf_tick(&app);
        assert!(matches!(input.try_recv(), Ok(ShelfRequest::Select(got)) if got == pick));
        assert!(reply.try_send(ShelfReply::Refused(id, ShelfKind::Episodes)).is_ok());
        spool.shelf_tick(&app);
        assert!(matches!(handle.view(id), ShelfView::Refused(ShelfKind::Episodes)));
        assert!(input.try_recv().is_err());
        assert_eq!(plx_media::player::state(&app.player.session), PlaybackState::Paused);
    }
}

#[test]
fn detached_rejects_an_invalid_row_anywhere_in_the_list() {
    let _serial = plx_base::testlock::serial();
    for invalid in [row(), ShelfRow { key: 0, ..row() }, ShelfRow { key: 8, main: " ".into(), sub: String::new() }] {
        let (app, mut spool, handle, input) = shelf_fixture();
        let id = handle.open(Attempt::fixture()).unwrap();
        spool.shelf_tick(&app);
        let ShelfRequest::Open { reply, permit, .. } = input.try_recv().unwrap() else { panic!() };
        assert!(reply.try_send(ShelfReply::Ready { id, kind: ShelfKind::Episodes, revision: 5, rows: vec![row(), invalid] }).is_ok());
        spool.shelf_tick(&app);
        assert!(matches!(handle.view(id), ShelfView::Retired));
        assert!(!permit.live());
    }
}

#[test]
fn detached_availability_tracks_attempt_order_and_owner_before_drain() {
    let _serial = plx_base::testlock::serial();
    let (mut app, mut spool, handle, input) = shelf_fixture();
    let attempt = Attempt::fixture();
    assert_eq!(handle.available(), Some((attempt, ShelfKind::Episodes)));
    let old = handle.open(attempt).unwrap();
    mount_next(&mut spool, &mut app.player.session, "b", attempt, PlaybackState::Paused);
    spool.shelf_tick(&app);
    assert_eq!(handle.available(), None);
    assert!(handle.open(attempt).is_none());
    assert!(matches!(handle.view(old), ShelfView::Retired));
    assert!(input.try_recv().is_err());
    let new = Attempt::fixture_n(2);
    mount_next(&mut spool, &mut app.player.session, "a", new, PlaybackState::Playing);
    spool.shelf_tick(&app);
    assert_eq!(handle.available(), Some((new, ShelfKind::Episodes)));
    assert!(handle.open(attempt).is_none());
    let id = handle.open(new).unwrap();
    spool.shelf_tick(&app);
    let ShelfRequest::Open { permit, .. } = input.try_recv().unwrap() else { panic!() };
    let pages = spool.pages.take();
    spool.shelf_tick(&app);
    assert!(handle.available().is_none() && !permit.live());
    assert!(matches!(handle.view(id), ShelfView::Retired));
    spool.pages = pages;
    spool.shelf_tick(&app);
    assert_eq!(handle.available(), Some((new, ShelfKind::Episodes)));
    drop(spool);
    assert!(handle.available().is_none());
}

#[test]
fn detached_movie_without_neighbours_can_open_on_deck_but_cannot_advance() {
    let _serial = plx_base::testlock::serial();
    let (mut app, mut spool, handle, input) = shelf_fixture();
    let attempt = Attempt::fixture_n(2);
    let ps = &mut app.player.session;
    mount_next(&mut spool, ps, "movie", attempt, PlaybackState::Paused);
    spool.order.as_mut().unwrap().next = None;
    plx_media::route::seed_queue_for_test(ps, "movie", vec![
        plx_plex::plex::QueueRow { rk: "movie".into(), ..Default::default() },
    ], None);
    assert!(!spool.can_confirm_next(ps, attempt));
    spool.shelf_tick(&app);
    assert_eq!(handle.available(), Some((attempt, ShelfKind::OnDeck)));
    assert!(handle.open(Attempt::fixture()).is_none());
    let id = handle.open(attempt).unwrap();
    spool.shelf_tick(&app);
    let ShelfRequest::Open { kind: ShelfKind::OnDeck, permit, reply, .. } = input.try_recv().unwrap() else { panic!() };
    let rows = (1..=12).map(|key| ShelfRow { key, ..row() }).collect();
    assert!(reply.try_send(ShelfReply::Ready { id, kind: ShelfKind::OnDeck, revision: 1, rows }).is_ok());
    spool.shelf_tick(&app);
    assert!(matches!(handle.view(id), ShelfView::Ready { kind: ShelfKind::OnDeck, rows, .. } if rows.len() == 12));
    assert!(handle.select(ShelfPick { id, revision: 1, key: 12 }));
    spool.report.id = "other".into();
    spool.shelf_tick(&app);
    assert!(!permit.live() && handle.available().is_none());
    assert!(matches!(input.try_recv(), Ok(ShelfRequest::Cancel(got)) if got == id));
    assert!(input.try_recv().is_err());
}
