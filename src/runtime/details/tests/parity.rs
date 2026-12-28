// Hold the actual Watch or episode response across a navigation boundary.
use super::*;
use super::review::{automatic, focus_four, no_play, series, visit, watch_at, watch_for_at};

#[test]
fn film_reentry_withholds_old_options_then_reuses_only_the_new_watch() {
    let (mut f, pages) = setup(false);
    let read = film_visit(&mut f, &pages, None);
    reply(&mut f, read, watch_at(14));
    automatic(&pages, &mut f);
    assert_eq!(ready(&pages).1.as_f64(), Some(0.0));

    let next = film_visit(&mut f, &pages, None);
    let loading = last_page(&pages, "film");
    assert_eq!(loading["options"], false);
    pages.action("options", &[json!("m")]);
    assert!(!pages.ui.panel_is("Playback Options"));
    reply(&mut f, next, watch_at(62));
    assert_eq!(last_page(&pages, "film")["resume"], true);
    automatic(&pages, &mut f);
    let (_, at, _, fresh) = ready(&pages);
    assert_eq!(at.as_f64(), Some(62.0));
    assert_eq!(fresh["user_data"]["position_seconds"], 62);
    assert!(f.io.take().is_none());
}

#[test]
fn a_newer_watch_or_forgotten_viewer_retires_an_early_play() {
    for forget in [false, true] {
        let (mut f, pages) = setup(false);
        let id = film_visit(&mut f, &pages, Some("4"));
        automatic(&pages, &mut f);
        no_play(&pages);
        if forget {
            pages.ui.forget();
            pages.forget();
        } else {
            let ui = pages.ui.clone();
            let next = f.launch(move |client| async move {
                playback::get_watch_detail(&ui, &client.session().unwrap(),
                    &json!({"Id":"m","LibraryId":"4"}), true).await
            });
            let read = f.operation("watch").0;
            reply(&mut f, read, watch_at(0));
            assert_eq!(next.take().unwrap()["user_data"]["position_seconds"], 0);
        }
        reply(&mut f, id, watch_at(70));
        no_play(&pages);
        if forget {
            visit(&pages, "film", "m", 1, true);
            let fresh = pages.film("m").unwrap();
            assert!(fresh.detail.get("LibraryId").is_none());
            assert!(fresh.watch.is_none());
            assert_eq!(fresh.choices, json!({}));
        }
    }
}

#[test]
fn watch_cache_separates_accounts_even_when_profile_and_library_match() {
    let (mut f, pages) = setup(false);
    for name in ["local", "other"] {
        if name == "other" {
            let mut account = viewer();
            account["userId"] = name.into();
            f.replace(account);
        }
        let ui = pages.ui.clone();
        let twice = f.launch(move |client| async move {
            let who = client.session().unwrap();
            let item = json!({"Id":"m","LibraryId":"a/+"});
            let first = playback::get_watch_detail(&ui, &who, &item, false).await.unwrap();
            let hit = playback::get_watch_detail(&ui, &who, &item, false).await.unwrap();
            assert_eq!(first, hit);
            hit
        });
        let (id, command) = f.operation("watch");
        assert_eq!(command["id"], "m");
        assert_eq!(command["device"], "fixture");
        assert_eq!(command["library"], "a/+");
        reply(&mut f, id, json!({"title":name,"versions":[]}));
        assert_eq!(twice.take()["title"], name);
        assert!(f.io.take().is_none());
    }
}

