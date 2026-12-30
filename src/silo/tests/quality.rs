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
fn quality_auto_orders_sdr_and_hdr_by_rate_within_a_playable_resolution() {
    use crate::silo::automatic_version;
    let mut w=versions();
    let mut open=json!({"video":{"detected":true,"hdr":true,"hdr10":true,"dolbyVision":true}});
    let chosen=|o:&Value,w:&Value|id(&automatic_version(o,w,&mut json!({})).unwrap()["file_id"]);
    w["versions"][2]["hdr"]=false.into();
    w["versions"][2]["video_tracks"]=json!([{"width":3840,"height":2160}]);
    for ordered in [true,false] {
        if !ordered { w["playback_variants"]=Value::Null; }
        w["versions"][0]["bitrate"]=75419.into();
        assert_eq!(chosen(&open,&w),"8");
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
