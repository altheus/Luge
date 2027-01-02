use crate::{action::Action, core::{enqueue, In}, start::{Kind, Step}, store::Store, view::Message};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::Duration;

#[cfg(feature = "player")]
#[test]
fn storage_return_timed_setup() {
    use crate::{core::{self, Availability::*, TestLoop}, runtime::{client_fixture as fixture, Driver, Native, Reply, Work}};
    use serde_json::json;
    use std::{rc::Rc, time::Instant};
    let mut failures = vec![];
    for (policy, elapsed, due) in [
        ("automatic", 43_200_001, false), ("askEveryLaunch", 1, true),
        ("afterOneHour", 3_599_999, false), ("afterOneHour", 3_600_000, true),
        ("afterTwelveHours", 43_199_999, false), ("afterTwelveHours", 43_200_000, true),
    ] {
        for route in ["initial", "away", "queued", "consumed", "second"] {
            let root = std::env::temp_dir().join(core::random(12).unwrap());
            std::fs::create_dir_all(root.join("developer")).unwrap();
            let mut store = Store::open(vec![root.join("developer/io.github.altheus.luge-spool.json")]);
            fixture::seed(&mut store, fixture::viewer());
            store.set("silo-webos-profile-launch".into(), policy.into());
            store.set("silo-webos-device-id".into(), "fixture".into());
            store.save();
            let mut opening = Store::for_tv(&root, "io.github.altheus.luge", None, "{}").opening.unwrap();
            let crate::store::cxgx::Opening::Identify { probe, .. } = &mut opening else { panic!() };
            *probe = Some(Box::new(|| Some(json!({"modelName":"OLED55C1","sdkVersion":"5.0.2","returnValue":true}).to_string())));
            let (keys, rx) = channel();
            let (tx, pages) = channel();
            let visible = Pages { free: false };
            let send = |state, at| enqueue(&keys, In::Foreground(state, None, at));
            let retry = || {
                let mut answer = Action::two("startAction", u64::MAX - 1, "act");
                answer.args.push("retry".into());
                enqueue(&keys, In::Action(answer));
            };
            let start = 1_700_000_000_000;
            let end = start + elapsed;
            if route != "initial" { send(visible, start - 1); }
            if route != "consumed" { retry(); }
            send(Hidden, start);
            if matches!(route, "queued" | "consumed" | "second") { send(visible, end); }
            if route == "consumed" { retry(); }
            if route == "second" { send(Hidden, end + 1); }
            let (store, initial) = core::startup(opening, &tx, &rx).unwrap();
            assert!(matches!(pages.try_recv(), Ok(Message::Start(s)) if s.kind == Kind::Ask));
            let native = Native::new(store, Default::default());
            let driver = Driver::new(native.clone(), tx);
            let (mut harness, _) = TestLoop::new(native, driver);
            let running = &mut harness.0;
            for event in initial {
                if event.counted() { core::OPEN.fetch_sub(1, core::SeqCst); }
                running.receive(event, Instant::now());
                running.driver.drain();
            }
            if matches!(route, "initial" | "away" | "second") {
                running.receive(In::Foreground(visible, None, end + if route == "second" { 2 } else { 0 }), Instant::now());
                running.driver.drain();
            }
            let messages: Vec<_> = pages.try_iter().collect();
            let choice = messages.iter().any(|m| matches!(m, Message::Start(s) if s.kind == Kind::Wait));
            let expected = due && (route != "initial" || policy == "askEveryLaunch");
            if choice != expected {
                failures.push((policy, elapsed, route, choice));
            } else if choice {
                let mut answered = false;
                while let Some((id, work)) = running.driver.io.take() {
                    if matches!(work, Work::Silo { ref command, .. } if command["op"] == "profiles") {
                        running.driver.io.deliver(id, Reply::Native(Rc::new(json!({"ok":[
                            {"id":"one","name":"First","isPrimary":true,"isChild":false,"hasPin":true}
                        ]}))));
                        answered = true;
                    }
                }
                assert!(answered);
                running.driver.drain();
                let action = crate::inside::opening::storage_choice(messages, pages.try_iter().collect());
                running.driver.action(action);
                running.driver.drain();
                assert!(pages.try_iter().any(|m| matches!(m, Message::Start(s) if s.kind == Kind::Pin)));
            } else {
                assert!(messages.iter().any(|m| matches!(m, Message::Start(s) if s.kind == Kind::None)));
            }
            std::fs::remove_dir_all(root).unwrap();
        }
    }
    assert!(failures.is_empty(), "wrong setup choices: {failures:?}");
}

struct Screen {
    keys: Sender<In>,
    pages: Receiver<Message>,
    worker: std::thread::JoinHandle<Option<Store>>,
}

impl Screen {
    fn next(&self, kind: Kind) -> Step {
        let Ok(Message::Start(page)) = self.pages.recv_timeout(Duration::from_secs(8)) else { panic!("missing storage screen") };
        assert_eq!(page.kind, kind);
        page
    }
    fn answer(&self, step: &Step, name: &str, data: &str) {
        let mut action = Action::two("startAction", step.revision, name);
        action.args.push(data.into());
        enqueue(&self.keys, In::Action(action));
    }
}

#[test]
fn unavailable_identity_can_retry_before_touching_any_save_location() {
    let root = std::env::temp_dir().join(crate::core::random(12).unwrap());
    std::fs::create_dir_all(root.join("developer/temp")).unwrap();
    let flat = root.join("developer/io.github.altheus.luge-spool.json");
    std::fs::write(&flat, r#"{"old":"private"}"#).unwrap();
    for model in ["OLED55GX6LA", "OLED55C1", "UNLISTED99"] {
        let opening = Store::for_tv(&root, "io.github.altheus.luge", None, "{}").opening.unwrap();
        let (keys, rx) = channel();
        let (tx, pages) = channel();
        let worker = std::thread::spawn(move || {
            let mut gate = super::Setup { rx:&rx, out:&tx, revision:u64::MAX, history:None };
            let mut index = 0;
            gate.start(opening, || {
                index += 1;
                (index > 1).then(|| serde_json::json!({"modelName":model,"sdkVersion":"5.0.2","returnValue":true}).to_string())
            }, |media| Store::from_service(media, crate::store::cxgx::fixture::Peer::without_keys())).ok()
        });
        let screen = Screen { keys, pages, worker };
        let page = screen.next(Kind::Ask);
        let (reply, acknowledged) = channel();
        enqueue(&screen.keys, In::Foreground(crate::core::Availability::Pages { free: false }, Some(reply), 1));
        acknowledged.recv_timeout(Duration::from_secs(2)).unwrap();
        screen.answer(&page, "act", "retry");
        let page = screen.next(Kind::Ask);
        assert!(page.title.contains("identify"));
        screen.answer(&page, "act", "retry");
        if model == "OLED55GX6LA" {
            let intro = screen.next(Kind::Ask);
            assert!(intro.text.contains("PIN"));
            screen.answer(&intro, "act", "closeStorage");
            assert!(screen.worker.join().unwrap().is_none());
        } else {
            let store = screen.worker.join().unwrap().unwrap();
            assert!(store.get("old").is_some() && !store.protected());
        }
    }
    std::fs::remove_dir_all(root).unwrap();
}
