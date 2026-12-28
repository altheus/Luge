// Drive the same actions and replies as the retained title screen. All
// transport traffic is synthetic and even delayed timers stay on the fixture.
use super::*;
use crate::runtime::prefs::tracks;

fn series(f: &mut Fixture, pages: &Details, count: u32, at: i64, returning: bool) {
    series_at(f, pages, count, at, returning, 1);
}

fn series_at(f: &mut Fixture, pages: &Details, count: u32, at: i64, returning: bool, depth: usize) {
    pages.ui.begin_level("series", "s", depth, returning);
    pages.on_show("series");
    pages.show("series", "s");
    f.tasks.drain();
    while let Some((id, work)) = f.io.take() {
        let Work::Silo { command, .. } = work else { continue };
        match text(&command["op"]) {
            "photoWidths" | "personalLists" | "membership" => reply(f, id, json!(false)),
            "similar" => reply(f, id, json!([])),
            "titleDetails" => reply(f, id, json!({"item":{"content_id":"s","title":"Series","type":"series"}})),
            "seasons" => reply(f, id, json!([{"id":"one","season_number":1},{"id":"empty","season_number":2}])),
            "episodes" if command["season"] == 2 => reply(f, id, json!([])),
            "episodes" => {
                let episodes = (1..=count).map(|n| json!({"content_id":format!("e{n}"),"season_number":1,
                    "episode_number":n,"title":format!("Episode {n}"),"runtime":2,
                    "user_data":{"position_seconds":at}})).collect::<Vec<_>>();
                reply(f, id, json!(episodes));
            }
            "unavailableEpisodesCapability" => reply(f, id, json!(true)),
            "unavailableEpisodes" if count > 0 && command["id"] == "one" => reply(f, id, json!([
                {"content_id":"gap","episode_number":6,"season_number":1,"air_date":"2099-01-01","title":"Future"}
            ])),
            "unavailableEpisodes" => reply(f, id, json!([])),
            _ => panic!("unexpected series operation"),
        }
    }
}

fn focus(f: &mut Fixture, pages: &Details, episode: &str) -> u64 {
    pages.action("seriesOn", &[json!(episode)]);
    f.tasks.drain();
    let (id, Work::Timer(timer)) = f.io.take().unwrap() else { panic!("expected preview timer") };
    assert_eq!(timer.as_millis(), 250);
    f.io.deliver(id, Reply::Elapsed);
    f.tasks.drain();
    let (watch, command) = f.operation("watch");
    assert_eq!(command["id"], episode);
    watch
}

fn no_start(pages: &Details) {
    while let Some(effect) = pages.ui.take() {
        assert!(!matches!(effect, Effect::Play(..) | Effect::PlayReady(..)), "unexpected playback");
    }
}

fn position(at: i64) -> Value {
    json!({"content_id":"e1","versions":[{"file_id":1}],"user_data":{"position_seconds":at}})
}

#[test]
fn unavailable_focus_cancels_pending_play_and_preview_even_across_refresh() {
    let (mut f, pages) = setup(false);
    series(&mut f, &pages, 3, 0, false);
    let id = focus(&mut f, &pages, "e3");
    let page = last_page(&pages, "series");
    assert_eq!(page["series"]["seasons"][0]["episodes"][3]["id"], "");
    assert_eq!(page["series"]["seasons"][1]["episodes"], json!([]));
    pages.action("playEpisode", &[json!("e3"), json!(false)]);
    f.tasks.drain();
    pages.action("seriesOn", &[json!("")]);
    reply(&mut f, id, fixture_watch_for("e3"));
    no_start(&pages);
    series(&mut f, &pages, 3, 0, true);
    assert_eq!(last_page(&pages, "series")["options"], false);
    pages.action("playEpisode", &[json!("e1"), json!(true)]);
    pages.action("playEpisode", &[json!("e3"), json!(true)]);
    no_start(&pages);
    pages.action("seriesMore", &[json!("s")]);
    let panel = last_page(&pages, "panel");
    assert!(list(&panel["lines"]).iter().all(|line| !text(&line["label"]).starts_with("Mark Episode")
        && !text(&line["label"]).starts_with("Mark Season")));
    pages.ui.close();
    pages.action("seriesOn", &[json!("e2")]);
    pages.action("playEpisode", &[json!("e2"), json!(true)]);
    restart_watch(&mut f, &pages, "e2");
    let (item, start, choices) = play(&pages);
    assert_eq!(item["Id"], "e2");
    assert_eq!(start, 0);
    assert_eq!(choices, json!({}));
}

