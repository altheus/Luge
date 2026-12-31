use super::*;

fn versions() -> Value {
    // One movie, two equal-height versions in reverse bitrate order. The
    // order of streams and the server's selected stream can vary by file.
    let mut movie = file(8, "4K");
    movie["bitrate"] = 75421.into();
    movie["video_tracks"] = json!([{"dv_profile":8,"dv_bl_compat_id":1,"width":3840,"height":2160}]);
    movie["hdr"] = true.into();
    movie["effective_audio_track_index"] = 2.into();
    movie["effective_audio_language"] = "en".into();
    movie["audio_tracks"] = json!([
        {"language":"eng","codec":"truehd","profile":"TrueHD + Atmos","channels":8,"sample_rate":48000,"bitrate":4107,"default":true},
        {"language":"en","codec":"eac3","channels":8,"sample_rate":48000,"bitrate":1024},
        {"language":"en","codec":"dts","profile":"DTS-HD MA","channels":6,"sample_rate":48000,"bitrate":3772},
        {"language":"en","codec":"ac3","channels":2,"sample_rate":48000,"bitrate":192}
    ]);
    let mut small = movie.clone();
    small["file_id"] = "7".into();
    small["bitrate"] = 75419.into();
    small["audio_tracks"].as_array_mut().unwrap().reverse();
    let mut lower = file(6, "1080p");
    lower["bitrate"] = 99999.into();
    json!({"user_data":{"position_seconds":90, "last_file_id":"7"},
        "versions":[small,lower,movie],"playback_variants":[{"parts":[{"part_index":1,
        "versions":[{"file_id":7},{"file_id":6},{"file_id":8}]}]}]})
}

fn play_auto(watch:Value, choices:Value, start_over:bool, saved:Option<i64>, wanted_file:u64,
    wanted_index:i64, ordinal:u32, forced:bool) -> Order {
    let mut t = Trial::new();
    let mut open = json!({"choices":choices,"video":{"detected":true,"hdr":true,"hdr10":true,"dolbyVision":true}});
    if start_over { open["start"] = 0.into(); }
    t.open(1,open);
    t.server();
    t.tell(json!({"do":"watch","n":1,"watch":watch,"savedAudio":saved}));
    let start = t.asked("/start");
    let body = &start["body"];
    assert_eq!(body["file_id"],wanted_file.to_string());
    assert_eq!(body["start_position"].as_f64(),Some(if start_over {0.0} else {83.0}));
    assert_eq!(body["audio_track_index"],wanted_index);
    assert_eq!(body["audio_track_id"],format!("file:{wanted_file}:audio:{wanted_index}"));
    // Legacy original-file plans may echo a stale default, including a
    // *valid* index of a different track. The playable original has them all.
    let mut reply = plan("s",wanted_file,"/movie");
    reply["playback_plan"]["selected_tracks"]["audio"]["index"] = if wanted_index==0 {2} else {0}.into();
    t.answer(&start,200,reply);
    assert_eq!(t.pages.last().unwrap()["sound"],wanted_index);
    t.dress(1);
    t.extras(1,json!({}));
    let order = t.order();
    let id = format!("a{wanted_index}");
    assert_eq!(order.selected_audio.as_ref(),Some(&id));
    assert_eq!(order.audio[ordinal as usize].id,id);
    assert_eq!(order.audio[ordinal as usize].ordinal,ordinal);
    assert_eq!(order.keep_audio,forced);
    assert!(!order.local_audio);
    order.clone()
}

#[test]
fn quality_auto_picks_resolution_then_unrounded_bitrate_in_both_entry_points() {
    for over in [true,false] {
        let w = versions();
        let o = play_auto(w,json!({}),over,None,8,0,0,false);
        assert_eq!(o.audio[0].codec,"truehd");
        assert!(o.audio[0].atmos);
        assert_eq!(o.bitrate_kbps,75421);
    }
}

