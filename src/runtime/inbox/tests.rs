use super::*;
use crate::runtime::{
    browse::Browse,
    client::fixture::{viewer, Fixture, HOME},
    transport::Work,
    ui::Effect,
};

fn item(id: &str) -> Value {
    json!({"id":id,"profile_id":"one","type":"episode.available","series_title":"North",
        "episode_title":"Snow","season_number":1,"episode_number":3,
        "created_at":"2026-01-02T03:04:05.678Z","read_at":null,
        "poster_url":"https://external.invalid/poster","reason_flags":{"secret":"private"}})
}

fn list(items: Vec<Value>) -> Value {
    json!({"items":items,"page":{"has_more":false},"read_cutoff":"snapshot.one"})
}

fn last(ui: &Ui, kind: &str) -> Value {
    let mut result = Value::Null;
    while let Some(effect) = ui.take() {
        if let Effect::Page(name, _, data) = effect {
            if name == kind { result = data; }
        }
    }
    result
}

fn start() -> (Fixture, Ui, u64) {
    let mut f = Fixture::new(viewer());
    let ui = Ui::fixture(&f);
    ui.begin_page("rails", "home");
    assert!(Browse::new(ui.clone()).action("openInbox", &[]));
    f.tasks.drain();
    let (id, Work::Fetch { method, url, heads, .. }) = f.fetch() else { panic!() };
    assert_eq!(method, "GET");
    assert_eq!(url, format!("{HOME}/api/v2/notifications?limit=20&status=all"));
    assert!(heads.contains("x-profile-id: one") && heads.contains("x-profile-token: profile-one"));
    (f, ui, id)
}

fn choose(f: &mut Fixture, ui: &Ui, index: usize) {
    ui.choose(ui.current_panel(), index);
    f.tasks.drain();
}

#[test]
fn profile_menu_and_direct_action_obey_the_same_access_check() {
    for adult in [true, false] {
        let mut fields = viewer();
        fields["profileIsChild"] = (!adult).into();
        let f = Fixture::new(fields);
        let ui = Ui::fixture(&f);
        let app = Browse::new(ui.clone());
        app.bar();
        let bar = last(&ui, "bar");
        assert_eq!(bar["menu"][0].as_array().unwrap().iter().any(|entry|
            entry["label"] == TITLE && entry["call"] == "openInbox"), adult);
        assert!(app.action("openInbox", &[]));
        assert_eq!(ui.panel_is(TITLE), adult);
        ui.close();
    }
}

#[test]
fn menu_to_cursor_to_read_all_uses_original_cutoff_and_drops_old_presses() {
    let (mut f, ui, id) = start();
    let mut data = list(vec![item("first")]);
    data["page"] = json!({"has_more":true,"next_cursor":"opaque/+&"});
    f.answer(id, 200, data);
    let shown = last(&ui, "panel");
    assert_eq!(shown["lines"][1]["value"], "Unread");
    assert!(shown["lines"][1]["under"].as_str().unwrap().contains("S1 E3"));
    for secret in ["private","external.invalid","snapshot.one","opaque","profile-one","first"] {
        assert!(!shown.to_string().contains(secret));
    }
    let old = ui.current_panel();
    choose(&mut f, &ui, 2);
    let (id, Work::Fetch { url, .. }) = f.fetch() else { panic!() };
    assert!(url.ends_with("&cursor=opaque%2F%2B%26"));
    f.answer(id, 200, list(vec![item("second")]));
    ui.choose(old, 0);
    choose(&mut f, &ui, 0);
    let (id, Work::Fetch { method, url, body, .. }) = f.fetch() else { panic!() };
    assert_eq!(method, "POST");
    assert_eq!(url, format!("{HOME}/api/v2/notifications/read-all"));
    assert_eq!(body, json!({"through":"snapshot.one"}).to_string());
    assert!(f.io.take().is_none());
    f.answer(id, 204, Value::Null);
    let panel = last(&ui, "panel");
    assert_eq!(panel["lines"][0]["label"], "Newer notifications");
    assert_eq!(panel["lines"][1]["value"], "Read");
    choose(&mut f, &ui, 0);
    let (id, Work::Fetch { url, .. }) = f.fetch() else { panic!() };
    assert!(!url.contains("cursor="));
    f.answer(id, 200, list(vec![]));
    assert_eq!(last(&ui, "panel")["text"], "No notifications yet.");
    ui.close();
}

