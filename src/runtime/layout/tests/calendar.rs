use super::*;

fn week(tv: &Tv, frame: &Value, filter: &str) -> u64 {
    let (id, work) = tv.f.fetch();
    let first = frame["days"][0]["what"].as_str().unwrap();
    let last = frame["days"][6]["what"].as_str().unwrap();
    let start = format!("{HOME}/api/v2/calendar?start={first}&end={last}&filter={filter}&timezone=");
    assert!(matches!(work, Work::Fetch { method:"GET", url, .. }
        if url.starts_with(&start) && url.len() > start.len()));
    id
}

#[test]
fn latest_week_projects_shared_cards_and_keeps_marks() {
    let mut tv = Tv::new();
    tv.visit("calendar");
    let opening = tv.page();
    assert_eq!(opening["busy"], true);
    let stale = week(&tv, &opening, "all");
    tv.act("calFilter", &[json!("following")]);
    let filtered = tv.page();
    let request = week(&tv, &filtered, "following");
    let date = filtered["days"][1]["what"].clone();
    tv.act("calDay", std::slice::from_ref(&date));
    assert_eq!(tv.page()["days"][1]["on"], true);
    tv.f.answer(stale, 500, Value::Null);
    tv.idle();
    tv.f.answer(request, 200, json!({"events":[{"date":date,"items":[
        {"content_id":"episode","type":"episode","title":"Series","episode_title":"Extra",
         "badges":["season_finale"],"air_time":"8 pm","watched":true,"unused":"private"},
        {"content_id":"next","type":"episode","title":"Event","episode_title":"  ","episode_number":3}
    ]}]}));
    let frame = tv.page();
    assert_eq!(frame["busy"], false);
    assert_eq!(frame["cards"][0]["marks"], json!(["8 Pm","Season Finale"]));
    let card = &frame["cards"][0]["card"];
    assert_eq!(card["open"], json!(["film","episode"]));
    assert_eq!(card["title"], "Extra");
    assert_eq!(card["watched"], true);
    let next = &frame["cards"][1]["card"];
    assert_eq!(next["title"], "Event");
    assert_eq!(next["meta"], "E03");
    assert!(card.get("UserData").is_none() && !frame.to_string().contains("private"));
    tv.idle();
}

#[test]
fn load_error_and_cached_refresh_use_distinct_safe_copy() {
    let mut tv = Tv::new();
    tv.visit("calendar");
    let load = week(&tv, &tv.page(), "all");
    tv.f.answer(load, 403, json!({"message":"private"}));
    assert_eq!(tv.page()["error"], "This profile doesn't have access.");
    tv.act("calRetry", &[]);
    let retry = week(&tv, &tv.page(), "all");
    tv.f.answer(retry, 200, json!({"events":[]}));
    assert_eq!(tv.page()["error"], "");
    tv.visit("calendar");
    let frame = tv.page();
    assert_eq!(frame["busy"], false);
    let refresh = week(&tv, &frame, "all");
    tv.f.answer(refresh, 403, json!({"message":"private"}));
    assert!(matches!(tv.app.ui.take(), Some(Effect::Notice(words))
        if words == "Couldn't load the release calendar. This profile doesn't have access."));
    assert_eq!(tv.page()["error"], "");
    tv.idle();
}

#[test]
fn leaving_discards_the_reply_and_return_from_a_title_keeps_selection() {
    let mut tv = Tv::new();
    tv.visit("calendar");
    let all = week(&tv, &tv.page(), "all");
    tv.act("calFilter", &[json!("trending")]);
    let trending = week(&tv, &tv.page(), "trending");
    tv.visit("film");
    tv.act("calWeek", &[json!(1)]);
    assert!(!tv.app.action("other", &[]));
    tv.f.answer(trending, 200, json!({"events":[]}));
    tv.idle();
    tv.visit("calendar");
    let back = week(&tv, &tv.page(), "trending");
    tv.app.forget();
    tv.visit("calendar");
    let fresh = week(&tv, &tv.page(), "all");
    for old in [all, back] {
        tv.f.answer(old, 500, Value::Null);
        tv.idle();
    }
    tv.f.answer(fresh, 200, json!({"events":[]}));
    assert_eq!(tv.page()["busy"], false);
}

#[test]
fn selected_profile_changes_before_forget_and_old_reply_cannot_retire_new_work() {
    let mut tv = Tv::new();
    tv.visit("calendar");
    let old = week(&tv, &tv.page(), "all");
    let mut next = viewer();
    next["profileId"] = json!("two");
    tv.f.replace(next);
    tv.visit("calendar");
    let fresh = week(&tv, &tv.page(), "all");
    tv.f.answer(old, 403, Value::Null);
    tv.idle();
    tv.f.answer(fresh, 200, json!({"events":[]}));
    assert_eq!(tv.page()["busy"], false);
    tv.idle();
}
