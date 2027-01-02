use super::*;

mod marks;

fn layout() -> Value {
    json!({"sections":[{"id":"cw","title":"Continue Watching","section_type":"continue_watching"}]})
}

fn episode(title: &str) -> Value {
    json!({"items":[{"content_id":"e","type":"episode","series_id":"s","title":title,"series_title":title,
        "season_number":1,"episode_number":2,"still_url":"/frame","still_is_episode_still":true,
        "overview":"Story","logo_url":"/logo","progress_updated_at":"2026-02-11T00:00:00Z"}]})
}

fn load(tv: &mut Tv) {
    tv.show("rails","home");
    tv.answer("/images/capabilities",json!({}));
    tv.answer("/home/layout",layout());
    tv.answer("/home/sections/cw/items",episode("First"));
}

#[test]
fn cold_home_failure_reveals_retry_and_does_not_cache_success() {
    let mut tv = Tv::new();
    tv.show("rails","home");
    tv.answer("/images/capabilities",json!({}));
    let read = tv.fetch("/home/layout");
    tv.f.answer(read,503,json!({}));
    let failed = tv.last("rails");
    assert_eq!(failed["empty"]["title"],"Something went wrong");
    let now = std::time::Instant::now();
    let mut app = crate::pages::App::new(crate::core::Core::fixture());
    app.take(crate::view::Message::Start(crate::start::Step { kind:crate::start::Kind::None, ..Default::default() }),now);
    app.take(crate::view::Message::read("rails","home".into(),&failed.to_string()).unwrap(),now);
    assert!(app.launch_ready());
    assert!(!app.home_visible());

    tv.show("grid","search");
    tv.show("rails","home");
    assert!(tv.pages("rails").is_empty(), "failed Home was reused as cached content");
    tv.answer("/home/layout",json!({"sections":[]}));
    let empty = tv.last("rails");
    assert_eq!(empty["empty"]["title"],"Nothing to watch yet");
}

#[test]
fn simultaneous_home_retries_issue_one_read_and_recover_with_rows() {
    let mut tv = Tv::new();
    tv.show("rails","home");
    tv.answer("/images/capabilities",json!({}));
    let failed = tv.fetch("/home/layout");
    tv.f.answer(failed,503,json!({}));
    tv.last("rails");

    tv.act("railsRetry",&[]);
    tv.act("railsRetry",&[]);
    let read = tv.fetch("/home/layout");
    assert!(!tv.queue.iter().any(|(_, work)| matches!(work,Work::Fetch { url, .. } if url.ends_with("/home/layout"))));
    tv.f.answer(read,200,layout());
    tv.answer("/home/sections/cw/items",episode("Recovered"));
    let frame = tv.last("rails");
    assert_eq!(frame["rows"][0]["cards"][0]["id"],"e");
    assert!(frame["empty"].is_null());
}

#[test]
fn home_retry_paints_the_title_immediately_and_holds_it_through_quick_presses() {
    use crate::{draw, view::Message, Key};
    use std::time::{Duration, Instant};

    let now = Instant::now();
    let at = |ms| now + Duration::from_millis(ms);
    let mut tv = Tv::new();
    tv.show("rails", "home");
    tv.answer("/images/capabilities", json!({}));
    let failure = tv.fetch("/home/layout");
    tv.f.answer(failure, 503, json!({}));

    let mut app = crate::pages::App::new(crate::core::Core::fixture());
    app.take(Message::Start(crate::start::Step { kind: crate::start::Kind::None, ..Default::default() }), now);
    let deliver = |app: &mut crate::pages::App, data: Value, when| {
        app.take(Message::read("rails", "home".into(), &data.to_string()).unwrap(), when);
    };
    let mut ui = draw::Ui::fixture();
    let mut paint = |app: &mut crate::pages::App, ms| {
        ui.now = at(ms);
        draw::paint_text(|| app.draw(&mut ui))
    };
    deliver(&mut app, tv.last("rails"), now);
    assert!(paint(&mut app, 0).iter().any(|run| run.text == "Retry"));
    assert!(app.key(Key::Ok, at(1)));
    tv.act("railsRetry", &[]);
    tv.answer("/home/layout", layout());
    let items: Vec<_> = (0..3).map(|n| json!({
        "content_id": format!("film{n}"), "type": "movie", "title": format!("Film {n}"),
        "backdrop_url": format!("/picture{n}"), "logo_url": format!("/logo{n}")
    })).collect();
    tv.answer("/home/sections/cw/items", json!({ "items": items }));
    let recovered = tv.last("rails");
    let cards = recovered["rows"][0]["cards"].as_array().unwrap();
    assert_eq!(cards.len(), 3);
    assert!(cards.iter().all(|card| !text(&card["hero"]["backdrop"]).is_empty()));
    let titles: Vec<_> = cards.iter().map(|card| text(&card["hero"]["title"]).to_owned()).collect();
    assert!(titles.iter().all(|title| !title.is_empty()));
    deliver(&mut app, recovered, at(100));

    // Nothing completes in the fixture cache. Only the hero uses this title face.
    let mut heading = |app: &mut crate::pages::App, ms| -> Vec<String> {
        paint(app, ms).into_iter().filter_map(|run| (run.font == draw::face(76, 900)).then_some(run.text)).collect()
    };
    assert_eq!(heading(&mut app, 100), [titles[0].clone()]);
    for ms in [115, 145] {
        assert!(app.key(Key::Right, at(ms)));
        assert_eq!(heading(&mut app, ms), [titles[0].clone()]);
    }
    assert_eq!(heading(&mut app, 344), [titles[0].clone()]);
    assert_eq!(heading(&mut app, 345), [titles[2].clone()]);
}

#[test]
fn home_draws_episode_heading_with_blank_series_name_on_first_load() {
    paint_episode_heading("cold");
}

#[test]
fn home_draws_episode_heading_with_blank_series_name_after_refill() {
    paint_episode_heading("refill");
}

#[test]
fn home_draws_episode_heading_with_blank_series_name_after_retry() {
    paint_episode_heading("retry");
}

