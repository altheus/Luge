//! Synthetic native callbacks with the real registry, Ui, client and task
//! queue. Keep complete messages and session fields out of assertion output.
use super::*;
use crate::runtime::{
    client::fixture::{viewer, Fixture, HOME},
    transport::Work,
    ui::Effect,
};
use std::cell::Cell;

mod devices;
mod loans;

type Answer = Rc<dyn Fn(bool)>;

#[derive(Default)]
struct Desk {
    orders: RefCell<Vec<Value>>,
    films: RefCell<Vec<Value>>,
    questions: RefCell<Vec<Answer>>,
    withdrawn: RefCell<Vec<u64>>,
    ready: Cell<u64>,
    menu: RefCell<Value>,
    accepts: Cell<bool>,
    starts: RefCell<Vec<Value>>,
    dropped: RefCell<Vec<bool>>,
    ui: Option<Ui>,
    run_viewer: Cell<u64>,
    playing: RefCell<Option<Session>>,
    retired: RefCell<Vec<Session>>,
    snap: RefCell<Option<Value>>,
    commands: Cell<usize>,
    decline: Cell<bool>,
}

impl Desk {
    fn install(&self, who: Session) {
        self.run_viewer.set(self.ui.as_ref().unwrap().viewer());
        self.playing.replace(Some(who));
    }
    fn last(&self, name: &str) -> Option<Value> {
        self.orders.borrow().iter().rev().find(|m| m["do"] == name).cloned()
    }
    fn film_order(&self, name: &str) -> Option<Value> {
        self.films.borrow().iter().rev().find(|m| m["do"] == name).cloned()
    }
    fn answer(&self, i: usize, ok: bool) {
        let reply = self.questions.borrow()[i].clone();
        reply(ok);
    }
}

impl Host for Desk {
    fn phones(&self, order: Value) { self.orders.borrow_mut().push(order); }
    fn phone_ready(&self, n: u64) -> bool { self.ready.get() == n }
    fn film(&self, message: Value) -> Value {
        let reply = match text(&message, "do") {
            "deviceMenu" => self.menu.borrow().clone(),
            "deviceReady" | "deviceOperation" => self.accepts.get().into(),
            _ => Value::Null,
        };
        self.films.borrow_mut().push(message);
        reply
    }
    fn request_pin(&self, _: &str, done: Answer) -> Option<u64> {
        let mut questions = self.questions.borrow_mut();
        questions.push(done);
        Some(questions.len() as u64)
    }
    fn withdraw_pin(&self, id: u64) {
        self.withdrawn.borrow_mut().push(id);
        self.answer(id as usize - 1, false);
    }
    fn start(&self, who: Session, item: Value, start: Value, choices: Value) {
        self.start_remote(who, item, start, choices, Value::Null)
    }
    fn start_remote(&self, who: Session, item: Value, start: Value, choices: Value, remote: Value) {
        self.install(who);
        self.starts.borrow_mut().push(json!({"item":item,"start":start,"choices":choices,"remote":remote}));
    }
    fn drop_play(&self, borrowed: bool) {
        if borrowed && !self.playing.borrow().as_ref().is_some_and(Session::temporary) { return; }
        self.dropped.borrow_mut().push(borrowed);
        self.playing.take();
    }
    fn end_loan(&self, who: &Session) { self.retired.borrow_mut().push(who.clone()); }
    fn drop_loan(&self, who: &Session) {
        let matches = self.playing.borrow().as_ref().is_some_and(|run| run.temporary() && run.same_login(who));
        if matches { self.drop_play(true); }
    }
    fn playing(&self) -> Option<Session> {
        // Match Play::playing. A revoked run still exists until explicitly dropped.
        let ui = self.ui.as_ref()?;
        self.playing.borrow().clone().filter(|who| {
            self.run_viewer.get() == ui.viewer() && ui.client().check(who).is_ok()
        })
    }
    fn snapshot(&self) -> Option<Value> { self.snap.borrow().clone() }
    fn command(&self, _: &Value) -> Result<(), String> {
        self.commands.set(self.commands.get() + 1);
        if self.decline.get() { Err("Not available.".into()) } else { Ok(()) }
    }
}

const PIN: &str = "silo-webos-child-pin-v1";

fn setup(child: bool) -> (Fixture, Rc<Desk>, Rc<Phone>) {
    setup_viewer(child, child)
}