#[test]
fn legacy_parts_keep_catalog_order_but_only_the_first_disc_can_start() {
    let (mut f, pages) = setup(false);
    let mut watch = fixture_watch_for("m");
    for (i, file) in watch["versions"].as_array_mut().unwrap().iter_mut().enumerate() {
        file["presentation_kind"] = "split_episode".into();
        file["presentation_group_key"] = "cut".into();
        file["presentation_part_index"] = (i + 1).into();
        file["presentation_part_total"] = 2.into();
        file["duration_seconds"] = (121 + i).into();
    }
    watch["versions"].as_array_mut().unwrap().reverse();
    let source = watch.clone();
    let mut zero_based = watch.clone();
    zero_based["versions"][0]["presentation_part_index"] = 1.into();
    zero_based["versions"][1]["presentation_part_index"] = 0.into();
    let projected = crate::runtime::prefs::tracks::selection_watch(&zero_based);
    assert_eq!(projected["versions"][1]["presentation_part_index"], 0);
    assert_eq!(projected["versions"][1]["duration_seconds"], 121);
    assert_eq!(playback::title_start(&json!({}), Some(&zero_based), &json!({}), 2160)["duration"].as_f64(), Some(243.0));
    let cuts = playback::playback_editions(&watch, 2160);
    assert_eq!(cuts[0]["versions"], json!([source["versions"][1]]));
    assert_eq!(playback::select_playback_version(&watch, &json!({}), 2160), Some(&source["versions"][1]));
    assert_eq!(playback::title_start(&json!({}), Some(&watch), &json!({}), 2160)["duration"].as_f64(), Some(243.0));
    assert_eq!(watch, source);
    let id = film_visit(&mut f, &pages, None);
    reply(&mut f, id, watch);
    pages.action("options", &[json!("m")]);
    let menu = last_page(&pages, "panel");
    assert!(list(&menu["lines"]).iter().all(|row|
        row["label"] != "VERSION" && row["label"] != "720p" && row["value"] != "Choose for this TV"));
}

// Allow every independent title read to finish, leaving just the season's
// episode list outstanding. A cached rail can already be acted on here.
fn hold_rows(f: &mut Fixture, library: Option<&str>) -> u64 {
    f.tasks.drain();
    let mut held = None;
    while let Some((id, work)) = f.io.take() {
        let Work::Silo { command, .. } = work else { panic!("unexpected work before rows") };
        let op = text(&command["op"]);
        if matches!(op, "titleDetails" | "seasons" | "episodes") {
            assert_eq!(command["library"].as_str(), library);
        }
        match op {
            "photoWidths" | "personalLists" | "membership" => reply(f, id, json!(false)),
            "similar" => reply(f, id, json!([])),
            "titleDetails" => reply(f, id, json!({"item":{"content_id":"s","title":"Series","type":"series"}})),
            "seasons" => reply(f, id, json!([{"id":"one","season_number":1}])),
            "episodes" => assert!(held.replace(id).is_none()),
            _ => panic!("unexpected operation before rows: {op}"),
        }
    }
    held.unwrap()
}

fn finish_rows(f: &mut Fixture, held: u64, number: u32) {
    reply(f, held, json!([{"content_id":format!("e{number}"),"season_number":1,
        "episode_number":number,"title":"Episode","runtime":2}]));
    while let Some((id, work)) = f.io.take() {
        match work {
            Work::Timer(timer) => assert_eq!(timer.as_millis(), 250),
            Work::Silo { command, .. } if command["op"] == "unavailableEpisodesCapability" =>
                reply(f, id, json!(false)),
            _ => panic!("unexpected work after rows"),
        }
    }
}

fn shown(page: &Value) -> &str {
    let show = &page["series"];
    let rail = &show["seasons"][show["season"].as_u64().unwrap() as usize];
    rail["episodes"][rail["at"].as_u64().unwrap() as usize]["id"].as_str().unwrap()
}

fn mark(pages: &Details, f: &mut Fixture, expected: &str) -> u64 {
    pages.action("seriesMore", &[json!("s")]);
    pick(pages, "Mark Episode Watched", 0);
    f.tasks.drain();
    let (id, command) = f.operation("setWatched");
    assert_eq!(command["id"], expected);
    id
}

