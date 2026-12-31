use super::*;
use crate::silo::{plan as protocol,transcode};

fn transferred_or_guest(moved: bool, only: bool) -> (Trial, Value) {
    let mut t = Trial::new();
    if only { t.settings["player.direct_play"] = "only".into(); }
    let mut open = json!({"start":25,"choices":{"fileId":"8","pinsVersion":true,"audioIndex":1}});
    if moved {
        open["remote"] = json!({"attempt":"11111111-2222-4333-8444-555555555555"});
    } else {
        open["temporary"] = true.into();
    }
    let mut film = file(8, "2160p");
    film["container"] = "mkv".into();
    film["audio_tracks"] = json!([{"index":0,"codec":"ac3","language":"en","channels":6},
                                 {"index":1,"codec":"truehd","language":"de","channels":8}]);
    t.open(1, open);
    t.server();
    t.tell(json!({"do":"watch","n":1,"watch":{"versions":[film]}}));
    let start = t.asked("/start");
    let mut original = plan("kept", 8, "/film");
    original["playback_plan"]["selected_tracks"]["audio"]["index"] = 1.into();
    t.answer(&start, 200, original);
    t.dress(1);
    t.extras(1, json!({}));
    (t, start)
}

fn replacement_hls() -> Value {
    let mut answer = plan("kept", 8, "/film.m3u8");
    let next = &mut answer["playback_plan"];
    next["plan_id"] = "other".into();
    next["plan_attempt_key"] = "changed".into();
    next["selected_tracks"]["audio"] = json!({"index":1,"id":"file:8:audio:1"});
    next["delivery"] = "server_transcode_hls".into();
    next["effective_recipe"] = json!({"segment_container":"mpegts","video_codec":"h264",
        "audio_codec":"aac","audio_channels":2,"height":1080,"dynamic_range":"sdr"});
    answer
}

#[test]
fn guest_and_transfer_decoder_recovery_keeps_the_attempt_track_position_and_pause() {
    for moved in [false, true] {
        for seen in [false, true] {
            let (mut t, start) = transferred_or_guest(moved, false);
            let old = t.order().id.clone();
            let at = if seen {
                t.picture();
                t.progress(47_123, State::Paused);
                t.progress(47_123, State::Buffering);
                47_123
            } else { t.order().start_ms };
            t.fails(Failure::Decoder);
            assert!(t.quiet("/start") && t.quiet("/playback/kept"));
            let request = t.asked("/playback/kept/replan");
            let body = &request["body"];
            assert_eq!(body["operation"], "failure_recovery");
            assert_eq!(body["playback_attempt_id"], start["body"]["playback_attempt_id"]);
            assert_eq!(body["attempted_plan_keys"], json!(["k"]));
            assert_eq!(body["position_seconds"], at as f64 / 1000.);
            assert_eq!(body["selected_tracks"]["audio"]["id"], "file:8:audio:1");
            assert_eq!(body["client_playback_context"]["deliveries"]["hls"]["enabled"], true);
            t.answer(&request, 200, replacement_hls());
            t.dress(1);
            assert_eq!(t.orders(), 2);
            assert_ne!(t.order().id, old);
            assert_eq!(t.order().delivery, spool_handoff::Delivery::Hls);
            assert_eq!(t.order().start_ms, at);
            assert!(t.order().picture_notice.as_deref().is_some_and(|s| s.contains("1080p") && s.contains("TRUEHD")));
            assert_eq!(matches!(t.player.last(), Some(Command::Pause)), seen);
            assert_eq!(t.films.play.as_ref().unwrap().who.temporary, !moved);
            if !moved { assert!(t.kept.is_none()); }
            t.event(Event::Closing { order_id: Some(old), at_ms: 99_000, exit_app: false });
            assert!(t.quiet("/playback/kept"));
            t.fails(Failure::Decoder);
            assert!(t.quiet("/start") && t.quiet("/replan"));
            assert!(t.over().get("offerConversion").is_none());
        }
    }
}

