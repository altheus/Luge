//! The server and player use the file clock. The title and its phone have one clock across all parts.
use super::*;

const FEATURE: &str = "multipart_item_timeline_v1";

fn watch() -> Value {
    let mut files = vec![file(11, "2160p"), file(12, "1080p"), file(21, "1080p"), file(22, "2160p")];
    for (n, f) in files.iter_mut().enumerate() {
        f["duration"] = if n == 1 { 110 } else { 120 }.into();
        f["presentation_kind"] = "split_episode".into();
        f["presentation_part_index"] = (n / 2 + 1).into();
        f["presentation_part_total"] = 2.into();
        f["presentation_group_key"] = "A".into();
        f["edition_key"] = "first".into();
    }
    files[3]["audio_tracks"].as_array_mut().unwrap().reverse();
    json!({ "versions": files, "user_data": { "position_seconds": 177, "last_file_id": 22 },
        "playback_variants": [{ "presentation_kind": "split_episode", "presentation_group_key": "A", "edition_key": "first", "part_count": 2,
            "parts": [
                { "part_index": 2, "versions": [{"file_id":"21"}, {"file_id":22}], "total_duration_seconds":120 },
                { "part_index": 1, "versions": [{"file_id":11}, {"file_id":"12"}], "total_duration_seconds":120 }
            ] }]
    })
}
fn begin(open: Value, watch: Value, features: &[&str]) -> Trial {
    let mut t = Trial::new();
    t.open(1, open);
    t.tell(json!({ "do": "watch", "n": 1, "watch": watch }));
    t.extras(1, json!({ "plays_on": true, "next": { "main": "Next" } }));
    let server = t.asked("/capabilities");
    t.answer(&server, 200, json!({ "installation_id": "i", "features": features }));
    t
}
fn answer(t: &mut Trial, start: &Value, session: &str, file: u64, at: f64) {
    let mut plan = plan(session, file, "/movie");
    plan["playback_plan"]["timeline"] = json!({ "source_start_seconds": at, "player_start_seconds": at, "stream_origin_seconds": 0 });
    t.answer(start, 200, plan);
    t.dress(1);
}
fn end(t: &mut Trial) {
    let order_id = t.order().id.clone();
    t.event(Event::Ended { order_id, at_ms: 120_000 });
}
fn offered(ask: &Value) -> bool { ask["body"]["client_features"].as_array().unwrap().contains(&json!(FEATURE)) }

