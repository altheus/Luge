use super::*;
use crate::http::Answer;

const ENTRY: &str = "Stored subtitle timing";
const SYNC: &str = "Sync to audio";
const RESET: &str = "Reset timing";
const JOB: &str = "9007199254740997";

fn path() -> String { format!("42/sync/stored-{TRACK}") }

fn row(ms: i32, status: &str) -> Value {
    let mut row = json!({"key":format!("stored-{TRACK}"),"media_file_id":"42",
        "source":"downloaded","stored_subtitle_id":TRACK,"language":"pt-BR","format":"srt",
        "label":"private wire label","timing":{"offset_ms":ms,"scale":1}});
    if !status.is_empty() {
        row["sync"] = json!({"id":JOB,"trigger":"manual","status":status});
        if status == "failed" { row["sync"]["failure"] = "no_audio".into(); }
    }
    row
}

fn request(f: &mut Fixture, method: &str, path: &str) -> u64 {
    f.tasks.drain();
    let (n, Work::Fetch { method: actual, url, heads, body }) = f.fetch() else { unreachable!() };
    assert_eq!(actual, method);
    assert_eq!(url, format!("{HOME}/api/v2/subtitles/{path}"));
    if method == "PUT" {
        assert!(heads.lines().any(|v| v == "if-match: \"shown.7\""));
        assert_eq!(serde_json::from_str::<Value>(&body).unwrap(), json!({"offset_ms":0,"scale":1}));
    } else { assert!(body.is_empty()); }
    assert!(f.io.take().is_none());
    n
}

fn answer(f: &mut Fixture, n: u64, row: Value, tag: &str) {
    let reply = Answer { status: 200, heads: vec![("content-type".into(), "application/json".into()),
        ("etag".into(), format!("\"{tag}\""))], body: json!({"subtitle":row}).to_string().into_bytes() };
    f.io.deliver(n, Reply::Http(Some(Rc::new(reply))));
    f.tasks.drain();
}

fn current(f: &mut Fixture, data: Value) {
    let n = request(f, "GET", &path());
    answer(f, n, data, "shown.7");
}

fn selected() -> (Fixture, Details) {
    let (mut f, pages) = opened();
    choose(&mut f, &pages);
    (f, pages)
}

fn begin_check(f: &mut Fixture, pages: &Details) -> u64 {
    pick(pages, ENTRY, 0);
    let list = request(f, "GET", "42");
    f.answer(list, 200, tracks());
    request(f, "GET", "sync/status")
}

fn inspect(f: &mut Fixture, pages: &Details, data: Value) {
    let n = begin_check(f, pages);
    f.answer(n, 200, json!({"state":"available","allowed":true,"revision":"a","auto_sync":false,"external":true}));
    let list = request(f, "GET", "42/sync");
    f.answer(list, 200, json!({"subtitles":[data]}));
}

fn shown() -> (Fixture, Details) {
    let (mut f, pages) = selected();
    inspect(&mut f, &pages, row(150, ""));
    current(&mut f, row(150, ""));
    assert!(f.io.take().is_none());
    (f, pages)
}

fn panel(pages: &Details) -> Value {
    let value = last_page(pages, "panel");
    assert_eq!(value["title"], "Playback Options");
    let display = value.to_string();
    for hidden in [TRACK, JOB, "private wire label", "shown.7"] { assert!(!display.contains(hidden)); }
    value
}

fn confirm(pages: &Details, label: &str) -> u64 {
    pick(pages, label, 0);
    let question = panel(pages);
    assert_eq!(question["lines"][0]["label"], "Cancel");
    assert_eq!(question["at"], 0);
    assert_eq!(question["lines"][1]["label"], label);
    assert!(text(&question["lines"][1]["under"]).contains("Brazilian Portuguese"));
    assert!(text(&question["text"]).contains("everyone"));
    let revision = pages.ui.current_panel();
    pages.ui.choose(revision, 1);
    pages.ui.choose(revision, 1);
    revision
}