fn paint_episode_heading(path: &str) {
    use crate::{draw, pictures::Fit, view::Message, Key};
    use std::time::{Duration, Instant};

    for logo in ["missing", "failed", "late"] {
        let now = Instant::now();
        let at = |ms| now + Duration::from_millis(ms);
        let mut tv = Tv::new();
        tv.show("rails", "home");
        tv.answer("/images/capabilities", json!({}));
        // Resolve the viewer's appearance setting before exercising logo completion.
        tv.answer("/settings/values/effective", json!({"items":[]}));
        let mut app = crate::pages::App::new(crate::core::Core::fixture());
        app.take(Message::Start(crate::start::Step { kind: crate::start::Kind::None, ..Default::default() }), now);
        let deliver = |app: &mut crate::pages::App, data: &Value, when| {
            app.take(Message::read("rails", "home".into(), &data.to_string()).unwrap(), when);
        };
        let mut ui = draw::Ui::fixture();
        ui.now = now;
        if path == "retry" {
            let read = tv.fetch("/home/layout");
            tv.f.answer(read, 503, json!({}));
            deliver(&mut app, &tv.last("rails"), now);
            assert!(draw::paint_text(|| app.draw(&mut ui)).iter().any(|run| run.text == "Retry"));
            assert!(app.key(Key::Ok, at(1)));
            tv.act("railsRetry", &[]);
        } else if path == "refill" {
            let mut empty = Tv::new();
            empty.show("rails", "home");
            empty.answer("/images/capabilities", json!({}));
            empty.answer("/home/layout", json!({"sections":[]}));
            deliver(&mut app, &empty.last("rails"), now);
            draw::paint_text(|| app.draw(&mut ui));
        }
        tv.answer("/home/layout", layout());
        let mut row = episode("Episode name");
        let item = &mut row["items"][0];
        item["series_title"] = json!(if logo == "missing" { "" } else { " \t" });
        item["series_backdrop_url"] = json!("/picture");
        if logo == "missing" { item.as_object_mut().unwrap().remove("logo_url"); }
        tv.answer("/home/sections/cw/items", row);
        let populated = tv.last("rails");
        let hero = &populated["rows"][0]["cards"][0]["hero"];
        assert!(text(&hero["backdrop"]).ends_with("/picture"));
        let url = text(&hero["logo"]);
        assert_eq!(url.is_empty(), logo == "missing");
        if logo == "failed" { ui.art.seed(url, 880, 162, Fit::Whole, None, now); }
        deliver(&mut app, &populated, at(100));
        for ms in [100, 301] {
            ui.now = at(ms);
            let words = draw::paint_text(|| app.draw(&mut ui));
            let headings: Vec<_> = words.iter().filter(|run| run.font == draw::face(76, 900)
                && run.x == 88.0 && (260.0..422.0).contains(&run.y))
                .map(|run| run.text.as_str()).collect();
            assert_eq!(headings, ["Episode name"], "{path}, {logo}, draw at {ms} ms");
            // The first Continue Watching card is 198 px high at y=680.
            let captions: Vec<_> = words.iter().filter(|run| run.font == draw::face(22, 600)
                && run.x == 88.0 && run.y == 899.0).map(|run| run.text.as_str()).collect();
            assert_eq!(captions, ["Episode name"], "{path}, {logo}, draw at {ms} ms");
            let metadata: Vec<_> = words.iter().filter(|run| run.font == draw::face(24, 500)
                && run.y == 435.0).map(|run| run.text.as_str()).collect();
            assert_eq!(metadata, ["S01 · E02"], "{path}, {logo}, draw at {ms} ms");
        }
    }
}

#[test]
fn partial_home_retries_only_the_same_viewers_missing_progress_and_respects_empty_rows() {
    let mut tv = Tv::new();
    let mut rows = layout();
    rows["sections"].as_array_mut().unwrap().push(json!({
        "id":"next","section_type":"next_up","title":"Next Up"}));
    for (i, code, name) in [(0,200,"First"),(1,503,"First"),(2,503,"First"),
        (3,200,"Recovered"),(4,200,""),(5,503,""),(6,200,"Again"),(7,403,"")] {
        tv.show("rails","home");
        if i==0 { tv.answer("/images/capabilities",json!({})); }
        tv.answer("/home/layout",rows.clone());
        let progress = tv.fetch("/home/sections/cw/items");
        let mut next = episode(&format!("Episode {i}"));
        next["items"][0]["content_id"] = json!("next-episode");
        tv.answer("/home/sections/next/items",next);
        tv.f.answer(progress,code,if name.is_empty() || code != 200 { json!({"items":[]}) } else { episode(name) });
        let frame = tv.last("rails");
        let visible = frame["rows"].as_array().unwrap();
        assert_eq!(visible.len(), if name.is_empty() {1} else {2},"refresh {i}");
        if !name.is_empty() { assert_eq!(visible[0]["cards"][0]["title"],name); }
        assert_eq!(visible.last().unwrap()["cards"][0]["title"],format!("Episode {i}"));
        let who = tv.app.ui.session().unwrap();
        assert_eq!(tv.app.recent_home_rails(&who).is_empty(),code != 200);
    }
}

#[test]
fn first_paint_waits_for_neither_settings_nor_logos_and_late_preferences_lose() {
    let mut tv = Tv::new();
    load(&mut tv);
    let frame = tv.last("rails");
    let card = &frame["rows"][0]["cards"][0];
    assert_eq!(card["hold"], json!({"name":"cardMenu","args":["cw","e"]}));
    assert_eq!(card["image"], "");
    assert_eq!(card["hero"]["overview"], "");
    assert_eq!(card["hero"]["logo"], "");
    tv.app.choose_title_art(false);
    tv.app.choose_spoilers(true,false);
    tv.answer("/settings/values/effective",json!({"items":[]}));
    let next = tv.last("rails");
    let card = &next["rows"][0]["cards"][0];
    assert_eq!(card["image"], "");
    assert_eq!(card["hero"]["overview"], "Story");
    assert_eq!(card["hero"]["logo"], "");
    tv.app.choose_title_art(true);
    assert!(text(&tv.last("rails")["rows"][0]["cards"][0]["hero"]["logo"]).ends_with("/logo"));
    tv.drain();
    assert!(tv.queue.is_empty());
}

#[test]
fn launch_home_marks_title_art_ready_on_reply_and_keeps_it_for_cached_rows() {
    for show in [false, true] {
        let mut tv = Tv::new();
        load(&mut tv);
        assert_eq!(tv.last("rails")["title_art_pending"], true);

        tv.answer("/settings/values/effective", json!({"items":[{"key":"ui.title_art","value":show}]}));
        let frame = tv.last("rails");
        assert_eq!(frame["title_art_pending"], false);
        assert_eq!(text(&frame["rows"][0]["cards"][0]["hero"]["logo"]).ends_with("/logo"), show);

        // The next visit can paint the cached rows without making another appearance request.
        tv.show("rails", "home");
        assert_eq!(tv.last("rails")["title_art_pending"], false);
        tv.drain();
        assert!(!tv.queue.iter().any(|(_, work)| matches!(work,
            Work::Fetch { url, .. } if url.contains("/settings/values/effective") && url.contains("ui.title_art"))));
    }
}