#[test]
fn guest_and_transfer_recovery_cannot_switch_session_file_or_mix_or_repeat_a_plan() {
    for moved in [false, true] {
        for invalid in ["session", "file", "track", "key", "plan", "gone", "only"] {
            let (mut t, _) = transferred_or_guest(moved, invalid == "only");
            t.fails(Failure::Decoder);
            let mut answer = replacement_hls();
            let p = &mut answer["playback_plan"];
            match invalid {
                "session" => p["session_id"] = "other".into(),
                "file" => p["effective_media_file_id"] = 7.into(),
                "track" => p["selected_tracks"]["audio"]["index"] = 0.into(),
                "key" => p["plan_attempt_key"] = "k".into(),
                "plan" => p["plan_id"] = "p".into(),
                "gone" => answer = problem("playback-session-not-found"),
                _ => {}
            }
            if invalid != "only" {
                let request = t.asked("/playback/kept/replan");
                t.answer(&request, if invalid == "gone" { 404 } else { 200 }, answer);
            }
            assert_eq!(t.orders(), 1);
            assert!(t.quiet("/start") && t.quiet("/replan"));
            assert!(t.over().get("offerConversion").is_none(), "{invalid}");
        }
    }
}

#[test]
fn converted_picture_names_what_changed_on_the_way_to_the_screen() {
    let mut f = file(8, "2160p");
    f["audio_tracks"] = json!([{"index":0,"codec":"ac3","channels":6}]);
    let mut p = json!({"delivery":"server_transcode_hls","effective_recipe":{
        "video_codec":"h264","height":1080,"dynamic_range":"sdr","audio_codec":"ac3","audio_channels":6}});
    for (from, label) in [("dolby_vision","Dolby Vision"), ("hdr10","HDR10"),
        ("hlg","HLG"), ("hdr10_plus","HDR10+")] {
        p["source"] = json!({"dynamic_range":from});
        let note = transcode::notice(&p, &f, Some(0)).unwrap();
        for expected in [label, "4K", "H264", "SDR", "1080p"] {
            assert!(note.contains(expected), "{expected} missing from {note}");
        }
    }
}

#[test]
fn copying_a_dolby_vision_base_names_the_loss_even_with_only_file_metadata() {
    let mut f = file(8, "2160p");
    f["video_tracks"] = json!([{"dv_profile":8}]);
    f["audio_tracks"] = json!([{"index":0,"codec":"ac3","channels":6}]);
    let mut p = json!({"delivery":"server_remux_hls","effective_recipe":{
        "video_codec":"hevc","height":2160,"audio_codec":"ac3","audio_channels":6}});
    for (base, name) in [("hlg","HLG"), ("sdr","SDR"), ("hdr10","HDR10")] {
        p["effective_recipe"]["dynamic_range"] = base.into();
        let note = transcode::notice(&p, &f, Some(0)).unwrap_or_default();
        assert!(note.contains("Dolby Vision") && note.contains(name), "{base} yielded {note}");
    }
    f["video_tracks"] = json!([{"dv_profile":0}]);
    f["dynamic_range"] = "hdr10".into();
    assert_eq!(transcode::notice(&p, &f, Some(0)), None);
}

#[test]
fn a_failed_surround_retry_keeps_the_same_picture_and_mix_for_one_stereo_attempt() {
    for moved in [false, true] {
        for seen in [false, true] {
            let (mut t, _) = transferred_or_guest(moved, true);
            let original_video = t.order().video.codec.clone();
            let failed_sound = |t: &mut Trial| {
                t.event(Event::Failed { order_id: t.order().id.clone(), at_ms: 0,
                    why: Failure::Passthrough, attempted_audio: Some("a1".into()),
                    renewal_rejected: false, retry_at_ms: None, message: String::new() });
            };
            if seen { t.picture(); t.progress(47_123, State::Paused); }
            failed_sound(&mut t);
            assert_eq!(t.orders(), 2);
            assert!(t.order().local_audio && !t.order().stereo_only);
            let position = t.order().start_ms;
            if seen { t.picture(); t.progress(position, State::Paused); }
            failed_sound(&mut t);
            assert_eq!(t.orders(), 3);
            assert!(t.order().local_audio && t.order().stereo_only);
            assert_eq!(t.order().selected_audio.as_deref(), Some("a1"));
            assert_eq!(t.order().video.codec, original_video);
            assert_eq!(t.order().delivery, spool_handoff::Delivery::File);
            assert_eq!(t.order().start_ms, position);
            assert_eq!(matches!(t.player.last(), Some(Command::Pause)), seen);
            assert!(t.quiet("/replan") && t.quiet("/start") && t.quiet("/playback/kept"));
            failed_sound(&mut t);
            assert_eq!(t.orders(), 3);
            assert!(t.over().get("offerLocalAudio").is_none());
            assert!(t.quiet("/replan") && t.quiet("/start"));
        }
    }
}

