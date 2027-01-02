use super::*;
use crate::runtime::catalog::browse::{browse_prefs_key,read_browse_prefs,recent_searches};

fn search(tv: &mut Tv, query: &str, first: bool) -> u64 {
    tv.act("gridType",&[json!(query)]);
    tv.elapse(350);
    tv.answer("/catalog/search/capabilities",json!({}));
    let people = tv.native("searchPeople");
    if first { tv.answer("/images/capabilities",json!({})); }
    tv.answer("/catalog/box-sets?",json!({"items":[]}));
    people
}

fn movies() -> Value {
    json!({"items":[{"content_id":"hd","title":"Same","type":"movie"},{"content_id":"uhd","title":"Same","type":"movie"},
        {"content_id":"hd","title":"Same","type":"movie"}]})
}

#[test]
fn failed_replacement_search_never_offers_the_previous_titles() {
    let mut tv = Tv::new();
    tv.show("grid","search");
    let first = search(&mut tv,"Same",true);
    tv.f.reply(first,json!({"ok":[]}));
    tv.answer("/catalog?",movies());
    assert_eq!(list(&tv.last("grid")["cards"]).len(),2);

    tv.act("gridType",&[json!("Meridian")]);
    let editing = tv.last("grid");
    assert!(list(&editing["cards"]).is_empty());
    assert_eq!(editing["more"],false);
    tv.elapse(350);
    tv.answer("/catalog/search/capabilities",json!({}));
    let next = tv.native("searchPeople");
    tv.answer("/catalog/box-sets?",json!({"items":[]}));
    tv.f.reply(next,json!({"ok":[]}));
    let request = tv.fetch("/catalog?");
    tv.f.answer(request,503,json!({}));
    let failed = tv.last("grid");
    assert_eq!(failed["query"],"Meridian");
    assert!(list(&failed["cards"]).is_empty(),"a failed query left old titles selectable");
    assert!(!text(&failed["error"]).is_empty());
    assert_eq!(failed["awaiting_search"],false);
    assert_eq!(failed["busy"],false);
    tv.app.on_show("film");
    tv.show("grid","search");
    assert!(!text(&tv.last("grid")["error"]).is_empty());
    tv.act("gridRetry",&[]);
    tv.answer("/catalog/search/capabilities",json!({}));
    let retry = tv.native("searchPeople");
    tv.f.reply(retry,json!({"ok":[]}));
    tv.answer("/catalog/box-sets?",json!({"items":[]}));
    tv.answer("/catalog?",json!({"items":[{"content_id":"b","title":"Meridian","type":"movie"}]}));
    assert_eq!(tv.last("grid")["cards"][0]["id"],"b");
    tv.elapse(5000); // Earlier result must not write after the edit.
    assert!(recent_searches(&tv.f.saved.store.borrow(),&viewer()).is_empty());
    tv.elapse(5000);
    tv.act("gridType",&[json!("")]);
    tv.elapse(350);
    let cleared = tv.last("grid");
    assert_eq!(cleared["cards"],json!([]));
    assert_eq!(cleared["words"][0],"Meridian");
}

#[test]
fn request_search_discards_old_cards_and_late_results_and_retries_the_trimmed_query() {
    let mut tv = Tv::new();
    tv.show("grid","requestsearch");
    let results = json!({"results":[{"title":"One","media_type":"movie","tmdb_id":1}]});
    tv.act("gridType",&[json!("One")]);
    tv.elapse(350);
    tv.answer("/requests/search?q=One",results.clone());
    assert_eq!(tv.last("grid")["cards"][0]["open"][1],"request:movie:1");
    tv.act("gridType",&[json!("Two")]);
    assert_eq!(tv.last("grid")["cards"],json!([]));
    tv.elapse(350);
    let late = tv.fetch("/requests/search?q=Two");
    tv.act("gridType",&[json!("  Amélie + A&B  ")]);
    tv.elapse(350);
    let path = "/requests/search?q=Am%C3%A9lie+%2B+A%26B";
    let failed = tv.fetch(path);
    tv.f.answer(failed,503,json!({}));
    tv.f.answer(late,200,results);
    assert_eq!(tv.last("grid")["cards"],json!([]));
    tv.act("gridRetry",&[]);
    tv.answer(path,json!({"results":[{"title":"Amélie","media_type":"movie","tmdb_id":2}]}));
    assert_eq!(tv.last("grid")["cards"][0]["open"][1],"request:movie:2");
}

#[test]
fn failed_search_refresh_releases_script_rest_and_keeps_the_grid() {
    use crate::{core::Core, pages::App, view::Message};
    let mut tv = Tv::new();
    let now = std::time::Instant::now();
    let mut app = App::new(Core::fixture());
    let search = ("grid".to_owned(), "search".to_owned());
    tv.show("grid","search");
    app.take(Message::Go(search.clone()), now);
    tv.act("gridType",&[json!("First")]);
    let page = Message::read("grid","search".into(),&tv.last("grid").to_string()).unwrap();
    app.take(page, now);
    assert!(app.waiting());
    app.take(Message::Failed(("grid".into(), "other".into()), "Failed".into()), now);
    assert!(app.waiting());
    app.take(Message::Failed(search, "Failed".into()), now);
    assert!(!app.waiting());
    assert!(app.there());
}

#[test]
fn script_rest_waits_from_typing_until_replacement_results_arrive() {
    use crate::{core::Core, pages::App, view::Message};
    let mut tv = Tv::new();
    let now = std::time::Instant::now();
    let mut app = App::new(Core::fixture());
    let paint = |app: &mut App, tv: &Tv| {
        app.take(Message::read("grid","search".into(),&tv.last("grid").to_string()).unwrap(), now);
    };
    tv.show("grid","search");
    app.take(Message::Go(("grid".into(),"search".into())), now);
    let people = search(&mut tv,"Same",true);
    tv.f.reply(people,json!({"ok":[]}));
    tv.answer("/catalog?",movies());
    paint(&mut app, &tv);
    assert!(!app.waiting());
    tv.act("gridType",&[json!("Another")]);
    paint(&mut app, &tv);
    assert!(app.waiting(), "debounce is still pending");
    tv.elapse(350);
    tv.answer("/catalog/search/capabilities",json!({}));
    let people = tv.native("searchPeople");
    paint(&mut app, &tv);
    assert!(app.waiting(), "the replacement request is in flight");
    tv.f.reply(people,json!({"ok":[]}));
    tv.answer("/catalog/box-sets?",json!({"items":[]}));
    tv.answer("/catalog?",json!({"items":[]}));
    paint(&mut app, &tv);
    assert!(!app.waiting());
}

#[test]
fn profile_language_changes_search_controls_but_never_results_or_selection_ids() {
    let mut tv = Tv::new();
    let ui = &tv.app.ui;
    ui.load_resolution(&ui.session().unwrap());
    tv.f.tasks.drain();
    let (id, work) = tv.f.fetch();
    assert!(matches!(work, Work::Fetch {method:"GET", url,..} if url.ends_with("&keys=ui.app_language")));
    tv.f.answer(id,200,json!({"items":[{"key":"ui.app_language","value":"de-DE"}]}));
    tv.show("grid","search");
    let people = search(&mut tv,"People",true);
    tv.answer("/catalog?",json!({"items":[{"content_id":"p","title":"People","type":"movie"}]}));
    tv.f.reply(people,json!({"ok":[{"id":"a","name":"Titles"}]}));
    let titles = tv.last("grid");
    assert_eq!(titles["title"],"Suche");
    assert_eq!(titles["tabs"][0][0]["label"],"Titel  1");
    assert_eq!(titles["tabs"][0][1]["label"],"Personen  1");
    assert_eq!(titles["tabs"][0][1]["what"],"people");
    assert_eq!(titles["cards"][0]["title"],"People");
    tv.act("gridTab",&[json!("people")]);
    let rows = tv.last("grid");
    assert_eq!(rows["note"],"Personen");
    assert_eq!(rows["cards"][0]["title"],"Titles");
    assert_eq!(rows["cards"][0]["open"],json!(["grid","person:a"]));
    let next = search(&mut tv,"Absent",false);
    tv.answer("/catalog?",json!({"items":[]}));
    tv.f.reply(next,json!({"ok":[]}));
    let none = tv.last("grid");
    assert_eq!(none["empty"],json!(["Keine Ergebnisse","Versuche es mit einem anderen Suchbegriff"]));
    assert_eq!(none["query"],"Absent");
}

#[test]
fn global_search_shows_distinct_ids_before_people_and_preserves_people_ids() {
    let mut tv = Tv::new();
    tv.show("grid","search");
    let people = search(&mut tv,"Same",true);
    tv.answer("/catalog?",movies());
    let first = tv.last("grid");
    assert_eq!(list(&first["cards"]).len(),2);
    assert_eq!(first["cards"][1]["open"],json!(["film","uhd"]));
    assert!(first["cards"][0].get("hero").is_none());
    tv.f.reply(people,json!({"ok":[{"id":"p:3","name":"Sam"}]}));
    let titles = tv.last("grid");
    assert_eq!(titles["tabs"][0][1]["label"],"People  1");
    assert_eq!(titles["cards"][0]["id"],"hd");
    tv.act("gridTab",&[json!("people")]);
    let people = tv.last("grid");
    assert_eq!(people["cards"][0]["open"],json!(["grid","person:p:3"]));
    assert!(people["cards"][0].get("hold").is_none());
    tv.act("gridTab",&[json!("titles")]);
    assert_eq!(tv.last("grid")["cards"][0]["id"],"hd");
    tv.elapse(5000);
    assert_eq!(recent_searches(&tv.f.saved.store.borrow(),&viewer()),["Same"]);
}

#[test]
fn search_continues_the_same_query_without_repeating_boxes_or_losing_late_people() {
    let mut tv = Tv::new();
    tv.show("grid","search");
    tv.act("gridType",&[json!(" Amélie + A&B ")]);
    tv.elapse(350);
    tv.answer("/catalog/search/capabilities",json!({"video_with_episodes_scope":true}));
    let people = tv.native("searchPeople");
    tv.answer("/images/capabilities",json!({}));
    tv.answer("/catalog/box-sets?q=Am%C3%A9lie+%2B+A%26B",json!({"items":[{"id":"s","library_id":"4","title":"Set"}]}));
    let path = "/catalog?type=video_with_episodes&source=query&q=Am%C3%A9lie+%2B+A%26B&limit=100&skip_total=true";
    let items: Vec<_> = (0..100).map(|id| json!({"content_id":id.to_string(),"type":"movie","title":"Same"})).collect();
    tv.answer(path,json!({"items":items,"page":{"has_more":true,"next_cursor":"x+/="}}));
    assert_eq!(tv.last("grid")["more"],true);
    tv.act("gridMore",&[]);
    tv.f.reply(people,json!({"ok":[{"id":"p","name":"Amélie"}]}));
    tv.answer(&format!("{path}&cursor=x%2B%2F%3D"),json!({"items":[{"content_id":"99"},{"content_id":"100"}]}));
    let frame = tv.last("grid");
    assert_eq!(frame["more"],false);
    assert_eq!(frame["tabs"][0][1]["label"],"People  1");
    assert_eq!(list(&frame["cards"]).len(),102);
    assert_eq!(frame["cards"][0]["id"],"box:4:s");
    for i in 0..101 { assert_eq!(frame["cards"][i+1]["id"],i.to_string()); }
}

