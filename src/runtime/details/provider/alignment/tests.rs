use super::*;
use crate::runtime::{client::fixture::{as_loan, viewer, Fixture, Outcome, HOME},
    details::provider::stored, transport::Work};
use serde_json::json;
use std::{cell::Cell, rc::Rc};

const FILE: &str = "9007199254740993";
const ID: &str = "9007199254740995";
const JOB: &str = "9007199254740997";

fn path() -> String { format!("/subtitles/{FILE}/sync/stored-{ID}") }

fn capability() -> Value {
    json!({"revision":"opaque","state":"available","allowed":true,"auto_sync":true,"external":true})
}

fn row() -> Value {
    json!({"key":format!("stored-{ID}"),"media_file_id":FILE,"stored_subtitle_id":ID,
        "source":"downloaded","language":"pt-BR","format":"ass","label":"Edition",
        "timing":{"offset_ms":-1270,"scale":1.001}})
}

fn running() -> Value {
    let mut data = row();
    data["sync"] = json!({"id":JOB,"status":"running","trigger":"auto","phase":"matching",
        "progress":0.95,"confidence":null,"created_at":"2026-01-02T03:04:05.678Z","finished_at":null});
    data
}

fn request(f: &mut Fixture, method: &str, path: &str) -> (u64, String, String) {
    let (n, Work::Fetch { method: actual, url, heads, body }) = f.fetch() else { unreachable!() };
    assert_eq!(actual, method);
    assert_eq!(url, format!("{HOME}/api/v2{path}"));
    assert!(f.io.take().is_none());
    if method != "PUT" {
        assert!(body.is_empty());
        assert!(!heads.to_ascii_lowercase().contains("if-match:"));
    }
    (n, heads, body)
}

fn inventory(f: &mut Fixture) -> Inventory {
    let who = f.client.session().unwrap();
    let result = f.launch(move |c| async move { stored::list(&c, &who, FILE).await });
    let n = request(f, "GET", &format!("/subtitles/{FILE}")).0;
    f.answer(n, 200, json!({"subtitles":[{"id":ID,"media_file_id":FILE,"provider":"example",
        "language":"pt-BR","format":"ass","release_name":"Edition","hearing_impaired":true}]}));
    result.take().unwrap()
}

fn probe(f: &mut Fixture) -> Outcome<client::Result<Option<State>>> {
    let list = inventory(f);
    let who = f.client.session().unwrap();
    f.launch(move |c| async move { inspect(&c, &who, FILE, &list, ID, &|| false).await })
}

fn lookup(f: &mut Fixture, rows: Value) -> client::Result<Option<State>> {
    let result = probe(f);
    let n = request(f, "GET", "/subtitles/sync/status").0;
    f.answer(n, 200, capability());
    let n = request(f, "GET", &format!("/subtitles/{FILE}/sync")).0;
    f.answer(n, 200, json!({"subtitles":rows}));
    assert!(f.io.take().is_none());
    result.take()
}

fn state(f: &mut Fixture) -> State {
    lookup(f, json!([{"media_file_id":FILE,"source":"external","key":"external-sidecar"},row()]))
        .unwrap().unwrap()
}

fn start(f: &mut Fixture, state: State) -> Outcome<client::Result<State>> {
    let who = f.client.session().unwrap();
    f.launch(move |c| async move { state.start(&c, &who, FILE, ID, &|| false).await })
}

fn read(f: &mut Fixture, state: State) -> Outcome<client::Result<State>> {
    let who = f.client.session().unwrap();
    f.launch(move |c| async move { state.read(&c, &who, FILE, ID, &|| false).await })
}

#[test]
fn sync_is_separate_from_search_and_requires_a_current_adult_and_permission() {
    for (field, value) in [("allowed", json!(false)), ("state", json!("disabled")),
        ("state", json!("unknown"))] {
        let mut f = Fixture::new(viewer());
        let reply = probe(&mut f);
        let n = request(&mut f, "GET", "/subtitles/sync/status").0;
        let mut cap = capability();
        cap[field] = value;
        f.answer(n, 200, cap);
        assert!(reply.take().unwrap().is_none() && f.io.take().is_none());
    }
    let mut child = viewer();
    child["profileIsChild"] = true.into();
    let mut f = Fixture::new(child);
    assert!(probe(&mut f).take().unwrap().is_none() && f.io.take().is_none());

    let mut f = Fixture::new(viewer());
    let list = inventory(&mut f);
    let who = f.client.loan(as_loan(viewer()), Rc::new(|| {})).unwrap();
    let reply = f.launch(move |c| async move { inspect(&c, &who, FILE, &list, ID, &|| false).await });
    assert!(reply.take().unwrap().is_none() && f.io.take().is_none());
}