#[test]
fn before_fresh_rows_only_the_visible_episode_can_be_marked_or_played() {
    let (mut f, pages) = setup(false);
    series(&mut f, &pages, false, true);
    let read = focus_four(&mut f, &pages);
    reply(&mut f, read, watch_for_at("e4", 55));
    pages.action("seriesOptions", &[json!("s")]);
    pick(&pages, "15 min", 0);
    pages.ui.close();
    visit(&pages, "grid", "other", 2, false);
    visit(&pages, "series", "s", 1, true);
    let page = last_page(&pages, "series");
    assert_eq!(shown(&page), "e4");
    assert_eq!(page["options"], false);
    pages.action("seriesOptions", &[json!("s")]);
    assert!(!pages.ui.panel_is("Playback Options"));
    let rows = hold_rows(&mut f, None);
    let write = mark(&pages, &mut f, shown(&page));
    pages.action("playEpisode", &[json!("e4"), json!(false)]);
    f.tasks.drain();
    assert!(f.io.take().is_none());
    no_play(&pages);
    reply(&mut f, write, Value::Null);
    let (watch, command) = f.operation("watch");
    assert_eq!(command["id"], "e4");
    finish_rows(&mut f, rows, 4);
    no_play(&pages);
    reply(&mut f, watch, watch_for_at("e4", 76));
    let (item, at, choices, fresh) = ready(&pages);
    assert_eq!(item["Id"], shown(&page));
    assert_eq!(at.as_f64(), Some(76.0));
    assert_eq!(fresh["user_data"]["position_seconds"], 76);
    assert_eq!(choices["sleep"], 15);
    pages.action("seriesOptions", &[json!("s")]);
    assert!(pages.ui.panel_is("Playback Options"));
    assert!(f.io.take().is_none());
}

#[test]
fn focus_round_trip_cannot_revive_a_waiter_or_its_options() {
    let (mut f, pages) = setup(false);
    series(&mut f, &pages, false, true);
    let first = focus_four(&mut f, &pages);
    reply(&mut f, first, fixture_watch_for("e4"));
    assert_eq!(last_page(&pages, "series")["options"], true);
    pages.action("seriesOn", &[json!("e1")]);
    assert_eq!(last_page(&pages, "series")["options"], false);
    pages.action("playEpisode", &[json!("e1"), json!(false)]);
    pages.action("seriesOn", &[json!("e4")]);
    pages.action("seriesOn", &[json!("e1")]);
    f.tasks.drain();
    let (id, command) = f.operation("watch");
    assert_eq!(command["id"], "e1");
    reply(&mut f, id, watch_for_at("e1", 75));
    let page = last_page(&pages, "series");
    assert_eq!(shown(&page), "e1");
    assert_eq!(page["options"], false);
    pages.action("seriesOptions", &[json!("s")]);
    assert!(!pages.ui.panel_is("Playback Options"));
    no_play(&pages);
}

#[test]
fn a_fresh_visit_after_gap_focus_waits_for_rows_before_offering_an_episode() {
    let (mut f, pages) = setup(false);
    series(&mut f, &pages, false, true);
    pages.action("seriesOn", &[json!("e4")]);
    pages.action("seriesOn", &[json!("")]);
    visit(&pages, "grid", "home", 1, false);
    visit(&pages, "series", "s", 1, false);
    assert_eq!(last_page(&pages, "series")["series"]["seasons"], json!([]));
    let rows = hold_rows(&mut f, None);
    finish_rows(&mut f, rows, 1);
    assert_eq!(shown(&last_page(&pages, "series")), "e1");
    mark(&pages, &mut f, "e1");
}

#[test]
fn stale_rows_and_removed_episode_confirmations_cannot_change_the_new_visit() {
    let (mut f, pages) = setup(false);
    visit(&pages, "series", "s", 1, false);
    let old = hold_rows(&mut f, None);
    visit(&pages, "grid", "home", 1, false);
    series(&mut f, &pages, false, true);
    let read = focus_four(&mut f, &pages);
    reply(&mut f, read, fixture_watch_for("e4"));
    visit(&pages, "grid", "home", 2, false);
    visit(&pages, "series", "s", 1, true);
    let new = hold_rows(&mut f, None);
    pages.action("seriesMore", &[json!("s")]);
    let revision = pages.ui.current_panel();
    let menu = last_page(&pages, "panel");
    let row = list(&menu["lines"]).iter().position(|line| line["label"] == "Mark Episode Watched").unwrap();
    finish_rows(&mut f, new, 1);
    pages.ui.choose(revision, row);
    f.tasks.drain();
    assert!(f.io.take().is_none());
    assert_eq!(shown(&last_page(&pages, "series")), "e1");
    finish_rows(&mut f, old, 4);
    assert!(pages.ui.take().is_none());
    mark(&pages, &mut f, "e1");
}