#[test]
fn launch_home_releases_title_art_wait_after_a_failed_read_and_can_retry() {
    for legacy in [false, true] {
        let mut tv = Tv::new();
        load(&mut tv);
        assert_eq!(tv.last("rails")["title_art_pending"], true);

        let read = tv.fetch("/settings/");
        tv.f.answer(read, if legacy { 422 } else { 503 }, json!({}));
        if legacy {
            let spoilers = tv.fetch("/settings/values/effective?keys=catalog.hide_unwatched_episode_images");
            tv.f.answer(spoilers, 503, json!({}));
            let art = tv.fetch("/settings/values/effective?keys=ui.title_art");
            tv.f.answer(art, 503, json!({}));
        }
        let fallback = tv.last("rails");
        assert_eq!(fallback["title_art_pending"], false);
        assert!(text(&fallback["rows"][0]["cards"][0]["hero"]["logo"]).ends_with("/logo"));

        tv.show("rails", "home");
        let retrying = tv.last("rails");
        assert_eq!(retrying["title_art_pending"], false);
        assert_eq!(retrying["rows"][0]["cards"][0]["hero"]["logo"], "");
        tv.answer("/settings/values/effective", json!({"items":[{"key":"ui.title_art","value":true}]}));
        let updated = tv.last("rails");
        assert_eq!(updated["title_art_pending"], false);
        assert!(text(&updated["rows"][0]["cards"][0]["hero"]["logo"]).ends_with("/logo"));
    }
}

#[test]
fn appearance_retries_transient_failures_and_old_servers_can_read_only_the_logo_key() {
    let mut tv = Tv::new();
    load(&mut tv);
    let first = tv.fetch("/settings/");
    tv.f.answer(first,503,json!({}));
    let frame = tv.last("rails");
    assert_eq!(frame["rows"][0]["cards"][0]["image"], "");
    assert!(!text(&frame["rows"][0]["cards"][0]["hero"]["logo"]).is_empty());
    tv.show("rails","home");
    let second = tv.fetch("/settings/");
    tv.f.answer(second,422,json!({}));
    let unsupported = tv.fetch("/settings/values/effective?keys=catalog.hide_unwatched_episode_images");
    tv.f.answer(unsupported,422,json!({}));
    let (third,work) = tv.work(|w| matches!(w,Work::Fetch { url,.. } if url.contains("/settings/")));
    assert!(matches!(work,Work::Fetch { url,.. } if url.ends_with("?keys=ui.title_art")));
    tv.f.answer(third,200,json!({"items":[{"key":"ui.title_art","value":false}]}));
    let frame = tv.last("rails");
    assert_eq!(frame["rows"][0]["cards"][0]["hero"]["logo"],"");
    assert!(text(&frame["rows"][0]["cards"][0]["image"]).ends_with("/frame"));
}

#[test]
fn retired_home_and_settings_cannot_replace_the_new_viewers_snapshot() {
    let mut tv = Tv::new();
    tv.show("rails","home");
    tv.answer("/images/capabilities",json!({}));
    tv.answer("/home/layout",layout());
    let old = tv.fetch("/home/sections/");
    let old_settings = tv.fetch("/settings/");
    tv.switch();
    load(&mut tv);
    tv.pages("");
    tv.f.answer(old,200,episode("Retired"));
    tv.f.answer(old_settings,200,json!({"items":[]}));
    assert!(tv.pages("rails").is_empty());
    let who = tv.app.ui.session().unwrap();
    assert_eq!(tv.app.recent_home_rails(&who)[0]["items"][0]["Name"],"First");
    tv.app.outdate_home_rails(&who);
    assert!(tv.app.recent_home_rails(&who).is_empty());
    tv.show("rails", "home");
    assert_eq!(tv.last("rails")["rows"][0]["cards"][0]["title"], "First");
    tv.answer("/home/layout", layout());
    let refresh = tv.fetch("/home/sections/");
    tv.app.forget_home_rails(HOME, "unrelated");
    tv.app.forget_home_rails(&format!("{HOME}/other"), "reader");
    assert!(tv.app.cached_home_rails(&who).is_some());
    tv.app.forget_home_rails(&format!(" {HOME}/// "), "reader");
    tv.f.answer(refresh, 200, episode("Forgotten"));
    assert!(tv.pages("rails").is_empty());
    assert!(tv.app.cached_home_rails(&who).is_none());
}

#[test]
fn series_uses_recent_home_progress_before_the_server_target_until_outdated() {
    use crate::runtime::details::Details;

    for (outdated, expected) in [(false, "e"), (true, "other")] {
        let mut tv = Tv::new();
        load(&mut tv);
        let ui = tv.app.ui.clone();
        let who = ui.session().unwrap();
        let browse = Rc::new(tv.app.clone());
        let home = Rc::downgrade(&browse);
        ui.bind_recent(move |who| home.upgrade().unwrap().recent_home_rails(who));
        if outdated { tv.app.outdate_home_rails(&who); }

        let series = json!({"Id":"s","Type":"Series","LibraryId":"4","Name":"Title"});
        ui.cards(&who).unwrap().borrow_mut().card(&series, false, false).unwrap();
        let details = Details::with_browse(ui.clone(),tv.app.clone());
        tv.app.on_show("series");
        ui.begin_page("series", "s");
        details.on_show("series");
        assert!(details.show("series", "s"));
        tv.reply("photoWidths", json!(false));
        tv.reply("titleDetails", json!({"item":{"content_id":"s","type":"series",
            "play_content_id":"other","play_season_number":1}}));
        tv.reply("seasons", json!([{"id":"one","season_number":1}]));
        tv.reply("episodes", json!([
            {"content_id":"other","season_number":1,"episode_number":1},
            {"content_id":"e","season_number":1,"episode_number":2,
                "duration_seconds":900,"user_data":{"position_seconds":90}}
        ]));
        tv.elapse(250);
        let (_, Work::Silo { command, .. }) = tv.work(|w| matches!(w,
            Work::Silo { command, .. } if command["op"] == "watch")) else { unreachable!() };
        assert_eq!(command["id"], expected);
        assert_eq!(command["library"], "4");
    }
}

