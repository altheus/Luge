use super::*;
use crate::runtime::{ client::fixture::{ viewer, Fixture }, play::room_fixture, transport::{ Reply, Work }, ui::Effect };

const STAGE: &str = "/staged-selection";
const LIST: &str = "/catalog";

fn caps() -> Value { json!({"staged_selection": true, "party_upgrades": true}) }

fn empty() -> Value {
    json!({"room_id":"one","code":"ABCDEFGH","phase":"lobby","generation":1,"selection_revision":1,
        "selection_mode":"host_pick","selected_content_id":null,"members":[{"is_self":true,"connected":true,"profile_id":"one","user_id":"reader"}],
        "self_role":"host","self_can_manage_room":true})
}

fn staged(content: &str, file: u64) -> Value {
    let mut r = empty();
    r["generation"] = 2.into();
    r["selected_content_id"] = content.into();
    r["selected_file_id"] = file.into();
    r
}

/// The real room loop, with every request logged and one kind optionally left unanswered.
struct Room_ {
    f: Fixture, o: Rc<Owner>, says: wire::Fake, done: Rc<Cell<bool>>,
    sent: Vec<(String, String, String)>, held: Option<&'static str>, waiting: Vec<u64>, movies: Value, staging: (u16, Value), listing: u16, fresh: Value, reading: u16, versions: Value
}

impl Room_ {
    fn start() -> Self {
        let f = Fixture::new(viewer());
        let ui = Ui::fixture(&f);
        let who = ui.session().unwrap();
        let (_, play, _) = room_fixture();
        let o = Rc::new(Owner { mix: None, viewer: ui.viewer(), visit: ui.visit(), epoch: ui.room_epoch(),
            panel: Cell::new(0), run: Cell::new(None), base: Cell::new(play.room_generation()), unknown_code: Cell::new(false), ui, who, play });
        let link = wire::offline();
        let says = link.fake.clone();
        let done = Rc::new(Cell::new(false));
        let (owner, ended) = (o.clone(), done.clone());
        let mut room = Room::read(json!({"room": empty(),"room_access_token":"proof"}), None).unwrap();
        f.tasks.spawner.spawn(async move {
            let mut link = link;
            let _ = owner.connected(&mut room, &caps(), &mut link).await;
            ended.set(true);
        });
        let movies = json!({"items":[{"content_id":"m2","type":"movie","title":"Second"}]});
        let mut world = Self { f, o, says, done, sent: vec![], held: None, waiting: vec![], movies, listing: 200, fresh: empty(), reading: 200, versions: json!([{"file_id":7}]),
            staging: (200, json!({"room": staged("m2", 7), "room_access_token":"proof"})) };
        world.snapshot(empty());
        world
    }

    fn snapshot(&mut self, r: Value) {
        self.fresh = r.clone();
        self.says.says.borrow_mut().push_back(News::Received(json!({"type":"snapshot","room":r})));
        self.turn();
    }

    fn turn(&mut self) {
        // The loop always has another timer waiting, so take a bounded number of steps.
        for _ in 0..40 {
            self.f.tasks.drain();
            let Some((id, work)) = self.f.io.take() else { continue };
            match work {
                Work::Timer(_) => self.f.io.deliver(id, Reply::Elapsed),
                Work::Silo { .. } => self.f.io.deliver(id, Reply::Native(Rc::new(
                    json!({"ok":{"content_id":"m2","type":"movie","title":"Second","versions":self.versions}})))),
                Work::Fetch { method, url, body, .. } => {
                    self.sent.push((method.to_string(), url.clone(), body));
                    if self.held.is_some_and(|part|url.contains(part)) { self.waiting.push(id); continue }
                    let (status, data) = if url.contains(STAGE) { self.staging.clone() }
                        else if url.ends_with("/rooms/one") { (self.reading, json!({"room": self.fresh, "room_access_token":"proof"})) }
                        else if url.contains(LIST) && !url.contains("/items/") { (self.listing, self.movies.clone()) }
                        else { (200, json!({"content_id":"m2","type":"movie","title":"Second","versions":self.versions})) };
                    self.answer(id, status, data);
                }
                Work::Pin(_) => unreachable!()
            }
        }
    }