fn setup_viewer(child: bool, pin: bool) -> (Fixture, Rc<Desk>, Rc<Phone>) {
    let mut local = viewer();
    local["profileIsChild"] = child.into();
    let f = Fixture::new(local);
    f.saved.store.borrow_mut().set("silo-webos-device-id".into(), "fixture-tv".into());
    if pin { f.saved.store.borrow_mut().set(PIN.into(), "synthetic".into()); }
    let ui = Ui::fixture(&f);
    let desk = Rc::new(Desk { ui: Some(ui.clone()), ..Desk::default() });
    let app = Phone::new(ui, desk.clone());
    app.viewer_for();
    (f, desk, app)
}

fn panel(ui: &Ui) -> Value {
    let mut result = Value::Null;
    while let Some(effect) = ui.take() {
        if let Effect::Page(kind, _, value) = effect {
            if kind == "panel" { result = value; }
        }
    }
    assert!(result.is_object());
    result
}

fn choose(ui: &Ui, index: usize) { ui.choose(ui.current_panel(), index); }

#[test]
fn discovery_uses_the_installed_tv_profile_and_retires_the_directory_on_departure() {
    let (f, desk, app) = setup(true);
    let initial = desk.last("on").unwrap();
    assert!(initial["origin"] == HOME && initial["locked"] == true && initial["profile"]["adult"] == false);
    assert!(initial.get("profileToken").is_none() && initial.get("accessToken").is_none());
    app.viewer_for();
    assert!(desk.films.borrow().len() == 1 && desk.last("profile").is_some());
    app.away();
    assert!(desk.last("profile").unwrap()["profile"].is_null());
    assert!(desk.film_order("viewer").unwrap().get("epoch").is_none());
    app.viewer_for();
    assert!(desk.film_order("viewer").unwrap()["epoch"] == 2);
    app.expired(HOME, "other");
    assert!(desk.last("off").is_none());
    f.saved.store.borrow_mut().remove("silo-webos-servers-v1");
    app.expired(HOME, "reader");
    assert!(desk.last("off").is_some());
}

#[test]
fn pairing_defaults_to_refusal_and_stale_callbacks_do_not_answer_a_new_question() {
    let (_f, desk, app) = setup(false);
    let ask = |id: &str, n: u64| app.wire(&json!({"do":"ask","id":id,"n":n,"name":"A\nPhone"}));
    ask("first", 1);
    let old = app.ui.current_panel();
    ask("second", 2);
    let page = panel(&app.ui);
    assert!(page["at"] == 1 && page["reset"] == true && page["lines"][1]["label"] == "Don't allow");
    assert!(page["title"] == "Allow A Phone to control this TV?");
    app.ui.choose(old, 0);
    app.ui.panel_back(old);
    assert!(desk.last("answer").is_none());
    choose(&app.ui, 1);
    assert!(desk.last("answer").unwrap() == json!({"do":"answer","id":"second","n":2,"word":"refuse"}));
    ask("third", 3);
    app.ui.panel_back(app.ui.current_panel());
    assert!(desk.last("answer").unwrap()["word"] == "dismiss");
    ask("fourth", 4);
    let unrelated = app.ui.panel(json!({"title":"Other","lines":[{"label":"Done"}]}), |_| {}, None);
    app.wire(&json!({"do":"ask"}));
    assert!(app.ui.current_panel() == unrelated);
}

#[test]
fn allow_refreshes_lock_state_before_the_native_consent_answer() {
    let (f, desk, app) = setup_viewer(true, false);
    assert!(desk.last("on").unwrap()["locked"] == false);
    app.wire(&json!({"do":"ask","id":"peer","name":"Phone","n":8}));
    f.saved.store.borrow_mut().set(PIN.into(), "synthetic".into());
    choose(&app.ui, 0);
    let messages = desk.orders.borrow();
    let last = messages.len() - 1;
    assert!(messages[last]["word"] == "allow" && messages[last-1]["do"] == "profile"
        && messages[last-1]["locked"] == true);
}

#[test]
fn the_driver_shows_only_the_current_phone_question_and_retires_access_in_the_chooser() {
    use crate::{action::Action, runtime::{Driver, Native}, start::Kind, view::Message};

    let mut local = viewer();
    local["profileIsChild"] = true.into();
    let f = Fixture::writable(local);
    let mut store = f.saved.store.take();
    store.set(PIN.into(), "synthetic".into());
    store.set("silo-webos-device-id".into(), "fixture-tv".into());
    let native = Native::new(store, Default::default());
    let (tx, rx) = std::sync::mpsc::channel();
    let mut pages = Driver::new(native.clone(), tx);
    pages.action(Action::new("begin"));
    pages.drain();
    assert!(native.phones.borrow().has_profile("one"));

    let ask = |pages: &mut Driver, n: u64, name: &str| {
        pages.wire(&json!({"do":"ask","id":"peer","pin":true,"n":n,"name":name}));
        pages.drain();
        rx.try_iter().find_map(|m| match m {
            Message::Start(s) if s.kind == Kind::Pin => Some(s),
            _ => None,
        })
    };
    let old = ask(&mut pages, 1, "Phone").unwrap();
    let current = ask(&mut pages, 2, "Replacement").unwrap();
    assert!(current.text == "To remember Replacement on this TV, enter the children's PIN."
        && !current.forgot && current.revision != old.revision);
    pages.action(Action::two("startAction", old.revision, "pinBack"));
    pages.drain();
    assert!(!rx.try_iter().any(|m| matches!(m, Message::Start(_))));
    pages.action(Action::two("startAction", current.revision, "pinBack"));
    pages.drain();
    assert!(rx.try_iter().any(|m| matches!(m, Message::Start(s) if s.kind == Kind::None)));
    pages.action(Action::new("profiles"));
    pages.drain();
    assert!(!native.phones.borrow().has_profile("one"));
    assert!(ask(&mut pages, 3, "Phone").is_none());
}