#[test]
fn quality_auto_ranks_the_sound_on_the_chosen_copy_regardless_of_format() {
    for over in [true,false] {
        for (i,codec) in ["truehd","eac3","dts","ac3"].into_iter().enumerate() {
            let mut watch=versions();
            let audio=&mut watch["versions"][2]["audio_tracks"];
            audio[i]["bitrate"]=4301.into();
            let at=[9,5,12,1][i];
            for (row,n) in [9,5,12,1].into_iter().enumerate() { audio[row]["index"]=n.into(); }
            watch["versions"][2]["effective_audio_track_index"]=5.into();
            let o=play_auto(watch,json!({"fileId":"8","pinsVersion":true}),over,None,8,at,i as u32,false);
            assert_eq!(o.audio[i].codec,codec);
        }
    }
}

#[test]
fn quality_auto_preserves_explicit_saved_and_pinned_intent_even_at_lower_rates() {
    for over in [true,false] {
        play_auto(versions(),json!({"fileId":"7","pinsVersion":true,"audioIndex":0}),over,None,7,0,0,true);
        play_auto(versions(),json!({"fileId":"8","pinsVersion":true}),over,Some(3),8,3,3,true);
        play_auto(versions(),json!({"fileId":"7","pinsVersion":true}),over,None,7,3,3,false);
    }
}

#[test]
fn quality_auto_stays_in_the_intended_language_and_excludes_alternate_roles() {
    for field in [json!({"title":"Director’s Commentary"}),json!({"commentary":true}),
        json!({"embedded_title":"Audio Description"}),json!({"is_descriptive":true}),
        json!({"language":"en-GB"}),json!({"language":"fr"}),json!({"codec":"unknown"})] {
        let mut w=versions();
        let m=&mut w["versions"][2];
        m["effective_audio_language"]="es-MX".into();
        m["effective_audio_track_index"]=3.into();
        for row in m["audio_tracks"].as_array_mut().unwrap(){row["language"]="es-MX".into();}
        m["audio_tracks"][0].as_object_mut().unwrap().extend(field.as_object().unwrap().clone());
        play_auto(w,json!({"fileId":"8","pinsVersion":true}),false,None,8,2,2,false);
    }
}

#[test]
fn quality_auto_prefers_intact_hdr_to_sdr_at_equal_resolution_in_either_order() {
    use crate::silo::automatic_version;
    let mut w=versions();
    let mut open=json!({"video":{"detected":true,"hdr":true,"hdr10":true,"dolbyVision":true}});
    let chosen=|o:&Value,w:&Value|id(&automatic_version(o,w,&mut json!({})).unwrap()["file_id"]);
    w["versions"][2]["hdr"]=false.into();
    w["versions"][2]["video_tracks"]=json!([{"width":3840,"height":2160}]);
    for ordered in [true,false] {
        if !ordered { w["playback_variants"]=Value::Null; }
        w["versions"][0]["bitrate"]=75419.into();
        assert_eq!(chosen(&open,&w),"7","intact Dolby Vision beats higher-rate SDR");
        let mut hdr10 = w.clone();
        hdr10["versions"][0]["video_tracks"] = json!([{"width":3840,"height":2160}]);
        assert_eq!(chosen(&open,&hdr10),"7","intact HDR10 beats higher-rate SDR");
        let mut both_sdr = hdr10.clone();
        both_sdr["versions"][0]["hdr"] = false.into();
        assert_eq!(chosen(&open,&both_sdr),"8","bitrate decides between two SDR copies");
        w["versions"][0]["bitrate"]=75422.into();
        assert_eq!(chosen(&open,&w),"7");
    }
    open["video"]["dolbyVision"]=false.into();
    open["video"]["hdr"]=false.into();
    open["video"]["hdr10"]=false.into();
    assert_eq!(chosen(&open,&w),"8");
    open["cap"]=1080.into();
    assert_eq!(chosen(&open,&w),"6");
}

#[test]
fn quality_auto_demux_gets_the_richest_compatible_mix_on_start_over_and_resume() {
    let mut heard = Vec::new();
    for over in [true,false] {
        let mut t = Trial::new();
        let mut open=json!({"choices":{"fileId":"8","pinsVersion":true}});
        if over { open["start"]=0.into(); }
        t.open(1,open);
        t.server();
        t.tell(json!({"do":"watch","n":1,"watch":versions()}));
        let start = t.asked("/start");
        let mut reply = plan("s",8,"/movie");
        reply["playback_plan"]["selected_tracks"]["audio"]["index"] = 2.into();
        t.answer(&start,200,reply);
        t.dress(1);
        t.extras(1,json!({}));
        let o=t.order();
        let track=o.audio.iter().find(|row|Some(&row.id)==o.selected_audio.as_ref()).unwrap();
        heard.push((track.ordinal,track.codec.clone(),track.bitrate_kbps));
    }
    assert_eq!(heard,vec![(0,"truehd".to_owned(),4107);2]);
}

