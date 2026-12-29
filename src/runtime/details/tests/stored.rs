// Synthetic v2 bodies, the real Details panel and the private PlayReady handoff.
use super::*;

mod alignment;

const TRACK: &str = "9007199254740993";

fn watch(id: &str) -> Value {
    let mut watch = fixture_watch_for(id);
    if id == "m" { watch.as_object_mut().unwrap().remove("series_id"); }
    watch["versions"][0]["file_id"] = "42".into();
    watch
}

fn opened() -> (Fixture, Details) {
    let (mut f, pages) = setup(false);
    let read = film_visit(&mut f, &pages, Some("library"));
    reply(&mut f, read, watch("m"));
    pages.action("options", &[json!("m")]);
    (f, pages)
}

fn tracks() -> Value {
    let first = json!({"id":"7","media_file_id":"42","provider":"example","language":"en",
        "format":"srt","release_name":"","score":0,"hearing_impaired":false,
        "created_at":"2026-01-02T03:04:05.678Z","timing":{"offset_ms":0,"scale":1}});
    let mut next = first.clone();
    next["id"] = TRACK.into();
    next["language"] = "pt-BR".into();
    next["hearing_impaired"] = true.into();
    json!({"subtitles":[first, next]})
}

fn fetch(f: &mut Fixture, file: &str) -> u64 {
    f.tasks.drain();
    let (id, Work::Fetch { method, url, body, .. }) = f.fetch() else { unreachable!() };
    assert_eq!(method, "GET");
    assert_eq!(url, format!("{HOME}/api/v2/subtitles/{file}"));
    assert!(body.is_empty() && f.io.take().is_none());
    id
}

fn load(f: &mut Fixture, pages: &Details) -> u64 {
    pick(pages, "Stored subtitles", 0);
    fetch(f, "42")
}

fn choose(f: &mut Fixture, pages: &Details) {
    let read = load(f, pages);
    f.answer(read, 200, tracks());
    let revision = pages.ui.current_panel();
    pages.ui.choose(revision, 1);
    pages.ui.choose(revision, 0);
    f.tasks.drain();
    assert!(f.io.take().is_none(), "a private pick must not write a preference");
}

fn expected() -> Value {
    json!({"fileId":"42","id":TRACK,"language":"pt-BR","hearingImpaired":true})
}

const LOSS: &str = "Stored track unavailable. Captions are off.";

fn lost_panel(pages: &Details) {
    let panel = last_page(pages, "panel");
    assert_eq!(panel["title"], "Playback Options");
    assert_eq!(panel["text"], LOSS);
    assert!(!panel.to_string().contains(TRACK));
    let rows = list(&panel["lines"]);
    let section = rows.iter().position(|row| row["label"] == "SUBTITLES").unwrap();
    assert_eq!(rows[section + 2]["label"], "Off");
    assert_eq!(rows[section + 2]["tick"], 2);
}

#[test]
fn direct_play_lost_original_before_or_after_preview_keeps_the_reason_and_starts_once() {
    for timing in ["preview", "waiting", "unchanged_watch"] {
        let (mut f, pages) = opened();
        choose(&mut f, &pages);
        pages.ui.close();
        if timing == "unchanged_watch" {
            pages.ui.accept_quality(&pages.ui.session().unwrap(), &json!("720p"));
            review::automatic(&pages, &mut f);
        } else {
            let read = film_visit(&mut f, &pages, Some("library"));
            if timing == "waiting" { review::automatic(&pages, &mut f); }
            let mut fresh = watch("m");
            fresh["versions"].as_array_mut().unwrap().remove(0);
            reply(&mut f, read, fresh);
            if timing == "preview" { review::automatic(&pages, &mut f); }
        }
        let (_, _, choices, _) = ready(&pages);
        assert_eq!(choices, json!({"subtitleOff":true}), "{timing}");
        review::no_play(&pages);
        assert!(f.io.take().is_none());
        pages.action("options", &[json!("m")]);
        lost_panel(&pages);
        pages.ui.close();
        pages.action("options", &[json!("m")]);
        lost_panel(&pages);
    }
}

