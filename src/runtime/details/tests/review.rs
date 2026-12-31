// Regression cases for starts, file pins and the retained native stack.
use super::*;

pub(super) fn visit(pages: &Details, kind: &str, id: &str, depth: usize, returning: bool) {
    pages.ui.begin_level(kind, id, depth, returning);
    pages.on_show(kind);
    pages.show(kind, id);
}

pub(super) fn watch_at(seconds: i64) -> Value { watch_for_at("m", seconds) }

pub(super) fn watch_for_at(id: &str, seconds: i64) -> Value {
    let mut watch = fixture_watch_for(id);
    watch["user_data"] = json!({"position_seconds":seconds});
    watch
}

pub(super) fn no_play(pages: &Details) {
    while let Some(effect) = pages.ui.take() {
        assert!(!matches!(effect, Effect::Play(..) | Effect::PlayReady(..)), "stale or premature play");
    }
}

pub(super) fn automatic(pages: &Details, f: &mut Fixture) {
    pages.action("play", &[json!("m"), json!(false)]);
    f.tasks.drain();
}

#[test]
fn immediate_play_shares_the_new_watch_and_honors_both_resume_and_zero() {
    let (mut f, pages) = setup(false);
    for (position, expected) in [(70, 70), (0, 0), (30, 0), (79, 79)] {
        let id = film_visit(&mut f, &pages, Some("4"));
        automatic(&pages, &mut f);
        no_play(&pages);
        assert!(f.io.take().is_none(), "Play must join the pending read");
        reply(&mut f, id, watch_at(position));
        let (item, start, _, watch) = ready(&pages);
        assert_eq!(item["LibraryId"], "4");
        assert_eq!(start.as_f64(), Some(expected as f64));
        assert_eq!(watch["user_data"]["position_seconds"], position);
        no_play(&pages);
    }
}

#[test]
fn explicit_restart_supersedes_a_pending_resume() {
    let (mut f, pages) = setup(false);
    let id = film_visit(&mut f, &pages, None);
    automatic(&pages, &mut f);
    pages.action("play", &[json!("m"), json!(true)]);
    f.tasks.drain();
    no_play(&pages);
    assert!(f.io.take().is_none());
    reply(&mut f, id, watch_at(85));
    let (_, at, _, watch) = ready(&pages);
    assert_eq!(at.as_f64(), Some(0.0));
    assert_eq!(watch["user_data"]["position_seconds"], 85);
    no_play(&pages);
}

#[test]
fn navigation_replacement_and_option_changes_cancel_pending_starts() {
    let (mut f, pages) = setup(false);
    for action in ["leave", "replace", "choose"] {
        let mut id = film_visit(&mut f, &pages, None);
        if action == "choose" {
            // The menu is available once this visit has a Watch. Invalidate
            // the read in place so the next Play waits for a new one.
            reply(&mut f, id, watch_at(64));
            pages.invalidate_watch(Some("m"));
        }
        automatic(&pages, &mut f);
        if action == "choose" { id = f.operation("watch").0; }
        match action {
            "leave" => visit(&pages, "grid", "gone", 1, false),
            "replace" => pages.invalidate_watch(Some("m")),
            _ => {
                pages.action("options", &[json!("m")]);
                // Do not discard an unexpected earlier Play by draining the
                // panel first.
                let mut row = None;
                while let Some(effect) = pages.ui.take() {
                    match effect {
                        Effect::Play(..) | Effect::PlayReady(..) => panic!("played before the pending choice"),
                        Effect::Page(kind, _, data) if kind == "panel" => {
                            row = list(&data["lines"]).iter().position(|line| line["label"] == "30 min");
                        }
                        _ => {}
                    }
                }
                pages.ui.choose(pages.ui.current_panel(), row.unwrap());
                pages.ui.close();
            }
        }
        reply(&mut f, id, watch_at(95));
        no_play(&pages);
    }
}

#[test]
fn refused_watch_cannot_launch_stale_progress_or_render_wire_text() {
    let (mut f, pages) = setup(false);
    let id = film_visit(&mut f, &pages, None);
    automatic(&pages, &mut f);
    f.reply(id, json!({"error":{"status":403,"message":"arbitrary response"}}));
    let mut notices = 0;
    while let Some(effect) = pages.ui.take() {
        match effect {
            Effect::Play(..) | Effect::PlayReady(..) => panic!("started after refusal"),
            Effect::Notice(words) => {
                assert!(words.contains("access") && !words.contains("arbitrary"));
                notices += 1;
            }
            _ => {}
        }
    }
    assert_eq!(notices, 1);
}

#[test]
fn manual_pin_refuses_a_substitute_and_can_be_released_even_with_one_copy_left() {
    let (mut f, pages) = setup(false);
    let id = film_visit(&mut f, &pages, Some("4"));
    let mut original = fixture_watch();
    original.as_object_mut().unwrap().remove("series_id");
    original.as_object_mut().unwrap().remove("content_id");
    reply(&mut f, id, original);
    pages.action("options", &[json!("m")]);
    pick(&pages, "Off", 0);
    pick(&pages, "30 min", 0);
    pick(&pages, "720p", 0);
    let choices = pages.film("m").unwrap().choices;
    assert_eq!(choices["pinsVersion"], true);
    assert_eq!(choices["fileId"], 10);
    pages.ui.close();
    let mut remaining = fixture_watch_for("m");
    remaining["versions"].as_array_mut().unwrap().pop();
    assert!(playback::select_playback_version(&remaining, &choices, 2160).is_none());
    let id = film_visit(&mut f, &pages, Some("4"));
    automatic(&pages, &mut f);
    reply(&mut f, id, remaining);
    let mut refused = false;
    while let Some(effect) = pages.ui.take() {
        match effect {
            Effect::Play(..) | Effect::PlayReady(..) => panic!("substituted another file"),
            Effect::Notice(words) => refused |= words.contains("version"),
            _ => {}
        }
    }
    assert!(refused);
    pages.action("options", &[json!("m")]);
    pick(&pages, "Auto", 0);
    let next = pages.film("m").unwrap().choices;
    assert_eq!(next, json!({"sleep":30,"subtitleOff":true}));
    pages.ui.close();
    automatic(&pages, &mut f);
    let (_, _, choices, watch) = ready(&pages);
    assert_eq!(choices, next);
    assert_eq!(playback::select_playback_version(&watch, &choices, 2160).unwrap()["file_id"], 8);
}

#[test]
fn unlabeled_multipart_versions_only_offer_the_startable_originals() {
    let (mut f, pages) = setup(false);
    let id = film_visit(&mut f, &pages, None);
    let mut watch = fixture_watch_for("m");
    watch["versions"].as_array_mut().unwrap().push(json!({"file_id":12,"resolution":"1080p"}));
    watch["playback_variants"] = json!([{"parts":[
        {"part_index":1,"versions":[{"file_id":8},{"file_id":10}]},
        {"part_index":2,"versions":[{"file_id":12}]}
    ]}]);
    reply(&mut f, id, watch);
    pages.action("options", &[json!("m")]);
    let panel = last_page(&pages, "panel");
    let rows = list(&panel["lines"]);
    assert!(rows.iter().all(|line| line["label"] != "EDITION" && line["label"] != "1080p"));
    assert!(rows.iter().any(|line| line["label"] == "4K · DV · TrueHD"));
    let file = rows.iter().position(|line| line["label"] == "720p").unwrap();
    pages.ui.choose(pages.ui.current_panel(), file);
    let choices = pages.film("m").unwrap().choices;
    assert_eq!(choices["pinsVersion"], true);
    assert_eq!(choices["fileId"], 10);
    pages.ui.close();
}

#[test]
fn legacy_parts_keep_the_auto_label_and_edition_change_clears_the_pin() {
    let (mut f, pages) = setup(false);
    let id = film_visit(&mut f, &pages, None);
    let mut watch = fixture_watch_for("m");
    let files = watch["versions"].as_array_mut().unwrap();
    files.push(json!({"file_id":11,"resolution":"1080p","edition_key":"extended_cut",
        "presentation_part_index":1,"presentation_part_total":2}));
    files.push(json!({"file_id":12,"resolution":"2160p","edition_key":"extended_cut",
        "presentation_part_index":2,"presentation_part_total":2}));
    reply(&mut f, id, watch);
    pages.action("options", &[json!("m")]);
    pick(&pages, "720p", 0);
    let panel = last_page(&pages, "panel");
    let rows = list(&panel["lines"]);
    let cut = rows.iter().position(|line| line["label"] == "Extended Cut").unwrap();
    assert_eq!(rows[cut]["value"], "1080p");
    pages.ui.choose(pages.ui.current_panel(), cut);
    let choices = pages.film("m").unwrap().choices;
    assert_eq!(choices, json!({"editionId":"extended_cut"}));
    assert!(list(&last_page(&pages, "panel")["lines"]).iter().all(|line| line["label"] != "4K"));
    pages.ui.close();
}