#[test]
fn same_viewer_newer_visit_wins_even_with_an_identical_route() {
    let mut tv = Tv::new();
    tv.show("rails","home");
    tv.answer("/images/capabilities",json!({}));
    tv.answer("/home/layout",layout());
    let late = tv.fetch("/home/sections/");
    tv.show("rails","home");
    tv.answer("/home/layout",layout());
    tv.answer("/home/sections/",episode("Current"));
    tv.f.answer(late,200,episode("Old"));
    assert_eq!(tv.last("rails")["rows"][0]["cards"][0]["title"],"Current");
}

#[test]
fn undo_a_dismissal_refreshes_both_progress_rows_and_retires_the_earlier_refresh() {
    let mut tv = Tv::new();
    load(&mut tv);
    let mut layout = layout();
    layout["sections"].as_array_mut().unwrap().push(json!({
        "id":"next","section_type":"next_up","title":"Next Up"}));
    let mut next = episode("Following");
    next["items"][0]["content_id"] = json!("next-episode");
    tv.show("rails","home");
    tv.answer("/home/layout",layout.clone());
    tv.answer("/home/sections/cw/items",episode("First"));
    tv.answer("/home/sections/next/items",next.clone());
    tv.act("cardMenu",&[json!("cw"),json!("e")]);
    tv.choose(1);
    let removed = tv.fetch("/home/dismissals/continue_watching/e");
    tv.f.answer(removed,204,Value::Null);
    assert!(list(&tv.last("rails")["rows"]).is_empty());
    let earlier = tv.fetch("/home/layout");
    assert!(tv.app.ui.panel_is("Removed from Home"));
    tv.choose(1);
    let (undo, work) = tv.work(|w| matches!(w,Work::Fetch { method:"DELETE",.. }));
    assert!(matches!(work,Work::Fetch { url,body,heads,.. } if url.ends_with("/home/dismissals/continue_watching/e")
        && body.is_empty() && heads.contains("x-profile-id: one")));
    tv.f.answer(undo,204,Value::Null);
    tv.answer("/home/layout",layout);
    tv.answer("/home/sections/cw/items",episode("Back"));
    tv.answer("/home/sections/next/items",next);
    assert_eq!(list(&tv.last("rails")["rows"]).len(),2);
    tv.f.answer(earlier,200,json!({"sections":[]}));
    assert!(tv.pages("rails").is_empty());
}

#[test]
fn series_history_can_target_its_episode_only_and_a_viewer_switch_cancels_confirmation() {
    let mut tv = Tv::new();
    tv.show("grid","history");
    tv.answer("/images/capabilities",json!({}));
    tv.answer("/history?",json!({"items":[
        {"content_id":"show","type":"series","title":"A","watch":{"media_item_id":"episode:1"}},
        {"content_id":"other","type":"series","title":"B"},
        {"content_id":"bad","type":"series","title":"C","watch":{"media_item_id":"bad"}}]}));
    let p = tv.app.page().unwrap();
    assert_eq!(tv.app.history_target(&p,"show").as_deref(),Some("episode:1"));
    assert_eq!(tv.app.history_target(&p,"other"),None);
    assert_eq!(tv.app.history_target(&p,"bad"),None);
    tv.app.confirm_history(&p,"show","episode:1");
    let revision = tv.app.ui.current_panel();
    tv.switch();
    tv.app.ui.choose(revision,1);
    tv.drain();
    assert!(!tv.queue.iter().any(|(_,w)| matches!(w,Work::Fetch { method:"POST",.. })));
}

#[test]
fn history_removal_is_confirmed_and_scoped_to_one_item_with_no_watch_write() {
    let mut tv = Tv::new();
    tv.show("grid","history");
    tv.answer("/images/capabilities",json!({}));
    tv.answer("/history?",episode("First"));
    assert_eq!(tv.last("grid")["cards"][0]["hold"]["name"],"titleMenu");
    for (choice,status) in [(0,0),(1,403),(1,204)] {
        tv.act("titleMenu",&[json!("e")]);
        let menu = tv.last("panel");
        let n = list(&menu["lines"]).iter().position(|row| row["label"]=="Remove from History").unwrap();
        assert_eq!(n, 1);
        tv.choose(n);
        assert!(tv.app.ui.panel_is("Remove from History?"));
        tv.choose(choice);
        if choice==0 { continue }
        let (post, work) = tv.work(|w| matches!(w,Work::Fetch { method:"POST",.. }));
        let Work::Fetch { url,heads,body,.. } = work else { unreachable!() };
        assert!(url.ends_with("/history/remove") && heads.contains("x-profile-id: one"));
        assert_eq!(serde_json::from_str::<Value>(&body).unwrap(), json!({"targets":[{"content_id":"e","scope":"item"}]}));
        tv.f.answer(post,status,Value::Null);
    }
    tv.answer("/history?",json!({"items":[]}));
    assert!(list(&tv.last("grid")["cards"]).is_empty());
    tv.drain();
    assert!(tv.queue.iter().all(|(_,w)| !matches!(w,Work::Fetch { method:"PUT"|"DELETE"|"POST", .. }|Work::Silo {..})));
}

#[test]
fn dismissal_restores_on_refusal_and_removes_from_cache_only_on_success() {
    let mut tv = Tv::new();
    load(&mut tv);
    let who = tv.app.ui.session().unwrap();
    for status in [403,204] {
        tv.act("cardMenu",&[json!("cw"),json!("e")]);
        tv.choose(1);
        assert_eq!(tv.last("rails")["rows"],json!([]));
        assert_eq!(tv.app.recent_home_rails(&who).len(),1);
        let id = tv.fetch("/home/dismissals/continue_watching/e");
        tv.f.answer(id,status,Value::Null);
        assert_eq!(tv.app.recent_home_rails(&who).is_empty(),status == 204);
        assert_eq!(list(&tv.last("rails")["rows"]).is_empty(),status == 204);
    }
}