#[test]
fn explicit_pick_survives_a_failed_preference_write_and_preserves_audio_sleep_and_file() {
    let (mut f, pages) = opened();
    pick(&pages, "Japanese", 0);
    f.tasks.drain();
    let audio = f.operation("seriesAudio").0;
    reply(&mut f, audio, Value::Null);
    pick(&pages, "30 min", 0);
    pick(&pages, "Brazilian Portuguese", 0);
    f.tasks.drain();
    let previous = f.fetch().0;
    let read = load(&mut f, &pages);
    f.answer(read, 200, tracks());
    let panel = last_page(&pages, "panel");
    assert_eq!(panel["lines"][0]["label"], panel["lines"][1]["label"]);
    assert_eq!(panel["lines"][1]["under"], "Brazilian Portuguese · SDH · example · SRT");
    assert!(!panel.to_string().contains(TRACK));
    assert_eq!(pages.film("m").unwrap().choices["subtitleIndex"], 0);
    pages.ui.choose(pages.ui.current_panel(), 1);
    f.answer(previous, 503, Value::Null);
    let panel = last_page(&pages, "panel");
    assert!(!panel.to_string().contains(TRACK));
    let rows = list(&panel["lines"]);
    let selected = rows.iter().find(|r| r["label"] == "Stored subtitles").unwrap();
    assert_eq!(selected["tick"], 2);
    assert_eq!(selected["under"], "Brazilian Portuguese · SDH");
    assert_eq!(rows.iter().find(|r| r["value"] == "Use subtitle settings").unwrap()["tick"], 1);
    let film = pages.film("m").unwrap();
    let summary = pages.choice_summary(&pages.ui.session().unwrap(), film.watch.as_ref().unwrap(), &film.choices);
    assert_eq!(summary["subtitles"], "Stored · Brazilian Portuguese · SDH");
    pages.ui.close();
    review::automatic(&pages, &mut f);
    review::no_play(&pages);
    let read = f.operation("watch").0;
    reply(&mut f, read, watch("m"));
    let (_, _, choices, _) = ready(&pages);
    assert_eq!(choices, json!({"audioIndex":6,"sleep":30,"subtitleOff":false,"storedSubtitle":expected()}));
    assert!(f.io.take().is_none());
}

#[test]
fn choosing_off_auto_a_catalog_track_or_another_version_clears_the_stored_choice() {
    for (label, occurrence) in [("Off", 0), ("Auto", 2), ("Brazilian Portuguese", 0), ("720p", 0)] {
        let (mut f, pages) = opened();
        choose(&mut f, &pages);
        pick(&pages, "15 min", 0);
        assert_eq!(pages.film("m").unwrap().choices["storedSubtitle"], expected());
        pick(&pages, label, occurrence);
        let choices = pages.film("m").unwrap().choices;
        assert!(choices.get("storedSubtitle").is_none());
        assert_eq!(choices["sleep"], 15);
        match label {
            "720p" => {
                assert_eq!(choices["fileId"], 10);
                pick(&pages, "Stored subtitles", 0);
                let read = fetch(&mut f, "10");
                f.answer(read, 200, tracks()); // file 42 cannot be chosen on 10
                assert_eq!(last_page(&pages, "panel")["lines"][0]["label"], "Back");
            }
            "Brazilian Portuguese" => assert_eq!(choices["subtitleIndex"], 0),
            _ => assert_eq!(choices["subtitleOff"], label == "Off"),
        }
        f.tasks.drain();
        if label != "720p" {
            let (_, Work::Fetch { body, .. }) = f.fetch() else { unreachable!() };
            assert!(!body.contains(TRACK));
        }
        assert!(f.io.take().is_none());
    }
}

