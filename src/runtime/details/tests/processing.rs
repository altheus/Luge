// Synthetic v2 replies. No provider, quota or server account is used.
use super::*;

const JOB: &str = "9007199254740993";
const RESULT: &str = "9007199254740995";

fn watch() -> Value {
    let mut watch = fixture_watch_for("m");
    watch.as_object_mut().unwrap().remove("series_id");
    watch["versions"][0]["file_id"] = "42".into();
    watch
}

fn opened(child: bool) -> (Fixture, Details) {
    let (mut f, pages) = setup(child);
    let read = film_visit(&mut f, &pages, Some("library"));
    reply(&mut f, read, watch());
    pages.action("options", &[json!("m")]);
    (f, pages)
}

fn request(f: &mut Fixture, method: &str, path: &str) -> (u64, Value) {
    f.tasks.drain();
    let (n, Work::Fetch { method: actual, url, body, .. }) = f.fetch() else { unreachable!() };
    assert_eq!(actual, method);
    assert_eq!(url, format!("{HOME}/api/v2/subtitles/{path}"));
    assert!(f.io.take().is_none());
    (n, if body.is_empty() { Value::Null } else { serde_json::from_str(&body).unwrap() })
}

fn get(f: &mut Fixture, path: &str, value: Value) {
    let n = request(f, "GET", path).0;
    f.answer(n, 200, value);
}

fn status() -> Value {
    json!({"revision":"known","state":"available","allowed":true,"enabled":true,"transcribe_enabled":true})
}

#[test]
fn failed_quota_read_keeps_translation_and_refresh_reenables_audio() {
    let (mut f,pages) = opened(false);
    pick(&pages,"Subtitle tools",0);
    pick(&pages,"Translate or transcribe",0);
    get(&mut f,"ai/status",status());
    let quota = request(&mut f,"GET","ai/quota").0;
    f.answer(quota,503,json!({}));
    get(&mut f,"ai/jobs?media_file_id=42",json!({"jobs":[]}));
    let panel = last_page(&pages,"panel");
    assert!(panel.to_string().contains("Translate subtitles"));
    assert!(!panel.to_string().contains("Transcribe audio"));
    let refresh = list(&panel["lines"]).iter().position(|row| row["label"] == "Refresh").unwrap();
    pages.ui.choose(pages.ui.current_panel(),refresh);
    get(&mut f,"ai/status",status());
    get(&mut f,"ai/quota",allowance(2));
    get(&mut f,"ai/jobs?media_file_id=42",json!({"jobs":[]}));
    let ready = last_page(&pages,"panel");
    assert!(ready.to_string().contains("Transcribe audio"));
    assert!(text(&ready["text"]).contains("remaining: 2"));
    assert!(f.io.take().is_none());
}

fn allowance(remaining: u64) -> Value {
    json!({"limited":true,"limit":5,"used":5-remaining,"remaining":remaining,"period":"daily"})
}

fn job() -> Value {
    json!({"id":JOB,"media_file_id":"42","kind":"translate","source_index":0,"target_language":"en",
        "status":"running","progress":0.45,"progress_message":"private provider response","result_subtitle_id":null})
}

fn open_jobs(f: &mut Fixture, pages: &Details, jobs: Value, remaining: u64) {
    pick(pages, "Subtitle tools", 0);
    pick(pages, "Translate or transcribe", 0);
    get(f, "ai/status", status());
    get(f, "ai/quota", allowance(remaining));
    get(f, "ai/jobs?media_file_id=42", json!({"jobs":jobs}));
}

