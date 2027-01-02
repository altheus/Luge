use super::*;

#[test]
fn optional_request_lookup_failure_keeps_titles_and_retry_can_return_only_requests() {
    let mut tv = Tv::new();
    tv.app.bar();
    tv.answer("/requests/status",enabled());
    tv.show("grid","search");
    tv.act("gridType",&[json!("Same")]);
    tv.elapse(350);
    let saved = tv.f.saved.active().unwrap();
    for retry in [false,true] {
        if retry { tv.act("gridTab",&[json!("retry")]); }
        tv.answer("/catalog/search/capabilities",json!({}));
        if !retry { tv.answer("/images/capabilities",json!({})); }
        tv.reply("searchPeople",json!([]));
        tv.answer("/catalog/box-sets?",json!({"items":[]}));
        let read = tv.fetch("/requests/search?q=Same");
        if retry {
            tv.answer("/catalog?",json!({"items":[]}));
            tv.f.answer(read,200,json!({"results":[{"media_type":"movie","tmdb_id":8,"title":"Same"}]}));
            let page = tv.last("grid");
            assert_eq!(page["cards"][0]["open"],json!(["request","request:movie:8"]));
            assert_eq!(page["awaiting_search"],false);
            assert_eq!(page["more"],false);
        } else {
            tv.answer("/catalog?",json!({"items":[{"content_id":"here","type":"movie","title":"Same"}]}));
            tv.f.answer(read,503,json!({}));
            let page = tv.last("grid");
            assert_eq!(page["cards"][0]["id"],"here");
            assert_eq!(page["tabs"][0][0]["what"],"retry");
            assert!(text(&page["tabs"][0][0]["label"]).contains("Requests"));
        }
    }
    assert_eq!(tv.f.saved.active().unwrap(),saved);
}

#[test]
fn a_new_bar_check_invalidates_search_actions_even_after_detail_succeeds() {
    let mut tv = Tv::new();
    load(&mut tv,json!([]));
    tv.app.bar();
    tv.answer("/requests/status",enabled());
    tv.show("grid","search");
    tv.act("request",&[json!("request:movie:1")]);
    tv.answer("/requests/status",enabled());
    tv.answer("/requests/detail/",json!({"media_type":"movie","tmdb_id":1,"title":"One","request":{"requestable":true}}));
    let panel = tv.last("panel");
    assert_eq!(panel["lines"][0]["label"],"Request");
    let saved = tv.f.saved.active().unwrap();
    tv.app.bar();
    tv.answer("/requests/status",json!({"requests_enabled":true,"allowed":false,"state":"available"}));
    tv.choose(0);
    tv.drain();
    assert!(!tv.queue.iter().any(|(_,w)| matches!(w,Work::Fetch {method,..} if *method != "GET")));
    assert_eq!(tv.f.saved.active().unwrap(),saved);
}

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
fn own_request_hold_confirms_the_exact_record_and_never_targets_discover_cards() {
    let mut tv = Tv::new();
    load(&mut tv,json!([
        {"id":"pending/a","title":"One","media_type":"movie","tmdb_id":1,"state":"pending","outcome":"active"},
        {"id":"processing","title":"Two","media_type":"movie","tmdb_id":2,"state":"in_progress","outcome":"active"},
        {"id":"failed","title":"Three","media_type":"movie","tmdb_id":3,"state":"failed","outcome":"failed"}
    ]));
    tv.act("requestHold",&[json!("request:movie:1"),json!("failed")]);
    let frame = tv.last("rails");
    capture("request-list",&frame);
    let own = list(&frame["rows"][0]["cards"]);
    assert_eq!(own[1]["hold"]["args"],json!(["request:movie:1","pending/a"]));
    assert!(own[2]["hold"].is_null());
    assert_eq!(own[3]["hold"]["args"],json!(["request:movie:3","failed"]));
    assert!(frame["rows"][1]["cards"][0]["hold"].is_null());
    assert_eq!(tv.app.ui.current_panel(),0);
    tv.act("requestHold",&[json!("request:movie:1"),json!("pending/a")]);
    let menu = tv.last("panel");
    assert_eq!(menu["lines"][0]["label"],"Cancel Request");
    capture("request-card-hold",&menu);
    tv.choose(0);
    capture("request-card-confirm",&tv.last("panel"));
    tv.drain();
    assert!(!tv.queue.iter().any(|(_, work)| matches!(work,Work::Fetch {method,..} if *method != "GET")));
    tv.choose(1);
    tv.answer("/requests/pending%2Fa/cancel",json!({
        "id":"pending/a","title":"One","media_type":"movie","tmdb_id":1,"state":"cancelled","outcome":"cancelled"
    }));
    assert!(tv.last("rails")["rows"][0]["cards"][1]["hold"].is_null());
}

