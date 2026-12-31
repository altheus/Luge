use super::*;

#[test]
fn embedded_retry_needs_an_unambiguous_identity_in_both_inventories() {
    let rows = |inventory: Value| {
        let plan = json!({"subtitle":{"inventory":inventory}});
        crate::silo::order::caption_keys(&plan, &json!({"file_id":7}))
    };
    let en = json!({"combined_index":0,"sync_key":"dialogue","source":"embedded","language":"en","codec":"srt"});
    let initial = rows(json!([en]));
    let mut moved = en.clone();
    moved["combined_index"] = 1.into();
    let later = rows(json!([moved]));
    assert_eq!(initial[0].follow(&later, true), Some(1));
    let duplicate = rows(json!([en, moved]));
    assert_eq!(initial[0].follow(&duplicate, true), None);
    assert_eq!(duplicate[0].follow(&initial, true), None);
    moved["stream_index"] = 12.into();
    let numbered = rows(json!([moved]));
    assert_eq!(initial[0].follow(&numbered, true), Some(1));
    assert_eq!(numbered[0].follow(&initial, true), Some(0));
    for unsupported in [false, true] {
        let mut other = en.clone();
        other["stream_index"] = 13.into();
        if unsupported { other["codec"] = "unsupported".into(); }
        let repeated = rows(json!([other, moved]));
        assert_eq!(initial[0].follow(&repeated, true), None);
        assert_eq!(repeated.last().unwrap().follow(&initial, true), None);
        assert_eq!(numbered[0].follow(&repeated, true), Some(1));
    }
    let mut unkeyed = moved.clone();
    unkeyed["sync_key"] = Value::Null;
    assert_eq!(initial[0].follow(&rows(json!([unkeyed])), true), None);
    for bad in [json!(-1), json!("12"), json!(1.5)] {
        let mut malformed = en.clone();
        malformed["stream_index"] = bad;
        let invalid = rows(json!([malformed]));
        assert_eq!(initial[0].follow(&invalid, true), None);
        assert_eq!(invalid[0].follow(&invalid, true), None);
    }
}

