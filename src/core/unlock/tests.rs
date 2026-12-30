use crate::{action::Action, core::{enqueue, In}, start::{Kind, Step}, store::Store, view::Message};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::Duration;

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
            let mut gate = super::Setup { rx:&rx, out:&tx, revision:u64::MAX };
            let mut index = 0;
            gate.start(opening, || {
                index += 1;
                (index > 1).then(|| serde_json::json!({"modelName":model,"sdkVersion":"5.0.2","returnValue":true}).to_string())
            }, |media| Store::from_service(media, crate::store::cxgx::fixture::Peer::without_keys())).ok()
        });
        let screen = Screen { keys, pages, worker };
        let page = screen.next(Kind::Ask);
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