#[test]
fn search_restarts_an_expired_cursor_and_ignores_a_page_after_edit() {
    let mut tv = Tv::new();
    tv.show("grid","search");
    let people = search(&mut tv,"Same",true);
    tv.f.reply(people,json!({"ok":[]}));
    let mut page = movies();
    page["page"] = json!({"has_more":true,"next_cursor":"opaque"});
    tv.answer("/catalog?",page.clone());
    tv.act("gridMore",&[]);
    let old = tv.fetch("/catalog?");
    tv.f.answer(old,400,json!({"code":"invalid_cursor"}));
    assert_eq!(tv.last("grid")["cards"],json!([]));
    tv.answer("/catalog/search/capabilities",json!({}));
    tv.reply("searchPeople",json!([]));
    tv.answer("/catalog/box-sets?",json!({"items":[]}));
    tv.answer("/catalog?",page);
    tv.act("gridMore",&[]);
    let late = tv.fetch("/catalog?");
    tv.act("gridType",&[json!("Other")]);
    tv.f.answer(late,200,movies());
    assert_eq!(tv.last("grid")["cards"],json!([]));
}

#[test]
fn missing_search_capabilities_offer_retry_while_unsupported_episodes_are_complete() {
    for failed in [false,true] {
        let mut tv = Tv::new();
        tv.show("grid","search");
        tv.act("gridType",&[json!("Only")]);
        tv.elapse(350);
        let caps = tv.fetch("/catalog/search/capabilities");
        tv.f.answer(caps,if failed { 503 } else { 200 },json!({"people_media_scope":true,"video_with_episodes_scope":false}));
        let (people,Work::Silo{command,..}) = tv.work(|w| matches!(w,Work::Silo{command,..} if command["op"] == "searchPeople")) else { unreachable!() };
        assert_eq!(command["scope"].as_str(),(!failed).then_some("video"));
        tv.f.reply(people,json!({"ok":[]}));
        tv.answer("/images/capabilities",json!({}));
        tv.answer("/catalog/box-sets?",json!({"items":[]}));
        tv.answer("/catalog?type=video&",json!({"items":[]}));
        let frame = tv.last("grid");
        if !failed {
            assert_eq!(frame["empty"][0],"No matches");
            assert_eq!(frame["error"],"");
            continue
        }
        assert!(text(&frame["error"]).contains("Episodes"));
        assert_eq!(frame["empty"][0],"");
        tv.act("gridRetry",&[]);
        tv.answer("/catalog/search/capabilities",json!({"video_with_episodes_scope":true}));
        tv.reply("searchPeople",json!([]));
        tv.answer("/catalog/box-sets?",json!({"items":[]}));
        tv.answer("/catalog?type=video_with_episodes&",json!({"items":[{"content_id":"episode","type":"episode","title":"Only"}]}));
        assert_eq!(tv.last("grid")["cards"][0]["id"],"episode");
    }
}

#[test]
fn partial_search_preserves_hits_exposes_retry_and_accepts_late_boxes_only_for_this_query() {
    let mut tv = Tv::new();
    tv.show("grid","search");
    tv.act("gridType",&[json!("Same")]);
    tv.elapse(350);
    tv.answer("/catalog/search/capabilities",json!({}));
    tv.answer("/images/capabilities",json!({}));
    let people = tv.native("searchPeople");
    let sets = tv.fetch("/catalog/box-sets?");
    tv.answer("/catalog?",movies());
    let partial = tv.last("grid");
    assert_eq!(partial["cards"][0]["id"],"hd");
    assert!(text(&partial["note"]).contains("Loading"));
    tv.f.reply(people,json!({"error":{"status":503}}));
    tv.f.answer(sets,503,json!({}));
    let retry = tv.last("grid");
    assert_eq!(retry["tabs"][0][0]["what"],"retry");
    assert!(text(&retry["tabs"][0][0]["label"]).contains("People"));
    assert!(text(&retry["tabs"][0][0]["label"]).contains("Box sets"));
    assert_eq!(retry["cards"][1]["id"],"uhd");
    tv.act("gridTab",&[json!("retry")]);
    tv.answer("/catalog/search/capabilities",json!({}));
    tv.reply("searchPeople",json!([]));
    tv.answer("/catalog?",movies());
    let boxes = json!({"items":[{"id":"s","library_id":"4","title":"Set"}]});
    tv.answer("/catalog/box-sets?",boxes.clone());
    let all = tv.last("grid");
    assert_eq!(all["cards"][0]["id"],"box:4:s");
    assert_eq!(all["tabs"],json!([]));
    tv.act("gridType",&[json!("Second")]);
    tv.elapse(350);
    tv.answer("/catalog/search/capabilities",json!({}));
    tv.reply("searchPeople",json!([{"id":"one","name":"One"}]));
    let req = tv.fetch("/catalog?");
    tv.f.answer(req,503,json!({}));
    let result = tv.last("grid");
    assert_eq!(result["cards"][0]["id"],"person:one");
    assert!(text(&result["tabs"][0][0]["label"]).contains("Titles"));
    tv.act("gridType",&[json!("Third")]);
    tv.answer("/catalog/box-sets?",boxes);
    assert_eq!(tv.last("grid")["cards"],json!([]));
}

#[test]
fn filter_panel_keeps_static_choices_during_failure_and_refreshes_only_the_same_panel() {
    let mut tv = Tv::new();
    tv.show("grid","browse:movies:4");
    tv.reply("libraries",json!([{"id":4,"type":"mixed"}]));
    tv.answer("/images/capabilities",json!({}));
    tv.answer("/catalog?",movies());
    tv.act("gridPill",&[json!("filter")]);
    let loading = tv.last("panel");
    assert_eq!(loading["lines"][1]["label"],"Watch Status");
    assert!(text(&loading["lines"][8]["label"]).contains("Loading"));
    let req = tv.fetch("/catalog/filters");
    tv.f.answer(req,503,json!({}));
    let failed = tv.last("panel");
    assert!(text(&failed["lines"][8]["label"]).contains("Retry"));
    tv.choose(8);
    tv.choose(1);
    let inside = tv.app.ui.current_panel();
    tv.answer("/catalog/filters",json!({"genres":["Comedy"]}));
    assert_eq!(tv.app.ui.current_panel(),inside);
    tv.choose(0);
    tv.back();
    let recovered = tv.last("panel");
    assert_eq!(recovered["lines"][0]["label"],"Genre");
    assert_eq!(recovered["lines"][2]["value"],"Unwatched");
}

#[test]
fn people_only_search_waits_for_names_and_drops_the_old_reply() {
    let mut tv = Tv::new();
    tv.show("grid","search");
    let late = search(&mut tv,"First",true);
    tv.answer("/catalog?",movies());
    let current = search(&mut tv,"Second",false);
    tv.answer("/catalog?",json!({"items":[]}));
    tv.f.reply(current,json!({"ok":[{"id":"2","name":"Second"}]}));
    tv.f.reply(late,json!({"ok":[{"id":"1","name":"First"}]}));
    let found = tv.last("grid");
    assert_eq!(found["cards"][0]["id"],"person:2");
    assert_eq!(found["note"],"People");
    assert_eq!(found["tabs"],json!([]));
    assert_eq!(found["empty"],json!(["",""]));
    tv.elapse(5000);
    tv.elapse(5000);
    assert_eq!(recent_searches(&tv.f.saved.store.borrow(),&viewer()),["Second"]);
}

#[test]
fn stale_search_cannot_draw_and_a_waiting_write_cannot_repopulate_cleared_history() {
    let mut tv = Tv::new();
    tv.show("grid","search");
    let people = search(&mut tv,"Same",true);
    tv.f.reply(people,json!({"error":{"status":404}}));
    tv.answer("/catalog?",movies());
    tv.act("gridClearWords",&[]);
    tv.elapse(5000);
    assert!(recent_searches(&tv.f.saved.store.borrow(),&viewer()).is_empty());
    let _ = search(&mut tv,"New",false);
    let old = tv.fetch("/catalog?");
    tv.switch();
    tv.show("grid","search");
    tv.f.answer(old,200,movies());
    assert_eq!(tv.last("grid")["query"],"");
    tv.drain();
    assert!(!tv.queue.iter().any(|(_,w)| matches!(w,Work::Timer(d) if d.as_secs() == 5)));
}

#[test]
fn same_id_in_a_library_and_search_keeps_the_selected_copy_on_back() {
    let mut tv = Tv::new();
    tv.show("grid","browse:movies:4");
    tv.reply("libraries",json!([{"id":4,"type":"mixed"}]));
    tv.answer("/images/capabilities",json!({}));
    let mut page = movies();
    page["page"] = json!({"has_more":true,"next_cursor":"opaque"});
    tv.answer("/catalog?",page);
    tv.show("grid","search");
    tv.act("gridType",&[json!("Same")]);
    tv.elapse(350);
    tv.answer("/catalog/search/capabilities",json!({}));
    tv.reply("searchPeople",json!([]));
    tv.answer("/catalog/box-sets?",json!({"items":[]}));
    tv.answer("/catalog?",movies());
    let cards = tv.app.ui.cards(&tv.app.ui.session().unwrap()).unwrap();
    assert!(cards.borrow().latest("hd").unwrap().unwrap().get("LibraryId").is_none());
    let search = tv.last("grid");
    let card = serde_json::from_value(search["cards"][0].clone()).unwrap();
    assert!(matches!(crate::pages::Did::card(&card), crate::pages::Did::Title(_, None, Some(_))));
    tv.show("grid","browse:movies:4");
    let mut refreshed = movies();
    refreshed["page"] = json!({"has_more":true,"next_cursor":"fresh"});
    tv.answer("/catalog?",refreshed);
    assert_eq!(cards.borrow().latest("hd").unwrap().unwrap()["LibraryId"],"4");
    tv.act("gridMore",&[]);
    tv.answer("/catalog?",json!({"items":[{"content_id":"uhd"},{"content_id":"third"}]}));
    let frame = tv.last("grid");
    assert_eq!(list(&frame["cards"]).len(),3);
    assert_eq!(frame["more"],false);
}

