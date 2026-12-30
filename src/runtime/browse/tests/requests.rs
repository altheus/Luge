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
    choose_label(&mut tv,"Remove request");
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
    tv.answer("/requests/detail/",json!({"title":"Two","media_type":"series","tmdb_id":2,
        "request":{"request_id":"other","requested_by_viewer":false,"following":false}}));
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
    tv.answer("/requests/detail/",json!({"title":"One","media_type":"movie","tmdb_id":1,"request":{"request_id":"other","requested_by_viewer":false,"following":false}}));
    tv.choose(0);
    let follow = tv.fetch("/requests/follows/movie/1");
    tv.f.answer(follow,204,Value::Null);
    tv.back();
    tv.f.answer(discover,200,json!({"items":[{"key":"popular","title":"Updated","results":[
        {"title":"One","media_type":"movie","tmdb_id":1,"request":{"request_id":"other","requested_by_viewer":false,"following":false}},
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

fn enabled() -> Value {
    json!({"requests_enabled":true,"allowed":true,"state":"available","watchlist_titles_supported":true,
        "season_requests_supported":true,"missing_seasons_requestable":true,"watchlist_requests":true})
}

fn choose_label(tv: &mut Tv, label: &str) {
    let panel = tv.last("panel");
    let index = list(&panel["lines"]).iter().position(|row| row["label"] == label)
        .unwrap_or_else(|| panic!("missing {label} in {panel}"));
    tv.choose(index);
}

#[test]
fn request_badges_ignore_denied_or_retired_profile_reads() {
    for stale in [false,true] {
        let mut tv = Tv::new();
        load(&mut tv,json!([]));
        tv.last("rails");
        let expected = format!("{HOME}/api/v2/settings/values/effective?keys=ui.card_overlays_enabled&keys=ui.card_overlays&keys=ui.custom_card_overlays");
        let (id,_) = tv.work(|w| matches!(w,Work::Fetch {method,url,..}
            if *method == "GET" && url == &expected));
        assert!(tv.queue.is_empty());
        if stale {
            tv.switch();
            tv.f.answer(id,200,json!({"items":[{"key":"ui.card_overlays_enabled","source":"profile","value":true}]}));
        } else {
            tv.f.answer(id,403,json!({}));
        }
        tv.drain();
        assert!(tv.queue.is_empty());
        assert!(tv.pages("rails").is_empty());
    }
}

#[test]
fn title_watchlist_confirms_each_side_effect_and_reconciles_before_library_reads() {
    let mut tv = Tv::new();
    let film = json!({"media_type":"movie","tmdb_id":8,"title":"Eight","in_watchlist":false,"availability":"missing"});
    tv.show("rails","requests");
    tv.answer("/requests/status",enabled());
    tv.answer("/requests/discover",json!({"items":[{"key":"p","title":"Popular","results":[film]}]}));
    tv.answer("/requests/mine",json!({"items":[],"page":{"has_more":false}}));
    tv.act("request",&[json!("request:movie:8")]);
    tv.answer("/requests/detail/movie/8",film.clone());
    choose_label(&mut tv,"Add to Watchlist");
    assert!(text(&tv.last("panel")["text"]).contains("request"));
    tv.choose(0);
    tv.drain();
    assert!(tv.queue.is_empty());
    tv.act("request",&[json!("request:movie:8")]);
    tv.answer("/requests/detail/movie/8",film.clone());
    choose_label(&mut tv,"Add to Watchlist");
    tv.choose(1);
    let (put,_) = tv.work(|w| matches!(w,Work::Fetch {method,url,..} if *method == "PUT" && url.ends_with("/watchlist/titles/movie/8")));
    tv.f.answer(put,200,json!({"tmdb_id":8,"media_type":"movie"}));
    for stage in ["saved","disabled","conflict","restored","arrived"] {
        tv.show("grid","watchlist");
        tv.answer("/requests/status",if stage == "disabled" { json!({"requests_enabled":false}) } else { enabled() });
        if stage != "disabled" {
            let req = tv.fetch("/watchlist/titles?");
            assert!(!tv.queue.iter().any(|(_,w)| matches!(w,Work::Silo{command,..} if command["op"]=="personalPage")));
            if stage == "conflict" { tv.f.answer(req,409,json!({"code":"capability_disabled"})); }
            else if stage == "arrived" { tv.f.answer(req,200,json!({"items":[],"page":{"has_more":false}})); }
            else {
                tv.f.answer(req,200,json!({"items":[film],"page":{"has_more":true,"next_cursor":"a+b"}}));
                tv.answer("/watchlist/titles?limit=50&cursor=a%2Bb",json!({"items":[film],"page":{"has_more":false}}));
            }
        }
        let items = if stage == "arrived" { json!([{"content_id":"real","type":"movie","title":"Eight"}]) } else { json!([]) };
        tv.reply("personalPage",json!({"items":items}));
        let page = tv.last("grid");
        if stage == "disabled" || stage == "conflict" { assert_eq!(page["cards"],json!([])); }
        else {
            assert_eq!(list(&page["cards"]).len(),1);
            let dest = if stage == "arrived" { json!(["film","real"]) } else { json!(["request","request:movie:8"]) };
            assert_eq!(page["cards"][0]["open"],dest);
        }
    }
}

#[test]
fn request_detail_selects_one_incomplete_season_and_reports_only_its_progress() {
    let mut tv = Tv::new();
    let show = json!({"media_type":"series","tmdb_id":8,"title":"Eight","availability":"partial",
        "request":{"requestable":true},"seasons":[{"season_number":1,"availability":"available"},
        {"season_number":2,"availability":"partial","requested":false},{"season_number":3,"availability":"missing","requested":false}]});
    tv.show("rails","requests");
    tv.answer("/requests/status",enabled());
    tv.answer("/requests/discover",json!({"items":[{"key":"p","title":"Popular","results":[show]}]}));
    tv.answer("/requests/mine",json!({"items":[],"page":{"has_more":false}}));
    tv.act("request",&[json!("request:series:8")]);
    tv.answer("/requests/detail/series/8",show);
    choose_label(&mut tv,"Request Season 2");
    let (id,Work::Fetch {body,..}) = tv.work(|w| matches!(w,Work::Fetch {method,url,..} if *method=="POST" && url.ends_with("/requests"))) else { unreachable!() };
    let body: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(body["seasons"],json!([2]));
    assert!(body.get("catalog_season_id").is_none());
    tv.f.answer(id,200,json!({"id":"r","media_type":"series","tmdb_id":8,"title":"Eight","state":"processing",
        "seasons":[2],"season_progress":[{"season_number":2,"episodes_available":4,"episodes_aired":10}]}));
    let frame = tv.last("rails");
    let meta = text(&frame["rows"][0]["cards"][1]["meta"]);
    assert!(meta.contains("S2") && meta.contains("4/10") && !meta.contains("S3"),"{meta}");
}

#[test]
fn watchlist_mutations_are_not_replayed_after_a_refresh_and_need_current_membership() {
    for listed in [true,false] {
        let mut tv = Tv::new();
        let film = json!({"media_type":"movie","tmdb_id":8,"title":"Eight","availability":"missing","in_watchlist":listed});
        tv.show("rails","requests");
        tv.answer("/requests/status",enabled());
        tv.answer("/requests/discover",json!({"items":[{"key":"p","title":"Popular","results":[film]}]}));
        tv.answer("/requests/mine",json!({"items":[],"page":{"has_more":false}}));
        tv.act("request",&[json!("request:movie:8")]);
        let detail = tv.fetch("/requests/detail/");
        tv.f.answer(detail,503,json!({}));
        assert!(!tv.last("panel").to_string().contains("Watchlist"));
        tv.act("request",&[json!("request:movie:8")]);
        tv.answer("/requests/detail/movie/8",film);
        choose_label(&mut tv,if listed { "Remove from Watchlist" } else { "Add to Watchlist" });
        let confirm = tv.last("panel");
        if listed { assert!(text(&confirm["text"]).contains("withdraw")); }
        tv.choose(1);
        let (id,Work::Fetch {method,..}) = tv.work(|w| matches!(w,Work::Fetch{url,..} if url.ends_with("/watchlist/titles/movie/8"))) else { unreachable!() };
        assert_eq!(method,if listed { "DELETE" } else { "PUT" });
        tv.f.answer(id,401,json!({}));
        tv.reply("renew",json!({"accessToken":"new","refreshToken":"replacement"}));
        tv.drain();
        assert!(!tv.queue.iter().any(|(_,w)| matches!(w,Work::Fetch{url,..} if url.contains("/watchlist/titles/"))));
    }
}

#[test]
fn unavailable_actions_stay_hidden_and_favorites_remain_library_scoped() {
    let mut tv = Tv::new();
    load(&mut tv,json!([]));
    tv.act("request",&[json!("request:movie:1")]);
    tv.answer("/requests/detail/",json!({"media_type":"movie","tmdb_id":1,"in_watchlist":false,
        "request":{"request_id":"mine","requested_by_viewer":true,"following":true}}));
    let panel = tv.last("panel");
    assert_eq!(list(&panel["lines"]).len(),1);
    assert_eq!(panel["lines"][0]["label"],"Close");
    tv.choose(0);
    for listed in [true,false] {
        tv.show("grid","favorites");
        tv.reply("personalPage",json!({"items":[{"content_id":"first","type":"movie"}],"nextCursor":"more"}));
        tv.reply("personalPage",json!({"items":[{"content_id":"second","type":"movie"}]}));
        assert_eq!(tv.last("grid")["cards"][1]["id"],"second");
        tv.act("titleMenu",&[json!("second")]);
        if listed { tv.reply("personalLists",json!(true)); }
        for _ in 0..2 {
            let (id,Work::Silo{command,..}) = tv.work(|w| matches!(w,Work::Silo{command,..} if command["op"]=="membership")) else { unreachable!() };
            tv.f.reply(id,json!({"ok":command["list"]=="favorites" && listed}));
        }
        choose_label(&mut tv,if listed { "Remove from Favorites" } else { "Add to Favorites" });
        let (id,Work::Silo{command,..}) = tv.work(|w| matches!(w,Work::Silo{command,..} if command["op"]=="setMembership")) else { unreachable!() };
        assert_eq!(command["list"],"favorites");
        assert_eq!(command["id"],"second");
        assert_eq!(command["enabled"],!listed);
        tv.f.reply(id,json!({"ok":null}));
        tv.drain();
        assert!(!tv.queue.iter().any(|(_,w)| matches!(w,Work::Fetch {url,..} if url.contains("/watchlist"))));
    }
}
