use super::*;

fn load(tv: &mut Tv, mine: Value) {
    tv.show("rails","requests");
    tv.answer("/requests/status",json!({"requests_enabled":true,"allowed":true,"state":"available",
        "follow_supported":true,"remove_failed_supported":true}));
    tv.answer("/requests/discover",json!({"items":[{"key":"popular","title":"Popular","results":[
        {"title":"One","media_type":"movie","tmdb_id":1,"year":2024,"poster_path":"/one.jpg",
            "backdrop_path":"/wide.jpg","request":{"requestable":true}}
    ]}]}));
    tv.answer("/requests/mine",json!({"items":mine,"page":{"has_more":false}}));
}

#[test]
fn requests_have_a_search_lead_scoped_artwork_and_a_detail_gate_before_submission() {
    let mut tv = Tv::new();
    load(&mut tv,json!([]));
    let frame = tv.last("rails");
    assert_eq!(frame["rows"][0]["cards"][0]["open"],json!(["grid","requestsearch"]));
    let card = &frame["rows"][1]["cards"][0];
    assert_eq!(card["open"],json!(["request","request:movie:1"]));
    assert!(text(&card["image"]).ends_with("/w342/one.jpg"));
    assert!(text(&card["hero"]["backdrop"]).ends_with("/w1280/wide.jpg"));
    tv.act("request",&[json!("request:movie:1")]);
    let first = tv.app.ui.current_panel();
    tv.choose(0);
    assert_eq!(tv.app.ui.current_panel(),first);
    tv.answer("/requests/detail/",json!({"title":"One","media_type":"movie","tmdb_id":1,"request":{"requestable":true}}));
    assert_ne!(tv.app.ui.current_panel(),first);
    tv.choose(0);
    tv.answer("/requests",json!({"title":"One","media_type":"movie","tmdb_id":1,"id":"mine","state":"in_progress"}));
    assert_eq!(tv.app.ui.current_panel(),0);
    assert_eq!(tv.last("rails")["rows"][0]["cards"][1]["meta"],"In progress");
}

#[test]
fn late_detail_cannot_replace_another_panel_even_for_the_same_title() {
    let mut tv = Tv::new();
    load(&mut tv,json!([]));
    tv.act("request",&[json!("request:movie:1")]);
    let late = tv.fetch("/requests/detail/");
    tv.act("request",&[json!("request:movie:1")]);
    let current = tv.app.ui.current_panel();
    tv.f.answer(late,200,json!({"title":"One","availability":"available","library_content_id":"old"}));
    assert_eq!(tv.app.ui.current_panel(),current);
    tv.answer("/requests/detail/",json!({"title":"One","availability":"available","library_content_id":"new","media_type":"series"}));
    tv.choose(0);
    assert_eq!(tv.last("go"),json!(["series","new"]));
}

#[test]
fn failed_request_removal_conflict_refreshes_the_list_after_confirmation() {
    let mut tv = Tv::new();
    load(&mut tv,json!([{"id":"r","media_type":"series","tmdb_id":2,"title":"Two","outcome":"failed"}]));
    tv.act("request",&[json!("request:series:2")]);
    tv.answer("/requests/detail/",json!({"title":"Two","media_type":"series","tmdb_id":2}));
    tv.choose(1); // Notify me, Remove request, Close
    tv.choose(1);
    let id = tv.fetch("/requests/r");
    tv.f.answer(id,409,json!({}));
    tv.answer("/requests/mine",json!({"items":[],"page":{"has_more":false}}));
    assert_eq!(list(&tv.last("rails")["rows"][0]["cards"]).len(),1);
}

#[test]
fn follow_cancel_and_profile_switch_do_not_share_request_state() {
    let mut tv = Tv::new();
    load(&mut tv,json!([{"id":"r","media_type":"series","tmdb_id":2,"title":"Two","outcome":"active"}]));
    tv.act("request",&[json!("request:series:2")]);
    tv.answer("/requests/detail/",json!({"title":"Two","media_type":"series","tmdb_id":2}));
    tv.choose(0);
    let id = tv.fetch("/requests/follows/");
    tv.f.answer(id,204,Value::Null);
    tv.choose(1);
    let late = tv.fetch("/requests/r/cancel");
    tv.switch();
    tv.f.answer(late,200,json!({"id":"r","status":"cancelled"}));
    tv.act("request",&[json!("request:series:2")]);
    assert_eq!(tv.app.ui.current_panel(),0);
    assert!(tv.app.ui.take().is_none());
}

#[test]
fn follow_from_cached_requests_keeps_both_fresh_lists_and_the_new_notification_choice() {
    let mut tv = Tv::new();
    load(&mut tv,json!([]));
    tv.show("rails","requests");
    tv.answer("/requests/status",json!({"requests_enabled":true,"allowed":true,"state":"available","follow_supported":true}));
    let discover = tv.fetch("/requests/discover");
    let mine = tv.fetch("/requests/mine");
    tv.act("request",&[json!("request:movie:1")]);
    tv.answer("/requests/detail/",json!({"title":"One","media_type":"movie","tmdb_id":1,"request":{"following":false}}));
    tv.choose(0);
    let follow = tv.fetch("/requests/follows/movie/1");
    tv.f.answer(follow,204,Value::Null);
    tv.back();
    tv.f.answer(discover,200,json!({"items":[{"key":"popular","title":"Updated","results":[
        {"title":"One","media_type":"movie","tmdb_id":1,"request":{"following":false}},
        {"title":"Two","media_type":"series","tmdb_id":2}
    ]}]}));
    tv.f.answer(mine,200,json!({"items":[{"id":"r","media_type":"movie","tmdb_id":3,"title":"Mine"}],
        "page":{"has_more":false}}));
    let rows = tv.last("rails");
    assert_eq!(rows["rows"][0]["cards"][1]["title"],"Mine");
    assert_eq!(rows["rows"][1]["title"],"Updated");
    assert_eq!(rows["rows"][1]["cards"][1]["title"],"Two");
    tv.act("request",&[json!("request:movie:1")]);
    let detail = tv.fetch("/requests/detail/");
    tv.f.answer(detail,503,json!({}));
    let panel = tv.last("panel");
    assert_eq!(panel["lines"][0]["label"],"Notify me");
    assert_eq!(panel["lines"][0]["tick"],2);
}