fn confirm(f: &mut Fixture, pages: &Details, kind: &str) -> u64 {
    open_jobs(f, pages, json!([]), 3);
    pick(pages, kind, 0);
    let sources = last_page(pages, "panel");
    let audio = kind != "Translate subtitles";
    // Only the SRT external track qualifies. Exclude PGS, unknown and external ASS.
    assert_eq!(list(&sources["lines"]).len(), if audio { 2 } else { 1 });
    pages.ui.choose(pages.ui.current_panel(), if audio { 1 } else { 0 });
    if kind != "Transcribe audio" { pick(pages, "English", 0); }
    let question = last_page(pages, "panel");
    assert_eq!(question["lines"][0]["label"], "Cancel");
    assert_eq!(question["at"], 0);
    assert!(text(&question["text"]).contains("quota"));
    assert!(f.io.take().is_none());
    pages.ui.current_panel()
}

fn before_write(f: &mut Fixture, pages: &Details, kind: &str) -> u64 {
    let revision = confirm(f, pages, kind);
    pages.ui.choose(revision, 1);
    pages.ui.choose(revision, 1);
    get(f, "ai/status", status());
    if kind != "Translate subtitles" { get(f, "ai/quota", allowance(3)); }
    let (n, command) = f.operation("watch");
    assert_eq!(command["library"], "library");
    assert_eq!(command["id"], "m");
    n
}

#[test]
fn processing_translate_follows_progress_and_focuses_exact_saved_row_without_selecting() {
    let (mut f, pages) = opened(false);
    let n = before_write(&mut f, &pages, "Translate subtitles");
    reply(&mut f, n, watch());
    let (n, data) = request(&mut f, "POST", "ai/translate");
    assert_eq!(data, json!({"kind":"translate","media_file_id":"42","source_index":0,
        "source_language":"","target_language":"en","start_position":0}));
    f.answer(n, 202, json!({"job":job(),"live_delivery_attached":false}));
    let panel = last_page(&pages, "panel");
    assert!(text(&panel["text"]).contains("45%"));
    assert!(!panel.to_string().contains("private provider response"));
    pages.ui.choose(pages.ui.current_panel(), 0);
    let mut completed = job();
    completed["status"] = "completed".into();
    completed["result_subtitle_id"] = RESULT.into();
    get(&mut f, &format!("ai/jobs/{JOB}"), json!({"job":completed}));
    pick(&pages, "Stored subtitles", 0);
    let row = json!({"id":"7","media_file_id":"42","provider":"example","language":"en",
        "format":"srt","release_name":"","hearing_impaired":false});
    let mut saved = row.clone();
    saved["id"] = RESULT.into();
    get(&mut f, "42", json!({"subtitles":[row,saved]}));
    let panel = last_page(&pages, "panel");
    assert_eq!(panel["at"], 1);
    assert_eq!(pages.film("m").unwrap().choices, json!({}));
    pages.ui.choose(pages.ui.current_panel(), 1);
    assert_eq!(pages.film("m").unwrap().choices["storedSubtitle"]["id"], RESULT);
    assert!(f.io.take().is_none());
}

#[test]
fn processing_audio_uses_source_ordinal_and_never_blindly_retries() {
    for (kind, key, tag) in [("Transcribe audio","transcribe",""),
        ("Transcribe and translate","transcribe_translate","en")] {
        let (mut f, pages) = opened(false);
        let n = before_write(&mut f, &pages, kind);
        reply(&mut f, n, watch());
        let (n, data) = request(&mut f, "POST", "ai/translate");
        assert_eq!(data["source_index"], 1);
        assert_eq!(data["kind"], key);
        assert_eq!(data["target_language"], tag);
        f.io.deliver(n, Reply::Http(None));
        f.tasks.drain();
        assert!(text(&last_page(&pages, "panel")["text"]).contains("unconfirmed"));
        assert!(f.io.take().is_none());
    }
}

