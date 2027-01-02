use super::super::shuffle::Advance;
use super::*;

fn fetch(f: &mut Fixture, verb: &str, path: &str, expected: Value) -> u64 {
    f.tasks.drain();
    let (id, Work::Fetch { method, url, heads, body }) = f.fetch() else { unreachable!() };
    assert_eq!(method, verb);
    assert_eq!(url, format!("{HOME}/api/v2/shuffles{path}"));
    assert!(heads.lines().any(|h| h == "x-profile-id: one"));
    assert!(heads.lines().any(|h| h == "x-profile-token: profile-one"));
    if expected.is_null() { assert!(body.is_empty()); }
    else { assert_eq!(serde_json::from_str::<Value>(&body).unwrap(), expected); }
    id
}

fn menu(f: &mut Fixture, pages: &Details, cap: Value) {
    assert!(pages.action("seriesMore", &[json!("s")]));
    let id = fetch(f, "GET", "/capabilities", Value::Null);
    f.answer(id, 200, cap);
}

fn available() -> Value { json!({"state":"available","scope_kinds":["series","season"]}) }

fn card(id: &str) -> Value {
    json!({"type":"episode","content_id":id,"series_id":"s","season_number":1,
        "title":"Synthetic","position_seconds":90,"duration_seconds":120})
}

fn response(current: &str, next: &str) -> Value {
    json!({"id":"test-1","scope":{"kind":"season","id":"one","title":"Season 1"},
        "current":card(current),"next":card(next)})
}

fn series(f: &mut Fixture, pages: &Details, second_playable: bool) {
    review::visit(pages, "series", "s", 1, false);
    f.tasks.drain();
    while let Some((id, work)) = f.io.take() {
        let Work::Silo { command, .. } = work else { continue };
        match text(&command["op"]) {
            "photoWidths" | "personalLists" | "membership" | "unavailableEpisodesCapability" =>
                reply(f, id, json!(false)),
            "similar" => reply(f, id, json!([])),
            "titleDetails" => reply(f, id, json!({"item":{"content_id":"s","title":"Series","type":"series"}})),
            "seasons" => reply(f, id, json!([{"content_id":"one","season_number":1}])),
            "episodes" => reply(f, id, json!([
                {"content_id":"e1","season_number":1,"episode_number":1,"files":[{"file_id":1}]},
                {"content_id":"e2","season_number":1,"episode_number":2,"files":[]},
                {"content_id":"e4","season_number":1,"episode_number":4,"files":[{"file_id":4,"unreadable":!second_playable}]}
            ])),
            _ => panic!("unexpected series operation"),
        }
    }
}

fn create(f: &mut Fixture, pages: &Details) -> u64 {
    series(f, pages, true);
    menu(f, pages, available());
    pick(pages, "Shuffle Season 1", 0);
    fetch(f, "POST", "", json!({"scope":{"kind":"season","id":"one"}}))
}

fn watch_reply(f: &mut Fixture, expected: &str) {
    let (read, command) = f.operation("watch");
    assert_eq!(command["id"], expected);
    let mut watch = fixture_watch_for(expected);
    watch["series_id"] = "s".into();
    watch["user_data"] = json!({"position_seconds":90});
    reply(f, read, watch);
}

fn ready_pick(pages: &Details, expected: &str, count: Option<u64>) -> super::super::shuffle::Shuffle {
    while let Some(effect) = pages.ui.take() {
        if let Effect::ShuffleReady(who, pick, watch, played) = effect {
            assert!(who.same_page_scope(&pages.ui.session().unwrap()));
            assert_eq!(pick.current["Id"], expected);
            assert_eq!(watch["content_id"], expected);
            assert_eq!(played, count);
            return pick
        }
    }
    panic!("expected a shuffle start")
}

fn no_start(pages: &Details) {
    while let Some(effect) = pages.ui.take() {
        assert!(!matches!(effect, Effect::ShuffleReady(..) | Effect::Play(..) | Effect::PlayReady(..)));
    }
}