#[test]
fn child_bar_omits_requests_and_calendar_and_home_has_no_removal_action() {
    let mut who = viewer();
    who["profileIsChild"] = true.into();
    let mut tv = Tv::as_viewer(who);
    tv.app.bar();
    let first = tv.last("bar");
    assert!(list(&first["items"]).iter().all(|i| i["label"] != "Calendar"));
    assert_eq!(first["menu"][1][0]["call"],"openSettings");
    tv.drain();
    assert!(!tv.queue.iter().any(|(_,w)| matches!(w,Work::Fetch { url,.. } if url.ends_with("/requests/status"))));
    load(&mut tv);
    assert_eq!(tv.last("rails")["rows"][0]["cards"][0]["hold"], json!({"name":"titleMenu","args":["e"]}));
    tv.act("cardMenu",&[json!("cw"),json!("e")]);
    assert_eq!(tv.app.ui.current_panel(),0);
    tv.show("rails","requests");
    assert!(matches!(tv.app.ui.take(),Some(Effect::Failed(_,_,_))));
}

#[test]
fn library_defaults_follow_the_visible_order_and_retire_late_viewers() {
    let mut tv = Tv::new();
    tv.app.bar();
    let delayed = tv.native("libraries");
    tv.switch();
    tv.app.bar();
    tv.show("rails","movies");
    tv.reply("libraries",json!([{"id":3,"name":"Third","type":"movies"},{"id":1,"name":"First","type":"movies"}]));
    let bar = tv.last("bar");
    assert_eq!(bar["items"][2]["more"][0]["show"],json!(["rails","movies:3"]));
    assert_eq!(bar["items"][2]["more"][1]["show"],json!(["rails","movies:1"]));
    tv.fetch("/library/3/layout");
    tv.f.reply(delayed,json!({"ok":[{"id":2,"name":"Old viewer","type":"movies"}]}));
    assert!(tv.pages("bar").is_empty());

    tv.app.ui.forget();
    tv.app.forget();
    tv.f.replace(viewer());
    tv.app.bar();
    tv.reply("libraries",json!([{"id":4,"name":"Shows","type":"series"}]));
    let bar = tv.last("bar");
    assert!(!list(&bar["items"]).iter().any(|row| row["label"]=="Movies"));
    assert_eq!(bar["items"][2]["more"][1]["show"],json!(["grid","browse:series:4"]));
}

#[test]
fn bar_shares_discovery_uses_the_selected_library_and_hides_only_known_empty_collections() {
    let mut tv = Tv::new();
    tv.app.bar();
    tv.show("rails","movies:5");
    tv.reply("libraries",json!([{"id":2,"name":"East","type":"movies"},{"id":5,"name":"West","type":"mixed"}]));
    tv.answer("/requests/status",json!({"requests_enabled":true,"allowed":true,"state":"available"}));
    tv.answer("/recommendations/watch-tonight/cards",json!({}));
    tv.reply("profiles",json!([{"id":"one","avatarEmoji":"A"}]));
    for _ in 0..2 {
        let (id,Work::Silo { command,.. }) = tv.work(|w| matches!(w,Work::Silo { command,.. } if command["op"] == "collections"))
            else { panic!("expected collections") };
        let rows = if command["library"] == 2 { json!([]) } else { json!([{"id":"1"}]) };
        tv.f.reply(id,json!({"ok":rows}));
    }
    let bar = tv.last("bar");
    assert_eq!(bar["menu"][0][0]["label"],"Requests");
    assert!(list(&bar["menu"][1]).iter().all(|i| i["call"] != "switchProfile"));
    assert_eq!(list(&bar["items"][2]["more"][0]["more"]).len(),2);
    assert_eq!(bar["items"][2]["more"][1]["more"][2]["show"],json!(["grid","collections:movies:5"]));
    assert_eq!(bar["items"][4]["more"][3]["show"],json!(["pick",""]));
    let layout = tv.fetch("/library/5/layout");
    tv.f.answer(layout,404,json!({}));
    assert_eq!(tv.last("lead"),json!([["rails","movies:5"],["grid","browse:movies:5"]]));
    tv.drain();
    assert!(!tv.queue.iter().any(|(_,w)| matches!(w,Work::Silo { command,.. } if command["op"] == "libraries")));
}

#[test]
fn late_watched_action_never_repaints_after_switch() {
    let mut tv = Tv::new();
    load(&mut tv);
    tv.act("titleMenu",&[json!("e")]);
    tv.choose(0);
    let id = tv.native("setWatched");
    tv.switch();
    tv.f.reply(id,json!({"ok":null}));
    assert!(tv.app.ui.take().is_none());
}

#[test]
fn a_sidebar_child_report_restricts_the_current_session_and_retires_the_old_bar() {
    let mut tv = Tv::new();
    let old = tv.f.client.session().unwrap();
    tv.app.ui.begin_level("rails","home",1,false);
    tv.app.bar();
    tv.reply("profiles",json!([{"id":"one","isChild":true}]));
    assert!(tv.f.saved.active().is_some_and(|s| s["profileIsChild"] == true));
    assert!(tv.f.client.check(&old).is_err());
    let (mut refresh, mut home, mut withdrawn) = (false, false, false);
    while let Some(event) = tv.app.ui.take() {
        match event {
            Effect::Bar => refresh = true,
            Effect::Show(kind,id) if kind == "rails" && id == "home" => home = true,
            Effect::PhonesAway => withdrawn = true,
            Effect::Page(kind,_,doc) if kind == "bar" && withdrawn =>
                assert!(!doc["under"].as_str().is_some_and(|s| s.starts_with("PROFILE"))),
            _ => {}
        }
    }
    assert!(refresh && home && withdrawn);
}

