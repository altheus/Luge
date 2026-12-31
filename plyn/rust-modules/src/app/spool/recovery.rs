//! The host owns the outage and its retry budget. The player owns the
//! foreground and accepts input only for the offer it actually displayed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recovery {
    pub run: u64,
    /// The order that failed, unchanged across replacement and retry.
    pub origin: String,
    pub order: String,
    pub generation: String,
    pub exhausted: bool,
}

// A terminal failure can release the plane before the host receives the
// event. Bind to the first response for this order, then follow that outage.
// The host sends its offer and the replacement on different channels.
struct Gap {
    origin: String,
    // None while a new Play has arrived ahead of the first host status.
    artwork: Option<String>,
    owner: Option<(u64, String)>,
    retry_requested: bool,
    waiting_for_frame: bool,
}

impl Gap {
    fn follows(&mut self, order: &str, host: Option<&Recovery>) -> bool {
        let Some(host) = host else {
            // Acknowledging Started ends the host's retry budget. The
            // optional simulator decoder may still owe its first image.
            if self.waiting_for_frame { return self.artwork.as_deref() == Some(order) }
            // Once acknowledged, absence means an explicit clear. Before
            // that, never paint over an unrelated order while waiting.
            if self.owner.is_some() { return false }
            if self.origin != order { self.artwork = None; }
            return true;
        };
        if host.origin != self.origin { return false }
        if let Some((run, generation)) = &mut self.owner {
            if *run != host.run { return false }
            if *generation != host.generation {
                if !self.retry_requested { return false }
                self.retry_requested = false;
                generation.clone_from(&host.generation);
            }
        } else {
            self.owner = Some((host.run, host.generation.clone()));
        }
        if host.order == order && self.artwork.as_deref() != Some(order) {
            self.artwork = Some(order.to_owned());
        }
        true
    }
}

#[derive(Default)]
pub(super) struct Overlay {
    // Only the offer for the active order can accept input.
    pub current: Option<Recovery>,
    gap: Option<Gap>,
    pressed: bool,
    sent: bool,
}

impl Overlay {
    pub fn update(&mut self, order: &str, host: Option<&Recovery>) -> bool {
        let host = host.filter(|r| !r.order.is_empty() && !r.generation.is_empty());
        let next = host.filter(|r| r.order == order);
        let covered = self.covers();
        self.gap.take_if(|gap| !gap.follows(order, host));
        if self.current.as_ref() == next { return covered != self.covers() }
        self.current = next.cloned();
        self.pressed = false;
        self.sent = false;
        true
    }

    pub(super) fn observe(&mut self, report: &super::Report, event: &super::Event) {
        use super::{Event, Failure};
        if let Event::Failed { order_id, why: Failure::Network, renewal_rejected: false, .. } = event {
            if report.started && order_id == &report.id { self.lost_picture(order_id); }
        }
    }

    fn lost_picture(&mut self, order: &str) {
        if order.is_empty() { return }
        let owner = self.current.as_ref().filter(|r| r.order == order).map(|r| (r.run, r.generation.clone()));
        self.gap = Some(Gap { origin: order.to_owned(), artwork: Some(order.to_owned()), owner, retry_requested: false, waiting_for_frame: false });
    }

    pub fn covers(&self) -> bool { self.artwork_order().is_some() }

    pub fn artwork_order(&self) -> Option<&str> {
        self.gap.as_ref()?.artwork.as_deref()
    }

    pub fn waiting_for_frame(&self) -> bool {
        self.gap.as_ref().is_some_and(|gap| gap.waiting_for_frame)
    }

    /// The report belongs to the active order. A fast replacement can
    /// start before its matching offer arrives.
    pub fn picture(&mut self, order: &str, reveal: bool) -> bool {
        let Some(gap) = &mut self.gap else { return false };
        if gap.artwork.as_deref() != Some(order) && self.current.is_some() { return false }
        if !reveal && gap.artwork.as_deref() == Some(order) {
            gap.waiting_for_frame = true;
            return false;
        }
        self.gap = None;
        true
    }

    pub fn retry(&mut self) -> Option<&Recovery> {
        let current = self.current.as_ref().filter(|r| r.exhausted && !self.sent)?;
        self.sent = true;
        if let Some(gap) = &mut self.gap { gap.retry_requested = true; }
        Some(current)
    }