#[test]
fn play_and_resume_use_the_whole_runtime_with_the_same_thresholds_as_a_single_file() {
    let mut read = watch();
    for (position, resume) in [(0.0, false), (30.0, false), (31.0, true), (177.0, true), (235.0, false)] {
        read["user_data"]["position_seconds"] = position.into();
        let args = json!({ "duration":120, "position":39, "watch":read });
        let result: Value = serde_json::from_str(&super::super::asked("start", &args.to_string())).unwrap();
        assert_eq!(result["duration"], 240.0);
        assert_eq!(result["canResume"], resume);
        assert_eq!(result["startPosition"], if resume { position } else { 0.0 });
    }
}
#[test]
fn split_titles_without_variants_stay_on_the_same_cut_and_use_the_longest_copy() {
    let mut read = watch();
    read["playback_variants"] = Value::Null;
    let mut other = read["versions"][0].clone();
    other["file_id"] = "33".into();
    other["duration"] = 9999.into();
    other["edition_key"] = "other".into();
    read["versions"].as_array_mut().unwrap().push(other);
    let mut t = begin(json!({"choices":{"fileId":12}}), read, &[]);
    let ask = t.asked("/start");
    assert_eq!((&ask["body"]["file_id"], &ask["body"]["start_position"]), (&json!("21"), &json!(50.0)));
}
#[test]
fn a_phone_seek_while_the_server_finds_the_saved_file_is_still_on_the_item_clock() {
    let mut t = begin(json!({}), watch(), &[FEATURE]);
    let start = t.asked("/start");
    seek(&mut t, 155.0);
    answer(&mut t, &start, "second", 22, 57.0);
    assert_eq!(t.order().start_ms, 35_000);
    assert_eq!(t.orders(), 1);
}
#[test]
fn a_cancelled_resume_does_not_clear_the_saved_place_in_a_late_session() {
    let mut t = begin(json!({}), watch(), &[FEATURE]);
    let start = t.asked("/start");
    t.tell(json!({ "do": "stop" }));
    assert_eq!(t.over()["at"], 177.0);
    t.answer(&start, 200, plan("late", 22, "/movie"));
    let stop = t.asked("/playback/late");
    assert!(stop["body"].get("position").is_none());
    assert_eq!(t.orders(), 0);
}
#[test]
fn the_server_resolves_a_saved_part_and_only_the_pages_and_phone_add_the_offset() {
    let mut t = begin(json!({"start":177}), watch(), &[FEATURE]);
    let start = t.asked("/start");
    assert!(offered(&start));
    assert_eq!(start["body"]["file_id"], "11");
    assert!(start["body"].get("start_position").is_none());
    // An earlier part has changed since the point was saved. The server knows the actual local position.
    answer(&mut t, &start, "second", 22, 52.75);
    assert_eq!(t.order().start_ms, 45_750);
    assert!(t.order().next.is_some());
    t.picture();
    t.progress(50_500, State::Paused);
    let sample = t.asked("/progress");
    assert_eq!(sample["body"]["position"], 50.5);
    let phone = t.tell(json!({"do":"snapshot"}));
    assert_eq!((&phone["currentTime"], &phone["duration"]), (&json!(170.5), &json!(240.0)));
    assert_eq!(phone["qualityOptions"].as_array().unwrap().len(), 2);
    assert_eq!(phone["activeQualityId"], "file-22");
    seek(&mut t, 155.75);
    assert!(matches!(t.player.last(), Some(Command::Seek { to_ms: 35_750 })));
    t.wants(Want::NewLink, false);
    let renew = t.asked("/replan");
    assert!(offered(&renew));
    assert_eq!(renew["body"]["position_seconds"], 100.0);
    t.tell(json!({"do":"stop"}));
    assert_eq!(t.asked("/playback/second")["body"]["position"], 100.0);
    assert_eq!(t.over()["at"], 220.0);
}
#[test]
fn an_episode_does_not_end_between_parts_even_with_the_sleep_timer() {
    let mut t = begin(json!({"start":0,"sleep":"end"}), watch(), &[FEATURE]);
    let first = t.asked("/start");
    assert_eq!(first["body"]["start_position"], 0.0);
    assert_eq!(first["body"]["file_id"], "11");
    answer(&mut t, &first, "one", 11, 0.0);
    let first_id = t.order().id.clone();
    assert!(t.order().up_next.is_none() && t.order().next.is_none());
    t.picture();
    end(&mut t);
    assert!(!t.pages.iter().any(|p| p["is"] == "over"));
    assert!(matches!(t.player.last(), Some(Command::Opening { order_id, .. }) if order_id != &first_id));
    let stop = t.asked("/playback/one");
    assert_eq!(stop["body"]["position"], 120.0);
    assert!(t.quiet("/start"));
    t.answer(&stop, 204, json!({}));
    let second = t.asked("/start");
    assert_eq!((&second["body"]["file_id"], &second["body"]["start_position"]), (&json!("22"), &json!(0.0)));
    assert_eq!(second["body"]["audio_track_index"], 1);
    t.event(Event::Ended { order_id: first_id, at_ms: 120_000 });
    answer(&mut t, &second, "two", 22, 0.0);
    assert_eq!(t.order().start_ms, 0);
    assert!(!t.order().up_next.unwrap().auto);
    t.picture();
    end(&mut t);
    assert_eq!(t.over()["how"], "ended");
    assert_eq!(t.over()["at"], 240.0);
    assert_eq!(t.asked("/playback/two")["body"]["position"], 120.0);
}
#[test]
fn a_phone_can_move_between_parts_without_changing_the_previous_stop() {
    let mut t = begin(json!({"start":0}), watch(), &[FEATURE]);
    let first = t.asked("/start");
    answer(&mut t, &first, "one", 11, 0.0);
    t.picture();
    t.progress(45_000, State::Paused);
    seek(&mut t, 195.25);
    let stop = t.asked("/playback/one");
    assert_eq!(stop["body"]["position"], 45.0);
    t.answer(&stop, 204, json!({}));
    let second = t.asked("/start");
    assert_eq!(second["body"]["start_position"], 75.25);
    answer(&mut t, &second, "two", 22, 75.25);
    assert_eq!(t.order().start_ms, 75_250);
    assert_eq!(t.player.last(), Some(&Command::Pause));
}
#[test]
fn older_servers_and_a_phone_start_only_receive_positions_within_the_file() {
    for (open, features, local) in [(json!({}), vec![], 50.0), (json!({"start":121.5,"explicit":true}), vec![FEATURE], 1.5)] {
        let mut t = begin(open, watch(), &features);
        let start = t.asked("/start");
        assert_eq!(offered(&start), !features.is_empty());
        assert_eq!((&start["body"]["file_id"], &start["body"]["start_position"]), (&json!("22"), &json!(local)));
        answer(&mut t, &start, "two", 22, local);
        assert_eq!(t.order().start_ms, (local * 1000.0) as u64);
    }
}
#[test]
fn a_missing_part_never_skips_to_another_edition_or_marks_the_title_watched() {
    let mut incomplete = watch();
    incomplete["playback_variants"][0]["parts"].as_array_mut().unwrap().remove(0);
    for f in &mut incomplete["versions"].as_array_mut().unwrap()[2..] { f["edition_key"] = "second".into() }
    let mut t = begin(json!({"start":0}), incomplete, &[FEATURE]);
    let start = t.asked("/start");
    answer(&mut t, &start, "one", 11, 0.0);
    t.picture();
    end(&mut t);
    assert!(t.quiet("/start"));
    assert_eq!(t.over()["how"], "back");
    assert!(t.over()["notice"].is_string());
}
#[test]
fn an_unusable_resume_plan_is_closed_without_guessing_a_position() {
    for (file, at) in [(22, None), (22, Some(999.0)), (99, Some(42.0))] {
        let mut t = begin(json!({}), watch(), &[FEATURE]);
        let start = t.asked("/start");
        let mut result = plan("two", file, "/movie");
        if let Some(at) = at { result["playback_plan"]["timeline"]["source_start_seconds"] = at.into() }
        t.answer(&start, 200, result);
        assert_eq!(t.orders(), 0);
        assert!(t.asked("/playback/two")["body"].get("position").is_none());
        assert_eq!(t.over()["how"], "back");
    }
}

