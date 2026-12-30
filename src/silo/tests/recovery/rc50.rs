//! Synthetic Films boundary. The player receives original-file metadata here.
//! Decoding the enhancement layer and receiver output need physical evidence.
use super::*;
use spool_handoff::{Delivery, Layer};

fn original(kind: &str, codec: &str, autoplay: bool) -> Trial {
    let mut t = Trial::new();
    t.open(1, json!({"kind":kind,"item":"feature","choices":{
        "fileId":"8","pinsVersion":true,"audioIndex":1,"subtitleOff":true
    }}));
    t.server();
    let mut f = file(8, "2160p");
    let profile = if codec == "truehd" { "TrueHD Atmos" } else { "DTS-HD MA" };
    f["video_tracks"] = json!([{"codec":"hevc","width":3840,"height":1600,
        "dv_profile":7,"dv_bl_compat_id":6,"dv_enhancement_layer":"FEL","dv_el_present":true}]);
    f["audio_tracks"] = json!([
        {"codec":"ac3","language":"en","title":"Commentary","channels":2},
        {"codec":codec,"language":"en","profile":profile,"channels":8}
    ]);
    t.tell(json!({"do":"watch","n":1,"watch":{"versions":[f],"user_data":{"position_seconds":50}}}));
    let start = t.asked("/start");
    assert_eq!(start["body"]["audio_track_id"], "file:8:audio:1");
    assert_eq!(start["body"]["quality_preference"], "original");
    t.answer(&start, 200, mix("s1", "/original"));
    t.dress(1);
    let extras = if kind == "Episode" {
        json!({"plays_on":autoplay,"next":{"main":"Following episode"}})
    } else { json!({}) };
    t.extras(1, extras);
    assert_eq!(t.order().start_ms, 43_000);
    t.picture();
    seek(&mut t, 68.25);
    t.progress(68_250, State::Playing);
    t
}

fn mix(session: &str, url: &str) -> Value {
    let mut p = plan(session, 8, url);
    p["playback_plan"]["selected_tracks"]["audio"]["index"] = 1.into();
    p["playback_plan"]["subtitle"] = json!({"inventory":[
        {"combined_index":0,"source":"embedded","codec":"pgs","language":"en"}
    ]});
    p
}

fn released(t: &Trial) -> usize {
    t.pages.iter().filter(|p| p["is"] == "stopped" && p["n"] == 1).count()
}

#[test]
fn original_keeps_probed_he_aac_across_a_transient_buffer_and_link_refresh() {
    let mut t = Trial::new();
    t.open(1, json!({"choices":{"fileId":"8","audioIndex":1,"subtitleOff":true}}));
    t.server();
    let mut f = file(8, "1080p");
    f["audio_tracks"] = json!([
        {"codec":"aac","profile":"LC","sample_rate":24000,"channels":1},
        {"codec":"AAC","profile":"HE-AACv2","sample_rate":48000,"channels":2}
    ]);
    t.tell(json!({"do":"watch","n":1,"watch":{"versions":[f]}}));
    let ask = t.asked("/start");
    assert_eq!(ask["body"]["audio_track_id"], "file:8:audio:1");
    t.answer(&ask, 200, mix("s1", "/original"));
    t.dress(1);
    t.extras(1, json!({}));
    t.picture();
    let id = t.order().id.clone();
    t.progress(12_000, State::Playing);
    t.progress(12_000, State::Buffering);
    t.wait(1_000);
    t.progress(12_500, State::Playing);
    assert!(t.quiet("/replan") && t.quiet("/start"));
    t.wants(Want::NewLink, false);
    let req = t.asked("/replan");
    assert_eq!(req["body"]["quality_preference"], "original");
    t.answer(&req, 200, mix("s1", "/renewed"));
    assert!(matches!(t.player.last(), Some(Command::Renew { order_id, .. }) if order_id == &id));
    assert_eq!(t.orders(), 1);
    let order = t.order();
    assert_eq!(order.delivery, Delivery::File);
    assert_eq!(order.selected_audio.as_deref(), Some("a1"));
    let a = &order.audio[1];
    assert_eq!((a.codec.as_str(), a.profile.as_str(), a.sample_rate, a.channels),
        ("aac", "HE-AACv2", 48000, 2));
    assert_eq!((order.audio[0].sample_rate, order.audio[0].channels), (24000, 1));
}

