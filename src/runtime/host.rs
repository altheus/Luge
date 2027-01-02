//! Adapters to the same phone, film and store objects that service external
//! events. Links between controllers are weak and stay on the core thread.
use super::{browse::Browse, client::{self, Session}, details::Details,
    driver::Controllers, entry::Entry, phone, play, settings, ui::Ui};
use crate::{core::SETTINGS, phones::{self, Phones}, silo::{self, Films, Kept}, store::Store};
use serde_json::Value;
use std::{cell::RefCell, rc::{Rc, Weak}, time::Instant};

#[derive(Clone)]
pub(crate) struct Native {
    pub store: Rc<RefCell<Store>>,
    pub films: Rc<RefCell<Films>>,
    pub phones: Rc<RefCell<Phones>>,
    pub began: Instant,
}

impl Native {
    pub fn new(store: Store, prompt: crate::prompt::Prompt) -> Self {
        let began = Instant::now();
        let phones = Phones::from_store(&store, began);
        let mut films = Films::default();
        films.desk.prompt = prompt;
        Self { store: Rc::new(RefCell::new(store)), phones: Rc::new(RefCell::new(phones)),
            films: Rc::new(RefCell::new(films)), began }
    }

    pub fn clock(&self) -> u64 { self.began.elapsed().as_millis() as u64 }

    pub(crate) fn film(&self, message: Value) -> Value { self.send_film(message, None) }

    fn send_film(&self, message: Value, ticket: Option<plx_base::diag::timing::Ticket>) -> Value {
        let kept = {
            let store = self.store.borrow();
            Kept { settings: store.get(SETTINGS).and_then(|k| serde_json::from_str(&k).ok()).unwrap_or_default(),
                left: store.get(silo::LEFT) }
        };
        self.films.borrow_mut().tell_timed(self.clock(), &message, kept, ticket)
    }
}

pub(super) struct Links {
    pub native: Native,
    pub owners: Weak<Controllers>,
    pub ui: Ui,
    pub entry: Entry,
    pub browse: Browse,
    pub details: Details,
}

impl settings::Host for Links {
    fn entry(&self) -> &Entry { &self.entry }
    fn browse(&self) -> &Browse { &self.browse }
    fn details(&self) -> &Details { &self.details }
    fn allowed_phones(&self) -> Vec<(String, String)> { self.native.phones.borrow().approved_devices() }
    fn phone_security(&self) -> &'static str { self.native.phones.borrow().security() }
    fn phone_code(&self) -> Vec<String> { self.native.phones.borrow().code().unwrap_or_default() }
    fn phone_encryption(&self, action: &str) -> bool {
        self.native.phones.borrow_mut().configure(&mut self.native.store.borrow_mut(), action)
    }
    fn forget_phone(&self, id: &str) -> bool {
        self.native.phones.borrow_mut().forget_phone(&mut self.native.store.borrow_mut(), id)
    }
}

impl play::Host for Links {
    #[cfg(feature = "player")]
    fn shelf_origin(&self, n: u64, order: &str, at_ms: u64) -> Option<(String, String, f64)> {
        self.native.films.borrow().shelf_origin(n, order, at_ms)
    }
    #[cfg(feature = "player")]
    fn autoplay_current(&self, n: u64, order: &str) -> bool {
        self.native.films.borrow().autoplay_current(n, order)
    }
    #[cfg(feature = "player")]
    fn shelf_current(&self, n: u64, order: &str) -> bool {
        self.native.films.borrow().shelf_current(n, order)
    }
    fn film(&self, message: Value) -> Value { self.native.film(message) }
    fn open_film(&self, message: Value, ticket: Option<plx_base::diag::timing::Ticket>) {
        self.native.send_film(message, ticket);
    }
    fn account_headers(&self, who: &Session) -> client::Result<Value> { self.ui.client().account_headers(who) }
    fn details(&self) -> Details { self.details.clone() }
    fn opened(&self, n: u64, who: &Session, item_id: &str, snapshot: Value) {
        if let Some(c) = self.owners.upgrade() { c.phone.opened(n, who, item_id, snapshot); }
    }
    fn closed(&self, n: u64, who: &Session) {
        if let Some(c) = self.owners.upgrade() { c.phone.closed(n, who); }
    }
    fn stopped(&self, n: u64, who: &Session) {
        if let Some(c) = self.owners.upgrade() { c.phone.stopped(n, who); }
    }
    // Tests also observe the order of the Details and Home callbacks.
    #[cfg(test)]
    fn left(&self, _: &Value, _: f64, _: bool) {}
    #[cfg(test)]
    fn settled(&self, _: &[String]) {}
    fn outdate(&self, who: &Session) { self.browse.outdate_home_rails(who); }
    fn log(&self, words: &str) {
        // Only fixed outcomes leave the controller. Player and server
        // details must stay out of the console.
        let (_, summary) = playback_log(words);
        crate::say(&format!("core: {summary}"));
    }
}

