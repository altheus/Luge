// Exercise the real options, provider and Watch adapters with v2 fixture bodies.
use super::*;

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

fn request(f: &mut Fixture, path: &str) -> (u64, Value) {
    f.tasks.drain();
    let (id, Work::Fetch { method, url, body, .. }) = f.fetch() else { unreachable!() };
    assert_eq!(url, format!("{HOME}/api/v2/subtitles/{path}"));
    assert!(f.io.take().is_none(), "unexpected second request");
    if path == "providers/status" {
        assert_eq!(method, "GET");
        (id, Value::Null)
    } else {
        assert_eq!(method, "POST");
        (id, serde_json::from_str(&body).unwrap())
    }
}

fn available() -> Value {
    json!({"revision":"8ad5ac74cf3123333bb0022708999f9d87e5b3cb54f09c6fb74c0803e985e5c8",
        "state":"available","allowed":true,"schema_version":1,"enabled":true,"providers":["example"]})
}

fn partial() -> Value {
    json!({"results":[{"id":"opaque-result","provider":"example","language":"en",
        "release_name":"","format":"srt","score":0,"downloads":0,"hearing_impaired":false}],
        "warnings":["One or more subtitle providers could not complete the search."]})
}

fn saved() -> Value {
    json!({"subtitle":{"id":"9007199254740993","media_file_id":"42","provider":"example",
        "language":"en","format":"srt","release_name":"","score":0,"hearing_impaired":false,
        "created_at":"2026-01-02T03:04:05.678Z","timing":{"offset_ms":0,"scale":1}}})
}

fn languages(f: &mut Fixture, pages: &Details) {
    pick(pages, "Find subtitles", 0);
    let status = request(f, "providers/status").0;
    f.answer(status, 200, available());
}

fn query(f: &mut Fixture, pages: &Details) -> u64 {
    languages(f, pages);
    pick(pages, "English", 0);
    let (id, body) = request(f, "search");
    assert_eq!(body, json!({"media_file_id":"42","languages":["en"]}));
    id
}

fn confirm(f: &mut Fixture, pages: &Details) -> u64 {
    let id = query(f, pages);
    f.answer(id, 200, partial());
    let panel = last_page(pages, "panel");
    assert!(text(&panel["text"]).contains("Partial"));
    assert!(!panel.to_string().contains("opaque-result"));
    pages.ui.choose(pages.ui.current_panel(), 0);
    let confirmation = last_page(pages, "panel");
    assert_eq!(confirmation["at"], 0);
    assert_eq!(confirmation["lines"][0]["label"], "Cancel");
    assert!(text(&confirmation["text"]).contains("everyone"));
    assert!(f.io.take().is_none());
    pages.ui.current_panel()
}

fn download(f: &mut Fixture, pages: &Details) -> u64 {
    let revision = confirm(f, pages);
    pages.ui.choose(revision, 1);
    pages.ui.choose(revision, 1);
    pages.ui.panel_back(revision);
    let (id, body) = request(f, "download");
    assert_eq!(body["media_file_id"], "42");
    assert_eq!(body["subtitle_id"], "opaque-result");
    assert_eq!(body["provider"], "example");
    assert_eq!(body["language"], "en");
    id
}

