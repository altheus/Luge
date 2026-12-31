use super::*;
use super::super::play::p7::TEST_FAILED;

fn launch(room: bool, paused: bool, layer: bool) -> Trial {
    launch_with_copy(room, paused, layer, false, false)
}

pub(super) fn launch_with_copy(room: bool, paused: bool, layer: bool, sibling: bool, guest: bool) -> Trial {
    let mut film = file(8, "2160p");
    film["container"] = "mkv".into();
    film["library_id"] = 1.into();
    film["hdr"] = true.into();
    film["duration"] = 120.into();
    film["audio_tracks"] = json!([{"index":0,"codec":"ac3","channels":2},
        {"index":1,"codec":"truehd","channels":8,"sample_rate":48000}]);
    if layer {
        film["video_tracks"] = json!([{"dv_profile":7,"dv_bl_compat_id":6,"dv_el_present":true}]);
    }
    let mut versions = if room { vec![film] } else {
        film["presentation_kind"] = "multipart_movie".into();
        film["presentation_group_key"] = "cut".into();
        film["presentation_part_total"] = 2.into();
        film["presentation_part_index"] = 2.into();
        let mut first = film.clone();
        first["presentation_part_index"] = 1.into();
        first["file_id"] = "7".into();
        vec![first, film]
    };
    if sibling {
        let mut other = versions.last().unwrap().clone();
        other["file_id"] = "9".into();
        other["video_tracks"] = json!([{"dv_profile":8,"dv_bl_compat_id":1}]);
        versions.push(other);
    }
    let [open, watch, transport] = crate::runtime::recovery_launch(room, paused, guest,
        json!({"content_id":"m","versions":versions}));
    let mut t = Trial::new();
    let answer = |t: &mut Trial, request: Value, body: Value| {
        t.tell(json!({"do":"answer","id":request["id"],"status":200,"body":body.to_string(),
            "server":open["server"],"profile":open["profile"]}));
    };
    t.tell(open.clone());
    t.tell(watch);
    let caps = t.asked("/capabilities");
    answer(&mut t, caps, json!({"installation_id":"i","features":[]}));
    let start = t.asked("/start");
    assert_eq!(start["body"]["file_id"], "8");
    let mut response = plan("viewer", 8, "/part-two");
    response["playback_plan"]["selected_tracks"]["audio"]["index"] = 1.into();
    answer(&mut t, start, response);
    let n = open["n"].as_u64().unwrap();
    t.dress(n);
    t.extras(n, json!({}));
    assert!(t.tell(transport).is_null());
    assert_eq!(t.order().start_ms, 23_500);
    assert_eq!(t.order().selected_audio.as_deref(), Some("a1"));
    t
}

fn check(room: bool, seen: bool, paused: bool, why: Failure, layer: bool) {
    let mut t = launch(room, paused, layer);
    let at = if seen { 47_123 } else { 23_500 };
    let fail = |t: &mut Trial, why: Failure| {
        if seen {
            t.picture();
            t.progress(at, if paused { State::Paused } else { State::Playing });
        }
        t.event(Event::Failed { order_id:t.order().id.clone(), at_ms:0, why,
            attempted_audio:matches!(why, Failure::Passthrough | Failure::Surround).then(|| "a1".into()),
            retry_at_ms:None, renewal_rejected:false, message:String::new() });
    };
    let original = t.order().clone();
    let verify = |t: &Trial, count, stereo| {
        assert_eq!(t.orders(), count, "local recovery missing");
        assert_ne!(t.order().id, original.id);
        let play = t.films.play.as_ref().unwrap();
        let active = play.active.as_ref().unwrap();
        assert_eq!(active.session(), "viewer");
        assert_eq!(active.file(), "8");
        if room {
            let sample = play.room_sample(t.now + 2000);
            assert_eq!(sample["localRetry"], true);
            assert_eq!(sample["ready"], false);
        }
        assert_eq!(t.order().media.url, original.media.url);
        assert_eq!(t.order().selected_audio, original.selected_audio);
        assert_eq!(t.order().start_ms, at);
        assert_eq!(t.order().local_p81, layer);
        assert_eq!(t.order().local_audio, !layer);
        assert_eq!(t.order().stereo_only, stereo);
        assert_eq!(matches!(t.player.last(), Some(Command::Pause)), paused);
        assert!(t.quiet("/start") && t.quiet("/replan") && t.quiet("/playback/viewer"));
        assert!(!t.pages.iter().any(|p| matches!(text(&p["is"]), "over" | "roomPress")));
    };
    if layer { TEST_FAILED.with(|p| p.set(true)); }
    fail(&mut t, why);
    verify(&t, 2, why == Failure::Surround);
    if !layer && why != Failure::Surround {
        fail(&mut t, Failure::Surround);
        verify(&t, 3, true);
    }
    if layer {
        // The base Load cleared the layer refusal. A decoder error can now
        // change the sound once, without retrying the failed full layer.
        fail(&mut t, Failure::Decoder);
        assert_eq!(t.orders(), 3);
        assert!(t.order().local_p81 && t.order().local_audio);
    }
    let count = t.orders();
    fail(&mut t, Failure::Decoder);
    assert_eq!(t.orders(), count);
    assert!(t.over()["how"] == "cannot" || !text(&t.over()["notice"]).is_empty());
    assert!(t.quiet("/start") && t.quiet("/replan"));
}

macro_rules! cases {
    ($name:ident, $room:literal, $seen:literal, $paused:literal) => {
        mod $name {
            use super::*;
            #[test] fn receiver() { check($room, $seen, $paused, Failure::Passthrough, false) }
            #[test] fn decoder() { check($room, $seen, $paused, Failure::Decoder, false) }
            #[test] fn encoder() { check($room, $seen, $paused, Failure::Surround, false) }
            #[test] fn layer() { check($room, $seen, $paused, Failure::Decoder, true) }
        }
    };
}
cases!(room_open, true, false, false);
cases!(room_open_paused, true, false, true);
cases!(room_playing, true, true, false);
cases!(room_paused, true, true, true);
cases!(parts_open, false, false, false);
cases!(parts_open_paused, false, false, true);
cases!(parts_playing, false, true, false);
cases!(parts_paused, false, true, true);

#[test]
fn bookmark_stall_network_reopening_is_not_a_local_retry() {
    let mut t = launch(true, false, false);
    t.fails(Failure::Passthrough);
    t.picture();
    t.progress(47_123, State::Playing);
    t.fails(Failure::Network);
    let ask = t.asked("/replan");
    let mut response = plan("viewer", 8, "/renewed");
    response["playback_plan"]["selected_tracks"]["audio"]["index"] = 1.into();
    t.tell(json!({"do":"answer","id":ask["id"],"status":200,"body":response.to_string(),
        "server":"https://silo.test:8443/Media","profile":"one"}));
    t.dress(1);
    assert_eq!(t.orders(), 3);
    assert!(t.order().local_audio);
    assert_eq!(t.films.play.as_ref().unwrap().room_sample(t.now)["localRetry"], false);
}

#[test]
fn healthy_room_and_parts_keep_the_base_through_sound_recovery_and_renewal() {
    for room in [true, false] {
        for seen in [false, true] {
            for paused in [false, true] {
                let mut t = launch(room, paused, true);
                t.layer_then_sound(seen, paused, "viewer", 1);
            }
        }
    }
}
