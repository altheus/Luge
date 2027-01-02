use super::*;

fn movie(id: &str) -> Value {
    json!({"type":"movie","content_id":id,"title":id,"runtime":90,"genres":["Drama"]})
}

fn click(tv: &mut Tv, n: usize) {
    tv.act("pickDo",&[json!(n)]);
}

fn enter(tv: &mut Tv) {
    tv.show("pick","");
    assert_eq!(tv.last("pick")["options"],json!(["Any length","Under 105 min","Under 135 min"]));
    tv.answer("/images/capabilities",json!({}));
    click(tv,0);
    tv.answer("/recommendations/watch-tonight/cards?",json!({"items":[movie("a"),movie("b")],"is_cold":false}));
    assert_eq!(tv.last("pick")["options"],json!(["Anything","Drama"]));
    click(tv,1);
    // A selected genre may have further recommendations beyond the initial pool.
    assert_eq!(tv.last("pick")["title"],"a");
}

#[test]
fn previous_and_back_beat_pending_work_and_keep_the_forward_trail() {
    for previous in [true,false] {
        let mut tv = Tv::new();
        enter(&mut tv);
        let pending = tv.fetch("/recommendations/watch-tonight/cards?");
        click(&mut tv,1);
        assert_eq!(tv.last("pick")["title"],"b");
        click(&mut tv,1);
        assert_eq!(tv.last("pick")["options"][1],"Finding another…");
        if previous { click(&mut tv,3); } else { tv.act("pickBack",&[]); }
        tv.f.answer(pending,200,json!({"items":[movie("c")]}));
        let frame = tv.last("pick");
        if previous {
            assert_eq!(frame["title"],"a");
            click(&mut tv,1);
            assert_eq!(tv.last("pick")["title"],"b");
            click(&mut tv,1);
        } else {
            assert_eq!(frame["title"],"Choose a genre");
            click(&mut tv,1);
        }
        assert_eq!(tv.last("pick")["title"],"c");
    }
}

#[test]
fn pick_more_keeps_questionnaire_and_buttons_are_retired_on_switch() {
    let mut tv = Tv::new();
    enter(&mut tv);
    click(&mut tv,2);
    assert_eq!(tv.last("go"),json!(["film","a"]));
    tv.show("pick","");
    let frame = tv.last("pick");
    assert_eq!(frame["at"],2);
    assert_eq!(frame["why"],"Drama · Close to what Reader likes");
    tv.switch();
    click(&mut tv,2);
    assert!(tv.app.ui.take().is_none());
}

#[test]
fn shared_pick_probe_failure_retries_without_a_second_advance() {
    let mut tv = Tv::new();
    tv.show("pick","");
    tv.answer("/images/capabilities",json!({}));
    click(&mut tv,1);
    let id = tv.fetch("/recommendations/");
    tv.f.answer(id,503,json!({}));
    let error = tv.last("pick");
    assert_eq!(error["options"],json!(["Try Again","Go Back"]));
    click(&mut tv,0);
    tv.answer("/recommendations/",json!({"items":[{"type":"movie","content_id":"x","title":"Only","runtime":104}]}));
    assert_eq!(tv.last("pick")["title"],"Only");
    click(&mut tv,1);
    assert_eq!(tv.last("pick")["title"],"No more suggestions");
}

#[test]
fn back_leaves_and_old_deck_reply_cannot_reopen_pick() {
    let mut tv = Tv::new();
    tv.show("pick","");
    tv.answer("/images/capabilities",json!({}));
    let late = tv.fetch("/recommendations/");
    tv.act("pickBack",&[]);
    assert_eq!(tv.last("leave"),Value::Null);
    tv.show("pick","");
    click(&mut tv,0);
    tv.f.answer(late,200,json!({"items":[movie("old")]}));
    tv.answer("/recommendations/",json!({"items":[]}));
    assert_eq!(tv.last("pick")["title"],"No suggestions yet");
}

