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
fn film_events_never_revive_saved_debug_history() {
    let (native, pages, _rx) = screens();
    let message = json!({"is":"log","words":"synthetic private detail"});
    let logging = "silo-webos-debug-logging";
    let history = "silo-webos-debug-logs";
    pages.film(&message);
    assert!(native.store.borrow().get(history).is_none());
    native.store.borrow_mut().set(logging.into(), "true".into());
    pages.film(&message);
    assert!(native.store.borrow().get(history).is_none());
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

#[test]
fn selected_library_release_reaches_play_with_its_file_and_resume() {
    use crate::{core::TestLoop, pages::App, runtime::{Reply, Work}, Key};
    use std::time::{Duration, Instant};

    for hold in [false, true] {
        let (native, driver, rx) = screens();
        native.store.borrow_mut().set("silo-webos-device-id".into(), "fixture".into());
        driver.ui.begin_level("rails", "home", 1, false);
        let cards = driver.ui.cards(&driver.ui.session().unwrap()).unwrap();
        let rows = ["a", "b"].map(|library| {
            let item = json!({"Id":"m","Name":library,"LibraryId":library,"Type":"Movie","RunTimeTicks":6000000000_i64});
            cards.borrow_mut().row(&json!({"id":library,"title":library,"items":[item]}), true).unwrap()
        });
        driver.effect(Effect::Page("rails".into(), "home".into(), json!({"rows":rows})));
        let (mut engine, core) = TestLoop::new(native, driver);
        let mut app = App::new(core);
        let now = Instant::now();
        app.take(Message::Start(crate::start::Step { kind:Kind::None, ..Default::default() }), now);
        app.take(rx.try_recv().unwrap(), now);
        assert!(app.key(Key::Ok, now));
        if hold {
            let later = now + Duration::from_secs(1);
            assert!(app.held(later));
            app.release(later);
            let driver = engine.dispatch();
            assert!(matches!(driver.ui.take(), Some(Effect::Page(k, _, panel))
                if k == "panel" && panel["title"] == "a"));
            assert!(driver.ui.at("rails", "home"));
            continue
        }
        assert!(app.release(now));
        let driver = engine.dispatch();
        driver.drain();
        let mut answered = false;
        while let Some((id, work)) = driver.io.take() {
            let Work::Silo { command, .. } = work else { continue };
            if command["op"] != "watch" { continue }
            assert!(!answered);
            answered = true;
            let (file, position) = match command["library"].as_str() {
                Some("a") => (11, 65), Some("b") => (22, 135), _ => panic!("missing library"),
            };
            let watch = json!({"content_id":"m","versions":[{"file_id":file,"resolution":"1080p"}],
                "user_data":{"position_seconds":position,"duration_seconds":600}});
            driver.io.deliver(id, Reply::Native(Rc::new(json!({"ok":watch}))));
        }
        assert!(answered);
        driver.drain();
        for message in rx.try_iter() { app.take(message, now); }
        assert!(app.key(Key::Ok, now));
        let driver = engine.dispatch();
        driver.tasks.drain();
        let effect = driver.ui.take().expect("expected Play");
        let Effect::PlayReady(_, item, start, _, watch) = &effect else { panic!("expected resolved Watch") };
        assert_eq!((watch["versions"][0]["file_id"].as_i64(), start.as_f64()), (Some(11), Some(65.0)));
        assert_eq!(item["LibraryId"], "a");
        driver.effect(effect);
        assert!(driver.owners.play.playing().is_some());
        assert!(app.key(Key::Back, now));
        assert!(engine.dispatch().ui.at("rails", "home"));
        assert!(app.home_visible());
    }
}

#[cfg(feature = "player")]
#[test]
fn opening_media_only_the_fresh_press_requests_watch_and_starts_the_selected_copy() {
    use crate::runtime::{Reply, Work};
    use plx_ui::consts::Key;
    for key in [Key::Play, Key::PlayPause] {
        for kind in ["Movie", "Episode"] {
            for failed in [false, true] {
                let (native, mut driver, _rx) = screens();
                native.store.borrow_mut().set("silo-webos-device-id".into(), "fixture".into());
                driver.ui.begin_page("rails", "home");
                let cards = driver.ui.cards(&driver.ui.session().unwrap()).unwrap();
                let item = json!({"Id":"m","Name":"Title","Type":kind,"LibraryId":"east"});
                cards.borrow_mut().card(&item, false, false).unwrap();
                let (covered, fresh) = crate::inside::opening::media_actions(key);
                for action in covered { driver.action(action); }
                driver.tasks.drain();
                assert!(driver.io.take().is_none() && driver.owners.play.playing().is_none());
                assert_eq!(fresh.len(), 1);
                for action in fresh { driver.action(action); }
                driver.tasks.drain();
                let mut watches = 0;
                while let Some((id, work)) = driver.io.take() {
                    let Work::Silo { command, .. } = work else { continue };
                    let answer = if command["op"] == "watch" {
                        watches += 1;
                        assert_eq!(command["library"], "east");
                        if failed { json!({"error":{"network":true}}) }
                        else { json!({"ok":{"content_id":"m","versions":[{"file_id":11,"resolution":"1080p"}]}}) }
                    } else { json!({"error":{"network":true}}) };
                    driver.io.deliver(id, Reply::Native(Rc::new(answer)));
                }
                assert_eq!(watches, 1);
                driver.tasks.drain();
                let mut starts = 0;
                while let Some(effect) = driver.ui.take() {
                    if let Effect::PlayReady(_, item, _, _, watch) = &effect {
                        assert_eq!(item["LibraryId"], "east");
                        assert_eq!(watch["versions"][0]["file_id"], 11);
                        starts += 1;
                        driver.effect(effect);
                    }
                }
                assert_eq!(starts, usize::from(!failed));
                assert_eq!(driver.owners.play.playing().is_some(), !failed);
            }
        }
    }
}

#[cfg(feature = "player")]
fn wake_menu(player: bool, due: bool) {
    use crate::runtime::{account::profile::Launch, Reply, Work};
    let (native, mut driver, rx) = screens();
    let policy = if due { Launch::EveryTime } else { Launch::Automatic };
    policy.write(&mut native.store.borrow_mut());
    native.store.borrow_mut().set("silo-webos-device-id".into(), "fixture".into());
    driver.ui.begin_page("rails", "home");
    driver.action(Action::two("profileVisibility", true, true));
    let cards = driver.ui.cards(&driver.ui.session().unwrap()).unwrap();
    let item = json!({"Id":"m","Name":"Synthetic menu","LibraryId":"east","Type":"Movie"});
    cards.borrow_mut().card(&item, false, false).unwrap();
    driver.action(Action::two("titleMenu", "m", "east"));
    driver.drain();
    let menu = rx.try_iter().find(|m| matches!(m, Message::Panel(Some(_)))).unwrap();
    let visit = driver.ui.visit();
    let revision = driver.ui.current_panel();
    assert_ne!(revision, 0);
    let io = driver.io.clone();
    let request = |op: &str| {
        let Some((id, Work::Silo { command, .. })) = io.take() else { panic!("expected {op}") };
        assert_eq!(command["op"], op);
        id
    };
    let answer = |id, data: Value| io.deliver(id, Reply::Native(Rc::new(json!({"ok":data}))));
    answer(request("personalLists"), json!(true));
    driver.drain();
    let reads = [request("membership"), request("membership")];
    driver.action(Action::two("profileVisibility", false, false));
    driver.background();
    driver.drain();
    let mut retired = (false, false);
    let action = crate::inside::opening::wake_choice(player, due, menu, |visibility| {
        let Some(visibility) = visibility else {
            answer(request("profiles"), json!([
                {"id":"one","name":"First","isPrimary":true,"isChild":false,"hasPin":true}
            ]));
            driver.drain();
            return rx.try_iter().collect();
        };
        let pages = visibility.args[1] == true;
        driver.action(visibility);
        driver.foreground();
        driver.drain();
        if pages && due {
            // Capture ownership before acknowledging the decision, even if the chooser looks usable.
            retired = (driver.ui.current_panel() == 0, driver.ui.visit() != visit);
        } else {
            assert_eq!(driver.ui.current_panel(), revision);
            assert_eq!(driver.ui.visit(), visit);
        }
        if pages && !due {
            for id in reads { answer(id, json!(false)); }
            driver.drain();
        }
        let messages: Vec<_> = rx.try_iter().collect();
        if pages {
            assert_eq!(messages.iter().any(|m| matches!(m, Message::Panel(Some(_)))), !due);
            if due { assert!(messages.iter().any(|m| matches!(m, Message::Start(s) if s.kind == Kind::Wait))); }
        }
        messages
    });
    if due {
        assert_eq!(action.name, "startAction");
        assert_eq!(action.args[1], "profile");
        driver.action(action);
        driver.drain();
        let accepted = rx.try_iter().any(|m| matches!(m, Message::Start(s) if s.kind == Kind::Pin));
        // Complete the two outstanding menu reads after the visible chooser has answered.
        for id in reads { answer(id, json!(false)); }
        driver.drain();
        let restored = rx.try_iter().any(|m| matches!(m, Message::Panel(Some(_))));
        assert_eq!((retired, accepted, restored), ((true, true), true, false),
            "(panel retired, visit retired), visible choice reached PIN, late panel restored");
        assert_eq!(driver.ui.current_panel(), 0);
        driver.action(Action::two("choose", revision, 0));
        driver.drain();
    } else {
        driver.action(Action::two("choose", revision, 0));
        driver.drain();
        assert!(io.take().is_none(), "retired menu ran an action");
        driver.action(action);
        driver.drain();
        request("setWatched");
        assert_eq!(driver.ui.current_panel(), 0);
    }
    assert!(io.take().is_none());
}

#[cfg(feature = "player")]
#[test]
fn wake_owner_home() { wake_menu(false, true); }
#[cfg(feature = "player")]
#[test]
fn wake_owner_player() { wake_menu(true, true); }
#[cfg(feature = "player")]
#[test]
fn wake_owner_automatic() { for player in [false, true] { wake_menu(player, false); } }

#[cfg(feature = "player")]
#[test]
fn one_ok_visible_choice() {
    use crate::inside::opening::{ChoicePath, one_ok_choice};
    use crate::runtime::{account::profile::Launch, Reply, Work};
    let mut extra = vec![];
    for path in [ChoicePath::Wheel, ChoicePath::PointerUp, ChoicePath::Switch] {
        for pin in [true, false] {
            let disk = fixture::Fixture::writable(fixture::viewer());
            let native = Native::new(disk.saved.store.take(), Default::default());
            let (tx, rx) = channel();
            let mut driver = Driver::new(native.clone(), tx);
            Launch::EveryTime.write(&mut native.store.borrow_mut());
            native.store.borrow_mut().set("silo-webos-device-id".into(), "fixture".into());
            driver.ui.begin_page("rails", "home");
            driver.action(Action::two("profileVisibility", true, true));
            if !matches!(path, ChoicePath::Switch) {
                driver.action(Action::two("profileVisibility", false, false));
                driver.background();
            }
            driver.drain();
            let (held, action) = one_ok_choice(path, |event| {
                if let Some(action) = event {
                    driver.action(action);
                    if !matches!(path, ChoicePath::Switch) { driver.foreground(); }
                } else {
                    let Some((id, Work::Silo { command, .. })) = driver.io.take() else { panic!("no profiles read") };
                    assert_eq!(command["op"], "profiles");
                    driver.io.deliver(id, Reply::Native(Rc::new(json!({"ok":[
                        {"id":"two","name":"Second","isPrimary":false,"isChild":false,"hasPin":pin},
                        {"id":"one","name":"First","isPrimary":true,"isChild":false,"hasPin":false}
                    ]}))));
                }
                driver.drain();
                rx.try_iter().collect()
            });
            assert_ne!(driver.ui.session().unwrap().fields()["profileId"], "two");
            let revision = action.args[0].clone();
            driver.action(action);
            driver.drain();
            let prompt = rx.try_iter().any(|m| matches!(m, Message::Start(s) if s.kind == Kind::Pin));
            assert_eq!(prompt, pin);
            assert_eq!(driver.ui.session().unwrap().fields()["profileId"] == "two", !pin);
            if held != 0 { extra.push((path, pin, revision, held)); }
        }
    }
    assert!(extra.is_empty(), "accepted held choices (path, PIN, revision, count): {extra:?}");
}
