//! Recovery at the boundary between the Silo session and the player. The clock
//! advances explicitly. No socket, decoder or physical remote is simulated here.
use super::*;

mod rc50;

fn command(t: &mut Trial, name: &str) {
    assert_eq!(t.tell(json!({ "do": "command", "name": name })), Value::Null);
}

#[test]
fn a_slow_first_open_and_replacement_do_not_rewind_twice_or_accept_a_late_pause() {
    let mut t = Trial::playing("https://node.test/f");
    let first = t.order().id.clone();
    assert_eq!(t.order().start_ms, 43_000);
    t.wait(26_000);
    t.fails(Failure::Network);
    let ask = t.asked("/replan");
    t.wait(700);
    t.answer(&ask, 200, plan("s1", 8, "/g"));
    t.dress(1);
    assert_ne!(t.order().id, first);
    assert_eq!((t.orders(), t.order().start_ms), (2, 43_000));
    t.wait(5_997);
    t.picture();
    t.wait(3_000);
    t.progress(46_000, State::Paused);
    t.wait(4_000);
    t.progress(46_000, State::Playing);
    t.wait(6_000);
    seek(&mut t, 82.0);
    assert!(matches!(t.player.last(), Some(Command::Seek { to_ms: 82_000 })));
    t.progress(82_000, State::Playing);
    t.event(Event::Progress { order_id: first, at_ms: 43_000, state: State::Paused });
    let seen = t.tell(json!({ "do": "snapshot" }));
    assert_eq!(seen["isPlaying"], true);
    assert_eq!(seen["currentTime"], 82.0);
    assert!(t.quiet("/replan"));
}

#[test]
fn the_last_pause_or_play_while_recovering_controls_the_replacement() {
    for (before, request, paused) in [
        (State::Playing, "pause", true),
        (State::Paused, "play", false),
    ] {
        let mut t = Trial::playing("/f");
        t.picture();
        t.progress(46_000, before);
        t.fails(Failure::Network);
        let ask = t.asked("/replan");
        command(&mut t, request);
        t.answer(&ask, 200, plan("s1", 8, "/g"));
        t.dress(1);
        assert_eq!((t.orders(), t.order().start_ms), (2, 46_000));
        assert_eq!(matches!(t.player.last(), Some(Command::Pause)), paused, "{request}");
    }
}

#[test]
fn the_latest_command_overrides_an_old_sample_and_toggles_apply_in_order() {
    for (keys, paused) in [
        (["pause", "play_pause"], false),
        (["play", "play_pause"], true),
        (["play_pause", "play_pause"], false),
    ] {
        let mut t = Trial::playing("/f");
        t.picture();
        t.fails(Failure::Network);
        let ask = t.asked("/replan");
        for key in keys { command(&mut t, key); }
        t.progress(44_000, if paused { State::Playing } else { State::Paused });
        // A late sample from the failed order must not advance or resume it.
        let snapshot = t.tell(json!({ "do": "snapshot" }));
        assert_eq!(snapshot["isBuffering"], true);
        assert_eq!(snapshot["currentTime"], 43.0);
        t.answer(&ask, 200, plan("s1", 8, "/g"));
        t.dress(1);
        assert_eq!(matches!(t.player.last(), Some(Command::Pause)), paused, "{keys:?}");
        t.picture();
        t.progress(45_000, State::Playing);
        command(&mut t, "play_pause");
        assert!(matches!(t.player.last(), Some(Command::Pause)));
    }
}

#[test]
fn a_link_renewed_in_place_does_not_leave_a_pause_on_the_next_order() {
    let mut t = Trial::playing("/f");
    t.picture();
    t.wants(Want::NewLink, false);
    let renewal = t.asked("/replan");
    command(&mut t, "pause");
    t.answer(&renewal, 200, plan("s1", 8, "/g"));
    assert_eq!(t.orders(), 1);
    t.progress(100_000, State::Paused);
    t.progress(101_000, State::Playing);
    t.fails(Failure::Network);
    let again = t.asked("/replan");
    t.answer(&again, 200, plan("s1", 8, "/h"));
    t.dress(1);
    assert_eq!(t.orders(), 2);
    assert!(matches!(t.player.last(), Some(Command::Play { .. })));
}

#[test]
fn an_early_renewal_must_not_erase_a_pause_confirmed_after_the_first_picture() {
    let mut t = Trial::playing("/f");
    t.wants(Want::NewLink, false);
    let ask = t.asked("/replan");
    t.picture();
    t.progress(44_000, State::Paused);
    t.fails(Failure::Network);
    t.answer(&ask, 200, plan("s1", 8, "/g"));
    t.dress(1);
    assert_eq!(t.orders(), 2);
    assert!(matches!(t.player.last(), Some(Command::Pause)));
}

fn loss(url: &str) -> Trial {
    let mut t = Trial::playing(url);
    t.picture();
    t.progress(45_200, State::Playing);
    t.fails(Failure::Network);
    t
}

fn status(t: &Trial) -> &Value {
    t.pages.iter().rev().find(|p| p["is"] == "recovery").expect("recovery state")
}

#[test]
fn outage_retries_twelve_times_then_waits_for_the_current_viewer() {
    let mut t = loss("/f");
    let order = t.order().id.clone();
    let first = t.asked("/replan");
    assert_eq!(first["body"]["operation"], "track_change");
    t.answer(&first, 0, Value::Null);
    for (i, delay) in [1,2,4,8,15,15,15,15,15,15,15,15].into_iter().enumerate() {
        t.wait(delay * 1000 - 1);
        assert!(t.quiet("/replan"));
        t.wait(1);
        let retry = t.asked("/replan");
        assert_eq!(retry["body"], first["body"], "unchanged request {i}");
        t.answer(&retry, [0,408,429,503][i % 4], Value::Null);
    }
    let generation = status(&t)["generation"].clone();
    assert_eq!(status(&t), &json!({"is":"recovery","n":1,"origin":order,"order":order,"generation":generation,"state":"exhausted"}));
    t.wait(90_000);
    let retry = json!({"do":"retry","n":1,"order":order,"generation":generation});
    for (field, invalid) in [("n", json!(2)), ("n", Value::Null), ("n", json!("1")), ("order", Value::Null),
                             ("order", json!("old")), ("generation", Value::Null), ("generation", json!("old"))] {
        let mut msg = retry.clone();
        msg[field] = invalid;
        t.tell(msg);
        assert!(t.quiet("/replan") && t.quiet("/start"));
    }
    t.tell(retry.clone());
    t.tell(retry);
    assert_eq!(status(&t)["state"], "reconnecting");
    let ask = t.asked("/replan");
    assert!(t.quiet("/replan"));
    t.answer(&ask, 200, plan("s1", 8, "/back"));
    t.dress(1);
    assert_ne!(status(&t)["generation"], generation);
    assert_eq!(status(&t)["origin"], order, "manual retries keep the original outage");
    assert!(t.films.recovery(&order).is_none());
    let current = t.order().id.clone();
    assert_eq!(t.films.recovery(&current).unwrap().state, "reconnecting");
    assert_eq!(status(&t)["order"], current);
    t.picture();
    assert!(t.films.recovery(&current).is_none());
    assert_eq!(status(&t)["state"], "clear");
    assert_eq!((t.orders(), t.order().start_ms), (2, 45_200));
}

#[test]
fn original_retry_distinguishes_an_explicit_zero_seek_from_an_unknown_failure_clock() {
    for explicit in [false, true] {
        let mut t = Trial::playing("/original");
        t.picture();
        t.progress(61_250, State::Paused);
        if explicit { t.progress(0, State::Buffering); }
        t.fails(Failure::Network);
        let seconds = if explicit { 0.0 } else { 61.25 };
        let replan = t.asked("/replan");
        assert_eq!(replan["body"]["position_seconds"], seconds);
        t.answer(&replan, 404, json!({}));
        let stop = t.asked("/playback/s1");
        assert_eq!(stop["body"]["position"], seconds);
        assert!(t.quiet("/start"));
        t.answer(&stop, 404, json!({}));
        let restart = t.asked("/start");
        assert_eq!(restart["body"]["start_position"], seconds);
        assert_eq!(restart["body"]["file_id"], "8");
        t.answer(&restart, 200, plan("s2", 8, "/continued"));
        t.dress(1);
        assert_eq!(t.order().start_ms, if explicit { 0 } else { 61_250 });
        assert_eq!(t.player.last(), Some(&Command::Pause));
        assert_eq!(t.orders(), 2);
    }
}

