//! Control messages can arrive while a different HTTP request is in flight.
use super::*;
use crate::socket::{News, Order as Socket};

const TICKET: &str = "/playback/sessions/s1/control/ws-ticket";
const PROTOCOL: &str = "silo.playback-control.v2";
fn credential() -> Value { json!({"ticket":"fixture", "protocol":PROTOCOL, "expires_in":30, "max_connection_seconds":14400}) }

fn started() -> Trial {
    let mut t = Trial::new();
    t.open(1, json!({}));
    t.watch(1);
    let caps = t.asked("/capabilities");
    t.answer(&caps, 200, json!({"installation_id":"i","features":["plan_invalidated_v1"]}));
    let start = t.asked("/start");
    assert!(start["body"]["client_features"].as_array().unwrap().contains(&json!("plan_invalidated_v1")));
    t.answer(&start, 200, plan("s1", 8, "/movie"));
    t.dress(1);
    t.extras(1, json!({}));
    t.picture();
    t
}

pub(super) fn connect(t: &mut Trial) -> u64 {
    let ticket = t.asked(TICKET);
    let key = ticket["id"].as_u64().unwrap();
    assert_eq!(ticket["method"], "POST");
    assert_eq!(ticket["body"], json!({"installation_id":"i"}));
    t.answer(&ticket, 200, credential());
    let Socket::Open { key: actual, address, protocol, ticket } = t.sockets.remove(0) else { panic!("no socket") };
    assert_eq!(actual, key);
    assert_eq!(protocol, PROTOCOL);
    assert!(address.0 == "wss://silo.test/api/v2/playback/sessions/s1/control/ws" && ticket.0 == "fixture");
    t.socket(key, News::Opened);
    let hello = t.sent(key);
    assert_eq!(hello["type"], "hello");
    assert_eq!(hello["session_id"], "s1");
    assert!(!text(&hello["client"]["name"]).is_empty() && !text(&hello["client"]["version"]).is_empty());
    assert!(hello["capabilities"]["commands"].as_array().unwrap().contains(&json!("plan_invalidated")));
    key
}

impl Trial {
    fn socket(&mut self, key: u64, event: News) { self.films.socket(self.now, key, &event); self.take() }
    fn sent(&mut self, key: u64) -> Value {
        let Socket::Send(actual, frame) = self.sockets.remove(0) else { panic!("no message") };
        assert_eq!(actual, key);
        frame
    }
    fn status(&mut self, key: u64, id: &str, status: &str) {
        let kind = if status == "accepted" { "ack" } else { "result" };
        assert_eq!(self.sent(key), json!({"type":kind,"status":status,"command_id":id,"session_id":"s1"}));
    }
    fn withdraw(&mut self, key: u64, id: &str, plan: &str) {
        self.socket(key, News::Received(json!({"type":"command","name":"plan_invalidated","command_id":id,"session_id":"s1","deadline_ms":8000,
            "payload":{"plan_id":plan, "reason":"video_copy_unsafe"}})));
        self.status(key, id, "accepted");
    }
}
fn replacement() -> Value {
    let mut v = plan("s1", 8, "/new");
    v["playback_plan"]["plan_id"] = "p2".into();
    v["playback_plan"]["plan_attempt_key"] = "k2".into();
    v
}

#[test]
fn older_servers_and_discarded_tickets_cannot_open_a_socket() {
    let t = Trial::playing("/film");
    assert!(t.quiet(TICKET) && t.sockets.is_empty());
    let mut t = started();
    let ask = t.asked(TICKET);
    t.tell(json!({"do":"stop"}));
    t.open(2, json!({}));
    t.answer(&ask, 200, credential());
    assert!(t.sockets.is_empty());
    let mut t = started();
    let ask = t.asked(TICKET);
    let mut wrong = credential();
    wrong["protocol"] = "other".into();
    t.answer(&ask, 200, wrong);
    assert!(t.sockets.is_empty());
    t.wait(999); assert!(t.quiet(TICKET));
    t.wait(1); connect(&mut t);
}