#[test]
fn a_pinned_resume_may_cross_discs_but_not_substitute_the_same_disc() {
    let open = json!({"choices":{"fileId":11, "pinsVersion":true}});
    let mut read = watch();
    for file in read["versions"].as_array_mut().unwrap() { file["hdr"] = false.into(); }
    let mut t = begin(open.clone(), read.clone(), &[FEATURE, "fixed_media_file_v1"]);
    let start = t.asked("/start");
    assert_eq!(start["body"]["file_id"], "11");
    assert_eq!(start["body"]["allow_alternate_versions"], false);
    answer(&mut t, &start, "second", 22, 57.0);
    assert_eq!(t.order().start_ms, 50_000);

    // An older server cannot confirm which library the other part belongs to.
    let mut t = begin(open.clone(), read.clone(), &[FEATURE]);
    let start = t.asked("/start");
    let mut response = plan("unknown", 22, "/other");
    response["playback_plan"]["timeline"] = json!({"source_start_seconds": 54});
    t.answer(&start, 200, response);
    assert_eq!(t.over()["how"], "cannot");
    assert!(t.asked("/playback/unknown")["body"].get("position").is_none());

    let mut t = begin(open, read, &[FEATURE, "fixed_media_file_v1"]);
    let start = t.asked("/start");
    let mut response = plan("alternate", 12, "/other");
    response["playback_plan"]["timeline"] = json!({"source_start_seconds": 54});
    t.answer(&start, 200, response);
    assert_eq!(t.orders(), 0);
    assert_eq!(t.over()["how"], "cannot");
    assert_eq!(t.over()["at"], 177.0);
    assert!(t.asked("/playback/alternate")["body"].get("position").is_none());
}

fn pinned_watch() -> Value {
    let mut read = watch();
    for file in read["versions"].as_array_mut().unwrap() {
        file["hdr"] = true.into();
        file["library_id"] = 3.into();
    }
    read
}

