use super::*;
use crate::{action::Action, start::{Kind, Step}};
use serde_json::json;
use std::sync::mpsc::Sender;

fn entry(kind: Kind) -> Message {
    Message::Start(Step { kind, revision: 42, title: "Entry".into(), text: "Choose".into(), ..Step::default() })
}

fn home(kind: &str) -> Message {
    let data = json!({"rows":[{"title":"Synthetic row","wide":true,"cards":[{
        "id":"m","open":[kind,"m"],"library":"east","title":"Synthetic card",
        "meta":"","progress":0,"watched":false
    }]}]});
    Message::read("rails", "home".into(), &data.to_string()).unwrap()
}

fn fixture(kind: &str) -> (Inside, Sender<Message>, impl Fn() -> Vec<Action>, Receiver<(Availability, Sender<()>)>) {
    let (core, actions, pending) = core::recording_core();
    let (tx, messages) = channel();
    let mut page = Inside {
        app: App::new(core), ui: Some(Ui::fixture()), messages, commands: None,
        dirty: true, minute: 0, front: true, visible: true, hidden: false, availability: None, wake: Return::Open, pressed: Vec::new(), painted: false,
        began: Instant::now(), home_drawn: false,
        launching: false, locked: false, deferred: Vec::new(), rebuilt: false, asked: Arc::default(), named: None,
    };
    tx.send(entry(Kind::None)).unwrap();
    tx.send(home(kind)).unwrap();
    page.tick(true);
    assert!(page.app.home_visible());
    (page, tx, actions, pending)
}

fn paint(page: &mut Inside) -> Vec<String> {
    crate::draw::paint_text(|| page.draw()).into_iter().map(|run| run.text).collect()
}

#[test]
fn covered_media_requires_a_fresh_press() {
    for kind in ["film", "series"] {
        for key in [Pressed::Play, Pressed::PlayPause] {
            let (mut page, _tx, actions, _pending) = fixture(kind);
            page.key(key, Edge::Down);
            assert!(actions().is_empty(), "play before first paint");
            page.launch_presented();
            page.key(key, Edge::Down);
            assert!(actions().is_empty(), "play under cover");
            page.launch_lock();
            reveal(&mut page);
            page.key(key, Edge::Down);
            assert!(actions().is_empty(), "play during fade");
            page.launch_clear();
            page.launch_marker("reveal", 0, 0, 0);
            page.key(key, Edge::Repeat);
            page.key(key, Edge::Up);
            assert!(actions().is_empty());
            page.key(key, Edge::Down);
            assert_eq!(actions(), [Action::two("focusedPlay","m","east")]);
        }
    }
}

#[test]
fn return_holds_first_frame_and_first_press() {
    let (mut page, _tx, actions, _pending) = fixture("film");
    assert!(!paint(&mut page).is_empty());
    page.foreground(false);
    page.tick(true);
    page.foreground(true);
    page.tick(true);
    assert!(paint(&mut page).is_empty(), "old Home on first return draw");
    page.key(Pressed::Play, Edge::Down);
    assert!(actions().is_empty(), "old Home accepted input");
}

fn reveal(page: &mut Inside) -> Vec<crate::draw::PaintedText> {
    crate::draw::paint_text(|| page.launch_paint(false))
}

#[test]
fn queued_entry_owns_first_fading_and_clear_draws() {
    for kind in [Kind::Server, Kind::Code, Kind::Profiles, Kind::Pin] {
        for phase in ["run", "fade", "skip"] {
            for count in [1, 3] {
                let (mut page, tx, actions, _pending) = fixture("film");
                paint(&mut page);
                let old = (0..1080).step_by(20).find_map(|y| {
                    (0..1920).step_by(20).find_map(|x| {
                        let at = (x as f32, y as f32);
                        (crate::draw::spot_at(at.0, at.1) == Some((0, 0))).then_some(at)
                    })
                }).expect("Home card hit target");
                page.launch_presented();
                if phase != "skip" { page.launch_lock(); }
                if phase == "fade" { reveal(&mut page); }
                for _ in 0..count { tx.send(home("film")).unwrap(); }
                tx.send(entry(kind)).unwrap();
                page.tick(true);
                page.launch_lock();
                for _ in 0..2 {
                    let words = reveal(&mut page);
                    assert!(!words.iter().any(|r| r.text.contains("Synthetic")), "old Home during {phase}");
                    if phase != "skip" {
                        assert!(words.is_empty());
                        assert!(crate::draw::spot_at(old.0, old.1).is_none());
                        assert!(!page.launch_accepts_input());
                    }
                    page.tick(true);
                }
                page.launch_clear();
                page.launch_marker("reveal", 0, 0, 0);
                page.key(Pressed::Play, Edge::Down);
                assert!(actions().is_empty());
                page.tick(true);
                assert!(!page.app.home_visible());
                let clear = paint(&mut page);
                assert!(!clear.is_empty() && !clear.iter().any(|s| s.contains("Synthetic")));
                page.key(Pressed::Back, Edge::Down);
                let back = if kind == Kind::Pin { "pinBack" } else { "startBack" };
                assert_eq!(actions(), [Action::two("startAction", 42, back)]);
                tx.send(entry(Kind::None)).unwrap();
                tx.send(home("film")).unwrap();
                page.tick(true);
                assert!(page.app.home_visible());
                actions();
            }
        }
    }
}

