use super::*;
use super::super::play::p7::TEST_FAILED;

fn answer(t: &mut Trial, request: Value, status: u16, body: Value) {
    t.tell(json!({"do":"answer","id":request["id"],"status":status,"body":body.to_string(),
        "server":"https://silo.test:8443/Media","profile":"one"}));
}

fn play(t: &mut Trial, [mut open, watch]: [Value; 2], session: &str, panel: bool) {
    let n = open["n"].as_u64().unwrap();
    let file = if open["choices"]["fileId"] == "7" { 7 } else { 8 };
    let sound = open["choices"]["audioIndex"].as_i64().unwrap_or(0);
    let convert = open["convert"] == true;
    if panel {
        // Only the simulated display is missing from the page's launch.
        open["video"] = json!({"detected":true,"hdr":true,"hdr10":true,"dolbyVision":true,"always7":true});
    }
    t.tell(open);
    t.tell(watch);
    if !t.quiet("/capabilities") {
        let caps = t.asked("/capabilities");
        answer(t, caps, 200, json!({"installation_id":"i","features":[]}));
    }
    let ask = t.asked("/start");
    assert_eq!(ask["body"]["file_id"], file.to_string());
    let mut reply = plan(session, file, "/film");
    let p = &mut reply["playback_plan"];
    p["source"]["duration_seconds"] = 6000.into();
    p["selected_tracks"]["audio"]["index"] = sound.into();
    if convert {
        p["delivery"] = "server_transcode_hls".into();
        p["stream"]["url"] = "/film.m3u8".into();
        p["effective_recipe"] = json!({"segment_container":"mpegts","video_codec":"h264",
            "audio_codec":"aac","audio_channels":2,"height":1080,"dynamic_range":"sdr"});
    }
    answer(t, ask, 200, reply);
    t.dress(n);
    t.extras(n, json!({}));
}

fn watch(layer: bool, sibling: bool) -> Value {
    let mut film = file(8, "2160p");
    film["audio_tracks"] = json!([{"index":0,"language":"en","codec":"ac3","channels":6}]);
    film["bitrate"] = 90000.into();
    if layer {
        film["video_tracks"] = json!([{"dv_profile":7,"dv_bl_compat_id":6,"dv_el_present":true,"dv_enhancement_layer":"FEL"}]);
    }
    let mut detail = json!({"content_id":"m","versions":[film],"user_data":{"position_seconds":90}});
    if sibling {
        film["file_id"] = "7".into();
        film["bitrate"] = 70000.into();
        film["video_tracks"] = json!([{"dv_profile":8,"dv_bl_compat_id":1}]);
        detail["versions"].as_array_mut().unwrap().push(film);
    }
    detail
}

fn fail(t: &mut Trial, cause: &str) {
    if cause == "layer" && !t.order().local_p81 { TEST_FAILED.with(|p| p.set(true)); }
    t.event(Event::Failed { order_id:t.order().id.clone(), at_ms:0,
        why:if cause == "sound" { Failure::Passthrough } else { Failure::Decoder },
        attempted_audio:(cause == "sound").then(|| "a0".into()), retry_at_ms:None,
        renewal_rejected:false, message:String::new() });
}

fn stop(t: &mut Trial, session: &str) -> Value {
    let ask = t.asked(&format!("/playback/{session}"));
    assert_eq!(ask["method"], "DELETE");
    let at = ask["body"]["position"].clone();
    answer(t, ask, 200, json!({}));
    at
}

fn retry(routes: &[&str], seen: bool, restart: bool, failed: bool) {
    let mut page = crate::runtime::bookmark_page(watch(routes.contains(&"layer"), false),
        if restart { json!(0) } else { json!(90) }, json!({"fileId":"8","pinsVersion":true,"audioIndex":0}));
    let mut t = Trial::new();
    play(&mut t, page(&Value::Null), "s0", false);
    if seen { t.picture(); t.progress(3_000_123, State::Playing); }
    let expected = if seen { 3000.123 } else { 90.0 };
    for (i, route) in routes.iter().enumerate() {
        fail(&mut t, route);
        let offer = t.over().clone();
        let launch = page(&offer);
        assert_eq!(stop(&mut t, &format!("s{i}")), expected);
        play(&mut t, launch, &format!("s{}", i+1), false);
        assert_eq!(t.order().start_ms, if seen { 3_000_123 } else if restart { 0 } else { 83_000 });
    }
    if failed {
        fail(&mut t, routes.last().unwrap());
        if routes == ["sound"] { fail(&mut t, "sound"); }
    } else { t.tell(json!({"do":"stop"})); }
    let [left, cache] = page(t.over());
    let saved = stop(&mut t, &format!("s{}", routes.len()));
    assert_eq!([saved, left, cache], [json!(expected), json!(expected), json!(expected)]);
}