fn unchanged(f: &mut Fixture, pages: &Details) {
    f.tasks.drain();
    assert!(f.io.take().is_none());
    assert_eq!(pages.film("m").unwrap().choices, json!({"subtitleOff":false,"storedSubtitle":expected()}));
}

#[test]
fn availability_needs_the_selected_inventory_row_and_sync_permission() {
    let (f, pages) = opened();
    assert!(!panel(&pages).to_string().contains(ENTRY));
    assert!(f.io.take().is_none());
    for stale in [false, true] {
        let (mut f, pages) = selected();
        if stale {
            pick(&pages, ENTRY, 0);
            let n = request(&mut f, "GET", "42");
            let mut rows = tracks();
            rows["subtitles"][1]["hearing_impaired"] = false.into();
            f.answer(n, 200, rows);
        } else {
            let n = begin_check(&mut f, &pages);
            f.answer(n, 200, json!({"revision":"x","state":"available","allowed":false}));
        }
        let message = panel(&pages);
        assert!(text(&message["text"]).contains("isn’t available"));
        assert_eq!(list(&message["lines"]).len(), 1);
        assert_eq!(message["lines"][0]["label"], "Back");
        unchanged(&mut f, &pages);
    }
}

#[test]
fn cancel_or_back_before_dispatch_never_writes_or_changes_the_pick() {
    for label in [SYNC, RESET] {
        let (mut f, pages) = shown();
        pick(&pages, label, 0);
        pages.ui.panel_back(pages.ui.current_panel());
        unchanged(&mut f, &pages);
        confirm(&pages, label);
        pages.ui.panel_back(pages.ui.current_panel());
        unchanged(&mut f, &pages);
        assert!(panel(&pages).to_string().contains(ENTRY));
    }
}

#[test]
fn synced_with_stale_timing_gets_one_fresh_read_before_display_or_reset() {
    for via_progress in [true, false] {
        let (mut f, pages) = shown();
        confirm(&pages, SYNC);
        let post = request(&mut f, "POST", &path());
        if via_progress {
            f.answer(post, 202, json!({"subtitle":row(150, "pending")}));
            let waiting = panel(&pages);
            assert!(text(&waiting["text"]).contains("queued"));
            assert!(!waiting.to_string().contains(SYNC) && !waiting.to_string().contains(RESET));
            pages.ui.choose(pages.ui.current_panel(), 0);
            current(&mut f, row(150, "synced"));
        } else {
            f.answer(post, 202, json!({"subtitle":row(150, "synced")}));
        }
        let fresh = request(&mut f, "GET", &path());
        let busy = panel(&pages);
        assert!(!text(&busy["text"]).contains("completed"));
        answer(&mut f, fresh, row(-275, "synced"), "shown.7");
        let done = panel(&pages);
        assert!(text(&done["text"]).contains("-275 ms"));
        assert!(text(&done["text"]).contains("completed"));
        assert!(done.to_string().contains(RESET));
        unchanged(&mut f, &pages);
    }
}

#[test]
fn reset_preserves_a_racing_job_and_reconciles_its_own_final_timing() {
    for finish in ["running", "synced", "failed", "replaced"] {
        let (mut f, pages) = shown();
        confirm(&pages, RESET);
        let put = request(&mut f, "PUT", &format!("{}/timing", path()));
        answer(&mut f, put, row(0, "running"), "next.8");
        let check = request(&mut f, "GET", &path());
        let mut next = row(0, if finish == "replaced" { "running" } else { finish });
        if finish == "replaced" { next["sync"]["id"] = "88".into(); }
        answer(&mut f, check, next, "next.8");
        if finish == "synced" { current(&mut f, row(-120, "synced")); }
        let page = panel(&pages);
        let words = text(&page["text"]);
        match finish {
            "running" => {
                assert!(words.contains("Timing reset") && words.contains("in progress"));
                assert!(!page.to_string().contains(SYNC) && !page.to_string().contains(RESET));
                pages.ui.choose(pages.ui.current_panel(), 0);
                current(&mut f, row(0, "no_match"));
                assert!(text(&panel(&pages)["text"]).contains("No audio match"));
            }
            "synced" => assert!(words.contains("-120 ms")),
            "failed" => assert!(words.contains("No usable audio")),
            _ => assert!(words.contains("Timing reset") && words.contains("Reopen")),
        }
        unchanged(&mut f, &pages);
    }
}