#[test]
fn processing_changed_source_or_back_before_start_prevents_spending_quota() {
    for change in ["back","tracks","file","title","viewer"] {
        let (mut f, pages) = opened(false);
        let n = before_write(&mut f, &pages, "Translate subtitles");
        let mut fresh = watch();
        match change {
            "tracks" => fresh["versions"][0]["subtitle_tracks"].as_array_mut().unwrap().swap(2, 3),
            "file" => fresh["versions"][0]["file_id"] = "43".into(),
            "title" => fresh["content_id"] = "other".into(),
            "viewer" => {
                let mut other = viewer();
                other["profileId"] = "other".into();
                f.replace(other);
            }
            _ => pages.ui.panel_back(pages.ui.current_panel()),
        }
        reply(&mut f, n, fresh);
        assert!(f.io.take().is_none(), "{change}");
        if change == "viewer" { assert!(pages.film("m").is_none()); }
        else { assert_eq!(pages.film("m").unwrap().choices, json!({})); }
    }
}

#[test]
fn processing_restricted_disabled_quota_and_wrong_file_are_safe() {
    let (mut f, pages) = opened(true);
    assert!(!last_page(&pages, "panel").to_string().contains("Subtitle tools"));
    f.tasks.drain();
    assert!(f.io.take().is_none());
    let (mut f, pages) = opened(false);
    pick(&pages, "Subtitle tools", 0);
    pick(&pages, "Translate or transcribe", 0);
    let mut disabled = status();
    disabled["allowed"] = false.into();
    get(&mut f, "ai/status", disabled);
    assert!(text(&last_page(&pages, "panel")["text"]).contains("aren’t available"));
    assert!(f.io.take().is_none());
    let (mut f, pages) = opened(false);
    open_jobs(&mut f, &pages, json!([]), 0);
    let panel = last_page(&pages, "panel");
    assert!(text(&panel["text"]).contains("quota"));
    assert!(!panel.to_string().contains("Transcribe audio"));
    assert!(panel.to_string().contains("Translate subtitles"));
    let (mut f, pages) = opened(false);
    let mut wrong = job();
    wrong["media_file_id"] = "41".into();
    open_jobs(&mut f, &pages, json!([wrong]), 3);
    assert!(text(&last_page(&pages, "panel")["text"]).contains("Couldn’t check"));
    assert!(f.io.take().is_none());
}

#[test]
fn processing_job_wraps_track_and_long_target_in_the_body() {
    let (mut f, pages) = opened(false);
    let mut running = job();
    running["source_index"] = 2.into();
    running["target_language"] = "es-419".into();
    open_jobs(&mut f, &pages, json!([running]), 3);
    let label = "Translate subtitles · Track 3 → Latin American Spanish";
    pick(&pages, label, 0);
    get(&mut f, &format!("ai/jobs/{JOB}"), json!({"job":running}));
    let panel = last_page(&pages, "panel");
    assert_eq!(panel["title"], "Playback Options");
    assert_eq!(panel["eyebrow"], "Subtitle job");
    assert_eq!(panel["text"], format!("In progress · 45% · {label}"));
    assert!(f.io.take().is_none());
}

#[test]
fn processing_cancel_requires_confirmation_and_reconciles_completion() {
    let (mut f, pages) = opened(false);
    open_jobs(&mut f, &pages, json!([job()]), 3);
    let panel = last_page(&pages, "panel");
    let row = list(&panel["lines"]).iter().position(|row| text(&row["under"]).contains("45%")).unwrap();
    pages.ui.choose(pages.ui.current_panel(), row);
    let path = format!("ai/jobs/{JOB}");
    get(&mut f, &path, json!({"job":job()}));
    pick(&pages, "Cancel job", 0);
    let confirm = last_page(&pages, "panel");
    assert_eq!(confirm["lines"][0]["label"], "Keep running");
    assert!(text(&confirm["text"]).contains("other viewers"));
    assert!(f.io.take().is_none());
    pages.ui.choose(pages.ui.current_panel(), 1);
    get(&mut f, "ai/status", status());
    get(&mut f, &path, json!({"job":job()}));
    let n = request(&mut f, "POST", &format!("{path}/cancel")).0;
    f.answer(n, 204, Value::Null);
    let mut completed = job();
    completed["status"] = "completed".into();
    completed["result_subtitle_id"] = RESULT.into();
    get(&mut f, &path, json!({"job":completed}));
    assert_eq!(last_page(&pages, "panel")["eyebrow"], "Subtitles saved");
    assert!(f.io.take().is_none());
}