#[test]
fn gap_during_refresh_ignores_both_held_replies_and_the_preview_timer() {
    let (mut f, pages) = setup(false);
    series(&mut f, &pages, false, true);
    visit(&pages, "series", "s", 1, true);
    let rows = hold_rows(&mut f, None);
    let id = focus_four(&mut f, &pages);
    pages.action("seriesOn", &[json!("")]);
    reply(&mut f, id, watch_for_at("e4", 45));
    reply(&mut f, rows, json!([{"content_id":"e4","season_number":1,"episode_number":4,"runtime":2}]));
    while let Some((id, work)) = f.io.take() {
        match work {
            Work::Timer(_) => {
                f.io.deliver(id, Reply::Elapsed);
                f.tasks.drain();
            }
            Work::Silo { command, .. } if command["op"] == "unavailableEpisodesCapability" =>
                reply(&mut f, id, json!(false)),
            _ => panic!("a gap must not start another preview"),
        }
    }
    assert_eq!(last_page(&pages, "series")["options"], false);
    pages.action("seriesOptions", &[json!("s")]);
    assert!(!pages.ui.panel_is("Playback Options"));
    pages.action("seriesMore", &[json!("s")]);
    let menu = last_page(&pages, "panel");
    assert!(list(&menu["lines"]).iter().all(|row| !text(&row["label"]).starts_with("Mark Episode")));
    pages.ui.close();
    pages.action("playEpisode", &[json!("e4"), json!(true)]);
    f.tasks.drain();
    assert!(f.io.take().is_none());
    no_play(&pages);
}

#[test]
fn back_restores_scoped_seasons_without_lending_choices_to_a_global_copy() {
    let (mut f, pages) = setup(false);
    let cards = pages.ui.cards(&pages.ui.session().unwrap()).unwrap();
    let mut card = json!({"Id":"s","Type":"Series","Name":"Title","LibraryId":"4"});
    cards.borrow_mut().card(&card, false, false).unwrap();
    visit(&pages, "series", "s", 1, false);
    let rows = hold_rows(&mut f, Some("4"));
    finish_rows(&mut f, rows, 4);
    let id = focus_four(&mut f, &pages);
    reply(&mut f, id, watch_for_at("e4", 60));
    pages.action("seriesOptions", &[json!("s")]);
    pick(&pages, "15 min", 0);
    pages.ui.close();

    visit(&pages, "grid", "other", 2, false);
    card.as_object_mut().unwrap().remove("LibraryId");
    cards.borrow_mut().card(&card, false, false).unwrap();
    visit(&pages, "series", "s", 3, false);
    assert_eq!(last_page(&pages, "series")["series"]["seasons"], json!([]));
    pages.action("playEpisode", &[json!("e4"), json!(false)]);
    let rows = hold_rows(&mut f, None);
    finish_rows(&mut f, rows, 4);
    no_play(&pages);
    for returning in [false, true] {
        if returning {
            visit(&pages, "grid", "other", 2, true);
            visit(&pages, "series", "s", 1, true);
            let rows = hold_rows(&mut f, Some("4"));
            finish_rows(&mut f, rows, 4);
        }
        let library = returning.then_some("4");
        pages.action("playEpisode", &[json!("e4"), json!(true)]);
        f.tasks.drain();
        let (id, command) = f.operation("watch");
        assert_eq!(command["library"].as_str(), library);
        reply(&mut f, id, watch_for_at("e4", 75));
        let (item, at, choices, _) = ready(&pages);
        assert_eq!(item["LibraryId"].as_str(), library);
        assert_eq!(at.as_f64(), Some(0.0));
        assert_eq!(choices, if returning { json!({"sleep":15}) } else { json!({}) });
        no_play(&pages);
    }
}