#[test]
fn blank_focus_retires_previous_episode_menu_and_track_choices() {
    let (mut f, pages) = setup(false);
    series(&mut f, &pages, 3, 0, false);
    let id = focus(&mut f, &pages, "e3");
    reply(&mut f, id, fixture_watch_for("e3"));
    pages.action("seriesOptions", &[json!("s")]);
    pick(&pages, "720p", 0);
    pages.ui.close();
    pages.action("seriesMore", &[json!("s")]);
    let panel = last_page(&pages, "panel");
    let row = list(&panel["lines"]).iter().position(|line| line["label"] == "Mark Episode Watched").unwrap();
    let revision = pages.ui.current_panel();
    pages.action("seriesOn", &[json!("")]);
    pages.ui.choose(revision, row);
    f.tasks.drain();
    assert!(f.io.take().is_none(), "a hidden episode was marked");
    let page = last_page(&pages, "series");
    assert_eq!(page["options"], false);
    assert!(list(&page["choices"]).iter().all(|line| line[1] == ""));
    pages.action("seriesOptions", &[json!("s")]);
    assert!(!pages.ui.panel_is("Playback Options"));
}

#[test]
fn removed_third_episode_offers_first_of_two_survivors_and_retires_old_mark() {
    let (mut f, pages) = setup(false);
    series(&mut f, &pages, 3, 0, false);
    let watch = focus(&mut f, &pages, "e3");
    reply(&mut f, watch, fixture_watch_for("e3"));
    pages.action("seriesMore", &[json!("s")]);
    let old = pages.ui.current_panel();
    let sheet = last_page(&pages, "panel");
    let row = list(&sheet["lines"]).iter().position(|line| line["label"] == "Mark Episode Watched").unwrap();
    pages.ui.begin_level("grid", "other", 2, false);
    pages.on_show("grid");
    series(&mut f, &pages, 2, 0, true);
    pages.ui.choose(old, row);
    f.tasks.drain();
    assert!(f.io.take().is_none());
    let data = last_page(&pages, "series");
    let season = &data["series"]["seasons"][0];
    assert_eq!(season["episodes"][1]["id"], "e2");
    assert_eq!(season["at"], 0);
    assert_eq!(season["episodes"][0]["id"], "e1");
    assert_eq!(data["options"], false);
    pages.action("playEpisode", &[json!("e1"), json!(true)]);
    restart_watch(&mut f, &pages, "e1");
    assert_eq!(play(&pages).0["Id"], "e1");
    pages.action("seriesMore", &[json!("s")]);
    pick(&pages, "Mark Episode Watched", 0);
    f.tasks.drain();
    let (_, command) = f.operation("setWatched");
    assert_eq!(command["id"], "e1");
}

#[test]
fn focused_label_restart_and_time_left_use_the_watch_thresholds() {
    for (catalog, fresh, resume) in [(0, 64, true), (50, 0, false), (50, 30, false),
        (0, 31, true), (0, 114, true), (50, 115, false)] {
        let (mut f, pages) = setup(false);
        series(&mut f, &pages, 2, catalog, false);
        let id = focus(&mut f, &pages, "e1");
        reply(&mut f, id, position(fresh));
        let page = last_page(&pages, "series");
        let rows = &page["series"]["seasons"][0]["episodes"];
        assert_eq!(rows[0]["resume"], resume);
        assert_eq!(rows[0]["play"], if resume { "Resume S1:E1" } else { "Play S1:E1" });
        assert_eq!(rows[0]["left"].is_object(), resume);
        if resume { assert_eq!(rows[0]["left"]["part"].as_f64(), Some(fresh as f64 / 120.0)); }
        assert_eq!(rows[1]["resume"], catalog > 30);
        pages.action("playEpisode", &[json!("e1"), json!(false)]);
        f.tasks.drain();
        assert_eq!(play(&pages).1.as_f64(), Some(if resume { fresh as f64 } else { 0.0 }));
    }
}

fn split() -> Value {
    json!({"versions":[
        {"file_id":1,"resolution":"1080p","duration":120,"presentation_kind":"split_episode",
            "presentation_group_key":"g","presentation_part_index":1,"presentation_part_total":2,
            "audio_tracks":[{"codec":"truehd"}]},
        {"file_id":2,"resolution":"2160p","duration_seconds":120,"presentation_kind":"split_episode",
            "presentation_group_key":"g","presentation_part_index":2,"presentation_part_total":2,
            "audio_tracks":[{"codec":"dts"}]}
    ],"playback_variants":[{"presentation_kind":"split_episode","part_count":2,"parts":[
        {"part_index":1,"versions":[{"file_id":1}]},{"part_index":2,"versions":[{"file_id":2}]}
    ]}],"user_data":{"position_seconds":170}})
}