#[test]
fn refresh_tracks_the_exact_choice_after_reorder_and_rejects_stale_ok() {
    let (mut f, pages) = opened();
    choose(&mut f, &pages);
    let read = load(&mut f, &pages);
    f.answer(read, 200, tracks());
    let old = pages.ui.current_panel();
    pick(&pages, "Refresh", 0);
    pages.ui.choose(old, 0);
    let fresh = fetch(&mut f, "42");
    let mut rows = tracks();
    rows["subtitles"].as_array_mut().unwrap().reverse();
    f.answer(fresh, 200, rows.clone());
    let panel = last_page(&pages, "panel");
    assert_eq!(panel["at"], 0);
    assert_eq!(panel["lines"][0]["tick"], 2);
    assert_eq!(panel["lines"][1]["tick"], 1);
    pages.ui.choose(old, 1);
    assert_eq!(pages.film("m").unwrap().choices["storedSubtitle"], expected());
    pages.ui.choose(pages.ui.current_panel(), 2);
    let refresh = fetch(&mut f, "42");
    rows["subtitles"][0]["hearing_impaired"] = false.into();
    f.answer(refresh, 200, rows);
    let changed = last_page(&pages, "panel");
    assert!(text(&changed["text"]).contains("changed"));
    assert!(list(&changed["lines"]).iter().all(|row| row["tick"] != 2));
    pages.ui.panel_back(pages.ui.current_panel());
    assert_eq!(pages.film("m").unwrap().choices["storedSubtitle"], expected());
    assert!(f.io.take().is_none());
}

#[test]
fn back_and_reopen_use_only_the_latest_listing_and_never_resurrect_a_panel() {
    let (mut f, pages) = opened();
    let old = load(&mut f, &pages);
    pages.ui.panel_back(pages.ui.current_panel());
    let new = load(&mut f, &pages);
    f.answer(new, 200, json!({"subtitles":[]}));
    let panel = last_page(&pages, "panel");
    assert!(text(&panel["text"]).contains("No stored"));
    let revision = pages.ui.current_panel();
    f.answer(old, 200, tracks());
    assert_eq!(pages.ui.current_panel(), revision);
    assert!(pages.ui.take().is_none());
    pages.ui.panel_back(revision);
    let last = load(&mut f, &pages);
    f.answer(last, 503, json!({"message":"wire failure"}));
    let panel = last_page(&pages, "panel");
    assert!(!panel.to_string().contains("wire failure"));
    assert_eq!(panel["lines"][0]["label"], "Back");
    assert_eq!(pages.film("m").unwrap().choices, json!({}));
    assert!(f.io.take().is_none());
}

#[test]
fn stale_viewer_library_file_or_watch_blocks_both_read_and_selection() {
    for boundary in ["read", "select"] {
        for change in ["profile", "library", "file", "read", "visit"] {
            let (mut f, pages) = opened();
            let title = pages.record("film", "m").unwrap();
            let id = load(&mut f, &pages);
            if boundary == "select" { f.answer(id, 200, tracks()); }
            let ticket = pages.ui.current_panel();
            match change {
                "profile" => {
                    let mut next = viewer();
                    next["profileId"] = "two".into();
                    f.replace(next);
                }
                "library" => title.borrow_mut().film.detail["LibraryId"] = "other".into(),
                "file" => title.borrow_mut().film.watch.as_mut().unwrap()["versions"][0]["file_id"] = "55".into(),
                "read" => title.borrow_mut().film.watch.as_mut().unwrap()["readAt"] = (-1).into(),
                _ => pages.ui.begin_level("film", "m", pages.ui.depth(), true),
            }
            if boundary == "read" { f.answer(id, 200, tracks()); }
            pages.ui.choose(ticket, 1);
            assert_eq!(pages.ui.current_panel(), 0, "{boundary}, {change}");
            assert_eq!(title.borrow().film.choices, json!({}));
            assert!(f.io.take().is_none());
        }
    }
}