#[test]
fn a_refused_ticket_waits_for_the_server_and_a_410_ends_the_play() {
    let mut t = started();
    let ask = t.asked(TICKET);
    t.tell(json!({"do":"answer","id":ask["id"],"status":503,"wait":7,"body":"{}"}));
    t.wait(6999); assert!(t.quiet(TICKET));
    t.wait(1);
    let ask = t.asked(TICKET);
    t.answer(&ask, 410, problem("playback_session_paused_timeout"));
    assert!(text(&t.over()["notice"]).contains("paused"));
    t.wait(100_000);
    assert!(t.quiet(TICKET) && t.quiet("/start") && t.sockets.is_empty());
}

#[test]
fn a_stale_withdrawal_is_a_no_op_and_a_live_one_excludes_the_route() {
    let mut t = started();
    let key = connect(&mut t);
    t.withdraw(key, "old", "old-plan");
    t.status(key, "old", "completed");
    assert!(t.quiet("/replan"));
    t.progress(54_000, State::Paused);
    t.withdraw(key, "one", "p");
    let ask = t.asked("/replan");
    let body = &ask["body"];
    assert_eq!(body["operation"], "failure_recovery");
    assert_eq!(body["failure"]["classification"], "video_copy_unsafe");
    assert_eq!(body["position_seconds"], 54.0);
    assert_eq!(body["attempted_plan_keys"], json!(["k"]));
    assert_eq!(body["failed_plan_id"], "p");
    t.withdraw(key, "one", "p");
    t.withdraw(key, "two", "p");
    assert!(t.quiet("/replan") && t.sockets.is_empty());
    t.answer(&ask, 200, replacement());
    assert!(t.sockets.is_empty());
    t.dress(1);
    assert_eq!(t.orders(), 2);
    assert_eq!(t.order().start_ms, 54_000);
    assert_eq!(t.player.last(), Some(&Command::Pause));
    t.status(key, "one", "completed");
    t.status(key, "two", "completed");
    t.withdraw(key, "one", "p2"); // replayed id
    t.status(key, "one", "completed");
    assert!(t.quiet("/replan"));
    t.withdraw(key, "three", "p2");
    let second = t.asked("/replan");
    assert_eq!(second["body"]["attempted_plan_keys"], json!(["k","k2"]));
    t.answer(&second, 200, plan("s1", 8, "/movie"));
    t.status(key, "three", "rejected");
    assert_eq!(t.player.last(), Some(&Command::Stop));
}

#[test]
fn a_renewal_in_flight_may_already_replace_the_withdrawn_plan() {
    let mut t = started();
    let key = connect(&mut t);
    t.wants(Want::NewLink, false);
    let ask = t.asked("/replan");
    t.withdraw(key, "a", "p");
    assert!(t.quiet("/replan") && t.sockets.is_empty());
    t.answer(&ask, 200, replacement());
    t.status(key, "a", "completed");
    assert!(t.quiet("/replan"));
    assert_eq!(t.orders(), 1);
    assert!(matches!(t.player.last(), Some(Command::Renew { .. })));
}

#[test]
fn a_late_or_refused_recovery_never_starts_another_session() {
    for case in ["repeated", "converted", "changed", "bad", "conflict", "timeout", "lost", "malformed"] {
        let mut t = started();
        let key = connect(&mut t);
        t.withdraw(key, "a", "p");
        let ask = t.asked("/replan");
        let mut v = replacement();
        match case {
            "repeated" => v["playback_plan"]["plan_attempt_key"] = "k".into(),
            "converted" => v["playback_plan"]["delivery"] = "hls".into(),
            "changed" => v["playback_plan"]["session_id"] = "elsewhere".into(),
            "bad" => v["playback_plan"]["stream"] = Value::Null,
            "malformed" => v["playback_plan"]["plan_id"] = "p".into(),
            "timeout" => { t.wait(7999); assert!(t.sockets.is_empty()); t.wait(1); }
            "lost" => t.socket(key, News::Closed),
            _ => {}
        }
        t.answer(&ask, if case == "conflict" { 409 } else { 200 }, v);
        if case != "lost" {
            t.status(key, "a", "rejected");
            assert_eq!(t.sockets.remove(0), Socket::Close(key));
        }
        assert_eq!(t.orders(), 1, "{case}");
        assert_eq!(t.player.last(), Some(&Command::Stop), "{case}");
        assert!(t.quiet("/start") && t.quiet("/replan"));
    }
}

