use super::*;
use super::super::play::p7::TEST_PARSER;

fn start(open: Value, compat: u8) -> (Trial, Value) {
    let mut t = Trial::new();
    let mut movie = file(8, "2160p");
    movie["video_tracks"] = json!([{"dv_profile":7,"dv_bl_compat_id":compat,"dv_el_present":true}]);
    movie["audio_tracks"] = json!([{"index":0,"codec":"truehd","channels":8}]);
    t.open(1, open);
    t.server();
    t.tell(json!({"do":"watch","n":1,"watch":{"versions":[movie,file(7,"1080p")]}}));
    let ask = t.asked("/start");
    assert_eq!(ask["body"]["allow_alternate_versions"], false);
    (t, ask)
}

#[test]
fn missing_parser_requires_a_fresh_local_decision() {
    TEST_PARSER.with(|p| p.set(false));
    let (mut t, ask) = start(json!({"start":100,"choices":{"audioIndex":0}}), 6);
    assert_eq!(ask["body"]["client_playback_context"]["deliveries"]["original_http"]["transformations"], json!([]));
    t.answer(&ask, 200, plan("old", 8, "/film"));
    assert_eq!(t.orders(), 0);
    assert!(!t.quiet("/playback/old"));
    assert_eq!(t.over()["offerP81"], "8");
    assert_eq!(t.over()["at"], 93.0);
    assert!(t.over().get("offerConversion").is_none());
    let (mut second, ask) = start(json!({"start":93,"localP81":"8","p81Mix":t.over()["p81Mix"],
        "choices":{"audioIndex":0,"fileId":"8","pinsVersion":true}}), 6);
    assert_eq!(ask["body"]["quality_preference"], "original");
    assert_eq!(ask["body"]["start_position"], 93.0);
    let recipes = &ask["body"]["client_playback_context"]["deliveries"]["original_http"]["transformations"];
    assert_eq!(recipes.as_array().unwrap().len(), 1);
    assert_eq!(recipes[0]["name"], "client_dv7_to_dv81");
    second.answer(&ask, 200, plan("new", 8, "/film"));
    second.dress(1);
    second.extras(1, json!({}));
    assert!(second.order().local_p81);
    assert_eq!(second.order().delivery, spool_handoff::Delivery::File);
    assert_eq!(second.order().audio[0].codec, "truehd");
    second.fails(Failure::Decoder);
    assert!(second.over().get("offerP81").is_none());
    assert!(second.over().get("offerConversion").is_none());
    TEST_PARSER.with(|p| p.set(true));
}

#[test]
fn unsupported_base_guest_and_substitutions_cannot_inherit_consent() {
    TEST_PARSER.with(|p| p.set(false));
    for (open, compat, effective) in [
        (json!({}), 2, 8), (json!({"temporary":true}), 6, 8),
        (json!({"video":{"dolbyVision":false}}), 6, 8),
        (json!({}), 6, 7),
        (json!({"start":12.5,"remote":{"attempt":"11111111-2222-4333-8444-555555555555"},
            "choices":{"fileId":"8","audioIndex":0}}), 6, 8),
        (json!({"localP81":"8","choices":{"pinsVersion":true,"fileId":"8"}}), 0, 8),
    ] {
        let (mut t, ask) = start(open, compat);
        t.answer(&ask, 200, plan("denied", effective, "/film"));
        assert_eq!(t.orders(), 0);
        assert!(t.over().get("offerP81").is_none() && t.over().get("offerConversion").is_none());
        assert!(!t.quiet("/playback/denied"));
    }
    TEST_PARSER.with(|p| p.set(true));
}

#[test]
fn late_failure_stops_the_original_before_asking_again() {
    let (mut t, ask) = start(json!({}), 6);
    t.answer(&ask, 200, plan("first", 8, "/film"));
    t.dress(1);
    t.extras(1, json!({}));
    assert!(!t.order().local_p81);
    TEST_PARSER.with(|p| p.set(false));
    t.fails(Failure::Decoder);
    assert_eq!(t.orders(), 1);
    assert_eq!(t.over()["offerP81"], "8");
    assert!(!t.quiet("/playback/first"));
    TEST_PARSER.with(|p| p.set(true));
}