// Drive recommendations through the real card projection. A global copy
// deliberately becomes the latest card for a library title underneath it.
fn finish_film(f: &mut Fixture, similar: &str, library: Option<&str>) {
    f.tasks.drain();
    let mut count = 0;
    while let Some((id, work)) = f.io.take() {
        let Work::Silo { command, .. } = work else { panic!("expected title read") };
        match text(&command["op"]) {
            "watch" | "titleDetails" => {
                count += 1;
                assert_eq!(command["library"].as_str(), library);
                let answer = if command["op"] == "watch" {
                    let mut movie = audio_movie();
                    movie["content_id"] = command["id"].clone();
                    movie
                }
                    else { json!({"item":{"type":"movie","content_id":command["id"],"title":"Title"}}) };
                reply(f, id, answer);
            }
            "similar" => reply(f, id, json!([{"type":"movie","content_id":similar,"title":"Other"}])),
            "membership" | "personalLists" | "photoWidths" => reply(f, id, json!(false)),
            _ => panic!("unexpected film operation"),
        }
    }
    assert_eq!(count, 2);
}

#[test]
fn back_restores_the_exact_scoped_record_below_a_duplicate_title() {
    let (mut f, pages) = setup(false);
    let id = film_visit(&mut f, &pages, Some("4"));
    reply(&mut f, id, fixture_watch_for("m"));
    pages.action("options", &[json!("m")]);
    pick(&pages, "720p", 0);
    pages.ui.close();
    let original = pages.record("film", "m").unwrap();
    visit(&pages, "film", "r", 2, false);
    finish_film(&mut f, "m", None);
    let middle = pages.record("film", "r").unwrap();
    visit(&pages, "film", "m", 3, false);
    finish_film(&mut f, "r", None);
    assert_eq!(pages.film("m").unwrap().choices, json!({}));
    assert!(!Rc::ptr_eq(&original, &pages.record("film", "m").unwrap()));
    visit(&pages, "film", "r", 2, true);
    finish_film(&mut f, "m", None);
    assert!(Rc::ptr_eq(&middle, &pages.record("film", "r").unwrap()));
    visit(&pages, "film", "m", 1, true);
    assert!(Rc::ptr_eq(&original, &pages.record("film", "m").unwrap()));
    finish_film(&mut f, "r", Some("4"));
    assert_eq!(pages.film("m").unwrap().choices["fileId"], 10);
    visit(&pages, "grid", "search", 1, false);
    assert!(pages.record("film", "r").is_none());
    pages.forget();
    assert!(pages.record("film", "m").is_none());
}

pub(super) fn series(f: &mut Fixture, pages: &Details, returning: bool, include_four: bool) {
    visit(pages, "series", "s", 1, returning);
    f.tasks.drain();
    while let Some((id, work)) = f.io.take() {
        let Work::Silo { command, .. } = work else { continue };
        match text(&command["op"]) {
            "photoWidths" | "personalLists" | "membership" | "unavailableEpisodesCapability" =>
                reply(f, id, json!(false)),
            "similar" => reply(f, id, json!([])),
            "titleDetails" => reply(f, id, json!({"item":{"content_id":"s","title":"Series","type":"series"}})),
            "seasons" => reply(f, id, json!([{"id":"one","season_number":1}])),
            "episodes" => {
                let episodes = [1, 4].into_iter().filter(|n| *n == 1 || include_four).map(|n|
                    json!({"content_id":format!("e{n}"),"season_number":1,"episode_number":n,
                        "title":format!("Episode {n}"),"runtime":50})).collect::<Vec<_>>();
                reply(f, id, json!(episodes));
            }
            _ => panic!("unexpected series operation"),
        }
    }
}

pub(super) fn focus_four(f: &mut Fixture, pages: &Details) -> u64 {
    pages.action("seriesOn", &[json!("e4")]);
    f.tasks.drain();
    let (timer, Work::Timer(wait)) = f.io.take().unwrap() else { panic!("expected timer") };
    assert_eq!(wait.as_millis(), 250);
    f.io.deliver(timer, Reply::Elapsed);
    f.tasks.drain();
    let (read, command) = f.operation("watch");
    assert_eq!(command["id"], "e4");
    read
}

#[test]
fn series_resume_waits_for_the_focused_episode_and_a_focus_move_cancels_it() {
    for moved in [false, true] {
        let (mut f, pages) = setup(false);
        series(&mut f, &pages, false, true);
        let id = focus_four(&mut f, &pages);
        pages.action("playEpisode", &[json!("e4"), json!(false)]);
        f.tasks.drain();
        no_play(&pages);
        assert!(f.io.take().is_none());
        if moved { pages.action("seriesOn", &[json!("e1")]); }
        reply(&mut f, id, watch_for_at("e4", 145));
        if moved { no_play(&pages); }
        else {
            let (item, at, _) = play(&pages);
            assert_eq!(item["Id"], "e4");
            assert_eq!(at.as_f64(), Some(145.0));
        }
    }
}

#[test]
fn retained_series_focus_matches_visible_tile_options_and_mark_even_after_removal() {
    let (mut f, pages) = setup(false);
    series(&mut f, &pages, false, true);
    let id = focus_four(&mut f, &pages);
    reply(&mut f, id, fixture_watch_for("e4"));
    pages.action("seriesOptions", &[json!("s")]);
    pick(&pages, "30 min", 0);
    pages.ui.close();
    for (include_four, expected) in [(true, "e4"), (false, "e1")] {
        visit(&pages, "grid", "other", 2, false);
        series(&mut f, &pages, true, include_four);
        let data = last_page(&pages, "series");
        let season = &data["series"]["seasons"][0];
        let at = season["at"].as_u64().unwrap() as usize;
        assert_eq!(season["episodes"][at]["id"], expected);
        if !include_four { assert_eq!(data["options"], false); }
        pages.action("playEpisode", &[json!(expected), json!(true)]);
        restart_watch(&mut f, &pages, expected);
        let (item, at, choices) = play(&pages);
        assert_eq!(item["Id"], expected);
        assert_eq!(at.as_f64(), Some(0.0));
        if include_four { assert_eq!(choices["sleep"], 30); }
        else { assert_eq!(choices, json!({})); }
        pages.action("seriesMore", &[json!("s")]);
        pick(&pages, "Mark Episode Watched", 0);
        f.tasks.drain();
        let (id, command) = f.operation("setWatched");
        assert_eq!(command["id"], expected);
        reply(&mut f, id, Value::Null);
    }
}

#[test]
fn automatic_track_indices_belong_to_the_menu_file_including_on_restart() {
    for restart in [false, true] {
        let (mut f, pages) = setup(false);
        let mut initial = watch_at(68);
        initial["versions"].as_array_mut().unwrap().pop();
        initial.as_object_mut().unwrap().remove("series_id");
        initial.as_object_mut().unwrap().remove("content_id");
        let read = film_visit(&mut f, &pages, Some("4"));
        reply(&mut f, read, initial.clone());
        pages.action("options", &[json!("m")]);
        pick(&pages, "Japanese", 0);
        pick(&pages, "Brazilian Portuguese", 0);
        pick(&pages, "30 min", 0);
        pages.ui.close();
        for file in ["8", "other"] {
            let read = film_visit(&mut f, &pages, Some("4"));
            pages.action("play", &[json!("m"), json!(restart)]);
            f.tasks.drain();
            no_play(&pages);
            let mut fresh = initial.clone();
            fresh["versions"][0]["file_id"] = file.into();
            reply(&mut f, read, fresh);
            let (item, start, choices, watch) = ready(&pages);
            assert_eq!(item["LibraryId"], "4");
            assert_eq!(start.as_f64(), Some(if restart { 0.0 } else { 68.0 }));
            assert_eq!(watch["versions"][0]["file_id"], file);
            assert_eq!(watch, pages.film("m").unwrap().watch.unwrap());
            assert!(f.io.take().is_none());
            if file == "8" {
                assert_eq!(choices, json!({"audioIndex":6,"subtitleIndex":0,"subtitleOff":false,"sleep":30}));
            } else {
                assert_eq!(choices, json!({"subtitleOff":false,"sleep":30}));
                pages.action("options", &[json!("m")]);
                let menu = last_page(&pages, "panel");
                for row in list(&menu["lines"]).iter().filter(|row| row["label"] == "Auto") {
                    assert_eq!(row["tick"], 2);
                }
                let sleep = list(&menu["lines"]).iter().position(|row| row["label"] == "45 min").unwrap();
                pages.ui.choose(pages.ui.current_panel(), sleep);
                assert_eq!(pages.film("m").unwrap().choices, json!({"subtitleOff":false,"sleep":45}));
                pages.ui.close();
            }
        }
    }
}