#[test]
fn browse_retries_skips_duplicate_pages_and_refreshes_membership_and_sort() {
    let mut tv = Tv::new();
    tv.show("grid","browse:movies:4");
    tv.reply("libraries",json!([{"id":4,"type":"mixed"}]));
    tv.answer("/images/capabilities",json!({}));
    let page = |id:&str,cursor:&str| json!({"items":[{"content_id":id}],"page":{"has_more":true,"next_cursor":cursor}});
    tv.answer("/catalog?",page("old","two"));
    tv.act("gridMore",&[]);
    let req = tv.work(|w| matches!(w,Work::Fetch { url,.. } if url.contains("cursor=two"))).0;
    tv.f.answer(req,503,json!({}));
    let frame = tv.last("grid");
    assert_eq!(frame["cards"][0]["id"],"old");
    assert_eq!(frame["more"],true);
    tv.act("gridMore",&[]);
    let retry = tv.work(|w| matches!(w,Work::Fetch { url,.. } if url.contains("cursor=two"))).0;
    tv.f.answer(retry,200,page("old","three"));
    let third = tv.work(|w| matches!(w,Work::Fetch { url,.. } if url.contains("cursor=three"))).0;
    tv.f.answer(third,200,page("next","four"));
    assert_eq!(list(&tv.last("grid")["cards"]).len(),2);
    tv.act("gridMore",&[]);
    let rejected = tv.fetch("/catalog?");
    tv.f.answer(rejected,400,json!({"code":"invalid_cursor"}));
    assert_eq!(tv.last("grid")["cards"],json!([]));
    tv.answer("/catalog?",page("changed","new"));
    open_film(&mut tv);
    tv.show("grid","browse:movies:4");
    assert_eq!(tv.last("grid")["cards"],json!([]));
    tv.answer("/catalog?",page("returned","last"));
    tv.act("gridMore",&[]);
    let late = tv.fetch("/catalog?");
    tv.act("gridPill",&[json!("sort")]);
    tv.choose(0);
    tv.answer("/catalog?",page("sorted","s"));
    tv.f.answer(late,200,page("wrong","z"));
    let frame = tv.last("grid");
    assert_eq!(list(&frame["cards"]).len(),1);
    assert_eq!(frame["cards"][0]["id"],"sorted");
}

#[test]
fn search_scope_retires_broad_results_and_scopes_the_next_request() {
    let mut tv = Tv::new();
    tv.show("grid", "search");
    let old_people = search(&mut tv, "Same", true);
    let old_titles = tv.fetch("/catalog?");
    tv.act("gridPill", &[json!("search-type")]);
    let choices = tv.last("panel");
    assert_eq!(choices["lines"][0]["tick"],4);
    assert_eq!(choices["lines"][2]["tick"],3);
    tv.choose(2);
    tv.elapse(350);
    tv.answer("/catalog/search/capabilities", json!({"people_media_scope":true}));
    let (people, Work::Silo { command, .. }) = tv.work(|w| matches!(w, Work::Silo { command, .. } if command["op"] == "searchPeople"))
        else { panic!("expected people search") };
    assert_eq!(command["scope"], "series");
    tv.f.reply(old_people, json!({"ok":[{"id":"stale","name":"Earlier"}]}));
    tv.f.answer(old_titles, 200, movies());
    assert!(list(&tv.last("grid")["cards"]).is_empty());
    let (titles, Work::Fetch { url, .. }) = tv.work(|w| matches!(w, Work::Fetch { url, .. } if url.contains("/catalog?")))
        else { panic!("expected title search") };
    assert!(url.contains("type=series&"));
    tv.f.reply(people, json!({"ok":[]}));
    tv.f.answer(titles, 200, json!({"items":[
        {"content_id":"show","type":"series","title":"The Harbour"},
        {"content_id":"film","type":"movie","title":"The Crossing"}
    ]}));
    assert_eq!(list(&tv.last("grid")["cards"]).iter().map(|row| text(&row["id"])).collect::<Vec<_>>(), ["show"]);
}

#[test]
fn box_set_continue_uses_the_first_unfinished_movie_in_server_order() {
    let mut tv = Tv::new();
    tv.show("grid", "boxset:4:10:Synthetic collection");
    tv.answer("/catalog/box-sets/10", json!({
        "id":"10","library_id":"4","title":"Synthetic collection","items":[
            {"type":"movie","content_id":"z","title":"A","user_state":{"played":true}},
            {"type":"movie","content_id":"m","title":"Z","user_state":{"played":false}},
            {"type":"movie","content_id":"a","title":"B","user_state":{"played":false}}
        ]
    }));
    let frame = tv.last("grid");
    assert_eq!(frame["pills"][0]["what"], "box-play");
    assert_eq!(frame["pills"][0]["label"], "Continue");
    assert_eq!(frame["pills"][0]["dim"], "Z");
    tv.act("gridPill", &[json!("box-play")]);
    let (_, Work::Silo { command, .. }) = tv.work(|work| matches!(work,
        Work::Silo { command, .. } if command["op"] == "catalogItem")) else { panic!() };
    assert_eq!(command["id"], "m");
    assert_eq!(command["library"], "4");
}

#[test]
fn empty_library_can_clear_its_filters_without_entering_the_picker() {
    let mut tv = Tv::new();
    tv.show("grid","browse:movies:4");
    tv.reply("libraries",json!([{"id":4,"type":"mixed"}]));
    tv.answer("/images/capabilities",json!({}));
    tv.answer("/catalog?",movies());
    tv.answer("/catalog/filters",json!({"genres":["Comedy","Drama"]}));
    tv.answer("/capabilities/ratings",json!({"sources":[]}));
    tv.act("gridPill",&[json!("filter")]);
    tv.choose(0);
    tv.choose(0);
    assert_eq!(tv.last("panel")["lines"][0]["label"],"Clear");
    tv.choose(0);
    tv.choose(1);
    tv.back();
    tv.back();
    tv.answer("/catalog/query",json!({"items":[]}));
    let frame = tv.last("grid");
    assert_eq!(frame["pills"][2]["what"], "clear-filters");
    tv.act("gridPill",&[json!("clear-filters")]);
    tv.answer("/catalog?",movies());
    let frame = tv.last("grid");
    assert_eq!(list(&frame["cards"]).len(), 2);
    assert!(!list(&frame["pills"]).iter().any(|row| row["what"] == "clear-filters"));
}

#[test]
fn library_sort_filter_and_letter_keep_wire_types_and_only_save_scoped_choices() {
    let mut tv = Tv::new();
    tv.show("grid","browse:movies:4");
    tv.reply("libraries",json!([{"id":4,"type":"mixed"}]));
    tv.answer("/images/capabilities",json!({}));
    tv.answer("/catalog?",movies());
    tv.answer("/catalog/filters",json!({}));
    tv.answer("/capabilities/ratings",json!({"sources":[]}));
    tv.act("gridPill",&[json!("sort")]);
    tv.choose(0);
    tv.answer("/catalog?",movies());
    tv.act("gridPill",&[json!("filter")]);
    tv.choose(1); // Watch Status, after Decade
    tv.choose(0); // Unwatched
    tv.back();
    tv.back();
    let (_,Work::Fetch { method,body,.. }) = tv.work(|w| matches!(w,Work::Fetch { url,.. } if url.ends_with("/catalog/query")))
        else { panic!("expected query") };
    assert_eq!(method,"POST");
    let body: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(body["groups"][0]["rules"][0]["value"],false);
    assert_eq!(body["order"],"desc");
    tv.act("gridLetter",&[json!("2")]);
    let frame = tv.last("grid");
    assert_eq!(frame["letter"],2);
    assert_eq!(frame["letters"][2],"A");
    let key = browse_prefs_key(&viewer(),"4",Some("Movie"));
    let saved = read_browse_prefs(&tv.f.saved.store.borrow(),key.as_deref()).unwrap();
    assert_eq!(saved["filters"]["watch_status"],json!(["unwatched"]));
    assert!(saved.get("letter").is_none());
}

#[test]
fn filmography_failed_overlapping_tabs_restore_the_displayed_cursor() {
    let mut tv = Tv::new();
    tv.show("grid","person:p:9");
    tv.reply("person",json!({"name":"A Person","bio":"  Short bio  ","birthplace":"Here"}));
    tv.reply("filmography",json!({"items":[{"type":"movie","content_id":"a","year":1991}],"nextCursor":"keep"}));
    for n in [12,7,5] { tv.reply("filmographyCount",json!(n)); }
    let frame = tv.last("grid");
    assert_eq!(frame["person"]["bio"],"Short bio");
    assert_eq!(frame["cards"][0]["meta"],"1991");
    assert_eq!(frame["tabs"][0][2]["what"],"series");
    tv.act("gridTab",&[json!("movie")]);
    let late = tv.native("filmography");
    tv.act("gridTab",&[json!("title")]);
    let failed = tv.native("filmography");
    tv.f.reply(failed,json!({"error":{"status":503}}));
    tv.f.reply(late,json!({"ok":{"items":[]}}));
    let frame = tv.last("grid");
    assert_eq!(frame["tabs"][0][0]["on"],true);
    assert_eq!(frame["tabs"][1][0]["on"],true);
    assert_eq!(frame["cards"][0]["id"],"a");
    tv.act("gridMore",&[]);
    let (_,Work::Silo { command,.. }) = tv.work(|w| matches!(w,Work::Silo { .. })) else { panic!("expected filmography") };
    assert_eq!(command["cursor"],"keep");
    assert_eq!(command["id"],"p:9");
}

#[test]
fn missing_explicit_library_never_broadens_a_collection_read() {
    for source in ["user_collection","library_collection"] {
        let mut tv = Tv::new();
        tv.show("grid",&format!("collection:{source}:4:c:Weekend"));
        tv.reply("libraries",json!([{"id":7,"type":"mixed"}]));
        tv.drain();
        assert!(matches!(tv.app.ui.take(),Some(Effect::Failed(..))));
        assert!(!tv.queue.iter().any(|(_,w)| matches!(w,Work::Fetch { .. })));
    }
}

