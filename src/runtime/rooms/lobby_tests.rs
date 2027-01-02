use super::*;
use crate::runtime::{ client::fixture::{ viewer, Fixture }, play::room_fixture, transport::{ Reply, Work } };

struct Lounge {
    f: Fixture, o: Rc<Owner>, lobby: Lobby,
    send: mpsc::SyncSender<(Value, Action)>, got: mpsc::Receiver<(Value, Action)>
}

impl Lounge {
    fn new() -> Self {
        let f = Fixture::new(viewer());
        let ui = Ui::fixture(&f);
        let who = ui.session().unwrap();
        let (_, play, _) = room_fixture();
        let o = Rc::new(Owner { mix: None, viewer: ui.viewer(), visit: ui.visit(), epoch: ui.room_epoch(),
            panel: Cell::new(0), run: Cell::new(None), base: Cell::new(play.room_generation()), unknown_code: Cell::new(false), ui, who, play });
        let (send, got) = mpsc::sync_channel(1);
        Self { f, o, lobby: Lobby::default(), send, got }
    }

    fn step(&mut self, r: &Value) -> Option<Action> {
        self.o.lobby_step(&mut self.lobby, r, &json!({}), "Title", &self.send, &self.got)
    }

    fn shown(&self) -> u64 { self.o.ui.current_panel() }
    fn asks(&self, key: Key) -> bool { self.o.ui.panel_is(self.o.ui.language().word(key)) }
    fn choose(&self, row: usize) { self.o.ui.choose(self.shown(), row) }
    fn back(&self) { self.o.ui.panel_back(self.shown()) }
}

fn room(host: bool) -> Value {
    json!({"room_id":"one","code":"ABCDEFGH","phase":"lobby","generation":1,"selection_revision":1,
        "selection_mode":"host_pick","selected_content_id":null,"members":[],
        "self_role": if host {"host"} else {"guest"}, "self_can_manage_room": host})
}

// With nothing staged, a host's rows are: guest policy, End, Leave.
const END: usize = 1;
const LEAVE: usize = 2;
const CANCEL: usize = 0;
const YES: usize = 1;

#[test]
fn host_end_and_leave_wait_for_yes_and_act_once() {
    for (row, key) in [(END, Key::LugeRoomsEnd), (LEAVE, Key::LugeRoomsLeave)] {
        let (mut t, r) = (Lounge::new(), room(true));
        assert!(t.step(&r).is_none());
        t.choose(row);
        assert!(t.step(&r).is_none());
        assert!(t.asks(key));
        let asked = t.shown();
        t.choose(YES);
        t.choose(YES);
        let done = t.step(&r);
        assert!(if row == END { matches!(done, Some(Action::Close)) } else { matches!(done, Some(Action::Leave)) });
        t.o.ui.choose(asked, YES);
        assert!(t.step(&r).is_none());
        assert!(t.f.io.take().is_none());
    }
}

#[test]
fn cancel_and_back_return_to_the_lobby_without_acting() {
    for row in [END, LEAVE] {
        for use_back in [false, true] {
            let (mut t, r) = (Lounge::new(), room(true));
            t.step(&r);
            t.choose(row);
            t.step(&r);
            if use_back { t.back() } else { t.choose(CANCEL) }
            assert!(t.step(&r).is_none());
            assert!(t.step(&r).is_none());
            assert!(t.o.ui.panel_is("Watch Together"));
        }
    }
}

#[test]
fn host_back_asks_even_as_the_room_changes_but_guest_back_leaves() {
    let (mut t, mut r) = (Lounge::new(), room(true));
    t.step(&r);
    t.back();
    r["generation"] = 2.into();
    assert!(t.step(&r).is_none());
    assert!(t.asks(Key::LugeRoomsLeave));

    let (mut t, r) = (Lounge::new(), room(false));
    t.step(&r);
    t.back();
    assert_eq!(t.shown(), 0);

    let (mut t, r) = (Lounge::new(), room(false));
    t.step(&r);
    t.choose(0);
    assert!(matches!(t.step(&r), Some(Action::Leave)));
}

