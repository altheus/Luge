use super::*;

const ATTEMPT: &str = "11111111-2222-4333-8444-555555555555";
fn remote(file: &str) -> Value {
    json!({
        "start":12.375,"explicit":true, "choices":{"fileId":file, "audioIndex":1, "subtitleOff":true},
        "remote":{"attempt":ATTEMPT, "paused":true}
    })
}

#[test]
fn a_moved_film_keeps_the_exact_attempt_file_pause_and_position_across_a_lost_reply() {
    let mut t = Trial::new();
    t.settings = json!({"player.resume_rewind_seconds":30});
    t.open(1, remote("7"));
    t.server();
    t.watch(1);
    let first = t.asked("/start");
    let sent = &first["body"];
    assert_eq!(sent["playback_attempt_id"], ATTEMPT);
    assert_eq!(sent["file_id"], "7");
    assert_eq!(sent["allow_alternate_versions"], false);
    assert_eq!(sent["start_position"], 12.375);
    assert_eq!(sent["audio_track_id"], "file:7:audio:1");
    assert_eq!(sent["quality_preference"], "original");
    t.answer(&first, 503, Value::Null);
    t.wait(1500);
    let again = t.asked("/start");
    assert_eq!(again["body"], *sent);
    let mut body = plan("s1", 7, "/file");
    body["playback_plan"]["selected_tracks"]["audio"]["index"] = 1.into();
    t.answer(&again, 200, body);
    t.dress(1);
    t.extras(1, json!({}));
    assert_eq!(t.order().start_ms, 12375);
    assert!(matches!(t.player.last(), Some(Command::Pause)));
}

#[test]
fn a_move_never_guesses_an_alternative_file_or_starts_a_multipart_title() {
    for case in ["missing", "multipart", "loan", "missing track"] {
        let mut t = Trial::new();
        let mut open = remote(if case == "missing" { "9" } else { "7" });
        if case == "loan" { open["temporary"] = true.into() }
        if case == "missing track" { open["choices"]["audioIndex"] = 4.into() }
        t.open(1, open);
        t.server();
        let mut wanted = file(7, "1080p");
        if case == "multipart" {
            wanted["presentation_part_index"] = 1.into();
            wanted["presentation_part_total"] = 2.into();
        }
        t.tell(json!({"do":"watch","n":1,"watch":{"versions":[wanted, file(8, "2160p")]}}));
        assert!(t.quiet("/start") && t.films.play.is_none(), "{case}");
    }
}

#[test]
fn a_move_stops_the_wrong_file_before_reporting_failure_and_cannot_create_a_second_attempt() {
    for case in ["different", "missing", "fresh"] {
        let mut t = Trial::new();
        t.open(1, remote("7"));
        t.server();
        t.watch(1);
        let start = t.asked("/start");
        if case == "fresh" {
            t.answer(&start, 200, json!({"terminal":{"reason":"unavailable","retryable":true}}));
        } else {
            let mut answer = plan("s1", 8, "/file");
            if case == "missing" { answer["playback_plan"]["effective_media_file_id"] = Value::Null }
            t.answer(&start, 200, answer);
            let stop = t.asked("/playback/s1");
            assert_eq!(stop["method"], "DELETE");
            assert!(stop["body"].get("position").is_none());
            assert!(!t.pages.iter().any(|m| m["is"] == "stopped"));
            t.answer(&stop, 204, Value::Null);
        }
        t.wait(12000);
        assert!(t.quiet("/start") && t.films.play.is_none(), "{case}");
        assert_eq!(t.orders(), 0);
        assert_eq!(t.pages.iter().filter(|m| m["is"] == "stopped").count(), 1);
    }
}

#[test]
fn retrying_a_lost_stop_keeps_its_id_and_final_sample_until_the_reply() {
    let mut t = Trial::playing("/file");
    t.picture();
    t.tell(json!({"do":"stop","n":1}));
    let stop = t.asked("/playback/s1");
    assert_eq!(stop["body"]["position"], 43.0);
    t.answer(&stop, 0, Value::Null);
    t.wait(600);
    let next = t.asked("/playback/s1");
    assert_eq!(next["body"], stop["body"]);
    assert!(!t.pages.iter().any(|m| m["is"] == "stopped"));
    t.answer(&next, 200, json!({"outcome":"replayed", "stop_id":stop["body"]["stop_id"]}));
    t.wait(10000);
    assert!(t.quiet("/playback/s1"));
    assert_eq!(t.pages.iter().filter(|m| m["is"] == "stopped").count(), 1);
}