#[test]
fn confirmed_download_refreshes_same_library_without_pinning_or_turning_captions_on() {
    let (mut f, pages) = opened();
    // An ordinary film option emits again(). Advance the visit as the real
    // renderer does while keeping the open options menu and the same record.
    pick(&pages, "30 min", 0);
    review::visit(&pages, "film", "m", pages.ui.depth(), true);
    f.tasks.drain();
    while let Some((id, work)) = f.io.take() {
        let Work::Silo { command, .. } = work else { panic!("unexpected fetch") };
        assert_ne!(command["op"], "watch");
        reply(&mut f, id, Value::Null);
    }
    pick(&pages, "Off", 0);
    f.tasks.drain();
    let write = f.fetch().0;
    f.answer(write, 200, json!({}));
    let before = pages.film("m").unwrap().choices;
    assert_eq!(before["subtitleOff"], true);
    let id = download(&mut f, &pages);
    f.answer(id, 200, saved());
    let (refresh, command) = f.operation("watch");
    assert_eq!(command["library"], "library");
    assert_eq!(command["id"], "m");
    let mut fresh = watch("m");
    fresh["user_data"] = json!({"position_seconds":66});
    reply(&mut f, refresh, fresh);
    let done = last_page(&pages, "panel");
    assert_eq!(done["eyebrow"], "Subtitles saved");
    assert!(text(&done["text"]).contains("open Subtitles"));
    assert!(!done.to_string().contains("9007199254740993"));
    pages.ui.panel_back(pages.ui.current_panel());
    let options = last_page(&pages, "panel");
    assert!(list(&options["lines"]).iter().any(|r| r["label"] == "Off" && r["tick"] == 2));
    pages.ui.close();
    review::automatic(&pages, &mut f);
    let (_, _, choices, watch) = ready(&pages);
    assert_eq!(choices, before);
    assert!(choices.get("fileId").is_none());
    assert_eq!(watch["user_data"]["position_seconds"], 66);
    assert!(f.io.take().is_none());
}

#[test]
fn hidden_for_restricted_viewers_wrong_titles_and_unusable_files() {
    for case in ["child", "unknown", "different", "missing", "later"] {
        let (mut f, pages) = setup(case == "child");
        if case == "unknown" {
            let mut session = viewer();
            session.as_object_mut().unwrap().remove("profileIsChild");
            f.replace(session);
        }
        let read = film_visit(&mut f, &pages, None);
        let mut data = watch(if case == "different" { "other" } else { "m" });
        data["versions"].as_array_mut().unwrap().truncate(1);
        if case == "missing" { data["versions"][0]["file_id"] = "0".into(); }
        if case == "later" { data["versions"][0]["presentation_part_index"] = 2.into(); }
        reply(&mut f, read, data);
        pages.action("options", &[json!("m")]);
        if case == "different" {
            assert!(pages.film("m").unwrap().watch.is_none());
            assert_eq!(pages.ui.current_panel(), 0);
            review::no_play(&pages);
        } else {
            assert!(!last_page(&pages, "panel").to_string().contains("Find subtitles"), "{case}");
        }
        f.tasks.drain();
        assert!(f.io.take().is_none());
    }
}

#[test]
fn unavailable_or_failed_provider_check_never_searches() {
    for status in [200, 503] {
        let (mut f, pages) = opened();
        pick(&pages, "Find subtitles", 0);
        let id = request(&mut f, "providers/status").0;
        f.answer(id, status, json!({"revision":"8ad5ac74cf3123333bb0022708999f9d87e5b3cb54f09c6fb74c0803e985e5c8",
            "state":"not_configured","allowed":false,"schema_version":1,"enabled":false,"providers":[]}));
        let error = last_page(&pages, "panel");
        assert_eq!(list(&error["lines"]).len(), 1);
        assert_eq!(error["lines"][0]["label"], "Back");
        assert!(f.io.take().is_none());
    }
}

#[test]
fn explicit_version_and_regional_language_survive_cancel_and_result_choice() {
    let (mut f, pages) = opened();
    pick(&pages, "720p", 0);
    languages(&mut f, &pages);
    pick(&pages, "Brazilian Portuguese", 0);
    let (id, body) = request(&mut f, "search");
    assert_eq!(body, json!({"media_file_id":"10","languages":["pt-BR"]}));
    let mut rows = partial();
    let mut first = rows["results"][0].clone();
    first["language"] = "pt-BR".into();
    let mut other = first.clone();
    other["id"] = "second".into();
    other["release_name"] = "Alternative".into();
    other["hearing_impaired"] = true.into();
    rows["results"] = json!([first, other]);
    f.answer(id, 200, rows);
    pages.ui.choose(pages.ui.current_panel(), 1);
    pages.ui.panel_back(pages.ui.current_panel());
    let restored = last_page(&pages, "panel");
    assert_eq!(restored["at"], 1);
    assert!(f.io.take().is_none());
    pages.ui.choose(pages.ui.current_panel(), 1);
    pick(&pages, "Download", 0);
    let (_, post) = request(&mut f, "download");
    assert_eq!(post["subtitle_id"], "second");
    assert_eq!(post["media_file_id"], "10");
    assert_eq!(post["hearing_impaired"], true);
    assert_eq!(post["language"], "pt-BR");
}