#[test]
fn processing_withdrawn_permission_or_quota_blocks_the_confirmed_write() {
    for permission in [true, false] {
        let (mut f, pages) = opened(false);
        let revision = confirm(&mut f, &pages, "Transcribe audio");
        pages.ui.choose(revision, 1);
        let mut cap = status();
        cap["allowed"] = permission.into();
        get(&mut f, "ai/status", cap);
        if permission { get(&mut f, "ai/quota", allowance(0)); }
        assert!(f.io.take().is_none());
        assert_eq!(pages.film("m").unwrap().choices, json!({}));
    }
}

#[test]
fn processing_wrong_receipt_or_expired_session_never_replays_creation() {
    for expired in [true, false] {
        let (mut f, pages) = opened(false);
        let read = before_write(&mut f, &pages, "Translate subtitles");
        reply(&mut f, read, watch());
        let n = request(&mut f, "POST", "ai/translate").0;
        if expired {
            f.answer(n, 401, Value::Null);
            let renew = f.operation("renew").0;
            f.reply(renew, json!({"ok":{"accessToken":"renewed","refreshToken":"replacement"}}));
        } else {
            let mut other = job();
            other["media_file_id"] = "43".into();
            f.answer(n, 202, json!({"job":other,"live_delivery_attached":false}));
        }
        assert!(f.io.take().is_none());
        let panel = last_page(&pages, "panel");
        assert!(text(&panel["text"]).contains("unconfirmed"));
        assert!(!panel.to_string().contains(JOB));
    }
}

#[test]
fn processing_back_during_create_never_reopens_a_late_result() {
    let (mut f, pages) = opened(false);
    let read = before_write(&mut f, &pages, "Translate subtitles");
    reply(&mut f, read, watch());
    let n = request(&mut f, "POST", "ai/translate").0;
    pages.ui.panel_back(pages.ui.current_panel());
    let options = pages.ui.current_panel();
    f.answer(n, 202, json!({"job":job(),"live_delivery_attached":false}));
    assert_eq!(pages.ui.current_panel(), options);
    assert_eq!(pages.film("m").unwrap().choices, json!({}));
    assert!(f.io.take().is_none());
}

#[test]
fn processing_timing_uses_the_selected_file_and_does_not_start_a_job() {
    let (mut f, pages) = opened(false);
    pick(&pages, "Subtitle tools", 0);
    pick(&pages, "Timing and formats", 0);
    let menu = last_page(&pages, "panel");
    assert!(!menu.to_string().contains("Stored subtitle timing"));
    assert!(text(&menu["text"]).contains("Linked text"));
    pages.ui.choose(pages.ui.current_panel(), 0);
    let row = json!({"id":RESULT,"media_file_id":"42","provider":"example","language":"en",
        "format":"srt","release_name":"","hearing_impaired":false});
    get(&mut f, "42", json!({"subtitles":[row]}));
    pages.ui.choose(pages.ui.current_panel(), 0);
    pick(&pages, "Subtitle tools", 0);
    pick(&pages, "Timing and formats", 0);
    pick(&pages, "Stored subtitle timing", 0);
    get(&mut f, "42", json!({"subtitles":[row]}));
    get(&mut f, "sync/status", json!({"state":"disabled","allowed":false,"revision":"a",
        "auto_sync":false,"external":true}));
    assert!(text(&last_page(&pages, "panel")["text"]).contains("isn’t available"));
    assert!(f.io.take().is_none());
}