#[test]
fn member_updates_keep_the_question_but_role_or_selection_changes_close_it() {
    let (mut t, mut r) = (Lounge::new(), room(true));
    t.step(&r);
    t.choose(END);
    t.step(&r);
    let asked = t.shown();
    r["generation"] = 2.into();
    r["members"] = json!([{"connected":true,"display_name":"Guest","lobby_ready":true}]);
    assert!(t.step(&r).is_none());
    assert_eq!(t.shown(), asked);
    t.choose(YES);
    assert!(matches!(t.step(&r), Some(Action::Close)));

    for (key, value) in [("self_role", json!("guest")), ("self_can_manage_room", json!(false)),
        ("selection_revision", json!(2)), ("selected_content_id", json!("other")), ("selected_file_id", json!(9))] {
        let (mut t, mut r) = (Lounge::new(), room(true));
        t.step(&r);
        t.choose(END);
        t.step(&r);
        // Yes is already queued when the change arrives.
        t.choose(YES);
        r[key] = value;
        assert!(t.step(&r).is_none());
        assert!(t.o.ui.panel_is("Watch Together"));
    }
}

#[test]
fn a_changed_viewer_cannot_confirm() {
    for row in [END, LEAVE] {
        let (mut t, r) = (Lounge::new(), room(true));
        t.step(&r);
        t.choose(row);
        t.step(&r);
        t.choose(YES);
        t.o.ui.cancel_room();
        assert!(t.step(&r).is_none());
        assert!(t.f.io.take().is_none());
    }
}

#[test]
fn a_confirmed_end_deletes_once_even_when_the_reply_is_lost() {
    for status in [204, 500] {
        let mut t = Lounge::new();
        let o = t.o.clone();
        let data = json!({"room":room(true),"room_access_token":"proof"});
        let joined = Room::read(data, None).unwrap();
        let result = t.f.launch(move |_| async move { joined.close(&o).await.is_ok() });
        let (key, work) = t.f.fetch();
        assert!(matches!(work, Work::Fetch { method: "DELETE", url, .. } if url.ends_with("/watch-together/rooms/one")));
        t.f.answer(key, status, json!({}));
        assert_eq!(result.take(), status == 204);
        assert!(t.f.io.take().is_none());
    }
}

fn bookmarked() -> Value {
    let mut r = room(true);
    r["selected_content_id"] = "m".into();
    r["selected_file_id"] = 7.into();
    r["selection_revision"] = 3.into();
    r["resume_position_seconds"] = json!(754.0);
    r
}

fn upgraded() -> Value { json!({"party_upgrades":true,"staged_selection":true}) }

impl Lounge {
    fn upgraded_step(&mut self, r: &Value) -> Option<Action> {
        self.o.lobby_step(&mut self.lobby, r, &upgraded(), "Title", &self.send, &self.got)
    }
    /// Draws, presses a row and takes what follows, as the room loop would.
    fn press(&mut self, r: &Value, row: usize, link: &mut wire::Link) -> Option<Action> {
        self.upgraded_step(r);
        self.choose(row);
        let action = self.upgraded_step(r);
        if matches!(action, Some(Action::Resume)) { self.o.resume(&mut self.lobby, r, &upgraded(), link) }
        action
    }
}

#[test]
fn resume_is_offered_only_for_a_hosts_bookmark_on_an_upgraded_server() {
    let r = bookmarked();
    assert_eq!(bookmark(&r, &upgraded()), Some(754));
    assert_eq!((timecode(754), timecode(3723)), ("12:34".into(), "1:02:03".into()));
    assert!(bookmark(&r, &json!({"staged_selection":true})).is_none());
    for (key, value) in [("resume_position_seconds", Value::Null), ("resume_position_seconds", json!(0)),
        ("resume_position_seconds", json!(-4)), ("selection_mode", json!("vote")), ("phase", json!("playing")),
        ("selected_content_id", Value::Null), ("self_role", json!("guest"))] {
        let mut other = r.clone();
        other[key] = value;
        assert!(bookmark(&other, &upgraded()).is_none(), "{key}");
    }
}

#[test]
fn resume_sends_one_frame_and_restart_uses_the_ordinary_start() {
    let (mut t, r, mut link) = (Lounge::new(), bookmarked(), wire::offline());
    assert!(matches!(t.press(&r, 0, &mut link), Some(Action::Resume)));
    // A second press, on either row, waits for the room.
    assert!(t.press(&r, 0, &mut link).is_none());
    assert!(t.press(&r, 1, &mut link).is_none());
    let heard = link.fake.heard.borrow().clone();
    assert_eq!(heard.len(), 1);
    assert_eq!((&heard[0]["type"], &heard[0]["resume"]), (&json!("party_start"), &json!(true)));
    assert!(!heard[0]["request_id"].as_str().unwrap().is_empty());
    assert!(t.f.io.take().is_none());

    let (mut t, mut link) = (Lounge::new(), wire::offline());
    assert!(matches!(t.press(&r, 1, &mut link), Some(Action::Start)));
    assert!(link.fake.heard.borrow().is_empty());
}