#[test]
fn shuffle_actions_require_grant_and_two_distinct_season_episodes() {
    for cap in [json!({"state":"not_configured","scope_kinds":["series"]}),
        json!({"state":"available","allowed":false,"scope_kinds":["series","season"]}), available()] {
        let (mut f, pages) = setup(false);
        series(&mut f, &pages, cap != available());
        if cap == available() {
            assert!(pages.action("seriesMore", &[json!("s")]));
            f.tasks.drain();
            assert!(f.io.take().is_none(), "No request for a single playable episode");
        } else {
            menu(&mut f, &pages, cap.clone());
        }
        let shown = last_page(&pages, "panel");
        let labels: Vec<_> = list(&shown["lines"]).iter().map(|line| text(&line["label"])).collect();
        assert!(!labels.contains(&"Shuffle Series"));
        assert!(!labels.contains(&"Shuffle Season 1"));
        assert!(labels.contains(&"Rate"));
    }
}

#[test]
fn series_create_is_single_attempt_and_exhaustion_never_plays_a_fallback() {
    let (mut f, pages) = setup(false);
    series(&mut f, &pages, true);
    menu(&mut f, &pages, available());
    pick(&pages, "Shuffle Series", 0);
    let id = fetch(&mut f, "POST", "", json!({"scope":{"kind":"series","id":"s"}}));
    f.answer(id, 409, json!({}));
    assert_eq!(pages.ui.current_panel(), 0);
    assert!(f.io.take().is_none());
    no_start(&pages);
}

#[test]
fn shuffle_starts_server_current_preserves_choices_and_advances_from_what_played() {
    let (mut f, pages) = setup(false);
    let id = create(&mut f, &pages);
    let title = pages.record("series", "s").unwrap();
    let choices = json!({"fileId":"other","sleep":15,"subtitleOff":true});
    title.borrow_mut().film.choices = choices.clone();
    f.answer(id, 201, response("e4", "e1"));
    watch_reply(&mut f, "e4");
    let run = ready_pick(&pages, "e4", None);
    assert_eq!(title.borrow().film.choices, choices);
    assert_eq!(title.borrow().show.as_ref().unwrap().on.as_deref(), Some("e1"));
    pages.advance_shuffle(&pages.ui.session().unwrap(), &run, Advance::Automatic(2));
    let id = fetch(&mut f, "POST", "/test-1/advance", json!({"from_content_id":"e4"}));
    // The announced episode disappeared. Only Silo's replacement may play.
    f.answer(id, 200, response("e9", "e9"));
    watch_reply(&mut f, "e9");
    assert!(ready_pick(&pages, "e9", Some(2)).next.is_none());
    assert_eq!(title.borrow().film.choices, choices);
}

#[test]
fn manage_refresh_skip_and_delete_do_not_open_a_player() {
    let (mut f, pages) = setup(false);
    let id = create(&mut f, &pages);
    f.answer(id, 201, response("e4", "e1"));
    watch_reply(&mut f, "e4");
    ready_pick(&pages, "e4", None);
    menu(&mut f, &pages, available());
    pick(&pages, "Manage Shuffle", 0);
    let get = fetch(&mut f, "GET", "/test-1", Value::Null);
    f.answer(get, 200, response("e4", "e9"));
    pick(&pages, "Pick Another", 0);
    let skip = fetch(&mut f, "POST", "/test-1/skip", json!({"next_content_id":"e9"}));
    f.answer(skip, 200, response("e4", "e1"));
    pick(&pages, "Stop Shuffling", 0);
    let delete = fetch(&mut f, "DELETE", "/test-1", Value::Null);
    f.answer(delete, 204, Value::Null);
    assert!(pages.record("series","s").unwrap().borrow().show.as_ref().unwrap().shuffle.is_none());
    no_start(&pages);
}

#[test]
fn back_replacement_and_malformed_replies_cannot_start_or_read_watch() {
    for case in ["back","viewer","scope","kind","path","season","series","late-watch"] {
        let (mut f, pages) = setup(false);
        let id = create(&mut f, &pages);
        let mut data = response("e4", "e1");
        match case {
            "back" => pages.ui.panel_back(pages.ui.current_panel()),
            "viewer" => {
                let mut other = viewer();
                other["profileId"] = "two".into();
                f.replace(other);
            }
            "scope" => data["scope"]["id"] = "wrong".into(),
            "kind" => data["current"]["type"] = "movie".into(),
            "path" => data["id"] = "../bad".into(),
            "season" => data["current"]["season_number"] = 2.into(),
            "series" => data["next"]["series_id"] = "different".into(),
            _ => {}
        }
        f.answer(id, 201, data);
        if case == "late-watch" {
            pages.ui.panel_back(pages.ui.current_panel());
            watch_reply(&mut f, "e4");
        }
        assert!(f.io.take().is_none(), "{case}");
        no_start(&pages);
    }
}