#[test]
fn quality_auto_cap_missing_dimensions_rate_and_stable_ties() {
    let mut w=versions();
    let pick=|w:&Value,cap:u32|id(&super::super::pick::version(w,&json!({}),cap).unwrap()["file_id"]);
    w["versions"][0]["resolution"]=Value::Null;
    w["versions"][2]["resolution"]=Value::Null;
    assert_eq!(pick(&w,2160),"8");
    assert_eq!(pick(&w,1080),"6");
    w["versions"][0]["bitrate"]=75421.into();
    assert_eq!(pick(&w,2160),"7","equal metadata preserves server order");
    for absent in [Value::Null,json!(0),json!(-1),json!("NaN"),json!(1.2e100)] {
        w["versions"][0]["bitrate"]=absent;
        assert_eq!(pick(&w,2160),"8");
    }
    w["versions"][2]["bitrate"]=Value::Null;
    w["versions"][0]["file_size"]=2_000_000_000.into();
    w["versions"][2]["file_size"]=1_900_000_000.into();
    w["versions"][0]["duration_seconds"]=1300.into();
    w["versions"][2]["duration_seconds"]=1000.into();
    assert_eq!(pick(&w,2160),"8","compare bytes per second, not file size");
}

#[test]
fn quality_auto_equal_rates_and_missing_rates_prefer_the_default_in_the_language() {
    for rate in [Value::Null,json!(0),json!(2319)] {
        let mut w=versions();
        for row in w["versions"][2]["audio_tracks"].as_array_mut().unwrap() {row["bitrate"]=rate.clone();}
        play_auto(w,json!({"fileId":"8","pinsVersion":true}),true,None,8,0,0,false);
    }
}

#[test]
fn quality_auto_declines_unknown_codecs_and_alternate_roles_before_start() {
    for exclusion in [
        json!({"codec":"unrecognised"}), json!({"is_audio_description":true}),
        json!({"is_hearing_impaired":true}),json!({"visual_impaired":true}),
        json!({"title":"English (described video)"}),json!({"title":"English audio description"}),
        json!({"title":"Commentary"}), json!({"title":"English AD"}),
        json!({"title":"English (Descriptive)"}),json!({"embedded_title":"English / Commentary"}),
    ] {
        let mut w=versions();
        let top=&mut w["versions"][2]["audio_tracks"][0];
        top.as_object_mut().unwrap().extend(exclusion.as_object().unwrap().clone());
        let mix=super::super::pick::auto_sounds(&w["versions"][2]);
        assert_eq!(mix, [2,1,3], "{exclusion}");
    }
}

#[test]
fn quality_auto_uses_valid_identities_only_and_ignores_impossible_ordinals() {
    use super::super::pick::auto_sounds;
    for invalid in [json!(-1),json!(1.5),json!("2"),json!(9_007_199_254_740_992_i64)] {
        let mut w=versions();
        w["versions"][2]["audio_tracks"][0]["index"]=invalid;
        let mix=auto_sounds(&w["versions"][2]);
        assert!(!mix.is_empty() && mix.iter().all(|id|[1,2,3].contains(id)));
    }
    let mut m=versions()["versions"][2].take();
    m["audio_tracks"][0]["index"]=2.into();
    assert_eq!(auto_sounds(&m),[1,3]);
    m["audio_tracks"][0]["index"]=0.into();
    let rows=m["audio_tracks"].as_array_mut().unwrap();
    rows.resize(512,json!({"codec":"ac3","language":"fr"}));
    rows.push(json!({"codec":"truehd","language":"en","bitrate":8000}));
    assert_eq!(auto_sounds(&m),[0,2,1,3]);
}