#[test]
fn more_about_a_global_pick_supersedes_the_library_copy_for_details_and_watch() {
    use crate::runtime::details::Details;

    for (kind, page, operation) in [("movie","film","watch"),("series","series","seasons")] {
        let mut tv = Tv::new();
        let scoped = if kind == "movie" { "browse:movies:4" } else { "browse:series:4" };
        tv.show("grid",scoped);
        tv.reply("libraries",json!([{"id":4,"type":"mixed"}]));
        tv.answer("/images/capabilities",json!({}));
        tv.answer("/catalog?",json!({"items":[{"content_id":"same","title":"Library","type":kind}]}));
        let cards = tv.app.ui.cards(&tv.app.ui.session().unwrap()).unwrap();
        assert_eq!(cards.borrow().latest("same").unwrap().unwrap()["LibraryId"],"4");

        tv.show("pick","");
        tv.answer("/recommendations/watch-tonight/cards?",json!({"items":[
            {"content_id":"same","title":"Global","type":kind}
        ]}));
        click(&mut tv,0);
        assert_eq!(tv.last("pick")["title"],"Global");
        click(&mut tv,2);
        assert_eq!(tv.last("go"),json!([page,"same"]));

        // Another projection can intervene before the renderer pushes the page.
        let other = cards.borrow().item("same",Some("4")).unwrap().unwrap().clone();
        cards.borrow_mut().card(&other,false,false).unwrap();
        let details = Details::with_browse(tv.app.ui.clone(),tv.app.clone());
        tv.app.on_show(page);
        details.on_show(page);
        tv.app.ui.begin_page(page,"same");
        assert!(details.show(page,"same"));
        tv.reply("photoWidths",json!(false));
        for op in [operation,"titleDetails"] {
            let (_,Work::Silo { command,.. }) = tv.work(|w| matches!(w,Work::Silo { command,.. } if command["op"] == op))
                else { panic!("expected detail operation") };
            assert_eq!(command["id"],"same");
            assert!(command.get("library").is_none(),"{op} inherited the old library");
        }
        let cache = cards.borrow();
        assert_eq!(tv.last(page)["title"], "Global");
        assert_eq!(cache.item("same",None).unwrap().unwrap()["Name"],"Global");
        assert_eq!(cache.item("same",Some("4")).unwrap().unwrap()["Name"],"Library");
        drop(cache);

        // A return to the scoped shelf must replace the global navigation
        // hint without losing the global copy. Exercise both title kinds.
        tv.show("grid", scoped);
        details.on_show("grid");
        assert_eq!(tv.last("grid")["cards"][0]["open"], json!([page,"same"]));
        assert_eq!(cards.borrow().latest("same").unwrap().unwrap()["LibraryId"], "4");
        assert_eq!(cards.borrow().item("same", None).unwrap().unwrap()["Name"], "Global");
        tv.app.on_show(page);
        tv.app.ui.begin_page(page, "same");
        details.on_show(page);
        assert!(details.show(page, "same"));
        for op in [operation, "titleDetails"] {
            let (_, Work::Silo { command, .. }) = tv.work(|w| matches!(w,
                Work::Silo { command, .. } if command["op"] == op)) else { unreachable!() };
            assert_eq!(command["id"], "same");
            assert_eq!(command["library"], "4");
        }
    }
}

#[test]
fn pick_reuses_the_device_watch_and_zero_overrides_movie_progress() {
    use crate::runtime::details::playback::get_watch_detail;
    let mut tv = Tv::new();
    let app = tv.app.clone();
    let result = tv.f.launch(move |client| async move {
        let who = client.session().unwrap();
        let global = json!({"Id":"m","Name":"Global","Type":"Movie"});
        app.ui.cards(&who).unwrap().borrow_mut().card(&global, false, false).unwrap();
        let card = json!({"Id":"m","Name":"Movie","Type":"Movie","LibraryId":"east",
            "RunTimeTicks":9000000000_i64,"UserData":{"PlaybackPositionTicks":550000000}});
        let (item, start, ..) = app.resolve_card_play(&who, &card).await.unwrap().unwrap();
        let watch = get_watch_detail(&app.ui, &who, &item, false).await.unwrap();
        (item, start, watch)
    });
    let (watch, cmd) = tv.f.operation("watch");
    assert_eq!(cmd["device"], "synthetic-device");
    assert_eq!(cmd["library"], "east");
    assert_eq!(cmd["id"], "m");
    let (detail, cmd) = tv.f.operation("catalogItem");
    assert_eq!(cmd["library"], "east");
    assert_eq!(cmd["id"], "m");
    tv.f.reply(watch, json!({"ok":{"versions":[{"file_id":1}],"user_data":{"position_seconds":0}}}));
    assert!(result.pending());
    tv.f.reply(detail, json!({"ok":{"content_id":"m","title":"Fresh","type":"movie"}}));
    assert!(tv.f.io.take().is_none());
    let (item, start, reused) = result.take();
    assert_eq!(item["LibraryId"], "east");
    assert_eq!(item["Name"], "Fresh");
    assert_eq!(item["UserData"]["PlaybackPositionTicks"], 550000000);
    assert_eq!(start.as_f64(), Some(0.0));
    assert_eq!(reused["versions"][0]["file_id"], 1);
}