#[test]
fn a_refused_or_unanswered_resume_is_not_retried() {
    let (mut t, r, mut link) = (Lounge::new(), bookmarked(), wire::offline());
    t.press(&r, 0, &mut link);
    let id = link.fake.heard.borrow()[0]["request_id"].clone();
    t.o.party_result(&mut t.lobby, &json!({"action":"party_start","request_id":"old","ok":false}));
    assert!(t.lobby.starting.is_some());
    t.o.party_result(&mut t.lobby, &json!({"action":"party_start","request_id":id,"ok":false}));
    assert!(t.lobby.starting.is_none());

    t.press(&r, 0, &mut link);
    t.lobby.starting.as_mut().unwrap().deadline = 0;
    assert!(t.upgraded_step(&r).is_none());
    assert!(t.lobby.starting.is_none());
    assert_eq!(link.fake.heard.borrow().len(), 2);

    // A changed selection or lost host role forgets the request.
    for (key, value) in [("selection_revision", json!(4)), ("self_role", json!("guest"))] {
        let (mut t, mut r) = (Lounge::new(), bookmarked());
        t.press(&r, 0, &mut link);
        r[key] = value;
        t.upgraded_step(&r);
        assert!(t.lobby.starting.is_none(), "{key}");
    }
}

/// The real room loop, driven by synthetic socket news and service replies.
struct Live { t: Lounge, says: wire::Fake, done: Rc<Cell<bool>>, deletes: usize }

impl Live {
    fn start() -> Self {
        let mut t = Lounge::new();
        let link = wire::offline();
        let says = link.fake.clone();
        let done = Rc::new(Cell::new(false));
        let (o, ended) = (t.o.clone(), done.clone());
        let mut room = Room::read(json!({"room":bookmarked(),"room_access_token":"proof"}), None).unwrap();
        t.f.tasks.spawner.spawn(async move {
            let mut link = link;
            let _ = o.connected(&mut room, &upgraded(), &mut link).await;
            ended.set(true);
        });
        Self { t, says, done, deletes: 0 }
    }

    fn snapshot(&mut self, mut r: Value) {
        r["members"] = json!([{"is_self":true,"connected":true,"profile_id":"one","user_id":"reader"}]);
        self.says.says.borrow_mut().push_back(News::Received(json!({"type":"snapshot","room":r})));
        self.turn();
    }

    /// Lets the loop run, answering its timers and title read.
    fn turn(&mut self) {
        // The loop always has another timer waiting, so take a bounded number of steps.
        for _ in 0..24 {
            self.t.f.tasks.drain();
            if let Some((id, work)) = self.t.f.io.take() {
                match work {
                    Work::Timer(_) => self.t.f.io.deliver(id, Reply::Elapsed),
                    Work::Silo { .. } => self.t.f.io.deliver(id, Reply::Native(Rc::new(
                        json!({"ok":{"content_id":"m","type":"movie","title":"Title"}})))),
                    Work::Fetch { method, .. } => {
                        if method == "DELETE" { self.deletes += 1 }
                        self.t.f.io.deliver(id, Reply::Http(None))
                    }
                    Work::Pin(_) => unreachable!()
                }
                self.t.f.tasks.drain();
            }
        }
    }

    fn told(&self, kind: &str) -> usize { self.says.heard.borrow().iter().filter(|v|v["type"] == kind).count() }
}

#[test]
fn playback_starting_withdraws_an_open_question_and_a_queued_yes() {
    let mut live = Live::start();
    live.snapshot(bookmarked());
    // Resume, Start from beginning, Change title, guest policy, End, Leave.
    live.t.choose(4);
    live.turn();
    assert!(live.t.asks(Key::LugeRoomsEnd));
    let question = live.t.shown();
    live.t.choose(YES);
    let mut playing = bookmarked();
    playing["phase"] = "playing".into();
    // Nothing to follow yet, so the loop only has to clear the lobby.
    playing["up_next"] = json!({"transition_id":"next"});
    live.snapshot(playing);
    assert_ne!(live.t.shown(), question);
    assert!(!live.t.asks(Key::LugeRoomsEnd));
    assert_eq!(live.deletes, 0);
    assert!(!live.done.get());
}

#[test]
fn a_new_connection_resends_nothing_and_follows_its_own_snapshot() {
    let mut live = Live::start();
    live.snapshot(bookmarked());
    live.t.choose(0);
    live.turn();
    assert_eq!(live.told("party_start"), 1);
    live.says.says.borrow_mut().push_back(News::Closed);
    live.turn();
    assert!(live.done.get());

    let mut again = Live::start();
    again.snapshot(bookmarked());
    assert_eq!(again.told("party_start"), 0);
    assert!(again.t.lobby.starting.is_none());
}