#[test]
fn quality_auto_guards_language_boundaries_including_unspecified_audio() {
    use super::super::pick::auto_sounds;
    let mut m=versions()["versions"][2].take();
    m["effective_audio_language"]=Value::Null;
    for t in m["audio_tracks"].as_array_mut().unwrap() {t["language"]="und".into();}
    assert_eq!(auto_sounds(&m),[0,2,1,3]);
    m["audio_tracks"][0]["language"]="fr".into();
    assert!(auto_sounds(&m).is_empty(),"mixed languages and unspecified intent");
    m["effective_audio_language"]="es-MX".into();
    for (i,tag) in ["es-ES","spa","es-MX","es-mx"].into_iter().enumerate() {
        m["audio_tracks"][i]["language"]=tag.into();
    }
    assert_eq!(auto_sounds(&m),[2,3,1]);
}

#[test]
fn quality_auto_changes_video_only_for_a_playable_alternative() {
    use crate::silo::automatic_version;
    let mut w=versions();
    let mut open=json!({"video":{"detected":true,"hdr":true,"hdr10":true,"dolbyVision":true}});
    let pick=|o:&Value,w:&Value|id(&automatic_version(o,w,&mut json!({})).unwrap()["file_id"]);
    for codec in ["av1","vp9"] {
        w["versions"][2]["codec_video"]=codec.into();
        assert_eq!(pick(&open,&w),"7");
        open["video"][codec]=true.into();
        assert_eq!(pick(&open,&w),"8");
    }
    w["versions"][2]["codec_video"]="unsupported".into();
    assert_eq!(pick(&open,&w),"7");
    w["versions"][0]["codec_video"]="unsupported".into();
    assert_eq!(pick(&open,&w),"6");
    assert_eq!(id(&automatic_version(&open,&w,&mut json!({"fileId":"8","pinsVersion":true})).unwrap()["file_id"]),"8");
}
use crate::silo::list;

fn review_watch(movie: Value, opening: Value, saved: Value) -> Trial {
    let mut t = Trial::new();
    t.open(1, opening);
    t.server();
    t.tell(json!({"do":"watch","n":1, "watch":{"versions":[movie]},
        "savedAudio":saved,"savedAudioFile":"8"}));
    t
}

#[test]
fn quality_follow_lone_mix_cannot_be_overridden_by_a_different_language() {
    for over in [true,false] {
        let mut w=versions();
        let m=&mut w["versions"][2];
        m["effective_audio_track_index"]=9.into();
        m["audio_tracks"]=json!([
            {"index":9,"codec":"truehd","language":"eng","channels":8,"default":true},
            {"index":2,"codec":"ac3","language":"fr","channels":6}]);
        let order=play_auto(w,json!({}),over,None,8,9,0,false);
        assert_eq!(order.auto_audio, ["a9"]);
    }
}

#[test]
fn quality_follow_ambiguous_audio_cannot_silently_land_on_the_first_row() {
    let mut f=file(8,"1080p");
    f["audio_tracks"]=json!([
        {"index":9,"codec":"ac3","language":"en","title":"Commentary"},
        {"index":9,"codec":"ac3","language":"en"}]);
    f["effective_audio_track_index"]=9.into();
    let mut t=review_watch(f,json!({}),Value::Null);
    if !t.quiet("/start") {
        let start=t.asked("/start");
        let mut reply=plan("r",8,"/movie");
        reply["playback_plan"]["selected_tracks"]["audio"]["index"]=9.into();
        t.answer(&start,200,reply);
    }
    assert!(t.pages.iter().any(|e|e["is"]=="over"));
    assert_eq!(t.orders(),0);
}

#[test]
fn quality_follow_legacy_start_uses_local_language_when_the_original_echo_is_stale() {
    let mut f=file(8,"1080p");
    f["effective_audio_track_index"]=1.into();
    let mut t=review_watch(f,json!({}),Value::Null);
    let start=t.asked("/start");
    assert!(start["body"].get("audio_track_id").is_none());
    t.answer(&start,200,plan("r",8,"/movie"));
    assert_eq!(t.pages.last().unwrap()["sound"],1);
    t.dress(1);
    t.extras(1,json!({}));
    assert_eq!(t.order().selected_audio.as_deref(),Some("a1"));
}