#[test]
fn outage_lost_session_keeps_file_position_manual_tracks_and_pause() {
    for off in [false, true] {
        let mut t = Trial::new();
        t.open(1, json!({"choices":{"subtitleOff":off}}));
        t.server();
        t.watch(1);
        let start = t.asked("/start");
        let with_captions = |session: &str, index: i64| {
            let mut answer = plan(session, 8, "/film");
            answer["playback_plan"]["subtitle"] = json!({"inventory":[
                {"combined_index":index,"source":"downloaded","stored_subtitle_id":14,"codec":"srt","language":"fr","url":"/fr.vtt"},
                {"combined_index":0,"source":"embedded","codec":"pgs","language":"en"}
            ]});
            answer
        };
        t.answer(&start, 200, with_captions("s1", 1));
        t.dress(1);
        t.extras(1, json!({}));
        t.picture();
        let old = t.order().id.clone();
        t.event(Event::Tracks { order_id:old.clone(), audio:Some("a1".into()), subtitle:(!off).then(|| "s1".into()), secondary_subtitle:None });
        t.progress(61_250, State::Paused);
        t.progress(61_250, State::Buffering);
        t.fails(Failure::Network);
        let ask = t.asked("/replan");
        t.answer(&ask, 404, json!({}));
        let stop = t.asked("/playback/s1");
        assert!(t.quiet("/start"));
        t.answer(&stop, 404, json!({}));
        let fresh = t.asked("/start");
        let body = &fresh["body"];
        assert_ne!(body["playback_attempt_id"], start["body"]["playback_attempt_id"]);
        assert_eq!(body["file_id"], "8");
        assert_eq!(body["allow_alternate_versions"], false);
        assert_eq!(body["quality_preference"], "original");
        assert_eq!(body["audio_track_id"], "file:8:audio:1");
        assert_eq!(body["start_position"], 61.25);
        t.answer(&fresh, 503, Value::Null);
        t.wait(1_000);
        let repeated = t.asked("/start");
        assert_eq!(repeated["body"], fresh["body"]);
        t.answer(&repeated, 200, with_captions("s2", 4));
        t.tell(json!({"do":"dress","n":1,"dress":{"title":{"main":"A"},"subtitle":0}}));
        assert_eq!(t.orders(), 2);
        assert_eq!(t.order().start_ms, 61_250);
        assert_eq!(t.order().selected_audio.as_deref(), Some("a1"));
        assert_eq!(t.order().selected_subtitle.as_deref(), (!off).then_some("s4"));
        assert_eq!(t.player.last(), Some(&Command::Pause));
        t.event(Event::Started { order_id:old, at_ms:0, took:Default::default() });
        assert_eq!(status(&t)["state"], "reconnecting");
        t.picture();
        assert_eq!(status(&t)["state"], "clear");
    }
}

fn back_during_outage() -> (Trial, Value) {
    let mut t = loss("https://node.test/f");
    let req = t.asked("/replan");
    t.answer(&req, 0, Value::Null);
    t.wait(1_000);
    let retry = t.asked("/replan");
    t.answer(&retry, 0, Value::Null);
    t.event(Event::Closing { order_id:Some(t.order().id.clone()), at_ms:0, exit_app:false });
    let stop = t.asked("/playback/s1");
    assert_eq!(stop["body"]["position"], 45.2);
    assert_eq!(stop["body"]["is_paused"], true);
    let mut next = stop.clone();
    for delay in [500, 1_000, 2_000] {
        t.answer(&next, 0, Value::Null);
        t.wait(delay);
        next = t.asked("/playback/s1");
        assert_eq!(next["body"], stop["body"]);
    }
    (t, next)
}

#[test]
fn back_replays_the_final_sample_after_service_returns_without_reopening() {
    let (mut t, last) = back_during_outage();
    t.answer(&last, 0, Value::Null);
    t.wait(5_500); // Service returns nine seconds after Back.
    assert!(t.quiet("/playback/s1"));
    assert!(!t.pages.iter().any(|m| m["is"] == "stopped"));
    t.wait(1_000);
    let stop = t.asked("/playback/s1");
    assert_eq!(stop["body"], last["body"]);
    t.answer(&stop, 200, json!({"outcome":"stopped","stop_id":stop["body"]["stop_id"]}));
    t.wait(20_000);
    assert_eq!(t.pages.iter().filter(|m| m["is"] == "stopped").count(), 1);
    assert!(t.quiet("/playback/s1") && t.quiet("/start") && t.quiet("/replan"));
    assert_eq!(t.orders(), 1);
}

#[test]
fn back_honours_retry_after_and_releases_an_unanswered_stop_at_the_deadline() {
    for seconds in [7, 9] {
        let (mut t, last) = back_during_outage();
        t.tell(json!({"do":"answer","id":last["id"],"status":503,"wait":seconds.to_string(),"body":"{}"}));
        t.wait(6_999);
        assert!(t.quiet("/playback/s1"));
        t.wait(1);
        if seconds == 7 {
            assert_eq!(t.asked("/playback/s1")["body"], last["body"]);
            assert!(!t.pages.iter().any(|m| m["is"] == "stopped"));
        }
        t.wait(1_500);
        assert_eq!(t.pages.iter().filter(|m| m["is"] == "stopped").count(), 1);
        t.wait(20_000);
        assert!(t.quiet("/playback/s1") && t.quiet("/start") && t.quiet("/replan"));
    }
}

#[test]
fn outage_cancels_pending_work_and_ignores_late_answers() {
    for action in ["back","stop","drop","replace","next"] {
        let mut t = loss("/f");
        let order = t.order().id.clone();
        let ask = t.asked("/replan");
        match action {
            "back" => t.event(Event::Closing { order_id:Some(order.clone()), at_ms:0, exit_app:false }),
            "replace" => t.open(2, json!({})),
            "next" => command(&mut t, "play_next"),
            _ => { t.tell(json!({"do":action,"n":1})); }
        }
        assert_eq!(status(&t)["state"], "clear", "{action}");
        assert!(t.films.recovery(&order).is_none());
        t.answer(&ask, 200, plan("s1", 8, "/late"));
        t.wait(16_000);
        assert_eq!(t.orders(), 1);
        assert!(t.quiet("/replan") && t.quiet("/start"));
    }
    let mut t = loss("/f");
    let ask = t.asked("/replan");
    t.answer(&ask, 0, Value::Null);
    command(&mut t, "stop");
    t.wait(16_000);
    assert!(t.quiet("/replan"));
    assert_eq!(status(&t)["state"], "clear");
}

#[test]
fn outage_terminal_permission_and_wrong_original_never_restart() {
    for (http, reply) in [
        (410, problem("playback_session_ended")), (410, problem("playback_session_paused_timeout")),
        (410, json!({})), (403, problem("forbidden")), (401, Value::Null),
        (200, plan("s1", 7, "/lower")), (200, plan("other", 8, "/unrelated")),
        (200, json!({"outcome":"playable","playback_plan":{"session_id":"s1","delivery":"hls"}})),
    ] {
        let mut t = loss("https://node.test/f");
        let req = t.asked("/replan");
        t.answer(&req, http, reply);
        t.wait(16_000);
        assert_eq!(status(&t)["state"], "clear");
        assert_eq!(t.orders(), 1);
        assert!(t.player.contains(&Command::Stop) && t.quiet("/replan") && t.quiet("/start"));
    }
}