    fn answer(&mut self, id: u64, status: u16, data: Value) {
        self.f.answer(id, status, data);
        self.f.tasks.drain();
    }

    fn press(&mut self, row: usize) { self.o.ui.choose(self.o.ui.current_panel(), row); self.turn() }
    fn back(&mut self) { self.o.ui.panel_back(self.o.ui.current_panel()); self.turn() }
    fn lobby(&self) -> bool { self.o.ui.panel_is("Watch Together") && !self.done.get() }
    fn titles(&self) -> bool { self.o.ui.panel_is("Choose a title") }
    fn confirming(&self) -> bool { self.o.ui.panel_is("Confirm title") }
    fn lists(&self) -> usize { self.sent.iter().filter(|s|s.1.contains(LIST) && !s.1.contains("/items/")).count() }
    fn writes(&self) -> Vec<&(String, String, String)> { self.sent.iter().filter(|s|s.0 != "GET").collect() }
    fn notices(&self) -> Vec<String> {
        std::iter::from_fn(||self.o.ui.take()).filter_map(|e|match e { Effect::Notice(words) => Some(words), _ => None }).collect()
    }
}

#[test]
fn an_empty_lobby_host_stages_one_recent_movie_and_nothing_plays() {
    let mut room = Room_::start();
    room.press(0);
    assert!(room.titles(), "{:?} {:?}", room.sent, room.notices());
    let list = &room.sent.iter().find(|s|s.1.contains(LIST)).unwrap().1;
    for part in ["type=movie", "sort=-added_at", "limit=24"] { assert!(list.contains(part), "{list}") }
    room.press(0);
    assert!(room.confirming() && room.writes().is_empty());
    room.press(1);
    let writes = room.writes();
    assert_eq!(writes.len(), 1, "{:?} {:?}", room.sent, room.notices());
    assert!(writes[0].0 == "PUT" && writes[0].1.ends_with("/rooms/one/staged-selection"));
    assert_eq!(serde_json::from_str::<Value>(&writes[0].2).unwrap(), json!({"content_id":"m2","file_id":"7"}));
    assert!(room.lobby());
}

#[test]
fn cancel_and_back_return_to_the_lobby_while_listing_checking_or_browsing() {
    for use_back in [false, true] {
        let mut room = Room_::start();
        room.held = Some(LIST);
        room.press(0);
        if use_back { room.back() } else { room.press(0) }
        assert!(room.lobby());
        let late = room.waiting.pop().unwrap();
        room.answer(late, 200, room.movies.clone());
        room.turn();
        assert!(room.lobby());

        room.held = None;
        room.press(0);
        assert!(room.titles());
        room.back();
        assert!(room.lobby() && room.writes().is_empty());
    }
}

#[test]
fn a_room_that_moves_on_while_titles_load_keeps_its_own_selection() {
    let mut room = Room_::start();
    room.held = Some(LIST);
    room.press(0);
    // The socket is still read with the request out.
    room.held = None;
    room.snapshot(staged("m2", 9));
    assert!(room.lobby());
    let late = room.waiting.pop().unwrap();
    room.answer(late, 200, room.movies.clone());
    room.turn();
    assert!(room.lobby() && room.writes().is_empty());
}

#[test]
fn an_unanswered_or_refused_choice_is_reported_once_and_never_resent() {
    for refused in [false, true] {
        let mut room = Room_::start();
        room.press(0);
        if refused { room.staging = (409, json!({})) } else { room.held = Some(STAGE) }
        room.notices();
        room.press(0);
        room.press(1);
        if !refused {
            room.back();
            assert!(room.o.ui.panel_is("Watch Together") && !room.done.get(), "Back cannot leave mid-write");
            std::thread::sleep(std::time::Duration::from_millis(600));
            room.turn();
        }
        let said = room.notices();
        assert_eq!(said, [if refused { "The room changed or ended." } else { "Room update unconfirmed." }]);
        assert_eq!(room.writes().len(), 1);
        assert!(room.lobby());
    }
}

