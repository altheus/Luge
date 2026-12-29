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
        assert_eq!(t.over().get("offerP81").is_some(), !picture);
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
