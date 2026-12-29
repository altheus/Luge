//! Exercise the page, session and player boundaries with a deterministic clock.
use super::*;
use spool_handoff::{Delivery, Layer};

fn accepted(session: &str, file: u64, index: i64) -> Value {
    let mut reply = plan(session, file, "/original");
    reply["playback_plan"]["selected_tracks"]["audio"]["index"] = index.into();
    reply
}

fn assert_pick(start: &Value, file: u64, index: i64) {
    let body = &start["body"];
    assert_eq!(body["file_id"], file.to_string());
    assert_eq!(body["audio_track_id"], format!("file:{file}:audio:{index}"));
    assert_eq!(body["audio_track_index"], index);
    assert_eq!(body["quality_preference"], "original");
}

#[test]
fn explicit_duplicate_or_untagged_mix_is_file_local_even_after_reordering() {
    for tagged in [true, false] {
        let mut a = file(7, "1080p");
        let mut b = file(8, "2160p");
        let track = |i: i64| {
            let mut row = json!({"index":i,"codec":"ac3","channels":6});
            if tagged { row["language"] = "en".into(); }
            row
        };
        a["audio_tracks"] = json!([track(9),track(3)]);
        b["audio_tracks"] = json!([track(3),track(9)]);
        for (wanted, index) in [(7, 3), (8, 9)] {
            for versions in [json!([a,b]), json!([b,a])] {
                let mut t = Trial::new();
                t.open(1, json!({"choices":{"fileId":wanted,"pinsVersion":true,"audioIndex":index}}));
                t.server();
                t.tell(json!({"do":"watch","n":1,"watch":{"versions":versions}}));
                let start = t.asked("/start");
                assert_pick(&start, wanted, index);
                t.answer(&start, 200, accepted("s1", wanted, index));
                t.dress(1);
                t.extras(1, json!({}));
                assert_eq!(t.order().selected_audio, Some(format!("a{index}")));
                assert_eq!(t.order().audio[1].ordinal, 1);
                assert_eq!(t.order().audio[1].id, format!("a{index}"));
                assert_eq!(t.tell(json!({"do":"snapshot"}))["selectedAudioTrackId"], index);
            }
        }
    }
}

fn switch_to_seven(t: &mut Trial) -> Value {
    t.tell(json!({"do":"command","name":"set_quality","value":"file-7"}))
}

#[test]
fn commentary_only_copy_refuses_before_retiring_the_main_mix() {
    let mut t = Trial::new();
    let mut other = file(7, "1080p");
    other["audio_tracks"] = json!([{"language":"en","codec":"ac3","title":"Director commentary"}]);
    t.open(1, json!({"choices":{"fileId":8,"audioIndex":0}}));
    t.server();
    t.tell(json!({"do":"watch","n":1,"watch":{"versions":[other,file(8,"2160p")]}}));
    let start = t.asked("/start");
    t.answer(&start, 200, accepted("s1", 8, 0));
    t.dress(1);
    t.extras(1, json!({}));
    t.picture();
    let reason = switch_to_seven(&mut t);
    assert!(!text(&reason).trim().is_empty(), "phone needs an explicit refusal");
    assert!(t.quiet("/playback/s1") && t.quiet("/start"));
    let seen = t.tell(json!({"do":"snapshot"}));
    assert_eq!(seen["activeQualityId"], "file-8");
    assert_eq!(seen["isPlaying"], true);
    assert_eq!(t.orders(), 1);
}

fn phone(session: &str, index: i64) -> Value {
    json!({"do":"command","n":1,"sessionId":session,"name":"select_audio_track","trackId":index})
}

#[test]
fn same_run_phone_command_checked_before_switch_cannot_change_new_session() {
    let mut t = Trial::playing("/f");
    t.picture();
    let old = t.tell(json!({"do":"snapshot"}));
    let delayed = phone(text(&old["sessionId"]), 1);
    assert_eq!(switch_to_seven(&mut t), Value::Null);
    let stop = t.asked("/playback/s1");
    t.answer(&stop, 200, json!({}));
    let start = t.asked("/start");
    assert!(t.tell(delayed.clone()).is_string());
    t.answer(&start, 200, accepted("s2", 7, 0));
    t.dress(1);
    t.picture();
    assert_eq!(t.tell(json!({"do":"snapshot"}))["sessionId"], "s2");
    let before = t.player.len();
    let refusal = t.tell(delayed);
    assert_eq!(t.player.len(), before, "stale command reached the player");
    assert!(!text(&refusal).trim().is_empty());
    assert_eq!(t.tell(json!({"do":"snapshot"}))["selectedAudioTrackId"], 0);
    assert_eq!(t.tell(phone("s2", 1)), Value::Null);
    assert!(matches!(t.player.last(), Some(Command::Tracks { audio:Some(a), .. }) if a == "a1"));
}