// Only exact, locally defined codes may cross both diagnostic boundaries.
pub(super) fn start_event(words: &str) -> Option<&'static str> {
    ["film: start_watch", "film: start_audio_missing", "film: start_cancelled",
        "film: start_cannot", "film: start_reject_file", "film: start_no_plan",
        "film: audio_preference_fallback"].into_iter().find(|&code| words == code)
}

fn playback_log(words: &str) -> (&'static str, &'static str) {
    if let Some(code) = start_event(words) { return ("warn", code) }
    if words.starts_with("not played ") { ("warn", "not played") }
    else if words.starts_with("film: the delivery node failed") { ("info", "film: the delivery node failed") }
    else { ("info", "Playback event") }
}

impl phone::Host for Links {
    fn phones(&self, order: Value) {
        if order["do"] == "retireHouseholds" {
            return self.native.phones.borrow_mut().retire_households(&self.native.store.borrow());
        }
        self.native.phones.borrow_mut().told(&order, Instant::now(), |list|
            self.native.store.borrow_mut().save_approvals(phones::KEY, list));
    }
    fn phone_ready(&self, n: u64) -> bool { self.native.phones.borrow().may_launch(n, Instant::now()) }
    fn film(&self, message: Value) -> Value { self.native.film(message) }
    fn request_pin(&self, words: &str, done: Rc<dyn Fn(bool)>) -> Option<u64> {
        self.entry.request_pin(words, done)
    }
    fn withdraw_pin(&self, id: u64) { self.entry.withdraw_pin(id); }
    fn start(&self, who: Session, item: Value, start: Value, choices: Value) {
        if let Some(c) = self.owners.upgrade() { c.play.start(who, item, start, choices); }
    }
    fn start_remote(&self, who: Session, item: Value, start: Value, choices: Value, remote: Value) {
        if let Some(c) = self.owners.upgrade() { c.play.start_remote(who, item, start, choices, remote); }
    }
    fn drop_play(&self, borrowed: bool) {
        if let Some(c) = self.owners.upgrade() { c.play.drop_play(borrowed); }
    }
    fn end_loan(&self, who: &Session) { self.details.end_loan(who); }
    fn drop_loan(&self, who: &Session) {
        if let Some(c) = self.owners.upgrade() { c.play.drop_loan(who); }
    }
    fn playing(&self) -> Option<Session> { self.owners.upgrade()?.play.playing() }
    fn snapshot(&self) -> Option<Value> { self.owners.upgrade()?.play.snapshot() }
    fn command(&self, command: &Value) -> Result<(), String> {
        self.owners.upgrade().ok_or_else(|| "Playback has ended.".to_owned())?.play.command(command)
    }
}

#[cfg(test)]
mod tests {
    use super::playback_log;

    #[test]
    fn only_fixed_outcomes_reach_playback_diagnostics() {
        for (detail, expected) in [
            ("not played unknown format", ("warn", "not played")),
            ("film: the delivery node failed with private details", ("info", "film: the delivery node failed")),
            ("film: start_watch", ("warn", "film: start_watch")),
            ("film: start_watch private detail", ("info", "Playback event")),
            ("film: arbitrary transcript", ("info", "Playback event")),
            ("unexpected input", ("info", "Playback event")),
        ] {
            assert_eq!(playback_log(detail), expected);
        }
    }
}