#[test]
fn decoded_retry_follows_the_remapped_caption_not_its_old_number() {
    for case in ["live switch","live off","unchanged","reordered","removed","viewer","old offer",
        "shared sync","replaced","duplicate stream","hidden duplicate","old duplicate",
        "number added","number omitted","number added shared"] {
        let mut t = Trial::new();
        let mut dv = file(8,"2160p");
        let mut sdr = file(7,"1080p");
        dv["video_tracks"] = json!([{"dv_profile":5}]);
        dv["hdr"] = true.into();
        let audio = json!([{"index":0,"language":"en","codec":"dts","profile":"DTS-HD MA","channels":6}]);
        dv["audio_tracks"] = audio.clone();
        sdr["audio_tracks"] = audio;
        let en = json!({"codec":"srt","language":"en","index":12});
        let es = json!({"codec":"srt","language":"es","index":11});
        dv["subtitle_tracks"] = json!([en]);
        sdr["subtitle_tracks"] = json!([es,en]);
        let watch = json!({"versions":[dv,sdr]});
        t.open(1,json!({"video":{"detected":true,"hdr":false,"hdr10":false,"dolbyVision":false},
            "choices":{"subtitleIndex":0,"audioIndex":0}}));
        t.server();
        t.tell(json!({"do":"watch","n":1,"watch":watch}));
        let start = t.asked("/start");
        assert_eq!(start["body"]["file_id"],"7");
        let mut first = plan("s1",7,"/film");
        let spanish = json!({"combined_index":0,"stream_index":11,"source":"embedded","language":"es","codec":"srt"});
        let mut english = json!({"combined_index":1,"stream_index":12,"source":"embedded","language":"en","codec":"srt"});
        if matches!(case, "shared sync" | "replaced" | "duplicate stream" | "hidden duplicate" | "old duplicate") {
            english["sync_key"] = "shared".into();
        }
        first["playback_plan"]["subtitle"] = json!({"inventory":[spanish,english]});
        if case.starts_with("number ") {
            english["sync_key"] = "dialogue".into();
            let before = &mut first["playback_plan"]["subtitle"]["inventory"][1];
            before["sync_key"] = "dialogue".into();
            if case.starts_with("number added") {
                before.as_object_mut().unwrap().remove("stream_index");
            } else {
                english.as_object_mut().unwrap().remove("stream_index");
            }
        }
        if case == "old duplicate" {
            first["playback_plan"]["subtitle"]["inventory"].as_array_mut().unwrap().push(
                json!({"combined_index":2,"stream_index":12,"source":"embedded","codec":"unsupported"}));
        }
        t.answer(&start,200,first);
        t.dress(1);
        t.extras(1,json!({}));
        assert_eq!(t.order().selected_subtitle.as_deref(),Some("s1"));
        if case.starts_with("live ") {
            t.picture();
            t.event(Event::Tracks { order_id:t.order().id.clone(), audio:Some("a0".into()),
                subtitle:(case=="live switch").then(|| "s0".into()), secondary_subtitle:None });
            t.event(Event::Failed { order_id:t.order().id.clone(), at_ms:44_000, why:Failure::Passthrough,
                attempted_audio:Some("a0".into()), retry_at_ms: None, renewal_rejected:false, message:String::new() });
        } else { t.fails(Failure::Passthrough); }
        let offer=t.over().clone();
        assert_eq!(offer["offerLocalAudio"],"7");
        if case=="live off" {
            assert_eq!(offer["captionOff"],true);
            assert!(offer.get("captionFrom").is_none());
        } else { assert_eq!(offer["captionFrom"],1); }
        if case=="viewer" { t.tell(json!({"do":"viewer"})); }
        let from=if case=="old offer" { 99 } else { 1 };
        let mut retry=json!({"localAudio":"7","audioMix":offer["audioMix"],
            "choices":{"fileId":"7","pinsVersion":true,"audioIndex":0,"subtitleOff":true}});
        if case!="live off" { retry["captionFrom"]=from.into(); }
        t.open(2,retry);
        t.tell(json!({"do":"watch","n":2,"watch":watch}));
        let stop=t.asked("/playback/s1");
        t.answer(&stop,200,json!({}));
        let next=t.asked("/start");
        let mut second=plan("s2",7,"/film");
        let mut tracks=json!([spanish,english]);
        if matches!(case,"reordered" | "live switch" | "live off") {
            tracks[0]["combined_index"]=1.into();
            tracks[1]["combined_index"]=0.into();
        } else if case=="removed" {
            tracks[1]["language"]="fr".into();
        } else if case == "number added shared" {
            tracks.as_array_mut().unwrap().push(english.clone());
            tracks[2]["combined_index"] = 2.into();
            tracks[2]["stream_index"] = 13.into();
        } else if matches!(case, "shared sync" | "replaced") {
            tracks[1]["stream_index"] = 13.into();
            if case == "shared sync" {
                tracks.as_array_mut().unwrap().push(english.clone());
                tracks[2]["combined_index"] = 2.into();
            }
        } else if matches!(case, "duplicate stream" | "hidden duplicate") {
            tracks.as_array_mut().unwrap().push(english.clone());
            tracks[2]["combined_index"] = 2.into();
            if case == "hidden duplicate" {
                tracks[2]["codec"] = "unsupported".into();
            }
        }
        second["playback_plan"]["subtitle"]=json!({"inventory":tracks});
        t.answer(&next,200,second);
        t.dress(2);
        t.extras(2,json!({}));
        assert!(t.order().local_audio);
        let expected=match case {
            "unchanged" | "number added" | "number omitted" => Some("s1"),
            "reordered" => Some("s0"), "live switch" => Some("s1"), "shared sync" => Some("s2"), _ => None
        };
        assert_eq!(t.order().selected_subtitle.as_deref(),expected,"{case}");
        assert_eq!(t.order().subtitle_notice.is_some(),expected.is_none() && case!="live off","{case}");
        assert!(t.films.desk.retry_caption.is_none());
    }
}

fn pick(t: &mut Trial, at: i64) -> Value {
    t.tell(json!({"do":"command","name":"select_audio_track","sessionId":"s1","trackId":at}))
}

fn report(t: &mut Trial, at: i64) {
    t.event(Event::Tracks { order_id:t.order().id.clone(), audio:Some(format!("a{at}")),
        subtitle:None, secondary_subtitle:None });
}