#[test]
fn a_new_original_after_revisiting_falls_back_to_off_without_a_pin() {
    let (mut f, pages) = opened();
    choose(&mut f, &pages);
    pages.ui.close();
    let read = film_visit(&mut f, &pages, Some("library"));
    let mut fresh = watch("m");
    fresh["versions"].as_array_mut().unwrap().remove(0);
    reply(&mut f, read, fresh);
    let mut noticed = false;
    while let Some(effect) = pages.ui.take() {
        if let Effect::Notice(words) = effect { noticed |= words.contains("Captions are off"); }
    }
    assert!(noticed);
    review::automatic(&pages, &mut f);
    let (_, _, choices, _) = ready(&pages);
    assert_eq!(choices, json!({"subtitleOff":true}));
    assert!(f.io.take().is_none());
}

#[test]
fn stored_tracks_are_hidden_for_children_and_restriction_closes_a_visible_list_even_if_save_fails() {
    let (mut f, pages) = setup(true);
    let read = film_visit(&mut f, &pages, None);
    reply(&mut f, read, watch("m"));
    pages.action("options", &[json!("m")]);
    assert!(!last_page(&pages, "panel").to_string().contains("Stored subtitles"));

    let (mut f, pages) = opened();
    let title = pages.record("film", "m").unwrap();
    let read = load(&mut f, &pages);
    f.answer(read, 200, tracks());
    let ticket = pages.ui.current_panel();
    let bar = crate::runtime::browse::Browse::new(pages.ui.clone());
    bar.bar();
    f.tasks.drain();
    let mut profiles = None;
    while let Some((id, work)) = f.io.take() {
        if matches!(work, Work::Silo { command, .. } if command["op"] == "profiles") {
            profiles = Some(id);
        }
    }
    reply(&mut f, profiles.unwrap(), json!([{"id":"one","isChild":true}]));
    assert_eq!(f.saved.active().unwrap()["profileIsChild"], true);
    assert_eq!(pages.ui.current_panel(), 0);
    pages.ui.choose(ticket, 1);
    assert_eq!(title.borrow().film.choices, json!({}));
    let mut failed = false;
    while let Some(effect) = pages.ui.take() {
        if let Effect::Notice(words) = effect { failed |= words.contains("save the account"); }
    }
    assert!(failed);
}

#[test]
fn episode_round_trip_cannot_revive_a_stored_list() {
    let (mut f, pages) = setup(false);
    review::series(&mut f, &pages, false, true);
    let read = review::focus_four(&mut f, &pages);
    reply(&mut f, read, watch("e4"));
    pages.action("seriesOptions", &[json!("s")]);
    let read = load(&mut f, &pages);
    f.answer(read, 200, tracks());
    let revision = pages.ui.current_panel();
    pages.action("seriesOn", &[json!("e1")]);
    pages.action("seriesOn", &[json!("e4")]);
    pages.ui.choose(revision, 1);
    assert_eq!(pages.ui.current_panel(), 0);
    assert_eq!(pages.record("series", "s").unwrap().borrow().film.choices, json!({}));
}

#[test]
fn download_receipt_only_focuses_the_exact_row_and_refresh_never_picks_it() {
    let (mut f, pages) = opened();
    let refresh = super::search::start_refresh(&mut f, &pages);
    reply(&mut f, refresh, watch("m"));
    let listing = load(&mut f, &pages);
    let mut missing = tracks();
    missing["subtitles"].as_array_mut().unwrap().pop();
    f.answer(listing, 200, missing);
    let absent = last_page(&pages, "panel");
    assert_eq!(absent["at"], 1);
    assert_eq!(absent["lines"][1]["label"], "Refresh");
    assert!(text(&absent["text"]).contains("isn’t listed"));
    pages.ui.choose(pages.ui.current_panel(), 1);
    let retry = fetch(&mut f, "42");
    let mut data = tracks();
    data["subtitles"][1]["language"] = "en".into();
    data["subtitles"][1]["hearing_impaired"] = false.into();
    f.answer(retry, 200, data);
    let present = last_page(&pages, "panel");
    assert_eq!(present["at"], 1);
    assert_eq!(present["lines"][1]["tick"], 1);
    assert_eq!(pages.film("m").unwrap().choices, json!({}));
    pages.ui.panel_back(pages.ui.current_panel());
    assert_eq!(pages.film("m").unwrap().choices, json!({}));
    assert!(f.io.take().is_none());
}