#[test]
fn processing_reused_translation_refreshes_and_cancels_by_job_after_reorder() {
    let (mut f, pages) = opened(false);
    let read = before_write(&mut f, &pages, "Translate subtitles");
    reply(&mut f, read, watch());
    let (n, body) = request(&mut f, "POST", "ai/translate");
    assert_eq!(body["source_index"], 0);
    f.answer(n, 202, json!({"job":job(),"live_delivery_attached":false}));
    let path = format!("ai/jobs/{JOB}");
    let mut original = job();
    original["source_index"] = 1.into();
    pick(&pages, "Refresh", 0);
    get(&mut f, &path, json!({"job":original}));
    let panel = last_page(&pages, "panel");
    assert!(text(&panel["text"]).contains("Track 1"));
    pages.ui.choose(pages.ui.current_panel(), 1);
    pick(&pages, "Cancel job", 0);
    get(&mut f, "ai/status", status());
    get(&mut f, &path, json!({"job":original}));
    let n = request(&mut f, "POST", &format!("{path}/cancel")).0;
    f.answer(n, 204, Value::Null);
    original["status"] = "cancelled".into();
    get(&mut f, &path, json!({"job":original}));
    assert_eq!(last_page(&pages, "panel")["text"], "Cancelled · Translate subtitles · Track 1 → English");
    assert!(f.io.take().is_none());
}

#[test]
fn processing_changed_index_is_never_accepted_on_create_or_for_an_audio_job() {
    for audio in [false, true] {
        let (mut f, pages) = opened(false);
        let kind = if audio { "Transcribe audio" } else { "Translate subtitles" };
        let read = before_write(&mut f, &pages, kind);
        reply(&mut f, read, watch());
        let (n, body) = request(&mut f, "POST", "ai/translate");
        let mut returned = job();
        returned["kind"] = body["kind"].clone();
        returned["target_language"] = body["target_language"].clone();
        returned["source_index"] = 1.into();
        f.answer(n, 202, json!({"job":returned,"live_delivery_attached":false}));
        if audio {
            pick(&pages, "Refresh", 0);
            returned["source_index"] = 0.into();
            get(&mut f, &format!("ai/jobs/{JOB}"), json!({"job":returned}));
        }
        let panel = last_page(&pages, "panel");
        assert_eq!(panel["lines"][0]["label"], "Back");
        assert!(f.io.take().is_none());
    }
}

#[test]
fn processing_failed_history_and_ambiguous_ids_do_not_hide_a_running_job() {
    let (mut f, pages) = opened(false);
    let mut bad = job();
    bad["id"] = "12".into();
    bad["source_index"] = (-1).into();
    bad["status"] = "failed".into();
    let mut duplicate = job();
    duplicate["id"] = "13".into();
    open_jobs(&mut f, &pages, json!([bad,duplicate,job(),duplicate]), 3);
    let panel = last_page(&pages, "panel");
    let rows = list(&panel["lines"]);
    let active: Vec<_> = rows.iter().enumerate().filter(|(_, row)| text(&row["under"]).contains("45%")).collect();
    assert_eq!(active.len(), 1);
    assert!(!panel.to_string().contains("Processing failed"));
    pages.ui.choose(pages.ui.current_panel(), active[0].0);
    get(&mut f, &format!("ai/jobs/{JOB}"), json!({"job":job()}));
    assert_eq!(last_page(&pages, "panel")["lines"][1]["label"], "Cancel job");
}

