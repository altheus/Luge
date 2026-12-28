use super::*;
use crate::runtime::{client::fixture::{viewer, Fixture, HOME}, transport::Work};
use serde_json::Value;

fn request(f: &Fixture, verb: &str, path: &str, expected: Value) -> u64 {
    let (id, work) = f.fetch();
    let Work::Fetch { method, url, body, .. } = work else { unreachable!() };
    assert_eq!(method, verb);
    assert_eq!(url, format!("{HOME}/api/v2/subtitles/{path}"));
    if expected.is_null() {
        assert!(body.is_empty());
    } else {
        assert_eq!(serde_json::from_str::<Value>(&body).unwrap(), expected);
    }
    assert!(f.io.take().is_none());
    id
}

#[test]
fn status_requires_current_permission_configuration_and_providers() {
    let yes = json!({"revision":"r1","schema_version":1,"state":"available",
        "enabled":true,"allowed":true,"providers":["Example"]});
    let mut denied = yes.clone();
    denied["allowed"] = false.into();
    let mut empty = yes.clone();
    empty["providers"] = json!([]);
    let mut unknown = yes.clone();
    unknown["schema_version"] = 2.into();
    let disabled = json!({"revision":"r2","schema_version":1,"state":"not_configured",
        "enabled":false,"allowed":false,"providers":[]});
    for (reply, expected) in [(yes, Some(true)), (denied, Some(false)), (disabled, Some(false)),
        (empty, None), (unknown, None), (json!({"enabled":true}), None)]
    {
        let mut f = Fixture::new(viewer());
        let who = f.client.session().unwrap();
        let out = f.launch(move |c| async move { available(&c, &who).await });
        let id = request(&f, "GET", "providers/status", Value::Null);
        f.answer(id, 200, reply);
        assert_eq!(out.take().ok(), expected);
        assert!(f.io.take().is_none());
    }
}

fn result() -> Value {
    json!({"results":[{"id":"/opaque/1.zip?key=private", "provider":"Example",
        "language":"en","release_name":"  Film\nEdition  ","format":"srt","score":0.75,
        "downloads":0,"hearing_impaired":true}], "warnings":["private warning"]})
}

fn run_search(f: &mut Fixture, reply: Value) -> client::Result<Results> {
    let who = f.client.session().unwrap();
    let out = f.launch(move |c| async move {
        search(&c, &who, "42", &["en".into(), "pt-BR".into()]).await
    });
    let id = request(f, "POST", "search", json!({"media_file_id":"42","languages":["en","pt-BR"]}));
    f.answer(id, 200, reply);
    assert!(f.io.take().is_none());
    out.take()
}

#[test]
fn partial_search_preserves_identity_only_for_explicit_download() {
    let mut f = Fixture::new(viewer());
    let results = run_search(&mut f, result()).unwrap();
    assert!(results.warnings);
    assert_eq!(results.items.len(), 1);
    let item = results.items[0].clone();
    assert_eq!(item.label(), "Film Edition");
    assert_eq!(item.detail(), "English · Example · SDH · SRT");
    let who = f.client.session().unwrap();
    let out = f.launch(move |c| async move { download(&c, &who, "42", &item).await });
    let id = request(&f, "POST", "download", json!({"media_file_id":"42",
        "subtitle_id":"/opaque/1.zip?key=private","provider":"Example","language":"en",
        "release_name":"  Film\nEdition  ","score":0.75,"hearing_impaired":true}));
    f.answer(id, 200, json!({"subtitle":{"media_file_id":"42","id":"9007199254740993"}}));
    assert_eq!(out.take().unwrap(), "9007199254740993");
    assert!(f.io.take().is_none());
}