#[test]
fn original_surround_encoder_failure_never_retries_that_encoder_or_changes_the_file() {
    let mut t = Trial::playing("/film");
    t.picture();
    t.progress(47_123, State::Paused);
    let fail = |t: &mut Trial| {
        t.event(Event::Failed { order_id: t.order().id.clone(), at_ms: 0,
            why: Failure::Surround, attempted_audio: Some("a0".into()),
            renewal_rejected: false, retry_at_ms: None, message: String::new() });
    };
    fail(&mut t);
    assert_eq!(t.orders(), 2);
    assert!(t.order().local_audio && t.order().stereo_only);
    assert_eq!(t.order().selected_audio.as_deref(), Some("a0"));
    assert_eq!(t.order().start_ms, 47_123);
    assert!(matches!(t.player.last(), Some(Command::Pause)));
    assert!(t.quiet("/replan") && t.quiet("/start") && t.quiet("/playback/s1"));
    fail(&mut t);
    assert_eq!(t.orders(), 2);
    assert!(t.over().get("offerConversion").is_none());
}

#[test]
fn back_while_replacing_delivery_ignores_outgoing_samples_and_late_replies() {
    for moved in [false, true] {
        let (mut t, _) = transferred_or_guest(moved, false);
        let id = t.order().id.clone();
        t.picture();
        t.progress(47_123, State::Playing);
        t.fails(Failure::Decoder);
        let request = t.asked("/playback/kept/replan");
        t.progress(99_000, State::Playing);
        t.fails(Failure::Decoder);
        t.wait(400);
        t.event(Event::Closing { order_id: Some(id), at_ms: 99_000, exit_app: false });
        assert_eq!(t.over()["at"], 47.123);
        let stop = t.asked("/playback/kept");
        assert_eq!(stop["method"], "DELETE");
        assert_eq!(stop["body"]["position"], 47.123);
        t.answer(&request, 200, replacement_hls());
        assert!(t.quiet("/replan") && t.quiet("/start") && t.quiet("/playback/kept"));
        assert_eq!(t.orders(), 1);
    }
}

#[test]
fn unsupported_picture_asks_once_for_compatible_delivery_before_a_guest_or_transferred_start() {
    for moved in [false, true] {
        let mut t = Trial::new();
        let mut open = json!({"start":12.5,"choices":{"fileId":"8","pinsVersion":true,"audioIndex":1},
            "video":{"detected":true,"hdr":false,"hevc":true}});
        if moved { open["remote"] = json!({"attempt":"11111111-2222-4333-8444-555555555555"}); }
        else { open["temporary"] = true.into(); }
        let mut f = file(8, "2160p");
        f["dynamic_range"] = "hdr10".into();
        t.open(1, open.clone());
        t.server();
        t.tell(json!({"do":"watch","n":1,"watch":{"versions":[f]}}));
        let request = t.asked("/start");
        let body = &request["body"];
        assert_eq!(body["client_playback_context"]["deliveries"]["hls"]["enabled"], true);
        assert_eq!(body["allow_alternate_versions"], false);
        assert_eq!(body["audio_track_id"], "file:8:audio:1");
        if moved { assert_eq!(body["playback_attempt_id"], open["remote"]["attempt"]); }
        t.answer(&request, 200, replacement_hls());
        t.dress(1);
        t.extras(1, json!({}));
        assert_eq!(t.order().delivery, spool_handoff::Delivery::Hls);
        assert!(t.quiet("/replan") && t.quiet("/start"));
    }
}

fn restricted_start(moved: bool, before_start: bool, choose: bool) -> (Trial, Value) {
    let mut t = Trial::new();
    let mut open = json!({"start":32.25,"explicit":true,"choices":{"fileId":"8","pinsVersion":true},
        "video":{"detected":true,"hdr":false,"hevc":true}});
    if choose { open["choices"]["audioIndex"] = 1.into(); }
    if moved { open["remote"] = json!({"attempt":"11111111-2222-4333-8444-555555555555"}); }
    else { open["temporary"] = true.into(); }
    let mut f = file(8, "2160p");
    f["audio_tracks"][1]["default"] = true.into();
    if before_start { f["dynamic_range"] = "hdr10".into(); }
    t.open(1, open);
    t.server();
    t.tell(json!({"do":"watch","n":1,"watch":{"versions":[f]}}));
    let start = t.asked("/start");
    (t, start)
}

#[test]
fn a_transferred_film_can_bind_the_unambiguous_default_when_conversion_precedes_start() {
    let (mut t, start) = restricted_start(true, true, false);
    assert_eq!(start["body"]["audio_track_id"], "file:8:audio:1");
    t.answer(&start, 200, replacement_hls());
    t.dress(1);
    t.extras(1, json!({}));
    assert_eq!(t.order().delivery, spool_handoff::Delivery::Hls);
}