#[test]
fn list_checks_key_file_source_format_language_timing_and_duplicates() {
    let mut f = Fixture::new(viewer());
    assert!(lookup(&mut f, json!([])).unwrap().is_none());
    assert!(lookup(&mut f, json!([row(),row()])).is_err());
    for (field, value) in [("key", json!("stored-7")), ("source", json!("external")),
        ("stored_subtitle_id", json!(9007199254740995_u64)), ("media_file_id", json!("42")),
        ("language", json!("pt-PT")), ("format", json!("pgs")),
        ("timing", json!({"offset_ms":600001,"scale":1})), ("timing", json!({"offset_ms":0,"scale":0.89}))] {
        let mut data = row();
        data[field] = value;
        assert!(lookup(&mut f, json!([data])).is_err(), "{field}");
    }
    for format in ["ass", "ssa", "srt", "vtt"] {
        let mut data = row();
        data["format"] = format.into();
        assert!(lookup(&mut f, json!([data])).unwrap().is_some());
    }
}

#[test]
fn explicit_sync_can_join_an_auto_job_and_reads_only_follow_that_job() {
    for status in ["synced", "already_synced", "no_match", "failed", "replaced"] {
        let mut f = Fixture::new(viewer());
        let target = state(&mut f);
        assert_eq!(target.timing(), (-1270, 1.001));
        let result = start(&mut f, target);
        let n = request(&mut f, "POST", &path()).0;
        f.answer(n, 202, json!({"subtitle":running()}));
        let job = result.take().unwrap();
        assert!(job.active() && job.job() == Some((JOB, Status::Running, None)));
        assert!(f.io.take().is_none());
        let result = read(&mut f, job);
        let n = request(&mut f, "GET", &path()).0;
        let mut data = row();
        data["sync"] = json!({"id":JOB,"status":status,"trigger":"auto","confidence":null,
            "created_at":"2026-01-02T03:04:05.678Z","finished_at":"2026-01-02T03:04:08.678Z"});
        let expected = match status {
            "synced" => Status::Synced,
            "already_synced" => Status::AlreadySynced,
            "no_match" => Status::NoMatch,
            "failed" => { data["sync"]["failure"] = "subtitle_changed".into(); Status::Failed }
            _ => { data["sync"] = json!({"id":"8","status":"pending","trigger":"manual"}); Status::Pending }
        };
        f.answer(n, 200, json!({"subtitle":data}));
        if status == "replaced" { assert!(matches!(result.take(), Err(Error::Changed))); }
        else {
            let finished = result.take().unwrap();
            let failure = (status == "failed").then_some(Failure::SubtitleChanged);
            assert!(!finished.active() && finished.job() == Some((JOB, expected, failure)));
        }
        assert!(f.io.take().is_none());
    }
}

#[test]
fn start_fails_closed_on_wrong_acknowledgement_without_replaying() {
    for (status, data) in [(200, json!({"subtitle":running()})), (202, json!({"subtitle":row()})),
        (202, json!([])), (403, Value::Null), (404, Value::Null), (422, Value::Null),
        (429, Value::Null), (503, Value::Null), (401, Value::Null)] {
        let mut f = Fixture::new(viewer());
        let target = state(&mut f);
        let result = start(&mut f, target);
        let n = request(&mut f, "POST", &path()).0;
        f.answer(n, status, data);
        if status == 401 {
            let renew = f.operation("renew").0;
            f.reply(renew, json!({"ok":{"accessToken":"renewed","refreshToken":"replacement"}}));
        }
        let err = result.take().err().unwrap();
        if status >= 400 { assert_eq!(err.status(), Some(status)); }
        assert!(f.io.take().is_none());
    }
}

#[test]
fn no_write_for_active_jobs_changed_scope_or_back_and_no_late_receipt() {
    let mut f = Fixture::new(viewer());
    let active = lookup(&mut f, json!([running()])).unwrap().unwrap();
    assert!(start(&mut f, active).take().is_err() && f.io.take().is_none());
    for change in ["file", "track", "back", "retired", "viewer"] {
        let mut f = Fixture::new(viewer());
        let target = state(&mut f);
        let who = f.client.session().unwrap();
        let retired = Rc::new(Cell::new(change == "back"));
        let flag = retired.clone();
        let file = if change == "file" { "42" } else { FILE };
        let id = if change == "track" { "03" } else { ID };
        let result = f.launch(move |c| async move {
            target.start(&c, &who, file, id, &|| flag.get()).await
        });
        if matches!(change, "retired" | "viewer") {
            let n = request(&mut f, "POST", &path()).0;
            if change == "retired" { retired.set(true); }
            else {
                let mut next = viewer();
                next["profileId"] = "two".into();
                f.replace(next);
            }
            f.answer(n, 202, json!({"subtitle":running()}));
        }
        assert!(matches!(result.take(), Err(Error::Changed)), "{change}");
        assert!(f.io.take().is_none());
    }
}

const TAG: &str = "\"track-revision.7\"";
const NEXT: &str = "\"track-revision.8\"";