#[test]
fn personal_and_library_collections_filter_page_reset_and_reload_effective_order() {
    for (kind,library) in [("user_collection",""),("library_collection","4")] {
        let mut tv = Tv::new();
        let id = format!("collection:{kind}:{library}:c:Weekend");
        tv.show("grid",&id);
        if !library.is_empty() { tv.reply("libraries",json!([{"id":4,"type":"mixed"}])); }
        tv.answer("/images/capabilities",json!({}));
        let scope = format!("source={kind}&collection_id=c{}",if library.is_empty() { "" } else { "&library_id=4" });
        let path = format!("/catalog?{scope}&limit=100&skip_total=true");
        tv.answer(&path,movies());
        tv.answer(&format!("/catalog/filters?{scope}"),json!({}));
        tv.answer("/capabilities/ratings",json!({"sources":[]}));
        assert_eq!(tv.last("grid")["pills"][1]["what"],"filter");
        tv.act("gridPill",&[json!("filter")]);
        tv.choose(1);
        tv.choose(0);
        tv.back();
        tv.back();
        for n in 0..2 {
            if n == 1 { tv.act("gridMore",&[]); }
            let (req,Work::Fetch { method,body,.. }) = tv.work(|w| matches!(w,Work::Fetch { url,.. } if url.ends_with("/catalog/query")))
                else { panic!("expected query") };
            assert_eq!(method,"POST");
            let body: Value = serde_json::from_str(&body).unwrap();
            assert_eq!(body["source"],kind);
            assert_eq!(body["skip_total"],true);
            assert_eq!(body["collection_id"],"c");
            assert_eq!(body["library_id"].as_str(),(!library.is_empty()).then_some(library));
            assert_eq!(body["groups"][0]["rules"][0]["value"],false);
            assert_eq!(body["match"],"all");
            assert!(body.get("sort").is_none());
            assert_eq!(body["cursor"].as_str(),(n == 1).then_some("next"));
            let mut answer = json!({"items":[{"content_id":format!("u{n}"),"title":"Unwatched"}]});
            if n == 0 { answer["page"] = json!({"has_more":true,"next_cursor":"next"}); }
            tv.f.answer(req,200,answer);
        }
        let filtered = tv.last("grid");
        assert_eq!(filtered["cards"][0]["id"],"u0");
        assert_eq!(filtered["cards"][1]["id"],"u1");
        tv.act("gridPill",&[json!("filter")]);
        tv.choose(6);
        tv.back();
        tv.answer(&path,movies());
        assert_eq!(tv.last("grid")["cards"][0]["id"],"hd");
        tv.act("gridPill",&[json!("sort")]);
        tv.choose(1);
        tv.answer("/collections/capabilities",json!({"allowed":false}));
        tv.drain();
        assert!(!tv.queue.iter().any(|(_,w)| matches!(w,Work::Fetch{url,..} if url.contains("sort-preference"))));
        tv.act("gridPill",&[json!("sort")]);
        tv.choose(1);
        tv.answer("/collections/capabilities",json!({"allowed":true,"collection_sort_preferences":true,"sort_preference_kinds":["user","library"]}));
        tv.answer("/collections/sort-preference",json!({}));
        let sorted = json!({"items":[{"content_id":"fresh"}],"effective_sort":{"field":"title","order":"desc"}});
        tv.answer(&path,sorted.clone());
        assert!(text(&tv.last("grid")["pills"][0]["label"]).contains("Title"));
        open_film(&mut tv);
        tv.show("grid",&id);
        assert_eq!(tv.last("grid")["cards"],json!([]));
        tv.answer(&path,sorted);
        assert_eq!(tv.last("grid")["cards"][0]["id"],"fresh");
    }
}

#[test]
fn section_keeps_the_card_library_and_colons_in_titles() {
    let mut tv = Tv::new();
    tv.show("grid","section::latest:7:West: New");
    tv.answer("/images/capabilities",json!({}));
    tv.answer("/catalog?source=section",movies());
    let grid = tv.last("grid");
    assert_eq!(grid["title"],"West: New");
    assert_eq!(grid["note"],"2 items");
    let cards = tv.app.ui.cards(&tv.app.ui.session().unwrap()).unwrap();
    assert_eq!(cards.borrow().latest("uhd").unwrap().unwrap()["LibraryId"],"7");
}

#[test]
fn saved_list_sort_labels_are_distinct_with_or_without_library_sorting() {
    for source in ["favorites", "watchlist"] {
        let mut tv = Tv::new();
        tv.show("grid",source);
        if source == "watchlist" { tv.answer("/requests/status",json!({})); }
        tv.reply("personalPage",json!({"items":[{"content_id":"m","type":"movie","title":"One"}]}));
        for advanced in [false,true] {
            if advanced {
                tv.answer("/catalog/filters",json!({"genres":["Drama"]}));
                tv.answer("/capabilities/ratings",json!({"sources":[]}));
            }
            tv.act("gridPill",&[json!("sort")]);
            let frame = tv.last("panel");
            let mut labels = std::collections::HashSet::new();
            for row in list(&frame["lines"]) {
                let name = text(&row["label"]);
                assert!(labels.insert(name.to_lowercase()), "{source}: duplicate sort label {name}");
                assert!(matches!(row["tick"].as_u64(), Some(3 | 4)));
            }
            assert!(labels.contains("recently saved"));
            assert_eq!(labels.contains("date added"),advanced);
            tv.back();
        }
    }
}

#[test]
fn not_interested_list_retries_and_restores_only_the_current_viewers_item() {
    let mut tv = Tv::new();
    tv.show("grid","not-interested");
    tv.reply("notInterestedCapability",json!(false));
    assert!(!text(&tv.last("grid")["error"]).is_empty());
    tv.act("gridRetry",&[]);
    tv.reply("notInterestedCapability",json!(true));
    tv.reply("personalPage",json!({"items":[{"content_id":"m/a","type":"movie","title":"One"}]}));
    let frame = tv.last("grid");
    assert_eq!(frame["cards"][0]["open"],json!(["film","m/a"]));
    tv.act("titleMenu",&[json!("m/a")]);
    let menu = tv.last("panel");
    capture("not-interested-list",&frame);
    capture("not-interested-restore",&menu);
    tv.choose(0);
    tv.reply("notInterestedCapability",json!(true));
    let (ticket,write) = tv.work(|work| matches!(work,Work::Fetch {method,..} if *method == "DELETE"));
    assert!(matches!(write,Work::Fetch {url,..} if url.ends_with("/not-interested/m%2Fa")));
    tv.f.answer(ticket,204,Value::Null);
    assert!(list(&tv.last("grid")["cards"]).is_empty());
}

#[test]
fn saved_list_sort_stitches_all_catalog_pages_without_adding_foreign_items() {
    let mut tv = Tv::new();
    tv.show("grid","favorites");
    let saved = json!({"items":[
        {"content_id":"episode","type":"episode","title":"The episode"},
        {"content_id":"a","type":"movie","title":"First"},
        {"content_id":"b","type":"movie","title":"Second"}
    ]});
    tv.reply("personalPage",saved.clone());
    tv.answer("/catalog/filters?source=favorites",json!({"genres":["Drama"]}));
    tv.answer("/capabilities/ratings",json!({"sources":[]}));
    tv.act("gridPill",&[json!("sort")]);
    let panel = tv.last("panel");
    let released = list(&panel["lines"]).iter().position(|row| row["label"] == "Release Date").unwrap();
    tv.choose(released);
    tv.reply("personalPage",saved);
    tv.answer("/images/capabilities",json!({}));
    tv.answer("/catalog?source=favorites",json!({"items":[{"content_id":"foreign"},{"content_id":"b"}],
        "page":{"has_more":true,"next_cursor":"more"}}));
    tv.answer("/catalog?source=favorites",json!({"items":[{"content_id":"a"}]}));
    let grid = tv.last("grid");
    let names: Vec<_> = list(&grid["cards"]).iter().map(|row| text(&row["id"])).collect();
    assert_eq!(names, ["b","a","episode"]);
}

#[test]
fn facet_prefix_keeps_only_matching_values_and_retires_backed_out_input() {
    let mut tv = Tv::new();
    tv.show("grid","browse:movies:4");
    tv.reply("libraries",json!([{"id":4,"type":"mixed"}]));
    tv.answer("/images/capabilities",json!({}));
    tv.answer("/catalog?",movies());
    let mut genres: Vec<_> = (0..13).map(|n| format!("Genre {n}")).collect();
    genres.extend(["Drama".into(),"Dramedy".into(),"Melodrama".into()]);
    tv.answer("/catalog/filters",json!({"genres":genres}));
    tv.answer("/capabilities/ratings",json!({"sources":[]}));
    tv.act("gridPill",&[json!("filter")]);
    tv.choose(0);
    tv.choose(0);
    let old = tv.app.ui.current_panel();
    tv.back();
    tv.act("panelText",&[json!(old),json!("Dra")]);
    assert_eq!(tv.last("panel")["lines"][1]["label"],"Drama");
    tv.choose(0);
    tv.act("panelText",&[json!(tv.app.ui.current_panel()),json!("dRa")]);
    let panel = tv.last("panel");
    let rows: Vec<_> = list(&panel["lines"]).iter().map(|row| text(&row["label"])).collect();
    assert_eq!(rows, ["Search","Clear","Drama","Dramedy"]);
}

#[test]
fn personal_filters_use_all_pages_and_watch_status() {
    let mut tv = Tv::new();
    tv.show("grid","favorites");
    tv.reply("personalPage",json!({"items":[{"content_id":"x","type":"movie","user_data":{"played":true}}],"nextCursor":"next"}));
    tv.reply("personalPage",json!({"items":[{"content_id":"y","type":"series","position_seconds":30}]}));
    tv.act("gridPill",&[json!("filter")]);
    tv.choose(5);
    let grid = tv.last("grid");
    assert_eq!(grid["pills"][1]["label"],"Filter · In progress");
    assert_eq!(list(&grid["cards"]).len(),1);
    assert_eq!(grid["cards"][0]["id"],"y");
}

#[test]
fn clear_history_matches_only_the_current_mount_user_and_profile_across_trailing_slashes() {
    let mut tv = Tv::new();
    let remove = [
        format!("luge-recent-searches-v1|{HOME}|reader|one"),
        format!("luge-recent-searches-v1|{HOME}/|reader|one"),
        format!("luge-recent-searches-v1|  {HOME}///  |reader|one"),
    ];
    let keep = [
        format!("luge-recent-searches-v1|{HOME}|reader|two"),
        format!("luge-recent-searches-v1|{HOME}/|other|one"),
        format!("luge-recent-searches-v1|{HOME}/kids|reader|one"),
        format!("luge-recent-searches-v1|{}|reader|one",HOME.to_lowercase()),
        format!("luge-recent-searches-v1|{HOME}|reader|one|extra"),
        format!("luge-recent-searches-v1|{HOME}|reader|"),
        format!("luge-recent-searches-v2|{HOME}|reader|one"),
    ];
    for key in remove.iter().chain(&keep) {
        tv.f.saved.store.borrow_mut().set(key.clone(),json!(["Example"]).to_string());
    }
    tv.show("grid","search");
    assert_eq!(tv.last("grid")["words"],json!(["Example"]));
    tv.act("gridClearWords",&[]);
    assert_eq!(tv.last("grid")["words"],json!([]));
    let store = tv.f.saved.store.borrow();
    assert!(remove.iter().all(|key| store.get(key).is_none()));
    assert!(keep.iter().all(|key| store.get(key).is_some()));
}

#[test]
fn account_history_cleanup_skips_malformed_keys_and_removes_all_known_profile_variants() {
    use crate::runtime::catalog::browse::forget_recent_searches;
    let mut store = crate::store::Store::default();
    let key = |suffix: &str| format!("luge-recent-searches-v1|{HOME}{suffix}");
    for suffix in ["|reader|one","/|reader|two","///|reader|","///|reader|one|extra","///|reader|three"] {
        store.set(key(suffix),"[]".into());
    }
    forget_recent_searches(&mut store,&format!("{HOME}///"),"reader",None);
    assert!(store.get(&key("///|reader|")).is_some());
    assert!(store.get(&key("///|reader|one|extra")).is_some());
    assert_eq!(store.keys().len(),2);
}

fn open_film(tv: &mut Tv) {
    tv.app.on_show("film");
    tv.app.ui.begin_page("film","hd");
    tv.pages("");
}