#[test]
fn failed_request_detail_retries_the_same_title_before_enabling_writes() {
    let mut tv = Tv::new();
    load(&mut tv,json!([]));
    tv.act("request",&[json!("request:movie:1")]);
    let request = tv.fetch("/requests/detail/movie/1");
    tv.f.answer(request,503,json!({}));
    let panel = tv.last("panel");
    assert_eq!(panel["lines"][0]["label"],"Retry");
    assert!(!list(&panel["lines"]).iter().any(|row| row["label"] == "Request"));
    tv.choose(0);
    tv.answer("/requests/detail/movie/1",json!({
        "title":"One","media_type":"movie","tmdb_id":1,"request":{"requestable":true}
    }));
    assert_eq!(tv.last("panel")["lines"][0]["label"],"Request");
}

#[test]
fn request_detail_offline_explains_how_to_recover() {
    let mut tv = Tv::new();
    load(&mut tv,json!([]));
    tv.act("request",&[json!("request:movie:1")]);
    let read = tv.fetch("/requests/detail/movie/1");
    tv.f.io.deliver(read,Reply::Http(None));
    tv.f.tasks.drain();
    let panel = tv.last("panel");
    assert_eq!(panel["text"],"Can't reach the server. Check your connection and try again.");
    assert_eq!(panel["lines"][0]["label"],"Retry");
}

#[test]
fn related_request_back_restores_the_parent_choice() {
    let mut tv = Tv::new();
    load(&mut tv,json!([]));
    tv.act("request",&[json!("request:movie:1")]);
    tv.answer("/requests/detail/movie/1",json!({
        "title":"One","media_type":"movie","tmdb_id":1,"request":{"requestable":true},
        "recommendations":[
            {"title":"One","media_type":"movie","tmdb_id":1},
            {"title":"Two","media_type":"movie","tmdb_id":2},
            {"title":"Invalid","media_type":"movie","tmdb_id":0}
        ]
    }));
    let parent = tv.last("panel");
    let at = list(&parent["lines"]).iter().position(|line| line["label"] == "Two").unwrap();
    assert!(!list(&parent["lines"]).iter().any(|line| line["label"] == "Invalid"));
    tv.choose(at);
    tv.answer("/requests/detail/movie/2",json!({"title":"Two","media_type":"movie","tmdb_id":2}));
    assert_eq!(tv.last("panel")["title"],"Two");
    tv.back();
    let restored = tv.last("panel");
    assert_eq!(restored["title"],"One");
    assert_eq!(restored["at"],at);
    assert_eq!(restored["reset"],true);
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
    tv.answer("/requests/detail/",json!({"title":"One","availability":"available","library_content_id":"new","media_type":"movie","tmdb_id":1}));
    tv.choose(0);
    assert_eq!(tv.last("go"),json!(["film","new"]));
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
    // The local follow survives the overlapping refresh. A failed
    // detail cannot authorize another write using that cached choice.
    assert!(tv.app.state.borrow().requests.follows("request:movie:1"));
    tv.act("request",&[json!("request:movie:1")]);
    let detail = tv.fetch("/requests/detail/");
    tv.f.answer(detail,503,json!({}));
    assert!(!tv.last("panel")["lines"].to_string().contains("Notify me"));
    tv.back();
    tv.act("request",&[json!("request:movie:1")]);
    tv.answer("/requests/detail/",json!({"title":"One","media_type":"movie","tmdb_id":1,
        "request":{"request_id":"other","requested_by_viewer":false,"following":true}}));
    let panel = tv.last("panel");
    assert_eq!(panel["lines"][0]["label"],"Notify me");
    assert_eq!(panel["lines"][0]["tick"],2);
}

#[test]
fn pending_and_denied_refresh_cannot_reopen_cached_requests() {
    for code in [200,403] {
        let mut tv = Tv::new();
        load(&mut tv,json!([]));
        tv.show("rails","requests");
        let probe = tv.fetch("/requests/status");
        tv.act("request",&[json!("request:movie:1")]);
        assert_eq!(tv.app.ui.current_panel(),0);
        tv.pages("");
        let viewer = tv.f.saved.active().unwrap();
        tv.f.answer(probe,code,json!({"requests_enabled":true,"allowed":false,"state":"available"}));
        assert_eq!(tv.last("rails")["rows"],json!([]));
        assert_eq!(tv.app.ui.current_panel(),0);
        tv.act("request",&[json!("request:movie:1")]);
        tv.drain();
        assert!(!tv.queue.iter().any(|(_,w)| matches!(w,Work::Fetch {url,..} if url.contains("/requests/detail/"))));
        assert_eq!(tv.f.saved.active().unwrap(),viewer);
    }
}