#[test] fn sound_back() { retry(&["sound"], true, false, false) }
#[test] fn sound_fails() { retry(&["sound"], true, false, true) }
#[test] fn layer_back() { retry(&["layer"], true, false, false) }
#[test] fn conversion_back() { retry(&["conversion"], true, false, false) }
#[test] fn conversion_fails() { retry(&["conversion"], true, false, true) }
#[test] fn layer_fails() { retry(&["layer"], true, false, true) }
#[test] fn resume_chain() { retry(&["sound","layer"], false, false, false) }
#[test] fn restart_chain() { retry(&["sound","layer"], false, true, false) }

fn copy(seek_during: bool, manual: bool) {
    for paused in [true, false] {
        for delay in [0, 2000, 30_000] {
            let mut page = crate::runtime::bookmark_page(watch(true, true), json!(0), json!({}));
            let mut t = Trial::new();
            play(&mut t, page(&Value::Null), "fel", true);
            t.picture();
            t.progress(47_123, if paused { State::Paused } else { State::Playing });
            if manual {
                assert!(t.tell(json!({"do":"command","name":"set_quality","value":"file-7"})).is_null());
            } else { fail(&mut t, "layer"); }
            assert_eq!(stop(&mut t, "fel"), 47.123);
            let ask = t.asked("/start");
            if seek_during { seek(&mut t, 82.0); }
            t.wait(delay);
            answer(&mut t, ask, 200, plan("next", 7, "/next"));
            t.dress(1);
            t.wait(1);
            assert_eq!(t.orders(), 2);
            let at = if seek_during { 82_000 } else if manual && !paused { 47_123 + delay.min(5500) } else { 47_123 };
            assert_eq!(t.order().start_ms, at, "delay {delay}, paused {paused}");
            assert_eq!(matches!(t.player.last(), Some(Command::Pause)), paused);
            t.tell(json!({"do":"stop"}));
            let [left, cache] = page(t.over());
            let saved = stop(&mut t, "next");
            if !manual { assert_eq!([left, cache, saved], [json!(47.123), json!(47.123), json!(47.123)]); }
        }
    }
}

#[test] fn automatic_copy() { copy(false, false) }
#[test] fn seek_during_copy() { copy(true, false) }
#[test] fn viewer_copy() { copy(false, true) }

fn fallback(accepted: bool, seen: bool, paused: bool, seek_during: bool) {
    for delay in [0, 2000, 30_000] {
        let mut page = crate::runtime::bookmark_page(watch(true, true), json!(90), json!({}));
        let mut t = Trial::new();
        play(&mut t, page(&Value::Null), "fel", true);
        let state = if paused { State::Paused } else { State::Playing };
        if seen { t.picture(); t.progress(47_123, state); }
        else if paused { assert!(t.tell(json!({"do":"command","name":"pause"})).is_null()); }
        fail(&mut t, "layer");
        let saved = if seen { 47.123 } else { 90.0 };
        assert_eq!(stop(&mut t, "fel"), saved);
        let ask = t.asked("/start");
        assert_eq!(ask["body"]["file_id"], "7");
        if seek_during { seek(&mut t, 82.0); }
        t.wait(delay);
        if accepted {
            answer(&mut t, ask, 200, plan("other", 7, "/other"));
            t.dress(1);
            assert_eq!(t.orders(), 2);
            if seen && !seek_during { t.picture(); t.progress(54_321, state); }
            fail(&mut t, "decoder");
        } else {
            answer(&mut t, ask, 400, problem("no_playable_file"));
        }
        let at = if accepted && seen && !seek_during { 54.321 } else { saved };
        assert!(t.quiet("/start"), "must not reopen the failed layer");
        assert_eq!(t.over()["offerP81"], "8");
        let launch = page(t.over());
        if accepted { assert_eq!(stop(&mut t, "other"), at); }
        play(&mut t, launch, "base", true);
        assert!(t.order().local_p81);
        assert_eq!(t.order().selected_audio.as_deref(), Some("a0"));
        let target = if seek_during { 82_000 } else if !seen { 83_000 } else if accepted { 54_321 } else { 47_123 };
        assert_eq!(t.order().start_ms, target);
        assert_eq!(matches!(t.player.last(), Some(Command::Pause)), paused);
        t.renew_base("base", 0);
        fail(&mut t, "decoder");
        assert!(t.over().get("offerP81").is_none() && !text(&t.over()["notice"]).is_empty());
        assert_eq!(page(t.over()), [json!(at), json!(at)]);
        assert_eq!(stop(&mut t, "base"), at);
        assert_eq!(t.orders(), if accepted { 3 } else { 2 });
        // Three starts consumed above (original, sibling, base). No fourth.
        assert!(t.quiet("/start") && t.quiet("/replan"));
    }
}