impl Trial {
    fn visible(&mut self, visible: bool, free: bool) { self.films.foreground(self.now, visible, free); self.take() }
    fn viewer(&mut self, epoch: u64) {
        self.tell(json!({"do":"viewer","epoch":epoch,"server":"https://silo.test","user":"u","profile":"p"}));
    }
    fn device(&mut self, kind: &str) -> Value {
        let at = self.pages.iter().position(|m| m["is"] == "devices" && (m["route"] == kind || m["task"] == kind))
            .unwrap_or_else(|| panic!("no device {kind}"));
        self.pages.remove(at)
    }
    fn no_device(&self, kind: &str) -> bool {
        !self.pages.iter().any(|m| m["is"] == "devices" && (m["route"] == kind || m["task"] == kind))
    }
    fn device_answer(&mut self, request: &Value, status: u16, data: Value) {
        self.tell(json!({"do":"deviceAnswer","epoch":request["epoch"],"id":request["id"],"status":status,"data":data}));
    }
    fn roster(&self, revision: u64, commands: Value) -> Value {
        json!({"revision":revision, "server_ms":self.now+100000, "self_id":"this", "devices":[
            {"id":"this","name":"TV"}, {"id":"other","name":"Living room","session_id":"film","content_id":"m1","file_id":"7","position":45.3},
            {"id":"idle","name":"Bedroom"}], "commands":commands, "groups":[], "operations":[]})
    }
    fn online(&mut self) -> Value {
        self.visible(true,true);
        self.viewer(1);
        let caps = self.device("capabilities");
        self.device_answer(&caps,200,json!({"features":["remote_devices_v1","remote_sample_time_v1","playback_group_v1","playback_move_v1","playback_launch_v1"]}));
        let sync = self.device("sync");
        assert_eq!(sync["body"]["wait_ms"], 0);
        sync
    }
    fn offer(&self, action: &str, name: &str) -> Value {
        json!({"action":action,"id":name,"operation_action":"move","content_id":"m1","file_id":"7","paused":false,
            "position":12.375,"playback_attempt_id":ATTEMPT,"expires_at_ms":self.now+108000})
    }
}

#[test]
fn the_directory_belongs_only_to_the_visible_ordinary_viewer_on_an_eligible_server() {
    let mut t = Trial::new();
    t.viewer(1);
    assert!(t.no_device("capabilities"));
    t.visible(true,true);
    let caps = t.device("capabilities");
    t.viewer(2);
    t.device_answer(&caps,200,json!({"features":["remote_devices_v1"]}));
    let second = t.device("capabilities");
    t.device_answer(&second,200,json!({"features":["playback_group_v1"]}));
    t.wait(60000);
    assert!(t.no_device("sync"));
    t.tell(json!({"do":"viewer","epoch":3,"server":"s","user":"u","profile":"p","temporary":true}));
    assert!(t.no_device("capabilities"));
    let sync = t.online();
    t.visible(false,false);
    t.device_answer(&sync,200,t.roster(5,json!([t.offer("start","one")])));
    t.wait(10000);
    assert!(t.no_device("open") && t.no_device("sync"));
    t.visible(true,true);
    let sync = t.device("sync");
    t.tell(json!({"do":"viewer"}));
    t.device_answer(&sync,200,t.roster(6,json!([t.offer("start","two")])));
    assert!(t.no_device("open"));
}