#[test]
fn outage_replays_uncertain_node_request_and_backs_off_until_first_frame() {
    let mut t = loss("https://node.test/f");
    let req = t.asked("/replan");
    assert_eq!(req["body"]["failure"]["classification"], "sourceRefused");
    t.answer(&req, 503, Value::Null);
    t.progress(92_000, State::Paused);
    t.fails(Failure::Network);
    t.wait(1_000);
    let same = t.asked("/replan");
    assert_eq!(same["body"], req["body"]);
    t.answer(&req, 410, problem("playback_session_ended"));
    t.answer(&same, 200, plan("s1", 8, "/origin"));
    t.dress(1);
    assert_eq!(t.order().start_ms, 45_200);
    t.progress(0, State::Paused);
    t.fails(Failure::Network);
    t.wait(1_999);
    assert!(t.quiet("/replan"));
    t.wait(1);
    let retry = t.asked("/replan");
    assert_eq!(retry["body"]["operation"], "track_change");
    assert_eq!(retry["body"]["position_seconds"], 45.2);
    t.answer(&retry, 200, plan("s1", 8, "/again"));
    t.dress(1);
    assert!(matches!(t.player.last(), Some(Command::Play { .. })));
    t.picture();
    assert_eq!(status(&t)["state"], "clear");
}

#[test]
fn outage_late_start_is_released_after_back_without_a_new_order() {
    let mut t = loss("/f");
    let ask = t.asked("/replan");
    t.answer(&ask, 404, Value::Null);
    let stop = t.asked("/playback/s1");
    t.answer(&stop, 404, Value::Null);
    let start = t.asked("/start");
    command(&mut t, "stop");
    t.answer(&start, 200, plan("late", 8, "/f"));
    assert!(t.asked("/playback/late")["body"].get("position").is_none());
    assert_eq!(t.orders(), 1);
    assert_eq!(status(&t)["state"], "clear");
}

#[test]
fn outage_old_retry_cannot_unlock_a_later_exhaustion_on_the_same_order() {
    let mut t = loss("/f");
    let order = t.order().id.clone();
    let mut previous = Value::Null;
    for cycle in 0..2 {
        let ask = t.asked("/replan");
        t.answer(&ask, 0, Value::Null);
        for delay in [1,2,4,8,15,15,15,15,15,15,15,15] {
            t.wait(delay * 1000);
            let ask = t.asked("/replan");
            t.answer(&ask, 503, Value::Null);
        }
        let r = t.films.recovery(&order).unwrap();
        assert_eq!(r.state, "exhausted");
        let action = json!({"do":"retry","n":r.n,"order":r.order,"generation":r.generation});
        if cycle == 0 {
            previous = action.clone();
            t.tell(action);
        } else {
            assert_ne!(action, previous);
            t.tell(previous.clone());
            assert!(t.quiet("/replan"));
            t.event(Event::Closing { order_id:Some(order.clone()), at_ms:0, exit_app:false });
            t.tell(action);
            assert!(t.quiet("/replan") && t.films.recovery(&order).is_none());
            assert_eq!(t.over()["at"], 45.2);
        }
    }
}

#[test]
fn outage_changed_installation_refreshes_capabilities_and_bounds_new_starts() {
    let mut t = loss("/f");
    let req = t.asked("/replan");
    t.answer(&req, 409, problem("installation_changed"));
    t.server();
    let stop = t.asked("/playback/s1");
    t.answer(&stop, 404, Value::Null);
    let first = t.asked("/start");
    t.answer(&first, 409, problem("installation_changed"));
    t.wait(999);
    assert!(t.quiet("/capabilities") && t.quiet("/start"));
    t.wait(1);
    let caps = t.asked("/capabilities");
    t.answer(&caps, 200, json!({"installation_id":"new","features":[]}));
    let second = t.asked("/start");
    assert_ne!(second["body"]["playback_attempt_id"], first["body"]["playback_attempt_id"]);
    assert_eq!(second["body"]["installation_id"], "new");
    assert_eq!(second["body"]["start_position"], 45.2);
    t.answer(&second, 410, problem("playback_session_ended"));
    assert_eq!(status(&t)["state"], "clear");
    assert!(t.quiet("/start") && t.quiet("/replan"));
}

#[test]
fn unanswered_recovery_deadline_replays_once_and_ignores_the_late_result() {
    let mut t = loss("https://node.test/f");
    let first = t.asked("/replan");
    assert_eq!(t.films.next(), Some(t.now + 12_000));
    t.wait(11_999);
    assert!(t.quiet("/replan"));
    // An answer may be dequeued before the timer at exactly the deadline.
    t.now += 1;
    t.answer(&first, 200, plan("s1", 8, "/late"));
    t.wait(999);
    assert!(t.quiet("/replan"));
    t.wait(1);
    let next = t.asked("/replan");
    assert_eq!(next["body"], first["body"]);
    assert_ne!(next["id"], first["id"]);
    t.wait(12_000);
    t.answer(&next, 410, problem("playback_session_ended"));
    t.wait(1_999);
    assert!(t.quiet("/replan"));
    t.wait(1);
    let third = t.asked("/replan");
    assert_eq!(third["body"], first["body"]);
    t.answer(&third, 200, plan("s1", 8, "/back"));
    t.dress(1);
    assert_eq!((t.orders(), t.order().start_ms), (2, 45_200));
    assert!(t.order().media.url.0.ends_with("/back"));
}

#[test]
fn no_recovery_answers_still_exhaust_the_retry_budget() {
    let mut t = loss("/f");
    let first = t.asked("/replan");
    for delay in [1,2,4,8,15,15,15,15,15,15,15,15] {
        t.wait(12_000 + delay * 1000);
        let retry = t.asked("/replan");
        assert_eq!(retry["body"], first["body"]);
        assert!(t.quiet("/replan"));
    }
    t.wait(12_000);
    assert_eq!(status(&t)["state"], "exhausted");
    t.wait(60_000);
    assert!(t.quiet("/replan") && t.quiet("/start"));
}

#[test]
fn a_renewal_in_flight_gets_a_deadline_when_playback_fails() {
    let mut t = Trial::playing("/f");
    t.picture();
    t.wants(Want::NewLink, false);
    let renewal = t.asked("/replan");
    t.fails(Failure::Network);
    t.wait(13_000);
    let replay = t.asked("/replan");
    assert_eq!(replay["body"], renewal["body"]);
    t.answer(&renewal, 200, plan("s1", 8, "/late"));
    t.answer(&replay, 200, plan("s1", 8, "/back"));
    t.dress(1);
    assert_eq!(t.orders(), 2);
    assert!(t.order().media.url.0.ends_with("/back"));
    assert!(!t.player.iter().any(|c| matches!(c, Command::Renew { .. })));
}

#[test]
fn recovery_deadline_covers_capabilities_and_start_without_deleting_the_replayed_session() {
    let mut t = loss("/f");
    let req = t.asked("/replan");
    t.answer(&req, 409, problem("installation_changed"));
    let old = t.asked("/capabilities");
    t.wait(12_999);
    assert!(t.quiet("/capabilities") && t.quiet("/start"));
    t.wait(1);
    let caps = t.asked("/capabilities");
    t.answer(&old, 200, json!({"installation_id":"stale","features":[]}));
    assert!(t.quiet("/start"));
    t.answer(&caps, 200, json!({"installation_id":"current","features":[]}));
    let start = t.asked("/start");
    assert_eq!(start["body"]["installation_id"], "current");
    t.wait(13_999);
    assert!(t.quiet("/start"));
    t.wait(1);
    let replay = t.asked("/start");
    assert_eq!(replay["body"], start["body"]);
    t.answer(&replay, 200, plan("s2", 8, "/back"));
    t.dress(1);
    t.answer(&start, 200, plan("s2", 8, "/late"));
    assert!(t.quiet("/playback/s2"));
    assert_eq!((t.orders(), t.order().start_ms), (2, 45_200));
    assert!(t.order().media.url.0.ends_with("/back"));
}

fn expired_replacement_start() -> (Trial, Value) {
    let mut t = loss("/f");
    let req = t.asked("/replan");
    t.answer(&req, 404, Value::Null);
    let stop = t.asked("/playback/s1");
    t.answer(&stop, 404, Value::Null);
    let start = t.asked("/start");
    t.wait(12_001);
    assert!(t.quiet("/start"));
    (t, start)
}