#[test]
fn rapid_return_to_a_survives_delayed_b_report_before_reconnection() {
    let mut t = Trial::playing("/f");
    t.picture();
    let order = t.order().id.clone();
    for index in [1, 0] {
        assert_eq!(t.tell(phone("s1", index)), Value::Null);
        assert!(matches!(t.player.last(), Some(Command::Tracks { order_id, audio:Some(a), .. })
            if order_id == &order && a == &format!("a{index}")));
    }
    // B was already in flight. The link fails before A can be confirmed.
    t.event(Event::Tracks { order_id:order, audio:Some("a1".into()), subtitle:None, secondary_subtitle:None });
    t.fails(Failure::Network);
    let retry = t.asked("/replan");
    t.answer(&retry, 404, json!({}));
    let stop = t.asked("/playback/s1");
    t.answer(&stop, 404, json!({}));
    let start = t.asked("/start");
    assert_pick(&start, 8, 0);
    t.answer(&start, 200, accepted("s2", 8, 0));
    t.dress(1);
    assert_eq!(t.order().selected_audio.as_deref(), Some("a0"));
    assert_eq!(t.tell(json!({"do":"snapshot"}))["selectedAudioTrackId"], 0);
    assert!(t.pages.iter().all(|p| p["is"] != "sound"), "no new mix was confirmed before the reconnect");
}

#[test]
fn version_switch_follows_main_mix_past_same_language_commentary() {
    let mut t = Trial::new();
    let mut other = file(7, "1080p");
    other["audio_tracks"] = json!([
        {"index":0,"language":"en","codec":"ac3","title":"Commentary"},
        {"index":4,"language":"en","codec":"ac3","title":"Main"}
    ]);
    t.open(1, json!({"choices":{"fileId":8,"audioIndex":0}}));
    t.server();
    t.tell(json!({"do":"watch","n":1,"watch":{"versions":[file(8,"2160p"),other]}}));
    let start = t.asked("/start");
    t.answer(&start, 200, accepted("s1", 8, 0));
    t.dress(1);
    t.extras(1, json!({}));
    t.picture();
    assert_eq!(switch_to_seven(&mut t), Value::Null);
    let stop = t.asked("/playback/s1");
    t.answer(&stop, 200, json!({}));
    let second = t.asked("/start");
    assert_pick(&second, 7, 4);
    t.answer(&second, 200, accepted("s2", 7, 4));
    t.dress(1);
    assert_eq!(t.order().selected_audio.as_deref(), Some("a4"));
    assert_eq!(t.order().audio[1].id, "a4");
}

fn captioned(session: &str, file: u64, audio: i64, caption: i64) -> Value {
    let mut reply = accepted(session, file, audio);
    reply["playback_plan"]["subtitle"] = json!({"inventory":[
        {"combined_index":caption,"source":"downloaded","stored_subtitle_id":14,
         "codec":"srt","language":"fr","url":"/fr.vtt"},
        {"combined_index":0,"source":"embedded","codec":"pgs","language":"en"}
    ]});
    reply
}

fn original(order: &Order, audio: i64, caption: i64, start: u64) {
    assert_eq!(order.start_ms, start);
    assert_eq!(order.delivery, Delivery::File);
    assert!(order.settings.as_ref().unwrap().dolby_vision);
    let dv = order.video.dolby_vision.as_ref().unwrap();
    assert_eq!((dv.profile, dv.bl_compat_id, dv.enhancement_layer, dv.layer), (7, 6, true, Some(Layer::Fel)));
    let track = &order.audio[audio as usize];
    assert_eq!(order.selected_audio, Some(format!("a{audio}")));
    assert_eq!(track.id, format!("a{audio}"));
    assert_eq!((track.codec.as_str(), track.profile.as_str(), track.atmos), if audio == 0 {
        ("truehd", "Dolby TrueHD + Dolby Atmos", true)
    } else {
        ("dts", "DTS-HD MA", false)
    });
    assert_eq!(order.selected_subtitle, Some(format!("s{caption}")));
}