#[test]
fn quality_follow_both_original_codec_lists_cover_only_detected_video_and_fit_audio() {
    for codec in ["av1","vp9"] {
        let mut f=file(8,"2160p");
        f["codec_video"]=codec.into();
        f["audio_tracks"]=json!([
            {"codec":"flac","language":"eng","channels":6,"bitrate":8000,"sample_rate":48000},
            {"codec":"eac3","language":"eng","channels":6,"bitrate":768,"sample_rate":48000},
            {"codec":"flac","language":"eng","channels":2,"bitrate":3600,"sample_rate":96000}
        ]);
        f["effective_audio_track_index"]=0.into();
        let mut t=review_watch(f,json!({"video":{"detected":true,(codec):true}}),Value::Null);
        let b=t.asked("/start")["body"].take();
        let cap=&b["client_capabilities"];
        let routes=&b["client_playback_context"]["deliveries"];
        let orig=&routes["original_http"];
        assert!(list(&orig["video_codecs"]).contains(&json!(codec)));
        assert_eq!(cap["codecs_video"],orig["video_codecs"]);
        assert_eq!(cap["codecs_audio"],orig["audio_decode_codecs"]);
        assert_eq!(b["audio_track_index"],2);
        assert!(list(&orig["audio_decode_codecs"]).contains(&json!("flac")));
        assert_eq!(routes["hls"]["enabled"],false);
        assert_eq!(routes["progressive"]["enabled"],false);
    }
}

#[test]
fn quality_follow_rejects_non_playable_channel_and_rate_metadata() {
    let mut f=file(8,"1080p");
    f["effective_audio_track_index"]=0.into();
    f["audio_tracks"]=json!([
        {"codec":"flac","language":"en","channels":6,"bitrate":6500,"sample_rate":48000},
        {"codec":"ac3","language":"en","channels":6,"bitrate":5400,"sample_rate":96000},
        {"codec":"opus","language":"en","channels":10,"bitrate":5100,"sample_rate":48000},
        {"codec":"mp3","language":"en","channels":2,"bitrate":320,"sample_rate":44100},
        {"codec":"ac3","language":"en","channels":2,"bitrate":192,"sample_rate":48000}]);
    let mut t=review_watch(f,json!({"video":{"detected":true}}),Value::Null);
    let b=t.asked("/start")["body"].take();
    assert_eq!(b["audio_track_index"],3);
    assert!(list(&b["client_capabilities"]["codecs_audio"]).contains(&json!("mp3")));
    assert_eq!(b["client_capabilities"]["codecs_audio"],b["client_playback_context"]["deliveries"]["original_http"]["audio_decode_codecs"]);
}

#[test]
fn quality_follow_track_only_video_is_not_mistaken_for_music() {
    let mut f=file(8,"2160p");
    f.as_object_mut().unwrap().remove("codec_video");
    f["video_tracks"]=json!([{"width":3840,"height":2160,"codec":"hevc"}]);
    let mut t=review_watch(f,json!({"video":{"detected":true}}),Value::Null);
    assert_eq!(t.asked("/start")["body"]["file_id"],"8");
}

#[test]
fn quality_follow_roles_agree_for_auto_explicit_and_saved_audio() {
    use super::super::pick::{exact_sound, saved_sound};
    let mut first=file(8,"1080p");
    first["audio_tracks"]=json!([{"index":2,"language":"en","channels":6,"codec":"ac3"}]);
    for role in ["is_audio_description","visual_impaired","is_hearing_impaired","is_commentary"] {
        let mut other=first.clone();
        other["audio_tracks"][0][role]=true.into();
        assert_eq!(exact_sound(&first,&other,2),None,"{role}");
        let mut main=first["audio_tracks"][0].clone();
        main["index"]=8.into();
        other["audio_tracks"].as_array_mut().unwrap().push(main);
        let mut pref=json!({"audio_track_index":0,"track_signature":{"language":"en","codec":"ac3"}});
        assert_ne!(saved_sound(&other,&pref),Some(2),"absent role {role}");
        pref["track_signature"][role]=true.into();
        assert_eq!(saved_sound(&other,&pref),Some(2),"requested {role}");
    }
}