#[test]
fn no_movies_means_no_choice_and_the_room_stays() {
    let mut room = Room_::start();
    room.movies = json!({"items":[]});
    room.notices();
    room.press(0);
    assert!(room.titles() && room.notices().is_empty() && room.writes().is_empty());
}

#[test]
fn losing_the_host_seat_or_the_viewer_while_browsing_writes_nothing() {
    let mut room = Room_::start();
    room.press(0);
    assert!(room.titles());
    let shown = room.o.ui.current_panel();
    let mut guest = empty();
    guest["self_role"] = "guest".into();
    guest["self_can_manage_room"] = false.into();
    room.snapshot(guest);
    assert!(room.lobby());
    room.o.ui.choose(shown, 0);
    room.turn();
    assert!(room.writes().is_empty());

    let mut room = Room_::start();
    room.press(0);
    room.o.ui.forget();
    room.press(0);
    assert!(room.done.get() && room.writes().is_empty());
}

// A lobby with "m2" staged: Start Playback, then Change title.
const CHANGE: usize = 1;

fn replacing() -> Room_ {
    let mut room = Room_::start();
    room.snapshot(staged("m2", 9));
    room.notices();
    room.press(CHANGE);
    assert!(room.titles(), "{:?}", room.sent);
    room.press(0);
    assert!(room.confirming(), "{:?}", room.sent);
    room
}

#[test]
fn a_replacement_reads_the_room_again_and_then_writes_once() {
    let mut room = replacing();
    assert!(room.writes().is_empty());
    let before = room.sent.len();
    room.press(1);
    let after: Vec<_> = room.sent[before..].iter().filter(|s|s.1.contains("/rooms/one")).map(|s|(s.0.as_str(), s.1.rsplit('/').next().unwrap())).collect();
    assert_eq!(after, [("GET", "one"), ("PUT", "staged-selection")]);
    assert!(!room.sent.iter().any(|s|s.1.ends_with("/selection") || s.1.ends_with("/playback/start")));
    assert!(room.lobby());
}

#[test]
fn cancel_back_and_close_leave_the_chosen_title_alone() {
    for way in 0..2 {
        let mut room = replacing();
        if way == 0 { room.press(0) } else { room.back() }
        assert!(room.lobby() && room.writes().is_empty());
    }
    let mut room = Room_::start();
    room.press(0);
    // One movie, then Close.
    room.press(1);
    assert!(room.lobby() && room.writes().is_empty());
}

#[test]
fn a_room_that_changed_since_the_title_was_shown_is_not_written() {
    // The socket says so while the question is up.
    for change in ["generation", "selection_revision", "selected_content_id", "selected_file_id", "selected_library_id"] {
        let mut room = replacing();
        let shown = room.o.ui.current_panel();
        let mut next = staged("m2", 9);
        next["generation"] = 3.into();
        if change == "selection_revision" { next[change] = 2.into() }
        if change == "selected_content_id" { next[change] = Value::Null }
        if change == "selected_file_id" { next[change] = 11.into() }
        if change == "selected_library_id" { next[change] = 5.into() }
        room.snapshot(next);
        assert!(room.lobby(), "{change}");
        assert_eq!(room.notices(), ["The room changed or ended."]);
        room.o.ui.choose(shown, 1);
        room.turn();
        assert!(room.writes().is_empty());
    }
    // Only the read before the write says so.
    let mut room = replacing();
    room.fresh = staged("m2", 9);
    room.fresh["generation"] = 3.into();
    room.press(1);
    assert!(room.writes().is_empty() && room.lobby());
    assert_eq!(room.notices(), ["The room changed or ended."]);
}