#[test]
fn failed_live_switch_retries_only_the_attempted_mix_and_never_acknowledges_it() {
    for phone in [false, true] {
        for presented in [false, true] {
            let mut t = Trial::playing("/f");
            t.picture();
            if phone { assert!(pick(&mut t, 1).is_null()); }
            if presented { report(&mut t, 1); }
            let writes = t.pages.iter().filter(|p| p["is"] == "sound").count();
            t.event(serde_json::from_value(json!({"is":"failed", "order_id":t.order().id, "at_ms":44000,
                "why":"passthrough", "attempted_audio":"a1", "message":"unavailable"})).unwrap());
            assert_eq!(t.over()["offerLocalAudio"], "8");
            assert_eq!(t.over()["sound"], 1, "retry the selected mix only");
            assert_eq!(t.over()["audioMix"][4], "de");
            assert_eq!(t.pages.iter().filter(|p| p["is"] == "sound").count(), writes);
            assert_eq!(writes, usize::from(presented));
        }
    }
}

#[test]
fn live_passthrough_failure_cannot_guess_a_mix_from_the_previous_picture() {
    for audio in [json!(null), json!("a44"), json!("s1"), json!("a01")] {
        let mut t = Trial::playing("/f");
        t.picture();
        t.event(serde_json::from_value(json!({"is":"failed", "order_id":t.order().id, "at_ms":44000,
            "why":"passthrough", "attempted_audio":audio, "message":"unavailable"})).unwrap());
        assert!(t.over().get("offerLocalAudio").is_none());
        assert!(!t.pages.iter().any(|p| p["is"] == "sound"));
    }
}

#[test]
fn a_phone_choice_made_before_the_picture_waits_for_the_exact_opening_mix() {
    for (heard,writes) in [(0,0), (1,1)] {
        let mut t = Trial::playing("/f");
        let old = t.order().id.clone();
        assert_eq!(pick(&mut t, 1), Value::Null);
        assert_ne!(t.order().id, old);
        assert_eq!(t.order().selected_audio.as_deref(), Some("a1"));
        assert!(t.order().keep_audio);
        t.picture();
        t.event(Event::AudioObserved { order_id:old, audio:"a1".into() });
        assert!(!t.pages.iter().any(|p| p["is"] == "sound"));
        for _ in 0..2 {
            t.event(Event::AudioObserved { order_id:t.order().id.clone(), audio:format!("a{heard}") });
        }
        assert_eq!(t.pages.iter().filter(|p| p["is"] == "sound").count(),writes);
        assert_eq!(t.tell(json!({"do":"snapshot"}))["selectedAudioTrackId"], heard);
    }
}

#[test]
fn a_refused_return_allows_the_previous_pick_to_be_acknowledged() {
    let mut t = Trial::playing("/f");
    t.picture();
    for index in [1,0] { assert!(pick(&mut t,index).is_null()); }
    t.event(Event::AudioRefused { order_id:t.order().id.clone(), audio:"a0".into() });
    report(&mut t,1);
    assert_eq!(t.tell(json!({"do":"snapshot"}))["selectedAudioTrackId"],1);
    assert_eq!(t.pages.iter().filter(|p| p["is"] == "sound").count(),1);
}

#[test]
fn an_in_place_renewal_does_not_consume_the_observed_mix() {
    let mut t = Trial::playing("/f");
    t.picture();
    t.wants(Want::NewLink,false);
    t.event(Event::AudioObserved { order_id:t.order().id.clone(), audio:"a1".into() });
    assert_eq!(t.tell(json!({"do":"snapshot"}))["selectedAudioTrackId"],1);
    assert!(!t.pages.iter().any(|p| p["is"] == "sound"));
}

#[test]
fn phone_echo_cannot_revert_a_b_a_but_the_next_local_press_can() {
    let mut t = Trial::playing("/f");
    t.picture();
    for at in [1, 0] { assert!(pick(&mut t, at).is_null()); }
    report(&mut t, 1);
    assert_eq!(t.tell(json!({"do":"snapshot"}))["selectedAudioTrackId"], 0);
    report(&mut t, 0);
    report(&mut t, 1);
    report(&mut t, 0);
    let picks: Vec<_> = t.pages.iter().filter(|v| v["is"] == "sound")
        .map(|v| v["index"].as_i64().unwrap()).collect();
    assert_eq!(picks, [1, 0], "only confirmed changes write the preference");
}