#[test]
fn restart_refusal_and_an_open_panel_cannot_start_a_title() {
    for refused in [false, true] {
        let (mut f, pages) = setup(false);
        let read = film_visit(&mut f, &pages, None);
        pages.action("play", &[json!("m"), json!(refused)]);
        f.tasks.drain();
        no_play(&pages);
        if refused {
            f.reply(read, json!({"error":{"status":403,"message":"never render"}}));
            let mut notified = false;
            while let Some(effect) = pages.ui.take() {
                match effect {
                    Effect::Notice(words) => {
                        assert!(!words.contains("never render"));
                        notified = true;
                    }
                    Effect::Play(..) | Effect::PlayReady(..) => panic!("played without Watch"),
                    _ => {}
                }
            }
            assert!(notified);
        } else {
            pages.ui.panel(json!({"title":"Other","lines":[]}), |_| {}, None);
            reply(&mut f, read, watch_at(68));
            no_play(&pages);
        }
    }
}

#[test]
fn cancelling_a_start_retires_both_the_waiter_and_the_queued_effect() {
    for resolved in [false, true] {
        let (mut f, pages) = setup(false);
        let read = film_visit(&mut f, &pages, None);
        automatic(&pages, &mut f);
        no_play(&pages);
        if resolved { reply(&mut f, read, watch_at(65)); }
        pages.ui.notice("Keep this");
        pages.cancel_start();
        if !resolved { reply(&mut f, read, watch_at(65)); }
        let mut kept = false;
        while let Some(effect) = pages.ui.take() {
            match effect {
                Effect::Play(..) | Effect::PlayReady(..) => panic!("cancelled play"),
                Effect::Notice(words) => kept |= words == "Keep this",
                _ => {}
            }
        }
        assert!(kept);
    }
}

#[test]
fn back_restores_independent_choices_for_the_same_film_and_library() {
    let (mut f, pages) = setup(false);
    let read = film_visit(&mut f, &pages, Some("4"));
    reply(&mut f, read, fixture_watch_for("m"));
    pages.action("options", &[json!("m")]);
    pick(&pages, "720p", 0);
    pages.ui.close();
    let first = pages.record("film", "m").unwrap();
    visit(&pages, "person", "cast", 2, false);
    visit(&pages, "film", "m", 3, false);
    finish_film(&mut f, "other", Some("4"));
    assert!(!Rc::ptr_eq(&first, &pages.record("film", "m").unwrap()));
    pages.action("options", &[json!("m")]);
    pick(&pages, "30 min", 0);
    pages.ui.close();
    visit(&pages, "person", "cast", 2, true);
    visit(&pages, "film", "m", 1, true);
    finish_film(&mut f, "other", Some("4"));
    automatic(&pages, &mut f);
    let (item, _, choices, _) = ready(&pages);
    assert_eq!(item["LibraryId"], "4");
    assert_eq!(choices, json!({"fileId":10,"pinsVersion":true}));
}

#[test]
fn film_mark_invalidates_only_confirmed_writes_including_after_navigation() {
    for (success, leave) in [(true, false), (true, true), (false, false)] {
        let (mut f, pages) = setup(false);
        let read = film_visit(&mut f, &pages, None);
        reply(&mut f, read, watch_at(64));
        let cache = pages.ui.watches();
        let old = cache.begin(&pages.ui, &pages.ui.session().unwrap(), &json!({"Id":"m"}), false).unwrap();
        pages.action("more", &[json!("m")]);
        pick(&pages, "Mark as Watched", 0);
        f.tasks.drain();
        let (write, command) = f.operation("setWatched");
        assert_eq!(command["id"], "m");
        assert!(cache.current("m", &old));
        if leave { visit(&pages, "grid", "other", 2, false); }
        if success { reply(&mut f, write, Value::Null); }
        else { f.reply(write, json!({"error":{"network":true}})); }
        assert_eq!(cache.current("m", &old), !success);
        if success && !leave {
            automatic(&pages, &mut f);
            no_play(&pages);
            let (new, command) = f.operation("watch");
            assert_eq!(command["id"], "m");
            reply(&mut f, new, watch_at(0));
            let (_, at, _, watch) = ready(&pages);
            assert_eq!(at.as_f64(), Some(0.0));
            assert_eq!(watch["user_data"]["position_seconds"], 0);
        }
    }
}

#[test]
fn retained_mark_from_details_reaches_the_card_without_replacing_its_artwork() {
    let (mut f, pages) = setup(false);
    open_rewatch(&mut f, &pages, false, 64);
    let mut tile = pages.film("m").unwrap().detail;
    tile["Name"] = "Shelf".into();
    let cards = pages.ui.cards(&pages.ui.session().unwrap()).unwrap();
    cards.borrow_mut().card(&tile, false, false).unwrap();
    let write = unmark(&mut f, &pages, "Film", "m");
    reply(&mut f, write, Value::Null);
    let cards = cards.borrow();
    let card = cards.latest("m").unwrap().unwrap();
    assert_eq!(card["Name"], "Shelf");
    assert_eq!(episodes::resume_position(card), 0.0);
    assert!(!episodes::is_watched(card));
}

#[test]
fn retained_mark_confirmation_while_away_updates_the_popped_film_without_navigation() {
    let (mut f, pages) = setup(false);
    open_rewatch(&mut f, &pages, false, 64);
    let write = unmark(&mut f, &pages, "Film", "m");
    visit(&pages, "grid", "history", 1, false);
    no_play(&pages);
    reply(&mut f, write, Value::Null);
    assert!(pages.ui.take().is_none());
    visit(&pages, "film", "m", 2, false);
    let film = pages.film("m").unwrap();
    assert_eq!(episodes::resume_position(&film.detail), 0.0);
    assert!(!episodes::is_watched(&film.detail));
    assert_ne!(last_page(&pages, "film")["resume"], true);
}

#[test]
fn retained_mark_cannot_replace_progress_received_on_a_new_visit() {
    let (mut f, pages) = setup(false);
    open_rewatch(&mut f, &pages, false, 64);
    let write = unmark(&mut f, &pages, "Film", "m");
    visit(&pages, "grid", "history", 1, false);
    open_rewatch(&mut f, &pages, false, 122);
    reply(&mut f, write, Value::Null);
    assert!(pages.ui.take().is_none());
    let film = pages.film("m").unwrap();
    assert_eq!(episodes::resume_position(&film.detail), 122.0);
    assert!(episodes::is_watched(&film.detail));
}

fn shelf_unmark(f: &mut Fixture, pages: &Details, shelf: &crate::runtime::browse::Browse) -> u64 {
    let who = pages.ui.session().unwrap();
    let film = pages.film("m").unwrap().detail;
    let cards = pages.ui.cards(&who).unwrap();
    cards.borrow_mut().card(&film, false, false).unwrap();
    visit(pages, "grid", "history", 1, false);
    assert!(shelf.action("titleMenu", &[json!("m")]));
    pick(pages, "Mark as Unwatched", 0);
    f.tasks.drain();
    let write = loop {
        let (ticket, Work::Silo { command, .. }) = f.io.take().unwrap() else { panic!("expected menu request") };
        if command["op"] == "setWatched" { break ticket }
        assert_eq!(command["op"], "membership");
        reply(f, ticket, json!(false));
    };
    write
}

fn mark_response_after_play(from_shelf: bool) {
    for library in [None, Some("4")] {
        let (mut f, pages) = setup(false);
        let shelf = crate::runtime::browse::Browse::new(pages.ui.clone());
        open_rewatch(&mut f, &pages, false, 64);
        let write = if from_shelf { shelf_unmark(&mut f, &pages, &shelf) }
            else { unmark(&mut f, &pages, "Film", "m") };
        let watch = film_visit(&mut f, &pages, library);
        automatic(&pages, &mut f);
        no_play(&pages);
        reply(&mut f, write, Value::Null);
        no_play(&pages);
        reply(&mut f, watch, watch_at(70));
        let (item, start, _, resolved) = ready(&pages);
        assert_eq!(item["LibraryId"].as_str(), library);
        assert_eq!(start.as_f64(), Some(70.0));
        assert_eq!(resolved["user_data"]["position_seconds"], 70);
        no_play(&pages);
    }
}

#[test]
fn watched_review_shelf_confirmation_preserves_a_newer_play() {
    mark_response_after_play(true);
}

#[test]
fn watched_review_detail_confirmation_preserves_a_newer_play() {
    mark_response_after_play(false);
}

#[test]
fn retained_mark_from_a_shelf_reaches_the_popped_film_and_invalidates_watch() {
    let (mut f, pages) = setup(false);
    let shelf = crate::runtime::browse::Browse::new(pages.ui.clone());
    open_rewatch(&mut f, &pages, false, 64);
    let who = pages.ui.session().unwrap();
    let film = pages.film("m").unwrap().detail;
    let prior = pages.ui.watches().begin(&pages.ui, &who, &film, false).unwrap();
    let write = shelf_unmark(&mut f, &pages, &shelf);
    reply(&mut f, write, Value::Null);
    assert!(!pages.ui.watches().current("m", &prior));
    visit(&pages, "film", "m", 2, false);
    let film = pages.film("m").unwrap();
    assert_eq!(episodes::resume_position(&film.detail), 0.0);
    assert!(!episodes::is_watched(&film.detail));
}