#[test]
fn quality_follow_conversion_revalidates_saved_mix_on_the_same_file() {
    let mut f=file(8,"1080p");
    f["hdr"]=true.into();
    f["effective_audio_track_index"]=2.into();
    f["audio_tracks"]=json!([
        {"index":2,"language":"en","codec":"eac3","channels":6},
        {"index":9,"language":"en","codec":"truehd","channels":8}]);
    let t=review_watch(f.clone(),json!({"video":{"detected":true,"hdr":false}}),json!(9));
    let msg=t.over();
    assert_eq!(msg["offerConversion"],"8");
    assert_eq!(msg["sound"],9);
    assert!(msg["conversionMix"].is_array());
    let open=json!({"convert":true,"choices":{"fileId":"8","pinsVersion":true,"audioIndex":9},
        "conversionMix":msg["conversionMix"],"video":{"detected":true,"av1":true,"vp9":true}});
    let mut approved=review_watch(f.clone(),open.clone(),Value::Null);
    let b=approved.asked("/start")["body"].take();
    assert_eq!(b["audio_track_index"],9);
    assert_eq!(b["client_capabilities"]["codecs_video"],json!(["h264"]));
    assert_eq!(b["client_capabilities"]["codecs_audio"],json!(["aac"]));
    f["audio_tracks"][1]["is_audio_description"]=true.into();
    let stale=review_watch(f,open,Value::Null);
    assert!(stale.quiet("/start"));
    assert_eq!(stale.over()["is"],"over");
}

#[test]
fn quality_follow_converted_plan_must_confirm_the_only_carried_mix() {
    for picked in [json!(2),json!(9),Value::Null] {
        let mut f=file(8,"1080p");
        f["audio_tracks"]=json!([{"index":2,"codec":"ac3","language":"en","channels":2},
            {"index":9,"codec":"truehd","language":"en","channels":8}]);
        let mut t=review_watch(f,json!({"convert":true,"choices":{"fileId":"8","pinsVersion":true,"audioIndex":9}}),Value::Null);
        let start=t.asked("/start");
        assert_eq!(start["body"]["audio_track_index"],9);
        let mut response=plan("s2",8,"/playback/transcode/s2/master.m3u8?st=fixture");
        let p=&mut response["playback_plan"];
        p["delivery"]="server_transcode_hls".into();
        p["effective_recipe"]=json!({"video_codec":"h264","audio_codec":"aac","dynamic_range":"sdr","height":1080});
        p["selected_tracks"]["audio"]["index"]=picked.clone();
        t.answer(&start,200,response);
        if picked==9 {
            t.dress(1);
            t.extras(1,json!({}));
            assert_eq!(t.order().delivery,spool_handoff::Delivery::Hls);
        } else {
            assert_eq!(t.over()["is"],"over");
            assert_eq!(t.orders(),0);
            assert_eq!(t.asked("/playback/s2")["method"], "DELETE");
        }
    }
}

#[test]
fn quality_follow_file_with_no_playable_main_mix_does_not_displace_a_compatible_copy() {
    use crate::silo::automatic_version;
    let mut w=versions();
    let open=json!({"video":{"detected":true,"hdr":true,"hdr10":true,"dolbyVision":true}});
    let top=&mut w["versions"][2];
    top["audio_tracks"]=json!([
        {"language":"en","codec":"flac","channels":6,"bitrate":5500},
        {"language":"en","codec":"ac3","channels":2,"title":"commentary"},
        {"language":"fr","codec":"eac3","channels":6}]);
    top["effective_audio_track_index"]=0.into();
    assert_eq!(id(&automatic_version(&open,&w,&mut json!({})).unwrap()["file_id"]),"7");
    assert_eq!(id(&automatic_version(&open,&w,&mut json!({"pinsVersion":true,"fileId":"8"})).unwrap()["file_id"]),"8");
}

#[test]
fn quality_follow_unavailable_raster_is_excluded_before_bitrate() {
    use crate::silo::automatic_version;
    let w=versions();
    let mut open=json!({"video":{"detected":true,"hdr":true,"hdr10":true,"dolbyVision":true,
        "raster":{"hevc":[1920,1080]}}});
    assert_eq!(id(&automatic_version(&open,&w,&mut json!({})).unwrap()["file_id"]),"6");
    open["video"]["raster"]["hevc"]=json!([3840,2160]);
    assert_eq!(id(&automatic_version(&open,&w,&mut json!({})).unwrap()["file_id"]),"8");
}