fn outage(episode: bool, audio: i64) {
    let (item, file) = if episode { ("episode:23", 23_u64) } else { ("movie:41", 41_u64) };
    let version = json!({
        "file_id":file.to_string(),"resolution":"2160p","container":"mkv","codec_video":"hevc","hdr":true,
        "video_tracks":[{"width":3840,"height":2160,"dv_profile":7,"dv_level":6,
            "dv_bl_compat_id":6,"dv_el_present":true,"dv_enhancement_layer":"fel"}],
        "audio_tracks":[{"index":0,"codec":"truehd","profile":"Dolby TrueHD + Dolby Atmos","channels":8},
                        {"index":1,"codec":"dts","profile":"DTS-HD MA","channels":6}]
    });
    let extras = if episode { json!({"plays_on":true,"next":{"main":"Next","item":"episode:24"}}) } else { json!({}) };
    let mut t = Trial::new();
    let open = |t: &mut Trial, n: u64, position: f64, sub: i64| {
        t.open(n, json!({"item":item,"choices":{"fileId":file,"audioIndex":audio,"subtitleIndex":sub}}));
        if !t.quiet("/capabilities") { t.server(); }
        t.tell(json!({"do":"watch","n":n,"watch":{"versions":[version],
            "type":if episode {"episode"} else {"movie"},"user_data":{"position_seconds":position}}}));
        let start = t.asked("/start");
        assert_pick(&start, file, audio);
        assert_eq!(start["body"]["start_position"], position - 7.0);
        t.answer(&start, 200, captioned(if n == 1 { "s1" } else { "s3" }, file, audio, sub));
        t.dress(n);
        t.extras(n, extras.clone());
        let seen = t.tell(json!({"do":"snapshot"}));
        assert_eq!(seen["contentId"], item);
        assert_eq!(seen["hasNextEpisode"], episode);
    };
    open(&mut t, 1, 50.0, 1);
    original(t.order(), audio, 1, 43_000);
    t.picture();
    let old = t.order().id.clone();
    assert_eq!(t.tell(json!({"do":"command","name":"seek","seconds":61.25})), Value::Null);
    assert!(matches!(t.player.last(), Some(Command::Seek { to_ms:61_250 })));
    t.progress(61_250, State::Paused);
    t.progress(61_250, State::Buffering);
    t.wait(350);
    assert!(t.quiet("/replan") && t.quiet("/start"));
    t.fails(Failure::Network);
    let retry = t.asked("/replan");
    t.answer(&retry, 404, json!({}));
    let stop = t.asked("/playback/s1");
    assert!(t.quiet("/start"));
    t.answer(&stop, 404, json!({}));
    let fresh = t.asked("/start");
    assert_pick(&fresh, file, audio);
    assert_eq!(fresh["body"]["start_position"], 61.25);
    assert_eq!(fresh["body"]["allow_alternate_versions"], false);
    t.answer(&fresh, 503, Value::Null);
    t.wait(1_000);
    let repeated = t.asked("/start");
    assert_eq!(repeated["body"], fresh["body"]);
    assert_eq!(t.orders(), 1);
    t.answer(&repeated, 200, captioned("s2", file, audio, 4));
    t.dress(1);
    original(t.order(), audio, 4, 61_250);
    assert_eq!(t.player.last(), Some(&Command::Pause));
    let current = t.order().id.clone();
    assert_ne!(old, current);
    t.event(Event::Started { order_id:current, at_ms:61_250, took:Default::default() });
    t.event(Event::Tracks { order_id:old, audio:Some(format!("a{}", 1-audio)),
        subtitle:None, secondary_subtitle:None });
    let seen = t.tell(json!({"do":"snapshot"}));
    assert_eq!(seen["selectedAudioTrackId"], audio);
    assert_eq!(seen["selectedSubtitleTrackId"], 4);
    assert_eq!(seen["hasNextEpisode"], episode);
    t.progress(68_500, State::Playing);
    t.tell(json!({"do":"stop","n":1}));
    let stop = t.asked("/playback/s2");
    assert_eq!(stop["body"]["position"], 68.5);
    t.answer(&stop, 200, json!({"outcome":"stopped","stop_id":stop["body"]["stop_id"]}));
    t.wait(10_000);
    assert_eq!(t.orders(), 2);
    assert!(t.quiet("/start") && t.quiet("/replan") && t.quiet("/playback/s2"));
    // The pretend title page supplies the explicit choices again on reopen.
    open(&mut t, 2, stop["body"]["position"].as_f64().unwrap(), 4);
    original(t.order(), audio, 4, 61_500);
    assert_eq!(t.orders(), 3);
    t.tell(json!({"do":"stop","n":2}));
    let last = t.asked("/playback/s3");
    t.answer(&last, 200, json!({"outcome":"stopped","stop_id":last["body"]["stop_id"]}));
    t.wait(15_000);
    assert!(t.quiet("/start") && t.quiet("/replan") && t.quiet("/playback/s3"));
    assert_eq!(t.orders(), 3);
    assert!(t.kept.is_none());
}

#[test]
fn film_outage_and_resume() {
    for audio in [0, 1] { outage(false, audio); }
}

#[test]
fn episode_outage_and_resume() {
    for audio in [0, 1] { outage(true, audio); }
}