#[test]
fn retained_mark_of_parent_leaves_an_existing_rewatch_alone() {
    for label in ["Season 1", "Series"] {
        let (mut f, pages) = setup(false);
        open_rewatch(&mut f, &pages, true, 64);
        let write = unmark(&mut f, &pages, "Episode", "e1");
        reply(&mut f, write, Value::Null);
        focus_rewatch(&mut f, &pages, "e2", Some(64));
        pages.action("seriesMore", &[json!("s")]);
        pick(&pages, &format!("Mark {label} Watched"), 0);
        f.tasks.drain();
        let (write, command) = f.operation("setWatched");
        assert_eq!(command["enabled"], true);
        reply(&mut f, write, Value::Null);
        let record = pages.record("series", "s").unwrap();
        let title = record.borrow();
        let show = title.show.as_ref().unwrap();
        assert!(episodes::is_watched(show.episode("e1").unwrap()));
        assert_eq!(episodes::resume_position(show.episode("e1").unwrap()), 0.0);
        assert_eq!(episodes::resume_position(show.episode("e2").unwrap()), 64.0, "{label}");
        assert_eq!(title.film.watch.as_ref().unwrap()["user_data"]["position_seconds"].as_f64(), Some(64.0));
    }
}

// Watch omits a zero position. Keep a playable file so automatic Play must
// settle the title clock instead of failing before it reaches the selector.
fn rewatch_read(id: &str, position: Option<i64>) -> Value {
    let mut watch = json!({"content_id":id, "user_data":{},
        "versions":[{"file_id":8,"duration_seconds":900}]});
    if let Some(at) = position { watch["user_data"]["position_seconds"] = at.into(); }
    watch
}

fn open_rewatch(f: &mut Fixture, pages: &Details, series: bool, at: i64) {
    let (kind, title) = if series { ("series", "s") } else { ("film", "m") };
    if !series {
        let who = pages.ui.session().unwrap();
        let card = json!({"Id":"m","Name":"Movie","Type":"Movie","RunTimeTicks":9_000_000_000_i64});
        pages.ui.cards(&who).unwrap().borrow_mut().card(&card, false, false).unwrap();
    }
    visit(pages, kind, title, 1, false);
    f.tasks.drain();
    let progress = json!({"played":true,"position_seconds":at,"duration_seconds":900});
    while let Some((id, work)) = f.io.take() {
        let command = match work {
            Work::Silo { command, .. } => command,
            Work::Timer(_) if series => continue, // Initial focus is replaced below.
            _ => panic!("unexpected rewatch work"),
        };
        let answer = match text(&command["op"]) {
            "photoWidths" | "personalLists" | "membership" | "unavailableEpisodesCapability" => json!(false),
            "similar" => json!([]),
            "titleDetails" if series => json!({"item":{"content_id":"s","title":"Series","type":"series"}}),
            "titleDetails" => json!({"item":{"content_id":"m","title":"Movie","type":"movie","user_data":progress}}),
            "watch" => rewatch_read("m", None),
            "seasons" => json!([{"id":"one","season_number":1},{"id":"two","season_number":2}]),
            "episodes" if command["season"] == 1 => json!([
                {"content_id":"e1","season_number":1,"episode_number":1,"title":"First","user_data":progress},
                {"content_id":"e2","season_number":1,"episode_number":2,"title":"Second","user_data":progress}
            ]),
            "episodes" => json!([
                {"content_id":"e3","season_number":2,"episode_number":1,"title":"Third","user_data":progress}
            ]),
            _ => panic!("unexpected rewatch request"),
        };
        reply(f, id, answer);
    }
    if series { focus_rewatch(f, pages, "e1", None); }
    else { assert_eq!(last_page(pages, "film")["resume"], true); }
}

fn focus_rewatch(f: &mut Fixture, pages: &Details, episode: &str, position: Option<i64>) {
    pages.action("seriesOn", &[json!(episode)]);
    f.tasks.drain();
    let (timer, Work::Timer(wait)) = f.io.take().unwrap() else { panic!("expected preview timer") };
    assert_eq!(wait.as_millis(), 250);
    f.io.deliver(timer, Reply::Elapsed);
    f.tasks.drain();
    let (read, command) = f.operation("watch");
    assert_eq!(command["id"], episode);
    reply(f, read, rewatch_read(episode, position));
}

fn unmark(f: &mut Fixture, pages: &Details, label: &str, target: &str) -> u64 {
    if target == "m" {
        pages.action("more", &[json!("m")]);
        pick(pages, "Mark as Unwatched", 0);
    } else {
        pages.action("seriesMore", &[json!("s")]);
        pick(pages, &format!("Mark {label} Unwatched"), 0);
    }
    f.tasks.drain();
    let (write, command) = f.operation("setWatched");
    assert_eq!(command["id"], target);
    assert_eq!(command["enabled"], false);
    write
}

fn play_rewatch(f: &mut Fixture, pages: &Details, id: &str, fresh: Option<Value>) -> (Value, f64) {
    let action = if id == "m" { "play" } else { "playEpisode" };
    pages.action(action, &[json!(id), json!(false)]);
    f.tasks.drain();
    if let Some(watch) = fresh {
        no_play(pages);
        let (read, command) = f.operation("watch");
        assert_eq!(command["id"], id);
        reply(f, read, watch);
    }
    assert!(f.io.take().is_none());
    let (item, start, _, watch) = ready(pages);
    assert_eq!(item["Id"], id);
    assert_eq!(item["RunTimeTicks"].as_f64(), Some(900.0 * 1e7));
    assert_eq!(watch["versions"][0]["file_id"], 8);
    (item, start.as_f64().unwrap())
}

#[test]
fn unwatch_film_starts_at_zero_when_watch_omits_position() {
    let (mut f, pages) = setup(false);
    open_rewatch(&mut f, &pages, false, 64);
    let write = unmark(&mut f, &pages, "Film", "m");
    assert_eq!(episodes::resume_position(&pages.film("m").unwrap().detail), 64.0);
    reply(&mut f, write, Value::Null);
    let (item, start) = play_rewatch(&mut f, &pages, "m", Some(rewatch_read("m", None)));
    assert_eq!(start, 0.0);
    assert!(!episodes::is_watched(&item));
    assert_eq!(item["UserData"]["PlaybackPositionTicks"].as_f64().unwrap_or_default(), 0.0);
}

#[test]
fn unwatch_film_accepts_an_explicit_subsequent_watch_position() {
    let (mut f, pages) = setup(false);
    open_rewatch(&mut f, &pages, false, 64);
    let write = unmark(&mut f, &pages, "Film", "m");
    reply(&mut f, write, Value::Null);
    let (_, start) = play_rewatch(&mut f, &pages, "m", Some(rewatch_read("m", Some(93))));
    assert_eq!(start, 93.0);
}

fn check_unwatch_scope(label: &str, target: &str, affected: &[&str]) {
    let (mut f, pages) = setup(false);
    open_rewatch(&mut f, &pages, true, 64);
    let write = unmark(&mut f, &pages, label, target);
    reply(&mut f, write, Value::Null);
    let (_, start) = play_rewatch(&mut f, &pages, "e1", Some(rewatch_read("e1", None)));
    assert_eq!(start, 0.0, "{label}");
    let record = pages.record("series", "s").unwrap();
    let title = record.borrow();
    let show = title.show.as_ref().unwrap();
    for id in ["e1", "e2", "e3"] {
        let item = show.episode(id).unwrap();
        let cleared = affected.contains(&id);
        assert_eq!(episodes::is_watched(item), !cleared, "{label} {id}");
        assert_eq!(episodes::resume_position(item), if cleared { 0.0 } else { 64.0 }, "{label} {id}");
    }
}

#[test]
fn unwatch_episode_clears_only_the_selected_episode() {
    check_unwatch_scope("Episode", "e1", &["e1"]);
}

#[test]
fn unwatch_season_keeps_other_seasons_progress() {
    check_unwatch_scope("Season 1", "one", &["e1", "e2"]);
}

#[test]
fn unwatch_series_clears_progress_across_seasons() {
    check_unwatch_scope("Series", "s", &["e1", "e2", "e3"]);
}

#[test]
fn unwatch_keeps_the_watch_and_resume_of_a_newly_focused_unaffected_episode() {
    for (label, target, focus) in [("Episode", "e1", "e2"), ("Season 1", "one", "e3")] {
        let (mut f, pages) = setup(false);
        open_rewatch(&mut f, &pages, true, 64);
        let write = unmark(&mut f, &pages, label, target);
        focus_rewatch(&mut f, &pages, focus, Some(113));
        reply(&mut f, write, Value::Null);
        let (item, start) = play_rewatch(&mut f, &pages, focus, None);
        assert_eq!(start, 113.0);
        assert!(episodes::is_watched(&item));
        assert_eq!(episodes::resume_position(&item), 64.0);
        let record = pages.record("series", "s").unwrap();
        let title = record.borrow();
        let show = title.show.as_ref().unwrap();
        assert_eq!(episodes::resume_position(show.episode("e1").unwrap()), 0.0);
    }
}