#[test]
fn pinned_resume_rejects_a_different_version_on_the_next_disc() {
    for (field, changed) in [("resolution", json!("1080p")), ("hdr", json!(false)),
        ("codec_video", json!("av1")), ("library_id", json!(4)), ("edition_key", json!("second"))] {
        let mut read = pinned_watch();
        read["versions"][3][field] = changed;
        let mut t = begin(json!({"choices":{"fileId":11, "pinsVersion":true}}), read, &[FEATURE, "fixed_media_file_v1"]);
        let start = t.asked("/start");
        let mut response = plan("alternate", 22, "/other");
        response["playback_plan"]["timeline"] = json!({"source_start_seconds": 54});
        t.answer(&start, 200, response);
        assert_eq!(t.orders(), 0);
        assert!(t.asked("/playback/alternate")["body"].get("position").is_none(), "{field}");
        assert_eq!(t.over()["at"], 177.0);
    }
}

#[test]
fn pinned_local_changes_refuse_unverified_or_alternate_copies() {
    for (field, changed) in [("resolution", json!("1080p")), ("library_id", json!(4)), ("library_id", Value::Null)] {
        let mut read = pinned_watch();
        read["versions"][3][field] = changed;
        let choices = json!({"fileId":11, "pinsVersion":true});
        let mut t = begin(json!({"choices":choices, "start":0, "explicit":true}), read.clone(), &[]);
        let start = t.asked("/start");
        answer(&mut t, &start, "first", 11, 0.0);
        t.picture();
        assert_eq!(t.tell(json!({"do":"command","name":"seek","seconds":160})), super::super::parts::MISSING);
        assert!(t.quiet("/start"));
        end(&mut t);
        assert!(t.quiet("/start"));
        assert_eq!(t.orders(), 1);
        let t = begin(json!({"choices":choices, "start":160, "explicit":true}), read, &[]);
        assert!(t.quiet("/start"));
    }
}

#[test]
fn a_pinned_seek_accepts_a_verified_matching_next_disc() {
    let mut t = begin(json!({"choices":{"fileId":11,"pinsVersion":true}, "start":160,"explicit":true}), pinned_watch(), &[]);
    let start = t.asked("/start");
    assert_eq!(start["body"]["file_id"], "22");
    assert_eq!(start["body"]["start_position"], 40.0);
}

fn zero_based(legacy: bool) -> Value {
    let mut read = watch();
    for file in read["versions"].as_array_mut().unwrap() {
        file["presentation_part_index"] = (file["presentation_part_index"].as_u64().unwrap() - 1).into();
    }
    for part in read["playback_variants"][0]["parts"].as_array_mut().unwrap() {
        part["part_index"] = (part["part_index"].as_u64().unwrap() - 1).into();
    }
    if legacy { read["playback_variants"] = Value::Null; }
    read
}

#[test]
fn zero_based_restart_keeps_the_chosen_copy_on_the_first_disc() {
    for legacy in [false, true] {
        let mut t = begin(json!({"start":0,"choices":{"fileId":11}}), zero_based(legacy), &[FEATURE]);
        let first = t.asked("/start");
        assert_eq!(first["body"]["file_id"], "11");
        assert_eq!(first["body"]["start_position"], 0.0);
    }
}

#[test]
fn zero_based_clock_and_seek_use_the_complete_cut() {
    for legacy in [false, true] {
        let read = zero_based(legacy);
        let args = json!({"duration":120,"watch":read});
        let start = super::super::parts::title_start(&args);
        assert_eq!(start["duration"], 240.0);
        assert_eq!(start["startPosition"], 177.0);
        let mut t = begin(json!({"start":155,"explicit":true,"choices":{"fileId":11}}), read, &[]);
        let second = t.asked("/start");
        assert_eq!(second["body"]["file_id"], "22");
        assert_eq!(second["body"]["start_position"], 35.0);
    }
}

#[test]
fn zero_based_legacy_cannot_pin_the_second_disc_as_a_whole_movie() {
    let read = zero_based(true);
    let version = super::super::pick::version(&read, &json!({"fileId":22,"pinsVersion":true}), 2160);
    assert!(version.is_none());
}

