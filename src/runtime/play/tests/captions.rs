use super::*;

// Exercise the same delayed settings path as the first player order.
fn selected(watch: Value, inventory: Value) -> Value {
    let (mut f, play, host, who) = setup();
    play.start_ready(who, movie(), json!(0), json!({}), watch);
    queued(&mut f);
    play.event(&json!({"is":"dress","n":1,"file":"8","sound":4,"inventory":inventory}));
    let timer = queued(&mut f).into_iter().find_map(|(id, work)| match work {
        Work::Timer(wait) if wait.as_millis() == 1000 => Some(id),
        _ => None,
    }).unwrap();
    f.io.deliver(timer, Reply::Elapsed);
    f.tasks.drain();
    host.last("dress")["dress"]["subtitle"].clone()
}

#[test]
fn automatic_captions_can_start_on_a_download_missing_from_watch() {
    let mut info = watch();
    info["effective_subtitle_mode"] = "always".into();
    info["effective_subtitle_language"] = "fr".into();
    let inventory = json!([{"combined_index":0,"language":"fr","codec":"srt","source":"downloaded",
        "label":"French","url":"/s/0.srt?original=1"}]);
    assert_eq!(selected(info, inventory), 0);
}

#[test]
fn automatic_captions_follow_the_language_when_an_external_file_changes_indices() {
    let mut info = watch();
    info["effective_subtitle_mode"] = "always".into();
    info["effective_subtitle_language"] = "en".into();
    info["versions"][0]["subtitle_tracks"] = json!([{"codec":"pgs","language":"en"}]);
    let inventory = json!([
        {"combined_index":0,"source":"external","codec":"srt","language":"de","url":"/s/0.vtt"},
        {"combined_index":1,"source":"embedded","codec":"pgs","language":"eng"}
    ]);
    assert_eq!(selected(info, inventory), 1);
}

#[test]
fn automatic_captions_skip_an_unavailable_first_track_without_renumbering_pgs() {
    let mut info = watch();
    info["effective_subtitle_mode"] = "always".into();
    info["effective_subtitle_language"] = "fr".into();
    info["versions"][0]["subtitle_tracks"] = json!([
        {"codec":"ass","language":"fr"}, {"codec":"pgs","language":"fr"}
    ]);
    let inventory = json!([
        {"combined_index":0,"source":"embedded","codec":"ass","language":"fr","unplayable":true},
        {"combined_index":1,"source":"embedded","codec":"hdmv_pgs_subtitle","language":"fr"}
    ]);
    assert_eq!(selected(info, inventory), 1);
}

#[test]
fn profile_off_allows_only_enabled_forced_dialogue_for_the_actual_sound() {
    let tracks = json!([
        {"combined_index":0,"source":"external","codec":"ass","language":"de","forced":true},
        {"combined_index":5,"source":"embedded","codec":"pgs","language":"eng","forced":true},
        {"combined_index":7,"source":"embedded","codec":"ass","language":"en"}
    ]);
    let mut info = watch();
    info["effective_subtitle_mode"] = "off".into();
    info["versions"][0]["effective_audio_language"] = "de".into();
    info["effective_show_forced_subtitles"] = true.into();
    assert_eq!(selected(info.clone(), tracks.clone()), 5);
    info["effective_show_forced_subtitles"] = false.into();
    assert_eq!(selected(info, tracks), -1);
}

#[test]
fn a_saved_download_uses_label_language_and_accessibility_not_its_old_number() {
    let mut info = watch();
    info["effective_subtitle_mode"] = "always".into();
    info["effective_subtitle_language"] = "en".into();
    info["effective_subtitle_track_signature"] = json!({
        "source":"downloaded","codec":"srt","language":"fr","label":"Paris","hearing_impaired":true
    });
    let tracks = json!([
        {"combined_index":1,"source":"embedded","codec":"pgs","language":"en"},
        {"combined_index":6,"source":"downloaded","codec":"srt","language":"fr","label":"Paris","hearing_impaired":false},
        {"combined_index":9,"source":"downloaded","codec":"srt","language":"fr","label":"Paris","hearing_impaired":true}
    ]);
    assert_eq!(selected(info, tracks), 9);
}

#[test]
fn film_start_overlaps_one_preference_read_and_preserves_resume() {
    for case in ["success", "failure", "refused", "back", "pending"] {
        let (mut f, play, host, who) = setup();
        let mut info = watch();
        info["versions"][0]["video_tracks"] = json!([{"codec":"hevc"}]);
        let choices = json!({"fileId":"8","pinsVersion":true,"audioIndex":4});
        play.start_ready(who, movie(), json!(90), choices.clone(), info.clone());
        queued(&mut f);
        assert_eq!(host.last("open")["start"], 90);
        assert_eq!(host.last("open")["choices"], choices);
        assert_eq!(host.last("watch")["watch"], info);
        play.event(&json!({"is":"ask","id":9,"n":1,"method":"POST","path":"/playback/start","body":"{}"}));
        let work = queued(&mut f);
        let one = |part: &str| {
            let ids = work.iter().filter_map(|(id, w)| match w {
                Work::Fetch { url, .. } if url.contains(part) => Some(*id),
                _ => None,
            }).collect::<Vec<_>>();
            assert_eq!(ids.len(), 1, "{part} while start is outstanding");
            ids[0]
        };
        let start = one("/playback/start");
        let prefs = one("playback.subtitle_language");
        assert_eq!(work.len(), 2);
        if case == "back" {
            play.drop_play(false);
            play.event(&json!({"is":"dress","n":1,"file":"8","sound":4,"inventory":[]}));
        }
        if case != "pending" {
            f.answer(prefs, if case == "failure" { 503 } else { 200 },
                json!({"items":[{"key":"playback.subtitle_language","value":"de"}]}));
        }
        f.answer(start, if case == "refused" { 403 } else { 200 }, json!({}));
        assert_eq!(host.all("answer").len(), 1);
        assert!(queued(&mut f).is_empty());
        if case == "refused" { assert_eq!(host.last("answer")["status"], 403); }
        if matches!(case, "refused" | "back") {
            assert!(host.all("dress").is_empty());
            continue
        }
        play.event(&json!({"is":"dress","n":1,"file":"8","sound":4,"inventory":[]}));
        if case == "pending" {
            let work = queued(&mut f);
            assert!(matches!(work.as_slice(), [(_, Work::Timer(t))] if t.as_millis() == 1000));
            assert!(host.all("dress").is_empty());
            f.answer(prefs, 200, json!({"items":[]}));
        }
        assert!(queued(&mut f).is_empty());
        assert_eq!(host.all("dress").len(), 1);
        if case == "success" { assert_eq!(host.last("dress")["dress"]["language"], "de"); }
    }
}