#[test]
fn a_guest_or_transfer_renegotiates_encoded_hevc_once_inside_the_original_session() {
    for moved in [true, false] {
        for before in [true, false] {
            for refused in [false, true] {
                let (mut t, start) = restricted_start(moved, before, true);
                let request = if before { start.clone() } else {
                    let mut original = plan("kept", 8, "/film");
                    original["playback_plan"]["selected_tracks"]["audio"]["index"] = 1.into();
                    t.answer(&start, 200, original);
                    t.dress(1);
                    t.extras(1, json!({}));
                    t.picture();
                    t.progress(47_123, State::Paused);
                    t.fails(Failure::Decoder);
                    t.asked("/playback/kept/replan")
                };
                let mut encoded = replacement_hls();
                let recipe = &mut encoded["playback_plan"]["effective_recipe"];
                recipe["video_codec"] = "hevc".into();
                recipe["segment_container"] = "fmp4".into();
                t.answer(&request, 200, encoded.clone());
                assert!(t.quiet("/start") && t.quiet("/playback/kept"));
                assert_eq!(t.orders(), if before { 0 } else { 1 });
                let retry = t.asked("/playback/kept/replan");
                let body = &retry["body"];
                assert_eq!(body["client_capabilities"]["codecs_video"], json!(["h264"]));
                assert_eq!(body["operation"], "failure_recovery");
                assert_eq!(body["playback_attempt_id"], start["body"]["playback_attempt_id"]);
                assert_eq!(body["failed_plan_id"], "other");
                assert_eq!(body["attempted_plan_keys"], if before { json!(["changed"]) } else { json!(["k","changed"]) });
                assert_eq!(body["selected_tracks"]["audio"]["id"], "file:8:audio:1");
                let position = if before {
                    (start["body"]["start_position"].as_f64().unwrap() * 1000.).round() as u64
                } else { 47_123 };
                assert_eq!(body["position_seconds"], position as f64 / 1000.);
                let mut next = if refused { encoded } else { replacement_hls() };
                next["playback_plan"]["plan_id"] = "last".into();
                next["playback_plan"]["plan_attempt_key"] = "final".into();
                t.answer(&retry, 200, next);
                assert!(t.quiet("/replan") && t.quiet("/start"));
                if refused {
                    assert_eq!(t.orders(), if before { 0 } else { 1 });
                    assert!(t.over().get("offerConversion").is_none());
                } else {
                    t.dress(1);
                    if before { t.extras(1, json!({})); }
                    assert_eq!(t.order().delivery, spool_handoff::Delivery::Hls);
                    assert_eq!(t.order().start_ms, position);
                    assert_eq!(matches!(t.player.last(), Some(Command::Pause)), !before);
                }
            }
        }
    }
}

#[test]
fn an_own_profile_retry_carries_only_the_last_pause_and_keeps_the_same_clock() {
    for reason in [Failure::Passthrough, Failure::Decoder, Failure::Media] {
        for paused in [true, false] {
            let mut t = Trial::playing("/film");
            t.picture();
            t.progress(47_123, State::Paused);
            if !paused { t.progress(47_123, State::Playing); }
            t.progress(47_123, State::Buffering);
            let audio = reason == Failure::Passthrough;
            t.event(Event::Failed { order_id:t.order().id.clone(), at_ms:47_123, why:reason,
                attempted_audio:audio.then(|| "a0".into()), retry_at_ms:None,
                renewal_rejected:false, message:String::new() });
            let offer = t.over().clone();
            assert_eq!(offer["at"],47.123);
            assert_eq!(offer["retryPaused"] == true, paused, "{reason:?}");
            let mut next = json!({"start":offer["at"],"explicit":true,"recoveryUsed":true,
                "choices":{"fileId":"8","pinsVersion":true,"audioIndex":offer["sound"]}});
            if paused { next["retryPaused"] = true.into(); }
            if audio {
                assert_eq!(offer["offerLocalAudio"],"8");
                next["localAudio"] = "8".into();
                next["audioMix"] = offer["audioMix"].clone();
            } else {
                assert_eq!(offer["offerConversion"],"8");
                next["convert"] = true.into();
                next["conversionMix"] = offer["conversionMix"].clone();
            }
            t.open(2,next);
            t.watch(2);
            let stop = t.asked("/playback/s1");
            t.answer(&stop,200,json!({}));
            let ask = t.asked("/start");
            let mut reply = if audio { plan("s2",8,"/film") } else { replacement_hls() };
            reply["playback_plan"]["session_id"] = "s2".into();
            reply["playback_plan"]["selected_tracks"]["audio"] = json!({"index":0,"id":"file:8:audio:0"});
            t.answer(&ask,200,reply);
            t.dress(2);
            t.extras(2,json!({}));
            assert_eq!(t.orders(),2);
            assert_eq!(t.order().start_ms,47_123);
            assert_eq!(matches!(t.player.last(),Some(Command::Pause)),paused);
        }
    }
}