#[test]
fn back_new_query_and_profile_change_retire_old_results() {
    let (mut f, pages) = opened();
    let old = query(&mut f, &pages);
    pages.ui.panel_back(pages.ui.current_panel());
    pick(&pages, "French", 0);
    let (new, body) = request(&mut f, "search");
    assert_eq!(body["languages"], json!(["fr"]));
    let ticket = pages.ui.current_panel();
    f.answer(old, 200, partial());
    assert_eq!(pages.ui.current_panel(), ticket);
    let mut next = viewer();
    next["profileId"] = "two".into();
    f.replace(next);
    f.answer(new, 200, partial());
    assert_eq!(pages.ui.current_panel(), 0);
    pages.ui.choose(ticket, 0);
    assert!(f.io.take().is_none());
}

#[test]
fn changing_episode_dismisses_search_and_rejects_late_answers() {
    let (mut f, pages) = setup(false);
    review::series(&mut f, &pages, false, true);
    let read = review::focus_four(&mut f, &pages);
    reply(&mut f, read, watch("e4"));
    pages.action("seriesOptions", &[json!("s")]);
    let id = query(&mut f, &pages);
    pages.action("seriesOn", &[json!("e1")]);
    pages.action("seriesOn", &[json!("e4")]);
    f.answer(id, 200, partial());
    assert_eq!(pages.ui.current_panel(), 0);
}

#[test]
fn changed_original_before_confirmation_blocks_the_write() {
    let (mut f, pages) = opened();
    let ticket = confirm(&mut f, &pages);
    let title = pages.record("film", "m").unwrap();
    title.borrow_mut().film.watch.as_mut().unwrap()["versions"][0]["file_id"] = "43".into();
    pages.ui.choose(ticket, 1);
    f.tasks.drain();
    assert_eq!(pages.ui.current_panel(), 0);
    assert!(f.io.take().is_none());
}

#[test]
fn back_during_download_blocks_a_second_request_and_late_redraw() {
    let (mut f, pages) = opened();
    let id = download(&mut f, &pages);
    pages.ui.panel_back(pages.ui.current_panel());
    pages.action("options", &[json!("m")]);
    pick(&pages, "Find subtitles", 0);
    let pending = last_page(&pages, "panel");
    assert_eq!(pending["eyebrow"], "Downloading");
    let ticket = pages.ui.current_panel();
    f.answer(id, 200, saved());
    assert_eq!(pages.ui.current_panel(), ticket);
    assert!(f.io.take().is_none());
}

#[test]
fn wrong_file_or_uncertain_download_never_refreshes_or_retries() {
    for status in [200, 503] {
        let (mut f, pages) = opened();
        let id = download(&mut f, &pages);
        let mut wrong = saved();
        wrong["subtitle"]["media_file_id"] = "10".into();
        f.answer(id, status, wrong);
        let panel = last_page(&pages, "panel");
        assert_eq!(panel["eyebrow"], "Download unconfirmed");
        assert_eq!(panel["lines"][0]["label"], "Back");
        assert!(f.io.take().is_none());
    }
}

#[test]
fn refresh_failure_does_not_invite_a_second_download() {
    let (mut f, pages) = opened();
    let id = download(&mut f, &pages);
    f.answer(id, 200, saved());
    let refresh = f.operation("watch").0;
    f.reply(refresh, json!({"error":{"network":true}}));
    let panel = last_page(&pages, "panel");
    assert_eq!(panel["eyebrow"], "Subtitles saved");
    assert!(text(&panel["text"]).contains("Couldn’t refresh"));
    pages.ui.panel_back(pages.ui.current_panel());
    assert_eq!(pages.ui.current_panel(), 0);
    assert!(f.io.take().is_none());
}

