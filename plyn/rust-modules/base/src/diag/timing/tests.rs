use super::*;
use std::cell::Cell;

thread_local! { static TICK: Cell<Option<u64>> = const { Cell::new(Some(0)) }; }
fn now() -> Option<u64> { TICK.get() }
fn at(ms: u64) { TICK.set(Some(ms)); }

#[test]
fn suspend_expiry_clock_failure_and_off_invalidate_outstanding_jobs() {
    at(42);
    let recorder = Timeline::new(now);
    let owner = recorder.enable().unwrap();
    let ticket = recorder.play().unwrap();
    at(42 + DAY - 1);
    assert!(recorder.active());
    at(42 + DAY);
    recorder.mark(ticket, Step::Open);
    assert!(owner.snapshot().is_none());
    assert!(!recorder.active());

    let next = recorder.enable().unwrap();
    drop(owner);
    recorder.mark(ticket, Step::Picture);
    assert!(next.snapshot().unwrap().rows.is_empty());
    let _ = recorder.play();
    TICK.set(None);
    assert!(next.snapshot().is_none());
    assert!(recorder.enable().is_none());
    at(80);
    let final_owner = recorder.enable().unwrap();
    at(79);
    assert!(final_owner.snapshot().is_none());
    at(90);
    drop(recorder.enable().unwrap());
    assert!(!recorder.active());
}

#[test]
fn operations_reject_old_pictures_and_show_each_observed_boundary() {
    at(500);
    let recorder = Timeline::new(now);
    let owner = recorder.enable().unwrap();
    let first = recorder.play().unwrap();
    at(600);
    let next = recorder.retry(first).unwrap();
    recorder.mark(first, Step::Picture);
    at(650);
    recorder.mark(next, Step::Picture);
    at(700);
    let stale = recorder.skip(next).unwrap();
    at(701);
    let seek = recorder.skip(stale).unwrap();
    recorder.mark(stale, Step::Picture);
    for (ms, step) in [(713,Step::Dispatch),(721,Step::Closing),(758,Step::Closed),
        (820,Step::Source),(885,Step::Key),(961,Step::Prime),(994,Step::Picture)] {
        at(ms);
        recorder.mark(seek, step);
    }
    recorder.mark(seek, Step::Picture);
    let snapshot = owner.snapshot().unwrap();
    let picture: Vec<_> = snapshot.rows.iter().filter(|x| x.step == Step::Picture).collect();
    assert_eq!(picture.len(), 2);
    assert_eq!(picture[0].ticket.attempt, 2);
    assert_eq!(snapshot.rows.iter().filter(|x| x.step == Step::Superseded).count(), 1);
    let times: Vec<_> = snapshot.rows.iter().filter(|x| x.ticket == seek).map(|x| x.ms).collect();
    assert_eq!(times,[201,213,221,258,320,385,461,494]);
    assert_eq!(times.windows(2).map(|w| w[1]-w[0]).sum::<u32>(),293);
}

#[test]
fn bounded_ring_accounts_for_overflow_and_busy_writers() {
    at(0);
    let recorder = Timeline::new(now);
    let owner = recorder.enable().unwrap();
    let job = recorder.play().unwrap();
    let busy = recorder.state.lock().unwrap();
    recorder.mark(job, Step::Open);
    drop(busy);
    for _ in 0..LIMIT { recorder.play().unwrap(); }
    let snapshot = owner.snapshot().unwrap();
    assert_eq!(snapshot.rows.len(), LIMIT);
    assert_eq!(snapshot.lost, snapshot.rows.last().unwrap().seq - LIMIT as u32 + 1);
    assert!(snapshot.rows.len()*std::mem::size_of::<Record>() <= 128*1024);
}

#[test]
fn retiring_an_order_invalidates_its_physical_source_and_old_callbacks() {
    at(0);
    let timeline = Timeline::new(now);
    let owner = timeline.enable().unwrap();
    let first = owner.play().unwrap();
    timeline.bind(first, (1, 1));
    assert_eq!(timeline.capture((1, 1)), Some(first));
    timeline.mark(first, Step::Stop);
    assert_eq!(timeline.capture((1, 1)), None);
    let next = timeline.retry(first).unwrap();
    assert_eq!(next.play, first.play);
    assert_eq!(next.attempt, 2);
    timeline.bind(next, (1, 2));
    timeline.bind(first, (1, 1));
    timeline.mark(first, Step::Picture);
    assert_eq!(timeline.capture((1, 1)), None);
    assert_eq!(timeline.capture((1, 2)), Some(next));
    assert_eq!(owner.snapshot().unwrap().rows.last().unwrap().step, Step::Intent);
}