#[test]
fn a_move_reports_started_only_after_the_right_picture_and_ended_only_after_a_durable_stop() {
    let mut t = Trial::new();
    let sync = t.online();
    let offer = t.offer("offer","invite");
    t.device_answer(&sync,200,t.roster(2,json!([offer])));
    let response = t.device("responses");
    assert_eq!(response["body"],json!({"command_id":"invite","result":"ready"}));
    let command = t.offer("start","begin");
    t.device_answer(&response,200,t.roster(3,json!([command])));
    let open = t.device("open");
    assert_eq!(open["start"]["remote"]["attempt"], ATTEMPT);
    assert_eq!(t.tell(json!({"do":"deviceReady","epoch":1,"id":"begin"})), true);
    let mut start = open["start"].clone();
    start["start"] = start["position"].clone();
    start["kind"] = "Movie".into(); start["user"] = "u".into();
    t.open(1,start); t.server(); t.watch(1);
    let start = t.asked("/start");
    assert_eq!(start["body"]["playback_attempt_id"], ATTEMPT);
    t.answer(&start, 200, plan("s1",7,"/file"));
    let index = t.pages.iter().position(|p| p["is"] == "dress").unwrap();
    t.pages.remove(index);
    t.tell(json!({"do":"dress","n":1,"dress":{"title":{"main":"A"},"subtitle":-1}}));
    t.extras(1,json!({}));
    assert!(t.no_device("responses"));
    t.event(Event::Started{order_id:"old".into(),at_ms:12375,took:Default::default()});
    assert!(t.no_device("responses"));
    t.event(Event::Started{order_id:t.order().id.clone(),at_ms:12375,took:Default::default()});
    let started = t.device("responses");
    assert_eq!(started["body"],json!({"command_id":"begin","result":"started","session_id":"s1","position":12.375,"sampled_at_ms":101000}));
    t.device_answer(&started,503,Value::Null);
    t.wait(250);
    let retry = t.device("responses");
    assert_eq!(retry["body"], started["body"]);
    let mut stop = t.offer("yield","give");
    stop["session_id"] = "s1".into();
    t.device_answer(&retry,200,t.roster(4,json!([stop])));
    let delete = t.asked("/playback/s1");
    assert_eq!(delete["body"]["position"],12.625);
    assert!(t.no_device("responses"));
    t.answer(&delete,0,Value::Null);
    t.wait(500);
    let again = t.asked("/playback/s1");
    assert_eq!(again["body"],delete["body"]);
    assert!(t.no_device("responses"));
    t.answer(&again,200,json!({"outcome":"replayed","stop_id":delete["body"]["stop_id"]}));
    assert_eq!(t.device("responses")["body"],json!({"command_id":"give","result":"ended","session_id":"s1","position":12.625,"sampled_at_ms":101250}));
    assert!(t.films.play.is_none());
}

#[test]
fn commands_do_not_cross_session_deadline_hidden_picker_or_withdrawal() {
    let mut t = Trial::new();
    let sync = t.online();
    t.visible(true,false);
    t.device_answer(&sync,200,t.roster(2,json!([t.offer("offer","offer")])));
    let declined = t.device("responses");
    assert_eq!(declined["body"]["result"], "declined");
    t.visible(true,true);
    let mut expired = t.offer("start","expired");
    expired["expires_at_ms"] = 101000.into();
    t.device_answer(&declined,200,t.roster(3,json!([expired,t.offer("restore","now")])));
    assert_eq!(t.device("open")["id"],"now");
    let refresh = t.device("sync");
    t.device_answer(&refresh,200,t.roster(4,json!([])));
    assert_eq!(t.tell(json!({"do":"deviceReady","epoch":1,"id":"now"})),false);
    t.wait(200);
    let poll = t.device("sync");
    t.device_answer(&poll,200,t.roster(3,json!([t.offer("start","stale")])));
    assert!(t.no_device("open"));
    t.wait(200);
    let poll = t.device("sync");
    let mut stop = t.offer("stop","s");
    stop["session_id"] = "unrelated".into();
    t.device_answer(&poll,200,t.roster(5,json!([stop])));
    assert_eq!(t.device("responses")["body"]["result"],"failed");
    assert!(t.player.is_empty());
}