#[test]
fn quality_follow_no_hevc_decoder_leaves_both_original_lists_and_dv_profiles_clear() {
    let mut movie = file(8, "1080p");
    movie["codec_video"] = "h264".into();
    let mut t = review_watch(movie, json!({"video":{"detected":true, "hevc":false,
        "hdr":true,"hdr10":true,"dolbyVision":true}}), Value::Null);
    let b = t.asked("/start")["body"].take();
    let playback = &b["client_playback_context"];
    assert_eq!(b["client_capabilities"]["codecs_video"], json!(["h264"]));
    assert_eq!(playback["deliveries"]["original_http"]["video_codecs"], json!(["h264"]));
    assert_eq!(playback["output"]["display"]["hdr_types"]["dolby_vision_profiles"], json!([]));
}

#[test]
fn quality_review_legacy_auto_survives_conversion_consent_on_both_buttons() {
    for start in [0, 55] {
        let mut f = file(8, "1080p");
        f["hdr"] = true.into();
        f["effective_audio_track_index"] = 1.into();
        let t = review_watch(f.clone(),json!({"start":start,"video":{"detected":true,"hdr":false}}),Value::Null);
        let offer = t.over();
        assert_eq!(offer["offerConversion"],"8");
        assert_eq!(offer["sound"],1);
        assert!(offer["conversionMix"].is_array());
        let again = json!({"start":start, "convert":true, "choices":{"fileId":"8","pinsVersion":true,
            "audioIndex":offer["sound"]}, "conversionMix":offer["conversionMix"]});
        let mut next = review_watch(f,again,Value::Null);
        let req = next.asked("/start");
        assert_eq!(req["body"]["audio_track_index"],1);
        let mut plan = plan("s2",8,"/playback/transcode/s2/master.m3u8?st=fixture");
        plan["playback_plan"]["delivery"]="server_transcode_hls".into();
        plan["playback_plan"]["effective_recipe"]=json!({"video_codec":"h264","audio_codec":"aac","dynamic_range":"sdr","height":1080});
        plan["playback_plan"]["selected_tracks"]["audio"]["index"]=0.into();
        next.answer(&req,200,plan);
        assert_eq!(next.over()["is"],"over");
        assert_eq!(next.orders(),0);
        assert_eq!(next.asked("/playback/s2")["method"],"DELETE");
    }
}

#[test]
fn quality_review_no_eligible_main_does_not_authorise_a_described_or_commentary_mix() {
    for role in ["is_audio_description","commentary"] {
        let mut f = file(8,"1080p");
        f["audio_tracks"] = json!([
            {"index":9,"codec":"flac","language":"en","channels":6,"sample_rate":48000},
            {"index":2,"codec":"ac3","language":"en","channels":2,(role):true}]);
        f["effective_audio_track_index"] = 9.into();
        let mut t = review_watch(f.clone(),json!({"video":{"detected":true}}),Value::Null);
        if !t.quiet("/start") {
            let req = t.asked("/start");
            let mut answer = plan("s2",8,"/movie");
            answer["playback_plan"]["selected_tracks"]["audio"]["index"]=2.into();
            t.answer(&req,200,answer);
        }
        assert!(t.pages.iter().any(|e| e["is"]=="over"));
        assert_eq!(t.orders(),0);
        let mut explicit = review_watch(f,json!({"choices":{"audioIndex":2,"fileId":"8","pinsVersion":true}}),Value::Null);
        assert_eq!(explicit.asked("/start")["body"]["audio_track_index"],2);
    }
}

#[test]
fn quality_review_compare_versions_using_addressable_main_tracks_only() {
    let open=json!({"video":{"detected":true,"hdr":true,"hdr10":true,"dolbyVision":true}});
    for other in [json!(9),json!(-1),json!(1.125)] {
        let mut w=versions();
        let f=&mut w["versions"][2];
        f["audio_tracks"]=json!([
            {"index":other,"language":"en","codec":"eac3","channels":6},
            {"index":9,"language":"en","codec":"ac3","channels":2,"title":"commentary"}]);
        f["effective_audio_track_index"]=9.into();
        let choice=crate::silo::automatic_version(&open,&w,&mut json!({})).unwrap();
        assert_eq!(id(&choice["file_id"]),"7");
    }
}