#[test]
fn refreshed_watch_cannot_silently_reuse_a_manual_track_number() {
    for removed in [false, true] {
        let (mut f, pages) = opened();
        pick(&pages, "Brazilian Portuguese", 0);
        f.tasks.drain();
        let write = f.fetch().0;
        f.answer(write, 200, json!({}));
        let id = download(&mut f, &pages);
        f.answer(id, 200, saved());
        let refresh = f.operation("watch").0;
        let mut fresh = watch("m");
        let tracks = fresh["versions"][0]["subtitle_tracks"].as_array_mut().unwrap();
        if removed { tracks.remove(2); } else { tracks.swap(2, 3); }
        reply(&mut f, refresh, fresh);
        let choices = pages.film("m").unwrap().choices;
        if removed {
            assert_eq!(choices["subtitleOff"], true);
            assert!(choices.get("subtitleIndex").is_none());
            assert!(text(&last_page(&pages, "panel")["text"]).contains("off"));
        } else {
            assert_eq!(choices["subtitleIndex"], 1);
            assert_eq!(choices["subtitleOff"], false);
        }
        assert!(choices.get("fileId").is_none() && f.io.take().is_none());
    }
}

#[test]
fn no_matches_and_failures_return_to_languages_without_retrying() {
    for status in [200, 503] {
        let (mut f, pages) = opened();
        let id = query(&mut f, &pages);
        f.answer(id, status, json!({"results":[],"warnings":[]}));
        let message = last_page(&pages, "panel");
        assert!(text(&message["text"]).contains(if status == 200 { "No matching" } else { "Couldn’t search" }));
        pages.ui.panel_back(pages.ui.current_panel());
        assert!(list(&last_page(&pages, "panel")["lines"]).iter().any(|row| row["label"] == "English"));
        assert!(f.io.take().is_none());
    }
}

#[test]
fn refresh_for_a_disappearing_file_does_not_pin_it_or_claim_another_copy_has_the_track() {
    let (mut f, pages) = opened();
    let id = download(&mut f, &pages);
    f.answer(id, 200, saved());
    let refresh = f.operation("watch").0;
    let mut next = watch("m");
    next["versions"].as_array_mut().unwrap().remove(0);
    reply(&mut f, refresh, next);
    assert_eq!(pages.ui.current_panel(), 0);
    let film = pages.film("m").unwrap();
    assert_eq!(film.watch.unwrap()["versions"][0]["file_id"], 10);
    assert_eq!(film.choices, json!({}));
    assert!(f.io.take().is_none());
}

#[test]
fn back_during_watch_refresh_cannot_reopen_options_or_replace_the_visible_page() {
    let (mut f, pages) = opened();
    let id = download(&mut f, &pages);
    f.answer(id, 200, saved());
    let refresh = f.operation("watch").0;
    pages.ui.panel_back(pages.ui.current_panel());
    let _ = last_page(&pages, "panel");
    reply(&mut f, refresh, watch("m"));
    assert_eq!(pages.ui.current_panel(), 0);
    assert!(pages.ui.take().is_none() && f.io.take().is_none());
}

pub(super) fn start_refresh(f: &mut Fixture, pages: &Details) -> u64 {
    let save = download(f, pages);
    f.answer(save, 200, saved());
    f.operation("watch").0
}

fn portuguese(f: &mut Fixture, pages: &Details) {
    pick(pages, "Brazilian Portuguese", 0);
    f.tasks.drain();
    let write = f.fetch().0;
    f.answer(write, 200, json!({}));
}

#[test]
fn playback_scope_pick_cannot_replace_the_movie_after_watch_validation() {
    let (mut f, pages) = setup(false);
    let ui = pages.ui.clone();
    let item = json!({"Id":"m","Type":"Movie","Name":"Card","LibraryId":"4"});
    let read = f.launch(move |client| async move {
        playback::watch_start(&ui, &client.session().unwrap(), &item).await
    });
    let first = f.operation("watch").0;
    let detail = f.operation("catalogItem").0;
    reply(&mut f, first, watch("m"));
    reply(&mut f, detail, json!({"content_id":"different","type":"movie","title":"Other"}));
    let (item, _, active) = read.take().unwrap().unwrap();
    assert_eq!(item["Id"], "m");
    assert_eq!(item["Name"], "Card");
    assert_eq!(active["content_id"], "m");
}