#[test]
fn search_keeps_optional_people_when_the_reply_arrives_away_or_after_back() {
    for away in [true,false] {
        let mut tv = Tv::new();
        tv.show("grid","search");
        let people = search(&mut tv,"Same",true);
        tv.answer("/catalog?",movies());
        open_film(&mut tv);
        if !away { tv.show("grid","search"); }
        tv.f.reply(people,json!({"ok":[{"id":"p","name":"Sam"}]}));
        if away {
            assert!(tv.pages("grid").is_empty());
            tv.show("grid","search");
        }
        let frame = tv.last("grid");
        assert_eq!(frame["tabs"][0][1]["label"],"People  1");
        tv.act("gridTab",&[json!("people")]);
        assert_eq!(tv.last("grid")["cards"][0]["id"],"person:p");
    }
}

#[test]
fn filmography_counts_survive_a_round_trip_without_reloading_the_paged_list() {
    for away in [true,false] {
        let mut tv = Tv::new();
        tv.show("grid","person:p");
        tv.reply("person",json!({"name":"Person"}));
        tv.reply("filmography",json!({"items":[{"type":"movie","content_id":"hd"}],"nextCursor":"keep"}));
        open_film(&mut tv);
        if !away { tv.show("grid","person:p"); }
        for n in [12,7,5] { tv.reply("filmographyCount",json!(n)); }
        if away {
            assert!(tv.pages("grid").is_empty());
            tv.show("grid","person:p");
        }
        let frame = tv.last("grid");
        assert_eq!(frame["tabs"][0][2]["what"],"series");
        assert_eq!(frame["more"],true);
        assert_eq!(frame["cards"][0]["id"],"hd");
    }
}

#[test]
fn global_search_keeps_wire_order_and_old_results_cannot_replace_the_latest_query() {
    for ids in [["hd","uhd"], ["uhd","hd"], ["same","same"]] {
        let mut tv = Tv::new();
        tv.show("grid", "search");
        let old_people = search(&mut tv, "Before", true);
        let old_titles = tv.fetch("/catalog?");
        let current = search(&mut tv, "Meridian", false);
        tv.f.reply(current, json!({"ok":[]}));
        let (id, Work::Fetch { url, .. }) = tv.work(|work| matches!(work,
            Work::Fetch { url, .. } if url.contains("/catalog?"))) else { unreachable!() };
        assert!(!url.contains("library_id"));
        let items = ids.map(|id| json!({"content_id":id,"title":"Meridian","type":"movie","year":1998}));
        tv.f.answer(id, 200, json!({"items":items}));
        let frame = tv.last("grid");
        let expected = if ids[0] == ids[1] { &ids[..1] } else { &ids[..] };
        let open: Vec<_> = list(&frame["cards"]).iter().map(|card| card["open"].clone()).collect();
        assert_eq!(open, expected.iter().map(|id| json!(["film",id])).collect::<Vec<_>>());
        tv.f.answer(old_titles, 200, json!({"items":[{"content_id":"stale","title":"Old","type":"movie"}]}));
        tv.f.reply(old_people, json!({"ok":[{"id":"stale","name":"Old"}]}));
        assert!(tv.pages("grid").is_empty());
        let cache = tv.app.ui.cards(&tv.app.ui.session().unwrap()).unwrap();
        assert!(cache.borrow().latest("stale").unwrap().is_none());
        for id in ids {
            assert!(cache.borrow().latest(id).unwrap().unwrap().get("LibraryId").is_none());
        }
        tv.elapse(5000);
        assert_eq!(recent_searches(&tv.f.saved.store.borrow(), &viewer()), ["Meridian"]);
    }
}

fn open_copy(tv: &mut Tv, details: &crate::runtime::details::Details, library: Option<&str>, first: bool) -> u64 {
    let grid = tv.last("grid");
    assert_eq!(grid["cards"][0]["open"], json!(["film","same"]));
    tv.app.on_show("film");
    tv.app.ui.begin_level("film", "same", 2, false);
    details.on_show("film");
    assert!(details.show("film", "same"));
    if first { tv.reply("photoWidths", json!(false)) }
    let mut watch = None;
    for op in ["watch", "titleDetails"] {
        let (id, Work::Silo { command, .. }) = tv.work(|w| matches!(w,
            Work::Silo { command, .. } if command["op"] == op)) else { unreachable!() };
        assert_eq!(command["id"], "same");
        assert_eq!(command.get("library"), library.map(Value::from).as_ref());
        if op == "watch" {
            assert_eq!(command["device"], "synthetic-device");
            watch = Some(id);
        } else {
            tv.f.reply(id, json!({"ok":{"item":{"type":"movie","content_id":"same","title":"Meridian"}}}));
        }
    }
    watch.unwrap()
}

fn copy_lines(tv: &mut Tv, details: &crate::runtime::details::Details) -> Vec<(usize, u64)> {
    assert!(details.action("options", &[json!("same")]));
    let panel = tv.last("panel");
    list(&panel["lines"]).iter().enumerate().filter(|(_, row)| row["label"] == "4K")
        .map(|(index, row)| (index, row["tick"].as_u64().unwrap())).collect()
}

#[test]
fn back_reopens_the_pinned_4k_file_only_in_its_original_grid_even_after_late_watch() {
    use crate::runtime::details::Details;
    let mut tv = Tv::new();
    let details = Details::with_browse(tv.app.ui.clone(),tv.app.clone());
    let first_page = json!({"items":[{"content_id":"same","type":"movie","title":"Meridian"}],
        "page":{"has_more":true,"next_cursor":"more"}});
    let files = |a: i32, b: i32| json!({"ok":{"content_id":"same","versions":[
        {"file_id":a,"resolution":"2160p","file_size":5000000000_i64},
        {"file_id":b,"resolution":"2160p","file_size":5000000000_i64}
    ]}});
    for (library, grid, first, chosen) in [
        (Some("4"), "browse:movies:4", 41, 42),
        (None, "search", 42, 41),
        (Some("1"), "browse:movies:1", 11, 12),
    ] {
        tv.show("grid", grid);
        details.on_show("grid");
        if library == Some("4") {
            tv.reply("libraries", json!([{"id":4,"type":"mixed"},{"id":1,"type":"mixed"}]));
            tv.answer("/images/capabilities", json!({}));
        }
        if library.is_none() {
            let people = search(&mut tv, "Meridian", false);
            tv.f.reply(people, json!({"ok":[]}));
        }
        tv.answer("/catalog?", first_page.clone());
        let initial = open_copy(&mut tv, &details, library, library == Some("4"));
        assert!(details.film("same").unwrap().choices.get("fileId").is_none());
        tv.f.reply(initial, files(first, chosen));
        let choices = copy_lines(&mut tv, &details);
        assert_eq!(choices.len(), 2);
        tv.choose(choices[1].0);
        assert_eq!(details.film("same").unwrap().choices["fileId"], chosen);
        tv.app.ui.close();

        let reopen = |tv: &mut Tv| {
            tv.app.on_show("grid");
            tv.app.ui.begin_level("grid", grid, 1, true);
            details.on_show("grid");
            assert!(tv.app.show("grid", grid));
            tv.f.tasks.drain();
            if library.is_some() { tv.answer("/catalog?",first_page.clone()); }
            open_copy(tv, &details, library, false)
        };
        let old = reopen(&mut tv);
        let fresh = reopen(&mut tv);
        tv.f.reply(fresh, files(chosen, first));
        let current = details.film("same").unwrap().watch.unwrap();
        assert_eq!(current["versions"][0]["file_id"], chosen);
        assert_eq!(current["versions"][1]["file_id"], first);
        tv.f.reply(old, files(first, chosen));
        let film = details.film("same").unwrap();
        assert_eq!(film.watch.as_ref(), Some(&current));
        assert_eq!(film.detail.get("LibraryId"), library.map(Value::from).as_ref());
        assert_eq!(film.choices["fileId"], chosen);
        let ticks: Vec<_> = copy_lines(&mut tv, &details).into_iter().map(|(_,tick)| tick).collect();
        assert_eq!(ticks, [2, 1]);
        tv.app.ui.close();
    }
}

#[test]
fn undated_air_date_specials_use_a_trimmed_title_or_the_full_episode_range() {
    use crate::runtime::details::Details;
    let mut tv = Tv::new();
    let details = Details::with_browse(tv.app.ui.clone(),tv.app.clone());
    tv.app.ui.begin_page("series", "s");
    details.on_show("series");
    assert!(details.show("series", "s"));
    tv.reply("photoWidths", json!(false));
    tv.reply("titleDetails", json!({"item":{"content_id":"s","title":"Series","type":"series"}}));
    tv.reply("seasons", json!([{"content_id":"specials","season_number":0}]));
    tv.reply("episodes", json!([
        {"content_id":"e8","season_number":0,"episode_number":8,"episode_number_end":10,
         "title":"Untitled","episode_labels":"air_date"},
        {"content_id":"e11","season_number":0,"episode_number":11,
         "title":" Special ","episode_labels":"air_date"}
    ]));
    let frame = tv.last("series");
    let rows = &frame["series"]["seasons"][0]["episodes"];
    assert_eq!(rows[0]["title"], "S00E08–E10");
    assert_eq!(rows[1]["title"], "Special");
}

#[test]
fn unwatch_grid_resets_progress_across_copies_and_accepts_new_watch_progress() {
    let mut tv = Tv::new();
    let movie = |id: &str, seconds: i32| json!({"type":"movie","content_id":id,"title":id,
        "user_state":{"is_favorite":true,"in_watchlist":true},
        "user_data":{"played":true,"position_seconds":seconds,"duration_seconds":900}});
    tv.show("grid", "history");
    tv.answer("/images/capabilities", json!({}));
    tv.answer("/history?", json!({"items":[movie("same",91),movie("other",105)]}));
    tv.show("grid", "browse:movies:5");
    tv.reply("libraries", json!([{"id":4,"type":"mixed"},{"id":5,"type":"mixed"}]));
    tv.answer("/catalog?", json!({"items":[movie("same",72)]}));
    tv.show("grid", "browse:movies:4");
    tv.answer("/catalog?", json!({"items":[movie("same",64)],"page":{"has_more":true,"next_cursor":"more"}}));
    assert_eq!(tv.last("grid")["cards"][0]["watched"], true);

    let cards = tv.app.ui.cards(&tv.app.ui.session().unwrap()).unwrap();
    let get = |id: &str, library: Option<&str>| cards.borrow().item(id, library).unwrap().unwrap().clone();
    let others = || [get("same", None), get("same", Some("5")), get("other", None)];
    let untouched = others();
    let before = get("same", Some("4"));
    assert_eq!(before["UserData"]["PlaybackPositionTicks"], 640000000);
    let refused = tv.request_unwatch("same");
    tv.f.reply(refused, json!({"error":{"status":403}}));
    assert!(matches!(tv.app.ui.take(), Some(Effect::Notice(_))));
    assert!(tv.app.ui.take().is_none());
    assert_eq!(get("same", Some("4")), before);
    assert_eq!(others(), untouched);

    let request = tv.request_unwatch("same");
    assert_eq!(get("same", Some("4")), before);
    tv.f.reply(request, json!({"ok":null}));
    tv.redraw_after_unwatch();
    let frame = tv.last("grid");
    assert_eq!(frame["cards"][0]["watched"], false);
    assert_eq!(frame["cards"][0]["progress"].as_f64(), Some(0.0));
    let active = cards.borrow().latest("same").unwrap().unwrap().clone();
    assert_eq!(active["LibraryId"], "4");
    assert_eq!(active["UserData"], json!({"Played":false,"PlayedPercentage":0,
        "PlaybackPositionTicks":0,"IsFavorite":true,"InWatchlist":true}));
    // The profile shares watched state for this content ID. No title,
    // artwork or library data should be copied between these cards.
    let [global, other_copy, unrelated] = others();
    for (after, original) in [(global, &untouched[0]), (other_copy, &untouched[1])] {
        let mut expected = original.clone();
        expected["UserData"]["Played"] = false.into();
        expected["UserData"]["PlaybackPositionTicks"] = 0.into();
        expected["UserData"]["PlayedPercentage"] = 0.into();
        assert_eq!(after, expected);
    }
    assert_eq!(unrelated, untouched[2]);

    // Watch may omit zero. A later explicit position still wins over the reset.
    for (data, expected) in [(json!({"played":false}), 0.0), (json!({"position_seconds":82}), 82.0)] {
        let app = tv.app.clone();
        let card = active.clone();
        let result = tv.f.launch(move |client| async move {
            let who = client.session().unwrap();
            app.resolve_card_play(&who, &card).await
        });
        tv.reply("watch", json!({"versions":[{"file_id":1}],"user_data":data}));
        tv.reply("catalogItem", json!({"content_id":"same","title":"Fresh","type":"movie"}));
        let (item, start, ..) = result.take().unwrap().unwrap();
        assert_eq!(item["LibraryId"], "4");
        assert_eq!(start.as_f64(), Some(expected));
    }
}