#[test]
fn search_permission_reply_cannot_follow_a_profile_or_child_change() {
    for child in [true,false] {
        let mut tv = Tv::new();
        tv.app.bar();
        let pending = tv.fetch("/requests/status");
        let mut next = viewer();
        next["profileIsChild"] = child.into();
        if !child { next["profileId"] = "two".into(); }
        tv.f.replace(next);
        tv.app.ui.forget();
        tv.app.forget();
        tv.app.bar();
        let saved = tv.f.saved.active().unwrap();
        tv.f.answer(pending,200,enabled());
        let page = tv.app.page().unwrap();
        assert!(tv.app.request_grant(&page).is_none());
        assert_eq!(tv.f.saved.active().unwrap(),saved);
    }
}

#[test]
fn search_detail_denial_never_dispatches_a_write_or_detail_read() {
    let mut tv = Tv::new();
    load(&mut tv,json!([]));
    tv.app.bar();
    tv.answer("/requests/status",enabled());
    tv.show("grid","search");
    tv.act("request",&[json!("request:movie:1")]);
    let probe = tv.fetch("/requests/status");
    tv.f.answer(probe,403,json!({}));
    tv.drain();
    assert_eq!(tv.app.ui.current_panel(),0);
    assert!(!tv.queue.iter().any(|(_,w)| matches!(w,Work::Fetch {url,method,..}
        if url.contains("/requests/detail/") || *method != "GET")));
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

#[test]
fn request_captions_distinguish_download_from_library_arrival() {
    for (state,status,outcome,label) in [
        ("approved","queued","active","Queued"),
        ("processing","downloading","active","Downloading"),
        ("processing","completed","active","Adding to library"),
        ("partially_available","completed","active","Partly in library"),
        ("available","completed","active","In library"),
        ("future","completed","failed","Failed"),
        ("","completed","","In library"),
    ] {
        let mut tv = Tv::new();
        load(&mut tv,json!([{"id":"r","media_type":"movie","tmdb_id":2,
            "title":"Two","state":state,"status":status,"outcome":outcome}]));
        assert_eq!(tv.last("rails")["rows"][0]["cards"][1]["meta"],label);
    }
}

#[test]
fn revoked_during_watchlist_or_remove_confirmation_prevents_writes() {
    for action in ["Add to Watchlist","Remove from Watchlist","Remove request"] {
        for grant in ["pending","denied","new","dispatch"] {
            let mut tv = Tv::new();
            load(&mut tv,json!([{"id":"r","media_type":"movie","tmdb_id":1,"title":"One","outcome":"failed"}]));
            tv.app.bar();
            tv.answer("/requests/status",enabled());
            tv.show("grid","search");
            tv.act("request",&[json!("request:movie:1")]);
            let mut status = enabled();
            status["remove_failed_supported"] = true.into();
            tv.answer("/requests/status",status);
            tv.answer("/requests/detail/",json!({"media_type":"movie","tmdb_id":1,"title":"One",
                "availability":"missing","in_watchlist":action == "Remove from Watchlist"}));
            choose_label(&mut tv,action);
            let confirmation = tv.app.ui.current_panel();
            assert_ne!(confirmation,0);
            if grant == "dispatch" { tv.app.ui.choose(confirmation,1); }
            tv.app.bar();
            match grant {
                "denied" => tv.answer("/requests/status",json!({"allowed":false})),
                "new" => tv.answer("/requests/status",enabled()),
                _ => {}
            }
            if grant != "dispatch" { tv.app.ui.choose(confirmation,1); }
            tv.drain();
            assert!(!tv.queue.iter().any(|(_,w)| matches!(w,Work::Fetch {method,..} if *method != "GET")),"{action} {grant}");
        }
    }
}

#[test]
fn revoked_or_unconfirmed_detail_cannot_offer_cached_side_effects() {
    for code in [403,503] {
        let mut tv = Tv::new();
        load(&mut tv,json!([{"id":"r","media_type":"movie","tmdb_id":1,"title":"One","outcome":"failed"}]));
        tv.act("request",&[json!("request:movie:1")]);
        let panel = tv.last("panel");
        assert!(!panel["lines"].to_string().contains("Remove request"));
        tv.answer("/requests/detail/",json!({"media_type":"movie","tmdb_id":1,"title":"One",
            "request":{"requested_by_viewer":false,"request_id":"other","following":false}}));
        assert!(tv.last("panel")["lines"].to_string().contains("Notify me"));
        tv.back();
        tv.act("request",&[json!("request:movie:1")]);
        let detail = tv.fetch("/requests/detail/");
        tv.f.answer(detail,code,json!({}));
        for panel in tv.pages("panel") {
            let lines = panel["lines"].to_string();
            assert!(!lines.contains("Notify me") && !lines.contains("Remove request"));
        }
    }
}

#[test]
fn watchlist_denial_retires_access_without_losing_library_membership() {
    for case in ["status","forbidden","during","after","outage"] {
        let mut tv = Tv::new();
        tv.app.bar();
        tv.answer("/requests/status",enabled());
        let viewer = tv.app.page().unwrap();
        assert!(tv.app.request_grant(&viewer).is_some());
        tv.show("grid","watchlist");
        let mut status = enabled();
        if case == "status" { status["allowed"] = false.into(); }
        tv.answer("/requests/status",status);
        let film = json!({"media_type":"movie","tmdb_id":8,"title":"Outside","availability":"missing"});
        if case != "status" {
            let read = tv.fetch("/watchlist/titles?");
            if case == "during" {
                tv.app.bar();
                tv.answer("/requests/status",json!({"allowed":false}));
            }
            if case == "forbidden" || case == "outage" {
                tv.f.answer(read,if case=="forbidden" {403} else {503},json!({}));
            } else {
                tv.f.answer(read,200,json!({"items":[film],"page":{"has_more":case=="during","next_cursor":"again"}}));
            }
            if case == "after" {
                tv.app.bar();
                tv.answer("/requests/status",json!({"allowed":false}));
                tv.app.bar();
                tv.answer("/requests/status",enabled());
            }
        }
        tv.drain();
        assert!(!tv.queue.iter().any(|(_,w)| matches!(w,Work::Fetch {url,..} if url.contains("/watchlist/titles?"))),"{case}");
        tv.reply("personalPage",json!({"items":[{"content_id":"real","type":"movie","title":"Here"}]}));
        let page = tv.last("grid");
        assert_eq!(list(&page["cards"]).len(),1,"{case}");
        assert_eq!(page["cards"][0]["id"],"real","{case}");
        assert_eq!(tv.app.request_grant(&viewer).is_some(),matches!(case,"after" | "outage"),"{case}");
    }
}

#[test]
fn request_write_refusal_invalidates_visible_actions_but_outages_do_not() {
    for code in [403,503] {
        let mut tv = Tv::new();
        tv.app.bar();
        tv.answer("/requests/status",enabled());
        load(&mut tv,json!([]));
        tv.act("request",&[json!("request:movie:1")]);
        tv.answer("/requests/detail/",json!({"title":"One","media_type":"movie","tmdb_id":1,"request":{"requestable":true}}));
        tv.choose(0);
        let write = tv.work(|w| matches!(w,Work::Fetch {method:"POST",url,..} if url.ends_with("/requests"))).0;
        tv.f.answer(write,code,json!({}));
        let page = tv.app.page().unwrap();
        assert_eq!(tv.app.request_grant(&page).is_none(),code==403);
        if code == 403 {
            assert_eq!(tv.app.ui.current_panel(),0);
            assert_eq!(tv.last("rails")["rows"],json!([]));
        }
    }
}

#[test]
fn renewal_rechecks_the_request_visit_and_grant_before_resending_remove() {
    for mode in ["same","denied","new grant","left"] {
        let mut tv = Tv::new();
        load(&mut tv,json!([{"id":"r","media_type":"movie","tmdb_id":1,"title":"One","outcome":"failed"}]));
        tv.act("request",&[json!("request:movie:1")]);
        tv.answer("/requests/detail/",json!({"media_type":"movie","tmdb_id":1,"title":"One","availability":"missing"}));
        choose_label(&mut tv,"Remove request");
        tv.choose(1);
        let id = tv.fetch("/requests/r");
        tv.f.answer(id,401,json!({}));
        let renewal = tv.native("renew");
        match mode {
            "left" => {
                tv.app.on_show("film");
                tv.app.ui.begin_page("film","a");
            }
            "denied" | "new grant" => {
                tv.app.bar();
                tv.answer("/requests/status",if mode=="denied" { json!({"allowed":false}) } else { enabled() });
            }
            _ => {}
        }
        tv.f.reply(renewal,json!({"ok":{"accessToken":"new","refreshToken":"replacement"}}));
        tv.drain();
        assert_eq!(tv.queue.iter().filter(|(_,w)| matches!(w,Work::Fetch {method,url,..}
            if *method=="DELETE" && url.ends_with("/requests/r"))).count(),usize::from(mode=="same"),"{mode}");
    }
}