#[test]
fn direct_play_loss_only_applies_to_the_exact_launched_pick_and_live_title() {
    let (mut f, pages) = opened();
    pick(&pages, "Japanese", 0);
    f.tasks.drain();
    let audio = f.operation("seriesAudio").0;
    reply(&mut f, audio, Value::Null);
    pick(&pages, "30 min", 0);
    choose(&mut f, &pages);
    pages.ui.close();
    let who = pages.ui.session().unwrap();
    review::automatic(&pages, &mut f);
    review::no_play(&pages);
    let read = f.operation("watch").0;
    reply(&mut f, read, watch("m"));
    let (item, _, choices, _) = ready(&pages);
    let requested = &choices["storedSubtitle"];
    for (field, value) in [("id", json!("7")), ("fileId", json!("10")), ("language", json!("pt-PT")),
        ("hearingImpaired", json!(false))] {
        let mut wrong = requested.clone();
        wrong[field] = value;
        assert!(!pages.stored_track_unavailable(&who, &item, &wrong));
    }
    for field in ["Id", "LibraryId", "Type"] {
        let mut wrong = item.clone();
        wrong[field] = "different".into();
        assert!(!pages.stored_track_unavailable(&who, &wrong, requested));
    }
    assert_eq!(pages.film("m").unwrap().choices, choices);
    pages.action("options", &[json!("m")]);
    let old = pages.ui.current_panel();
    assert!(pages.stored_track_unavailable(&who, &item, requested));
    assert_ne!(pages.ui.current_panel(), old);
    assert!(!pages.stored_track_unavailable(&who, &item, requested));
    pages.ui.choose(old, 1);
    lost_panel(&pages);
    assert_eq!(pages.film("m").unwrap().choices, json!({"subtitleOff":true,"audioIndex":6,"sleep":30}));
    pages.ui.close();
    pages.action("options", &[json!("m")]);
    pick(&pages, "15 min", 0);
    lost_panel(&pages);
    pages.ui.close();
    pages.action("options", &[json!("m")]);
    choose(&mut f, &pages);
    assert_eq!(last_page(&pages, "panel")["text"], "");
    assert!(!pages.stored_track_unavailable(&who, &item, requested), "old play after identical re-pick");
    assert_eq!(pages.film("m").unwrap().choices["storedSubtitle"], expected());
    assert!(f.io.take().is_none());
}

#[test]
fn direct_play_loss_does_not_follow_a_revisit_or_viewer_change() {
    for change in ["reopen", "viewer", "another_file", "another_pick"] {
        let (mut f, pages) = opened();
        choose(&mut f, &pages);
        pages.ui.close();
        let who = pages.ui.session().unwrap();
        review::automatic(&pages, &mut f);
        let (item, _, choices, _) = ready(&pages);
        let title = pages.record("film", "m").unwrap();
        match change {
            "reopen" => {
                let read = film_visit(&mut f, &pages, Some("library"));
                reply(&mut f, read, watch("m"));
            }
            "another_file" => pages.ui.accept_quality(&who, &json!("720p")),
            "viewer" => {
                let mut next = viewer();
                next["profileId"] = "two".into();
                f.replace(next);
            }
            _ => {
                pages.action("options", &[json!("m")]);
                let read = load(&mut f, &pages);
                f.answer(read, 200, tracks());
                pages.ui.choose(pages.ui.current_panel(), 0);
            }
        }
        let before = title.borrow().film.choices.clone();
        assert!(!pages.stored_track_unavailable(&who, &item, &choices["storedSubtitle"]), "{change}");
        assert_eq!(title.borrow().film.choices, before);
    }
}