#[test]
fn single_receipt_precedes_scoped_catalog_navigation() {
    let (mut f, ui, id) = start();
    let mut row = item("delivery");
    row["series_id"] = "show-1".into();
    row["episode_id"] = "episode-1".into();
    f.answer(id, 200, list(vec![row]));
    choose(&mut f, &ui, 1);
    let (id, Work::Fetch { method, url, body, .. }) = f.fetch() else { panic!() };
    assert_eq!(method, "POST");
    assert!(url.ends_with("/notifications/delivery/read") && body.is_empty());
    assert!(f.io.take().is_none());
    f.answer(id, 204, Value::Null);
    let (id, command) = f.operation("catalogItem");
    assert_eq!(command["id"], "show-1");
    assert_eq!(command["profile"]["id"], "one");
    f.reply(id, json!({"ok":{"content_id":"show-1","type":"series"}}));
    assert_eq!(last(&ui, "go"), json!(["series","show-1"]));
    assert_eq!(ui.current_panel(), 0);
}

#[test]
fn foreign_rows_bad_cursors_and_external_actions_never_grant_authority() {
    let mut row = item("delivery");
    row["profile_id"] = "other".into();
    assert!(Page::parse(&list(vec![item("ok"),row]), "one", vec![], "").is_none());
    let mut row = item("safe");
    row["type"] = "future.event".into();
    row["series_id"] = "https://external.invalid".into();
    row["action"] = json!({"url":"https://external.invalid"});
    let mut data = list(vec![row]);
    let page = Page::parse(&data, "one", vec![], "").unwrap();
    assert!(page.rows[0].target.is_none());
    assert_eq!(page.rows[0].line()["label"], "Notification");
    data["page"] = json!({"has_more":true,"next_cursor":"same"});
    assert!(Page::parse(&data, "one", vec!["same".into()], "snapshot.one").is_none());
    let next = Page::parse(&data, "one", vec!["old".into()], "original").unwrap();
    assert_eq!(next.through, "original");
    assert!(Page::parse(&list(vec![item("../read")]), "one", vec![], "").is_none());
}

#[test]
fn back_replacement_and_changed_profile_discard_late_results() {
    for case in 0..3 {
        let (mut f, ui, id) = start();
        match case {
            0 => ui.panel_back(ui.current_panel()),
            1 => { ui.panel(json!({"title":"Other","lines":[]}), |_| {}, None); }
            _ => {
                let mut next = viewer();
                next["profileId"] = "other".into();
                f.replace(next);
            }
        }
        last(&ui, "panel");
        f.answer(id, 200, list(vec![item("late")]));
        assert!(last(&ui, "panel").is_null());
        assert_eq!(ui.panel_is("Other"), case == 1);
        assert!(!ui.panel_is(TITLE));
        ui.close();
    }
}

#[test]
fn denied_write_clears_rows_and_refresh_never_replays_it() {
    let (mut f, ui, id) = start();
    f.answer(id, 200, list(vec![item("delivery")]));
    choose(&mut f, &ui, 1);
    let (id, _) = f.fetch();
    f.answer(id, 403, json!({"message":"sensitive"}));
    let shown = last(&ui, "panel");
    assert_eq!(shown["lines"][0]["label"], "Refresh");
    assert!(!shown.to_string().contains("North") && !shown.to_string().contains("sensitive"));
    choose(&mut f, &ui, 0);
    let (id, Work::Fetch { method, .. }) = f.fetch() else { panic!() };
    assert_eq!(method, "GET");
    f.answer(id, 503, Value::Null);
    assert_eq!(last(&ui, "panel")["lines"][0]["label"], "Refresh");
    ui.close();
}

#[test]
fn offline_copy_is_read_only_until_a_fresh_snapshot() {
    let (mut f, ui, id) = start();
    f.answer(id, 200, list(vec![item("delivery")]));
    choose(&mut f, &ui, 2);
    let (id, _) = f.fetch();
    f.answer(id, 503, Value::Null);
    let stale = last(&ui, "panel");
    assert!(stale["text"].as_str().unwrap().contains("out of date"));
    assert_eq!(stale["lines"][2]["more"], false);
    choose(&mut f, &ui, 2);
    assert!(f.io.take().is_none());
    choose(&mut f, &ui, 0);
    let (id, _) = f.fetch();
    f.answer(id, 200, list(vec![]));
    assert!(!last(&ui, "panel").to_string().contains("North"));
    ui.close();
}

#[test]
fn back_during_catalog_check_cannot_launch_a_title() {
    let (mut f, ui, id) = start();
    let mut row = item("delivery");
    row["series_id"] = "show".into();
    row["read_at"] = row["created_at"].clone();
    f.answer(id, 200, list(vec![row]));
    choose(&mut f, &ui, 0);
    let (id, _) = f.operation("catalogItem");
    ui.panel_back(ui.current_panel());
    f.reply(id, json!({"ok":{"content_id":"show","type":"series"}}));
    assert!(last(&ui, "go").is_null());
    assert_eq!(ui.current_panel(), 0);
}