    pub fn pointer(&mut self, inside: bool, down: bool) -> bool {
        let pressed = self.pressed;
        self.pressed = down && inside;
        !down && pressed && inside
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_lost_picture_covers_the_gap_through_a_matching_replacement() {
        let mut overlay = Overlay::default();
        let mut offer = Recovery { run: 3, origin: "film".into(), order: "film".into(), generation: "one".into(), exhausted: false };
        overlay.update("film", Some(&offer));
        assert!(!overlay.covers(), "a live decoder keeps its picture");
        overlay.update("film", None);
        overlay.lost_picture("film");
        overlay.update("film", None);
        assert!(overlay.covers(), "the host has not seen the failure yet");
        overlay.update("film", Some(&offer));
        offer.exhausted = true;
        overlay.update("film", Some(&offer));
        assert!(overlay.covers());
        assert_eq!(overlay.retry(), Some(&offer));
        offer.generation = "retry".into();
        offer.exhausted = false;
        overlay.update("film", Some(&offer));
        offer.order = "replacement".into();
        overlay.update("replacement", Some(&offer));
        overlay.picture("film", true);
        assert!(overlay.covers(), "an old picture cannot clear a new order");
        overlay.picture("replacement", true);
        assert!(!overlay.covers());
    }

    #[test]
    fn a_clock_acknowledgement_cannot_expose_an_empty_simulator_plane() {
        let offer = Recovery { run: 3, origin: "film".into(), order: "next".into(), generation: "one".into(), exhausted: false };
        for cancel in [true, false] {
            let mut overlay = Overlay::default();
            overlay.lost_picture("film");
            overlay.update("next", Some(&offer));
            assert!(!overlay.picture("next", false));
            overlay.update("next", None);
            assert!(overlay.waiting_for_frame() && overlay.covers());
            assert!(overlay.current.is_none());
            if cancel {
                overlay.update("other", None);
            } else {
                assert!(overlay.picture("next", true));
            }
            assert!(!overlay.covers());
        }
    }

    #[test]
    fn both_refused_renewal_and_decoder_failure_cover_only_after_a_picture() {
        use super::super::{Failure, Report, Seen};
        for started in [false, true] {
            for renewal in [false, true] {
                let mut overlay = Overlay::default();
                let mut report = Report { id: "film".into(), started, ..Report::default() };
                let event = if renewal {
                    report.fail(Failure::Network, "No link".into(), false, None, None).unwrap()
                } else {
                    let seen = Seen { failure: Some((Failure::Network, "Lost".into())), ..Seen::default() };
                    report.frame(1, &seen).pop().unwrap()
                };
                overlay.observe(&report, &event);
                assert_eq!(overlay.covers(), started);
                assert!(report.fail(Failure::Network, "Again".into(), false, None, None).is_none());
                let mut other = Overlay::default();
                report.id = "new".into();
                other.observe(&report, &event);
                assert!(!other.covers());
            }
        }
    }

    #[test]
    fn a_replacement_and_its_offer_can_arrive_in_either_order() {
        let old = Recovery { run: 3, origin: "film".into(), order: "film".into(), generation: "one".into(), exhausted: false };
        let new = Recovery { order: "next".into(), ..old.clone() };
        for (order, offer) in [("film", &new), ("next", &old)] {
            let mut overlay = Overlay::default();
            overlay.lost_picture("film");
            overlay.update("film", Some(&old));
            overlay.update(order, Some(offer));
            assert!(overlay.covers(), "lost while waiting for {order}");
            assert!(overlay.current.is_none(), "unmatched offers are never actionable");
            overlay.update("next", Some(&new));
            assert!(overlay.covers());
            assert_eq!(overlay.current.as_ref(), Some(&new));
            overlay.picture("next", true);
            assert!(!overlay.covers());
        }
    }

    #[test]
    fn the_host_can_deliver_the_first_offer_and_its_replacement_together() {
        let mut overlay = Overlay::default();
        overlay.lost_picture("film");
        let last = Recovery { run: 3, origin: "film".into(), order: "next".into(), generation: "one".into(), exhausted: false };
        overlay.update("next", Some(&last));
        assert_eq!(overlay.artwork_order(), Some("next"));
        assert!(overlay.retry().is_none());
        let mut play_first = Overlay::default();
        play_first.lost_picture("film");
        play_first.update("next", None);
        assert!(!play_first.covers(), "no old artwork over an unconfirmed Play");
        play_first.update("next", Some(&last));
        assert_eq!(play_first.artwork_order(), Some("next"));
    }

    #[test]
    fn a_retry_can_acknowledge_and_replace_in_one_frame() {
        let first = Recovery { run: 3, origin: "film".into(), order: "film".into(), generation: "one".into(), exhausted: true };
        let last = Recovery { order: "next".into(), generation: "retry".into(), exhausted: false, ..first.clone() };
        for play_first in [false, true] {
            let mut overlay = Overlay::default();
            overlay.lost_picture("film");
            overlay.update("film", Some(&first));
            assert_eq!(overlay.retry(), Some(&first));
            if play_first { overlay.update("next", Some(&first)); }
            overlay.update("next", Some(&last));
            assert_eq!(overlay.artwork_order(), Some("next"));
            assert!(overlay.retry().is_none());
        }
    }

    #[test]
    fn no_backdrop_survives_an_unrelated_order_run_generation_or_clear() {
        let offer = Recovery { run: 3, origin: "film".into(), order: "film".into(), generation: "one".into(), exhausted: false };
        for next in [None, Some(Recovery { run: 4, ..offer.clone() }),
            Some(Recovery { origin: "other".into(), ..offer.clone() }),
            Some(Recovery { generation: "other".into(), ..offer.clone() })] {
            let mut overlay = Overlay::default();
            overlay.lost_picture("film");
            overlay.update("film", Some(&offer));
            assert!(overlay.covers());
            overlay.update("film", next.as_ref());
            assert!(!overlay.covers());
        }
        let mut overlay = Overlay::default();
        overlay.lost_picture("film");
        overlay.update("other", None);
        assert!(!overlay.covers());
    }

    #[test]
    fn only_a_current_exhausted_offer_accepts_one_fresh_press() {
        let mut overlay = Overlay::default();
        let mut offer = Recovery { run: 3, origin: "film".into(), order: "film".into(), generation: "one".into(), exhausted: false };
        assert!(!overlay.update("other", Some(&offer)));
        assert!(overlay.update("film", Some(&offer)));
        assert!(overlay.retry().is_none());
        offer.exhausted = true;
        assert!(overlay.update("film", Some(&offer)));
        assert!(!overlay.pointer(true, true));
        offer.generation = "two".into();
        assert!(overlay.update("film", Some(&offer)));
        assert!(!overlay.pointer(true, false));
        assert!(!overlay.pointer(true, true));
        assert!(overlay.pointer(true, false));
        assert_eq!(overlay.retry(), Some(&offer));
        assert!(!overlay.update("film", Some(&offer)));
        assert!(overlay.retry().is_none());
        assert!(overlay.update("next", Some(&offer)));
        assert!(overlay.retry().is_none());
    }
}

#[test]
fn back_closes_the_replacement_while_activation_is_pending() {
    use super::*;
    struct Capture(std::sync::mpsc::Sender<Event>);
    impl Peer for Capture {
        fn next_command(&mut self) -> Option<Command> { None }
        fn emit(&mut self, event: Event) { self.0.send(event).unwrap(); }
    }
    let _serial = plx_base::testlock::serial();
    let (tx, rx) = std::sync::mpsc::channel();
    let mut spool = Start::Alone.begin();
    spool.peer = Some(Box::new(Capture(tx)));
    let Command::Play { mut order } = serde_json::from_str(include_str!("../../../../../handoff/examples/order.json")).unwrap() else { panic!() };
    order.id = "outgoing".into();
    spool.order = Some(Box::new((*order).clone()));
    order.id = "replacement".into();
    order.start_ms = 42_000;
    spool.coming = Some(order);
    spool.close(false);
    assert!(matches!(rx.try_recv().unwrap(), Event::Closing { order_id: Some(id), at_ms: 42_000, .. } if id == "replacement"),
        "Back closed the outgoing order");
}