#[test]
fn stale_capability_advance_and_queue_are_retired_without_closing_other_panels() {
    let (mut f, pages) = setup(false);
    let id = create(&mut f, &pages);
    f.answer(id, 201, response("e4", "e1"));
    watch_reply(&mut f, "e4");
    let run = ready_pick(&pages, "e4", None);
    let who = pages.ui.session().unwrap();
    pages.advance_shuffle(&who, &run, Advance::Automatic(1));
    let id = fetch(&mut f, "POST", "/test-1/advance", json!({"from_content_id":"e4"}));
    pages.ui.panel_back(pages.ui.current_panel());
    pages.action("seriesMore", &[json!("s")]);
    let cap = fetch(&mut f, "GET", "/capabilities", Value::Null);
    let other = pages.ui.panel(json!({"title":"Other","lines":[{"label":"Stay"}]}), |_| {}, None);
    f.answer(id, 200, response("e1", "e4"));
    f.answer(cap, 200, available());
    assert_eq!(pages.ui.current_panel(), other);
    assert!(f.io.take().is_none());
    no_start(&pages);
    pages.ui.close();
    pages.advance_shuffle(&who, &run, Advance::Automatic(1));
    let id = fetch(&mut f, "POST", "/test-1/advance", json!({"from_content_id":"e4"}));
    f.answer(id, 200, response("e1", "e4"));
    watch_reply(&mut f, "e1");
    pages.cancel_pending();
    no_start(&pages);
}

#[test]
fn mixed_collection_follows_server_order_across_skip_resume_advance_and_stop() {
    let (mut f,pages) = setup(false);
    let route = "collection:user_collection::c:Weekend";
    begin(&pages,"grid",route);
    let who = pages.ui.session().unwrap();
    let scope = json!({"kind":"user_collection","id":"c"});
    let cap = json!({"state":"available","scope_kinds":["user_collection"]});
    let queue = super::super::shuffle::GridQueue::offered(&cap,"user_collection","c".into(),
        route.into(),pages.ui.viewer(),None).unwrap();
    let movie = json!({"content_id":"m","type":"movie","title":"A film","year":2024});
    let data = |current:Value,next:Value| json!({"id":"mixed","scope":scope,"current":current,"next":next});
    let film_watch = |f:&mut Fixture| {
        let (read,command)=f.operation("watch");
        assert_eq!(command["id"],"m");
        let mut detail=fixture_watch_for("m");
        detail.as_object_mut().unwrap().remove("series_id");
        detail["type"]="movie".into();
        reply(f,read,detail);
    };
    queue.press(&pages.ui,&who);
    let create=fetch(&mut f,"POST","",json!({"scope":scope}));
    f.answer(create,201,data(movie.clone(),card("e1")));
    film_watch(&mut f);
    let first=ready_pick(&pages,"m",None);
    assert_eq!(first.current["Type"],"Movie");
    assert_eq!(first.current["ProductionYear"],2024);
    assert_eq!(first.next.unwrap()["SeriesId"],"s");
    queue.press(&pages.ui,&who);
    let manage=fetch(&mut f,"GET","/mixed",Value::Null);
    f.answer(manage,200,data(movie.clone(),card("e1")));
    pick(&pages,"Pick Another",0);
    let skip=fetch(&mut f,"POST","/mixed/skip",json!({"next_content_id":"e1"}));
    f.answer(skip,200,data(movie.clone(),card("e2")));
    pick(&pages,"Play Current",0);
    let resume=fetch(&mut f,"GET","/mixed",Value::Null);
    f.answer(resume,200,data(movie.clone(),card("e2")));
    film_watch(&mut f);
    let resumed=ready_pick(&pages,"m",None);
    assert_eq!(resumed.next.as_ref().unwrap()["Id"],"e2");
    pages.advance_shuffle(&who,&resumed,Advance::Automatic(1));
    let advance=fetch(&mut f,"POST","/mixed/advance",json!({"from_content_id":"m"}));
    f.answer(advance,200,data(card("e2"),movie));
    watch_reply(&mut f,"e2");
    let episode=ready_pick(&pages,"e2",Some(1));
    assert_eq!(episode.next.as_ref().unwrap()["Type"],"Movie");
    pages.stop_shuffle(&who,&episode);
    let stop=fetch(&mut f,"DELETE","/mixed",Value::Null);
    f.answer(stop,204,Value::Null);
    pages.advance_shuffle(&who,&episode,Advance::Automatic(2));
    f.tasks.drain();
    assert!(f.io.take().is_none());
    no_start(&pages);
}