#[test]
fn overlapping_arrange_visits_migrate_once_and_keep_the_confirmed_home_order() {
    use crate::runtime::{catalog::layout::{layout_key, write_local}, layout::Layout};
    let mut tv = Tv::new();
    let ui = tv.app.ui.clone();
    let editor = Layout::new(ui.clone(), tv.app.clone());
    let who = ui.session().unwrap();
    let key = layout_key(who.fields());
    write_local(&mut tv.f.saved.store.borrow_mut(), who.fields(), &json!({"order":["b","a"],"hidden":[]}));
    for _ in 0..2 {
        let snapshot = tv.app.with_home_cache(&who, |cache| {
            let rows = ["a","b"].map(|id| json!({"id":id,"title":id,"items":[{}]}));
            cache.store(&tv.f.saved.store.borrow(), who.fields(), rows.to_vec(), ui.now() as i64)
        }).unwrap();
        assert_eq!(snapshot[0]["id"], "b");
        editor.on_show("arrange");
        ui.begin_page("arrange", "");
        assert!(editor.show("arrange", ""));
        tv.reply("libraries", json!([]));
    }
    let flags = "/profile/sections/flags";
    let settings = "/profile/sections/settings?scope=home";
    let before = json!({"items":[{"id":"a"},{"id":"b","position":1}]});
    let after = json!({"items":[{"id":"b"},{"id":"a","position":1}]});
    let first = tv.fetch(flags);
    assert!(tv.queue.is_empty(), "the second visit must wait for the import");
    tv.f.answer(first, 200, json!({"scoped_override_replace":true}));
    tv.answer(settings, before.clone());
    tv.answer(settings, before);
    tv.answer("/profile/sections?scope=home", json!({"items":[]}));
    let (put, Work::Fetch { url, body, .. }) = tv.work(|w| matches!(w, Work::Fetch { method:"PUT", .. }))
        else { unreachable!() };
    assert!(url.ends_with("/profile/sections?scope=home"));
    assert_eq!(serde_json::from_str::<Value>(&body).unwrap()["listed_ids"], json!(["b","a"]));
    tv.f.io.deliver(put, Reply::Http(None));
    tv.f.tasks.drain();
    assert!(tv.f.saved.store.borrow().get(&key).is_some());
    tv.answer(settings, after.clone());
    assert!(tv.f.saved.store.borrow().get(&key).is_none());
    tv.answer(flags, json!({"scoped_override_replace":true}));
    tv.answer(settings, after);
    assert_eq!(tv.last("arrange")["rows"][0]["id"], "b");
    assert_eq!(tv.app.recent_home_rails(&who)[0]["id"], "b");
    tv.drain();
    assert!(tv.queue.is_empty());
}

#[test]
fn home_consumers_recheck_the_snapshot_owner_before_the_next_browse_visit() {
    for restricted in [true, false] {
        let mut tv = Tv::new();
        load(&mut tv);
        let old = tv.app.ui.session().unwrap();
        assert_eq!(tv.app.recent_home_rails(&old).len(), 1);
        if restricted {
            // The profile becomes restricted before the queued bar redraw.
            tv.app.bar();
            tv.reply("profiles", json!([{"id":"one","isChild":true}]));
        } else {
            // The same server, account and profile can sign back in.
            let mut next = viewer();
            next["accessToken"] = "replacement".into();
            next["refreshToken"] = "replacement-refresh".into();
            tv.f.replace(next);
        }
        let current = tv.app.ui.session().unwrap();
        assert!(tv.f.client.check(&old).is_err());
        assert_eq!(current.fields()["profileIsChild"], restricted);
        if restricted {
            assert!(tv.app.recent_home_rails(&current).is_empty());
        } else {
            assert!(!current.same_login(&old));
            let cached = tv.app.with_home_cache(&current, |cache| cache.cached(current.fields()).is_some()).unwrap();
            assert!(!cached);
        }
        load(&mut tv);
        assert!(tv.app.recent_home_rails(&old).is_empty());
        assert_eq!(tv.app.recent_home_rails(&current).len(), 1);
    }
}

fn show_rewatch(tv: &mut Tv, seconds: i32, first: bool) {
    tv.show("rails", "home");
    if first { tv.answer("/images/capabilities", json!({})); }
    tv.answer("/home/layout", json!({"sections":[{"id":"recent","title":"Recently Added","section_type":"latest"}]}));
    let mut row = episode("Rewatch");
    row["items"][0]["user_data"] = json!({"played":true,"duration_seconds":900,"position_seconds":seconds});
    tv.answer("/home/sections/recent/items", row);
    let frame = tv.last("rails");
    let card = &frame["rows"][0]["cards"][0];
    assert_eq!(card["watched"], true);
    assert_eq!(card["hero"]["overview"], "Story");
}

#[test]
fn unwatch_home_redraw_cannot_restore_progress_or_spoilers_from_cached_rows() {
    let mut tv = Tv::new();
    show_rewatch(&mut tv, 64, true);
    let cards = tv.app.ui.cards(&tv.app.ui.session().unwrap()).unwrap();
    let ticket = tv.request_unwatch("e");
    tv.f.reply(ticket, json!({"ok":null}));
    // The queued redraw paints cached rows before the next layout arrives.
    tv.redraw_after_unwatch();
    for frame in tv.pages("rails") {
        for card in list(&frame["rows"][0]["cards"]) {
            assert_eq!(card["watched"], false);
            assert_eq!(card["hero"]["overview"], "");
        }
    }
    let cards = cards.borrow();
    let item = cards.latest("e").unwrap().unwrap();
    assert_eq!(item["UserData"]["Played"], false);
    assert_eq!(item["UserData"]["PlaybackPositionTicks"], 0);
    assert!(cards.for_display(item).get("Overview").is_none());
}

#[test]
fn unwatch_home_refused_or_retired_reply_keeps_current_progress() {
    for retired in [false, true] {
        let mut tv = Tv::new();
        show_rewatch(&mut tv, 64, true);
        let who = tv.app.ui.session().unwrap();
        let cards = tv.app.ui.cards(&who).unwrap();
        let ticket = tv.request_unwatch("e");
        if retired { show_rewatch(&mut tv, 91, false); }
        let current = cards.borrow().latest("e").unwrap().unwrap().clone();
        assert_eq!(current["UserData"]["Played"], true);
        assert_eq!(current["UserData"]["PlaybackPositionTicks"], if retired { 910000000 } else { 640000000 });
        let rows = tv.app.recent_home_rails(&who);
        if retired {
            tv.f.reply(ticket, json!({"ok":null}));
        } else {
            tv.f.reply(ticket, json!({"error":{"status":403}}));
            assert!(matches!(tv.app.ui.take(), Some(Effect::Notice(_))));
        }
        assert!(tv.app.ui.take().is_none());
        assert_eq!(cards.borrow().latest("e").unwrap(), Some(&current));
        assert_eq!(tv.app.recent_home_rails(&who), rows);
    }
}

#[test]
fn watched_review_library_unmark_hides_spoilers_on_return_to_global_home() {
    let mut tv = Tv::new();
    show_rewatch(&mut tv, 64, true);
    let who = tv.app.ui.session().unwrap();
    let cards = tv.app.ui.cards(&who).unwrap();
    let mut local = cards.borrow().item("e", None).unwrap().unwrap().clone();
    local["LibraryId"] = "5".into();
    local["Name"] = "Library episode".into();
    local["Overview"] = "Library story".into();
    tv.app.ui.begin_page("grid", "browse:series:5");
    cards.borrow_mut().card(&local, false, false).unwrap();
    let ticket = tv.request_unwatch("e");
    tv.f.reply(ticket, json!({"ok":null}));
    tv.pages("");
    tv.show("rails", "home");
    let frame = tv.last("rails");
    let tile = &frame["rows"][0]["cards"][0];
    assert_eq!(tile["hero"]["overview"], "");
    assert_eq!(tile["watched"], false);
    let cards = cards.borrow();
    let global = cards.item("e", None).unwrap().unwrap();
    assert_eq!(global["UserData"]["PlaybackPositionTicks"], 0);
    assert_eq!(global["Overview"], "Story");
    assert_eq!(cards.item("e", Some("5")).unwrap().unwrap()["Overview"], "Library story");
}