#[test]
fn expired_start_is_cleaned_up_whether_back_or_the_late_reply_arrives_first() {
    for back_first in [true, false] {
        let (mut t, start) = expired_replacement_start();
        let done = |t: &Trial| t.pages.iter().filter(|p| p["is"] == "stopped" && p["n"] == 1).count();
        let back = |t: &mut Trial| t.event(Event::Closing { order_id:Some(t.order().id.clone()), at_ms:0, exit_app:false });
        if back_first { back(&mut t); }
        assert_eq!(done(&t), 0);
        // A retired page can return only the new session ID, without the media.
        t.answer(&start, 201, json!({"outcome":"playable","playback_plan":{"session_id":"late"}}));
        if !back_first {
            assert!(t.quiet("/playback/late"));
            back(&mut t);
        }
        let stop = t.asked("/playback/late");
        assert_eq!(stop["n"], 1);
        assert!(stop["body"].get("position").is_none());
        assert_eq!(done(&t), 0);
        t.answer(&stop, 204, Value::Null);
        t.wait(20_000);
        assert_eq!(done(&t), 1);
        assert_eq!(t.orders(), 1);
        assert!(t.quiet("/start") && t.quiet("/playback/late"));
    }
}

#[test]
fn expired_start_does_not_close_the_replay_in_either_reply_order() {
    for late_first in [true, false] {
        let (mut t, start) = expired_replacement_start();
        t.wait(999);
        let replay = t.asked("/start");
        assert_eq!(start["body"], replay["body"]);
        if late_first { t.answer(&start, 201, plan("same", 8, "/late")); }
        assert!(t.quiet("/playback/same"));
        t.answer(&replay, 201, plan("same", 8, "/replayed"));
        t.dress(1);
        if !late_first { t.answer(&start, 201, plan("same", 8, "/late")); }
        assert_eq!(t.orders(), 2);
        assert!(t.order().media.url.0.ends_with("/replayed"));
        assert!(t.quiet("/playback/same"));
        t.picture();
        command(&mut t, "stop");
        assert!(t.asked("/playback/same")["body"].get("position").is_some());
        assert!(t.quiet("/playback/same"));
    }
}

#[test]
fn expired_start_cannot_hold_the_closed_run_forever_without_a_reply() {
    for replay_sent in [false, true] {
        let (mut t, _) = expired_replacement_start();
        if replay_sent { t.wait(999); t.asked("/start"); }
        command(&mut t, "stop");
        let done = |t: &Trial| t.pages.iter().filter(|p| p["is"] == "stopped" && p["n"] == 1).count();
        assert_eq!(done(&t), 0);
        t.wait(12_001);
        assert_eq!(done(&t), 1);
        assert!(t.quiet("/start") && t.films.next().is_none());
    }
}

#[test]
fn expired_start_holds_the_next_title_only_through_bounded_cleanup() {
    let (mut t, start) = expired_replacement_start();
    t.open(2, json!({"item":"other"}));
    t.watch(2);
    assert!(t.quiet("/start"));
    t.answer(&start, 201, plan("late", 8, "/old"));
    let stop = t.asked("/playback/late");
    assert_eq!(stop["n"], 1);
    t.wait(3_001);
    assert_eq!(t.asked("/start")["n"], 2);
    t.wait(9_000);
    assert_eq!(t.pages.iter().filter(|p| p["is"] == "stopped" && p["n"] == 1).count(), 1);
    t.answer(&stop, 204, Value::Null);
    assert_eq!(t.pages.iter().filter(|p| p["is"] == "stopped" && p["n"] == 1).count(), 1);
}

#[test]
fn expired_start_keeps_its_cleanup_window_until_the_viewer_leaves() {
    let (mut t, start) = expired_replacement_start();
    t.wait(999);
    let replay = t.asked("/start");
    t.wait(11_500);
    command(&mut t, "stop");
    t.answer(&start, 201, plan("late", 8, "/old"));
    let stop = t.asked("/playback/late");
    t.answer(&stop, 204, Value::Null);
    t.answer(&replay, 201, plan("late", 8, "/old"));
    assert!(t.quiet("/playback/late"));
    assert_eq!(t.pages.iter().filter(|p| p["is"] == "stopped" && p["n"] == 1).count(), 1);
}

fn node_lost(t: &mut Trial, at_ms: u64) {
    t.event(Event::Wanted { order_id:t.order().id.clone(), at_ms, what:Want::NewLink,
        reason:Some(spool_handoff::LinkReason::NodeLost), auto:false });
}

#[test]
fn fast_node_renews_once_and_disarms_the_old_order() {
    let mut t = Trial::playing("https://node.test/f");
    assert!(t.order().media.monitor_node && t.order().media.headers.is_empty());
    t.picture();
    node_lost(&mut t, 45_200);
    let req = t.asked("/replan");
    assert_eq!(req["body"]["failure"]["classification"], "sourceRefused");
    assert_eq!(req["body"]["position_seconds"], 45.2);
    node_lost(&mut t, 45_200);
    t.answer(&req, 200, plan("s1", 8, "/main?st=2"));
    assert!(matches!(t.player.last(), Some(Command::Renew { media, .. })
        if !media.monitor_node && media.headers.is_empty() && media.url.0.ends_with("main?st=2")));
    node_lost(&mut t, 0);
    assert!(t.quiet("/replan") && t.orders() == 1);
    t.wants(Want::NewLink, false);
    assert_eq!(t.asked("/replan")["body"]["operation"], "track_change");
}

#[test]
fn fast_node_expiry_is_ordinary_and_a_main_server_signal_is_ignored() {
    let mut t = Trial::playing("https://silo.test/f");
    node_lost(&mut t, 0);
    assert!(t.quiet("/replan"));
    let mut t = Trial::playing("https://node.test/f");
    t.wants(Want::NewLink, false);
    let ask = t.asked("/replan");
    assert_eq!(ask["body"]["operation"], "track_change");
    t.answer(&ask, 200, plan("s1",8,"/main?st=1"));
    node_lost(&mut t, 0);
    assert!(t.quiet("/replan"));
}

#[test]
fn fast_node_drops_wrong_routes_files_sessions_and_conversions() {
    let mut parallel = plan("s1",8,"/main");
    parallel["playback_plan"]["stream"]["parallel_range_url"] = "https://node.test/p".into();
    let mut external = plan("s1",8,"https://other.test/f");
    external["playback_plan"]["stream"]["parallel_range_url"] = "/local".into();
    let mut converted = plan("s1",8,"/main");
    converted["playback_plan"]["delivery"] = "hls".into();
    for reply in [parallel, external, converted, plan("s1",7,"/main"), plan("other",8,"/main"),
                  plan("s1",8,"https://other.test/f"), plan("s1",8,"")] {
        let mut t = Trial::playing("https://node.test/f");
        t.picture();
        node_lost(&mut t, 45_200);
        let req = t.asked("/replan");
        t.answer(&req, 200, reply);
        assert!(t.films.play.is_none() && t.orders() == 1 && t.quiet("/start"));
        assert!(!t.player.iter().any(|c| matches!(c,Command::Renew { .. })));
    }
}

#[test]
fn fast_node_retries_the_uncertain_request_and_reopens_paused_at_the_sample() {
    let mut t = Trial::playing("https://node.test/f");
    t.picture();
    t.progress(45_200, State::Paused);
    t.event(Event::Tracks { order_id:t.order().id.clone(), audio:Some("a1".into()), subtitle:None, secondary_subtitle:None });
    node_lost(&mut t, 45_200);
    let req = t.asked("/replan");
    t.wait(12_999);
    assert!(t.quiet("/replan"));
    t.wait(1);
    let retry = t.asked("/replan");
    assert_eq!(req["body"], retry["body"]);
    t.answer(&req, 200, plan("s1",8,"/late"));
    t.answer(&retry, 200, plan("s1",8,"/main?st=2"));
    t.dress(1);
    assert_eq!((t.orders(), t.order().start_ms), (2,45_200));
    assert_eq!(t.order().selected_audio.as_deref(), Some("a1"));
    assert!(matches!(t.player.last(), Some(Command::Pause)));
    assert!(t.order().media.url.0.ends_with("main?st=2"));
}