#[test]
fn unwatch_refusal_preserves_the_partly_rewatched_item_and_cached_watch() {
    for (label, target) in [("Film","m"), ("Episode","e1"), ("Season 1","one"), ("Series","s")] {
        let (mut f, pages) = setup(false);
        open_rewatch(&mut f, &pages, target != "m", 64);
        let write = unmark(&mut f, &pages, label, target);
        f.reply(write, json!({"error":{"status":403}}));
        let id = if target == "m" { "m" } else { "e1" };
        let (item, start) = play_rewatch(&mut f, &pages, id, None);
        assert_eq!(start, 64.0, "{label}");
        assert!(episodes::is_watched(&item));
    }
}

#[test]
fn unwatch_old_viewer_confirmation_cannot_clear_the_next_viewers_same_film() {
    let (mut f, pages) = setup(false);
    open_rewatch(&mut f, &pages, false, 64);
    let write = unmark(&mut f, &pages, "Film", "m");
    pages.ui.forget();
    pages.forget();
    let mut next = viewer();
    next["profileId"] = "other".into();
    next["profileToken"] = "other-proof".into();
    f.replace(next);
    open_rewatch(&mut f, &pages, false, 127);
    reply(&mut f, write, Value::Null);
    let (item, start) = play_rewatch(&mut f, &pages, "m", None);
    assert_eq!(start, 127.0);
    assert!(episodes::is_watched(&item));
}

fn mark_first(f: &mut Fixture, pages: &Details) -> (u64, u64) {
    let old = film_visit(f, pages, Some("4"));
    pages.action("more", &[json!("m")]);
    pick(pages, "Mark as Watched", 0);
    f.tasks.drain();
    let (mark, command) = f.operation("setWatched");
    assert_eq!(command["enabled"], true);
    automatic(pages, f);
    no_play(pages);
    (old, mark)
}

fn check_after_mark(old_first: bool, restart: bool) {
    let (mut f, pages) = setup(false);
    let (old, mark) = mark_first(&mut f, &pages);
    if restart {
        pages.action("play", &[json!("m"), json!(true)]);
        f.tasks.drain();
    }
    if old_first {
        reply(&mut f, old, watch_at(79));
        no_play(&pages);
    }
    reply(&mut f, mark, Value::Null);
    while let Some(effect) = pages.ui.take() {
        assert!(!matches!(effect, Effect::Show(..) | Effect::Play(..) | Effect::PlayReady(..)),
            "redraw must keep the new Play request");
    }
    if !old_first {
        reply(&mut f, old, watch_at(79));
        no_play(&pages);
    }
    let (fresh, command) = f.operation("watch");
    assert_eq!(command["library"], "4");
    reply(&mut f, fresh, watch_at(65));
    let (item, at, _, watch) = ready(&pages);
    assert_eq!(item["LibraryId"], "4");
    assert_eq!(at.as_f64(), Some(if restart { 0.0 } else { 65.0 }));
    assert_eq!(watch["user_data"]["position_seconds"], 65);
    assert!(f.io.take().is_none());
    no_play(&pages);
}

#[test]
fn mark_then_play_keeps_the_press_when_confirmation_beats_watch() {
    check_after_mark(false, false);
}

#[test]
fn mark_then_play_does_not_start_on_an_earlier_watch() {
    check_after_mark(true, false);
}

#[test]
fn mark_then_play_uses_the_last_restart_press_exactly_once() {
    check_after_mark(false, true);
}

#[test]
fn mark_then_play_preserves_the_original_resume_on_refusal() {
    let (mut f, pages) = setup(false);
    let (old, mark) = mark_first(&mut f, &pages);
    f.reply(mark, json!({"error":{"status":403}}));
    reply(&mut f, old, watch_at(78));
    assert_eq!(ready(&pages).1.as_f64(), Some(78.0));
    assert!(f.io.take().is_none());
    no_play(&pages);
}

#[test]
fn mark_then_play_leaving_before_confirmation_never_starts_or_reads_again() {
    let (mut f, pages) = setup(false);
    let (old, mark) = mark_first(&mut f, &pages);
    visit(&pages, "grid", "other", 1, false);
    reply(&mut f, mark, Value::Null);
    reply(&mut f, old, watch_at(78));
    assert!(f.io.take().is_none());
    no_play(&pages);
}

#[test]
fn mark_then_play_late_detail_keeps_metadata_but_cannot_restore_an_old_position() {
    late_detail(false);
}

#[test]
fn mark_then_play_late_detail_keeps_a_new_rating_too() {
    late_detail(true);
}

fn late_detail(rate: bool) {
    let (mut f, pages) = setup(false);
    let cards = pages.ui.cards(&pages.ui.session().unwrap()).unwrap();
    let item = json!({"Id":"m","Name":"Title","Type":"Movie","RunTimeTicks":1200000000,
        "UserData":{"PlaybackPositionTicks":730000000,"Played":true}});
    cards.borrow_mut().card(&item, false, false).unwrap();
    visit(&pages, "film", "m", 1, false);
    f.tasks.drain();
    let (mut detail, mut old) = (None, None);
    while let Some((id, work)) = f.io.take() {
        let Work::Silo { command, .. } = work else { panic!("expected title read") };
        match text(&command["op"]) {
            "watch" => old = Some(id),
            "titleDetails" => detail = Some(id),
            "similar" => reply(&mut f, id, json!([])),
            "photoWidths" | "personalLists" | "membership" => reply(&mut f, id, json!(false)),
            _ => panic!("unexpected film operation"),
        }
    }
    let rating = rate.then(|| {
        pages.action("more", &[json!("m")]);
        pick(&pages, "Rate", 0);
        pick(&pages, "5 stars", 0);
        f.tasks.drain();
        f.operation("rateTitle").0
    });
    let write = unmark(&mut f, &pages, "Film", "m");
    automatic(&pages, &mut f);
    if let Some(id) = rating { reply(&mut f, id, Value::Null); }
    reply(&mut f, write, Value::Null);
    reply(&mut f, old.unwrap(), watch_at(73));
    reply(&mut f, detail.unwrap(), json!({"item":{"content_id":"m","type":"movie","title":"Full title",
        "user_rating":2, "user_data":{"position_seconds":73,"duration_seconds":120,"played":true}}}));
    let (fresh, _) = f.operation("watch");
    reply(&mut f, fresh, json!({"versions":[{"file_id":1}]}));
    let (item, at, _, _) = ready(&pages);
    assert_eq!(item["UserRating"], if rate { 10 } else { 2 });
    assert_eq!(item["Name"], "Full title");
    assert_eq!(at.as_f64(), Some(0.0));
    assert!(!episodes::is_watched(&item));
}

fn mark_then_play_over_earlier_write(rating: bool) {
    let (mut f, pages) = setup(false);
    let watch = film_visit(&mut f, &pages, Some("4"));
    let pending = if rating {
        pages.action("more", &[json!("m")]);
        pick(&pages, "Rate", 0);
        pick(&pages, "Remove my rating", 0);
        f.tasks.drain();
        f.operation("rateTitle").0
    } else {
        pages.action("watchlist", &[json!("m"), json!(true)]);
        f.tasks.drain();
        f.operation("setMembership").0
    };
    pages.action("more", &[json!("m")]);
    pick(&pages, "Mark as Watched", 0);
    f.tasks.drain();
    let write = f.operation("setWatched").0;
    automatic(&pages, &mut f);
    no_play(&pages);
    if rating {
        reply(&mut f, pending, Value::Null);
        assert!(pages.film("m").unwrap().detail.get("UserRating").is_none());
    } else {
        f.reply(pending, json!({"error":{"network":true}}));
        assert!(!pages.film("m").unwrap().listed);
    }
    while let Some(effect) = pages.ui.take() {
        assert!(!matches!(effect, Effect::Show(..) | Effect::Play(..) | Effect::PlayReady(..)),
            "an older write must not restart Details or start before Mark settles");
    }
    reply(&mut f, watch, watch_at(56));
    no_play(&pages);
    reply(&mut f, write, Value::Null);
    let (fresh, command) = f.operation("watch");
    assert_eq!(command["library"], "4");
    // A position in the first 30 seconds plays from the beginning.
    let position = if rating { 8 } else { 48 };
    reply(&mut f, fresh, watch_at(position));
    let (_, start, _, resolved) = ready(&pages);
    assert_eq!(resolved["user_data"]["position_seconds"], position);
    assert_eq!(start.as_f64(), Some(if rating { 0.0 } else { 48.0 }));
    no_play(&pages);
    assert!(f.io.take().is_none());
}

#[test]
fn mark_then_play_survives_an_earlier_watchlist_refusal() {
    mark_then_play_over_earlier_write(false);
}

