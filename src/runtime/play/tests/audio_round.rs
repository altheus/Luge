use super::*;

#[cfg(feature = "player")]
#[test]
fn rc2_enabler_play_opens_immediately_and_resolves_one_mix_without_driver_prompts() {
    for case in ["ac3","truehd","refuse","back"] {
        let (mut f, play, host, who) = setup();
        let owner = json!({"id":"one","isChild":false,"isPrimary":true,"hasPin":true});
        play.ui.lossless().observe(&play.ui,&who,&[owner]);
        assert!(play.ui.lossless().primary(&play.ui,&who));
        let mut detail = watch();
        let file = &mut detail["versions"][0];
        file["effective_audio_track_index"] = if case=="truehd" { 8 } else { 4 }.into();
        file["audio_tracks"] = json!([
            {"index":8,"language":"en","codec":"ac3","channels":6},
            {"index":4,"language":"en","codec":"truehd","channels":8}]);
        play.start_ready(who,movie(),json!(0),json!({}),detail);
        let requests = queued(&mut f);
        assert!(!play.ui.panel_is("Checking audio"));
        assert_eq!(host.all("open").len(), 1);
        let ids:Vec<_> = requests.iter().filter_map(|(id, work)| match work {
            Work::Fetch { method,url,.. } if *method=="GET" && url.ends_with("/audio-prefs/m") => Some(*id),
            _ => None,
        }).collect();
        assert_eq!(ids.len(),1);
        if case=="back" { play.event(&json!({"is":"over","n":1,"how":"stopped"})); }
        let profile = if case=="refuse" { "other" } else { "one" };
        let (index, codec) = if case=="ac3" { (0,"ac3") } else { (1,"truehd") };
        f.answer(ids[0],200,json!({"series_id":"m","profile_id":profile,"audio_track_index":index,
            "track_signature":{"language":"en","codec":codec}}));
        assert!(!queued(&mut f).iter().any(|(_, work)| matches!(work,
            Work::Fetch { url,.. } if url.ends_with("/audio-prefs/m"))));
        assert!(play.ui.saved().store.borrow().get("luge-lossless-consent-v1").is_none());
        if case=="back" { assert!(host.all("watch").is_empty()); continue }
        let sent = host.last("watch");
        if case=="refuse" { assert_ne!(sent["audioUnavailable"],true); assert!(sent["savedAudio"].is_null()); }
        else { assert_eq!(sent["savedAudio"],if case=="ac3" {8} else {4}); }
    }
}

#[test]
fn saved_audio_is_resolved_on_the_compatible_copy_and_uses_its_stream_id() {
    let (mut f, play, _, who) = setup();
    let mut detail = watch();
    detail["content_id"] = "e".into();
    detail["series_id"] = "s".into();
    detail["versions"][0]["video_tracks"] = json!([{"dv_profile":5}]);
    detail["versions"].as_array_mut().unwrap().push(json!({"file_id":7,"resolution":"1080p","codec_video":"h264",
        "audio_tracks":[{"index":8,"codec":"ac3","language":"und"},{"index":4,"codec":"AC3"}]}));
    let result = Rc::new(RefCell::new(None));
    let sink = result.clone();
    let ui = play.ui.clone();
    play.ui.spawn(async move {
        let open = json!({"video":{"detected":true, "hdr":false, "hdr10":false, "dolbyVision":false}});
        let choice = playback::audio::replay(&ui, &who, &episode(), &detail, &json!({}), &open).await.unwrap();
        sink.replace(Some(choice));
    });
    let work = queued(&mut f);
    let id = work.iter().find_map(|(id, w)| match w {
        Work::Fetch { method, url, .. } if *method == "GET" && url.ends_with("/audio-prefs/s") => Some(*id),
        _ => None,
    }).expect("resolve the saved mix on the SDR fallback");
    f.answer(id, 200, json!({"series_id":"s","profile_id":"one","audio_track_index":1,
        "track_signature":{"codec":"ac3"}}));
    assert_eq!(*result.borrow(), Some(playback::audio::Replay::Saved(json!(7), 4)));
}

#[test]
fn series_tail_survives_back_before_poll_and_a_failed_middle_reply() {
    let (mut f, play, _, who) = setup();
    let mut detail = watch();
    detail["content_id"] = "e".into();
    detail["series_id"] = "s".into();
    play.start_ready(who.clone(), episode(), json!(0), json!({}), detail.clone());
    queued(&mut f);
    for (row, id) in [(0,4), (1,6), (0,4)] {
        play.event(&json!({"is":"sound","n":1,"index":id,"ordinal":row,
            "track":detail["versions"][0]["audio_tracks"][row as usize]}));
    }
    assert!(play.ui.watches().audio_refusal(&who, &episode()).is_some());
    play.drop_play(false);
    f.tasks.drain();
    for (row, codec, ok) in [(0,"truehd",true), (1,"dts",false), (0,"truehd",true)] {
        let (id, command) = f.operation("seriesAudio");
        assert_eq!(command["id"], "s");
        assert_eq!(command["index"], row);
        assert_eq!(command["track"]["codec"], codec);
        assert!(f.io.take().is_none());
        f.reply(id, if ok { json!({"ok":null}) } else { json!({"error":{"status":503}}) });
    }
    assert!(play.ui.watches().audio_refusal(&who, &episode()).is_none());
}