#[test]
fn quality_mixed_server_language_keeps_only_valid_siblings_for_the_receiver() {
    // No declared language or default. Respect the server's chosen German
    // main, but its only same-language sibling is an audio description.
    let mut f=file(8,"1080p");
    f["audio_tracks"]=json!([
        {"index":0,"language":"en","codec":"eac3","channels":2},
        {"index":1,"language":"de","codec":"truehd","channels":8},
        {"index":2,"language":"de","codec":"ac3","channels":2,"is_audio_description":true}]);
    for echo in [1,2] {
        let mut t=review_watch(f.clone(),json!({}),Value::Null);
        let req=t.asked("/start");
        let mut reply=plan("s2",8,"/movie");
        reply["playback_plan"]["selected_tracks"]["audio"]["index"]=echo.into();
        t.answer(&req,200,reply);
        if echo==2 {
            assert_eq!(t.over()["is"],"over");
            assert_eq!(t.asked("/playback/s2")["method"],"DELETE");
            continue
        }
        t.dress(1);
        t.extras(1,json!({}));
        assert_eq!(t.order().selected_audio.as_deref(),Some("a1"));
        assert_eq!(t.order().auto_audio,["a1"]);
    }
}

#[test]
fn quality_mixed_conversion_never_invents_a_local_decoder_or_authorises_a_role() {
    let mut f=file(8,"1080p");
    f["audio_tracks"]=json!([
        {"index":9,"codec":"flac","language":"en","channels":6,"sample_rate":48000},
        {"index":2,"codec":"ac3","language":"en","channels":2,"is_audio_description":true}]);
    f["effective_audio_track_index"]=9.into();
    let t=review_watch(f.clone(),json!({}),Value::Null);
    assert!(t.quiet("/start"));
    assert_eq!(t.over()["offerConversion"],"8");
    assert_eq!(t.over()["sound"],9);
    assert!(t.over()["conversionMix"].is_array());
    f["audio_tracks"][0]["is_commentary"]=true.into();
    let t=review_watch(f,json!({}),Value::Null);
    assert!(t.quiet("/start"));
    assert!(t.over()["offerConversion"].is_null());
}

#[test]
fn quality_auto_preserves_an_unmeasured_main_default_without_guessing_a_codec_rate() {
    use super::super::pick::auto_sounds;
    for absent in [Value::Null, json!(0), json!(-1), json!("unknown")] {
        for (primary, alternate) in [("truehd", "ac3"), ("ac3", "truehd")] {
            let mut w = versions();
            let m = &mut w["versions"][2];
            m["effective_audio_track_index"] = 1.into();
            m["audio_tracks"] = json!([
                {"language":"en","codec":primary,"channels":6,"bitrate":absent,"default":true},
                {"language":"en","codec":alternate,"channels":6,"bitrate":640}
            ]);
            assert_eq!(auto_sounds(m), [0,1]);
            for start in [false, true] {
                play_auto(w.clone(), json!({"fileId":"8","pinsVersion":true}), start, None, 8, 0, 0, false);
            }
        }
    }
}

#[test]
fn quality_auto_unknown_sibling_does_not_displace_measured_main_tracks() {
    use super::super::pick::auto_sounds;
    let mut m = versions()["versions"][2].take();
    m["audio_tracks"][2]["bitrate"] = Value::Null;
    assert_eq!(auto_sounds(&m), [0,1,3,2]);
    m["audio_tracks"][0]["default"] = false.into();
    assert_eq!(auto_sounds(&m), [2,0,1,3]);
    m["audio_tracks"][2]["title"] = "English commentary".into();
    assert_eq!(auto_sounds(&m), [0,1,3]);
    m["audio_tracks"][0]["bitrate"] = Value::Null;
    m["audio_tracks"][0]["language"] = "de".into();
    m["audio_tracks"][0]["default"] = true.into();
    assert_eq!(auto_sounds(&m), [1,3]);
}