#[test]
fn changed_mix_and_combined_server_permission_are_refused_before_start() {
    for server in [false, true] {
        let mut t = Trial::new();
        t.open(1, json!({"localP81":"8","convert":server,"p81Mix":["truehd"],
            "choices":{"fileId":"8","audioIndex":0,"pinsVersion":true}}));
        t.server();
        t.watch(1);
        assert!(t.quiet("/start"));
        assert_eq!(t.orders(), 0);
        assert!(t.over().get("offerConversion").is_none());
    }
}

#[test]
fn plan_only_p7_cannot_become_sdr_or_server_video() {
    TEST_PARSER.with(|p| p.set(false));
    for recipe in [json!({"effective_recipe":{"dynamic_range":"sdr"}}),
        json!({"transformations":[{"name":"server_dv7_to_dv81","executor":"server"}]})] {
        let mut t = Trial::new();
        t.open(1, json!({}));
        t.server();
        t.watch(1);
        let ask = t.asked("/start");
        let mut answer = plan("unexpected", 8, "/film");
        let body = &mut answer["playback_plan"];
        body["source"] = json!({"dolby_vision_profile":7,"dv_bl_compat_id":6,"dv_el_present":true});
        body.as_object_mut().unwrap().extend(recipe.as_object().unwrap().clone());
        t.answer(&ask, 200, answer);
        assert_eq!(t.orders(), 0);
        assert!(!t.quiet("/playback/unexpected"));
        assert!(t.over().get("offerP81").is_none() && t.over().get("offerConversion").is_none());
    }
    TEST_PARSER.with(|p| p.set(true));
}

#[test]
fn late_parser_failure_does_not_replan_an_original_as_a_network_retry() {
    use super::super::play::p7::TEST_FAILED;
    for picture in [false, true] {
        let (mut t, ask) = start(json!({}), 6);
        t.answer(&ask, 200, plan("old", 8, "/film"));
        t.dress(1);
        t.extras(1, json!({}));
        if picture { t.picture() }
        TEST_PARSER.with(|p| p.set(false));
        TEST_FAILED.with(|p| p.set(true));
        t.fails(Failure::Network);
        TEST_FAILED.with(|p| p.set(false));
        TEST_PARSER.with(|p| p.set(true));
        assert_eq!(t.orders(), 1);
        assert!(t.quiet("/replan"));
        assert_eq!(t.over()["offerP81"], "8", "after a first picture too: {picture}");
        assert_eq!(t.over()["recoveryUsed"], picture);
        assert!(t.over().get("offerConversion").is_none());
        assert_eq!(t.asked("/playback/old")["method"], "DELETE");
    }
}

#[test]
fn p7load_an_approved_conversion_survives_same_file_renewal_but_never_a_new_play() {
    TEST_PARSER.with(|p| p.set(false));
    let (mut first, ask) = start(json!({"choices":{"audioIndex":0}}), 6);
    first.answer(&ask, 200, plan("old", 8, "/film"));
    let (mut t, ask) = start(json!({"localP81":"8","p81Mix":first.over()["p81Mix"],
        "choices":{"audioIndex":0,"fileId":"8","pinsVersion":true}}), 6);
    t.answer(&ask, 200, plan("converted", 8, "/film"));
    t.dress(1);
    t.extras(1, json!({}));
    t.picture();
    TEST_PARSER.with(|p| p.set(true)); // native DV8 Load retires the prior refusal
    t.wants(Want::NewLink, false);
    let req=t.asked("/replan");
    t.answer(&req, 200, plan("converted", 8, "/film?st=2"));
    assert!(matches!(t.player.last(), Some(Command::Renew { media, .. }) if media.url.0.ends_with("st=2")));
    assert_eq!(t.orders(), 1);
    assert!(t.order().local_p81);
    assert_eq!(t.order().audio[0].codec,"truehd");
    assert!(t.quiet("/playback/converted"));
    t.tell(json!({"do":"stop"}));
    assert_eq!(t.asked("/playback/converted")["method"],"DELETE");
    let (mut later, ask)=start(json!({"choices":{"audioIndex":0}}), 6);
    later.answer(&ask, 200, plan("fresh",8,"/film"));
    later.dress(1);
    later.extras(1,json!({}));
    assert!(!later.order().local_p81);
}