#[test]
fn a_controller_sends_only_current_targets_and_retries_the_exact_operation() {
    let mut t = Trial::new();
    let sync = t.online();
    t.device_answer(&sync,200,t.roster(1,json!([])));
    let mut message = json!({"do":"deviceOperation","epoch":1,"action":"move","source":"other","session":"old","targets":["idle"]});
    assert_eq!(t.tell(message.clone()),false);
    message["session"] = "film".into();
    assert_eq!(t.tell(message.clone()),true);
    let op = t.device("operations");
    assert_eq!(op["body"]["session_id"],"film");
    assert_eq!(op["body"]["target_ids"],json!(["idle"]));
    assert!(super::super::devices::wire::uuid(&op["body"]["id"]));
    t.device_answer(&op,0,Value::Null);
    t.wait(250);
    let retry = t.device("operations");
    assert_eq!(retry["body"],op["body"]);
    let mut done = t.roster(2,json!([]));
    done["operations"] = json!([{"id":op["body"]["id"],"status":"completed","action":"move"}]);
    t.device_answer(&retry,200,done);
    assert_eq!(t.device("notice")["words"],"Playback moved.");
    message["action"] = "seek".into();
    message["targets"] = json!([]);
    assert_eq!(t.tell(message.clone()),false);
    message["position"] = 0.into();
    assert_eq!(t.tell(message),true);
    assert_eq!(t.device("operations")["body"]["position"],0);
}

impl Trial {
    fn shared() -> (Self, Value) {
        let mut t = Trial::playing("/file");
        let p = t.films.play.as_mut().unwrap();
        p.open["user"] = "u".into(); p.open["kind"] = "Movie".into();
        t.picture();
        let sync = t.online();
        let mut roster = t.roster(2,json!([]));
        roster["devices"] = json!([
            {"id":"this","session_id":"s1","content_id":"m1","file_id":"8","position":43,"group_id":"g"},
            {"id":"other","session_id":"lead","content_id":"m1","file_id":"8","position":43,"group_id":"g","leader":true}
        ]);
        t.device_answer(&sync,200,roster.clone());
        (t, roster)
    }
}

#[test]
fn the_group_controls_wait_for_the_leader_and_coalesce_bursts_without_echoing() {
    let (mut t, mut roster) = Trial::shared();
    t.tell(json!({"do":"command","name":"pause"}));
    assert!(!t.player.contains(&Command::Pause));
    let op = t.device("operations");
    let id = &op["body"]["id"];
    assert_eq!(op["body"], json!({"id":id,"action":"pause","source_id":"other","session_id":"lead"}));
    for n in [30, 40, 50] { t.tell(json!({"do":"command","name":"seek","seconds":n})); }
    assert!(t.no_device("operations") && !t.player.iter().any(|c| matches!(c,Command::Seek {..})));
    roster["revision"] = 3.into();
    roster["operations"] = json!([{"id":id,"action":"pause","status":"pending"}]);
    roster["commands"] = json!([{"action":"pause","id":"control","operation_id":id,"operation_action":"pause",
        "session_id":"s1","paused":true,"execute_at_ms":101500,"expires_at_ms":108000}]);
    t.device_answer(&op,200,roster.clone());
    t.wait(499); assert!(!t.player.contains(&Command::Pause));
    t.wait(1); assert!(t.player.contains(&Command::Pause));
    assert!(t.no_device("responses"));
    t.progress(43500, State::Paused);
    let response = t.device("responses");
    assert_eq!(response["body"]["result"], "applied");
    roster["commands"] = json!([]);
    roster["revision"] = 4.into();
    t.device_answer(&response,200,roster);
    let seek = t.device("operations");
    assert_eq!(seek["body"]["action"],"seek");
    assert_eq!(seek["body"]["position"].as_f64(),Some(50.0));
    assert_ne!(seek["body"]["id"], *id);
    assert!(t.no_device("operations"));
}

#[test]
fn if_the_group_is_unreachable_the_key_applies_here_once_but_never_on_the_next_film() {
    for leave in [false, true] {
        let (mut t, _) = Trial::shared();
        t.tell(json!({"do":"command","name":"seek","seconds":36}));
        let sent = t.device("operations");
        if leave { t.tell(json!({"do":"stop"})); t.open(2,json!({})); }
        t.wait(2499);
        assert!(!t.player.iter().any(|c| matches!(c,Command::Seek {..})));
        t.wait(1);
        t.device_answer(&sent,503,Value::Null);
        t.wait(1000);
        assert_eq!(t.player.iter().filter(|c| **c == (Command::Seek { to_ms:36000 })).count(), usize::from(!leave));
        assert!(t.no_device("operations"));
    }
}