#[test]
fn detached_home_save_repaints_and_projects_a_read_already_in_flight() {
    use crate::runtime::layout::Layout;
    for warm in [false, true] {
        let mut tv = Tv::new();
        if warm {
            load(&mut tv);
            tv.answer("/settings/values/effective", json!({"items":[]}));
            tv.pages("");
        }
        let ui = tv.app.ui.clone();
        let who = ui.session().unwrap();
        let editor = Layout::new(ui.clone(), tv.app.clone());
        editor.on_show("arrange");
        ui.begin_page("arrange", "");
        assert!(editor.show("arrange", ""));
        tv.reply("libraries", json!([]));
        let settings = "/profile/sections/settings?scope=home";
        let rows = json!({"items":[{"id":"cw","title":"Continue Watching"}]});
        tv.answer("/profile/sections/flags", json!({"scoped_override_replace":true}));
        tv.answer(settings, rows.clone());
        assert!(editor.action("arrangeShow", &[json!("cw")]));
        tv.answer(settings, rows);
        tv.answer("/profile/sections?scope=home", json!({"items":[]}));
        let (put, _) = tv.work(|w| matches!(w, Work::Fetch { method:"PUT", .. }));
        editor.on_show("rails");
        tv.show("rails", "home");
        if !warm {
            tv.answer("/images/capabilities", json!({}));
            tv.answer("/settings/values/effective", json!({"items":[]}));
        }
        let stale = tv.fetch("/home/layout");
        tv.pages("");
        tv.f.answer(put, 204, Value::Null);
        if warm { assert_eq!(tv.last("rails")["rows"], json!([])); }
        tv.f.answer(stale, 200, layout());
        tv.answer("/home/sections/cw/items", episode("Late"));
        assert_eq!(tv.last("rails")["rows"], json!([]));
        assert!(tv.app.cached_home_rails(&who).unwrap().is_empty());

        // A later read has its own authority, including edits from another device.
        tv.show("rails", "home");
        tv.answer("/home/layout", layout());
        tv.answer("/home/sections/cw/items", episode("Fresh"));
        assert_eq!(tv.last("rails")["rows"][0]["cards"][0]["title"], "Fresh");
    }
}

#[test]
fn episode_menus_open_the_parent_show() {
    for (details, stale) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut tv = Tv::new();
        load(&mut tv);
        let page = crate::runtime::details::Details::new(tv.app.ui.clone());
        if details {
            tv.app.on_show("film");
            tv.app.ui.begin_level("film", "e", 2, false);
            page.on_show("film");
            assert!(page.show("film", "e"));
            tv.f.tasks.drain();
            assert!(page.action("more", &[json!("e")]));
        } else {
            tv.act("cardMenu", &[json!("cw"), json!("e")]);
        }
        let panel = tv.last("panel");
        let choices = list(&panel["lines"]);
        let index = choices.iter().position(|line| line["label"] == "Go to Series").unwrap();
        assert_eq!(choices[index]["more"], true);
        if stale {
            let revision = tv.app.ui.current_panel();
            tv.app.ui.begin_page("rails", "home");
            tv.app.ui.choose(revision, index);
            assert!(tv.pages("go").is_empty());
        } else {
            tv.choose(index);
            assert_eq!(tv.app.ui.current_panel(), 0);
            assert_eq!(tv.last("go"), json!(["series","s"]));
        }
    }
}

#[test]
fn show_links_need_an_episode_and_respect_the_viewer() {
    for item in [json!({"Type":"Episode"}), json!({"Type":"Episode","SeriesId":"  "}),
                 json!({"Type":"Movie","SeriesId":"s"}), json!({"Type":"Episode","SeriesId":1})] {
        assert_eq!(titles::parent_show(&item), None);
    }
    for guest in [false, true] {
        let mut who = viewer();
        who["profileIsChild"] = (!guest).into();
        let mut tv = Tv::as_viewer(who);
        load(&mut tv);
        let mut page = tv.app.page().unwrap();
        if guest {
            let loan = crate::runtime::client::fixture::as_loan(viewer());
            page.who = tv.app.ui.client().loan(loan, Rc::new(||{})).unwrap();
        }
        tv.app.menu(&page, &json!({"Type":"Episode","Id":"e","SeriesId":" s "}), None);
        let panel = tv.last("panel");
        let choices = list(&panel["lines"]);
        assert!(choices.iter().all(|l| l["label"] != "Watch Together" && l["label"] != "Remove from Continue Watching"));
        let index = choices.iter().position(|l| l["label"] == "Go to Series").unwrap();
        if guest { page.who.end_loan(); }
        tv.choose(index);
        if guest { assert!(tv.pages("go").is_empty()); }
        else { assert_eq!(tv.last("go"), json!(["series","s"])); }
    }
}

#[test]
fn progress_menu_uses_local_play_and_preserves_focus_when_membership_arrives() {
    let mut tv = Tv::new();
    load(&mut tv);
    tv.act("cardMenu", &[json!("cw"),json!("e")]);
    let panel = tv.last("panel");
    assert_eq!(panel["lines"][0]["label"], "Play");
    assert_eq!(panel["lines"][1]["label"], "Remove from Continue Watching");
    let page = tv.app.page().unwrap();
    let item = json!({"Id":"e","Type":"Episode","UserData":{"PlaybackPositionTicks":600000000},"RunTimeTicks":6000000000_i64});
    tv.app.menu(&page, &item, Some("Continue Watching"));
    assert_eq!(tv.last("panel")["lines"][0]["label"], "Resume");
}