#[test]
fn only_the_current_connection_can_control_its_own_session() {
    let mut t = started();
    let old = connect(&mut t);
    t.socket(old, News::Closed);
    t.wait(1000);
    let key = connect(&mut t);
    assert_ne!(key, old);
    let command = |name, session| News::Received(json!({"type":"command","command_id":name,"name":name,"session_id":session,"payload":{},
        "issued_by":{"kind":"admin"},"reason":"That is enough."}));
    let count = t.player.len();
    t.socket(old, command("stop", "s1"));
    t.socket(key, command("stop", "other"));
    assert_eq!(t.player.len(), count);
    assert!(t.sockets.is_empty());
    for (name, want) in [("pause", Command::Pause), ("unpause", Command::Resume), ("terminate", Command::Stop)] {
        t.socket(key, command(name,"s1"));
        t.status(key, name, "accepted");
        t.status(key, name, "completed");
        assert_eq!(t.player.last(), Some(&want));
    }
    assert_eq!(t.over()["notice"], "That is enough.");
    assert_eq!(t.sockets.remove(0), Socket::Close(key));
}

fn started_room() -> Trial {
    let mut t = Trial::new();
    t.open(1, json!({"room": 1, "start":0, "explicit":true, "choices":{"fileId":"7","pinsVersion":true},
        "remote":{"attempt":"webos:trial","paused":true}}));
    t.watch(1);
    let caps = t.asked("/capabilities");
    t.answer(&caps, 200, json!({"installation_id":"i","features":["plan_invalidated_v1"]}));
    let start = t.asked("/start");
    assert!(start["body"]["client_features"].as_array().unwrap().contains(&json!("plan_invalidated_v1")));
    t.answer(&start, 200, plan("s1", 7, "/movie"));
    t.dress(1);
    t.extras(1, json!({}));
    t.picture();
    t
}

#[test]
fn room_socket_never_applies_a_private_pause_or_reports_early_success() {
    let mut t = started_room();
    let key = connect(&mut t);
    t.player.clear();
    t.socket(key, News::Received(json!({"type":"command","command_id":"press","name":"unpause","session_id":"s1"})));
    t.status(key, "press", "accepted");
    assert!(t.player.is_empty(), "room transport belongs to the group");
    assert!(t.sockets.is_empty(), "wait for the room outcome");
    assert!(t.pages.iter().any(|m|m["is"]=="roomPress" && m["name"]=="play"));
}

#[test]
fn room_remote_termination_cannot_trigger_host_back() {
    let mut t = started_room();
    let key = connect(&mut t);
    t.socket(key, News::Received(json!({"type":"command","command_id":"term","name":"terminate","session_id":"s1"})));
    assert_ne!(t.over()["how"], "back");
}