#[test]
fn a_group_press_cannot_cross_orders_or_seek_another_episode() {
    let (mut t, mut roster) = Trial::shared();
    t.tell(json!({"do":"command","name":"pause","order":"last order"}));
    assert!(t.no_device("operations") && !t.player.contains(&Command::Pause));
    t.wait(200);
    let sync = t.device("sync");
    roster["devices"][1]["content_id"] = "m2".into();
    roster["revision"] = 3.into();
    t.device_answer(&sync,200,roster);
    t.tell(json!({"do":"command","name":"seek","seconds":13}));
    assert!(t.no_device("operations"));
    assert!(t.player.contains(&Command::Seek { to_ms:13000 }));
}

impl Trial {
    fn shared_episode() -> (Self, Value) {
        let (mut t, roster) = Self::shared();
        let p = t.films.play.as_mut().unwrap();
        p.open["kind"] = "Episode".into();
        p.open["series_id"] = "show".into();
        p.open["count"] = 1.into();
        (t, roster)
    }
    fn group_next(&mut self, mut roster: Value, session: &str) {
        self.wait(200);
        let poll = self.device("sync");
        roster["revision"] = 3.into();
        roster["server_ms"] = (self.now + 100000).into();
        roster["commands"] = json!([{"id":"yield-first","action":"yield","operation_action":"next","operation_id":"next-op",
            "session_id":session,"content_id":"m1","file_id":"8","expires_at_ms":self.now+108000}]);
        self.device_answer(&poll,200,roster);
    }
}

#[test]
fn a_group_is_never_told_the_tv_is_idle_while_its_next_episode_is_opening() {
    let (mut t,_) = Trial::shared_episode();
    t.wants(Want::Next,true);
    assert_eq!(t.over()["how"],"next");
    t.wait(400);
    assert!(t.no_device("sync"), "idle before the page opened the next episode");
    let stop = t.asked("/playback/s1");
    t.open(2,json!({"goes_on":true,"count":2,"kind":"Episode","item":"m2","user":"u"}));
    t.watch(2);
    t.answer(&stop,200,json!({"outcome":"stopped","stop_id":stop["body"]["stop_id"]}));
    let start = t.asked("/start");
    t.answer(&start,200,plan("s2",8,"/episode"));
    t.dress(2); t.extras(2,json!({}));
    t.wait(1300);
    assert!(t.no_device("sync"), "reported an episode without a picture");
    t.picture();
    let next = t.device("sync");
    assert_eq!(next["body"]["content_id"],"m2");
    assert_eq!(next["body"]["session_id"],"s2");
    assert_eq!(next["body"]["wait_ms"],0);
}

#[test]
fn the_episode_gap_ends_if_the_player_leaves_or_never_reaches_a_picture() {
    for opening in [true,false] {
        let (mut t,_) = Trial::shared_episode();
        t.wants(Want::Next,true);
        if opening { t.open(2,json!({"goes_on":true,"kind":"Episode","item":"m2","user":"u"})) }
        let limit = if opening { 20_000 } else { 5_000 };
        t.wait(limit - 1);
        assert!(t.no_device("sync"));
        t.wait(1);
        assert!(t.device("sync")["body"]["session_id"].is_null());
    }
}

#[test]
fn a_group_yield_for_an_episode_already_left_is_obsolete_and_never_ends_the_new_one() {
    let (mut t, roster) = Trial::shared_episode();
    t.group_next(roster,"last-session");
    t.wait(2000);
    assert!(t.no_device("responses"));
    assert!(t.quiet("/playback/s1"));
    assert!(t.films.play.is_some());
}