#[test]
fn mark_then_play_survives_an_earlier_rating_confirmation() {
    mark_then_play_over_earlier_write(true);
}

fn audio_movie() -> Value {
    let mut movie = fixture_watch();
    movie.as_object_mut().unwrap().remove("series_id");
    movie["content_id"] = "m".into();
    movie["versions"][0]["effective_audio_track_index"] = 4.into();
    movie
}

fn audio_open(f: &mut Fixture, pages: &Details) {
    let read = film_visit(f, pages, None);
    reply(f, read, audio_movie());
    pages.action("options", &[json!("m")]);
}

fn audio_pick(pages: &Details, offset: usize) {
    let panel = last_page(pages, "panel");
    let rows = list(&panel["lines"]);
    let row = rows.iter().position(|line| line["label"] == "AUDIO").unwrap() + 1 + offset;
    assert_eq!(rows[row]["label"], if offset == 0 { "Auto" } else { "German" });
    pages.ui.choose(pages.ui.current_panel(), row);
}

#[test]
fn audio_auto_waits_for_dts_then_delete_and_refreshes_before_play() {
    let (mut f, pages) = setup(false);
    audio_open(&mut f, &pages);
    audio_pick(&pages, 1);
    f.tasks.drain();
    let (put, args) = f.operation("seriesAudio");
    assert_eq!((&args["id"], &args["index"], &args["track"]["index"]), (&json!("m"), &json!(0), &json!(4)));
    audio_pick(&pages, 0);
    pages.ui.close();
    automatic(&pages, &mut f);
    no_play(&pages);
    assert!(f.io.take().is_none(), "DELETE overtook PUT");
    reply(&mut f, put, Value::Null);
    let (delete, args) = f.operation("clearSeriesAudio");
    assert_eq!(args["id"], "m");
    no_play(&pages);
    assert!(f.io.take().is_none());
    reply(&mut f, delete, Value::Null);
    let (read, _) = f.operation("watch");
    let mut fresh = audio_movie();
    fresh["versions"][0]["effective_audio_track_index"] = 6.into();
    reply(&mut f, read, fresh);
    let (_, _, choices, watch) = ready(&pages);
    assert!(choices.get("audioIndex").is_none());
    assert_eq!(watch["versions"][0]["effective_audio_track_index"], 6);
    no_play(&pages);
}

#[test]
fn audio_auto_only_an_explicit_audio_pick_clears_even_on_reopening() {
    let (mut f, pages) = setup(false);
    audio_open(&mut f, &pages);
    pick(&pages, "720p", 0);
    pick(&pages, "Auto", 0); // VERSION
    pages.ui.panel_back(pages.ui.current_panel());
    f.tasks.drain();
    assert!(f.io.take().is_none());
    audio_open(&mut f, &pages);
    audio_pick(&pages, 0); // Already ticked, server may still have DTS.
    f.tasks.drain();
    let (delete, args) = f.operation("clearSeriesAudio");
    assert_eq!(args["id"], "m");
    pages.ui.close();
    automatic(&pages, &mut f);
    visit(&pages, "grid", "other", 1, false);
    reply(&mut f, delete, Value::Null);
    no_play(&pages);
    assert!(f.io.take().is_none());
}

#[test]
fn audio_auto_series_queues_behind_a_live_player_pick_and_cancels_on_focus_change() {
    let (mut f, pages) = setup(false);
    series(&mut f, &pages, false, true);
    let read = focus_four(&mut f, &pages);
    let mut watch = fixture_watch();
    watch["series_id"] = "s".into();
    watch["content_id"] = "e4".into();
    reply(&mut f, read, watch);
    let ui = pages.ui.clone();
    let who = ui.session().unwrap();
    let save = f.launch(move |_| async move {
        playback::save_audio_preference(&ui, &who, "s", &json!({"index":4,"codec":"dts"})).await
    });
    let (put, _) = f.operation("seriesAudio");
    pages.action("seriesOptions", &[json!("s")]);
    audio_pick(&pages, 0);
    pages.ui.close();
    pages.action("playEpisode", &[json!("e4"), json!(true)]);
    f.tasks.drain();
    no_play(&pages);
    assert!(f.io.take().is_none());
    reply(&mut f, put, Value::Null);
    assert!(save.take().is_ok());
    let (delete, args) = f.operation("clearSeriesAudio");
    assert_eq!(args["id"], "s");
    pages.action("seriesOn", &[json!("e1")]);
    reply(&mut f, delete, Value::Null);
    no_play(&pages);
}

#[test]
fn audio_auto_refusals_are_visible_block_reopened_play_and_allow_retry() {
    for (offset, op) in [(0, "clearSeriesAudio"), (1, "seriesAudio")] {
        let (mut f, pages) = setup(false);
        audio_open(&mut f, &pages);
        audio_pick(&pages, offset);
        pages.ui.close();
        automatic(&pages, &mut f);
        let (write, _) = f.operation(op);
        f.reply(write, json!({"error":{"status":503,"message":"never render this response"}}));
        let mut warned = false;
        while let Some(effect) = pages.ui.take() {
            match effect {
                Effect::Play(..) | Effect::PlayReady(..) => panic!("played after failed save"),
                Effect::Notice(words) => {
                    assert!(!words.contains("never render"));
                    warned |= words.to_lowercase().contains("audio");
                }
                _ => {}
            }
        }
        assert!(warned);
        let read = film_visit(&mut f, &pages, None);
        reply(&mut f, read, audio_movie());
        automatic(&pages, &mut f);
        no_play(&pages);
        pages.action("options", &[json!("m")]);
        let panel = last_page(&pages, "panel");
        let rows = list(&panel["lines"]);
        let row = rows.iter().position(|r| r["label"] == "AUDIO").unwrap() + 1 + offset;
        assert_ne!(rows[row]["tick"], 2, "failed pick shown as saved");
        pages.ui.choose(pages.ui.current_panel(), row);
        f.tasks.drain();
        let (retry, _) = f.operation(op);
        reply(&mut f, retry, Value::Null);
        pages.ui.close();
        automatic(&pages, &mut f);
        let (read, _) = f.operation("watch");
        reply(&mut f, read, audio_movie());
        assert_eq!(ready(&pages).2["audioIndex"].as_i64(), (offset == 1).then_some(4));
    }
}

#[test]
fn audio_auto_nested_copy_clears_older_track_but_preserves_other_choices() {
    let (mut f, pages) = setup(false);
    let read = film_visit(&mut f, &pages, None);
    reply(&mut f, read, audio_movie());
    pages.action("options", &[json!("m")]);
    pick(&pages, "30 min", 0);
    audio_pick(&pages, 1);
    pages.ui.close();
    f.tasks.drain();
    let (put, _) = f.operation("seriesAudio");
    reply(&mut f, put, Value::Null);
    visit(&pages, "film", "m", 2, false);
    finish_film(&mut f, "other", None);
    pages.action("options", &[json!("m")]);
    audio_pick(&pages, 0);
    pages.ui.close();
    f.tasks.drain();
    let (delete, args) = f.operation("clearSeriesAudio");
    assert_eq!(args["id"], "m");
    visit(&pages, "film", "m", 1, true);
    finish_film(&mut f, "other", None);
    automatic(&pages, &mut f);
    no_play(&pages);
    reply(&mut f, delete, Value::Null);
    let (read, _) = f.operation("watch");
    reply(&mut f, read, audio_movie());
    assert_eq!(ready(&pages).2, json!({"sleep":30}));
}

#[test]
fn audio_auto_late_failure_cannot_warn_or_launch_for_a_replacement_viewer() {
    let (mut f, pages) = setup(false);
    audio_open(&mut f, &pages);
    audio_pick(&pages, 0);
    pages.ui.close();
    automatic(&pages, &mut f);
    let (old, _) = f.operation("clearSeriesAudio");
    pages.ui.forget();
    pages.forget();
    let mut next = viewer();
    next["profileId"] = "other".into();
    next["profileToken"] = "other-proof".into();
    f.replace(next);
    audio_open(&mut f, &pages);
    audio_pick(&pages, 1);
    f.tasks.drain();
    let (put, args) = f.operation("seriesAudio");
    assert_eq!(args["profile"]["id"], "other");
    no_play(&pages);
    f.reply(old, json!({"error":{"network":true}}));
    assert!(pages.ui.take().is_none());
    reply(&mut f, put, Value::Null);
    assert_eq!(pages.film("m").unwrap().choices["audioIndex"], 4);
}