#[test] fn sibling_refused_open() { fallback(false, false, false, false) }
#[test] fn sibling_refused_open_paused() { fallback(false, false, true, false) }
#[test] fn sibling_refused_playing() { fallback(false, true, false, false) }
#[test] fn sibling_refused_paused() { fallback(false, true, true, false) }
#[test] fn sibling_refused_seek() { fallback(false, true, false, true) }
#[test] fn sibling_failed_open() { fallback(true, false, false, false) }
#[test] fn sibling_failed_open_paused() { fallback(true, false, true, false) }
#[test] fn sibling_failed_playing() { fallback(true, true, false, false) }
#[test] fn sibling_failed_paused() { fallback(true, true, true, false) }
#[test] fn sibling_failed_before_seek_lands() { fallback(true, true, true, true) }

fn owner_sound_after_layer(seen: bool, paused: bool, base_picture: bool) {
    let mut movie = watch(true, false);
    movie["versions"][0]["audio_tracks"] = json!([{"index":0,"language":"en","codec":"truehd","channels":8}]);
    let mut page = crate::runtime::bookmark_page(movie, json!(90), json!({"fileId":"8","pinsVersion":true,"audioIndex":0}));
    let mut t = Trial::new();
    play(&mut t, page(&Value::Null), "fel", true);
    assert!(!t.order().local_p81 && t.order().video.dolby_vision.unwrap().profile == 7);
    let state = if paused { State::Paused } else { State::Playing };
    if seen { t.picture(); t.progress(47_123, state); }
    else if paused { assert!(t.tell(json!({"do":"command","name":"pause"})).is_null()); }
    fail(&mut t, "layer");
    let base = page(t.over());
    stop(&mut t, "fel");
    play(&mut t, base, "base", true);
    assert!(t.order().local_p81 && !t.order().local_audio);
    assert!(!TEST_FAILED.with(|p| p.get()));
    if base_picture { t.picture(); t.progress(55_123, state); }
    fail(&mut t, "sound");
    assert_eq!(t.over()["offerLocalAudio"], "8");
    let both = page(t.over());
    assert_eq!(both[0]["localP81"], "8");
    stop(&mut t, "base");
    play(&mut t, both, "both", true);
    assert!(t.order().local_p81 && t.order().local_audio);
    assert_eq!(t.order().selected_audio.as_deref(), Some("a0"));
    assert_eq!(t.order().start_ms, if base_picture { 55_123 } else if seen { 47_123 } else { 83_000 });
    assert_eq!(matches!(t.player.last(), Some(Command::Pause)), paused);
    t.renew_base("both", 0);
    assert_eq!(t.orders(), 3);
}

#[test] fn healthy_owner_open() { owner_sound_after_layer(false, false, false) }
#[test] fn healthy_owner_open_paused() { owner_sound_after_layer(false, true, false) }
#[test] fn healthy_owner_base_playing() { owner_sound_after_layer(false, false, true) }
#[test] fn healthy_owner_base_paused() { owner_sound_after_layer(false, true, true) }
#[test] fn healthy_owner_mid_playing() { owner_sound_after_layer(true, false, true) }
#[test] fn healthy_owner_mid_paused() { owner_sound_after_layer(true, true, true) }