#[test]
fn direct_play_episode_loss_clears_on_caption_choice_and_does_not_reach_other_episodes() {
    let (mut f, pages) = setup(false);
    review::series(&mut f, &pages, false, true);
    let read = review::focus_four(&mut f, &pages);
    reply(&mut f, read, watch("e4"));
    pages.action("seriesOptions", &[json!("s")]);
    choose(&mut f, &pages);
    pages.ui.close();
    pages.action("playEpisode", &[json!("e4"), json!(true)]);
    f.tasks.drain();
    let (item, _, choices, _) = ready(&pages);
    let who = pages.ui.session().unwrap();
    assert!(pages.stored_track_unavailable(&who, &item, &choices["storedSubtitle"]));
    pages.action("seriesOptions", &[json!("s")]);
    lost_panel(&pages);
    pages.ui.close();
    pages.action("seriesOptions", &[json!("s")]);
    pick(&pages, "Off", 0);
    assert_eq!(last_page(&pages, "panel")["text"], "");
    pages.ui.close();
    pages.action("seriesOn", &[json!("e1")]);
    assert!(!pages.stored_track_unavailable(&who, &item, &choices["storedSubtitle"]));
}

// Match the Details side of Play::stopped, including the driver's return to
// the same level. The player has already checked which run reported loss.
fn settlement_redraw(f: &mut Fixture, pages: &Details) -> u64 {
    review::no_play(pages);
    pages.invalidate_watch(Some("m"));
    pages.ui.again();
    let Some(Effect::Show(kind, id)) = pages.ui.take() else { panic!("expected redraw") };
    assert!(kind == "film" && id == "m");
    review::visit(pages, &kind, &id, pages.ui.depth(), true);
    pending_film_watch(f, Some("library"))
}

#[test]
fn stored_review_settling_first_play_preserves_the_second_launch_across_redraw() {
    for pending in [true, false] {
        let (mut f, pages) = opened();
        choose(&mut f, &pages);
        pages.ui.close();
        let who = pages.ui.session().unwrap();
        review::automatic(&pages, &mut f);
        let (first, _, _, _) = ready(&pages);
        pages.left(&first, 30.0, false);
        let read = settlement_redraw(&mut f, &pages);
        reply(&mut f, read, watch("m"));
        review::automatic(&pages, &mut f);
        let (item, _, choices, _) = ready(&pages);
        assert_eq!(choices["storedSubtitle"], expected());
        let launched = pages.ui.visit();
        let read = settlement_redraw(&mut f, &pages);
        assert_ne!(pages.ui.visit(), launched);
        if !pending { reply(&mut f, read, watch("m")); }
        assert!(pages.stored_track_unavailable(&who, &item, &choices["storedSubtitle"]));
        if pending { reply(&mut f, read, watch("m")); }
        assert!(!pages.stored_track_unavailable(&who, &item, &choices["storedSubtitle"]));
        assert_eq!(pages.film("m").unwrap().choices, json!({"subtitleOff":true}));
        pages.action("options", &[json!("m")]);
        lost_panel(&pages);
        assert!(f.io.take().is_none());
    }
}

#[test]
fn stored_review_back_or_identical_repick_retires_the_launch_even_after_redraw() {
    for repick in [false, true] {
        let (mut f, pages) = opened();
        choose(&mut f, &pages);
        pages.ui.close();
        let who = pages.ui.session().unwrap();
        review::automatic(&pages, &mut f);
        let (item, _, choices, _) = ready(&pages);
        if repick {
            pages.action("options", &[json!("m")]);
            choose(&mut f, &pages);
            pages.ui.close();
        } else {
            review::visit(&pages, "person", "cast", 2, false);
            review::visit(&pages, "film", "m", 1, true);
            let read = pending_film_watch(&mut f, Some("library"));
            reply(&mut f, read, watch("m"));
        }
        let read = settlement_redraw(&mut f, &pages);
        reply(&mut f, read, watch("m"));
        assert!(!pages.stored_track_unavailable(&who, &item, &choices["storedSubtitle"]));
        assert_eq!(pages.film("m").unwrap().choices["storedSubtitle"], expected());
        assert!(f.io.take().is_none());
    }
}