#[test]
fn audio_review_rejects_mismatched_movie_and_episode_writes() {
    for (series_page, content, parent) in [
        (false, "other", ""), (false, "m", "wrong"), (false, "e", "s"),
        (true, "e4", "wrong"), (true, "e1", "s"),
    ] {
        for offset in [0, 1] {
            let (mut f, pages) = setup(false);
            let read = if series_page {
                series(&mut f, &pages, false, true);
                focus_four(&mut f, &pages)
            } else { film_visit(&mut f, &pages, None) };
            let mut watch = audio_movie();
            watch["content_id"] = content.into();
            if !parent.is_empty() { watch["series_id"] = parent.into(); }
            reply(&mut f, read, watch);
            if series_page { pages.action("seriesOptions", &[json!("s")]); }
            else { pages.action("options", &[json!("m")]); }
            if content != if series_page { "e4" } else { "m" } {
                // A wrong title is rejected at Watch ingestion, before either audio row exists.
                assert!(!pages.ui.panel_is("Playback Options"));
                assert!(f.io.take().is_none(), "wrong title authorized a preference");
                continue;
            }
            audio_pick(&pages, offset);
            f.tasks.drain();
            assert!(f.io.take().is_none(), "conflicting Watch authorized a preference");
            assert!(std::iter::from_fn(|| pages.ui.take()).any(|effect|
                matches!(effect, Effect::Notice(words) if words.to_lowercase().contains("audio"))));
        }
    }
}

#[test]
fn audio_review_returning_viewer_plays_only_after_fresh_watch() {
    let (mut f, pages) = setup(false);
    audio_open(&mut f, &pages);
    audio_pick(&pages, 0);
    pages.ui.close();
    f.tasks.drain();
    let (old, _) = f.operation("clearSeriesAudio");
    let mut other = viewer();
    other["profileId"] = "other".into();
    other["profileToken"] = "other-proof".into();
    for account in [other, viewer()] {
        pages.ui.forget();
        pages.forget();
        f.replace(account);
        let id = film_visit(&mut f, &pages, None);
        reply(&mut f, id, audio_movie());
    }
    automatic(&pages, &mut f);
    no_play(&pages);
    assert!(f.io.take().is_none());
    reply(&mut f, old, Value::Null);
    let (read, command) = f.operation("watch");
    assert_eq!(command["profile"]["id"], "one");
    no_play(&pages);
    let mut fresh = audio_movie();
    fresh["versions"][0]["effective_audio_track_index"] = 6.into();
    reply(&mut f, read, fresh);
    let (_, _, choices, watch) = ready(&pages);
    assert!(choices.get("audioIndex").is_none());
    assert_eq!(watch["versions"][0]["effective_audio_track_index"], 6);
}

#[test]
fn audio_review_pick_cannot_use_pre_reset_watch_after_late_movie_detail() {
    let (mut f, pages) = setup(false);
    let ui = pages.ui.clone();
    let who = ui.session().unwrap();
    let _delete = ui.watches().write_audio(&ui, &who, "m", None);
    f.tasks.drain();
    let (delete, _) = f.operation("clearSeriesAudio");
    let result = f.launch(move |_| async move {
        playback::watch_start(&ui, &who, &json!({"Id":"m","Type":"Movie"})).await
    });
    if result.pending() {
        let (watch, _) = f.operation("watch");
        let (detail, _) = f.operation("catalogItem");
        reply(&mut f, watch, audio_movie());
        reply(&mut f, delete, Value::Null);
        reply(&mut f, detail, json!({"content_id":"m","type":"movie"}));
    }
    assert!(result.take().is_err(), "Pick used pre-reset audio capabilities");
}

#[test]
fn audio_blocker_late_series_identity_requires_fresh_watch_after_auto() {
    let (mut f, pages) = setup(false);
    let who = pages.ui.session().unwrap();
    let card = json!({"Id":"e","Type":"Episode","Name":"Opening","LibraryId":"4"});
    pages.ui.cards(&who).unwrap().borrow_mut().card(&card, false, false).unwrap();
    visit(&pages, "film", "e", 1, false);
    f.tasks.drain();
    let mut detail = None;
    let mut watch = fixture_watch();
    watch["series_id"] = "s".into();
    watch["versions"][0]["effective_audio_track_index"] = 4.into();
    while let Some((id, work)) = f.io.take() {
        let Work::Silo { command, .. } = work else { panic!("expected title read") };
        match text(&command["op"]) {
            "watch" => reply(&mut f, id, watch.clone()),
            "titleDetails" => detail = Some(id),
            "similar" => reply(&mut f, id, json!([])),
            "photoWidths" | "personalLists" | "membership" => reply(&mut f, id, json!(false)),
            _ => panic!("unexpected episode operation"),
        }
    }
    assert!(pages.film("e").unwrap().detail["SeriesId"].is_null());
    reply(&mut f, detail.unwrap(), json!({"item":{"type":"episode","content_id":"e","series_id":"s","title":"Opening"}}));
    assert_eq!(pages.film("e").unwrap().detail["SeriesId"], "s");
    pages.action("options", &[json!("e")]);
    audio_pick(&pages, 0);
    pages.ui.close();
    pages.action("play", &[json!("e")]);
    f.tasks.drain();
    let (delete, command) = f.operation("clearSeriesAudio");
    assert_eq!(command["id"], "s");
    assert!(f.io.take().is_none());
    no_play(&pages);
    reply(&mut f, delete, Value::Null);
    no_play(&pages);
    let (read, command) = f.operation("watch");
    assert_eq!(command["id"], "e");
    assert_eq!(command["library"], "4");
    watch["versions"][0]["effective_audio_track_index"] = 6.into();
    reply(&mut f, read, watch);
    let (item, _, choices, fresh) = ready(&pages);
    assert_eq!(item["SeriesId"], "s");
    assert!(choices.get("audioIndex").is_none());
    assert_eq!(fresh["versions"][0]["effective_audio_track_index"], 6);
    no_play(&pages);
}

#[test]
fn ordinary_play_rejects_another_titles_watch_and_retries_after_invalidation() {
    let (mut f, pages) = setup(false);
    let first = film_visit(&mut f, &pages, Some("library"));
    let mut movie = fixture_watch();
    movie["content_id"] = "m".into();
    reply(&mut f, first, movie.clone());

    // After an interrupted download, Play must validate its own new read.
    pages.invalidate_watch(Some("m"));
    automatic(&pages, &mut f);
    let (pending, request) = f.operation("watch");
    assert_eq!(request["id"], "m");
    let mut wrong = movie.clone();
    wrong["content_id"] = "different".into();
    wrong["versions"][0]["file_id"] = 99.into();
    reply(&mut f, pending, wrong);
    no_play(&pages);
    assert_eq!(pages.film("m").unwrap().watch.unwrap()["content_id"], "m");

    automatic(&pages, &mut f);
    let (retry, request) = f.operation("watch");
    assert_eq!(request["id"], "m");
    reply(&mut f, retry, movie);
    let (item, _, _, watch) = ready(&pages);
    assert_eq!(item["Id"], "m");
    assert_eq!(watch["content_id"], "m");
    assert_eq!(watch["versions"][0]["file_id"], 8);
    no_play(&pages);
}

#[test]
fn shared_watch_requires_an_exact_id_when_supplied() {
    let (mut f, pages) = setup(false);
    let id = "9007199254740993";
    for (body, accepted) in [
        (json!({}), true),
        (json!({"content_id":9007199254740993_u64}), true),
        (json!({"content_id":9007199254740992_u64}), false),
        (json!({"content_id":null}), false),
        (json!({"content_id":""}), false),
        (json!({"content_id":[id]}), false),
    ] {
        let ui = pages.ui.clone();
        let read = f.launch(move |client| async move {
            playback::get_watch_detail(&ui, &client.session().unwrap(), &json!({"Id":id}), true).await
        });
        let (ticket, request) = f.operation("watch");
        assert_eq!(request["id"], id);
        let supplied = body.get("content_id").is_some();
        reply(&mut f, ticket, body);
        let result = read.take();
        assert_eq!(result.is_ok(), accepted);
        if accepted {
            let watch = result.unwrap();
            assert_eq!(watch.get("content_id").and_then(Value::as_str), supplied.then_some(id));
        }
    }
}

#[test]
fn subtitle_identity_options_never_write_or_delete_another_series() {
    for series_page in [false, true] {
        for (label, occurrence) in [("Off", 0), ("Auto", 2), ("Brazilian Portuguese", 0)] {
            let (mut f, pages) = setup(false);
            let read = if series_page {
                series(&mut f, &pages, false, true);
                focus_four(&mut f, &pages)
            } else { film_visit(&mut f, &pages, None) };
            let mut watch = fixture_watch();
            watch["content_id"] = if series_page { "e4" } else { "m" }.into();
            watch["series_id"] = "unrelated".into();
            reply(&mut f, read, watch);
            if series_page { pages.action("seriesOptions", &[json!("s")]); }
            else { pages.action("options", &[json!("m")]); }
            pick(&pages, label, occurrence);
            f.tasks.drain();
            assert!(f.io.take().is_none(), "{series_page} {label} wrote an unrelated preference");
        }
    }
}