#[test]
fn pairing_and_handoff_have_distinct_one_shot_questions() {
    for case in ["pass","cancel","withdraw","profile","expired","unlocked"] {
        let (f, desk, app) = setup(true);
        app.wire(&json!({"do":"ask","id":"peer","pin":true,"n":8,"name":"Phone"}));
        assert!(desk.questions.borrow().len() == 1);
        match case {
            "withdraw" => app.wire(&json!({"do":"ask"})),
            "profile" => f.replace(viewer()),
            "expired" => f.saved.store.borrow_mut().remove("silo-webos-servers-v1"),
            "unlocked" => f.saved.store.borrow_mut().remove(PIN),
            _ => {}
        }
        desk.answer(0, case != "cancel");
        desk.answer(0, true);
        let answers = desk.orders.borrow().iter().filter(|m| m["do"] == "pairPin").count();
        if case == "withdraw" { assert!(answers == 0 && desk.withdrawn.borrow().len() == 1); }
        else {
            let reply = desk.last("pairPin").unwrap();
            assert!(answers == 1 && reply["n"] == 8 && reply["id"] == "peer" && reply["ok"] == (case == "pass"));
        }
        assert!(desk.last("answer").is_none() && desk.last("permitted").is_none());
    }
}

#[test]
fn a_departure_or_withdrawal_invalidates_handoff_even_on_return() {
    let (_f, desk, app) = setup(true);
    app.wire(&json!({"do":"permit","n":1,"name":"Phone"}));
    app.away();
    app.viewer_for();
    desk.answer(0, true);
    app.wire(&json!({"do":"permit","n":2,"name":"Phone"}));
    app.wire(&json!({"do":"unpermit"}));
    desk.answer(1, true);
    assert!(desk.last("permitted").is_none());
    app.wire(&json!({"do":"permit","n":3,"name":"Phone"}));
    desk.answer(2, true);
    assert!(desk.last("permitted").unwrap() == json!({"do":"permitted","n":3,"ok":true}));
}

#[test]
fn local_launch_preserves_library_file_and_precise_zero_seek_and_rechecks_native_readiness() {
    let (mut f, desk, app) = setup(false);
    for n in [1, 2, 3] {
        app.wire(&json!({"do":"start","n":n,"contentId":"movie","libraryId":3,
            "from":0,"choices":{"fileId":7,"pinsVersion":true}}));
        f.tasks.drain();
        let (request, command) = f.operation("catalogItem");
        assert!(command["library"] == "3" && command["profile"]["id"] == "one");
        desk.ready.set(2);
        if n == 3 { app.away(); }
        f.reply(request, json!({"ok":{"content_id":"movie","type":"movie"}}));
    }
    let starts = desk.starts.borrow();
    assert!(starts.len() == 1 && desk.dropped.borrow().as_slice() == [false]);
    assert!(starts[0]["item"]["LibraryId"] == "3" && starts[0]["start"]["seek"] == 0
        && starts[0]["choices"] == json!({"fileId":7,"pinsVersion":true}));
}

#[test]
fn commands_are_for_the_open_session_only_and_do_not_replay_after_close() {
    let (f, desk, app) = setup(false);
    let local = f.client.session().unwrap();
    desk.install(local.clone());
    desk.snap.replace(Some(json!({"sessionId":"playing","isPlaying":true})));
    app.opened(10, &local, "movie", json!({"isLoading":true}));
    app.wire(&json!({"do":"look"}));
    assert!(desk.last("film").unwrap()["film"]["isPlaying"] == true);
    let command = |session: &str| app.wire(&json!({"do":"command","n":8,"command":{"name":"pause","sessionId":session}}));
    command("old");
    assert!(desk.commands.get() == 0 && desk.last("did").unwrap()["code"] == "command_failed");
    command("playing");
    assert!(desk.commands.get() == 1 && desk.last("did").unwrap().get("code").is_none());
    desk.decline.set(true);
    command("playing");
    assert!(desk.last("did").unwrap()["message"] == "Not available.");
    app.closed(10, &local);
    command("playing");
    assert!(desk.commands.get() == 2 && desk.last("did").unwrap()["code"] == "player_not_ready");
}