#[test]
fn unwatch_search_redraw_cannot_restore_the_original_result() {
    let mut tv = Tv::new();
    tv.show("grid", "search");
    let people = search(&mut tv, "Same", true);
    tv.f.reply(people, json!({"ok":[]}));
    tv.answer("/catalog?", json!({"items":[{"content_id":"same","type":"movie","title":"Same",
        "user_data":{"played":true,"duration_seconds":900,"position_seconds":64}}]}));
    assert_eq!(tv.last("grid")["cards"][0]["watched"], true);
    let request = tv.request_unwatch("same");
    tv.f.reply(request, json!({"ok":null}));
    tv.redraw_after_unwatch();
    assert_eq!(tv.last("grid")["cards"][0]["watched"], false);
    let cards = tv.app.ui.cards(&tv.app.ui.session().unwrap()).unwrap();
    let cards = cards.borrow();
    let current = cards.item("same", None).unwrap().unwrap();
    assert_eq!(current["UserData"]["PlaybackPositionTicks"], 0);
}

#[test]
fn collection_panel_navigation_from_groups_pushes_the_selected_source() {
    for (index, route) in [
        (1, "collection:library_collection:1:7:Weekend"),
        (3, "collection:user_collection:1:7:Weekend"),
    ] {
        let mut tv = Tv::new();
        tv.show("grid", "collections:movies:1");
        tv.reply("libraries", json!([{"id":1,"type":"movies"}]));
        tv.reply("collections", json!([
            {"id":"7","kind":"regular","name":"Weekend","group":"Studio","groupIndex":0},
            {"id":"7","kind":"user_collection","name":"Weekend","group":"Mine","groupIndex":1}
        ]));
        tv.act("gridPill", &[json!("groups")]);
        let panel = tv.last("panel");
        assert_eq!(panel["lines"][0]["label"], "Studio");
        assert_eq!(panel["lines"][2]["label"], "Personal · Mine");
        assert_eq!(panel["lines"][index]["label"], "Weekend");
        tv.choose(index);
        let ui = &tv.app.ui;
        // A direct Effect::Show can fetch the grid but leaves App::asked unset.
        assert!(matches!(ui.take(), Some(Effect::Page(k, _, Value::Null)) if k == "panel"));
        let Some(Effect::Page(kind, id, body)) = ui.take() else {
            panic!("expected a renderer navigation request after closing Collections")
        };
        assert_eq!(kind, "go");
        assert!(matches!(crate::view::Message::read(&kind, id, &body.to_string()).unwrap(),
            crate::view::Message::Go((page, target)) if page == "grid" && target == route));
        assert!(ui.take().is_none(), "must not also start a direct load");
    }
}


#[test]
fn collection_placement_reads_home_and_the_selected_library_before_offering_writes() {
    let mut tv = Tv::new();
    tv.show("grid","collection:user_collection::games:Board games");
    tv.answer("/profile/sections/flags",json!({"scoped_override_replace":true}));
    tv.answer("/profile/sections/settings?scope=home",json!({"items":[{
        "id":"a","section_type":"collection","config":{"user_collection_id":"games"}
    }]}));
    let frame = tv.last("grid");
    assert!(list(&frame["pills"]).iter().any(|pill| pill["what"] == "collection-placement"));
    capture("placement-page",&frame);
    tv.act("gridPill",&[json!("collection-placement")]);
    let home = tv.last("panel");
    assert_eq!(home["lines"][0]["label"],"On Home");
    assert_eq!(home["lines"][0]["tick"],2);
    capture("placement-home",&home);
    tv.choose(1);
    tv.reply("libraries",json!([{"id":7,"name":"Movies","type":"movies"}]));
    tv.choose(0);
    tv.answer("/profile/sections/flags",json!({"scoped_override_replace":true}));
    tv.answer("/profile/sections/settings?scope=library&library_id=7",json!({"items":[]}));
    let panel = tv.last("panel");
    assert_eq!(panel["title"],"Movies");
    assert_eq!(panel["lines"][0]["tick"],1);
    capture("placement-library",&panel);
    tv.back();
    tv.reply("libraries",json!([{"id":4,"name":"Other","type":"mixed"},{"id":7,"name":"Movies","type":"movies"}]));
    assert_eq!(tv.last("panel")["at"],1);
    tv.drain();
    assert!(!tv.queue.iter().any(|(_, work)| matches!(work,Work::Fetch {method,..} if *method != "GET")));
}

#[test]
fn server_collection_without_a_verified_library_offers_home_only() {
    let mut tv = Tv::new();
    let route = "collection:library_collection:0:games:Board games";
    tv.show("grid",route);
    tv.reply("libraries",json!([{"id":0,"name":"Movies","type":"movies"}]));
    tv.answer("/profile/sections/flags",json!({"scoped_override_replace":true}));
    tv.answer("/profile/sections/settings?scope=home",json!({"items":[]}));
    tv.act("gridPill",&[json!("collection-placement")]);
    let panel = tv.last("panel");
    assert_eq!(panel["lines"][0]["label"],"Pin to Home");
    assert_eq!(panel["lines"][1]["label"],"Cancel");
    assert_eq!(list(&panel["lines"]).len(),2);
}

#[test]
fn collection_sharing_rechecks_the_current_owner_and_recovers_a_conflict_by_reading_only() {
    fn record(tv: &mut Tv, etag: &str, profile: &str, shared: bool) {
        let ticket = tv.fetch("/collections/house");
        let body = json!({"id":"house","name":"Board games","creator_profile_id":profile,"is_shared":shared});
        tv.f.io.deliver(ticket,Reply::Http(Some(Rc::new(crate::http::Answer {
            status:200, heads:vec![("Content-Type".into(),"application/json".into()),("ETag".into(),etag.into())],
            body:body.to_string().into_bytes()
        }))));
        tv.f.tasks.drain();
    }
    let mut viewer = viewer();
    viewer["profileIsChild"] = false.into();
    let mut tv = Tv::as_viewer(viewer);
    tv.show("grid","collection:user_collection::house:Board games");
    tv.answer("/profile/sections/flags",json!({"scoped_override_replace":true}));
    tv.answer("/profile/sections/settings?scope=home",json!({"items":[]}));
    tv.answer("/collections/capabilities",json!({"state":"available","allowed":true,"login_sharing":true}));
    record(&mut tv,"\"v1\"","one",false);
    let grid = tv.last("grid");
    assert!(list(&grid["pills"]).iter().any(|pill| pill["what"] == "collection-placement"
        && pill["dim"] == "Only this profile"));
    tv.act("gridPill",&[json!("collection-placement")]);
    let placement = tv.last("panel");
    assert_eq!(placement["lines"][2]["label"],"Only this profile");
    tv.choose(2);
    let menu = tv.last("panel");
    tv.choose(0);
    let confirm = tv.last("panel");
    if let Some(folder) = std::env::var_os("LUGE_CAPTURE_SHARING") {
        let folder = std::path::PathBuf::from(folder);
        for (name,doc) in [("sharing-grid",grid),("sharing-placement",placement),("sharing-menu",menu),("sharing-confirm",confirm)] {
            std::fs::write(folder.join(format!("{name}-runtime.json")),doc.to_string()).unwrap();
        }
    }
    tv.drain();
    assert!(!tv.queue.iter().any(|(_, work)| matches!(work,Work::Fetch {method:"PATCH",..})));
    tv.choose(1);
    tv.answer("/collections/capabilities",json!({"state":"available","allowed":true,"login_sharing":true}));
    record(&mut tv,"\"fresh\"","one",false);
    let (ticket,work) = tv.work(|work| matches!(work,Work::Fetch {method:"PATCH",..}));
    assert!(matches!(work,Work::Fetch {url,heads,body,..}
        if url.ends_with("/collections/house") && heads.lines().any(|line| line == "if-match: \"fresh\"")
            && serde_json::from_str::<Value>(&body).ok() == Some(json!({"is_shared":true}))));
    tv.f.answer(ticket,412,json!({}));
    tv.answer("/collections/capabilities",json!({"state":"available","allowed":true,"login_sharing":true}));
    record(&mut tv,"\"v2\"","one",false);
    assert_eq!(tv.last("panel")["text"],"Only this profile");
    tv.drain();
    assert!(!tv.queue.iter().any(|(_, work)| matches!(work,Work::Fetch {method:"PATCH",..})));
}

#[test]
fn collection_sharing_cannot_save_if_the_confirmation_read_has_no_strong_tag() {
    let mut profile = viewer();
    profile["profileIsChild"] = false.into();
    let mut tv = Tv::as_viewer(profile);
    tv.show("grid","collection:user_collection::house:Board games");
    let cap = json!({"state":"available","allowed":true,"login_sharing":true});
    tv.answer("/collections/capabilities",cap.clone());
    let record = json!({"id":"house","name":"Board games","creator_profile_id":"one","is_shared":false});
    let ticket = tv.fetch("/collections/house");
    tv.f.io.deliver(ticket,Reply::Http(Some(Rc::new(crate::http::Answer {
        status:200, heads:vec![("Content-Type".into(),"application/json".into()),("ETag".into(),"\"version\"".into())],
        body:record.to_string().into_bytes()
    }))));
    tv.f.tasks.drain();
    tv.act("gridPill",&[json!("collection-placement")]);
    tv.choose(0);
    tv.choose(1);
    tv.answer("/collections/capabilities",cap);
    tv.answer("/collections/house",record);
    tv.drain();
    assert!(!tv.queue.iter().any(|(_, work)| matches!(work,Work::Fetch {method:"PATCH",..})));
    assert!(list(&tv.last("grid")["pills"]).iter().all(|pill| pill["what"] != "collection-placement"));
}