#[test]
fn episode_membership_appends_to_the_live_menu_and_late_reads_cannot_reopen_it() {
    for stale in [false, true] {
        let mut tv = Tv::new();
        load(&mut tv);
        tv.act("cardMenu", &[json!("cw"),json!("e")]);
        let before = tv.last("panel");
        tv.reply("personalLists", json!(true));
        if stale { tv.back(); tv.pages(""); }
        for _ in 0..2 {
            let (ticket, Work::Silo { command, .. }) = tv.work(|w| matches!(w,
                Work::Silo { command, .. } if command["op"] == "membership")) else { unreachable!() };
            assert_eq!(command["id"], "e");
            tv.f.reply(ticket, json!({"ok":command["list"] == "favorites"}));
        }
        if stale {
            assert!(tv.pages("panel").is_empty());
            continue
        }
        let after = tv.last("panel");
        let choices = list(&after["lines"]);
        assert!(choices.starts_with(list(&before["lines"])));
        assert_eq!(choices[choices.len()-2]["label"], "Add to Watchlist");
        assert_eq!(choices.last().unwrap()["label"], "Remove from Favorites");
        tv.choose(choices.len()-1);
        let (_, Work::Silo { command, .. }) = tv.work(|w| matches!(w,
            Work::Silo { command, .. } if command["op"] == "setMembership")) else { unreachable!() };
        assert_eq!(command["id"], "e");
        assert_eq!(command["list"], "favorites");
        assert_eq!(command["enabled"], false);
    }
}

#[test]
fn media_play_resolves_the_focused_copy_and_cancels_on_another_visit() {
    for stale in [false,true] {
        let mut tv = Tv::new();
        let ui = tv.app.ui.clone();
        ui.begin_page("grid","search");
        let who = ui.session().unwrap();
        let cards = ui.cards(&who).unwrap();
        for library in ["east","west"] {
            let item = json!({"Id":"m","Name":"Title","Type":"Movie","LibraryId":library});
            cards.borrow_mut().card(&item, false, false).unwrap();
        }
        tv.act("focusedPlay", &[json!("m"),json!("east")]);
        let (watch, Work::Silo { command,.. }) = tv.work(|w| matches!(w,
            Work::Silo { command,.. } if command["op"] == "watch")) else { unreachable!() };
        assert_eq!(command["library"], "east");
        let detail = tv.native("catalogItem");
        if stale { ui.begin_page("rails","home"); }
        tv.f.reply(watch, json!({"ok":{"versions":[{"file_id":1}],"user_data":{"position_seconds":0}}}));
        tv.f.reply(detail, json!({"ok":{"content_id":"m","title":"Title","type":"movie"}}));
        let mut started = false;
        while let Some(effect) = ui.take() {
            if let Effect::PlayReady(_, item, ..) = effect {
                assert_eq!(item["LibraryId"], "east");
                started = true;
            }
        }
        assert_eq!(started, !stale);
    }
}

#[test]
fn sidebar_retains_switch_and_preferences_and_filters_household_actions() {
    for kind in ["child","unknown","adult","first"] { for pin in [false,true] {
        let mut session = viewer();
        if kind=="child" { session["profileIsChild"]=true.into(); }
        if kind=="unknown" || kind=="first" { session.as_object_mut().unwrap().remove("profileIsChild"); }
        if kind=="first" {
            for k in ["profileId","profileToken"] { session.as_object_mut().unwrap().remove(k); }
        }
        let tv=Tv::as_viewer(session);
        if pin { tv.f.saved.store.borrow_mut().set("silo-webos-child-pin-v1".into(),"set".into()); }
        tv.app.bar();
        let bar=tv.last("bar");
        let actions=bar["menu"][1].as_array().unwrap();
        let has=|call:&str| actions.iter().any(|a| a["call"]==call);
        assert!(has("switchProfile") && actions.iter().any(|a| a["icon"]=="settings"));
        let limited = !pin && matches!(kind,"child"|"unknown");
        assert_eq!(has("changeAccount"),!limited);
        assert_eq!(has("signOut"),!limited);
    }}
}

fn progress_hold(scope: Option<&str>, refresh: Option<&str>) {
    let mut tv = Tv::new();
    let load = |tv: &mut Tv, library: Option<&str>, cold: bool| {
        tv.show("rails","home");
        if cold { tv.answer("/images/capabilities",json!({})); }
        tv.answer("/home/layout",layout());
        tv.answer("/home/sections/cw/items",json!({"library_id":library,"items":[{
            "content_id":"m","type":"movie","title":"Known","progress_updated_at":"2026-02-11T00:00:00Z",
            "duration_seconds":600,"position_seconds":65
        }]}));
        tv.last("rails")
    };
    let frame = load(&mut tv, scope, true);
    let card = serde_json::from_value(frame["rows"][0]["cards"][0].clone()).unwrap();
    let crate::pages::Did::Title(_, _, Some(menu)) = crate::pages::Did::card(&card) else { panic!() };
    if refresh.is_some() { load(&mut tv, refresh, false); }
    tv.act(&menu.name, &menu.args);
    if refresh.is_some() && refresh != scope {
        assert!(tv.pages("panel").is_empty(), "replacement offered Resume");
        assert_eq!(tv.app.ui.current_panel(), 0);
        return
    }
    assert_eq!(tv.last("panel")["lines"][0]["label"], "Resume");
    tv.choose(0);
    for op in ["watch","catalogItem"] {
        let (id,Work::Silo { command,.. }) = tv.work(|w| matches!(w,Work::Silo { command,.. } if command["op"] == op)) else { panic!() };
        assert_eq!(command["library"].as_str(), scope);
        let data = if op == "watch" { json!({"versions":[{"file_id":11}],"user_data":{"position_seconds":65}}) }
            else { json!({"content_id":"m","type":"movie","title":" "}) };
        tv.f.reply(id,json!({"ok":data}));
    }
    tv.f.tasks.drain();
    while let Some(effect) = tv.app.ui.take() {
        if let Effect::PlayReady(_, item, start, _, watch) = effect {
            assert_eq!(item["LibraryId"].as_str(), scope);
            assert_eq!(start.as_f64(), Some(65.0));
            assert_eq!(watch["versions"][0]["file_id"], 11);
            assert_eq!(item["Name"], "Known");
            return
        }
    }
    panic!("missing Resume");
}

#[test]
fn whole_class_progress_scoped() {
    progress_hold(Some("4"), Some("5"));
    progress_hold(Some("4"), Some("4"));
    progress_hold(Some("4"), None);
}

#[test]
fn whole_class_progress_global() {
    progress_hold(None, Some("5"));
    progress_hold(None, None);
}

#[test]
fn whole_class_resume_blank_catalog() { progress_hold(Some("4"), None); }