#[test]
fn stored_review_legacy_watch_retires_only_stored_choices_before_play() {
    for timing in ["preview", "waiting", "direct", "ordinary"] {
        let (mut f, pages) = opened();
        if timing != "ordinary" { choose(&mut f, &pages); }
        pages.ui.close();
        let read = if timing == "direct" {
            pages.invalidate_watch(Some("m"));
            review::automatic(&pages, &mut f);
            f.operation("watch").0
        } else {
            let read = film_visit(&mut f, &pages, Some("library"));
            if timing == "waiting" { review::automatic(&pages, &mut f); }
            read
        };
        review::no_play(&pages);
        let mut legacy = watch("m");
        legacy.as_object_mut().unwrap().remove("content_id");
        reply(&mut f, read, legacy);
        let expected = if timing == "ordinary" { json!({}) } else { json!({"subtitleOff":true}) };
        assert_eq!(pages.film("m").unwrap().choices, expected, "{timing}");
        if matches!(timing, "preview" | "ordinary") {
            let mut noticed = false;
            while let Some(effect) = pages.ui.take() {
                match effect {
                    Effect::Notice(words) => noticed |= words == LOSS,
                    Effect::Play(..) | Effect::PlayReady(..) => panic!("preview started playback"),
                    _ => {}
                }
            }
            assert_eq!(noticed, timing == "preview");
            review::automatic(&pages, &mut f);
        }
        let (_, _, choices, actual) = ready(&pages);
        assert!(actual.get("content_id").is_none());
        assert_eq!(choices, expected, "{timing}");
        review::no_play(&pages);
        if timing != "ordinary" {
            pages.action("options", &[json!("m")]);
            lost_panel(&pages);
        }
        f.tasks.drain();
        assert!(f.io.take().is_none(), "{timing}");
    }
}

#[test]
fn confirmed_download_to_play_keeps_exact_id_until_a_matching_loss() {
    let (mut f, pages) = opened();
    let refresh = super::search::start_refresh(&mut f, &pages);
    reply(&mut f, refresh, watch("m"));
    let listing = load(&mut f, &pages);
    let mut data = tracks();
    // Two identically named English releases. The second matches the receipt.
    data["subtitles"][1]["language"] = "en".into();
    data["subtitles"][1]["hearing_impaired"] = false.into();
    f.answer(listing, 200, data);
    let panel = last_page(&pages, "panel");
    // The copy number is the only visible difference. The receipt still
    // focuses the exact download before the viewer selects anything.
    let mut second = panel["lines"][0].clone();
    assert_eq!(second["under"], "Copy 1 · English · example · SRT");
    second["under"] = "Copy 2 · English · example · SRT".into();
    assert_eq!(panel["lines"][1], second);
    assert_eq!(panel["at"], 1);
    assert_eq!(pages.film("m").unwrap().choices, json!({}));
    pages.ui.choose(pages.ui.current_panel(), 1);
    pages.ui.close();
    review::automatic(&pages, &mut f);
    let (item, _, choices, _) = ready(&pages);
    let pick = json!({"fileId":"42","id":TRACK,"language":"en","hearingImpaired":false});
    assert_eq!(choices, json!({"subtitleOff":false,"storedSubtitle":pick}));
    let who = pages.ui.session().unwrap();
    assert!(pages.stored_track_unavailable(&who, &item, &pick));
    pages.action("options", &[json!("m")]);
    lost_panel(&pages);
    assert_eq!(pages.film("m").unwrap().choices, json!({"subtitleOff":true}));
    f.tasks.drain();
    assert!(f.io.take().is_none(), "local selection and loss must not save preferences");
}