pub(crate) fn check_return(messages: Vec<Message>, due: bool) {
    let (mut page, tx, actions, pending) = fixture("film");
    paint(&mut page);
    page.foreground(false);
    page.foreground(true);
    page.key(Pressed::Play, Edge::Down);
    page.tick(true);
    assert!(actions().is_empty());
    let (_, stale) = pending.try_recv().unwrap();
    page.foreground(false);
    page.foreground(true);
    page.tick(true);
    actions();
    assert!(stale.send(()).is_err());
    page.tick(true);
    assert!(paint(&mut page).is_empty());
    for message in messages { tx.send(message).unwrap(); }
    pending.try_recv().unwrap().1.send(()).unwrap();
    page.tick(true);
    assert!(!page.blocked());
    let words = paint(&mut page);
    assert!(!words.is_empty());
    assert_eq!(page.app.home_visible(), !due);
    page.key(Pressed::PlayPause, Edge::Down);
    assert_eq!(actions().len(), usize::from(!due));
    actions();
}

#[test]
fn busy_return_rechecks_before_drawing_pages_after_playback() {
    let (mut page, _tx, actions, pending) = fixture("film");
    page.launch_presented();
    page.launch_clear();
    page.launch_marker("cancel", 0, 0, 0);
    page.foreground(false);
    page.foreground(true);
    page.tick(false);
    actions();
    pending.try_recv().unwrap().1.send(()).unwrap();
    page.tick(false);
    page.tick(true);
    assert!(paint(&mut page).is_empty());
    actions();
    pending.try_recv().unwrap().1.send(()).unwrap();
    page.tick(true);
    assert!(!paint(&mut page).is_empty());
    actions();
}

pub(crate) fn media_actions(key: Pressed) -> (Vec<Action>, Vec<Action>) {
    let (mut page, _tx, actions, _pending) = fixture("film");
    page.launch_presented();
    page.key(key, Edge::Down);
    page.launch_lock();
    reveal(&mut page);
    page.launch_clear();
    page.launch_marker("reveal", 0, 0, 0);
    page.key(key, Edge::Repeat);
    page.key(key, Edge::Up);
    let covered = actions();
    page.key(key, Edge::Down);
    page.key(key, Edge::Up);
    (covered, actions())
}

#[test]
fn same_viewer_overlay_cancellation_keeps_the_refreshed_page() {
    let (mut page, tx, actions, _pending) = fixture("film");
    page.launch_presented();
    page.launch_lock();
    tx.send(home("film")).unwrap();
    tx.send(Message::Start(Step { kind: Kind::Profiles, over: true, ..Step::default() })).unwrap();
    tx.send(entry(Kind::None)).unwrap();
    page.tick(true);
    reveal(&mut page);
    page.launch_clear();
    page.launch_marker("reveal", 0, 0, 0);
    page.tick(true);
    assert!(page.app.home_visible());
    paint(&mut page);
    page.key(Pressed::Play, Edge::Down);
    assert_eq!(actions(), [Action::two("focusedPlay","m","east")]);
}

fn accounts(revision: u64) -> Message {
    let line = |label: &str| json!({"label":label,"heading":false,"value":"","more":false,"tick":0,
        "round":false,"danger":false,"under":""});
    let list = json!({"revision":revision,"reset":true,"eyebrow":"","title":"Accounts","text":"","at":1,
        "lines":[line("First"),line(format!("Second {revision}").as_str())]});
    Message::read("panel", String::new(), &list.to_string()).unwrap()
}

#[test]
fn account_choice_needs_readable_current_focus_on_clear() {
    for refresh in [false, true] {
        for click in [false, true] {
            let (mut page, tx, actions, _pending) = fixture("film");
            page.launch_presented();
            tx.send(Message::Start(Step { kind: Kind::Wait, ..Default::default() })).unwrap();
            tx.send(accounts(1)).unwrap();
            page.tick(true);
            paint(&mut page);
            let revision = if refresh {
                tx.send(accounts(2)).unwrap();
                page.tick(true);
                paint(&mut page);
                2
            } else { 1 };
            reveal(&mut page);
            page.launch_lock();
            reveal(&mut page);
            let clear = reveal(&mut page);
            assert!(page.launch_accepts_input());
            page.launch_clear();
            let focused = clear.iter().find(|r| r.text == format!("Second {revision}")).unwrap();
            assert_eq!(focused.alpha, 1.0, "blind choice at Clear");
            assert_eq!(crate::draw::spot_at(focused.x, focused.y), Some((0, 1)));
            assert!(actions().is_empty());
            if click {
                page.point(focused.x, focused.y, PointerEdge::Down);
                page.point(focused.x, focused.y, PointerEdge::Up);
            } else {
                page.key(Pressed::Ok, Edge::Down);
                page.key(Pressed::Ok, Edge::Up);
            }
            assert_eq!(actions(), [Action::two("choose", revision, 1)]);
        }
    }
}