#[test]
fn an_automatic_sibling_updates_the_phone_without_saving_or_swallowing_the_next_pick() {
    let mut t = Trial::playing("/f");
    t.picture();
    let order = t.order().id.clone();
    let writes = |t: &Trial| t.pages.iter().filter(|v| v["is"] == "sound").count();
    for (id,mix) in [("retired","a1"),(&*order,"a99"),(&*order,"s1")] {
        t.event(Event::AudioObserved { order_id:id.into(), audio:mix.into() });
        assert_eq!(t.tell(json!({"do":"snapshot"}))["selectedAudioTrackId"], 0);
    }
    t.event(Event::AudioObserved { order_id:order.clone(), audio:"a1".into() });
    assert_eq!(t.tell(json!({"do":"snapshot"}))["selectedAudioTrackId"], 1);
    assert_eq!(writes(&t),0);
    assert_eq!(pick(&mut t, 0), Value::Null);
    assert!(matches!(t.player.last(), Some(Command::Tracks { audio:Some(a), .. }) if a == "a0"));
    assert_eq!(writes(&t),0);
    report(&mut t,1);
    assert_eq!(writes(&t),0, "a refused pick must not be remembered");
    assert_eq!(pick(&mut t,0),Value::Null);
    report(&mut t,0);
    report(&mut t,0);
    assert_eq!(writes(&t),1);
    assert_eq!(t.tell(json!({"do":"snapshot"}))["selectedAudioTrackId"], 0);
}

#[test]
fn untagged_move_duplicate_position_and_embedded_commentary_have_distinct_outcomes() {
    use super::super::pick::same_sound;
    let a = json!({"codec":"DTS","channels":6,"index":9,"language":"und"});
    let b = json!({"codec":"dts","channels":6,"index":4});
    let c = json!({"codec":"ac3","index":12});
    let file = |x: &Value, y: &Value| json!({"audio_tracks":[x,y]});
    assert_eq!(same_sound(&file(&c,&a), &file(&b,&c), Some(9)), Some(4));
    assert_eq!(same_sound(&file(&a,&b), &file(&b,&a), Some(4)), Some(9));
    let main = json!({"language":"en","codec":"ac3","index":1});
    let comment = json!({"language":"eng","codec":"ac3","embedded_title":"Director commentary"});
    assert_eq!(same_sound(&file(&main,&a), &file(&comment,&c), Some(1)), None);
    assert_eq!(same_sound(&file(&main,&a), &file(&main,&main), Some(1)), None);
}

#[test]
fn only_an_explicit_or_remembered_opening_mix_disables_automatic_siblings() {
    for source in ["options", "series", "automatic"] {
        let mut t = Trial::new();
        let mut choices = json!({});
        if source == "options" { choices = json!({"fileId":"8", "audioIndex":0}) }
        t.open(1, json!({"choices":choices}));
        t.server();
        let mut movie = file(8, "2160p");
        movie["audio_tracks"] = json!([
            {"language":"en","codec":"truehd","channels":8,"sample_rate":48000,"default":true},
            {"language":"en","codec":"ac3","channels":6,"sample_rate":48000}
        ]);
        let mut message = json!({"do":"watch","n":1,"watch":{"versions":[movie]}});
        if source == "series" { message["savedAudio"] = 0.into(); }
        t.tell(message);
        let start = t.asked("/start");
        t.answer(&start, 200, plan("s1", 8, "/f"));
        t.dress(1);
        t.extras(1, json!({}));
        assert_eq!(t.order().selected_audio.as_deref(), Some("a0"));
        assert_eq!(t.order().keep_audio, source != "automatic", "{source}");
        assert!(!t.order().local_audio, "this is not a request to decode");
    }
}