#[test]
fn seeking_while_replanning_saves_the_last_picture_until_the_replacement_starts() {
    for moved in [false,true] {
        for target in [0,82_000] {
            for landed in [false,true] {
                let (mut t, _) = transferred_or_guest(moved,false);
                t.picture();
                t.progress(47_123, State::Paused);
                t.fails(Failure::Decoder);
                let request = t.asked("/playback/kept/replan");
                seek(&mut t, target as f64 / 1000.);
                t.answer(&request,200,replacement_hls());
                t.dress(1);
                assert_eq!(t.order().start_ms,target);
                let order_id = t.order().id.clone();
                t.progress(target,State::Buffering);
                if landed {
                    t.event(Event::Started { order_id:order_id.clone(), at_ms:target, took:Default::default() });
                }
                t.event(Event::Closing { order_id:Some(order_id),at_ms:target,exit_app:false });
                let expected = if landed { target as f64 / 1000. } else { 47.123 };
                assert_eq!(t.over()["at"], expected);
                let stop = t.asked("/playback/kept");
                assert_eq!(stop["method"], "DELETE");
                assert_eq!(stop["body"]["position"], expected);
            }
        }
    }
}

#[test]
fn a_generic_player_refusal_uses_only_the_existing_bounded_conversion_route() {
    let mut own=Trial::playing("/film");
    own.fails(Failure::Player);
    assert_eq!(own.over()["offerConversion"],"8");
    assert_eq!(own.over()["autoConvert"],true);
    for moved in [false,true] {
        let (mut t,_) = transferred_or_guest(moved,false);
        t.picture();
        t.progress(47_123,State::Paused);
        t.fails(Failure::Player);
        let request=t.asked("/playback/kept/replan");
        t.answer(&request,200,replacement_hls());
        t.dress(1);
        assert_eq!(t.order().start_ms,47_123);
        assert!(matches!(t.player.last(),Some(Command::Pause)));
        t.fails(Failure::Player);
        assert!(t.quiet("/replan") && t.quiet("/start"));
        assert!(t.over().get("offerConversion").is_none());
        let (mut direct,_) = transferred_or_guest(moved,true);
        direct.fails(Failure::Player);
        assert!(direct.quiet("/replan") && direct.over().get("offerConversion").is_none());
    }
}

#[test]
fn retry_after_first_picture_keeps_the_confirmed_clock_and_mix() {
    let mut t = Trial::playing("/film");
    t.picture();
    t.progress(67_123,State::Paused);
    t.fails(Failure::Decoder);
    let msg = t.over();
    assert_eq!(msg["autoConvert"],true);
    assert_eq!(msg["offerConversion"],"8");
    assert_eq!(msg["sound"],0);
    assert!(msg["conversionMix"].is_array());
    assert_eq!(msg["at"],67.123);
    assert!(t.quiet("/start"));
}

#[test]
fn hlg_base_is_neither_pq_nor_an_unverified_dolby_vision_profile() {
    for hlg in [false,true] {
        let open = json!({"video":{"detected":true,"hdr":true,"hdr10":true,"hlg":hlg,"dolbyVision":false}});
        for (profile,base,refuse) in [(8,4,!hlg),(8,1,false),(5,0,true),(8,0,true)] {
            let f = json!({"video_tracks":[{"dv_profile":profile,"dv_bl_compat_id":base}]});
            assert_eq!(crate::silo::order::needs_another(&open,&f),refuse);
        }
        let f = json!({"codec_video":"hevc","dynamic_range":"hlg"});
        assert_eq!(crate::silo::order::needs_another(&open,&f),!hlg);
    }
}