#[test]
fn rc50_original_survives_renewal_seek_outage_and_manual_retry() {
    for (kind, codec) in [("Movie", "truehd"), ("Episode", "dts")] {
        let mut t = original(kind, codec, false);
        let before = t.order().clone();
        let dv = before.video.dolby_vision.unwrap();
        assert_eq!((dv.profile, dv.layer), (7, Some(Layer::Fel)));
        assert!(dv.enhancement_layer && before.settings.as_ref().unwrap().dolby_vision);
        assert_eq!(before.audio[1].codec, codec);
        assert_eq!(before.audio[1].channels, 8);
        assert_eq!(before.audio[1].atmos, codec == "truehd");
        if codec == "dts" { assert_eq!(before.audio[1].profile, "DTS-HD MA"); }

        t.wants(Want::NewLink, false);
        let renew = t.asked("/replan");
        t.answer(&renew, 200, mix("s1", "/renewed"));
        assert!(matches!(t.player.last(), Some(Command::Renew { order_id, media, .. })
            if order_id == &before.id && media.url.0.ends_with("/renewed")));
        t.progress(101_250, State::Paused);
        t.progress(101_250, State::Buffering);
        t.fails(Failure::Network);
        let request = t.asked("/replan");
        let body = &request["body"];
        assert_eq!(body["position_seconds"], 101.25);
        assert_eq!(body["selected_tracks"]["audio"]["id"], "file:8:audio:1");
        assert_eq!(body["quality_preference"], "original");
        let routes = &body["client_playback_context"]["deliveries"];
        assert_eq!(routes["original_http"]["enabled"], true);
        for route in ["progressive", "hls"] { assert_eq!(routes[route]["enabled"], false); }
        t.answer(&request, 503, Value::Null);
        for delay in [1,2,4,8,15,15,15,15,15,15,15,15] {
            t.wait(delay * 1000);
            let retry = t.asked("/replan");
            assert_eq!(retry["body"], *body);
            t.answer(&retry, 503, Value::Null);
        }
        assert_eq!(status(&t)["state"], "exhausted");
        let generation = status(&t)["generation"].clone();
        t.tell(json!({"do":"retry","n":1,"order":before.id,"generation":generation}));
        let retry = t.asked("/replan");
        assert_eq!(retry["body"], *body);
        t.answer(&retry, 200, mix("s1", "/restored"));
        t.tell(json!({"do":"dress","n":1,"dress":{"title":{"main":"A"},"subtitle":0}}));
        let current = t.order();
        assert_eq!(t.orders(), 2);
        assert_eq!(current.start_ms, 101_250);
        assert_eq!(current.delivery, Delivery::File);
        assert!(current.media.url.0.ends_with("/restored"));
        assert_eq!(current.video, before.video);
        assert_eq!(current.audio, before.audio);
        assert_eq!(current.selected_audio.as_deref(), Some("a1"));
        assert_eq!(current.selected_subtitle, None);
        assert!(current.settings.as_ref().unwrap().dolby_vision);
        assert_eq!(t.player.last(), Some(&Command::Pause));
        let order_id = current.id.clone();
        t.event(Event::Started { order_id:order_id.clone(), at_ms:101_250, took:Default::default() });
        assert_eq!(status(&t)["state"], "clear");
        if kind == "Episode" {
            t.wants(Want::Next, true);
            assert!(matches!(t.player.last(), Some(Command::Refused { .. })));
            t.event(Event::Ended { order_id, at_ms:120_000 });
            assert_eq!(t.over()["how"], "ended");
        } else {
            t.event(Event::Closing { order_id:Some(order_id), at_ms:101_250, exit_app:false });
            assert_eq!(t.over()["how"], "back");
        }
        let delete = t.asked("/playback/s1");
        assert_eq!(delete["body"]["position"], if kind == "Episode" { 120.0 } else { 101.25 });
        t.answer(&delete, 204, Value::Null);
        assert_eq!(released(&t), 1);
        assert!(t.quiet("/start") && t.quiet("/replan"));
    }
}

#[test]
fn rc50_stop_and_explicit_next_release_an_unanswered_delete_during_recovery() {
    for action in ["stop", "play_next", "back"] {
        let mut t = original("Episode", "dts", true);
        t.fails(Failure::Network);
        let pending = t.asked("/replan");
        t.wants(Want::Next, true);
        assert!(!t.pages.iter().any(|p| p["is"] == "over"));
        if action == "back" {
            t.event(Event::Closing { order_id:Some(t.order().id.clone()), at_ms:0, exit_app:false });
        } else { command(&mut t, action); }
        assert_eq!(t.over()["how"], if action == "play_next" { "next" } else { "back" });
        let stop = t.asked("/playback/s1");
        assert_eq!(stop["body"]["position"], 68.25);
        t.answer(&pending, 200, mix("s1", "/late"));
        t.wait(11_999);
        assert_eq!(released(&t), 0);
        t.wait(1);
        assert_eq!(released(&t), 1, "{action}");
        t.answer(&stop, 204, Value::Null);
        assert_eq!(released(&t), 1);
        assert_eq!(t.orders(), 1);
        assert!(t.quiet("/start") && t.quiet("/replan") && t.quiet("/playback/s1"));
    }
}

