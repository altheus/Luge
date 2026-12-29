use super::*;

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
        sink.replace(choice);
    });
    let work = queued(&mut f);
    let id = work.iter().find_map(|(id, w)| match w {
        Work::Fetch { method, url, .. } if *method == "GET" && url.ends_with("/audio-prefs/s") => Some(*id),
        _ => None,
    }).expect("resolve the saved mix on the SDR fallback");
    f.answer(id, 200, json!({"series_id":"s","profile_id":"one","audio_track_index":1,
        "track_signature":{"codec":"ac3"}}));
    assert_eq!(*result.borrow(), Some((json!(7), 4)));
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
        else { assert_eq!(sent["audioUnavailable"], true); }
    }
}