fn answer(f: &mut Fixture, n: u64, tags: &[&str], data: Value) {
    let mut heads = vec![("Content-Type".into(), "application/json".into())];
    heads.extend(tags.iter().map(|t| ("ETag".into(), t.to_string())));
    let reply = crate::http::Answer { status: 200, heads, body: data.to_string().into_bytes() };
    f.io.deliver(n, crate::runtime::transport::Reply::Http(Some(Rc::new(reply))));
    f.tasks.drain();
}

fn current(f: &mut Fixture, tags: &[&str], data: Value) -> State {
    let target = state(f);
    assert!(!target.can_reset());
    let result = read(f, target);
    let n = request(f, "GET", &path()).0;
    answer(f, n, tags, json!({"subtitle":data}));
    assert!(f.io.take().is_none());
    result.take().unwrap()
}

fn reset(f: &mut Fixture, target: State) -> Outcome<client::Result<State>> {
    let who = f.client.session().unwrap();
    f.launch(move |c| async move { target.reset(&c, &who, FILE, ID, &|| false).await })
}

fn original() -> Value {
    let mut data = row();
    data["timing"] = json!({"offset_ms":0,"scale":1});
    data
}

fn confirmed(f: &mut Fixture) -> (u64, Outcome<client::Result<State>>) {
    let target = current(f, &[TAG], row());
    assert!(target.can_reset());
    let result = reset(f, target);
    let (n, heads, body) = request(f, "PUT", &format!("{}/timing", path()));
    let tags: Vec<_> = heads.lines().filter_map(|line| line.split_once(": "))
        .filter_map(|(k, v)| k.eq_ignore_ascii_case("if-match").then_some(v)).collect();
    assert_eq!(tags, [TAG]);
    assert_eq!(serde_json::from_str::<Value>(&body).unwrap(), json!({"offset_ms":0,"scale":1}));
    (n, result)
}

#[test]
fn reset_requires_the_single_strong_read_validator_and_an_idle_correction() {
    let mut f = Fixture::new(viewer());
    let listed = state(&mut f);
    assert!(reset(&mut f, listed).take().is_err() && f.io.take().is_none());
    for tags in [vec![], vec!["*"], vec!["W/\"weak\""], vec!["bare"], vec!["\"\""],
        vec![TAG, NEXT], vec!["\"a\", \"b\""], vec!["\"x\r\ny\""]] {
        let target = current(&mut f, &tags, row());
        assert!(!target.can_reset());
        assert!(reset(&mut f, target).take().is_err() && f.io.take().is_none());
    }
    for data in [original(), running()] {
        let target = current(&mut f, &[TAG], data);
        assert!(reset(&mut f, target).take().is_err() && f.io.take().is_none());
    }
}

#[test]
fn reset_checks_the_receipt_and_does_not_transfer_its_validator() {
    for case in ["success", "wrong_file", "wrong_id", "not_reset", "old_tag", "missing_tag"] {
        let mut f = Fixture::new(viewer());
        let (n, result) = confirmed(&mut f);
        let mut data = original();
        let mut tags = vec![NEXT];
        match case {
            "wrong_file" => data["media_file_id"] = "42".into(),
            "wrong_id" => data["stored_subtitle_id"] = "43".into(),
            "not_reset" => data["timing"]["scale"] = 1.01.into(),
            "old_tag" => tags = vec![TAG],
            "missing_tag" => tags.clear(),
            _ => {}
        }
        answer(&mut f, n, &tags, json!({"subtitle":data}));
        if case == "success" {
            let updated = result.take().unwrap();
            assert_eq!(updated.timing(), (0, 1.0));
            assert!(!updated.can_reset());
        } else { assert!(result.take().is_err(), "{case}"); }
        assert!(f.io.take().is_none());
    }

    let mut f = Fixture::new(viewer());
    let target = current(&mut f, &[TAG], row());
    let result = start(&mut f, target);
    let n = request(&mut f, "POST", &path()).0;
    let mut terminal = row();
    terminal["sync"] = json!({"id":JOB,"status":"no_match","trigger":"manual"});
    f.answer(n, 202, json!({"subtitle":terminal}));
    assert!(!result.take().unwrap().can_reset());
}

#[test]
fn reset_never_refreshes_a_stale_validator_or_replays_after_an_uncertain_answer() {
    for status in [401, 403, 404, 412, 428, 503, 0] {
        let mut f = Fixture::new(viewer());
        let (n, result) = confirmed(&mut f);
        if status == 0 {
            f.io.deliver(n, crate::runtime::transport::Reply::Http(None));
            f.tasks.drain();
        } else { f.answer(n, status, Value::Null); }
        if status == 401 {
            let renew = f.operation("renew").0;
            f.reply(renew, json!({"ok":{"accessToken":"renewed","refreshToken":"replacement"}}));
        }
        let err = result.take().err().unwrap();
        assert_eq!(err.status(), (status != 0).then_some(status));
        assert!(f.io.take().is_none());
    }
}