#[test]
fn fallback_is_bound_to_the_actual_panel_mix_limits_and_segment_reader() {
    let open = json!({"video":{"detected":true,"hdr":true,"hevc":true,"hdr10":true,
        "hlsAudio":{"ac3":true,"eac3":true,"surround":true}}});
    let mut f = file(8,"2160p");
    f["audio_tracks"][0] = json!({"codec":"flac","channels":8});
    let mut body = json!({"file_id":8});
    transcode::request(&mut body,2160,&open);
    assert_eq!(body["quality_preference"],"original");
    assert_eq!(body["allow_alternate_versions"],false);
    assert_eq!(body["client_capabilities"]["max_resolution"],"2160p");
    assert_eq!(body["client_playback_context"]["deliveries"]["hls"]["max_channels"],6);
    let mut p = plan("s",8,"/movie.m3u8")["playback_plan"].take();
    p["delivery"]="server_remux_hls".into();
    p["effective_recipe"]=json!({"video_codec":"hevc","width":3840,"height":2160,
        "dynamic_range":"hdr10","audio_codec":"aac","audio_channels":6,"segment_container":"mpegts"});
    assert!(transcode::accepts_for(&p,&f,2160,&open));
    assert!(!transcode::accepts_for(&p,&f,1080,&open));
    assert!(!transcode::accepts_for(&p,&f,2160,&Value::Null));
    assert_eq!(transcode::notice(&p,&f,Some(0)).as_deref(),Some("FLAC is playing as AAC 5.1."));
    for (field,bad) in [("segment_container",json!("fmp4")),("audio_channels",json!(8)),
        ("video_codec",json!("av1")),("dynamic_range",json!("dolby_vision")),("audio_codec",json!("truehd"))] {
        let mut bad_plan=p.clone();
        bad_plan["effective_recipe"][field]=bad;
        assert!(!transcode::accepts_for(&bad_plan,&f,2160,&open),"{field}");
    }
    f["video_tracks"]=json!([{"dv_profile":5}]);
    assert!(!transcode::accepts_for(&p,&f,2160,&open));
    p["delivery"]="server_transcode_hls".into();
    p["effective_recipe"]["dynamic_range"]="sdr".into();
    assert!(!transcode::accepts_for(&p,&f,2160,&open));
    p["effective_recipe"]["video_codec"]="h264".into();
    p["transformations"]=json!([{"name":"hdr_to_sdr_tonemap","executor":"server"}]);
    assert!(transcode::accepts_for(&p,&f,2160,&open));
    assert!(!transcode::allowed(&f,&json!({"player.direct_play":"only"})));
}

#[test]
fn avi_requests_compatible_delivery_and_cannot_end_as_an_empty_original() {
    let mut f = file(8, "1080p");
    f["container"] = "AVI".into();
    f["codec_video"] = "h264".into();
    for only in [false, true] {
        let mut t = Trial::new();
        if only { t.settings["player.direct_play"] = "only".into(); }
        t.open(1, json!({"choices":{"fileId":"8","pinsVersion":true,"audioIndex":1}}));
        t.server();
        t.tell(json!({"do":"watch","n":1,"watch":{"versions":[f]}}));
        assert!(t.quiet("/start"));
        assert_eq!(t.orders(), 0);
        if only {
            assert!(t.over().get("offerConversion").is_none());
        } else {
            assert_eq!(t.over()["offerConversion"], "8");
            assert_eq!(t.over()["autoConvert"], true);
            assert_eq!(t.over()["sound"], 1);
        }
    }
}

#[test]
fn webm_is_declared_only_for_a_confirmed_picture_decoder_and_the_selected_file() {
    for (codec, depth, available, direct) in [
        ("vp9", 8, true, true), ("vp9", 10, true, false), ("vp9", 8, false, false),
        ("av1", 8, true, true), ("av1", 8, false, false), ("vp8", 8, true, false),
    ] {
        let mut f = file(8, "720p");
        f["container"] = "webm".into();
        f["codec_video"] = codec.into();
        f["video_tracks"] = json!([{"codec":codec,"bit_depth":depth,"height":720,"width":1280}]);
        f["audio_tracks"] = json!([{"index":0,"codec":"opus","channels":2,"sample_rate":48000}]);
        let mut t = Trial::new();
        t.open(1, json!({"choices":{"fileId":"8","pinsVersion":true,"audioIndex":0},
            "video":{"detected":true,"vp9":available,"av1":available,"vp9Bits":8}}));
        t.server();
        t.tell(json!({"do":"watch","n":1,"watch":{"versions":[f]}}));
        if !direct {
            assert!(t.quiet("/start"), "{codec} {depth} {available}");
            assert_eq!(t.over()["offerConversion"], "8");
            continue
        }
        let request = t.asked("/start");
        let body = &request["body"];
        for key in ["/client_capabilities/containers", "/client_playback_context/deliveries/original_http/containers"] {
            let containers = body.pointer(key).unwrap().as_array().unwrap();
            assert_eq!(containers.iter().filter(|v| **v == "webm").count(), 1);
            assert!(!containers.iter().any(|v| v == "avi"));
        }
        t.answer(&request, 200, plan("one", 8, "/film.webm"));
        t.dress(1);
        t.extras(1, json!({}));
        assert_eq!(t.order().container, "webm");
        assert_eq!(t.order().video.codec, codec);
        assert_eq!(t.order().audio[0].codec, "opus");
        assert!(t.order().picture_notice.is_none());
    }
}