#[test]
fn sleep_during_preparation_run_or_fade_requires_a_new_decision_and_paint() {
    for phase in ["prepare", "run", "fade"] {
        let (mut page, tx, actions, pending) = fixture("film");
        page.launch_presented();
        paint(&mut page);
        if phase != "prepare" { page.launch_lock(); }
        if phase == "fade" { reveal(&mut page); }
        page.foreground(false);
        page.launch_clear();
        page.launch_marker("cancel", 0, 0, 0);
        page.foreground(true);
        page.key(Pressed::Back, Edge::Down);
        page.tick(true);
        assert!(paint(&mut page).is_empty());
        assert!(actions().is_empty());
        tx.send(entry(Kind::Profiles)).unwrap();
        pending.try_recv().unwrap().1.send(()).unwrap();
        page.tick(true);
        page.key(Pressed::Back, Edge::Down);
        assert!(actions().is_empty(), "input before first matching draw");
        assert!(!paint(&mut page).is_empty());
        page.key(Pressed::Back, Edge::Down);
        assert_eq!(actions(), [Action::two("startAction", 42, "startBack")]);
    }
}

#[test]
fn covered_navigation_and_pointer_cannot_change_the_selected_account() {
    for phase in ["hold", "run", "fade", "clear_refresh"] {
        let (mut page, tx, actions, _pending) = fixture("film");
        page.launch_presented();
        tx.send(Message::Start(Step { kind: Kind::Wait, ..Default::default() })).unwrap();
        tx.send(accounts(1)).unwrap();
        page.tick(true);
        paint(&mut page);
        if phase != "hold" { page.launch_lock(); }
        if phase == "fade" || phase == "clear_refresh" { reveal(&mut page); }
        for key in [Pressed::Up, Pressed::Back, Pressed::Ok, Pressed::Play, Pressed::PlayPause] {
            for edge in [Edge::Down, Edge::Repeat, Edge::Up] { page.key(key, edge); }
        }
        page.wheel(false);
        for edge in [PointerEdge::Move, PointerEdge::Down, PointerEdge::Up] {
            page.point(800., 540., edge);
        }
        assert!(actions().is_empty());
        page.launch_lock();
        if phase == "clear_refresh" {
            tx.send(accounts(2)).unwrap();
            assert!(reveal(&mut page).is_empty());
            assert!(!page.launch_accepts_input());
            page.launch_clear();
            page.key(Pressed::Ok, Edge::Down);
            page.point(800., 540., PointerEdge::Down);
            assert!(actions().is_empty());
            page.tick(true);
            let restored = crate::draw::paint_text(|| page.draw());
            assert!(restored.iter().any(|r| r.text == "Second 2" && r.alpha == 1.0));
        } else {
            reveal(&mut page);
            page.launch_clear();
        }
        page.key(Pressed::Ok, Edge::Down);
        let revision = if phase == "clear_refresh" { 2 } else { 1 };
        assert_eq!(actions(), [Action::two("choose", revision, 1)]);
    }
}

fn menu() -> Message {
    let list = json!({"action_menu":true,"revision":7,"reset":true,"eyebrow":"",
        "title":"Synthetic menu","text":"","at":0,"lines":[{"label":"Synthetic choice",
        "heading":false,"value":"","more":false,"tick":0,"round":false,"danger":false,"under":""}]});
    Message::read("panel", String::new(), &list.to_string()).unwrap()
}

fn concealed(page: &mut Inside, actions: &impl Fn() -> Vec<Action>) {
    assert!(paint(page).is_empty(), "retained menu exposed viewer text before a return decision");
    assert_eq!(crate::draw::spot_at(900., 565.), None);
    assert!(page.still().is_none());
    page.key(Pressed::Ok, Edge::Down);
    page.point(900., 565., PointerEdge::Down);
    page.wheel(true);
    page.text(Some("hidden"));
    page.key(Pressed::Back, Edge::Down);
    assert!(actions().is_empty());
}