#[test]
fn grid_queue_rejects_stale_ownership_wrong_scope_and_unplayable_cards() {
    for case in ["scope","viewer","leave","card","watch"] {
        let (mut f,pages)=setup(false);
        begin(&pages,"grid","browse:movies:4");
        let who=pages.ui.session().unwrap();
        let cap=json!({"state":"available","scope_kinds":["library"]});
        let queue=super::super::shuffle::GridQueue::offered(&cap,"library","4".into(),
            "browse:movies:4".into(),pages.ui.viewer(),None).unwrap();
        queue.press(&pages.ui,&who);
        let scope=json!({"kind":"library","id":"4"});
        let id=fetch(&mut f,"POST","",json!({"scope":scope}));
        let mut data=json!({"id":"mixed","scope":scope,"current":card("e1"),"next":card("e2")});
        match case {
            "scope" => data["scope"]["id"]="5".into(),
            "card" => data["next"]["type"]="series".into(),
            "viewer" => { let mut other=viewer(); other["profileId"]="two".into(); f.replace(other); }
            "leave" => begin(&pages,"grid","browse:movies:5"),
            _ => {}
        }
        f.answer(id,201,data);
        if case=="watch" {
            let (read,command)=f.operation("watch");
            assert_eq!(command["id"],"e1");
            assert_eq!(command["library"],"4");
            reply(&mut f,read,fixture_watch_for("wrong"));
        }
        assert!(f.io.take().is_none(),"{case}");
        no_start(&pages);
    }
}

#[test]
fn confirmed_shuffle_checks_identity_before_watch_in_series_and_grid() {
    for grid in [false, true] {
        for result in ["same", "replacement", "stale", "missing"] {
            let (mut f, pages) = setup(false);
            let who = pages.ui.session().unwrap();
            let scope = json!({"kind":"user_collection","id":"c"});
            let data = |current: &str, next: &str| {
                let mut data = response(current, next);
                if grid { data["scope"] = scope.clone(); }
                data
            };
            let id = if grid {
                let route = "collection:user_collection::c:Weekend";
                begin(&pages, "grid", route);
                let cap = json!({"state":"available","scope_kinds":["user_collection"]});
                let queue = super::super::shuffle::GridQueue::offered(&cap, "user_collection",
                    "c".into(), route.into(), pages.ui.viewer(), None).unwrap();
                queue.press(&pages.ui, &who);
                fetch(&mut f, "POST", "", json!({"scope":scope}))
            } else {
                create(&mut f, &pages)
            };
            f.answer(id, 201, data("e4", "e1"));
            watch_reply(&mut f, "e4");
            let run = ready_pick(&pages, "e4", None);
            // All fixture cards have the same title. A refresh replaced cached e1 with e2.
            pages.advance_shuffle(&who, &run, Advance::Confirmed("e2".into()));
            let id = fetch(&mut f, "POST", "/test-1/advance", json!({"from_content_id":"e4"}));
            if result == "stale" { pages.ui.panel_back(pages.ui.current_panel()); }
            let mut answer = data(if result == "replacement" { "e1" } else { "e2" }, "e4");
            if result == "missing" { answer["current"]["content_id"] = Value::Null; }
            f.answer(id, 200, answer);
            if result == "same" {
                watch_reply(&mut f, "e2");
                ready_pick(&pages, "e2", Some(0));
            } else {
                f.tasks.drain();
                assert!(f.io.take().is_none(), "{grid} {result}");
                no_start(&pages);
                assert!(run.at_origin(&pages.ui, &who));
            }
        }
    }
}