#[test]
fn fast_node_reopens_on_header_change_or_failed_reader_with_no_second_post() {
    for case in ["headers","failed_before","failed_after","startup"] {
        let mut t = Trial::playing("https://node.test/f");
        if case != "startup" { t.picture(); }
        node_lost(&mut t, if case == "startup" { 0 } else { 45_200 });
        let req = t.asked("/replan");
        if case == "failed_before" { t.fails(Failure::Network); }
        t.answer(&req, 200, plan("s1",8,if case == "headers" { "/main" } else { "/main?st=2" }));
        let old = t.order().id.clone();
        if matches!(case, "failed_after" | "startup") {
            assert!(matches!(t.player.last(), Some(Command::Renew { .. })));
            rejected(&mut t);
        } else {
            t.dress(1);
        }
        assert_eq!(t.order().start_ms, if case == "startup" { 43_000 } else { 45_200 });
        assert!(!t.order().media.monitor_node && t.orders() == 2);
        t.event(Event::Wanted { order_id:old, at_ms:0, what:Want::NewLink,
            reason:Some(spool_handoff::LinkReason::NodeLost), auto:false });
        assert!(t.quiet("/replan") && t.quiet("/start"));
    }
}

#[test]
fn fast_node_startup_outage_returns_to_the_title_and_cancel_ignores_late_answers() {
    for case in ["startup", "timeout", "back", "stop"] {
        let mut t = Trial::playing("https://node.test/f");
        if matches!(case, "back" | "stop") { t.picture(); }
        node_lost(&mut t, 0);
        let req = t.asked("/replan");
        match case {
            "back" => t.event(Event::Closing { order_id:Some(t.order().id.clone()), at_ms:0, exit_app:false }),
            "stop" => { t.tell(json!({"do":"stop","n":1})); }
            "timeout" => t.wait(12_000),
            _ => t.answer(&req, 0, Value::Null),
        }
        if matches!(case, "startup" | "timeout") {
            assert_eq!(t.over()["how"], "back");
            assert!(text(&t.over()["notice"]).contains("server"));
        }
        t.answer(&req, 200, plan("s1",8,"/late"));
        t.wait(20_000);
        assert!(t.films.play.is_none() && t.quiet("/replan") && t.quiet("/start"));
        assert!(!t.player.iter().any(|c| matches!(c,Command::Renew { .. })));
    }
}

#[test]
fn fast_node_reopen_keeps_pause_audio_and_caption_identity_or_off() {
    for (mode, off) in [("reader",false), ("reader",true), ("reorder",false), ("reorder",true)] {
        let mut t = Trial::new();
        t.open(1, json!({"choices":{"subtitleOff":off}}));
        t.server();
        t.watch(1);
        let start = t.asked("/start");
        let captions = |url: &str, index: i64| {
            let mut answer = plan("s1", 8, url);
            answer["playback_plan"]["subtitle"] = json!({"inventory":[
                {"combined_index":index,"source":"downloaded","stored_subtitle_id":14,"codec":"srt","language":"fr","url":"/fr.vtt"},
                {"combined_index":0,"source":"embedded","codec":"pgs","language":"en"}
            ]});
            answer
        };
        t.answer(&start, 200, captions("https://node.test/f",1));
        t.dress(1);
        t.extras(1, json!({}));
        t.picture();
        let old = t.order().id.clone();
        t.event(Event::Tracks { order_id:old.clone(), audio:Some("a1".into()), subtitle:(!off).then(|| "s1".into()), secondary_subtitle:None });
        t.progress(61_250, State::Paused);
        t.progress(61_250, State::Buffering);
        node_lost(&mut t, 61_250);
        let req = t.asked("/replan");
        assert_eq!(req["body"]["selected_tracks"]["audio"]["id"], "file:8:audio:1");
        assert_eq!(req["body"]["playback_attempt_id"], start["body"]["playback_attempt_id"]);
        t.wait(2_500);
        t.answer(&req, 200, captions("/main?st=2",if mode == "reader" { 1 } else { 4 }));
        if mode == "reader" {
            assert!(matches!(t.player.last(), Some(Command::Renew { .. })));
            rejected(&mut t);
        } else {
            t.tell(json!({"do":"dress","n":1,"dress":{"title":{"main":"A"},"subtitle":0}}));
        }
        assert_eq!(t.order().start_ms, 61_250);
        assert_eq!(t.order().selected_audio.as_deref(), Some("a1"));
        assert_eq!(t.order().selected_subtitle.as_deref(), (!off).then_some(if mode == "reader" { "s1" } else { "s4" }));
        assert_eq!(t.player.last(), Some(&Command::Pause));
        assert!(t.order().media.url.0.ends_with("main?st=2"));
        t.answer(&req, 200, plan("s1",8,"/duplicate"));
        t.event(Event::Failed { order_id:old, at_ms:0, why:Failure::Network, attempted_audio:None, retry_at_ms: None, renewal_rejected:true, message:String::new() });
        assert!(t.quiet("/replan") && t.quiet("/start") && t.orders() == 2);
    }
}

#[test]
fn fast_node_origin_failure_returns_to_normal_recovery_and_never_blames_it() {
    let mut t = Trial::playing("https://node.test/f");
    t.picture();
    node_lost(&mut t, 45_200);
    let req = t.asked("/replan");
    t.answer(&req, 200, plan("s1",8,"/main?st=2"));
    t.progress(45_300,State::Playing);
    t.fails(Failure::Network);
    let again = t.asked("/replan");
    assert_eq!(again["body"]["operation"], "track_change");
    assert!(again["body"]["failure"].is_null());
    t.answer(&again, 200, plan("s1",8,"https://node.test/f"));
    assert!(t.films.play.is_none() && t.orders() == 1);
}

fn rejected(t: &mut Trial) {
    t.event(Event::Failed { order_id:t.order().id.clone(), at_ms:0, why:Failure::Network,
        attempted_audio:None, retry_at_ms: None, renewal_rejected:true, message:String::new() });
}

#[test]
fn fast_node_only_the_accepted_order_can_reject_its_renewal_even_after_a_long_pause() {
    let mut t = Trial::playing("https://node.test/f");
    t.picture();
    t.progress(45_200, State::Paused);
    node_lost(&mut t, 45_200);
    let req = t.asked("/replan");
    t.answer(&req, 200, plan("s1",8,"/main?st=2"));
    let old = t.order().id.clone();
    t.wait(75_000);
    rejected(&mut t);
    assert_eq!((t.orders(),t.order().start_ms), (2,45_200));
    assert_eq!(t.player.last(), Some(&Command::Pause));
    t.event(Event::Failed { order_id:old, at_ms:99_000, why:Failure::Network,
        attempted_audio:None, retry_at_ms: None, renewal_rejected:true, message:String::new() });
    assert!(t.quiet("/replan") && t.orders() == 2);
}

#[test]
fn fast_node_all_refusals_require_the_same_session_file_and_origin() {
    for started in [false,true] {
        for reply in [plan("s1",7,"/main"),plan("other",8,"/main"),plan("s1",8,"https://other.test/f")] {
            let mut t = Trial::playing("https://node.test/f");
            if started { t.picture(); }
            t.fails(Failure::Network);
            let req = t.asked("/replan");
            assert_eq!(req["body"]["failure"]["classification"], "sourceRefused");
            t.answer(&req,200,reply);
            assert!(t.films.play.is_none() && t.orders() == 1 && t.quiet("/start"));
        }
    }
}

#[test]
fn fast_node_uses_the_signed_local_primary_instead_of_the_api_media_origin() {
    for mode in ["startup","reader","failed"] {
        let mut t = Trial::playing("https://node.test/f");
        if mode != "startup" { t.picture(); }
        if mode == "reader" { node_lost(&mut t,45_200); } else { t.fails(Failure::Network); }
        let req = t.asked("/replan");
        let mut answer = plan("s1",8,"/stream/s1?seek=0&st=2");
        answer["playback_plan"]["stream"]["parallel_range_url"] = "https://media.test/api/v2/stream/s1?seek=0&st=2".into();
        t.answer(&req,200,answer);
        if mode != "reader" { t.dress(1); }
        let media = match t.player.last() {
            Some(Command::Renew { media, .. }) if mode == "reader" => media,
            Some(Command::Play { order }) if mode != "reader" => &order.media,
            _ => panic!("missing local fallback"),
        };
        assert_eq!(media.url.0,"https://silo.test/api/v2/stream/s1?seek=0&st=2");
        assert!(media.headers.is_empty() && !media.monitor_node);
    }
}