#[test]
fn rc50_back_while_replacing_a_gone_session_bounds_both_deletes() {
    let mut t = original("Movie", "truehd", false);
    t.fails(Failure::Network);
    let req = t.asked("/replan");
    t.answer(&req, 404, Value::Null);
    let old = t.asked("/playback/s1");
    assert_eq!(old["body"]["position"], 68.25);
    t.wait(3_000);
    let start = t.asked("/start");
    assert_eq!(start["body"]["allow_alternate_versions"], false);
    t.event(Event::Closing { order_id:Some(t.order().id.clone()), at_ms:0, exit_app:false });
    t.answer(&start, 201, mix("s2", "/late"));
    let late = t.asked("/playback/s2");
    assert!(late["body"].get("position").is_none());
    t.answer(&late, 204, Value::Null);
    t.wait(8_999);
    assert_eq!(released(&t), 0);
    t.wait(1);
    assert_eq!(released(&t), 1);
    t.answer(&old, 404, Value::Null);
    assert_eq!(released(&t), 1);
    assert_eq!(t.orders(), 1);
    assert!(t.quiet("/start") && t.quiet("/replan"));
}

#[test]
fn rc50_rejected_conversion_releases_only_a_separate_session_without_a_position() {
    for delivery in ["server_transcode_hls", "progressive"] {
        for session in ["s1", "other"] {
            let mut t = loss("/original");
            let request = t.asked("/replan");
            let mut reply = plan(session, 8, "/converted");
            reply["playback_plan"]["delivery"] = delivery.into();
            t.answer(&request, 200, reply);
            let stop = t.asked("/playback/s1");
            assert_eq!(stop["body"]["position"], 45.2);
            t.answer(&stop, 204, Value::Null);
            if session == "other" {
                let rejected = t.asked("/playback/other");
                assert!(rejected["body"].get("position").is_none());
                t.answer(&rejected, 204, Value::Null);
            }
            assert_eq!(released(&t), 1);
            assert_eq!(t.orders(), 1);
            assert!(t.quiet("/playback/s1") && t.quiet("/playback/other") && t.quiet("/start"));
            assert!(!t.player.iter().any(|c| matches!(c, Command::Renew { .. })));
        }
    }
}

#[test]
fn rc50_next_waits_for_a_late_recovery_start_without_adopting_it() {
    let mut t = original("Episode", "dts", false);
    t.fails(Failure::Network);
    let req = t.asked("/replan");
    t.answer(&req, 404, Value::Null);
    let old = t.asked("/playback/s1");
    t.answer(&old, 404, Value::Null);
    let pending = t.asked("/start");
    let old_order = t.order().id.clone();
    t.wants(Want::Next, false);
    assert_eq!(t.over()["how"], "next");
    assert_eq!(t.over()["count"], 0);
    t.open(2, json!({"kind":"Episode","item":"following","goes_on":true,"start":0}));
    t.watch(2);
    assert!(t.quiet("/start"));
    t.answer(&pending, 201, mix("late", "/retired"));
    let cleanup = t.asked("/playback/late");
    assert_eq!(cleanup["n"], 1);
    assert!(cleanup["body"].get("position").is_none());
    assert!(t.quiet("/start"));
    t.answer(&cleanup, 204, Value::Null);
    let start = t.asked("/start");
    assert_eq!(start["n"], 2);
    assert_eq!(start["body"]["start_position"], 0.0);
    assert_eq!(released(&t), 1);
    t.answer(&start, 201, plan("following", 8, "/following"));
    t.dress(2);
    t.extras(2, json!({}));
    t.event(Event::Closing { order_id:Some(old_order), at_ms:0, exit_app:false });
    assert_eq!(t.orders(), 2);
    assert!(t.order().media.url.0.ends_with("/following"));
    assert!(t.quiet("/playback/following"));
    command(&mut t, "stop");
    let stop = t.asked("/playback/following");
    assert_eq!(stop["n"], 2);
    t.answer(&stop, 204, Value::Null);
    assert!(t.quiet("/start") && t.quiet("/playback/late"));
}
