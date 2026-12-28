use super::*;
use crate::{runtime::client::fixture, start::Kind, store::Store};
use serde_json::json;
use std::{cell::Cell, sync::mpsc::{channel, Receiver}};

fn screens() -> (Native, Driver, Receiver<Message>) {
    let mut store = Store::default();
    fixture::seed(&mut store, fixture::viewer());
    let native = Native::new(store, Default::default());
    let (to, from) = channel();
    let driver = Driver::new(native.clone(), to);
    (native, driver, from)
}

#[test]
fn broken_page_finishes_the_request_without_logging_its_contents() {
    let (_, pages, rx) = screens();
    let mut app = crate::pages::App::new(crate::core::Core::fixture());
    let now = std::time::Instant::now();
    app.take(Message::Start(crate::start::Step { kind:Kind::None, ..Default::default() }), now);
    assert!(app.waiting());
    pages.effect(Effect::Page("rails".into(), "home".into(), json!({"rows":"private invalid data"})));
    let failed = rx.try_recv().expect("a failed page must release the waiting renderer");
    assert!(matches!(&failed, Message::Failed((kind, id), words)
        if kind == "rails" && id == "home" && !words.is_empty() && !words.contains("private")));
    app.take(failed, now);
    assert!(!app.waiting() && !app.home_visible());
}

#[test]
fn only_the_native_wire_can_post_a_phone_event() {
    let (_, mut pages, rx) = screens();
    let note = json!({"do":"notice","words":"wire"});
    pages.action(Action::one("__phones", note.clone()));
    pages.action(Action::one("__film", json!({"is":"over","notice":"film","n":1})));
    pages.drain();
    assert!(rx.try_recv().is_err());
    pages.wire(&note);
    pages.drain();
    assert!(matches!(rx.try_recv(), Ok(Message::Notice(words)) if words == "wire"));
    assert!(rx.try_recv().is_err());
}

#[test]
fn film_events_reach_only_the_opt_in_anonymous_history() {
    let (native, pages, _rx) = screens();
    let message = json!({"is":"log","words":"synthetic private detail"});
    let logging = "silo-webos-debug-logging";
    let history = "silo-webos-debug-logs";
    pages.film(&message);
    assert!(native.store.borrow().get(history).is_none());
    native.store.borrow_mut().set(logging.into(), "true".into());
    pages.film(&message);
    let logged = native.store.borrow().get(history).unwrap();
    let rows: Value = serde_json::from_str(&logged).unwrap();
    assert_eq!(rows.as_array().unwrap().len(), 1);
    assert_eq!(rows[0]["level"], "info");
    assert_eq!(rows[0]["message"], "Playback event");
    assert!(!logged.contains("synthetic private detail"));
    native.store.borrow_mut().set(logging.into(), "false".into());
    pages.film(&message);
    assert_eq!(native.store.borrow().get(history), Some(logged));
}

#[test]
fn a_delayed_rebind_does_not_restore_phone_access_over_the_chooser() {
    let (native, mut pages, rx) = screens();
    pages.ui.phones_for();
    pages.drain();
    assert!(native.phones.borrow().has_profile("one"));
    pages.action(Action::new("profiles"));
    pages.ui.phones_for();
    pages.drain();
    assert!(rx.try_iter().any(|m| matches!(m, Message::Start(s) if matches!(s.kind, Kind::Wait))));
    assert!(!native.phones.borrow().has_profile("one"));
    assert!(pages.ui.saved().active().is_some());
}

#[test]
fn a_home_pin_prompt_protects_the_question_without_retiring_the_viewer() {
    let (native, mut pages, rx) = screens();
    pages.ui.begin_level("rails","home",1,false);
    let id = pages.owners.entry.request_pin("Confirm", Rc::new(|_| {})).unwrap();
    pages.ui.phones_for();
    pages.drain();
    assert!(rx.try_iter().any(|m| matches!(m, Message::Start(s) if matches!(s.kind, Kind::Pin))));
    assert!(native.phones.borrow().has_profile("one"));
    pages.owners.entry.withdraw_pin(id);
    pages.drain();
    assert!(native.phones.borrow().has_profile("one"));
}

#[test]
fn a_selection_cannot_answer_a_later_revision_or_a_retired_viewer() {
    let (_, mut pages, rx) = screens();
    let count = Rc::new(Cell::new(0));
    let question = || {
        let n = count.clone();
        pages.ui.panel(json!({"title":"Continue", "lines":[{"title":"OK"}]}),
            move |_| n.set(n.get()+1), None)
    };
    let old = question();
    let now = question();
    pages.action(Action::two("choose",old,0));
    pages.action(Action::two("choose",now,"0"));
    pages.action(Action::two("choose",now,u64::MAX));
    pages.action(Action::one("panelBack",old));
    assert_eq!(count.get(),0);
    pages.action(Action::two("choose",now,0));
    assert_eq!(count.get(),1);
    pages.ui.forget();
    pages.action(Action::two("choose",now,0));
    pages.drain();
    assert_eq!(count.get(),1);
    assert!(!rx.try_iter().any(|m| matches!(m, Message::Panel(Some(_)))));
}

#[test]
fn returning_from_a_related_title_restores_the_original_library() {
    let (_, pages, _rx) = screens();
    let who = pages.ui.session().unwrap();
    let cards = pages.ui.cards(&who).unwrap();
    let offer = |id: &str, library: &str| {
        let item = json!({"Id":id, "Name":"Film", "Type":"Movie", "LibraryId":library});
        cards.borrow_mut().card(&item, false, false).unwrap();
    };
    let title = ("film".to_owned(), "m".to_owned());
    offer("m", "original");
    pages.show(&title, 2, false);
    assert_eq!(pages.owners.details.film("m").unwrap().detail["LibraryId"], "original");
    offer("related", "new");
    pages.show(&("film".into(),"related".into()), 3, false);
    offer("m", "new");
    pages.show(&title, 2, true);
    assert_eq!(pages.owners.details.film("m").unwrap().detail["LibraryId"], "original");
    assert!(pages.owners.details.film("related").is_none());
}

#[test]
fn returning_to_a_title_keeps_its_stack_depth_and_redraw_kind() {
    let (_, mut pages, _) = screens();
    let title = ("film".to_owned(), "item".to_owned());
    pages.show(&title, 4, false);
    assert_eq!(pages.ui.depth(), 4);
    assert!(!pages.ui.returning());
    pages.ui.again();
    pages.drain();
    assert_eq!(pages.ui.open(), title);
    assert_eq!(pages.ui.depth(), 4);
    assert!(pages.ui.returning());
    pages.ui.show("rails", "home");
    pages.drain();
    assert_eq!(pages.ui.depth(), 1);
    assert!(!pages.ui.returning());
}