#[test]
fn fast_node_gone_uses_bounded_recovery_only_after_picture() {
    for (started, status) in [(false,404), (true,410), (true,404)] {
        let mut t = Trial::playing("https://node.test/f");
        if started { t.picture(); t.progress(45_200,State::Paused); }
        node_lost(&mut t,45_200);
        let req = t.asked("/replan");
        t.answer(&req,status,Value::Null);
        let stop = t.asked("/playback/s1");
        t.answer(&stop,404,Value::Null);
        if !started || status == 410 {
            t.wait(20_000);
            assert!(t.films.play.is_none() && t.quiet("/start") && t.quiet("/replan"));
            continue
        }
        let start = t.asked("/start");
        assert_eq!(start["body"]["allow_alternate_versions"],false);
        assert_eq!(start["body"]["start_position"],45.2);
        t.wait(13_000);
        let replay = t.asked("/start");
        assert_eq!(start["body"],replay["body"]);
        t.answer(&replay,201,plan("s2",8,"/main?st=2"));
        t.dress(1);
        assert_eq!((t.orders(),t.order().start_ms), (2,45_200));
        assert_eq!(t.player.last(),Some(&Command::Pause));
    }
}

#[test]
fn fast_node_a_fresh_start_after_gone_cannot_send_the_film_back_to_a_node() {
    for detector in [false,true] {
        let mut t = Trial::playing("https://node.test/f");
        t.picture();
        if detector { node_lost(&mut t,45_200); } else { t.fails(Failure::Network); }
        let req = t.asked("/replan");
        t.answer(&req,404,Value::Null);
        let stop = t.asked("/playback/s1");
        t.answer(&stop,404,Value::Null);
        let start = t.asked("/start");
        t.answer(&start,201,plan("s2",8,"https://other.test/f"));
        assert!(t.films.play.is_none() && t.orders() == 1);
        assert!(t.asked("/playback/s2")["body"].get("position").is_none());
    }
}

#[test]
fn fast_node_an_external_or_unsigned_primary_cannot_use_the_parallel_fallback() {
    for primary in ["https://silo.test@other.test/f?st=2","/f?st=","/f#?st=2","/f?notst=2"] {
        let mut t = Trial::playing("https://node.test/f");
        t.picture();
        node_lost(&mut t,45_200);
        let req = t.asked("/replan");
        let mut answer = plan("s1",8,primary);
        answer["playback_plan"]["stream"]["parallel_range_url"] = "https://media.test/f?st=2".into();
        t.answer(&req,200,answer);
        assert!(t.films.play.is_none() && t.orders() == 1);
        assert!(!t.player.iter().any(|c| matches!(c,Command::Renew { .. })));
    }
}

// m2 in the node fixture. Watch knows the embedded pair. The session adds
// an external file before them and a download after them. Only the menu moves.
fn routed_plan(signature: u32, stored: bool) -> Value {
    let host = if signature == 1 { "https://node.test" } else { "" };
    let url = format!("{host}/stream/s1?st=s1-{signature}");
    let mut reply = plan("s1",8,&url);
    let p = &mut reply["playback_plan"];
    p["stream"]["parallel_range_url"] = format!("{url}&parallel=1").into();
    p["source"]["container"] = "matroska".into();
    p["selected_tracks"]["audio"] = json!({"id":"file:8:audio:1","index":1});
    let mut rows = Vec::new();
    for (i,(source,codec,lang,label,ext)) in [
        ("external","srt","nl","Own file",".vtt"),
        ("embedded","hdmv_pgs_subtitle","en","",""),
        ("embedded","ass","it","Styled",""),
        ("downloaded","srt","fr","Downloaded",".vtt"),
    ].into_iter().enumerate() {
        let mut row = json!({"track_id":format!("file:8:subtitle:{i}"),"combined_index":i,
            "source":source,"codec":codec,"language":lang,"label":label,"delivery":"sidecar",
            "forced":false,"hearing_impaired":false,"default":false,
            "url":format!("/stream/s1/subtitles/{i}{ext}?st=s1-{signature}")});
        if stored && i == 3 {
            row["stored_subtitle_id"] = 40.into();
            row["sync_key"] = "stored-40".into();
            row["url"] = format!("/stream/s1/subtitles/3.vtt?file_id=8&downloaded_subtitle_id=40&st=s1-{signature}").into();
        }
        rows.push(row);
    }
    if signature > 1 {
        rows.rotate_left(1);
        for (i,row) in rows.iter_mut().enumerate() { row["combined_index"] = i.into(); }
    }
    p["subtitle"] = json!({"mode":"off","inventory":rows});
    reply
}

fn routed_trial(stored: bool) -> (Trial, Value) {
    let mut t = Trial::new();
    let choices = if stored { json!({"storedSubtitle":{"fileId":"8","id":"40","language":"fr","hearingImpaired":false}}) }
        else { json!({"subtitleOff":true}) };
    t.open(1,json!({"choices":choices}));
    t.server();
    let mut film = file(8,"720p");
    film["container"] = "mkv".into();
    film["subtitle_tracks"] = json!([{"index":4,"codec":"hdmv_pgs_subtitle","language":"en"},
        {"index":5,"codec":"ass","language":"en","title":"Styled"}]);
    t.tell(json!({"do":"watch","n":1,"watch":{"versions":[film]}}));
    let start = t.asked("/start");
    t.answer(&start,200,routed_plan(1,stored));
    t.tell(json!({"do":"dress","n":1,"dress":{"title":{"main":"A"},"subtitle":1}}));
    t.extras(1,json!({}));
    t.picture();
    assert_eq!(t.order().selected_audio.as_deref(),Some("a1"));
    assert_eq!(t.order().selected_subtitle.as_deref(),stored.then_some("s3"));
    node_lost(&mut t,11_989);
    let request = t.asked("/replan");
    (t,request)
}

#[test]
fn routed_subtitles_keep_mounted_ids_and_fresh_links_across_node_and_expiry() {
    for stored in [false,true] {
        let (mut t, mut req) = routed_trial(stored);
        for signature in [2,3] {
            if signature == 3 {
                t.wants(Want::NewLink,false);
                req = t.asked("/replan");
                assert_eq!(req["body"]["operation"],"track_change");
            }
            t.answer(&req,200,routed_plan(signature,stored));
            let Some(Command::Renew { order_id, media, subtitles }) = t.player.last() else { panic!("expected in-place renewal") };
            assert_eq!(order_id,&t.order().id);
            assert!(!media.monitor_node && media.headers.is_empty());
            assert_eq!(subtitles.len(),2);
            for (id,ordinal) in [("s0",0),("s3",3)] {
                let url = &subtitles[id].url.0;
                assert!(url.starts_with(&format!("https://silo.test/api/v2/stream/s1/subtitles/{ordinal}.vtt?")));
                assert!(url.ends_with(&format!("st=s1-{signature}")));
            }
            assert_eq!(t.orders(),1);
            let snap = t.tell(json!({"do":"snapshot","n":1}));
            assert_eq!(snap["selectedAudioTrackId"],1);
            assert_eq!(snap["selectedSubtitleTrackId"],if signature == 3 { json!(0) } else if stored { json!(3) } else { Value::Null });
            if signature == 2 {
                t.event(Event::Tracks { order_id:t.order().id.clone(), audio:Some("a1".into()), subtitle:Some("s0".into()), secondary_subtitle:None });
                assert_eq!(t.pages.last().unwrap()["track"]["language"],"nl");
            }
        }
        assert!(!t.pages.iter().any(|m| m["is"]=="storedLost"));
        t.progress(25_000,State::Paused);
        assert_eq!(t.asked("/progress")["body"]["position"],25.0);
    }
}

#[test]
fn routed_subtitles_signature_change_alone_does_not_reopen() {
    let (mut t,req) = routed_trial(false);
    let mut reply = routed_plan(2,false);
    let rows = reply["playback_plan"]["subtitle"]["inventory"].as_array_mut().unwrap();
    rows.rotate_right(1);
    for (i,row) in rows.iter_mut().enumerate() { row["combined_index"] = i.into(); }
    t.answer(&req,200,reply);
    assert!(matches!(t.player.last(),Some(Command::Renew { .. })));
}