#[test]
fn only_the_dispatched_seek_can_cross_a_reload() {
    at(0);
    let timeline = Timeline::new(now);
    let owner = timeline.enable().unwrap();
    let play = owner.play().unwrap();
    let source = (24, 6);
    timeline.bind(play, source);
    timeline.mark(play, Step::Picture);
    timeline.seek((23, 6), 41);
    assert_eq!(timeline.capture(source), Some(play));
    timeline.seek(source, 41);
    let cancelled = timeline.dispatch(source, 41, false).unwrap();
    timeline.seek(source, 42);
    assert!(timeline.dispatch(source, 41, true).is_none());
    let skip = timeline.dispatch(source, 42, true).unwrap();
    assert!(timeline.capture(source).is_none());
    timeline.mark(cancelled, Step::Picture);
    timeline.mark(skip, Step::Closed);
    timeline.bind(play, (24, 7));
    assert_eq!(timeline.capture((24, 7)), Some(skip));
    timeline.mark(skip, Step::Picture);
    timeline.mark(play, Step::Stop);
    assert!(timeline.capture((24, 7)).is_none());
    let snapshot = owner.snapshot().unwrap();
    let steps = |ticket| snapshot.rows.iter().filter(|r| r.ticket == ticket).map(|r| r.step).collect::<Vec<_>>();
    assert_eq!(steps(cancelled), [Step::Intent, Step::Dispatch, Step::InPlace, Step::Superseded]);
    assert_eq!(steps(skip), [Step::Intent, Step::Dispatch, Step::Closing, Step::Closed, Step::Picture, Step::Stop]);
    assert_eq!(timeline.retry(play).unwrap().attempt, 2);
}

#[test]
fn report_requires_adjacent_evidence_and_never_uses_an_old_picture() {
    use Step::*;
    at(0);
    let recorder = Timeline::new(now);
    let owner = recorder.enable().unwrap();
    let first = owner.play().unwrap();
    for (ms, step) in [(12, Request), (25, Answer),
        (31, Choice { copy: 1, copies: 1, reason: Reason::OnlyCopy }), (40, Route),
        (45, Open), (105, Prime), (231, Picture)] {
        at(ms);
        recorder.mark(first, step);
    }
    let report = || owner.snapshot().unwrap().report();
    let value = |name| report().into_iter().find(|r| r.0 == name).unwrap().1;
    assert_eq!(value("Play to picture"), "231 ms");
    assert_eq!(value("Selection"), "Choose 6 ms · Route 9 ms");
    assert_eq!(value("Player"), "Load 5 ms · Fill 60 ms · Show 126 ms");
    assert!(value("Copy").ends_with("L3-C07"));
    at(240);
    let skip = recorder.skip(first).unwrap();
    for (ms, step) in [(244, Dispatch), (247, Closing), (272, Closed), (289, Source),
        (324, Key), (368, Prime), (392, Picture)] {
        at(ms);
        recorder.mark(skip, step);
    }
    assert_eq!(value("Last skip"), "152 ms");
    assert_eq!(value("Reload"), "Close 25 ms · Load 17 ms");
    assert_eq!(value("Find"), "35 ms");
    assert_eq!(value("Landing"), "Refill 44 ms · Show 24 ms");
    let retry = recorder.retry(first).unwrap();
    recorder.mark(retry, Refused(Reason::MissingAudio));
    assert_eq!(value("Play to picture"), "Unknown · L3-U01");
    assert!(value("Refused").ends_with("L3-A01"));
    assert!(!report().iter().any(|r| r.0 == "Last skip"));
}

#[test]
fn non_seek_reload_keeps_future_skips_and_rejects_late_generations() {
    at(0);
    let timeline = Timeline::new(now);
    let owner = timeline.enable().unwrap();
    let play = owner.play().unwrap();
    timeline.bind(play, (4, 1));
    timeline.mark(play, Step::Picture);
    timeline.seek((4, 1), 1);
    let first = timeline.dispatch((4, 1), 1, false).unwrap();
    timeline.mark(first, Step::Picture);

    // Recovery can prepare another transaction without a Seek dispatch.
    // Generation two was superseded before its bind reached the timeline.
    timeline.bind(play, (5, 3));
    assert_eq!(timeline.capture((5, 3)), Some(first));
    timeline.bind(play, (4, 2));
    assert!(timeline.capture((4, 2)).is_none());
    timeline.seek((5, 3), 2);
    let second = timeline.dispatch((5, 3), 2, true).unwrap();
    assert_eq!(second.op, 2);
    // Even while no source is active, an old bind must not occupy the gap.
    timeline.bind(play, (5, 3));
    assert!(timeline.capture((5, 3)).is_none());
    timeline.bind(play, (5, 4));
    timeline.bind(play, (5, 3));
    assert_eq!(timeline.capture((5, 4)), Some(second));
    timeline.mark(first, Step::Picture);
    timeline.mark(second, Step::Picture);
    assert_eq!(owner.snapshot().unwrap().rows.last().unwrap().ticket, second);
}