#[test]
fn transport_claim_is_file_specific_and_excludes_unverified_dolby_vision() {
    let server = protocol::Server::read(&json!({"installation_id":"test"})).unwrap();
    for (container,dv,accepted) in [("ts",0,true),("m2ts",0,true),("mpegts",7,false),("avi",0,false)] {
        let f = json!({"file_id":"8","container":container,"codec_video":"hevc","video_tracks":[{"dv_profile":dv}]});
        let body=protocol::start(&server,&Default::default(),"viewer","attempt",&f,None,0.0);
        let caps=&body["client_capabilities"]["containers"];
        assert_eq!(caps,&body["client_playback_context"]["deliveries"]["original_http"]["containers"]);
        assert_eq!(caps.as_array().unwrap().iter().any(|v| v==container),accepted);
    }
}

#[test]
fn the_only_multichannel_main_mix_keeps_the_4k_dolby_vision_file() {
    for codec in ["flac","alac","pcm_s24le"] {
        let mut f=file(8,"2160p");
        f["video_tracks"]=json!([{"codec":"hevc","dv_profile":5,"height":2160,"width":3840}]);
        f["audio_tracks"]=json!([{"index":9,"codec":codec,"channels":6,"sample_rate":48000,"language":"en"},
            {"index":2,"codec":"ac3","language":"en","is_audio_description":true}]);
        f["effective_audio_track_index"]=9.into();
        let mut t=Trial::new();
        t.open(1,json!({"video":{"detected":true,"localDownmix":true,"hdr":true,"dolbyVision":true,"hevc":true}}));
        t.server();
        t.tell(json!({"do":"watch","n":1,"watch":{"versions":[f]}}));
        let req=t.asked("/start");
        assert_eq!(req["body"]["audio_track_index"],9);
        let mut answer=plan("s1",8,"/movie");
        answer["playback_plan"]["selected_tracks"]["audio"]["index"]=9.into();
        t.answer(&req,200,answer);
        t.dress(1);
        t.extras(1,json!({}));
        let order=t.order();
        assert_eq!(order.delivery,spool_handoff::Delivery::File);
        assert_eq!(order.video.dolby_vision.unwrap().profile,5);
        assert_eq!(order.video.height,2160);
        assert_eq!(order.audio[0].codec,codec);
        assert!(order.keep_audio);
    }
}

#[test]
fn server_ladder_matrix() {
    let open=json!({"video":{"detected":true,"hevc":true,"hdr":true,"hdr10":true,
        "hlsAudio":{"surround":true,"ac3":true}}});
    for (name,src,delivery,video,audio,channels,step,picture,sound,words) in [
        ("other container","ac3","server_remux_hls","hevc","ac3",6,2,"hevc","ac3",""),
        ("audio only","flac","server_remux_hls","hevc","aac",6,3,"hevc","aac","FLAC is playing as AAC 5.1."),
        ("picture with TrueHD","truehd","server_transcode_hls","h264","aac",6,4,"h264","aac","TRUEHD is playing as AAC 5.1."),
        ("both fail","truehd","server_transcode_hls","h264","aac",2,4,"h264","aac","TRUEHD is playing as AAC stereo."),
        ("no route","truehd","server_remux_hls","av1","truehd",8,0,"","",""),
    ] {
        let mut f=file(8,"2160p");
        f["container"]="avi".into();
        f["audio_tracks"]=json!([{"codec":src,"channels":6,"index":0}]);
        let mut p=plan("s",8,"/movie.m3u8")["playback_plan"].take();
        p["delivery"]=delivery.into();
        p["effective_recipe"]=json!({"video_codec":video,"audio_codec":audio,"audio_channels":channels,
            "dynamic_range":"sdr","segment_container":"mpegts","height":1080});
        let allowed=transcode::accepts_for(&p,&f,2160,&open);
        let notice=transcode::notice(&p,&f,Some(0)).unwrap_or_default();
        let actual=if !allowed { 0 } else if delivery=="server_transcode_hls" { 4 } else if notice.is_empty() { 2 } else { 3 };
        assert_eq!(actual,step,"{name}");
        let mut t=Trial::new();
        let mut launch=open.clone();
        launch["convert"]=true.into();
        launch["choices"]=json!({"fileId":"8","pinsVersion":true,"audioIndex":0});
        t.open(1,launch);
        t.server();
        t.tell(json!({"do":"watch","n":1,"watch":{"versions":[f]}}));
        let req=t.asked("/start");
        t.answer(&req,200,json!({"outcome":"playable","playback_plan":p}));
        if !allowed {
            assert_eq!(t.orders(),0);
            assert_eq!(t.over()["how"],"cannot");
            continue
        }
        t.dress(1);
        t.extras(1,json!({}));
        let order=t.order();
        assert_eq!(order.delivery,spool_handoff::Delivery::Hls);
        assert_eq!(order.video.codec,picture);
        assert_eq!(order.audio[0].codec,sound);
        assert_eq!(order.audio[0].channels,channels);
        assert_eq!(order.picture_notice.as_deref().unwrap_or_default(),notice);
        assert!(notice.ends_with(words),"{name}: {notice}");
        assert_eq!(notice.contains("converted"),step==4);
    }
}