#[test]
fn saved_sparse_mix_drives_dress_and_player_even_if_original_plan_defaults_to_first() {
    let mut t = Trial::new();
    t.open(1, json!({}));
    t.server();
    let mut f = file(8, "2160p");
    f["audio_tracks"] = json!([{"index":3,"codec":"dts"},{"index":9,"codec":"dts"}]);
    t.tell(json!({"do":"watch","n":1,"watch":{"versions":[f]},"savedAudio":9}));
    let start = t.asked("/start");
    assert_eq!(start["body"]["audio_track_id"], "file:8:audio:9");
    let mut reply = plan("s1", 8, "/f");
    reply["playback_plan"]["selected_tracks"]["audio"]["index"] = 3.into();
    t.answer(&start, 200, reply);
    assert_eq!(t.pages.last().unwrap()["sound"], 9);
    t.dress(1);
    t.extras(1, json!({}));
    assert_eq!(t.order().selected_audio.as_deref(), Some("a9"));
    assert!(t.order().keep_audio);
}

#[test]
fn stale_session_and_malformed_ids_are_refused_without_a_write() {
    let mut t = Trial::playing("/f");
    t.picture();
    for (session, at) in [("s0",json!(1)), ("s1",json!(1.25)), ("s1",json!(-0.2))] {
        assert!(t.tell(json!({"do":"command","name":"select_audio_track","sessionId":session,"trackId":at})).is_string());
    }
    assert!(!t.pages.iter().any(|m| m["is"] == "sound"));
    assert!(!t.player.iter().any(|c| matches!(c,Command::Tracks { .. })));
}

#[test]
fn saved_mix_fallback_is_automatic_and_keeps_picture_notice() {
    let mut t = Trial::new();
    let mut f = file(7, "1080p");
    f["video_tracks"] = json!([{"hdr10_plus":true}]);
    f["audio_tracks"] = json!([{"index":1,"language":"en","codec":"ac3","default":true},
        {"index":2,"language":"fr","codec":"ac3","channels":6}]);
    t.open(1,json!({"video":{"detected":true,"hdr":true,"hdr10":true}}));
    t.server();
    let words = "Your saved audio isn't in this version. Playing French AC3 5.1.";
    t.tell(json!({"do":"watch","n":1,"watch":{"versions":[f]},
        "fallbackAudio":2,"audioFallback":words,"fallbackFile":7}));
    let start = t.asked("/start");
    assert_eq!(start["body"]["audio_track_index"],2);
    t.answer(&start,200,plan("s1",7,"/file"));
    t.dress(1);
    t.extras(1,json!({}));
    let order = t.order();
    assert!(!order.keep_audio);
    assert!(order.picture_notice.as_deref().unwrap().contains(words));
    assert!(order.picture_notice.as_deref().unwrap().contains("HDR10+"));
}

#[test]
fn saved_mix_does_not_replace_a_missing_explicit_pick() {
    let mut t = Trial::new();
    t.open(1,json!({"choices":{"audioIndex":77}}));
    t.server();
    t.watch(1);
    assert!(t.quiet("/start"));
    assert_eq!(t.over()["notice"],super::super::phone::NO_MIX);
}

#[test]
fn start_diagnostics_are_fixed_and_emitted_once_before_media() {
    for reason in ["start_watch", "start_audio_missing", "start_reject_file", "start_no_plan", "start_cancelled"] {
        let mut t = Trial::new();
        let choices = if reason == "start_audio_missing" { json!({"audioIndex":99}) } else { json!({}) };
        t.open(1,json!({"choices":choices}));
        t.server();
        let message = match reason {
            "start_watch" => json!({"do":"watch","n":1,"watch":null}),
            "start_audio_missing" => json!({"do":"watch","n":1,"watch":{"versions":[file(8,"2160p")]}}),
            "start_cancelled" => json!({"do":"stop","n":1}),
            _ => {
                t.watch(1);
                let start = t.asked("/start");
                let (status, body) = if reason == "start_no_plan" {
                    (403, problem("private-detail"))
                } else {
                    (200, plan("s1",99,"/private"))
                };
                json!({"do":"answer","id":start["id"],"status":status,"body":body.to_string(),
                    "server":"https://silo.test","profile":"p"})
            }
        };
        for input in [message, json!({"do":"drop","n":1})] {
            t.films.tell(t.now,&input,Kept { settings:json!({}), left:None });
        }
        let logs: Vec<_> = t.films.desk.out.iter().filter_map(|out| match out {
            Out::Log(line) => Some(line.as_str()), _ => None,
        }).collect();
        assert_eq!(logs,[reason]);
    }
}