#[test]
fn episode_exit_replaces_the_displayed_clock_before_the_next_read() {
    for (before, after, seen) in [(0, 65.0, false), (65, 0.0, true)] {
        let (mut f, pages) = setup(false);
        series(&mut f, &pages, false, true);
        let id = focus_four(&mut f, &pages);
        reply(&mut f, id, watch_for_at("e4", before));
        let page = last_page(&pages, "series");
        assert_eq!(page["series"]["seasons"][0]["episodes"][1]["resume"], before > 0);
        pages.action("playEpisode", &[json!("e4"), json!(false)]);
        f.tasks.drain();
        let (item, at, _, _) = ready(&pages);
        assert_eq!(at.as_f64(), Some(before as f64));
        pages.left(&item, after, seen);
        visit(&pages, "series", "s", 1, true);
        let page = last_page(&pages, "series");
        let tile = &page["series"]["seasons"][0]["episodes"][1];
        assert_eq!(tile["id"], "e4");
        assert_eq!(tile["watched"], seen);
        assert_eq!(tile["resume"], !seen);
        assert_eq!(tile["play"], if seen { "Play S1:E4" } else { "Resume S1:E4" });
    }
}

#[test]
fn replacing_a_global_series_with_a_library_visit_cannot_play_the_cached_copy() {
    let (mut f, pages) = setup(false);
    series(&mut f, &pages, false, true);
    let watch = focus_four(&mut f, &pages);
    reply(&mut f, watch, watch_for_at("e4", 60));
    pages.action("seriesOptions", &[json!("s")]);
    pick(&pages, "15 min", 0);
    pages.ui.close();
    visit(&pages, "grid", "library", 1, false);
    let card = json!({"Id":"s","Type":"Series","Name":"Title","LibraryId":"other"});
    pages.ui.cards(&pages.ui.session().unwrap()).unwrap().borrow_mut().card(&card, false, false).unwrap();
    visit(&pages, "series", "s", 1, false);
    assert_eq!(last_page(&pages, "series")["series"]["seasons"], json!([]));
    pages.action("playEpisode", &[json!("e4"), json!(false)]);
    let rows = hold_rows(&mut f, Some("other"));
    finish_rows(&mut f, rows, 4);
    no_play(&pages);
    pages.action("playEpisode", &[json!("e4"), json!(true)]);
    f.tasks.drain();
    let (id, command) = f.operation("watch");
    assert_eq!(command["library"], "other");
    reply(&mut f, id, watch_for_at("e4", 75));
    let (item, at, choices, _) = ready(&pages);
    assert_eq!(item["LibraryId"], "other");
    assert_eq!(at.as_f64(), Some(0.0));
    assert_eq!(choices, json!({}));
    no_play(&pages);
}

#[test]
fn gap_cancels_an_undelivered_start_and_releases_choices_for_the_same_episode() {
    let (mut f, pages) = setup(false);
    series(&mut f, &pages, false, true);
    let read = focus_four(&mut f, &pages);
    reply(&mut f, read, watch_for_at("e4", 70));
    pages.action("seriesOptions", &[json!("s")]);
    pick(&pages, "15 min", 0);
    pages.ui.close();
    pages.action("playEpisode", &[json!("e4"), json!(false)]);
    f.tasks.drain();
    pages.action("seriesOn", &[json!("")]);
    pages.action("playEpisode", &[json!("e4"), json!(true)]);
    f.tasks.drain();
    no_play(&pages);
    assert!(f.io.take().is_none());
    let read = focus_four(&mut f, &pages);
    pages.action("playEpisode", &[json!("e4"), json!(false)]);
    reply(&mut f, read, watch_for_at("e4", 75));
    let (item, at, choices, _) = ready(&pages);
    assert_eq!(item["Id"], "e4");
    assert_eq!(at.as_f64(), Some(75.0));
    assert_eq!(choices, json!({}));
}