#[test]
fn playback_scope_an_explicit_index_cannot_claim_another_audio_rows_ordinal() {
    let (mut f, pages) = setup(false);
    let read = film_visit(&mut f, &pages, None);
    let mut movie = watch("m");
    movie["versions"][0]["audio_tracks"] = json!([
        {"index":1,"language":"en","codec":"ac3"}, {"language":"jpn","codec":"aac"}
    ]);
    reply(&mut f, read, movie);
    pages.action("options", &[json!("m")]);
    let panel = last_page(&pages, "panel");
    let audio: Vec<_> = list(&panel["lines"]).iter().skip_while(|row| row["label"] != "AUDIO")
        .skip(1).take_while(|row| row["heading"] != true).map(|row| text(&row["label"])).collect();
    assert_eq!(audio, ["Auto"]);
    assert!(f.io.take().is_none());
}

#[test]
fn subtitle_boundary_keep_identical_rows_only_on_the_original_read() {
    let (mut f, pages) = setup(false);
    let read = film_visit(&mut f, &pages, None);
    let mut same = watch("m");
    let audio = json!({"language":"en","codec":"ac3"});
    let sub = json!({"language":"en","codec":"srt","external":true});
    same["versions"][0]["audio_tracks"] = json!([audio,audio]);
    same["versions"][0]["subtitle_tracks"] = json!([sub,sub]);
    reply(&mut f, read, same);
    let record = pages.record("film","m").unwrap();
    let mut title = record.borrow_mut();
    let mut original = title.film.watch.clone().unwrap();
    title.film.choices = json!({"audioIndex":1,"subtitleIndex":1});
    title.track_file = binding::Binding::from_menu(&original, Some("42"), &title.film.choices);
    assert_eq!(title.choices_for(Some(&original), 2160), title.film.choices);
    original["readAt"] = (original["readAt"].as_f64().unwrap() + 1.0).into();
    let later = title.choices_for(Some(&original), 2160);
    assert!(later["audioIndex"].is_null() && later["subtitleIndex"].is_null());
    assert_eq!(later["subtitleOff"], true);
}

#[test]
fn review_rejected_content_never_reaches_play_through_the_shared_watch() {
    let (mut f, pages) = opened();
    let read = start_refresh(&mut f, &pages);
    let mut other = watch("different");
    other["versions"][0]["file_id"] = "99".into();
    reply(&mut f, read, other);
    pages.ui.panel_back(pages.ui.current_panel());
    review::automatic(&pages, &mut f);
    let (_, _, _, active) = ready(&pages);
    assert_eq!(active["content_id"], "m");
    assert_eq!(active["versions"][0]["file_id"], "42");
}

#[test]
fn review_back_keeps_old_watch_and_reopening_rebinds_manual_dialogue() {
    let (mut f, pages) = opened();
    portuguese(&mut f, &pages);
    let read = start_refresh(&mut f, &pages);
    pages.ui.panel_back(pages.ui.current_panel());
    let mut swapped = watch("m");
    swapped["versions"][0]["subtitle_tracks"].as_array_mut().unwrap().swap(2, 3);
    reply(&mut f, read, swapped.clone());
    review::automatic(&pages, &mut f);
    let (_, _, choices, active) = ready(&pages);
    assert_eq!(active["versions"][0]["subtitle_tracks"][2]["language"], "por_BR");
    assert_eq!(choices["subtitleIndex"], 0);
    let fresh = film_visit(&mut f, &pages, Some("library"));
    review::automatic(&pages, &mut f);
    reply(&mut f, fresh, swapped);
    let (_, _, choices, active) = ready(&pages);
    assert_eq!(active["versions"][0]["subtitle_tracks"][3]["language"], "por_BR");
    assert_eq!(choices["subtitleIndex"], 1);
    assert!(f.io.take().is_none());
}

#[test]
fn review_a_new_read_after_interrupted_download_cannot_reuse_a_subtitle_index() {
    let (mut f, pages) = opened();
    portuguese(&mut f, &pages);
    let save = download(&mut f, &pages);
    f.io.deliver(save, Reply::Http(None));
    f.tasks.drain();
    assert_eq!(last_page(&pages, "panel")["eyebrow"], "Download unconfirmed");
    assert!(f.io.take().is_none());
    pages.ui.close();
    pages.invalidate_watch(Some("m"));
    review::automatic(&pages, &mut f);
    let pending = f.operation("watch").0;
    let mut changed = watch("m");
    changed["versions"][0]["subtitle_tracks"].as_array_mut().unwrap().remove(2);
    reply(&mut f, pending, changed);
    let (_, _, choices, _) = ready(&pages);
    assert_eq!(choices["subtitleOff"], true);
    assert!(choices.get("subtitleIndex").is_none());
    assert!(f.io.take().is_none());
}