#[test]
fn invalid_inputs_or_changed_scope_never_dispatch() {
    let mut f = Fixture::new(viewer());
    let item = run_search(&mut f, result()).unwrap().items.remove(0);
    let who = f.client.session().unwrap();
    let other = Fixture::new(viewer()).client.session().unwrap();
    let out = f.launch(move |c| async move {
        for file in ["", "0", "-1", "42/1", "9223372036854775808"] {
            assert!(search(&c, &who, file, &[]).await.is_err());
        }
        assert!(search(&c, &who, "42", &["?".into()]).await.is_err());
        assert!(search(&c, &who, "42", &vec!["en".into(); 101]).await.is_err());
        assert_eq!(download(&c, &who, "43", &item).await, Err(Error::Changed));
        assert_eq!(download(&c, &other, "42", &item).await, Err(Error::Changed));
    });
    out.take();
    assert!(f.io.take().is_none());
}

#[test]
fn malformed_results_cannot_be_selected_and_urls_are_hidden() {
    let mut f = Fixture::new(viewer());
    for (key, bad) in [("id", json!(1)), ("provider", json!("")), ("language", json!("?")),
        ("score", Value::Null), ("hearing_impaired", json!(0)), ("release_name", Value::Null)]
    {
        let mut data = result();
        data["results"][0][key] = bad;
        assert!(run_search(&mut f, data).is_err());
    }
    let mut data = result();
    data["results"][0]["release_name"] = "https://example.test/?key=private".into();
    assert_eq!(run_search(&mut f, data).unwrap().items[0].label(), "Subtitle");
    let empty = run_search(&mut f, json!({"results":[],"warnings":[]})).unwrap();
    assert!(empty.items.is_empty() && !empty.warnings);
}

#[test]
fn the_download_is_not_resent_after_an_authentication_response() {
    let mut f = Fixture::new(viewer());
    let item = run_search(&mut f, result()).unwrap().items.remove(0);
    let who = f.client.session().unwrap();
    let out = f.launch(move |c| async move { download(&c, &who, "42", &item).await });
    let (id, _) = f.fetch();
    f.answer(id, 401, Value::Null);
    let (renew, _) = f.operation("renew");
    f.reply(renew, json!({"ok":{"accessToken":"renewed","refreshToken":"replacement"}}));
    assert!(f.io.take().is_none(), "must not dispatch a second download");
    assert_eq!(out.take().unwrap_err().status(), Some(401));
    assert!(f.saved.active().unwrap()["accessToken"] == "renewed");
}

#[test]
fn wrong_receipts_and_uncertain_failures_do_not_repeat_download() {
    for (status, data) in [
        (200, json!({"subtitle":{"id":"3","media_file_id":"43"}})),
        (200, json!({"subtitle":{"id":3,"media_file_id":"42"}})),
        (200, json!({"subtitle":{"id":"0","media_file_id":"42"}})),
        (503, json!({"message":"private error"})),
    ] {
        let mut f = Fixture::new(viewer());
        let item = run_search(&mut f, result()).unwrap().items.remove(0);
        let who = f.client.session().unwrap();
        let out = f.launch(move |c| async move { download(&c, &who, "42", &item).await });
        let (id, _) = f.fetch();
        f.answer(id, status, data);
        assert!(!out.take().unwrap_err().reason().contains("private"));
        assert!(f.io.take().is_none());
    }
}

#[test]
fn review_sensitive_display_is_checked_after_normalizing_spaces_and_controls() {
    let mut f = Fixture::new(viewer());
    for (field, value) in [
        ("release_name", "BeArEr\tfixture"),
        ("release_name", "Bea\u{0007}rer fixture"),
        ("provider", "Bearer\u{00a0}fixture"),
        ("format", "Bear\u{200b}er fixture"),
    ] {
        let mut data = result();
        data["results"][0][field] = value.into();
        let hit = run_search(&mut f, data).unwrap().items.remove(0);
        assert_eq!(hit.label(), if field == "release_name" { "Subtitle" } else { "Film Edition" });
        assert!(!hit.detail().to_ascii_lowercase().contains("bearer"));
    }
}