#[test]
fn routed_subtitles_require_a_bijection_unchanged_bytes_metadata_and_demux_order() {
    for case in ["missing","duplicate","index","foreign","stream","sync","stored","pinned","language",
        "codec","path","query","credentials","swapped","removed","ambiguous","same_menu_changed_id"] {
        let (mut t,req) = routed_trial(true);
        let mut reply = routed_plan(2,true);
        let rows = reply["playback_plan"]["subtitle"]["inventory"].as_array_mut().unwrap();
        match case {
            "missing" => { rows[0].as_object_mut().unwrap().remove("track_id"); }
            "duplicate" => rows[0]["track_id"] = rows[1]["track_id"].clone(),
            "index" => rows[1]["combined_index"] = 0.into(),
            "foreign" => rows[1]["track_id"] = "file:7:subtitle:2".into(),
            "stream" => rows[0]["stream_index"] = 6.into(),
            "sync" => rows[2]["sync_key"] = "stored-41".into(),
            "stored" => rows[2]["stored_subtitle_id"] = 41.into(),
            "pinned" => rows[2]["url"] = "/stream/s1/subtitles/3.vtt?file_id=8&downloaded_subtitle_id=41".into(),
            "language" => rows[3]["language"] = "fr".into(),
            "codec" => rows[3]["codec"] = "ass".into(),
            "path" => rows[3]["url"] = "/stream/s1/subtitles/2.vtt?st=s1-2".into(),
            "query" => rows[3]["url"] = "/stream/s1/subtitles/0.vtt?st=s1-2&original=1".into(),
            "credentials" => rows[3]["url"] = "https://silo.test@other.test/0.vtt?st=s1-2".into(),
            "ambiguous" => rows[3]["url"] = "/stream/s1/subtitles/0.vtt?st=a&st=b".into(),
            "swapped" => { rows[0]["combined_index"] = 1.into(); rows[1]["combined_index"] = 0.into(); }
            "removed" => { rows.pop(); }
            _ => {
                rows.rotate_right(1);
                for (i,row) in rows.iter_mut().enumerate() { row["combined_index"] = i.into(); }
                rows[0]["track_id"] = "file:8:subtitle:99".into();
            }
        }
        t.answer(&req,200,reply);
        assert!(!t.player.iter().any(|c| matches!(c,Command::Renew { .. })), "{case}");
        t.dress(1);
        assert_eq!(t.orders(),2,"{case}");
    }
}

#[test]
fn routed_subtitles_follow_phone_selection_and_rejected_reader_without_another_replan() {
    let (mut t,req) = routed_trial(false);
    t.answer(&req,200,routed_plan(2,false));
    assert_eq!(t.tell(json!({"do":"command","name":"select_subtitle_track","trackId":2})),Value::Null);
    assert_eq!(t.pages.last().unwrap()["track"]["language"],"it");
    assert_eq!(t.tell(json!({"do":"snapshot","n":1}))["selectedSubtitleTrackId"],2);
    t.progress(17_500,State::Paused);
    rejected(&mut t);
    assert!(t.quiet("/replan") && t.orders() == 2);
    assert_eq!(t.order().selected_subtitle.as_deref(),Some("s2"));
    assert_eq!(t.order().start_ms,17_500);
    assert_eq!(t.player.last(),Some(&Command::Pause));
}

#[test]
fn rejected_alignment_follows_the_manual_sidecar_not_its_old_menu_slot() {
    for case in ["swap", "changed", "duplicate", "missing", "legacy", "off"] {
        sidecar_reopen(case);
    }
}

#[test]
fn sidecar_duplicate_sync() { sidecar_reopen("sync"); sidecar_reopen("old sync"); sidecar_reopen("new sync"); }

#[test]
fn sidecar_duplicate_stream() { sidecar_reopen("stream"); sidecar_reopen("old stream"); sidecar_reopen("new stream"); }

fn sidecar_reopen(case: &str) {
    let mut t = Trial::new();
    t.open(1,json!({"choices":{"subtitleOff":true}}));
    t.server();
    t.watch(1);
    let start = t.asked("/start");
    let routes = |signature| {
        let mut answer = routed_plan(signature,false);
        let rows = answer["playback_plan"]["subtitle"]["inventory"].as_array_mut().unwrap();
        rows.sort_by_key(|r| id(&r["track_id"]));
        let mut other = rows[0].clone();
        other["track_id"] = "file:8:subtitle:4".into();
        other["url"] = format!("/stream/s1/subtitles/4.vtt?st=s1-{signature}").into();
        rows.push(other);
        if case.ends_with("sync") || case.ends_with("stream") {
            let field = if case.ends_with("sync") { "sync_key" } else { "stream_index" };
            rows[4][field] = if field == "sync_key" { "shared".into() } else { 42.into() };
            let duplicate = if case.starts_with("old") { signature == 1 }
                else if case.starts_with("new") { signature == 2 } else { true };
            if duplicate { rows[0][field] = rows[4][field].clone(); }
        }
        if case == "legacy" {
            for row in rows.iter_mut() { row.as_object_mut().unwrap().remove("track_id"); }
        }
        if signature == 2 {
            rows[1]["language"] = "de".into(); // Requires a new order.
            if case != "legacy" { rows.swap(0,4); }
            match case {
                "changed" => rows[0]["url"] = "/stream/s1/subtitles/9.vtt?st=new".into(),
                "duplicate" => rows[4]["track_id"] = rows[0]["track_id"].clone(),
                "missing" => { rows[0].as_object_mut().unwrap().remove("track_id"); }
                _ => {}
            }
        }
        for (i,row) in rows.iter_mut().enumerate() { row["combined_index"] = i.into(); }
        answer
    };
    t.answer(&start,200,routes(1));
    t.dress(1);
    t.extras(1,json!({}));
    t.picture();
    if case != "off" {
        let selected = if matches!(case,"sync"|"stream") { "s0" } else { "s4" };
        t.event(Event::Tracks { order_id:t.order().id.clone(), audio:Some("a1".into()), subtitle:Some(selected.into()), secondary_subtitle:None });
    }
    node_lost(&mut t,11_989);
    let req = t.asked("/replan");
    t.answer(&req,200,routes(2));
    t.dress(1);
    assert_eq!(t.orders(),2);
    let expected = match case { "swap" => Some("s0"), "legacy" => Some("s4"), _ => None };
    assert_eq!(t.order().selected_subtitle.as_deref(),expected,"{case}");
    if let Some(selected) = expected {
        let row = t.order().subtitles.iter().find(|s| s.id == selected).unwrap();
        let spool_handoff::SubtitleSource::Link { link } = &row.source else { panic!("expected sidecar") };
        assert!(link.url.0.ends_with("/subtitles/4.vtt?st=s1-2"));
    }
}