#[test]
fn back_during_a_write_blocks_reentry_until_it_settles_without_reopening() {
    for label in [SYNC, RESET] {
        let (mut f, pages) = shown();
        let stale = confirm(&pages, label);
        let write = if label == SYNC { request(&mut f, "POST", &path()) }
            else { request(&mut f, "PUT", &format!("{}/timing", path())) };
        pages.ui.panel_back(pages.ui.current_panel());
        pick(&pages, ENTRY, 0);
        let busy = panel(&pages);
        assert!(text(&busy["text"]).contains("still in progress"));
        let revision = pages.ui.current_panel();
        pages.ui.choose(stale, 1);
        if label == SYNC { f.answer(write, 202, json!({"subtitle":row(150, "running")})); }
        else { answer(&mut f, write, row(0, "running"), "next.8"); }
        assert_eq!(pages.ui.current_panel(), revision);
        assert!(pages.ui.take().is_none());
        unchanged(&mut f, &pages);
        pages.ui.panel_back(revision);
        let status = begin_check(&mut f, &pages);
        pages.ui.panel_back(pages.ui.current_panel());
        let root = pages.ui.current_panel();
        f.answer(status, 200, json!({"state":"available","allowed":true,"revision":"a"}));
        assert_eq!(pages.ui.current_panel(), root);
        unchanged(&mut f, &pages);
    }
}

#[test]
fn watch_selection_profile_and_visit_changes_retire_confirmation_and_late_receipts() {
    for phase in ["confirm", "late"] {
        for change in ["watch", "file", "pick", "profile", "redraw"] {
            let (mut f, pages) = shown();
            pick(&pages, RESET, 0);
            let revision = pages.ui.current_panel();
            let sent = if phase == "late" {
                pages.ui.choose(revision, 1);
                Some(request(&mut f, "PUT", &format!("{}/timing", path())))
            } else { None };
            let title = pages.record("film", "m").unwrap();
            match change {
                "watch" => title.borrow_mut().film.watch.as_mut().unwrap()["readAt"] = (-1).into(),
                "file" => title.borrow_mut().film.watch.as_mut().unwrap()["versions"][0]["file_id"] = "51".into(),
                "pick" => title.borrow_mut().film.choices["storedSubtitle"]["id"] = "7".into(),
                "profile" => {
                    let mut next = viewer();
                    next["profileId"] = "two".into();
                    f.replace(next);
                }
                _ => pages.ui.begin_level("film", "m", pages.ui.depth(), true),
            }
            let choices = title.borrow().film.choices.clone();
            if let Some(n) = sent { answer(&mut f, n, row(0, "running"), "next.8"); }
            else { pages.ui.choose(revision, 1); }
            f.tasks.drain();
            assert_eq!(pages.ui.current_panel(), 0, "{phase} {change}");
            assert!(f.io.take().is_none());
            assert_eq!(title.borrow().film.choices, choices);
        }
    }
}

#[test]
fn reset_success_or_stale_precondition_never_triggers_a_second_write() {
    for status in [200, 412, 428, 503] {
        let (mut f, pages) = shown();
        confirm(&pages, RESET);
        let put = request(&mut f, "PUT", &format!("{}/timing", path()));
        if status == 200 { answer(&mut f, put, row(0, ""), "next.8"); }
        else { f.answer(put, status, json!({"message":"private wire label"})); }
        let reply = panel(&pages);
        let words = text(&reply["text"]);
        match status {
            200 => assert!(words.contains("Timing reset") && words.contains("Original timing")),
            412 | 428 => assert!(words.contains("Timing changed")),
            _ => assert!(words.contains("unconfirmed")),
        }
        assert!(!reply.to_string().contains(RESET));
        unchanged(&mut f, &pages);
    }
}