#[test]
fn a_group_next_keeps_the_unattended_count_and_the_same_sleep_deadline() {
    let (mut t, roster) = Trial::shared_episode();
    let deadline = t.now + 55_000;
    t.films.desk.sleep.at = Some(deadline);
    t.group_next(roster,"s1");
    let stop = t.asked("/playback/s1");
    assert!(t.no_device("responses"));
    t.answer(&stop,200,json!({"outcome":"stopped","stop_id":stop["body"]["stop_id"]}));
    let ended = t.device("responses");
    assert_eq!(ended["body"]["result"],"ended");
    let mut follow = t.offer("restore","resume-next");
    follow["operation_action"] = "next".into();
    follow["operation_id"] = "next-op".into();
    follow["content_id"] = "m2".into();
    t.device_answer(&ended,200,t.roster(4,json!([follow])));
    let mut next = t.device("open")["start"].clone();
    assert_eq!(t.tell(json!({"do":"deviceReady","epoch":1,"id":"resume-next"})),true);
    next["start"] = next["position"].clone();
    next["kind"] = "Episode".into(); next["user"] = "u".into(); next["count"] = 0.into();
    t.open(2,next);
    assert_eq!(t.films.desk.sleep.at,Some(deadline));
    assert_eq!(t.films.play.as_ref().unwrap().open["count"],2);
}

#[test]
fn group_autoplay_cannot_override_the_viewers_sleep_or_still_watching_limit() {
    for hold in ["sleep","limit","manual","settings unavailable","series unknown","guidance"] {
        let (mut t, roster) = Trial::shared_episode();
        let p = t.films.play.as_mut().unwrap();
        match hold {
            "sleep" => t.films.desk.sleep.episode = true,
            "limit" => p.open["count"] = 3.into(),
            "manual" => p.extras["plays_on"] = false.into(),
            "settings unavailable" => p.extras["plays_on"] = Value::Null,
            "series unknown" => p.open["series_id"] = Value::Null,
            _ => p.open["guided"] = true.into(),
        }
        t.group_next(roster,"s1");
        assert!(t.quiet("/playback/s1"),"closed with {hold}");
        assert_eq!(t.device("responses")["body"]["result"],"failed");
        assert!(t.device("sync")["body"]["session_id"].is_null());
        assert!(t.films.play.is_some());
    }
}

#[test]
fn a_group_next_waits_for_the_viewers_autoplay_setting() {
    for auto in [true, false] {
        let (mut t, roster) = Trial::shared_episode();
        t.films.play.as_mut().unwrap().extras = json!({});
        t.group_next(roster,"s1");
        t.wait(400);
        assert!(t.quiet("/playback/s1") && t.no_device("responses"));
        t.extras(1,json!({"plays_on":auto}));
        if auto {
            assert_eq!(t.asked("/playback/s1")["method"],"DELETE");
        } else {
            assert_eq!(t.device("responses")["body"]["result"],"failed");
            assert!(t.quiet("/playback/s1"));
        }
    }
}

#[test]
fn a_move_accepts_a_replayed_receipt_but_never_an_unrelated_fresh_stop_id() {
    for (outcome, other, expected) in [("stopped",ATTEMPT,"failed"),("replayed",ATTEMPT,"ended"),("replayed","invalid","failed")] {
        let (mut t, roster) = Trial::shared_episode();
        t.group_next(roster,"s1");
        let stop = t.asked("/playback/s1");
        t.answer(&stop,200,json!({"outcome":outcome,"stop_id":other}));
        assert_eq!(t.device("responses")["body"]["result"],expected);
    }
}

