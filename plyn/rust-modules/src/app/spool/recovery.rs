//! The host owns the outage and its retry budget. The player owns the
//! foreground and accepts input only for the offer it actually displayed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recovery {
    pub run: u64,
    pub order: String,
    pub generation: String,
    pub exhausted: bool,
}

#[derive(Default)]
pub(super) struct Overlay {
    pub current: Option<Recovery>,
    pressed: bool,
    sent: bool,
}

impl Overlay {
    pub fn update(&mut self, order: &str, next: Option<&Recovery>) -> bool {
        let next = next.filter(|r| r.order == order && !order.is_empty() && !r.generation.is_empty());
        if self.current.as_ref() == next { return false }
        *self = Self { current: next.cloned(), ..Self::default() };
        true
    }

    pub fn retry(&mut self) -> Option<&Recovery> {
        let current = self.current.as_ref().filter(|r| r.exhausted && !self.sent)?;
        self.sent = true;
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
    fn only_a_current_exhausted_offer_accepts_one_fresh_press() {
        let mut overlay = Overlay::default();
        let mut offer = Recovery { run: 3, order: "film".into(), generation: "one".into(), exhausted: false };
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