#[test]
fn a_second_unscoped_launch_does_not_inherit_the_first_library_or_file_choice() {
    let (mut f, desk, app) = setup(false);
    for n in [1,2] {
        let mut request = json!({"do":"start","n":n,"contentId":"movie","choices":{"fileId":9}});
        if n == 1 {
            request["libraryId"] = 3.into();
            request["choices"] = json!({"fileId":7,"pinsVersion":true});
        }
        desk.ready.set(n);
        app.wire(&request);
        f.tasks.drain();
        let (id, command) = f.operation("catalogItem");
        if n == 1 { assert!(command["library"] == "3"); }
        else { assert!(command.get("library").is_none()); }
        f.reply(id,json!({"ok":{"content_id":"movie","type":"movie"}}));
    }
    let starts = desk.starts.borrow();
    assert!(starts.len() == 2 && starts[0]["item"]["LibraryId"] == "3");
    assert!(starts[0]["choices"] == json!({"fileId":7,"pinsVersion":true}));
    assert!(starts[1]["item"]["LibraryId"].is_null() && starts[1]["choices"] == json!({"fileId":9}));
}

#[test]
fn fresh_child_evidence_after_rotation_locks_the_phone_even_with_unwritable_storage() {
    use crate::runtime::entry::{Entry, observe_profiles};
    for writable in [false, true] {
        let mut f = if writable { Fixture::writable(viewer()) } else { Fixture::new(viewer()) };
        f.saved.store.borrow_mut().set("silo-webos-device-id".into(),"fixture-tv".into());
        f.saved.store.borrow_mut().set(PIN.into(),"synthetic".into());
        let ui = Ui::fixture(&f);
        let entry = Entry::new(ui.clone());
        let desk = Rc::new(Desk { ui: Some(ui.clone()), ..Desk::default() });
        let app = Phone::new(ui.clone(),desk.clone());
        app.viewer_for();
        assert!(desk.last("on").unwrap()["locked"] == false);
        let original = ui.session().unwrap();
        let login = f.saved.edit(|r,s| r.selected_lifetime(s)).unwrap();
        let who = original.clone();
        let query = f.launch(|client| async move { client.call(&who,"profiles",json!({})).await });
        let id = f.operation("profiles").0;
        f.reply(id,json!({"error":{"status":401}}));
        let refresh = f.operation("renew").0;
        f.reply(refresh,json!({"ok":{"accessToken":"renewed","refreshToken":"replacement"}}));
        let (retry, command) = f.operation("profiles");
        assert!(command["access"] == "renewed");
        f.reply(retry,json!({"ok":[{"id":"one","isChild":true}]}));
        let list = query.take().unwrap();
        let live = observe_profiles(&ui, &original, &login, list.as_array().unwrap()).unwrap();
        assert!(live.fields()["profileIsChild"] == true);
        entry.restrict_viewer();
        let mut away = false;
        while let Some(effect) = ui.take() {
            match effect {
                Effect::PhonesAway => { away = true; app.away(); }
                Effect::PhonesFor if entry.allows_phone_rebind() => { assert!(away); app.viewer_for(); }
                _ => {}
            }
        }
        let profile = desk.last("profile").unwrap();
        assert!(profile["profile"]["adult"] == false && profile["locked"] == true);
        let restricted = f.saved.active().unwrap();
        assert!(restricted["refreshToken"] == "replacement" && restricted["profileIsChild"] == true);
        assert!(entry.action("switchProfile",&[]));
        let mut pin = None;
        while let Some(effect) = ui.take() {
            if let Effect::Page(kind,_,doc) = effect {
                if kind == "start" && doc["kind"] == "pin" { pin = Some(doc["revision"].clone()); }
            }
        }
        entry.action("startAction",&[pin.unwrap(),json!("pinBack"),json!("")]);
        app.wire(&json!({"do":"ask","id":"peer","pin":true,"n":1,"name":"Phone"}));
        assert!(desk.questions.borrow().len() == 1);
        desk.answer(0,false);
        assert!(desk.last("pairPin").unwrap()["ok"] == false);
        f.saved.expire(&restricted).unwrap();
        assert!(f.saved.active().is_none() && child::leaving_needs_pin(&f.saved.store.borrow(),None));
    }
}