#[test]
fn subtitle_identity_options_save_and_clear_using_the_catalog_key_without_a_watch_parent() {
    for series_page in [false, true] {
        let (mut f, pages) = setup(false);
        let read = if series_page {
            series(&mut f, &pages, false, true);
            focus_four(&mut f, &pages)
        } else { film_visit(&mut f, &pages, None) };
        let mut watch = fixture_watch();
        watch["content_id"] = if series_page { "e4" } else { "m" }.into();
        watch.as_object_mut().unwrap().remove("series_id");
        reply(&mut f, read, watch);
        if series_page { pages.action("seriesOptions", &[json!("s")]); }
        else { pages.action("options", &[json!("m")]); }
        for (label, occurrence, expected) in [("Off", 0, "PUT"), ("Auto", 2, "DELETE")] {
            pick(&pages, label, occurrence);
            f.tasks.drain();
            let (id, Work::Fetch { method, url, .. }) = f.fetch() else { unreachable!() };
            assert_eq!(method, expected);
            assert!(url.ends_with(if series_page { "/subtitle-prefs/s" } else { "/subtitle-prefs/m" }));
            f.answer(id, 204, Value::Null);
        }
    }
}

#[test]
fn home_recheck_details_rejects_a_superseded_current_confirmation() {
    let (mut f, pages) = setup(false);
    open_rewatch(&mut f, &pages, false, 64);
    let older = unmark(&mut f, &pages, "Film", "m");
    let newer = unmark(&mut f, &pages, "Film", "m");
    let cards = pages.ui.cards(&pages.ui.session().unwrap()).unwrap();
    let tile = pages.film("m").unwrap().detail;
    cards.borrow_mut().card(&tile, false, false).unwrap();
    reply(&mut f, older, Value::Null);
    assert_eq!(cards.borrow().latest("m").unwrap().unwrap()["UserData"]["Played"], true);
    reply(&mut f, newer, Value::Null);
    assert_eq!(cards.borrow().latest("m").unwrap().unwrap()["UserData"]["Played"], false);
}

#[test]
fn playback_options_translates_controls_but_retains_actions_and_profile_data() {
    let (mut f, pages) = setup(false);
    let who = pages.ui.session().unwrap();
    pages.ui.load_resolution(&who);
    f.tasks.drain();
    let request = f.fetch().0;
    f.answer(request, 200, json!({"items":[{"key":"ui.app_language","value":"de-DE"}]}));
    let libraries = Shared::default();
    libraries.finish(Ok(json!([{"id":7,"name":"Subtitles"}])));
    pages.ui.library(&who).unwrap().bind_libraries(libraries);
    let request = film_visit(&mut f, &pages, None);
    reply(&mut f, request, json!({"content_id":"m","versions":[
        {"file_id":"41","library_id":"7","resolution":"2160p","hdr":true,"bitrate":25500},
        {"file_id":"42","resolution":"2160p","hdr":true,"bitrate":25500}
    ]}));
    pages.action("options", &[json!("m")]);
    let panel = last_page(&pages, "panel");
    assert_eq!(panel["title"], "Wiedergabeoptionen");
    assert!(pages.ui.panel_is("Playback Options"));
    let rows = list(&panel["lines"]);
    assert!(rows.iter().any(|r| r["heading"] == true && r["label"] == "Untertitel"));
    assert!(rows.iter().any(|r| r["label"] == "Aus" && r["round"] == true));
    let copies: Vec<_> = rows.iter().filter(|r| r["label"] == "4K · HDR").collect();
    assert_eq!(copies.len(), 2);
    assert_eq!(copies[0]["under"], "Subtitles");
    assert_eq!(copies[1]["under"], "");
}

#[test]
fn version_menu_keeps_identical_copies_selectable_with_profile_library_names() {
    for episode in [false, true] {
        let (mut f, pages) = setup(false);
        let who = pages.ui.session().unwrap();
        let libraries = Shared::default();
        libraries.finish(Ok(json!([{"id":7,"name":"Remux"},{"id":8,"name":"4K"}])));
        pages.ui.library(&who).unwrap().bind_libraries(libraries);
        let (request, page, id, options, start) = if episode {
            series(&mut f, &pages, false, true);
            (focus_four(&mut f, &pages), "s", "e4", "seriesOptions", "playEpisode")
        } else {
            (film_visit(&mut f, &pages, None), "m", "m", "options", "play")
        };
        let watch = json!({"content_id":id,"versions":[
            {"file_id":41,"library_id":7,"resolution":"2160p","hdr":true,"bitrate":25500},
            {"file_id":42,"library_id":"8","resolution":"2160p","hdr":true,"bitrate":25500}
        ]});
        let auto = playback::select_playback_version(&watch, &json!({}), 2160).unwrap()["file_id"].clone();
        assert_eq!(auto, 41);
        reply(&mut f, request, watch);
        pages.action(options, &[json!(page)]);
        let panel = last_page(&pages, "panel");
        let matches: Vec<_> = list(&panel["lines"]).iter().enumerate()
            .filter(|(_, row)| row["label"] == "4K · HDR").collect();
        assert_eq!(matches.len(), 2);
        for ((_, row), name) in matches.iter().zip(["Remux", "4K"]) {
            assert_eq!(row["value"], "25.5 Mbps");
            assert_eq!(row["under"], name);
        }
        pages.ui.choose(pages.ui.current_panel(), matches[1].0);
        pages.ui.close();
        pages.action(start, &[json!(id), json!(false)]);
        f.tasks.drain();
        let (item, _, choices, delivered) = ready(&pages);
        assert_eq!(item["Id"], id);
        assert_eq!(playback::select_playback_version(&delivered, &choices, 2160).unwrap()["file_id"], 42);
        assert_eq!(playback::select_playback_version(&delivered, &json!({}), 2160).unwrap()["file_id"], 41);
        assert_eq!(choices["fileId"], 42);
        assert_eq!(choices["pinsVersion"], true);
    }
}

#[test]
fn version_library_uses_only_the_current_successful_visible_list_and_unambiguous_ids() {
    let (mut f, pages) = setup(true);
    let who = pages.ui.session().unwrap();
    let library = pages.ui.library(&who).unwrap();
    let request = film_visit(&mut f, &pages, None);
    let mut watch = fixture_watch_for("m");
    watch["versions"][0]["library_id"] = json!(7);
    watch["versions"][0]["library_name"] = json!("untrusted name");
    watch["versions"][1]["library_id"] = json!(8);
    reply(&mut f, request, watch);
    let menu = || {
        pages.action("options", &[json!("m")]);
        let panel = last_page(&pages, "panel");
        let lines = list(&panel["lines"]);
        let under = |label| lines.iter().find(|r| r["label"] == label).unwrap()["under"].clone();
        let pair = (under("4K · DV · TrueHD"), under("720p"));
        pages.ui.close();
        pair
    };
    assert_eq!(menu(), (json!(""), json!("")));
    let previous = Shared::default();
    library.bind_libraries(previous.clone());
    previous.finish(Ok(json!([{"id":7,"name":"Old films"}])));
    assert_eq!(menu(), (json!("Old films"), json!("")));
    let fresh = Shared::default();
    library.bind_libraries(fresh.clone());
    assert_eq!(menu(), (json!(""), json!("")));
    fresh.finish(Ok(json!([{"id":8,"name":"  Family  "}])));
    assert_eq!(menu(), (json!(""), json!("Family")));
    let invalid = Shared::default();
    library.bind_libraries(invalid.clone());
    invalid.finish(Ok(json!([{"id":7,"name":"A"},{"id":7,"name":"B"},{"id":8,"name":"   "}])));
    assert_eq!(menu(), (json!(""), json!("")));
    let failed = Shared::default();
    library.bind_libraries(failed.clone());
    failed.finish(Err(Error::Changed));
    assert_eq!(menu(), (json!(""), json!("")));
}

#[test]
fn version_menu_never_carries_library_names_to_another_viewer() {
    let (mut f, pages) = setup(false);
    for (profile, first, second) in [("one", "Cinema", "Archive"), ("two", "Family", "")] {
        let mut next = viewer();
        next["profileId"] = profile.into();
        next["profileIsChild"] = (profile == "two").into();
        pages.ui.forget();
        pages.forget();
        f.replace(next);
        let who = pages.ui.session().unwrap();
        let library = pages.ui.library(&who).unwrap();
        assert!(library.viewer_libraries().is_none());
        let visible = Shared::default();
        let rows = if second.is_empty() { json!([{"id":7,"name":first}]) }
            else { json!([{"id":7,"name":first},{"id":8,"name":second}]) };
        visible.finish(Ok(rows));
        library.bind_libraries(visible);
        let request = film_visit(&mut f, &pages, None);
        let mut watch = fixture_watch_for("m");
        watch["versions"][0]["library_id"] = json!(7);
        watch["versions"][1]["library_id"] = json!(8);
        reply(&mut f, request, watch);
        pages.action("options", &[json!("m")]);
        let panel = last_page(&pages, "panel");
        for (label, name) in [("4K · DV · TrueHD", first), ("720p", second)] {
            let row = list(&panel["lines"]).iter().find(|r| r["label"] == label).unwrap();
            assert_eq!(row["under"], name);
        }
        pages.ui.close();
    }
}