#[test]
fn reopen_reads_the_series_ordinal_and_refuses_a_mismatched_profile() {
    for profile in ["one", "other"] {
        let (mut f, play, host, who) = setup();
        let mut detail = watch();
        detail["content_id"] = "e".into();
        detail["series_id"] = "s".into();
        detail["versions"][0]["audio_tracks"] = json!([
            {"index":8,"codec":"ac3","language":"und"},{"index":4,"codec":"AC3"}
        ]);
        play.start_ready(who, episode(), json!(0), json!({}), detail);
        let work = queued(&mut f);
        let id = work.iter().find_map(|(id, w)| match w {
            Work::Fetch { method, url, .. } if *method == "GET" && url.ends_with("/audio-prefs/s") => Some(*id),
            _ => None,
        }).expect("resolve the series choice before dispatch");
        assert!(host.all("watch").is_empty());
        f.answer(id, 200, json!({"series_id":"s","profile_id":profile,"audio_track_index":1,
            "track_signature":{"codec":"ac3"}}));
        let sent = host.last("watch");
        if profile == "one" { assert_eq!(sent["savedAudio"], 4); }
        else { assert_ne!(sent["audioUnavailable"],true); assert!(sent["savedAudio"].is_null()); }
    }
}

fn saved_mix_reply(tracks: Value, status: u16, pref: Value) -> Value {
    let (mut f, play, host, who) = setup();
    let mut detail = watch();
    detail["versions"][0]["audio_tracks"] = tracks;
    play.start_ready(who, movie(), json!(0), json!({}), detail);
    let work = queued(&mut f);
    let id = work.iter().find_map(|(id, w)| match w {
        Work::Fetch { method, url, .. } if *method == "GET" && url.ends_with("/audio-prefs/m") => Some(*id),
        _ => None,
    }).expect("one preference read");
    f.answer(id, status, pref);
    assert!(!queued(&mut f).iter().any(|(_,w)| matches!(w, Work::Fetch { url,.. } if url.contains("/audio-prefs/"))));
    host.last("watch")
}

#[test]
fn saved_mix_other_copies_fall_back_to_the_main_language() {
    // Redacted inventories. Catalogue ordinals are implicit.
    let tracks = json!([
        {"title":"Dolby Atmos 7.1 Mix","embedded_title":"Dolby Atmos 7.1 Mix","language":"en","codec":"truehd",
            "profile":"Dolby TrueHD + Dolby Atmos","layout":"7.1","channels":8,"bitrate":3753,"sample_rate":48000,"default":true},
        {"title":"Compatibility Track","language":"en","codec":"ac3","layout":"5.1(side)","channels":6,"bitrate":640},
        {"title":"Commentary by director and crew","language":"en","codec":"ac3","layout":"stereo","channels":2,"bitrate":192}
    ]);
    for (row,signature) in [
        (0,json!({"language":"en","title":"TrueHD Atmos 7.1","codec":"truehd","layout":"7.1","channels":8})),
        (1,json!({"language":"en","title":"E-AC-3 Atmos 5.1","codec":"eac3","channels":6})),
        (0,json!({"language":"en","title":"ATSC A/52B (AC-3, E-AC-3)","codec":"eac3","channels":6})),
        (0,json!({"language":"en","title":"DCA (DTS Coherent Acoustics)","codec":"dts","channels":6})),
        (2,json!({"language":"en","title":"Commentary by Director and team","codec":"ac3","channels":2})),
    ] {
        let sent = saved_mix_reply(tracks.clone(),200,json!({"profile_id":"one","series_id":"m",
            "audio_track_index":row,"track_signature":signature}));
        assert_ne!(sent["audioUnavailable"],true);
        assert_eq!(sent["fallbackAudio"],0);
        assert!(sent["audioFallback"].as_str().unwrap().contains("English TrueHD 7.1"));
        assert!(sent["savedAudio"].is_null());
    }
    for row in [1,2] {
        let sent = saved_mix_reply(tracks.clone(),200,json!({"profile_id":"one","series_id":"m",
            "audio_track_index":row,"track_signature":tracks[row]}));
        assert_eq!(sent["savedAudio"],row);
        assert!(sent["audioFallback"].is_null());
    }
}

#[test]
fn saved_mix_bad_reply_or_absent_language_keeps_auto() {
    let tracks = json!([{"language":"en","codec":"truehd","channels":6,"default":true},
        {"language":"en","codec":"ac3","channels":6},{"language":"en","codec":"flac","channels":2}]);
    for (status, pref) in [
        (404, json!({})), (500, json!({})), (200, json!([])),
        (200,json!({"profile_id":"one","series_id":"m","audio_track_index":0,"track_signature":{"language":"de","codec":"dts"}})),
        (200,json!({"profile_id":"one","series_id":"m","audio_track_index":0,"track_signature":{"language":"en","codec":42}})),
        (200,json!({"profile_id":"other","series_id":"m","audio_track_index":1,"track_signature":{"language":"en","codec":"ac3"}})),
    ] {
        let sent = saved_mix_reply(tracks.clone(),status,pref);
        assert_ne!(sent["audioUnavailable"],true);
        assert!(sent["savedAudio"].is_null() && sent["fallbackAudio"].is_null());
        assert_eq!(sent["audioFallback"].is_string(),status != 404);
    }
}

#[test]
fn saved_mix_language_beats_default_but_excludes_roles_and_duplicate_ids() {
    let tracks = json!([{"index":0,"language":"en","codec":"truehd","default":true},
        {"index":1,"language":"fr","codec":"aac","audio_description":true,"bitrate":8000},
        {"index":2,"language":"fr","codec":"ac3","bitrate":640},
        {"index":3,"language":"fr","codec":"eac3","bitrate":768},
        {"index":4,"language":"fr","codec":"truehd","bitrate":4000},
        {"index":4,"language":"fr","codec":"truehd","bitrate":4000}]);
    let sent = saved_mix_reply(tracks,200,json!({"profile_id":"one","series_id":"m",
        "audio_track_index":0,"track_signature":{"language":"fr","codec":"dts"}}));
    assert_eq!(sent["fallbackAudio"],3);
}