#[test]
fn a_failed_list_is_asked_again_only_when_the_host_says() {
    let mut room = Room_::start();
    room.listing = 500;
    room.press(0);
    assert!(room.titles());
    let asked = room.lists();
    room.turn();
    room.turn();
    assert_eq!(room.lists(), asked, "no retry of its own");
    room.listing = 200;
    room.press(0);
    assert_eq!(room.lists(), asked + 1);
    room.press(0);
    assert!(room.confirming());

    let mut room = Room_::start();
    room.listing = 500;
    room.press(0);
    room.press(1);
    assert!(room.lobby() && room.writes().is_empty());
}

#[test]
fn after_an_unconfirmed_write_the_next_one_starts_from_a_fresh_read() {
    let mut room = replacing();
    room.held = Some(STAGE);
    room.press(1);
    std::thread::sleep(std::time::Duration::from_millis(600));
    room.turn();
    assert_eq!(room.notices(), ["Room update unconfirmed."]);
    assert_eq!(room.writes().len(), 1);
    room.held = None;
    room.press(CHANGE);
    room.press(0);
    assert_eq!(room.writes().len(), 1);
    let before = room.sent.len();
    room.press(1);
    let after: Vec<_> = room.sent[before..].iter().filter(|s|s.1.contains("/rooms/one")).map(|s|s.0.as_str()).collect();
    assert_eq!(after, ["GET", "PUT"]);
}

#[test]
fn a_refused_read_or_write_is_said_once_and_keeps_the_room() {
    for status in [403, 409] {
        for on_read in [false, true] {
            let mut room = replacing();
            if on_read { room.reading = status } else { room.staging = (status, json!({})) }
            room.press(1);
            let said = if status == 409 { "The room changed or ended." }
                else { "Watch Party is not available for this profile on this server." };
            assert_eq!(room.notices(), [said], "{status} {on_read}");
            assert_eq!(room.writes().len(), usize::from(!on_read));
            assert!(room.lobby());
        }
    }
}

#[test]
fn a_reply_naming_another_title_is_not_accepted() {
    let mut room = replacing();
    room.staging = (200, json!({"room": staged("else", 7), "room_access_token":"proof"}));
    room.held = Some(STAGE);
    room.press(1);
    room.held = None;
    let id = room.waiting.pop().unwrap();
    // The socket still shows our title, so only the reply disagrees.
    room.answer(id, 200, room.staging.1.clone());
    room.turn();
    assert!(room.notices().contains(&"The room changed or ended.".to_string()));
    assert_eq!(room.writes().len(), 1);
}

#[test]
fn another_file_for_the_same_title_is_checked_before_it_can_start() {
    for playable in [true, false] {
        let mut room = replacing();
        if playable { room.versions = json!([{"file_id":7},{"file_id":8}]) }
        room.staging = (200, json!({"room": staged("m2", 8), "room_access_token":"proof"}));
        // The check of the proposed file happened before this reply.
        room.press(1);
        let said = room.notices();
        assert_eq!(said, [if playable { "The server chose another version of this title." }
            else { "This title isn't available to your profile, so it can't play on this device." }]);
        assert!(room.lobby());
        // Start Playback is the first row only when the file can be played.
        if !playable {
            room.press(0);
            assert!(room.titles());
        }
        assert!(!room.sent.iter().any(|s|s.1.ends_with("/playback/start")));
    }
}

#[test]
fn a_late_reply_does_not_undo_a_newer_snapshot() {
    let mut room = replacing();
    room.held = Some(STAGE);
    room.press(1);
    let mut newer = staged("m2", 7);
    newer["generation"] = 5.into();
    room.snapshot(newer);
    room.held = None;
    let id = room.waiting.pop().unwrap();
    room.answer(id, 200, json!({"room": staged("m2", 7), "room_access_token":"proof"}));
    room.turn();
    assert!(room.lobby());
    // The next replacement is judged against generation 5, which the fresh read confirms.
    room.press(CHANGE);
    room.press(0);
    room.press(1);
    assert_eq!(room.writes().len(), 2, "{:?}", room.notices());
}