#[test]
fn avc_is_limited_by_its_own_display_row_even_on_a_4k_hevc_panel() {
    let open=json!({"video":{"detected":true,"hevc":true,
        "raster":{"h264":[1920,1088],"hevc":[3840,2160]},"maxFps":{"h264":30,"hevc":60}}});
    let mut body=json!({"file_id":8});
    transcode::request(&mut body,2160,&open);
    let caps=&body["client_capabilities"];
    assert_eq!(caps["video_evidence"],"platform_attested");
    assert_eq!(caps["video_decode"][1]["max_width"],1920);
    assert_eq!(caps["video_decode"][1]["max_frame_rate"],30);
    let f=file(8,"2160p");
    let mut p=plan("s",8,"/movie.m3u8")["playback_plan"].take();
    p["delivery"]="server_transcode_hls".into();
    for (width,fps,pass) in [(1920,"30000/1001",true),(1920,"60",false),(3840,"24",false)] {
        p["effective_recipe"]=json!({"video_codec":"h264","audio_codec":"aac","audio_channels":2,
            "dynamic_range":"sdr","segment_container":"mpegts","width":width,"height":1080,"frame_rate":fps});
        assert_eq!(transcode::accepts_for(&p,&f,2160,&open),pass);
    }
}

#[test]
fn no_conversion_can_follow_a_consumed_local_recovery() {
    let mut t=Trial::new();
    t.open(1,json!({"recoveryUsed":true}));
    t.server();
    t.watch(1);
    let req=t.asked("/start");
    t.answer(&req,200,plan("s1",8,"/movie"));
    t.dress(1);
    t.extras(1,json!({}));
    t.picture();
    t.fails(Failure::Decoder);
    assert_eq!(t.over()["how"],"cannot");
    assert!(t.over()["offerConversion"].is_null());
    assert!(t.over()["offerLocalAudio"].is_null());
    assert!(t.over()["offerP81"].is_null());
    assert!(t.quiet("/start"));
}

#[test]
fn an_encoded_hevc_plan_is_retired_before_one_avc_request_for_the_same_version() {
    let mut t=Trial::new();
    t.open(1,json!({"convert":true,"choices":{"fileId":"8","pinsVersion":true,"audioIndex":0},
        "video":{"detected":true,"hevc":true},"start":54.125,"cap":2160}));
    t.server();
    t.watch(1);
    let req=t.asked("/start");
    let mut answer=plan("unsupported",8,"/movie.m3u8");
    let p=&mut answer["playback_plan"];
    p["delivery"]="server_transcode_hls".into();
    p["effective_recipe"]=json!({"video_codec":"hevc","audio_codec":"aac","dynamic_range":"sdr","height":2160});
    t.answer(&req,200,answer.clone());
    assert_eq!(t.orders(),0);
    let stop=t.asked("/playback/unsupported");
    assert_eq!(stop["method"],"DELETE");
    t.answer(&stop,204,Value::Null);
    t.wait(500);
    let retry=t.asked("/start");
    for key in ["file_id","audio_track_id","audio_track_index","start_position","quality_preference"] {
        assert_eq!(retry["body"][key],req["body"][key],"{key}");
    }
    assert_eq!(retry["body"]["client_capabilities"]["codecs_video"],json!(["h264"]));
    answer["playback_plan"]["session_id"]="also-unsupported".into();
    t.answer(&retry,200,answer);
    assert_eq!(t.orders(),0);
    assert!(t.quiet("/start"));
}