#[test]
fn pick_resolves_the_episode_once_and_uses_device_progress_in_both_directions() {
    for (hint, target, card_seconds, device_seconds) in [
        (true, false, 120, 0), (false, false, 0, 120), (false, true, 0, 0), (true, true, 0, 0),
    ] {
        let mut tv = Tv::new();
        let app = tv.app.clone();
        let who = tv.f.client.session().unwrap();
        let global = json!({"Id":"s","Type":"Series","Name":"Global"});
        app.ui.cards(&who).unwrap().borrow_mut().card(&global, false, false).unwrap();
        if hint {
            app.with_home_cache(&who, |cache| {
                let rows = vec![json!({"id":"up","sectionType":"next_up","items":[
                    {"Id":"gone","Type":"Episode","SeriesId":"s","ParentIndexNumber":1}
                ]})];
                cache.store(&tv.f.saved.store.borrow(), who.fields(), rows, app.ui.now() as i64);
            }).unwrap();
        }
        let result = tv.f.launch(move |_| async move {
            app.resolve_card_play(&who, &json!({"Id":"s","Type":"Series","LibraryId":"east"})).await
        });
        let season = if target { 2 } else { 1 };
        let episode = format!("e{season}");
        let read_episodes = |tv: &mut Tv, number: i32| {
            let (id, command) = tv.f.operation("episodes");
            assert_eq!(command["id"], "s");
            assert_eq!(command["library"], "east");
            assert_eq!(command["season"], number);
            tv.f.reply(id, json!({"ok":[{"content_id":format!("e{number}"),"season_number":number,
                "episode_number":1,"duration_seconds":900,"user_data":{"position_seconds":card_seconds}}]}));
        };
        if hint { read_episodes(&mut tv, 1) }
        let (detail, request) = tv.f.operation("catalogItem");
        let (seasons, listing) = tv.f.operation("seasons");
        for command in [request, listing] {
            assert_eq!(command["id"], "s");
            assert_eq!(command["library"], "east");
        }
        tv.f.reply(seasons, json!({"ok":[{"season_number":1},{"season_number":2}]}));
        let mut show = json!({"content_id":"s","type":"series"});
        if target {
            show["play_season_number"] = season.into();
            show["play_content_id"] = json!(episode);
        }
        tv.f.reply(detail, json!({"ok":show}));
        if !hint || target { read_episodes(&mut tv, season) }
        let (watch, request) = tv.f.operation("watch");
        assert_eq!(request["id"], episode);
        assert_eq!(request["library"], "east");
        assert_eq!(request["device"], "synthetic-device");
        tv.f.reply(watch, json!({"ok":{"versions":[{"file_id":1}],"user_data":{"position_seconds":device_seconds}}}));
        let (item, at, ..) = result.take().unwrap().unwrap();
        assert_eq!(item["Id"], episode);
        assert_eq!(item["LibraryId"], "east");
        assert_eq!(at.as_f64(), Some(device_seconds as f64));
        assert!(tv.f.io.take().is_none());
    }
}

#[test]
fn pick_encodes_each_exclusion_and_stops_prefetch_at_the_server_limit() {
    let mut tv = Tv::new();
    tv.show("pick", "");
    tv.answer("/images/capabilities", json!({}));
    click(&mut tv, 0);
    let mut a = movie("a/b");
    let mut b = movie("b+c");
    for item in [&mut a, &mut b] { item["genres"] = json!(["Science Fiction"]); }
    tv.answer("/recommendations/watch-tonight/cards?", json!({"items":[a,b]}));
    assert_eq!(tv.last("pick")["options"], json!(["Anything","Science Fiction"]));
    click(&mut tv, 1);
    let (request, Work::Fetch { url, .. }) = tv.work(|w| matches!(w, Work::Fetch { .. })) else { unreachable!() };
    assert_eq!(url, format!("{HOME}/api/v2/recommendations/watch-tonight/cards?mode=discover&limit=20&genres=Science+Fiction&exclude_ids=a%2Fb&exclude_ids=b%2Bc"));
    tv.f.answer(request, 200, json!({"items":[movie("third")],"paging_limited":true,"has_more":true,"is_cold":false}));
    for title in ["a/b", "b+c", "third"] {
        assert_eq!(tv.last("pick")["title"], title);
        click(&mut tv, 1);
    }
    assert_eq!(tv.last("pick")["title"], "No more suggestions");
    tv.drain();
    assert!(tv.queue.is_empty());
}