pub(crate) fn check_menu_return(due: bool, player: bool, mut decide: impl FnMut(Action) -> Vec<Message>) {
    use crate::pictures::Fit;
    let logo = |page: &Inside| page.ui.as_ref().unwrap().art.requested("viewer-logo", 880, 162, Fit::Whole);
    let (mut page, tx, actions, pending) = fixture("film");
    let data = json!({"rows":[{"title":"Synthetic row","wide":true,"cards":[{
        "id":"m","open":["film","m"],"library":"east","title":"Synthetic card",
        "logo":"viewer-logo","meta":"","progress":0,"watched":false
    }]}]});
    tx.send(Message::read("rails", "home".into(), &data.to_string()).unwrap()).unwrap();
    tx.send(menu()).unwrap();
    page.tick(true);
    assert!(paint(&mut page).iter().any(|s| s.contains("Synthetic choice")));
    assert_eq!(crate::draw::spot_at(900., 565.), Some((0, 0)));
    assert!(logo(&page));
    // A fresh cache makes any attempt to paint the viewer logo observable.
    page.ui = Some(Ui::fixture());
    page.foreground(false);
    page.foreground(true);
    if player {
        page.tick(false);
        concealed(&mut page, &actions);
        let (state, reply) = pending.try_recv().unwrap();
        assert_eq!(state, Availability::Player);
        assert!(decide(state.profile_visibility()).is_empty());
        reply.send(()).unwrap();
        page.tick(false);
        concealed(&mut page, &actions);
    }
    page.tick(true);
    concealed(&mut page, &actions);
    assert!(!logo(&page));
    let (state, reply) = pending.try_recv().unwrap();
    assert_eq!(state, Availability::Pages { free: false });
    for message in decide(state.profile_visibility()) { tx.send(message).unwrap(); }
    reply.send(()).unwrap();
    page.tick(true);
    page.key(Pressed::Back, Edge::Down);
    page.point(900., 565., PointerEdge::Down);
    assert!(actions().is_empty(), "return accepted input before its first draw");
    let words = paint(&mut page);
    assert!(!words.is_empty());
    assert_eq!(logo(&page), !due);
    assert_eq!(words.iter().any(|s| s.contains("Synthetic")), !due);
    if due {
        page.key(Pressed::Back, Edge::Down);
        let back = actions();
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].name, "startAction");
        assert_eq!(back[0].args[1], "startBack");
    } else {
        page.key(Pressed::Ok, Edge::Down);
        assert_eq!(actions(), [Action::two("choose", 7, 0)]);
    }
}

#[test]
fn storage_return_after_retry() { retry_return(1); }

#[test]
fn storage_return_after_second_absence() { retry_return(2); }