#[test]
fn a_split_title_cannot_substitute_auto_for_a_missing_manual_track() {
    let mut read = watch();
    read["versions"][0]["subtitle_tracks"] = json!([{"language":"fr","codec":"srt","external":true}]);
    for file in read["versions"].as_array_mut().unwrap().iter_mut().skip(2) {
        file["subtitle_tracks"] = json!([]);
    }
    let mut t = begin(json!({"explicit":true,"start":177,"choices":{"fileId":11,"subtitleIndex":0}}), read, &[]);
    let start = t.asked("/start");
    assert_eq!(start["body"]["file_id"], "22");
    let mut reply = plan("two", 22, "/movie");
    reply["playback_plan"]["subtitle"] = json!({"inventory":[
        {"combined_index":0,"source":"embedded","codec":"pgs","language":"en","forced":true}
    ]});
    t.answer(&start, 200, reply);
    t.tell(json!({"do":"dress","n":1,"dress":{"title":{"main":"B"},"subtitle":0}}));
    assert!(t.order().selected_subtitle.is_none());
    assert_eq!(t.order().loading, ["Selected subtitle unavailable. Subtitles are off."]);
    assert_eq!(t.order().subtitle_notice.as_deref(), Some("Selected subtitle unavailable.\nSubtitles are off."));
}

#[test]
fn stored_pick_does_not_follow_the_same_download_number_to_another_part() {
    let pick = json!({"fileId":"11","id":"40","language":"fr","hearingImpaired":false});
    let mut t = begin(json!({"start":0,"choices":{"storedSubtitle":pick}}), watch(), &[FEATURE]);
    for (session, file) in [("one",11), ("two",22)] {
        let start = t.asked("/start");
        let mut reply = plan(session, file, "/movie");
        reply["playback_plan"]["timeline"] = json!({"source_start_seconds":0,"player_start_seconds":0,"stream_origin_seconds":0});
        reply["playback_plan"]["subtitle"] = json!({"inventory":[{
            "source":"downloaded","combined_index":0,"codec":"srt","language":"fr",
            "hearing_impaired":false,"stored_subtitle_id":40,
            "url":format!("/stream/{session}/subtitles/0.vtt?file_id={file}&downloaded_subtitle_id=40")
        }]});
        t.answer(&start, 200, reply);
        t.dress(1);
        assert_eq!(t.order().selected_subtitle.as_deref(), (file == 11).then_some("s0"));
        if file == 11 {
            t.picture();
            end(&mut t);
            let stop = t.asked("/playback/one");
            t.answer(&stop, 204, json!({}));
        }
    }
    assert_eq!(t.pages.iter().filter(|v| v["is"]=="storedLost").count(), 1);
    assert!(!t.pages.iter().any(|v| v["is"]=="subtitle"));
}

#[test]
fn interrupted_seek_saves_the_part_clock_and_returns_the_title_clock() {
    let mut t = begin(json!({"start":177}), watch(), &[FEATURE]);
    let start = t.asked("/start");
    answer(&mut t, &start, "second", 22, 52.75);
    t.picture();
    t.progress(50_500, State::Paused);
    seek(&mut t, 155.75);
    assert!(matches!(t.player.last(), Some(Command::Seek { to_ms: 35_750 })));
    let order_id = t.order().id.clone();
    t.event(Event::Failed { order_id: order_id.clone(), at_ms: 50_500,
        retry_at_ms: Some(35_750), why: Failure::Network, attempted_audio: None,
        renewal_rejected: false, message: String::new() });
    assert_eq!(t.asked("/replan")["body"]["position_seconds"], 35.75);
    t.event(Event::Closing { order_id: Some(order_id), at_ms: 35_750, exit_app: false });
    assert_eq!(t.asked("/playback/second")["body"]["position"], 50.5);
    assert_eq!(t.over()["at"], 170.5);
}

#[test]
fn a_new_part_keeps_the_original_sleep_deadline_and_selection() {
    use spool_handoff::SleepChoice::{Minutes, Off};
    let mut t = begin(json!({"start":0}), watch(), &[FEATURE]);
    let first = t.asked("/start");
    answer(&mut t, &first, "one", 11, 0.0);
    t.picture();
    let order_id = t.order().id.clone();
    t.event(Event::SetSleep { order_id: order_id.clone(), revision: 0, choice: Minutes(15) });
    let deadline = t.now + 900_000;
    t.now += 30_000;
    end(&mut t);
    let stop = t.asked("/playback/one");
    t.answer(&stop, 204, json!({}));
    let second = t.asked("/start");
    answer(&mut t, &second, "two", 22, 0.0);
    t.picture();
    assert_ne!(t.order().id, order_id);
    assert_eq!(t.order().sleep.unwrap().choice, Minutes(15));
    t.event(Event::SetSleep { order_id, revision: 0, choice: Off });
    assert_eq!(t.films.desk.sleep.at, Some(deadline));
}