#[test]
fn the_latest_group_episode_supersedes_one_already_opening_without_leaking_a_session() {
    let (mut t, roster) = Trial::shared_episode();
    let deadline = t.now + 55_000;
    t.films.desk.sleep.at = Some(deadline);
    t.films.play.as_mut().unwrap().watch["series_id"] = "show".into();
    t.group_next(roster,"s1");
    let stop = t.asked("/playback/s1");
    t.answer(&stop,200,json!({"outcome":"stopped","stop_id":stop["body"]["stop_id"]}));
    let ended = t.device("responses");
    let mut follow = t.offer("restore","resume-next");
    follow["operation_action"] = "next".into();
    follow["operation_id"] = "next-op".into();
    follow["content_id"] = "m2".into();
    t.device_answer(&ended,200,t.roster(4,json!([follow])));
    let mut next = t.device("open")["start"].clone();
    next["start"] = next["position"].clone();
    next["kind"] = "Episode".into();
    next["user"] = "u".into();
    t.open(2,next);
    t.watch(2);
    let old = t.asked("/start");
    let poll = t.device("sync");
    follow["id"] = "skip-again".into();
    follow["content_id"] = "m3".into();
    follow["playback_attempt_id"] = "99999999-2222-4333-8444-555555555555".into();
    t.device_answer(&poll,200,t.roster(5,json!([follow])));
    assert!(t.films.play.is_none());
    assert!(t.no_device("responses"), "do not reject the replacement during the close");
    assert!(t.no_device("open"), "wait for the previous start");
    assert_eq!(t.tell(json!({"do":"deviceReady","epoch":1,"id":"resume-next"})),false);
    t.answer(&old,200,plan("late",7,"/old-episode"));
    let stop = t.asked("/playback/late");
    assert!(t.no_device("open"));
    t.answer(&stop,200,json!({"outcome":"stopped","stop_id":stop["body"]["stop_id"]}));
    let mut real = t.device("open")["start"].clone();
    assert_eq!(real["item"],"m3");
    assert_eq!(real["episode"]["series"],"show");
    assert_eq!(t.tell(json!({"do":"deviceReady","epoch":1,"id":"skip-again"})),true);
    real["start"] = real["position"].clone();
    real["kind"] = "Episode".into();
    real["user"] = "u".into();
    t.open(3,real);
    assert_eq!(t.films.desk.sleep.at,Some(deadline));
    assert_eq!(t.films.play.as_ref().unwrap().open["count"],2);
    assert_eq!(t.orders(),1);
}

#[test]
fn grouped_toggles_follow_the_latest_press_while_the_leader_is_answering() {
    for (count, expected) in [(2, "play"), (3, "pause"), (4, "play")] {
        let (mut t, mut roster) = Trial::shared();
        t.tell(json!({"do":"command", "name":"play_pause"}));
        let first = t.device("operations");
        assert_eq!(first["body"]["action"], "pause");
        for _ in 1..count { t.tell(json!({"do":"command", "name":"play_pause"})); }
        assert!(t.no_device("operations") && !t.player.contains(&Command::Pause));
        roster["revision"] = 3.into();
        roster["operations"] = json!([{"id":first["body"]["id"],"action":"pause","status":"completed"}]);
        t.device_answer(&first, 200, roster);
        let last = t.device("operations");
        assert_eq!(last["body"]["action"], expected, "{count} presses");
        assert!(t.no_device("operations"));
    }
}

#[test]
fn sync_keeps_the_confirmed_pause_while_the_replacement_is_loading() {
    for (before, request) in [(State::Paused, "play"), (State::Playing, "pause")] {
        let mut t = Trial::playing("/f");
        let p = t.films.play.as_mut().unwrap();
        p.open["user"] = "u".into();
        p.open["kind"] = "Movie".into();
        t.picture();
        t.progress(44_000, before);
        let outgoing = t.order().id.clone();
        t.fails(Failure::Network);
        let ask = t.asked("/replan");
        t.tell(json!({"do":"command", "name":request}));
        t.answer(&ask, 200, plan("s1", 8, "/g"));
        t.dress(1);
        assert_eq!(t.orders(), 2);
        t.progress(44_000, State::Buffering);
        t.event(Event::Progress { order_id: outgoing, at_ms: 45_000, state: if request == "play" { State::Playing } else { State::Paused } });
        // Inspect the outgoing sync request while waiting for the new picture.
        let loading = t.online();
        assert_eq!(loading["body"]["paused"], before == State::Paused, "{request}");
        t.picture();
        t.progress(44_000, if request == "play" { State::Playing } else { State::Paused });
        t.device_answer(&loading, 200, t.roster(2, json!([])));
        let confirmed = t.device("sync");
        assert_eq!(confirmed["body"]["paused"], request == "pause");
    }
}

#[test]
fn buffering_does_not_report_a_resume_to_the_origin() {
    let mut t = Trial::playing("/f");
    t.picture();
    t.progress(44_000, State::Paused);
    let report = t.asked("/progress");
    t.answer(&report, 200, json!({}));
    t.progress(44_000, State::Buffering);
    assert!(t.quiet("/progress"));
    t.wait(10_000);
    let report = t.asked("/progress");
    assert_eq!(report["body"]["is_paused"], true);
    t.answer(&report, 200, json!({}));
    t.progress(45_000, State::Playing);
    assert_eq!(t.asked("/progress")["body"]["is_paused"], false);
}