#[test]
fn room_socket_confirms_only_the_current_viewers_outcome() {
    for accepted in [true, false] {
        let mut t = started_room();
        let key = connect(&mut t);
        t.player.clear();
        let send = |id:&str, session:&str| News::Received(json!({"type":"command","command_id":id,
            "name":"unpause","session_id":session,"deadline_ms":2000}));
        t.socket(key, send("press","retired"));
        assert!(t.sockets.is_empty());
        t.socket(key, send("press","s1"));
        t.status(key, "press", "accepted");
        t.socket(key, send("next","s1"));
        t.status(key, "next", "accepted");
        t.status(key, "next", "rejected");
        t.socket(key, send("press","s1"));
        t.status(key, "press", "accepted");
        assert_eq!(t.pages.iter().filter(|p|p["is"]=="roomPress" && p["control"]=="press").count(), 1);
        for (n,id) in [(2,"press"),(1,"next")] {
            t.tell(json!({"do":"roomResult","n":n,"control":id,"ok":true}));
            assert!(t.sockets.is_empty());
        }
        let sample=t.tell(json!({"do":"roomSample","n":1}));
        assert_eq!(sample["control"],"press");
        t.tell(json!({"do":"roomResult","n":1,"control":"press","ok":accepted}));
        let expected=if accepted { "completed" } else { "rejected" };
        t.status(key, "press", expected);
        t.tell(json!({"do":"roomResult","n":1,"control":"press","ok":true}));
        assert!(t.sockets.is_empty());
        t.socket(key, send("press","s1"));
        t.status(key, "press","accepted");
        t.status(key, "press",expected);
        assert!(t.player.is_empty());
        assert!(t.tell(json!({"do":"roomSample","n":1}))["control"].is_null());
    }
}

#[test]
fn room_socket_deadline_prevents_a_late_success() {
    let mut t = started_room();
    let key = connect(&mut t);
    t.player.clear();
    t.socket(key, News::Received(json!({"type":"command","command_id":"press",
        "name":"unpause","session_id":"s1","deadline_ms":900})));
    t.status(key, "press", "accepted");
    t.wait(899);
    assert!(t.sockets.is_empty());
    t.wait(1);
    t.status(key, "press","rejected");
    t.tell(json!({"do":"roomResult","n":1,"control":"press","ok":true}));
    assert!(t.sockets.is_empty() && t.player.is_empty());
    assert!(t.tell(json!({"do":"roomSample","n":1}))["control"].is_null());
}

#[test]
fn room_stop_keeps_the_position_last_reported_to_the_group() {
    for (state,expected) in [(State::Playing,41.5),(State::Paused,38.0)] {
        let mut t = started_room();
        t.progress(38_000, state);
        t.wait(3500);
        let sample=t.tell(json!({"do":"roomSample","n":1}));
        assert_eq!(sample["at"],expected);
        t.tell(json!({"do":"stop","n":1}));
        assert_eq!(t.over()["how"],"local");
        assert_eq!(t.over()["at"],expected);
        let stop=t.asked("/playback/s1");
        assert_eq!(stop["method"],"DELETE");
        assert_eq!(stop["body"]["position"],expected);
    }
}

#[test]
fn room_stop_waits_for_the_local_reader_before_retiring_the_server_session() {
    let mut t = started_room();
    t.films.desk.use_reader_receipts();
    t.progress(38_000, State::Playing);
    t.wait(3500);
    t.tell(json!({"do":"stop","n":1}));
    assert!(matches!(t.player.last(), Some(Command::Stop)));
    assert_eq!(t.over()["how"], "local");
    assert!(t.quiet("/playback/s1"));
    t.wait(75);
    assert!(t.quiet("/playback/s1"));
    t.films.desk.reader_stopped();
    t.films.tick(t.now);
    t.take();
    let stop = t.asked("/playback/s1");
    assert_eq!(stop["method"], "DELETE");
    assert_eq!(stop["body"]["position"], 41.5);
    t.wait(1200);
    assert!(t.quiet("/playback/s1"));
}

#[test]
fn room_stop_ignores_a_prior_receipt_and_falls_back_if_the_player_is_gone() {
    let mut t = started_room();
    t.films.desk.use_reader_receipts();
    // A previous order timed out but is still in the FIFO.
    t.films.desk.player(Command::Stop);
    t.tell(json!({"do":"stop","n":1}));
    t.films.desk.reader_stopped();
    t.films.tick(t.now);
    t.take();
    t.wait(200);
    assert!(t.quiet("/playback/s1"));
    t.wait(800);
    let request = t.asked("/playback/s1");
    assert_eq!(request["method"], "DELETE");
    t.films.desk.reader_stopped();
    t.films.tick(t.now);
    t.take();
    assert!(t.quiet("/playback/s1"));
}