fn shuffle_grid(kind: &str, allowed: bool) -> Tv {
    let mut tv = Tv::new();
    let route = match kind {
        "library" => "browse:movies:4",
        "library_collection" => "collection:library_collection:4:c:Weekend",
        _ => "collection:user_collection::c:Weekend",
    };
    tv.show("grid",route);
    if kind!="user_collection" { tv.reply("libraries",json!([{"id":4,"type":"mixed"}])); }
    tv.answer("/images/capabilities",json!({}));
    tv.answer("/catalog?",movies());
    let has_shuffle = |page:Value| list(&page["pills"]).iter().any(|r| r["what"]=="shuffle");
    assert!(!has_shuffle(tv.last("grid")));
    tv.answer("/shuffles/capabilities",json!({"state":"available","allowed":allowed,"scope_kinds":[kind]}));
    if allowed { assert!(has_shuffle(tv.last("grid"))); }
    tv
}

#[test]
fn grid_shuffle_is_grant_scoped_and_posts_the_complete_source() {
    for kind in ["library","library_collection","user_collection"] {
        let mut denied = shuffle_grid(kind,false);
        denied.act("gridPill",&[json!("shuffle")]);
        denied.drain();
        assert!(!denied.queue.iter().any(|(_,w)| matches!(w,Work::Fetch {method:"POST",..})));
        let mut tv = shuffle_grid(kind,true);
        tv.act("gridPill",&[json!("shuffle")]);
        let (_,work) = tv.work(|w| matches!(w,Work::Fetch {method:"POST",url,..} if url.ends_with("/shuffles")));
        let Work::Fetch {body,..} = work else {unreachable!()};
        assert_eq!(serde_json::from_str::<Value>(&body).unwrap(),json!({"scope":{"kind":kind,"id":if kind=="library" {"4"} else {"c"}}}));
    }
}

#[test]
fn search_groups_only_missing_and_partial_requests_after_permission() {
    let mut tv = Tv::new();
    tv.app.bar();
    tv.answer("/requests/status",json!({"state":"available","allowed":true,"requests_enabled":true}));
    tv.show("grid","search");
    let people = search(&mut tv,"Same",true);
    tv.f.reply(people,json!({"ok":[{"id":"p","name":"Sam"}]}));
    tv.answer("/catalog?",movies());
    tv.answer("/requests/search?q=Same",json!({"results":[
        {"title":"Here","media_type":"movie","tmdb_id":1,"availability":"available"},
        {"title":"Partial","media_type":"series","tmdb_id":2,"availability":"partial"},
        {"title":"Missing","media_type":"movie","tmdb_id":3},
        {"title":"Duplicate","media_type":"movie","tmdb_id":3},
        {"title":"Bad","media_type":"person","tmdb_id":4}
    ]}));
    assert_eq!(tv.last("grid")["tabs"][0][2]["label"],"Requests  2");
    tv.act("gridTab",&[json!("requests")]);
    let frame = tv.last("grid");
    assert_eq!(frame["cards"][0]["open"][1],"request:series:2");
    assert_eq!(frame["cards"][1]["open"][1],"request:movie:3");
    assert_eq!(frame["more"],false);
    tv.act("gridTab",&[json!("titles")]);
    assert_eq!(tv.last("grid")["cards"][0]["id"],"hd");
    tv.act("gridType",&[json!("New")]);
    assert_eq!(tv.last("grid")["cards"],json!([]));
}

#[test]
fn optional_request_lookup_requires_a_current_adult_grant_and_two_characters() {
    for case in ["child","pending","unsupported","denied","short","stale"] {
        let mut who = viewer();
        who["profileIsChild"] = json!(case == "child");
        let mut tv = Tv::as_viewer(who);
        tv.app.bar();
        if !matches!(case,"child" | "pending") {
            tv.answer("/requests/status",json!({"state":if case == "unsupported" { "unsupported" } else { "available" },
                "requests_enabled":true,"allowed":case != "denied"}));
        }
        if case == "stale" { tv.app.bar(); }
        tv.show("grid","search");
        search(&mut tv,if case == "short" { "X" } else { "Same" },true);
        tv.drain();
        assert!(!tv.queue.iter().any(|(_,w)| matches!(w,Work::Fetch {url,..} if url.contains("/requests/search"))),"{case}");
    }
}

#[test]
fn late_optional_requests_cannot_cross_a_bar_refresh() {
    let mut tv = Tv::new();
    tv.app.bar();
    tv.answer("/requests/status",json!({"state":"available","allowed":true,"requests_enabled":true}));
    tv.show("grid","search");
    let people = search(&mut tv,"Same",true);
    tv.f.reply(people,json!({"ok":[]}));
    tv.answer("/catalog?",json!({"items":[]}));
    let late = tv.fetch("/requests/search?q=Same");
    tv.app.bar();
    tv.f.answer(late,200,json!({"results":[{"media_type":"movie","tmdb_id":2,"title":"Late"}]}));
    let after_refresh = tv.last("grid");
    assert_eq!(after_refresh["cards"],json!([]));
    assert_eq!(after_refresh["awaiting_search"],false);
}

fn large_catalog() -> Tv {
    let mut tv = Tv::new();
    tv.show("grid","browse:movies:4");
    tv.reply("libraries",json!([{"id":4,"type":"mixed"}]));
    tv.answer("/images/capabilities",json!({}));
    tv
}

// Each server response overlaps the preceding one by a single title.
fn catalog_batch(page: usize) -> Value {
    let items: Vec<_> = (page*99..page*99+100).map(|id| json!({
        "content_id":id.to_string(),"type":"movie","title":format!("Film {id}"),
        "year":2001,"original_language":"en","overview":"Synthetic film",
        "user_data":{"progress_percent":id%100}
    })).collect();
    json!({"items":items,"page":{"has_more":true,"next_cursor":format!("batch{}",page+1)}})
}

#[test]
fn large_grid_projection_across_pages_keeps_focus_and_actions() {
    use crate::{action::Action, grid::Page as Wall, pages::{Did, Screen}, view::Data, Key};
    let mut tv = large_catalog();
    let now = std::time::Instant::now();
    let mut wall: Option<Wall> = None;
    for page in 0..13 {
        if page > 0 { tv.act("gridMore",&[]); }
        tv.answer("/catalog?",catalog_batch(page));
        let frame = tv.last("grid");
        let (built, elapsed) = tv.app.state.borrow().grids["browse:movies:4"].borrow().projection.get();
        let cards = list(&frame["cards"]);
        assert_eq!(cards.len(),page*99+100);
        assert_eq!(built,cards.len() - (page*99 + usize::from(page > 0)).min(512));
        eprintln!("grid page={page} count={} projected={built} us={}",cards.len(),elapsed.as_micros());
        for (n,card) in cards.iter().enumerate() {
            assert_eq!(card["id"],n.to_string());
            assert_eq!(card["title"],format!("Film {n}"));
            assert_eq!(card["open"],json!(["film",n.to_string()]));
            assert_eq!(card["hold"]["args"],json!([n.to_string()]));
        }
        let data = serde_json::from_value(frame).unwrap();
        if let Some(screen) = &mut wall {
            screen.renew(Data::Grid(Box::new(data)), now);
        } else {
            let mut screen = Wall::new(data, true);
            for _ in 0..16 { screen.key(Key::Down, now); }
            for _ in 0..3 { screen.key(Key::Right, now); }
            wall = Some(screen);
        }
        assert_eq!(wall.as_mut().unwrap().key(Key::Ok,now),
            Did::Title(("film".into(),"99".into()),Some("4".into()),Some(Action::two("titleMenu","99","4"))));
    }
}

#[test]
fn large_grid_replaces_actions_after_sort_and_rejects_retired_pages() {
    let mut tv = large_catalog();
    tv.answer("/catalog?",catalog_batch(0));
    tv.act("gridMore",&[]);
    let stale = tv.fetch("/catalog?");
    tv.act("gridPill",&[json!("sort")]);
    tv.choose(0);
    let mut next = catalog_batch(0);
    next["items"][0] = json!({"content_id":"0","title":"Éire","type":"series","original_language":"ga"});
    tv.answer("/catalog?",next);
    tv.f.answer(stale,200,catalog_batch(1));
    let frame = tv.last("grid");
    assert_eq!(list(&frame["cards"]).len(),100);
    assert_eq!(frame["cards"][0]["title"],"Éire");
    assert_eq!(frame["cards"][0]["open"],json!(["series","0"]));
    tv.act("gridMore",&[]);
    tv.answer("/catalog?",catalog_batch(1));
    assert_eq!(tv.last("grid")["cards"][0]["open"],json!(["series","0"]));
    let who = tv.app.ui.session().unwrap();
    let cards = tv.app.ui.cards(&who).unwrap();
    assert_eq!(cards.borrow().latest("0").unwrap().unwrap()["BadgeLanguage"],"ga");
    tv.act("gridMore",&[]);
    let late = tv.fetch("/catalog?");
    let mut restricted = viewer();
    restricted["profileIsChild"] = true.into();
    tv.f.replace(restricted);
    tv.f.answer(late,200,catalog_batch(2));
    assert!(tv.pages("grid").is_empty());
    assert!(cards.borrow().latest("0").is_err());
    tv.switch();
    let current = tv.app.ui.session().unwrap();
    assert!(tv.app.ui.cards(&current).unwrap().borrow().latest("0").unwrap().is_none());
}

#[test]
fn large_grid_repairs_a_competing_library_target_and_refreshes_watch_marks() {
    let mut tv = large_catalog();
    tv.answer("/catalog?",catalog_batch(0));
    let before = tv.last("grid");
    let cards = tv.app.ui.cards(&tv.app.ui.session().unwrap()).unwrap();
    let other = json!({"Id":"12","LibraryId":"5","Name":"Different copy","Type":"Series"});
    cards.borrow_mut().card(&other,false,false).unwrap();
    tv.act("gridMore",&[]);
    tv.answer("/catalog?",catalog_batch(1));
    let after = tv.last("grid");
    assert_eq!(&list(&after["cards"])[..100],list(&before["cards"]));
    assert_eq!(cards.borrow().latest("12").unwrap().unwrap()["LibraryId"],"4");
    assert_eq!(cards.borrow().item("12",Some("5")).unwrap(),Some(&other));
    let handle = tv.app.state.borrow().grids["browse:movies:4"].clone();
    assert_eq!(handle.borrow().projection.get().0,100);
    let mark = WatchMark::new(&json!({"Id":"12","Type":"Movie"}),"12",true);
    cards.borrow_mut().mark(&mark);
    handle.borrow_mut().mark(&mark);
    tv.act("gridMore",&[]);
    tv.answer("/catalog?",catalog_batch(2));
    assert_eq!(tv.last("grid")["cards"][12]["watched"],true);
}