#[test]
fn a_recovered_play_cannot_start_another_local_recovery() {
    for why in [Failure::Passthrough, Failure::Decoder] {
        let (mut t, ask) = start(json!({"recoveryUsed":true}), 6);
        t.answer(&ask, 200, plan("recovered", 8, "/film"));
        t.dress(1);
        t.extras(1, json!({}));
        TEST_PARSER.with(|p| p.set(false));
        t.fails(why);
        TEST_PARSER.with(|p| p.set(true));
        assert!(t.over().get("offerP81").is_none());
        assert!(t.over().get("offerLocalAudio").is_none());
        assert!(t.quiet("/start"));
    }
}

#[test]
fn a_late_fel_refusal_uses_an_intact_sibling_before_dropping_the_layer() {
    use super::super::play::p7::TEST_FAILED;
    let mut t = Trial::new();
    let mut film = file(8, "2160p");
    film["audio_tracks"] = json!([{"index":0,"language":"en","codec":"ac3","channels":6}]);
    let mut other = film.clone();
    other["file_id"] = "7".into();
    other["bitrate"] = 70000.into();
    other["video_tracks"] = json!([{"dv_profile":8,"dv_bl_compat_id":1}]);
    film["bitrate"] = 90000.into();
    film["video_tracks"] = json!([{"dv_profile":7,"dv_bl_compat_id":6,"dv_el_present":true,"dv_enhancement_layer":"FEL"}]);
    t.open(1, json!({"video":{"detected":true,"hdr":true,"hdr10":true,"dolbyVision":true,"always7":true}}));
    t.server();
    t.tell(json!({"do":"watch","n":1,"watch":{"versions":[film,other]}}));
    let ask = t.asked("/start");
    t.answer(&ask, 200, plan("fel", 8, "/film"));
    t.dress(1);
    t.extras(1, json!({}));
    t.picture();
    TEST_FAILED.with(|p| p.set(true));
    t.fails(Failure::Decoder);
    TEST_FAILED.with(|p| p.set(false));
    let stop = t.asked("/playback/fel");
    t.answer(&stop, 200, json!({}));
    let next = t.asked("/start");
    t.answer(&next, 200, plan("intact", 7, "/other"));
    assert!(t.pages.iter().all(|p| p.get("offerP81").is_none()));
    t.dress(1);
    t.wait(1);
    assert_eq!(t.order().video.dolby_vision.unwrap().profile, 8);
}

#[test]
fn mel_starts_as_8_1_without_a_retry_even_if_the_parser_failed() {
    use super::super::play::p7::TEST_FAILED;
    for (available, failed) in [(true, false), (false, false), (false, true)] {
        TEST_PARSER.with(|p| p.set(available));
        TEST_FAILED.with(|p| p.set(failed));
        for delayed in [false, true] {
            let mut t = Trial::new();
            let mut movie = file(8, "2160p");
            movie["video_tracks"] = json!([{"dv_profile":7,"dv_bl_compat_id":6,"dv_el_present":true}]);
            if !delayed { movie["video_tracks"][0]["dv_enhancement_layer"] = "MEL".into(); }
            movie["audio_tracks"] = json!([{"index":0,"codec":"truehd","channels":8}]);
            movie["bitrate"] = 90000.into();
            let mut versions = vec![movie];
            if !delayed { versions.push(file(7, "2160p")); }
            t.open(1, json!({"video":{"detected":true,"hdr":true,"hdr10":true,"dolbyVision":true}}));
            t.server();
            t.tell(json!({"do":"watch","n":1,"watch":{"versions":versions}}));
            let ask = t.asked("/start");
            let mut answer = plan("mel", 8, "/film");
            if delayed { answer["playback_plan"]["source"]["dv_enhancement_layer"] = "MEL".into(); }
            t.answer(&ask, 200, answer);
            t.dress(1);
            t.extras(1, json!({}));
            assert_eq!(t.orders(), 1);
            assert!(t.order().local_p81);
            assert_eq!(t.order().picture_notice, None);
            assert_eq!(t.order().video.dolby_vision.unwrap().layer, Some(spool_handoff::Layer::Mel));
            assert_eq!(t.order().audio[0].codec, "truehd");
        }
    }
    TEST_PARSER.with(|p| p.set(true));
    TEST_FAILED.with(|p| p.set(false));
}