#[test]
fn processing_identical_labels_show_the_same_source_number_through_confirmation() {
    for audio in [false, true] {
        let (mut f, pages) = setup(false);
        let read = film_visit(&mut f, &pages, Some("library"));
        let mut data = watch();
        let file = &mut data["versions"][0];
        let field = if audio { "audio_tracks" } else { "subtitle_tracks" };
        let row = if audio { json!({"language":"en","codec":"aac"}) }
            else { json!({"language":"en","codec":"subrip","external":true}) };
        file[field] = json!([row,row]);
        reply(&mut f, read, data);
        pages.action("options", &[json!("m")]);
        open_jobs(&mut f, &pages, json!([]), 3);
        pick(&pages, if audio { "Transcribe audio" } else { "Translate subtitles" }, 0);
        let menu = last_page(&pages, "panel");
        for (i, label) in ["Track 1 · ", "Track 2 · "].iter().enumerate() {
            assert!(text(&menu["lines"][i]["label"]).starts_with(*label));
        }
        pages.ui.choose(pages.ui.current_panel(), 1);
        if !audio { pick(&pages, "English", 0); }
        let question = last_page(&pages, "panel");
        assert!(text(&question["lines"][1]["under"]).starts_with("Track 2 · "));
        assert_eq!(question["lines"][0]["label"], "Cancel");
        assert!(f.io.take().is_none());
    }
}

#[test]
fn processing_moved_translation_cannot_authorize_cancelling_a_different_job() {
    for (field, value) in [("id", "43"), ("media_file_id", "43"), ("kind", "transcribe_translate"),
        ("target_language", "fr")] {
        let (mut f, pages) = opened(false);
        let read = before_write(&mut f, &pages, "Translate subtitles");
        reply(&mut f, read, watch());
        let n = request(&mut f, "POST", "ai/translate").0;
        f.answer(n, 202, json!({"job":job(),"live_delivery_attached":false}));
        pick(&pages, "Cancel job", 0);
        pick(&pages, "Cancel job", 0);
        get(&mut f, "ai/status", status());
        let mut other = job();
        other["source_index"] = 1.into();
        other[field] = value.into();
        get(&mut f, &format!("ai/jobs/{JOB}"), json!({"job":other}));
        assert!(f.io.take().is_none(), "{field}");
        assert_eq!(last_page(&pages, "panel")["lines"][0]["label"], "Back");
    }
}

#[test]
fn processing_unnamed_sources_use_only_the_external_first_number() {
    let (mut f, pages) = setup(false);
    let read = film_visit(&mut f, &pages, Some("library"));
    let mut data = watch();
    data["versions"][0]["subtitle_tracks"] = json!([
        {"codec":"subrip","external":false},{"codec":"subrip","external":true}
    ]);
    reply(&mut f, read, data);
    pages.action("options", &[json!("m")]);
    open_jobs(&mut f, &pages, json!([]), 3);
    pick(&pages, "Translate subtitles", 0);
    let menu = last_page(&pages, "panel");
    for (i, prefix) in ["Track 2", "Track 1"].iter().enumerate() {
        let label = text(&menu["lines"][i]["label"]);
        assert!(label.starts_with(*prefix) && label.matches("Track ").count() == 1, "{label}");
    }
}

#[test]
fn processing_after_failure_checks_allowance_again_before_offering_audio() {
    let (mut f,pages) = opened(false);
    open_jobs(&mut f,&pages,json!([job()]),3);
    let panel = last_page(&pages,"panel");
    let row = list(&panel["lines"]).iter().position(|row| text(&row["under"]).contains("45%")).unwrap();
    pages.ui.choose(pages.ui.current_panel(),row);
    let mut failed = job();
    failed["status"] = "failed".into();
    get(&mut f,&format!("ai/jobs/{JOB}"),json!({"job":failed}));
    assert_eq!(last_page(&pages,"panel")["eyebrow"],"Subtitle job");
    pages.ui.panel_back(pages.ui.current_panel());
    get(&mut f,"ai/status",status());
    get(&mut f,"ai/quota",allowance(0));
    get(&mut f,"ai/jobs?media_file_id=42",json!({"jobs":[]}));
    let panel = last_page(&pages,"panel");
    assert!(text(&panel["text"]).contains("quota"));
    assert!(!panel.to_string().contains("Transcribe audio"));
    assert!(panel.to_string().contains("Translate subtitles"));
}