#[test]
fn review_reused_audio_index_does_not_change_dialogue_without_notice() {
    let (mut f, pages) = opened();
    pick(&pages, "Japanese", 0);
    f.tasks.drain();
    let write = f.operation("seriesAudio").0;
    reply(&mut f, write, Value::Null);
    let read = start_refresh(&mut f, &pages);
    let mut fresh = watch("m");
    fresh["versions"][0]["audio_tracks"][1]["language"] = "fr".into();
    reply(&mut f, read, fresh.clone());
    let mut notified = false;
    while let Some(effect) = pages.ui.take() {
        let words = match effect {
            Effect::Notice(words) => words,
            Effect::Page(kind, _, doc) if kind == "panel" => text(&doc["text"]).to_owned(),
            _ => continue,
        };
        notified |= words.to_lowercase().contains("audio");
    }
    assert!(notified);
    pages.ui.close();
    review::automatic(&pages, &mut f);
    review::no_play(&pages);
    let read = f.operation("watch").0;
    reply(&mut f, read, fresh);
    let (_, _, choices, _) = ready(&pages);
    assert!(choices.get("audioIndex").is_none());
    assert!(f.io.take().is_none());
}

#[test]
fn review_delayed_child_report_retires_results_and_confirmation_without_input() {
    for writable in [false, true] {
        let mut f = if writable { Fixture::writable(viewer()) } else { Fixture::new(viewer()) };
        f.saved.store.borrow_mut().set("silo-webos-device-id".into(), "fixture".into());
        let pages = Details::new(Ui::fixture(&f));
        let read = film_visit(&mut f, &pages, None);
        reply(&mut f, read, watch("m"));
        pages.action("options", &[json!("m")]);
        let id = query(&mut f, &pages);
        f.answer(id, 200, partial());
        if !writable { pages.ui.choose(pages.ui.current_panel(), 0); }
        assert!(pages.ui.panel_is("Playback Options"));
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
        let mut dismissed = false;
        let mut failed = false;
        while let Some(effect) = pages.ui.take() {
            match effect {
                Effect::Page(kind, _, doc) if kind == "panel" => dismissed = doc.is_null(),
                Effect::Notice(words) if words.contains("save the account") => failed = true,
                _ => {}
            }
        }
        assert!(dismissed);
        assert_eq!(failed, !writable);
    }
}

#[test]
fn subtitle_identity_download_refresh_cannot_redirect_a_movie_preference() {
    for (label, occurrence) in [("Off", 0), ("Auto", 2)] {
        let (mut f, pages) = opened();
        let refresh = start_refresh(&mut f, &pages);
        let mut fresh = watch("m");
        fresh["series_id"] = "unrelated".into();
        reply(&mut f, refresh, fresh);
        pages.ui.panel_back(pages.ui.current_panel());
        pick(&pages, label, occurrence);
        f.tasks.drain();
        assert!(f.io.take().is_none(), "{label} wrote an unrelated preference");
    }
}

#[test]
fn late_audio_save_preserves_subtitle_search_and_confirmation() {
    for confirming in [false, true] {
        let (mut f, pages) = opened();
        pick(&pages, "Japanese", 0);
        f.tasks.drain();
        let save = f.operation("seriesAudio").0;
        if confirming { confirm(&mut f, &pages); } else { languages(&mut f, &pages); }
        let revision = pages.ui.current_panel();
        reply(&mut f, save, Value::Null);
        assert_eq!(pages.ui.current_panel(), revision);
        if confirming {
            pages.ui.choose(revision, 0);
            assert!(text(&last_page(&pages, "panel")["text"]).contains("Partial"));
        } else {
            pick(&pages, "English", 0);
            request(&mut f, "search");
        }
        assert!(f.io.take().is_none());
    }
}