#[test]
fn split_episode_label_uses_the_whole_presentation_and_clears_after_leave() {
    let (mut f, pages) = setup(false);
    series(&mut f, &pages, 2, 0, false);
    let id = focus(&mut f, &pages, "e1");
    reply(&mut f, id, split());
    let page = last_page(&pages, "series");
    let first = &page["series"]["seasons"][0]["episodes"][0];
    assert_eq!(first["play"], "Resume S1:E1");
    assert_eq!(first["left"]["text"], "1m left");
    pages.action("playEpisode", &[json!("e1"), json!(false)]);
    f.tasks.drain();
    let (item, start, _) = play(&pages);
    assert_eq!(start.as_f64(), Some(170.0));
    pages.left(&item, 0.0, true);
    pages.action("seriesOn", &[json!("e1")]);
    let page = last_page(&pages, "series");
    assert_eq!(page["series"]["seasons"][0]["episodes"][0]["play"], "Play S1:E1");
}

#[test]
fn version_projection_keeps_part_identity_and_preserves_original_tracks() {
    let watch = split();
    let input = tracks::version_input(&watch, &json!({}), 2160).unwrap();
    assert_eq!(input["watch"]["playback_variants"], watch["playback_variants"]);
    for i in [0, 1] {
        let projected = &input["watch"]["versions"][i];
        for field in ["presentation_kind","presentation_group_key","presentation_part_index","presentation_part_total"] {
            assert_eq!(projected[field], watch["versions"][i][field]);
        }
        assert!(projected.get("audio_tracks").is_none());
    }
    let file = playback::select_playback_version(&watch, &json!({}), 2160).unwrap();
    assert!(std::ptr::eq(file, &watch["versions"][0]));
    assert_eq!(file["audio_tracks"][0]["codec"], "truehd");
    assert_eq!(watch["versions"][1]["audio_tracks"][0]["codec"], "dts");
    let editions = playback::playback_editions(&watch, 2160);
    assert_eq!(editions[0]["fileIds"], json!([1, 2]));
    assert_eq!(list(&editions[0]["versions"]).len(), 1);
    let plain = json!({"versions":[{"file_id":"plain"}],"playback_variants":[{"parts":[{"versions":[{"file_id":"plain"}]}]}]});
    assert_eq!(playback::select_playback_version(&plain, &json!({}), 2160).unwrap()["file_id"], "plain");
}

fn later_only(id: &str) -> Value {
    let mut watch = fixture_watch_for(id);
    watch["playback_variants"] = json!([{"part_count":2,"parts":[{"part_index":2,
        "versions":[{"file_id":8},{"file_id":10}]}]}]);
    watch
}

#[test]
fn ordered_second_part_alone_cannot_be_selected_pinned_or_offered() {
    let watch = later_only("m");
    assert!(playback::playback_editions(&watch, 2160).is_empty());
    assert!(playback::select_playback_version(&watch, &json!({}), 2160).is_none());
    assert!(playback::select_playback_version(&watch, &json!({"fileId":8,"pinsVersion":true}), 2160).is_none());
    let (mut f, pages) = setup(false);
    let held = film_visit(&mut f, &pages, None);
    reply(&mut f, held, watch);
    pages.action("options", &[json!("m")]);
    if pages.ui.panel_is("Playback Options") {
        let panel = last_page(&pages, "panel");
        assert!(list(&panel["lines"]).iter().all(|row|
            !matches!(text(&row["label"]), "VERSION" | "Japanese" | "720p")));
    }
}

#[test]
fn legacy_later_only_originals_are_not_an_automatic_or_pinned_start() {
    let mut watch = fixture_watch();
    for file in watch["versions"].as_array_mut().unwrap() {
        file["presentation_part_index"] = 2.into();
        file["presentation_part_total"] = 2.into();
    }
    assert!(playback::playback_editions(&watch, 2160).is_empty());
    assert!(playback::select_playback_version(&watch, &json!({}), 2160).is_none());
    assert!(playback::select_playback_version(&watch, &json!({"fileId":8,"pinsVersion":true}), 2160).is_none());
}