mod sequences;

#[test] fn bound_retry_while_saving_audio() { unsaved(false); }
#[test] fn bound_retry_after_saving_audio_failed() { unsaved(true); }

fn unsaved(failed: bool) {
    for cause in ["sound", "layer", "conversion"] {
        let mut page = crate::runtime::saving_page(watch(cause == "layer", false), json!(90),
            json!({"fileId":"8","pinsVersion":true,"audioIndex":0}), Some(failed));
        let mut t = Trial::new();
        play(&mut t, page(&Value::Null), "before", true);
        t.picture();
        t.progress(47_123, State::Paused);
        fail(&mut t, cause);
        let retry = page(t.over());
        assert_eq!(retry[0]["choices"]["audioIndex"], 0);
        assert_eq!(retry[0]["choices"]["fileId"], "8");
        assert_eq!(stop(&mut t, "before"), 47.123);
        play(&mut t, retry, "after", true);
        assert_eq!(t.order().start_ms, 47_123);
        assert!(matches!(t.player.last(), Some(Command::Pause)));
        assert_eq!(t.order().local_audio, cause == "sound");
        assert_eq!(t.order().local_p81, cause == "layer");
        t.tell(json!({"do":"stop"}));
        assert_eq!(page(t.over()), [json!(47.123), json!(47.123)]);
        assert_eq!(stop(&mut t, "after"), 47.123);
    }
}

#[test]
fn alternate_audio_relaunch_rebinds_original_once() {
    for changed in ["none", "viewer", "item", "run", "original", "mix"] {
        let mut detail = watch(true, true);
        detail["versions"][1]["audio_tracks"][0]["index"] = 3.into();
        let mut page = crate::runtime::bookmark_page(detail, json!(90), json!({}));
        let mut t = Trial::new();
        play(&mut t, page(&Value::Null), "fel", true);
        t.picture();
        t.progress(47_123, State::Paused);
        fail(&mut t, "layer");
        assert_eq!(stop(&mut t, "fel"), 47.123);
        let ask = t.asked("/start");
        let mut other = plan("other", 7, "/other");
        other["playback_plan"]["selected_tracks"]["audio"]["index"] = 3.into();
        answer(&mut t, ask, 200, other);
        t.dress(1);
        assert_eq!(t.order().selected_audio.as_deref(), Some("a3"));
        t.picture();
        t.progress(54_321, State::Paused);
        t.event(Event::Failed { order_id:t.order().id.clone(), at_ms:0, why:Failure::Passthrough,
            attempted_audio:Some("a3".into()), retry_at_ms:None, renewal_rejected:false, message:String::new() });
        let mut launch = page(t.over());
        assert_eq!(stop(&mut t, "other"), 54.321);
        assert_eq!(launch[0]["localAudio"], "7");
        match changed {
            "viewer" => launch[0]["user"] = "elsewhere".into(),
            "item" => launch[0]["item"] = "different".into(),
            "run" => launch[0]["copyFrom"] = 99.into(),
            "original" => launch[1]["watch"]["versions"][0]["file_id"] = "9".into(),
            "mix" => launch[1]["watch"]["versions"][0]["audio_tracks"][0]["language"] = "de".into(),
            _ => {}
        }
        play(&mut t, launch, "sound", true);
        assert!(t.order().local_audio && !t.order().local_p81);
        assert_eq!(t.order().selected_audio.as_deref(), Some("a3"));
        fail(&mut t, "decoder");
        if changed != "none" {
            assert!(t.over().get("offerP81").is_none());
            continue
        }
        assert_eq!(t.over()["offerP81"], "8");
        let retry = page(t.over());
        assert_eq!(stop(&mut t, "sound"), 54.321);
        play(&mut t, retry, "base", true);
        assert!(t.order().local_p81 && t.order().local_audio);
        assert_eq!(t.order().selected_audio.as_deref(), Some("a0"));
        assert_eq!(t.order().start_ms, 54_321);
        assert!(matches!(t.player.last(), Some(Command::Pause)));
        fail(&mut t, "decoder");
        assert!(t.over().get("offerP81").is_none());
        assert_eq!(stop(&mut t, "base"), 54.321);
    }
}