fn retry_return(returns: usize) {
    use std::time::Duration;
    let limit = Duration::from_secs(5);
    let root = std::env::temp_dir().join(core::random(12).unwrap());
    std::fs::create_dir_all(root.join("developer/temp")).unwrap();
    let mut store = Store::for_tv(&root, "io.github.altheus.luge", None, "{}");
    let (started, identifying) = channel();
    let (finish, model) = channel();
    let Some(crate::store::cxgx::Opening::Identify { probe, .. }) = &mut store.opening else { panic!() };
    *probe = Some(Box::new(move || {
        started.send(()).unwrap();
        Some(model.recv_timeout(limit).unwrap())
    }));
    let (mut page, tx, _, _) = fixture("film");
    let (out, screens) = channel();
    page.app = App::new(Core::start(store, out, channel().0));
    page.app.core.begin();
    let question = screens.recv_timeout(limit).unwrap();
    let Message::Start(ref step) = question else { panic!() };
    let revision = step.revision;
    tx.send(question).unwrap();
    page.tick(true);
    assert!(paint(&mut page).iter().any(|s| s == "Try again"));
    for key in [Pressed::Right { alt: false }, Pressed::Ok] {
        page.key(key, Edge::Down);
        page.key(key, Edge::Up);
    }
    identifying.recv_timeout(limit).unwrap();
    page.app.core.start_action(revision, "act", Some("closeStorage"));
    for _ in 0..returns {
        page.foreground(false);
        page.foreground(true);
        page.tick(true);
        assert!(matches!(page.wake, Return::Waiting(_)));
        assert!(paint(&mut page).is_empty());
        page.key(Pressed::Ok, Edge::Down);
    }
    finish.send(json!({"modelName":"OLED55C1","sdkVersion":"5.0.2","returnValue":true}).to_string()).unwrap();
    loop {
        let message = screens.recv_timeout(limit).unwrap();
        let server = matches!(&message, Message::Start(s) if s.kind == Kind::Server);
        tx.send(message).unwrap();
        if server { break }
    }
    // A round trip behind begin ensures the handoff has finished before polling.
    page.app.core.shutdown_theme();
    page.tick(true);
    assert!(matches!(page.wake, Return::Presenting), "Server queued without a current return decision");
    assert!(page.page_input_blocked());
    assert!(paint(&mut page).iter().any(|s| s == "silo.example.com"));
    page.key(Pressed::Ok, Edge::Repeat);
    page.key(Pressed::Ok, Edge::Up);
    assert!(paint(&mut page).iter().any(|s| s == "silo.example.com"));
    page.key(Pressed::Ok, Edge::Down);
    page.key(Pressed::Ok, Edge::Up);
    assert!(!paint(&mut page).iter().any(|s| s == "silo.example.com"));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn storage_return_stale_or_disconnected_reply_keeps_home_concealed() {
    let (mut page, _tx, actions, pending) = fixture("film");
    for _ in 0..2 {
        page.foreground(false);
        page.foreground(true);
        page.tick(true);
        assert!(actions().is_empty());
    }
    assert!(pending.try_recv().unwrap().1.send(()).is_err());
    page.tick(true);
    concealed(&mut page, &actions);
    drop(pending.try_recv().unwrap().1);
    page.tick(true);
    concealed(&mut page, &actions);
}

#[test]
fn storage_return_failed_migration() {
    use crate::store::cxgx::{Opening, fixture::Peer};
    use std::{sync::mpsc::RecvTimeoutError, time::Duration};
    let limit = Duration::from_secs(5);
    let root = std::env::temp_dir().join(core::random(12).unwrap());
    std::fs::create_dir_all(root.join("internal")).unwrap();
    let peer = Peer::default();
    let mut saved = Store::from_service(&root, peer.clone()).unwrap();
    let rows = json!([{"id":"local","url":"https://silo.test"}]);
    assert!(saved.first_login(&json!([["silo-webos-servers-v1", rows.to_string()]]).to_string()));
    let writes = peer.0.lock().unwrap().writes;
    let (release, wait) = channel();
    let mut store = Store::default();
    let service = peer.clone();
    let media = root.clone();
    store.opening = Some(Opening::Fixture(Box::new(move || {
        let saved = Store::from_service(&media, service.clone()).unwrap();
        wait.recv_timeout(limit).unwrap();
        service.0.lock().unwrap().interrupt = true;
        saved
    })));
    let (mut page, tx, actions, _) = fixture("film");
    // Retire the recording core's initial visibility before replacing it.
    assert!(actions().is_empty());
    println!("before recovery, settled={}", core::settled());
    let (out, screens) = channel();
    page.app.core = Core::start(store, out, channel().0);
    page.app.core.begin();
    for _ in 0..2 {
        page.foreground(false);
        page.foreground(true);
        page.tick(true);
        assert!(matches!(page.wake, Return::Waiting(_)));
        assert!(paint(&mut page).is_empty());
        page.key(Pressed::Ok, Edge::Down);
    }
    release.send(()).unwrap();
    loop {
        let message = screens.recv_timeout(limit).unwrap();
        let failed = matches!(&message, Message::Start(s) if s.title == "Couldn’t confirm the save");
        tx.send(message).unwrap();
        if failed { break }
    }
    assert_eq!(peer.0.lock().unwrap().writes, writes + 1);
    // A stale answer and a separate receipt prove the recovery loop is listening.
    let core = page.app.core.clone();
    let barrier = || {
        core.start_action(42, "act", Some("closeStorage"));
        let (reply, seen) = channel();
        core.foreground(Availability::Pages { free: false }, Some(reply));
        seen.recv_timeout(limit).unwrap();
    };
    barrier();
    page.tick(true);
    assert!(matches!(page.wake, Return::Presenting), "recovery queued without decision, settled={}", core::settled());
    assert!(page.page_input_blocked());
    let words = paint(&mut page);
    assert!(words.iter().any(|s| s == "Close Luge") && !page.app.home_visible());
    page.key(Pressed::Ok, Edge::Repeat);
    page.key(Pressed::Ok, Edge::Up);
    barrier();
    page.key(Pressed::Ok, Edge::Down);
    page.key(Pressed::Ok, Edge::Up);
    assert!(matches!(screens.recv_timeout(limit), Err(RecvTimeoutError::Disconnected)));
    println!("after recovery close, settled={}", core::settled());
    std::fs::remove_dir_all(root).unwrap();
}

pub(crate) fn storage_choice(wait: Vec<Message>, profiles: Vec<Message>) -> Action {
    let (mut page, tx, actions, pending) = fixture("film");
    paint(&mut page);
    page.foreground(false);
    page.foreground(true);
    page.tick(true);
    assert!(actions().is_empty());
    for message in wait { tx.send(message).unwrap(); }
    page.tick(true);
    concealed(&mut page, &actions);
    pending.try_iter().last().unwrap().1.send(()).unwrap();
    page.tick(true);
    assert!(page.page_input_blocked());
    assert!(!paint(&mut page).is_empty() && !page.app.home_visible());
    page.key(Pressed::Ok, Edge::Down);
    for message in profiles { tx.send(message).unwrap(); }
    page.tick(true);
    assert!(paint(&mut page).iter().any(|s| s == "First"));
    page.key(Pressed::Ok, Edge::Repeat);
    page.key(Pressed::Ok, Edge::Up);
    assert!(actions().is_empty());
    page.key(Pressed::Ok, Edge::Down);
    page.key(Pressed::Ok, Edge::Up);
    let mut sent = actions();
    assert_eq!(sent.len(), 1);
    sent.pop().unwrap()
}

#[test]
fn mandatory_storage_question_is_usable_after_return_draw() {
    let (mut page, tx, actions, pending) = fixture("film");
    tx.send(Message::Start(Step { kind: Kind::Ask, revision: 45, title: "Storage".into(),
        actions: vec![("Retry".into(), "retry".into())], ..Step::default() })).unwrap();
    page.tick(true);
    paint(&mut page);
    page.foreground(false);
    page.foreground(true);
    page.tick(true);
    concealed(&mut page, &actions);
    pending.try_recv().unwrap().1.send(()).unwrap();
    page.tick(true);
    page.key(Pressed::Ok, Edge::Down);
    assert!(actions().is_empty());
    assert!(paint(&mut page).iter().any(|s| s == "Retry"));
    page.key(Pressed::Ok, Edge::Down);
    let retry = actions();
    assert_eq!(retry.len(), 1);
    assert_eq!(retry[0].name, "startAction");
    assert_eq!(retry[0].args, [json!(45), json!("act"), json!("retry")]);
}

#[test]
fn skipped_launch_can_present_the_return_decision_without_a_preparation_draw() {
    let (mut page, tx, actions, pending) = fixture("film");
    page.foreground(false);
    page.foreground(true);
    page.launch_presented();
    page.tick(true);
    assert!(actions().is_empty());
    tx.send(entry(Kind::Profiles)).unwrap();
    pending.try_recv().unwrap().1.send(()).unwrap();
    page.tick(true);
    assert!(!page.launch_accepts_input());
    page.launch_lock();
    assert!(!reveal(&mut page).is_empty());
    assert!(page.launch_accepts_input());
    page.key(Pressed::Back, Edge::Down);
    assert!(actions().is_empty());
    page.launch_clear();
    page.key(Pressed::Back, Edge::Down);
    assert_eq!(actions(), [Action::two("startAction", 42, "startBack")]);
}

// Down A, tap B, repeat and release A. The router test checks this
// same sequence for every ordered pair of page keys.
fn overlap(a: Pressed, b: Pressed) -> [(Pressed, Edge); 5] {
    [(a, Edge::Down), (b, Edge::Down), (b, Edge::Up), (a, Edge::Repeat), (a, Edge::Up)]
}

#[test]
fn live_keys_navigation_survives_a_media_tap_and_cancels_the_old_ok() {
    let (mut page, tx, actions, _pending) = fixture("film");
    let data = json!({"kind":"profiles","revision":42,"title":"Choose","prompt":"viewer",
        "people":[{"id":"one","name":"First","image":"","initial":"F"},
                  {"id":"two","name":"Second","image":"","initial":"S"},
                  {"id":"three","name":"Third","image":"","initial":"T"}],"actions":[]});
    tx.send(Message::read("start", String::new(), &data.to_string()).unwrap()).unwrap();
    page.tick(true);
    paint(&mut page);
    page.key(Pressed::Ok, Edge::Down);
    assert_eq!(actions()[0].args[2], "one");
    for (key, edge) in overlap(Pressed::Right { alt: false }, Pressed::Play) { page.key(key, edge); }
    page.key(Pressed::Ok, Edge::Repeat);
    page.key(Pressed::Ok, Edge::Up);
    assert!(actions().is_empty());
    page.key(Pressed::Ok, Edge::Down);
    assert_eq!(actions()[0].args[2], "three");
}

#[test]
fn live_keys_home_media() {
    let mut counts = vec![];
    for (a, b) in [(Pressed::Play, Pressed::PlayPause), (Pressed::PlayPause, Pressed::Play)] {
        let (mut page, _tx, actions, _pending) = fixture("film");
        paint(&mut page);
        for (key, edge) in overlap(a, b) {
            page.key(key, edge);
            let sent = actions();
            assert!(sent.iter().all(|action| *action == Action::two("focusedPlay", "m", "east")));
            counts.push(sent.len());
        }
    }
    assert_eq!(counts, [1, 1, 0, 0, 0, 1, 1, 0, 0, 0]);
}

pub(crate) fn wake_choice(player: bool, due: bool, menu: Message,
    mut turn: impl FnMut(Option<Action>) -> Vec<Message>) -> Action {
    let (mut page, tx, actions, pending) = fixture("film");
    tx.send(menu).unwrap();
    page.tick(true);
    assert!(paint(&mut page).iter().any(|s| s.contains("Synthetic menu")));
    page.foreground(false);
    page.foreground(true);
    for front in [false, true] {
        if !front && !player { continue }
        page.tick(front);
        assert!(actions().is_empty());
        let (state, reply) = pending.try_recv().unwrap();
        assert_eq!(state, if front { Availability::Pages { free: false } } else { Availability::Player });
        for message in turn(Some(state.profile_visibility())) { tx.send(message).unwrap(); }
        reply.send(()).unwrap();
        page.tick(front);
    }
    if due {
        let wait = paint(&mut page);
        assert!(!page.page_input_blocked() && !wait.iter().any(|s| s.contains("First")));
        let events = overlap(Pressed::Ok, Pressed::Play);
        for &(key, edge) in &events[..3] { page.key(key, edge); }
        assert!(actions().is_empty());
        for message in turn(None) { tx.send(message).unwrap(); }
        page.tick(true);
        assert!(paint(&mut page).iter().any(|s| s.contains("First")));
        for &(key, edge) in &events[3..] { page.key(key, edge); }
        let sent = actions();
        assert!(sent.is_empty(), "held OK selected a viewer: {sent:?}");
    } else {
        assert!(paint(&mut page).iter().any(|s| s.contains("Synthetic menu")));
    }
    page.key(Pressed::Ok, Edge::Down);
    page.key(Pressed::Ok, Edge::Up);
    let mut sent = actions();
    assert_eq!(sent.len(), 1);
    sent.pop().unwrap()
}

fn held_return(due: bool, key: Pressed) {
    let (mut page, tx, actions, pending) = fixture("film");
    tx.send(menu()).unwrap();
    page.tick(true);
    paint(&mut page);
    page.foreground(false);
    page.foreground(true);
    page.tick(true);
    assert!(actions().is_empty());
    page.key(key, Edge::Down);
    page.key(key, Edge::Repeat);
    if due {
        let data = json!({"kind":"profiles","revision":42,"title":"Choose","prompt":"viewer",
            "people":[{"id":"one","name":"First","image":"","initial":"F"},
                      {"id":"two","name":"Second","image":"","initial":"S"}],"actions":[]});
        tx.send(Message::read("start", String::new(), &data.to_string()).unwrap()).unwrap();
    }
    pending.try_recv().unwrap().1.send(()).unwrap();
    page.tick(true);
    page.key(key, Edge::Repeat);
    paint(&mut page);
    for edge in [Edge::Repeat, Edge::Repeat, Edge::Up] { page.key(key, edge); }
    assert!(actions().is_empty(), "blocked press activated a control after draw");
    let press = |page: &mut Inside, key| {
        page.key(key, Edge::Down);
        page.key(key, Edge::Up);
    };
    if matches!(key, Pressed::Right { .. }) {
        press(&mut page, Pressed::Ok);
        assert_eq!(actions()[0].args[2], "one", "blocked direction moved focus");
    }
    press(&mut page, key);
    if matches!(key, Pressed::Right { .. }) { press(&mut page, Pressed::Ok); }
    let sent = actions();
    assert_eq!(sent.len(), 1);
    if key == Pressed::Back {
        assert_eq!(sent[0].name, if due { "startAction" } else { "panelBack" });
    } else if due {
        assert_eq!(sent[0].args[1], "profile");
        assert_eq!(sent[0].args[2], if key == Pressed::Ok { "one" } else { "two" });
    } else {
        assert_eq!(sent, [Action::two("choose", 7, 0)]);
    }
}

#[test]
fn wake_held_menu_ok() { held_return(false, Pressed::Ok); }
#[test]
fn wake_held_chooser_ok() { held_return(true, Pressed::Ok); }
#[test]
fn wake_held_direction() { held_return(true, Pressed::Right { alt: false }); }
#[test]
fn wake_held_back() { for due in [false, true] { held_return(due, Pressed::Back); } }

#[derive(Clone, Copy, Debug)]
pub(crate) enum ChoicePath { Switch, Wheel, PointerUp }

pub(crate) fn one_ok_choice(path: ChoicePath, mut turn: impl FnMut(Option<Action>) -> Vec<Message>) -> (usize, Action) {
    let (mut page, tx, actions, pending) = fixture("film");
    paint(&mut page);
    let first = match path {
        ChoicePath::Switch => {
            let bar = json!({"items":[{"label":"Home","icon":"","show":["rails","home"]}],
                "menu":[[{"label":"Switch Profile","icon":"","call":"switchProfile"}]],
                "name":"Viewer","under":"","initial":"V"});
            tx.send(Message::read("bar", String::new(), &bar.to_string()).unwrap()).unwrap();
            page.tick(true);
            for key in [Pressed::Up, Pressed::Right { alt: false }, Pressed::Down] {
                page.key(key, Edge::Down);
                page.key(key, Edge::Up);
            }
            paint(&mut page);
            page.key(Pressed::Ok, Edge::Down);
            let mut sent = actions();
            assert_eq!(sent, [Action::new("switchProfile")]);
            turn(sent.pop())
        }
        _ => {
            page.foreground(false);
            page.foreground(true);
            page.tick(true);
            assert!(actions().is_empty());
            let (state, reply) = pending.try_recv().unwrap();
            let messages = turn(Some(state.profile_visibility()));
            reply.send(()).unwrap();
            messages
        }
    };
    assert!(first.iter().any(|m| matches!(m, Message::Start(s) if s.kind == Kind::Wait)));
    for m in first { tx.send(m).unwrap(); }
    page.tick(true);
    paint(&mut page);
    assert!(!page.page_input_blocked());
    if !matches!(path, ChoicePath::Switch) {
        page.key(Pressed::Ok, Edge::Down);
        match path {
            ChoicePath::Wheel => page.wheel(true),
            ChoicePath::PointerUp => page.point(0., 0., PointerEdge::Up),
            _ => unreachable!(),
        }
    }
    assert!(actions().is_empty());
    let tiles = turn(None);
    let revision = tiles.iter().find_map(|m| match m {
        Message::Start(s) if s.kind == Kind::Profiles => Some(s.revision),
        _ => None,
    }).unwrap();
    for m in tiles { tx.send(m).unwrap(); }
    page.tick(true);
    assert!(paint(&mut page).iter().any(|s| s.contains("Second")));
    for edge in [Edge::Repeat, Edge::Repeat, Edge::Up] { page.key(Pressed::Ok, edge); }
    let held = actions();
    for edge in [Edge::Down, Edge::Repeat, Edge::Up] { page.key(Pressed::Ok, edge); }
    let mut fresh = actions();
    let mut expected = Action::two("startAction", revision, "profile");
    expected.args.push(json!("two"));
    assert_eq!(fresh, [expected.clone()]);
    assert!(held.iter().all(|a| a == &expected));
    // Dispatch even an erroneous selection on the baseline to check driver acceptance.
    (held.len(), held.into_iter().next().unwrap_or_else(|| fresh.pop().unwrap()))
}

#[test]
fn one_ok_detail_play() {
    let (mut page, tx, actions, _pending) = fixture("film");
    let film = json!({"id":"m","title":"Synthetic detail","chip":"","parts":[],"tagline":"",
        "overview":"","rating":0,"credit":"","choices":[],"resume":false,"listed":false,
        "options":false,"cast":[],"trailers":[],"facts":[]});
    tx.send(Message::Go(("film".into(),"m".into()))).unwrap();
    tx.send(Message::read("film","m".into(),&film.to_string()).unwrap()).unwrap();
    page.tick(true);
    paint(&mut page);
    let mut counts = vec![];
    for (key, edge) in [(Pressed::Ok, Edge::Down), (Pressed::Ok, Edge::Repeat),
        (Pressed::Play, Edge::Down), (Pressed::Play, Edge::Up), (Pressed::Ok, Edge::Repeat),
        (Pressed::Ok, Edge::Up), (Pressed::Ok, Edge::Down), (Pressed::Ok, Edge::Up)] {
        page.key(key, edge);
        let sent = actions();
        assert!(sent.iter().all(|a| *a == Action::two("play", "m", false)));
        counts.push(sent.len());
    }
    assert_eq!(counts, [1, 0, 1, 0, 0, 0, 1, 0]);
}

#[test]
fn one_ok_only_the_press_owner_can_release_a_card() {
    for pointer in [false, true] {
        let (mut page, tx, actions, _pending) = fixture("film");
        let data = json!({"rows":[{"title":"Row","wide":true,"cards":[{
            "id":"m","open":["film","m"],"title":"Card","meta":"","progress":0,"watched":false,
            "hold":{"name":"cardMenu","args":["row:7","m"]}
        }]}]});
        tx.send(Message::read("rails", "home".into(), &data.to_string()).unwrap()).unwrap();
        page.tick(true);
        paint(&mut page);
        // An arrow leaves the pointer button targeting the focused card.
        page.key(Pressed::Left { alt: false }, Edge::Down);
        page.key(Pressed::Left { alt: false }, Edge::Up);
        page.key(Pressed::Ok, Edge::Down);
        if pointer {
            page.point(0., 0., PointerEdge::Down);
            page.key(Pressed::Ok, Edge::Up);
        } else {
            page.point(0., 0., PointerEdge::Up);
            page.key(Pressed::Ok, Edge::Repeat);
        }
        assert!(actions().is_empty());
        assert!(page.app.held(Instant::now() + std::time::Duration::from_secs(1)));
        assert_eq!(actions(), [Action::two("cardMenu", "row:7", "m")]);
        if pointer { page.point(0., 0., PointerEdge::Up); }
        else { page.key(Pressed::Ok, Edge::Up); }
        assert!(actions().is_empty());
    }
}