#[test]
fn detail_and_browse_cannot_start_an_incomplete_ordered_title() {
    let (mut f, pages) = setup(false);
    let held = film_visit(&mut f, &pages, None);
    reply(&mut f, held, later_only("m"));
    for restart in [false, true] {
        pages.action("play", &[json!("m"), json!(restart)]);
        f.tasks.drain();
        no_start(&pages);
    }
    let ui = pages.ui.clone();
    let result = f.launch(move |client| async move {
        playback::watch_start(&ui, &client.session().unwrap(), &json!({"Id":"e","Type":"Episode"})).await
    });
    let id = f.operation("watch").0;
    reply(&mut f, id, later_only("e"));
    assert!(result.take().unwrap().is_none());
}

#[test]
fn same_library_series_levels_keep_independent_focus_options_play_and_mark() {
    let (mut f, pages) = setup(false);
    let who = pages.ui.session().unwrap();
    let card = json!({"Id":"s","Type":"Series","Name":"Title","LibraryId":"4"});
    pages.ui.cards(&who).unwrap().borrow_mut().card(&card, false, false).unwrap();
    series(&mut f, &pages, 2, 0, false);
    let read = focus(&mut f, &pages, "e1");
    reply(&mut f, read, fixture_watch_for("e1"));
    pages.action("seriesOptions", &[json!("s")]);
    pick(&pages, "30 min", 0);
    pages.ui.close();
    let first = pages.record("series", "s").unwrap();
    pages.ui.begin_level("person", "cast", 2, false);
    pages.on_show("person");
    series_at(&mut f, &pages, 2, 0, false, 3);
    assert!(!Rc::ptr_eq(&first, &pages.record("series", "s").unwrap()));
    let read = focus(&mut f, &pages, "e2");
    reply(&mut f, read, fixture_watch_for("e2"));
    pages.action("seriesOptions", &[json!("s")]);
    pick(&pages, "720p", 0);
    pages.ui.close();
    pages.ui.begin_level("person", "cast", 2, true);
    pages.on_show("person");
    series(&mut f, &pages, 2, 0, true);
    let data = last_page(&pages, "series");
    let season = &data["series"]["seasons"][0];
    assert_eq!(season["episodes"][season["at"].as_u64().unwrap() as usize]["id"], "e1");
    pages.action("playEpisode", &[json!("e2"), json!(true)]);
    f.tasks.drain();
    no_start(&pages);
    assert!(f.io.take().is_none());
    pages.action("playEpisode", &[json!("e1"), json!(false)]);
    f.tasks.drain();
    let (read, command) = f.operation("watch");
    assert_eq!(command["library"], "4");
    assert_eq!(command["id"], "e1");
    reply(&mut f, read, position(65));
    let (item, at, choices, watch) = ready(&pages);
    assert_eq!(item["Id"], "e1");
    assert_eq!(at.as_f64(), Some(65.0));
    assert_eq!(choices, json!({"sleep":30}));
    assert_eq!(watch["content_id"], "e1");
    pages.action("seriesOptions", &[json!("s")]);
    let options = last_page(&pages, "panel");
    assert!(list(&options["lines"]).iter().any(|line| line["label"] == "30 min" && line["tick"] == 2));
    pages.ui.close();
    pages.action("seriesMore", &[json!("s")]);
    pick(&pages, "Mark Episode Watched", 0);
    f.tasks.drain();
    let (_, command) = f.operation("setWatched");
    assert_eq!(command["id"], "e1");
}

#[test]
fn native_recovery_from_a_blank_selection_restores_the_actual_episode() {
    let (mut f, pages) = setup(false);
    series(&mut f, &pages, 0, 0, false);
    let initial = last_page(&pages, "series");
    assert_eq!(initial["series"]["seasons"][0]["episodes"], json!([]));
    pages.action("seriesOn", &[json!("")]);
    series(&mut f, &pages, 1, 0, true);
    let data = last_page(&pages, "series");
    let row = &data["series"]["seasons"][0];
    let actual = &row["episodes"][row["at"].as_u64().unwrap() as usize]["id"];
    assert_eq!(actual, "e1");
    // Native settle reports its replacement for a vanished gap or empty season.
    pages.action("seriesOn", &[actual.clone()]);
    pages.action("playEpisode", &[actual.clone(), json!(true)]);
    restart_watch(&mut f, &pages, "e1");
    let (item, start, choices, _) = ready(&pages);
    assert_eq!(item["Id"], "e1");
    assert_eq!(start.as_f64(), Some(0.0));
    assert_eq!(choices, json!({}));
    pages.action("seriesOptions", &[json!("s")]);
    assert!(pages.ui.panel_is("Playback Options"));
    pages.ui.close();
    pages.action("seriesMore", &[json!("s")]);
    pick(&pages, "Mark Episode Watched", 0);
    f.tasks.drain();
    let (_, command) = f.operation("setWatched");
    assert_eq!(command["id"], "e1");
}