#[test]
fn sidecar_fresh_session_follows_only_a_unique_file_pin() {
    for case in ["stable","with sync","changed","missing","duplicate","old duplicate",
        "wrong file","wrong track","conflict","bad key","mixed pins"] {
        let mut t = Trial::new();
        t.open(1,json!({"choices":{"subtitleOff":true}}));
        t.server();
        t.watch(1);
        let start = t.asked("/start");
        let routes = |fresh: bool| {
            let session = if fresh { "s2" } else { "s1" };
            let mut answer = plan(session,8,if fresh { "/main" } else { "https://node.test/f" });
            let mut rows = Vec::new();
            for i in 0..2 {
                let chosen = i == if fresh { 0 } else { 1 };
                let mut key = if chosen { "a" } else { "b" }.repeat(64);
                if (case == "duplicate" && fresh) || (case == "old duplicate" && !fresh) { key = "a".repeat(64); }
                let mut file = 8;
                if fresh && chosen {
                    match case {
                        "changed" => key = "c".repeat(64),
                        "missing" => key.clear(),
                        "wrong file" => file = 9,
                        "bad key" => key = "z".repeat(64),
                        "mixed pins" => key.push_str("&embedded_stream_index=4"),
                        _ => {}
                    }
                }
                let pin = if key.is_empty() { String::new() } else { format!("&external_subtitle_key={key}") };
                let mut row = json!({"track_id":format!("file:8:subtitle:{i}"),"combined_index":i,
                    "source":"external","codec":"srt","language":"nl","label":"Own file","delivery":"sidecar",
                    "url":format!("/stream/{session}/subtitles/{i}.vtt?file_id={file}{pin}&st=test")});
                if case == "wrong track" && fresh && chosen { row["track_id"] = "file:8:subtitle:9".into(); }
                if case == "with sync" { row["sync_key"] = format!("external-{key}").into(); }
                if case == "conflict" && chosen { row["sync_key"] = format!("external-{}","c".repeat(64)).into(); }
                rows.push(row);
            }
            answer["playback_plan"]["subtitle"] = json!({"mode":"off","inventory":rows});
            answer
        };
        t.answer(&start,200,routes(false));
        t.dress(1);
        t.extras(1,json!({}));
        t.picture();
        t.event(Event::Tracks { order_id:t.order().id.clone(), audio:Some("a1".into()), subtitle:Some("s1".into()), secondary_subtitle:None });
        node_lost(&mut t,11_989);
        let req = t.asked("/replan");
        t.answer(&req,404,Value::Null);
        let stop = t.asked("/playback/s1");
        t.answer(&stop,404,Value::Null);
        let restart = t.asked("/start");
        t.answer(&restart,201,routes(true));
        t.dress(1);
        assert_eq!(t.orders(),2);
        let selected = t.order().selected_subtitle.as_deref();
        assert_eq!(selected,matches!(case,"stable"|"with sync").then_some("s0"),"{case}");
        if let Some(selected) = selected {
            let row = t.order().subtitles.iter().find(|s| s.id == selected).unwrap();
            let spool_handoff::SubtitleSource::Link { link } = &row.source else { panic!("expected sidecar") };
            assert!(link.url.0.ends_with(&format!("/stream/s2/subtitles/0.vtt?file_id=8&external_subtitle_key={}&st=test","a".repeat(64))));
        }
    }
}

fn interrupted_seek() -> (Trial, Value) {
    let mut t = Trial::playing("/original");
    t.picture();
    t.progress(7_000, State::Playing);
    seek(&mut t, 99.0);
    t.progress(7_000, State::Buffering);
    let order_id = t.order().id.clone();
    t.event(Event::Failed { order_id, at_ms: 7_000, retry_at_ms: Some(99_000), why: Failure::Network,
        attempted_audio: None, renewal_rejected: false, message: String::new() });
    let request = t.asked("/replan");
    assert_eq!(request["body"]["position_seconds"], 99.0);
    (t, request)
}

#[test]
fn back_during_seek_reconnect_saves_the_last_picture() {
    let (mut t, request) = interrupted_seek();
    t.answer(&request, 0, Value::Null);
    t.event(Event::Closing { order_id: Some(t.order().id.clone()), at_ms: 7_000, exit_app: false });
    let stop = t.asked("/playback/s1");
    assert_eq!(stop["body"]["position"], 7.0);
    assert_eq!(t.over()["at"], 7.0);
}

#[test]
fn failed_seek_retry_preserves_the_last_picture() {
    let (mut t, request) = interrupted_seek();
    t.answer(&request, 200, plan("s1", 8, "/continued"));
    t.dress(1);
    assert_eq!(t.order().start_ms, 99_000);
    t.fails(Failure::Position);
    assert_eq!(t.asked("/playback/s1")["body"]["position"], 7.0);
    assert_eq!(t.over()["at"], 7.0);
}

#[test]
fn successful_seek_retry_commits_the_first_picture() {
    let (mut t, request) = interrupted_seek();
    t.answer(&request, 200, plan("s1", 8, "/continued"));
    t.dress(1);
    assert_eq!(t.order().start_ms, 99_000);
    let id = t.order().id.clone();
    t.event(Event::Started { order_id: id.clone(), at_ms: 98_200, took: Default::default() });
    t.event(Event::Closing { order_id: Some(id), at_ms: 98_450, exit_app: false });
    assert_eq!(t.asked("/playback/s1")["body"]["position"], 98.45);
    assert_eq!(t.over()["at"], 98.45);
}

#[test]
fn failed_event_keeps_absent_and_zero_retry_targets_distinct() {
    let mut failed = Event::Failed { order_id: "one".into(), at_ms: 61_250,
        retry_at_ms: None, why: Failure::Network, attempted_audio: None,
        renewal_rejected: false, message: String::new() };
    for target in [None, Some(0), Some(99_000)] {
        if let Event::Failed { retry_at_ms, .. } = &mut failed { *retry_at_ms = target; }
        let body = serde_json::to_value(&failed).unwrap();
        assert_eq!(body["at_ms"], 61_250);
        assert_eq!(body.get("retry_at_ms"), target.map(Value::from).as_ref());
        assert_eq!(serde_json::from_value::<Event>(body).unwrap(), failed);
    }
}

#[test]
fn a_rejected_renewal_reopens_at_the_seek_but_saves_the_confirmed_picture() {
    let mut t = Trial::playing("https://node.test/f");
    t.picture();
    t.progress(45_200, State::Paused);
    node_lost(&mut t, 45_200);
    let req = t.asked("/replan");
    t.answer(&req, 200, plan("s1", 8, "/main?st=2"));
    seek(&mut t, 80.0);
    let old = t.order().id.clone();
    t.event(Event::Failed { order_id: old.clone(), at_ms: 45_200,
        retry_at_ms: Some(80_000), why: Failure::Network, attempted_audio: None,
        renewal_rejected: true, message: String::new() });
    assert_eq!((t.orders(), t.order().start_ms), (2, 80_000));
    assert_eq!(t.player.last(), Some(&Command::Pause));
    t.event(Event::Started { order_id: old, at_ms: 80_000, took: Default::default() });
    t.event(Event::Closing { order_id: Some(t.order().id.clone()), at_ms: 80_000, exit_app: false });
    assert_eq!(t.asked("/playback/s1")["body"]["position"], 45.2);
    assert_eq!(t.over()["at"], 45.2);
}

#[test]
fn explicit_zero_retry_carries_intent_across_session_loss_without_saving_it() {
    let mut t = Trial::playing("/original");
    t.picture();
    t.progress(61_250, State::Paused);
    seek(&mut t, 0.0);
    t.event(Event::Failed { order_id: t.order().id.clone(), at_ms: 61_250,
        retry_at_ms: Some(0), why: Failure::Network, attempted_audio: None,
        renewal_rejected: false, message: String::new() });
    let replan = t.asked("/replan");
    assert_eq!(replan["body"]["position_seconds"], 0.0);
    t.answer(&replan, 404, json!({}));
    let stop = t.asked("/playback/s1");
    assert_eq!(stop["body"]["position"], 61.25);
    t.answer(&stop, 404, json!({}));
    let restart = t.asked("/start");
    assert_eq!(restart["body"]["start_position"], 0.0);
    t.answer(&restart, 200, plan("s2", 8, "/continued"));
    t.dress(1);
    assert_eq!(t.order().start_ms, 0);
    assert_eq!(t.player.last(), Some(&Command::Pause));
    t.event(Event::Closing { order_id: Some(t.order().id.clone()), at_ms: 0, exit_app: false });
    assert_eq!(t.asked("/playback/s2")["body"]["position"], 61.25);
    assert_eq!(t.over()["at"], 61.25);
}

#[test]
fn exhausted_seek_retry_saves_only_the_last_picture() {
    let (mut t, request) = interrupted_seek();
    t.answer(&request, 0, Value::Null);
    for delay in [1, 2, 4, 8, 15, 15, 15, 15, 15, 15, 15, 15] {
        t.wait(delay * 1000);
        let repeated = t.asked("/replan");
        assert_eq!(repeated["body"], request["body"]);
        t.answer(&repeated, 0, Value::Null);
    }
    assert_eq!(status(&t)["state"], "exhausted");
    t.event(Event::Closing { order_id: Some(t.order().id.clone()), at_ms: 0, exit_app: false });
    assert_eq!(t.asked("/playback/s1")["body"]["position"], 7.0);
    assert_eq!(t.over()["at"], 7.0);
}