fn search_with_requests(library: bool) -> Tv {
    let mut tv = Tv::new();
    tv.app.bar();
    tv.answer("/requests/status",json!({"state":"available","allowed":true,"requests_enabled":true}));
    tv.show("grid","search");
    let people = search(&mut tv,"Same",true);
    tv.f.reply(people,json!({"ok":[]}));
    tv.answer("/catalog?",if library { movies() } else { json!({"items":[]}) });
    tv.answer("/requests/search?q=Same",json!({"results":[{"media_type":"movie","tmdb_id":8,"title":"Same"}]}));
    if library { tv.act("gridTab",&[json!("requests")]); }
    assert_eq!(tv.last("grid")["cards"][0]["open"][1],"request:movie:8");
    tv
}

#[test]
fn revoked_request_search_repaints_and_only_keeps_independent_library_history() {
    for case in ["status","forbidden","bar","page","detail"] {
        for library in [false,true] {
            let mut tv = search_with_requests(library);
            let denied = json!({"requests_enabled":true,"allowed":false,"state":"available"});
            match case {
                "page" => tv.show("rails","requests"),
                "bar" => tv.app.bar(),
                _ => tv.act("request",&[json!("request:movie:8")]),
            }
            if case == "detail" {
                tv.answer("/requests/status",json!({"state":"available","allowed":true,"requests_enabled":true}));
                let id = tv.fetch("/requests/detail/");
                tv.f.answer(id,403,json!({}));
            } else if case == "forbidden" {
                let id = tv.fetch("/requests/status");
                tv.f.answer(id,403,json!({}));
            } else {
                tv.answer("/requests/status",denied);
            }
            tv.elapse(5000);
            let history = recent_searches(&tv.f.saved.store.borrow(),&viewer());
            assert_eq!(history.len(),usize::from(library),"history {case}");
            if case == "page" { tv.show("grid","search"); }
            let frame = tv.last("grid");
            assert_eq!(list(&frame["cards"]).len(),if library { 2 } else { 0 },"repaint {case}");
            assert!(!frame["tabs"].to_string().contains("Requests"),"{case}");
            search(&mut tv,"Other",false);
            tv.drain();
            assert!(!tv.queue.iter().any(|(_,w)| matches!(w,Work::Fetch {url,..} if url.contains("/requests/search"))),"{case}");
        }
    }
}

#[test]
fn revoked_while_away_does_not_save_a_request_only_query_or_restore_old_results() {
    let mut tv = search_with_requests(false);
    tv.app.on_show("film");
    tv.app.ui.begin_page("film","a");
    tv.app.bar();
    tv.answer("/requests/status",json!({"allowed":false}));
    tv.elapse(5000);
    assert!(recent_searches(&tv.f.saved.store.borrow(),&viewer()).is_empty());
    tv.show("grid","search");
    assert_eq!(tv.last("grid")["cards"],json!([]));
}

#[test]
fn revoked_during_optional_lookup_cannot_authorize_the_next_search() {
    let mut tv = search_with_requests(false);
    let people = search(&mut tv,"Next",false);
    tv.f.reply(people,json!({"ok":[]}));
    tv.answer("/catalog?",movies());
    let id = tv.fetch("/requests/search?q=Next");
    tv.f.answer(id,403,json!({}));
    assert_eq!(tv.last("grid")["cards"][0]["id"],"hd");
    search(&mut tv,"Other",false);
    tv.drain();
    assert!(!tv.queue.iter().any(|(_,w)| matches!(w,Work::Fetch {url,..} if url.contains("/requests/search"))));
}

fn two_queries(paged: bool) -> (Tv,u64) {
    let mut tv = Tv::new();
    tv.app.bar();
    tv.answer("/requests/status",json!({"state":"available","allowed":true,"requests_enabled":true}));
    tv.show("grid","search");
    let people = search(&mut tv,"Earlier",true);
    tv.f.reply(people,json!({"ok":[]}));
    let mut first = movies();
    first["page"] = json!({"has_more":true,"next_cursor":"opaque"});
    tv.answer("/catalog?",if paged { first } else { json!({"items":[]}) });
    let delayed = tv.fetch("/requests/search?q=Earlier");
    (tv,delayed)
}

#[test]
fn older_query_refusal_during_typing_prevents_the_next_request() {
    let (mut tv,delayed) = two_queries(false);
    tv.act("gridType",&[json!("Second")]);
    tv.f.answer(delayed,403,json!({}));
    tv.elapse(350);
    tv.answer("/catalog/search/capabilities",json!({}));
    tv.answer("/catalog?",movies());
    assert_eq!(list(&tv.last("grid")["cards"]).len(),2);
    tv.drain();
    assert!(!tv.queue.iter().any(|(_,w)| matches!(w,Work::Fetch {url,..} if url.contains("/requests/search"))));
}

#[test]
fn older_query_refusal_retires_only_its_grant_even_after_results_paint() {
    for replacement in [false,true] {
        for library in [false,true] {
            let (mut tv,delayed) = two_queries(false);
            if replacement {
                tv.app.bar();
                tv.answer("/requests/status",json!({"state":"available","allowed":true,"requests_enabled":true}));
            }
            let people = search(&mut tv,"Later",false);
            tv.f.reply(people,json!({"ok":[]}));
            tv.answer("/catalog?",if library { movies() } else { json!({"items":[]}) });
            tv.answer("/requests/search?q=Later",json!({"results":[{"media_type":"movie","tmdb_id":8,"title":"Later"}]}));
            if library { tv.act("gridTab",&[json!("requests")]); }
            tv.f.answer(delayed,403,json!({}));
            tv.elapse(5000);
            let page = tv.last("grid");
            assert_eq!(page["cards"][0]["open"][1]=="request:movie:8",replacement,"{page}");
            assert_eq!(recent_searches(&tv.f.saved.store.borrow(),&viewer()).len(),usize::from(replacement || library));
            if !replacement { assert_eq!(list(&page["cards"]).len(),if library { 2 } else { 0 }); }
            search(&mut tv,"Third",false);
            tv.drain();
            assert_eq!(tv.queue.iter().any(|(_,w)| matches!(w,Work::Fetch {url,..} if url.contains("/requests/search?q=Third"))),replacement);
        }
    }
}

#[test]
fn renewal_rechecks_the_search_ticket_and_grant_before_resending() {
    for mode in ["same","denied","new query","new grant","left","page"] {
        let (mut tv,id) = two_queries(mode=="page");
        tv.f.answer(id,401,json!({}));
        let renewal = tv.native("renew");
        match mode {
            "new query" => tv.act("gridType",&[json!("Later")]),
            "left" => {
                tv.app.on_show("film");
                tv.app.ui.begin_page("film","a");
            }
            "page" => {
                tv.act("gridMore",&[]);
                tv.answer("/catalog?",movies());
            }
            "denied" | "new grant" => {
                tv.app.bar();
                tv.answer("/requests/status",json!({"state":"available","allowed":mode=="new grant","requests_enabled":true}));
            }
            _ => {}
        }
        tv.f.reply(renewal,json!({"ok":{"accessToken":"new","refreshToken":"replacement"}}));
        tv.drain();
        assert_eq!(tv.queue.iter().filter(|(_,w)| matches!(w,Work::Fetch {url,..} if url.contains("/requests/search?q=Earlier"))).count(),
            usize::from(matches!(mode,"same"|"page")),"{mode}");
    }
}

fn open_gap(tv: &mut Tv) -> u64 {
    tv.drain();
    let pages = crate::runtime::details::Details::with_browse(tv.app.ui.clone(),tv.app.clone());
    tv.app.on_show("series");
    pages.prime_missing_season(&mut tv.f);
    assert!(pages.action("seasonRequest",&[json!("s"),json!("two/a")]));
    tv.fetch("/catalog/items/two%2Fa/request-state?")
}

fn wait_for_follow(tv: &mut Tv) -> u64 {
    let offer = open_gap(tv);
    tv.f.answer(offer,200,json!({"state":"requested","season_number":2,"tmdb_id":8,
        "requested_by_viewer":false,"following":false}));
    tv.fetch("/requests/status")
}

fn follow_allowed() -> Value {
    json!({"requests_enabled":true,"allowed":true,"state":"available","follow_supported":true})
}

#[test]
fn season_refusals_invalidate_search_even_after_navigation_but_keep_fresh_grants() {
    for case in ["forbidden","disallowed","outage","missing","replaced","follow"] {
        let mut tv = search_with_requests(false);
        if case=="missing" {
            let id = open_gap(&mut tv);
            tv.f.answer(id,404,json!({}));
        } else {
            let id = wait_for_follow(&mut tv);
            if case=="follow" {
                tv.f.answer(id,200,follow_allowed());
                tv.choose(0);
                let write = tv.fetch("/requests/follows/");
                tv.f.answer(write,403,json!({}));
            } else {
                if case=="replaced" {
                    tv.app.bar();
                    tv.answer("/requests/status",follow_allowed());
                }
                tv.app.on_show("grid");
                tv.app.ui.begin_page("grid","search");
                tv.f.answer(id,match case { "disallowed"=>200, "outage"=>503, _=>403 },json!({"allowed":false}));
            }
        }
        let allowed = matches!(case,"outage"|"missing"|"replaced");
        tv.elapse(5000);
        let page = tv.app.page().unwrap();
        assert_eq!(tv.app.request_grant(&page).is_some(),allowed,"{case}");
        let history = recent_searches(&tv.f.saved.store.borrow(),&viewer());
        assert_eq!(history.len(),usize::from(matches!(case,"outage"|"missing")),"{case}");
        tv.show("grid","search");
        search(&mut tv,"Further",false);
        tv.drain();
        assert_eq!(tv.queue.iter().any(|(_,w)| matches!(w,Work::Fetch {url,..}
            if url.contains("/requests/search?q=Further"))),allowed,"{case}");
    }
}

#[test]
fn delayed_search_denial_retires_season_offers_and_queued_sends() {
    for when in ["selection","dispatch","replacement","outage","create"] {
        let (mut tv,delayed) = two_queries(false);
        if when=="create" {
            let id = open_gap(&mut tv);
            tv.f.answer(id,200,json!({"state":"requestable","season_number":2,"request":{
                "catalog_season_id":"two/a","media_type":"series","tmdb_id":8,"title":"Eight","seasons":[2]}}));
        } else {
            let id = wait_for_follow(&mut tv);
            tv.f.answer(id,200,follow_allowed());
        }
        let panel = tv.app.ui.current_panel();
        assert_ne!(panel,0);
        if when=="replacement" {
            tv.app.bar();
            tv.answer("/requests/status",follow_allowed());
        }
        if when=="dispatch" {
            tv.app.ui.choose(panel,0);
            tv.app.bar();
        }
        tv.f.answer(delayed,if when=="outage" {503} else {403},json!({}));
        if when!="dispatch" { tv.app.ui.choose(panel,0); }
        tv.drain();
        assert_eq!(tv.queue.iter().filter(|(_,w)| matches!(w,Work::Fetch {method,..} if *method!="GET")).count(),
            usize::from(when=="outage"),"{when}");
        if when=="replacement" { assert!(tv.app.request_grant(&tv.app.page().unwrap()).is_some()); }
    }
}