#[test]
fn split_episode_restart_carries_the_exact_watch_behind_the_resume_label() {
    let (mut f, pages) = setup(false);
    series(&mut f, &pages, 2, 0, false);
    let read = focus(&mut f, &pages, "e1");
    reply(&mut f, read, split());
    let data = last_page(&pages, "series");
    let row = &data["series"]["seasons"][0]["episodes"][0];
    assert_eq!(row["resume"], true);
    assert_eq!(row["left"]["part"].as_f64(), Some(170.0 / 240.0));
    pages.action("playEpisode", &[json!("e1"), json!(true)]);
    f.tasks.drain();
    assert!(f.io.take().is_none());
    let (_, at, _, watch) = ready(&pages);
    assert_eq!(at.as_f64(), Some(0.0));
    assert_eq!(watch["user_data"]["position_seconds"], 170);
    assert_eq!(watch["versions"], split()["versions"]);
    assert_eq!(watch["playback_variants"], split()["playback_variants"]);
}

#[test]
fn confirmed_episode_season_and_series_marks_evict_the_affected_watch_reads() {
    for (label, target, affected) in [
        ("Episode", "e1", &["e1"][..]),
        ("Season 1", "one", &["one", "e1", "e2"][..]),
        ("Series", "s", &["s", "one", "empty", "e1", "e2"][..]),
    ] {
        let (mut f, pages) = setup(false);
        series(&mut f, &pages, 2, 0, false);
        let id = focus(&mut f, &pages, "e1");
        reply(&mut f, id, position(64));
        let cache = pages.ui.watches();
        let who = pages.ui.session().unwrap();
        let reads: Vec<_> = ["s","one","empty","e1","e2","other"].into_iter().map(|id| {
            (id, cache.begin(&pages.ui, &who, &json!({"Id":id}), false).unwrap())
        }).collect();
        f.tasks.drain();
        while let Some((id, work)) = f.io.take() {
            let Work::Silo { command, .. } = work else { panic!("expected Watch") };
            assert_eq!(command["op"], "watch");
            let mut watch = position(64);
            watch["content_id"] = command["id"].clone();
            reply(&mut f, id, watch);
        }
        pages.action("seriesMore", &[json!("s")]);
        pick(&pages, &format!("Mark {label} Watched"), 0);
        f.tasks.drain();
        let (write, command) = f.operation("setWatched");
        assert_eq!(command["id"], target);
        assert!(reads.iter().all(|(id, read)| cache.current(id, read)));
        reply(&mut f, write, Value::Null);
        for (id, read) in reads {
            assert_eq!(cache.current(id, &read), !affected.contains(&id), "mark {label} affected {id}");
        }
        pages.action("playEpisode", &[json!("e1"), json!(false)]);
        f.tasks.drain();
        no_start(&pages);
        let (id, command) = f.operation("watch");
        assert_eq!(command["id"], "e1");
        reply(&mut f, id, position(0));
        assert_eq!(ready(&pages).1.as_f64(), Some(0.0));
    }
}

#[test]
fn mark_then_play_season_keeps_the_current_episode_and_refreshes_its_position() {
    let (mut f, pages) = setup(false);
    series(&mut f, &pages, 2, 61, false);
    let old = focus(&mut f, &pages, "e1");
    pages.action("seriesMore", &[json!("s")]);
    pick(&pages, "Mark Season 1 Watched", 0);
    f.tasks.drain();
    let (write, _) = f.operation("setWatched");
    pages.action("playEpisode", &[json!("e1"), json!(false)]);
    f.tasks.drain();
    reply(&mut f, write, Value::Null);
    reply(&mut f, old, position(61));
    no_start(&pages);
    let (fresh, command) = f.operation("watch");
    assert_eq!(command["id"], "e1");
    reply(&mut f, fresh, json!({"content_id":"e1","versions":[{"file_id":1}]}));
    let (item, at, _, _) = ready(&pages);
    assert_eq!(item["Id"], "e1");
    assert_eq!(at.as_f64(), Some(0.0));
    no_start(&pages);
}