#[test]
fn no_reset_without_a_track_validator_and_no_retry_when_sync_cannot_be_confirmed() {
    let (mut f, pages) = selected();
    inspect(&mut f, &pages, row(150, ""));
    let check = request(&mut f, "GET", &path());
    f.answer(check, 200, json!({"subtitle":row(150, "")}));
    let shown = panel(&pages);
    assert!(!shown.to_string().contains(RESET));
    assert_eq!(shown["lines"][1]["label"], SYNC);
    pages.ui.choose(pages.ui.current_panel(), 1);
    pages.ui.choose(pages.ui.current_panel(), 1);
    let post = request(&mut f, "POST", &path());
    f.io.deliver(post, Reply::Http(None));
    f.tasks.drain();
    let message = panel(&pages);
    assert!(text(&message["text"]).contains("unconfirmed"));
    assert_eq!(list(&message["lines"]).len(), 1);
    unchanged(&mut f, &pages);
}

#[test]
fn reset_receipt_with_a_newly_completed_sync_also_reads_back_the_correction() {
    let (mut f, pages) = shown();
    confirm(&pages, RESET);
    let put = request(&mut f, "PUT", &format!("{}/timing", path()));
    answer(&mut f, put, row(0, "synced"), "next.8");
    current(&mut f, row(325, "synced"));
    let done = panel(&pages);
    assert!(text(&done["text"]).contains("+325 ms"));
    assert!(!text(&done["text"]).contains("Original timing"));
    unchanged(&mut f, &pages);
}

#[test]
fn reset_receipt_survives_refresh_failure_or_replacement_while_following_the_job() {
    for case in ["failed_read", "replaced", "still_running"] {
        let (mut f, pages) = shown();
        confirm(&pages, RESET);
        let put = request(&mut f, "PUT", &format!("{}/timing", path()));
        answer(&mut f, put, row(0, "running"), "next.8");
        current(&mut f, row(0, "running"));
        assert!(text(&panel(&pages)["text"]).contains("Timing reset"));
        pages.ui.choose(pages.ui.current_panel(), 0);
        if case == "still_running" {
            current(&mut f, row(0, "running"));
            let progress = panel(&pages);
            assert!(text(&progress["text"]).contains("Timing reset"));
            assert!(text(&progress["text"]).contains("in progress"));
            pages.ui.choose(pages.ui.current_panel(), 0);
        }
        let read = request(&mut f, "GET", &path());
        if case == "replaced" {
            let mut other = row(450, "running");
            other["sync"]["id"] = "88".into();
            answer(&mut f, read, other, "other.9");
        } else {
            f.answer(read, 503, Value::Null);
        }
        let message = panel(&pages);
        let words = text(&message["text"]);
        assert!(words.contains("Timing reset") && words.contains("Reopen"), "{case}");
        assert!(!words.contains("450 ms"));
        assert_eq!(list(&message["lines"]).len(), 1);
        assert_eq!(message["lines"][0]["label"], "Back");
        unchanged(&mut f, &pages);
    }
}

#[test]
fn late_audio_save_preserves_timing_confirmation() {
    let (mut f, pages) = selected();
    pick(&pages, "Japanese", 0);
    f.tasks.drain();
    let save = f.operation("seriesAudio").0;
    inspect(&mut f, &pages, row(150, ""));
    current(&mut f, row(150, ""));
    pick(&pages, RESET, 0);
    let revision = pages.ui.current_panel();
    reply(&mut f, save, Value::Null);
    assert_eq!(pages.ui.current_panel(), revision);
    pages.ui.panel_back(revision);
    f.tasks.drain();
    assert!(f.io.take().is_none());
    assert_eq!(pages.film("m").unwrap().choices,
        json!({"audioIndex":6,"subtitleOff":false,"storedSubtitle":expected()}));
}
