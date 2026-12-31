//! Catalog contract examples shared with the page tests. No network or disk.
use super::{browse::*, dates::*, episodes::*, home::*, layout::*, metadata::*, pick::*, *};
use crate::store::Store;
use std::collections::HashSet;

fn viewer(profile: &str) -> Value {
    json!({"serverUrl":"https://example.invalid", "userId":"person", "profileId":profile})
}

fn movie(id: &str, minutes: u32) -> Value {
    json!({"Id":id, "Name":id, "RuntimeMinutes":minutes, "Type":"Movie", "Genres":["Drama"]})
}

fn rail(id: &str) -> Value { json!({"id":id, "title":id, "items":[movie(id, 90)]}) }

fn settings_reply(ids: &[&str]) -> Value {
    let items: Vec<_> = ids.iter().enumerate().map(|(i, id)| json!({"id":id, "position":i})).collect();
    json!({"items":items})
}

fn scoped(reply: &Value) -> Value {
    layout(&json!({"scoped_override_replace":true}), reply).unwrap()
}

#[test]
fn searches_preserve_scope_filter_and_capacity() {
    let mut store = Store::default();
    let who = viewer("one");
    let other = viewer("two");
    let mut different = viewer("one");
    different["userId"] = json!("person2");
    let key = "luge-recent-searches-v1|https://example.invalid|person|one";
    store.set(key.into(), r#"[false,"","  ","See","New","Seeds",null]"#.into());
    assert_eq!(recent_searches(&store, &who), ["See", "New", "Seeds"]);
    assert_eq!(remember_search(&mut store, &who, " SEEDS ", Some("see")), ["SEEDS", "New"]);
    assert_eq!(store.get(key).unwrap(), r#"["SEEDS","New"]"#);
    assert_eq!(remember_search(&mut store, &who, "zero", Some("new")), ["zero", "SEEDS", "New"]);
    assert!(remember_search(&mut store, &viewer(""), "never", None).is_empty());
    remember_search(&mut store, &other, "News", None);
    remember_search(&mut store, &different, "Other account", None);
    for n in 0..10 { remember_search(&mut store, &who, &n.to_string(), None); }
    assert_eq!(recent_searches(&store, &who), ["9", "8", "7", "6", "5", "4", "3", "2"]);
    forget_recent_searches(&mut store, text(&who["serverUrl"]), "person", Some("one"));
    assert!(recent_searches(&store, &who).is_empty());
    assert_eq!(recent_searches(&store, &other), ["News"]);
    forget_recent_searches(&mut store, text(&who["serverUrl"]), "person", None);
    assert!(recent_searches(&store, &other).is_empty());
    assert_eq!(recent_searches(&store, &different), ["Other account"]);
}

#[test]
fn browse_preference_keys_preserve_types_and_explicit_false() {
    let mut store = Store::default();
    let key = browse_prefs_key(&viewer("one"), "14", Some("Series")).unwrap();
    assert_eq!(key, "silo.browsePrefs.https://example.invalid.one.14.type-series");
    assert!(browse_prefs_key(&viewer(""), "", None).is_none());
    let state = json!({"sort":"title", "filters":{"genre":["Drama"], "bad":[1]}, "order":"desc", "matchAll":false});
    write_browse_prefs(&mut store, Some(&key), &state);
    assert_eq!(read_browse_prefs(&store, Some(&key)).unwrap(),
        json!({"sort":"title", "filters":{"genre":["Drama"]}, "order":"desc", "matchAll":false}));
    write_preserve(&mut store, Some(&key), false);
    write_browse_prefs(&mut store, Some(&key), &state);
    assert!(read_browse_prefs(&store, Some(&key)).is_none());
    write_preserve(&mut store, Some(&key), true);
    assert!(store.get(&format!("{key}.state")).is_none());
    store.set(format!("{key}.state"), r#"{"sort":"","order":"wrong","matchAll":null}"#.into());
    assert_eq!(read_browse_prefs(&store, Some(&key)), Some(json!({
        "sort":"", "order":"asc", "matchAll":true, "filters":{}
    })));
    assert!(!show_missing_episodes(&store));
    set_show_missing_episodes(&mut store, true);
    assert_eq!(store.get("luge-show-missing-episodes-v1").as_deref(), Some("1"));
    assert!(show_missing_episodes(&store));
    set_show_missing_episodes(&mut store, false);
    assert!(!show_missing_episodes(&store));
    assert!(audiobooks_shown(&store));
    store.set("silo-webos-local-settings".into(), r#"{"nav.show_audiobooks":false}"#.into());
    let video = json!({"type":"Video"});
    let books = json!({"type":"Audio_Books"});
    assert_eq!(menu_libraries(&[books, video.clone()], audiobooks_shown(&store)), vec![video]);
}

#[test]
fn mixed_library_preserves_selected_sort_after_capability_change() {
    let options = json!({"includePersonalized":false, "keep":"rating_rt_critic"});
    let has = |side: &str, field: &str| sort_options(sort_relevance(&["mixed"], side), &options)
        .iter().any(|f| f["id"] == field);
    assert!(has("Series", "latest_episode_added"));
    assert!(!has("Movie", "latest_episode_added"));
    assert!(has("", "rating_rt_critic"));
    assert!(!has("", "rating_rt_audience"));
    assert!(!has("", "progress"));
    assert_eq!(sort_relevance(&["audio-book", "tv"], "movie"), "any");
    assert_eq!(sort_direction_label("runtime", "asc"), "Shortest");
    assert_eq!(sort_direction_label("collection", "desc"), "Default");
    assert!(is_tv_hidden_media_type(" eBOOKs "));
    assert!(!is_tv_hidden_media_type("audiobooks"));
}

#[test]
fn hiding_one_section_preserves_hidden_recipes_and_null_positions() {
    let settings = settings_reply(&["movies", "series"]);
    let raw = json!({"items":[
        {"section_id":"series", "title":"Series", "config":{"tags":["A"]}, "position":null, "updated_at":"old"},
        {"section_id":"old", "removed":true, "created_at":"old"}
    ]});
    for scoped in [false, true] {
        let layout = layout(&json!({"scoped_override_replace":scoped}), &settings).unwrap();
        let change = Change::Save(json!({"hidden":{"movies":true}}));
        let plan = plan(&viewer("one"), Scope::Home, &layout, change, &settings, &raw, || "new".into()).unwrap();
        let record = json!({"section_id":"movies", "id":"new", "hidden":true});
        let expected = if scoped {
            json!({"listed_ids":["movies"], "overrides":[record]})
        } else {
            json!({"overrides":[
                {"section_id":"series", "title":"Series", "config":{"tags":["A"]}, "position":null},
                {"section_id":"old", "removed":true}, record
            ]})
        };
        assert_eq!(plan.body.unwrap(), expected);
    }
    assert_eq!(Scope::Home.path(false), "/profile/sections?scope=home");
    assert_eq!(Scope::Library(0).path(true), "/profile/sections/settings?scope=library&library_id=0");
    assert!(Scope::Home.local_fallback(404));
    assert!(!Scope::Library(0).local_fallback(404));
    assert!(super::layout::settings(&json!({"items":[{}]})).is_err());
}

#[test]
fn custom_reorder_rejects_split_reads_movement_and_missing_targets() {
    let mut reply = settings_reply(&["a", "b", "c"]);
    reply["items"][1]["is_custom"] = json!(true);
    let original = scoped(&reply);
    let raw = json!({"items":[{"id":"b", "user_title":"Custom", "user_config":{"year":2011}},
                             {"section_id":"a", "id":"A", "title":"New"}]});
    let edit = json!({"order":["c","b","a"], "hidden":{"b":true}});
    let make = |rows: &Value, saved: &Value| plan(&viewer("one"), Scope::Home, &original,
        Change::Save(edit.clone()), rows, saved, || "C".into()).unwrap();
    let good = make(&reply, &raw);
    assert!(good.refresh_custom);
    assert_eq!(good.body.unwrap(), json!({"listed_ids":["c","b","a"], "overrides":[
        {"section_id":"c", "id":"C", "position":0, "hidden":false},
        {"id":"b", "user_title":"Custom", "user_config":{"year":2011}, "position":1, "hidden":true},
        {"section_id":"a", "id":"A", "title":"New", "position":2, "hidden":false}
    ]}));
    let mut moved = reply.clone();
    moved["items"].as_array_mut().unwrap().swap(0, 1);
    assert!(make(&moved, &raw).body.is_none());
    let mut extended = reply.clone();
    extended["items"].as_array_mut().unwrap().push(json!({"id":"d","position":3}));
    assert!(make(&extended, &raw).body.is_none());
    assert!(make(&settings_reply(&["a", "a", "c"]), &raw).body.is_none());
    assert!(make(&settings_reply(&["a", "b", "c"]), &raw).body.is_none());
    assert!(make(&reply, &json!({"items":[{"id":"b", "hidden":true}]})).body.is_none());
    assert!(make(&reply, &json!({"items":[{"id":"b", "position":0}]})).body.is_none());
}

#[test]
fn migration_waits_for_absent_rows_and_confirms_a_lost_reply_once() {
    let mut store = Store::default();
    let mut cache = HomeCache::default();
    let who = viewer("one");
    let key = layout_key(&who);
    assert_eq!(key, r#"luge-home-sections-v2|["https://example.invalid","person","one"]"#);
    let reply = settings_reply(&["a", "new", "b"]);
    let layout = scoped(&reply);
    store.set(key.clone(), "not-json".into());
    assert!(begin_import(&mut store, &who, Scope::Home, &layout).is_none());
    assert_eq!(store.get(&key).as_deref(), Some("not-json"));
    let local = json!({"order":["b","a"], "hidden":["a"]});
    write_local(&mut store, &who, &local);
    assert!(begin_import(&mut store, &who, Scope::Home, &scoped(&settings_reply(&["a"]))).is_none());
    assert!(begin_import(&mut store, &who, Scope::Library(4), &layout).is_none());
    assert_eq!(read_local(&store, &who), local);
    let rails = cache.store(&store, &who, vec![rail("a"), rail("b")], 11);
    assert_eq!(rails, [rail("b")]);
    let attempt = |store: &mut Store| {
        let change = Change::Import(begin_import(store, &who, Scope::Home, &layout).unwrap());
        plan(&who, Scope::Home, &layout, change, &reply, &json!({"items":[]}), || "id".into()).unwrap()
    };
    let failed = attempt(&mut store);
    assert_eq!(failed.body.as_ref().unwrap()["listed_ids"], json!(["b","new","a"]));
    assert!(failed.finish(&who, &mut store, &mut cache, Confirmation::LostReply(&reply)).is_none());
    assert_eq!(read_local(&store, &who), local);
    let mut check = settings_reply(&["b","new","a"]);
    check["items"][2]["hidden"] = json!(true);
    let confirmed = attempt(&mut store).finish(&who, &mut store, &mut cache, Confirmation::LostReply(&check)).unwrap();
    assert_eq!(confirmed["outcome"], "saved");
    assert_eq!(confirmed["rows"][0]["id"], "b");
    assert!(store.get(&key).is_none());
    assert!(begin_import(&mut store, &who, Scope::Home, &layout).is_none());
}

#[test]
fn migration_respects_newer_rows_and_only_deletes_the_same_record() {
    let who = viewer("one");
    let mut store = Store::default();
    let mut cache = HomeCache::default();
    let mut reply = settings_reply(&["a","b","c"]);
    reply["items"][0]["hidden"] = json!(true);
    reply["items"][2]["customized"] = json!(true);
    let layout = scoped(&reply);
    let raw = json!({"items":[{"id":"A","section_id":"a","hidden":true,"position":0},
                             {"id":"C","section_id":"c","hidden":false,"title":"Keep"}]});
    let local = json!({"order":["c","a","b"], "hidden":["b","c"]});
    write_local(&mut store, &who, &local);
    let change = Change::Import(begin_import(&mut store, &who, Scope::Home, &layout).unwrap());
    let save = plan(&who, Scope::Home, &layout, change, &reply, &raw, || "B".into()).unwrap();
    assert_eq!(save.body.as_ref().unwrap(), &json!({"listed_ids":["b"],"overrides":[
        {"id":"B","section_id":"b","hidden":true}
    ]}));
    let replacement = json!({"order":[], "hidden":["c"]});
    write_local(&mut store, &who, &replacement);
    let done = save.finish(&who, &mut store, &mut cache, Confirmation::Saved(None)).unwrap();
    assert_eq!(done["rows"][1]["hidden"], true);
    assert_eq!(done["rows"][2]["hidden"], false);
    assert_eq!(read_local(&store, &who), replacement);
    let change = Change::Import(begin_import(&mut store, &who, Scope::Home, &layout).unwrap());
    let skip = plan(&who, Scope::Home, &layout, change, &reply, &raw, || unreachable!()).unwrap();
    assert!(skip.body.is_none());
    let done = skip.finish(&who, &mut store, &mut cache, Confirmation::NoWrite).unwrap();
    assert_eq!(done["outcome"], "already-configured");
    assert!(store.get(&layout_key(&who)).is_none());
}

#[test]
fn home_snapshot_is_for_one_viewer_and_borrowed_sessions_bypass_it() {
    let mut store = Store::default();
    let mut cache = HomeCache::default();
    let who = viewer("one");
    let mut loan = who.clone();
    loan["temporary"] = json!({});
    write_local(&mut store, &who, &json!({"order":["b","a"], "hidden":["c"]}));
    let saved = cache.store(&store, &who, vec![rail("a"),rail("b"),rail("c")], 20);
    assert_eq!(saved, [rail("b"), rail("a")]);
    assert!(cache.cached(&loan).is_none());
    assert!(cache.cached(&viewer("two")).is_none());
    assert_eq!(cache.store(&store, &loan, vec![rail("c")], 21), [rail("c")]);
    cache.outdate(&loan);
    assert_eq!(cache.recent(&who, 600019), Some(saved.as_slice()));
    assert!(cache.recent(&who, 600020).is_none());
    cache.outdate(&who);
    assert!(cache.recent(&who, 25).is_none());
    assert_eq!(cache.cached(&who), Some(saved.as_slice()));
    cache.clear();
    assert!(cache.cached(&who).is_none());
}

#[test]
fn dismissal_rejects_stale_completions_and_preserves_new_progress() {
    let mut history = Dismissals::default();
    let who = viewer("one");
    let item = json!({"Id":"e", "Type":"Episode", "SeriesId":"s", "ProgressUpdatedAt":"2026-01-02"});
    let mut rows = vec![
        json!({"id":"a","sectionType":"continue_watching","items":[item]}),
        json!({"id":"b","sectionType":"Next_Up","items":[{"Id":"other","SeriesId":"s"}]}),
        json!({"id":"c","sectionType":"popular","items":[item]}),
    ];
    let mut cache = HomeCache::default();
    cache.store(&Store::default(), &who, rows.clone(), 0);
    let failed = history.begin(&who, &item).unwrap();
    assert_eq!(failed["surface"], "continue_watching");
    assert_eq!(failed["anchor"], "2026-01-02");
    assert!(history.begin(&who, &item).is_none());
    history.finish(&mut cache, &who, &failed, None);
    let stale = history.begin(&who, &item).unwrap();
    history.clear();
    let action = history.begin(&who, &item).unwrap();
    history.finish(&mut cache, &who, &stale, Some(1.0));
    assert_eq!(cache.cached(&who), Some(rows.as_slice()));
    history.finish(&mut cache, &who, &action, Some(2.0));
    assert_eq!(cache.cached(&who), Some(&rows[2..]));
    assert_eq!(history.without_removed_since(&who, &rows, 2.0), rows[2..]);
    assert_eq!(history.without_removed_since(&who, &rows, 2.1), rows);
    assert_eq!(history.without_removed_since(&viewer("two"), &rows, 0.0), rows);
    rows[0]["items"][0]["ProgressUpdatedAt"] = json!("2026-01-01T22:01:00-02:00");
    assert_eq!(history.without_removed_since(&who, &rows, 0.0).len(), 2);
}

#[test]
fn broadcasts_keep_civil_days_and_use_zone_offsets_when_available() {
    assert_eq!(episode_label("air_date", "2025-02-29", "fallback"), "fallback");
    assert_eq!(episode_label("air_date", "2024-02-29T23:59:00Z", "fallback"), "Feb 29, 2024");
    let schedule = json!({"AirTime":"23:00", "AirTimezone":"America/New_York",
                          "UpcomingEvent":{"AirDate":"2026-01-01"}});
    let offsets = |zone: Option<&str>, _: i64| match zone {
        Some("America/New_York") => Some(-300),
        None => Some(0),
        _ => None,
    };
    assert_eq!(airing_day("2026-01-01", &schedule, &offsets).as_deref(), Some("2026-01-02"));
    assert_eq!(airing_day("2026-01-01", &schedule, &|_, _| None).as_deref(), Some("2026-01-01"));
    assert_eq!(next_airing_day(&schedule, &[json!({"AirDate":"2025-12-01"})], "2026-01-01", &offsets)
        .as_deref(), Some("2026-01-02"));
    assert_eq!(next_episode_text("2026-01-02", "2026-01-01"), "Next episode tomorrow");
    assert_eq!(next_episode_text("2026-01-03", "2026-01-01"), "Next episode Saturday");
    assert_eq!(next_episode_text("2026-01-08", "2026-01-01"), "Next episode Jan 8, 2026");
    assert_eq!(next_episode_text("2026-01-01", "2026-01-02"), "");
    assert_eq!(airing_seasons(&[json!({"IndexNumber":0}), json!({"ParentIndexNumber":1})], 0).len(), 1);
}

#[test]
fn upcoming_gaps_survive_and_only_long_missing_runs_fold() {
    let mut absent: Vec<_> = (1..=9).map(|n| {
        let date = if n == 5 { "2026-01-02" } else { "2025-10-01" };
        json!({"Id":n.to_string(), "IndexNumber":n, "AirDate":date})
    }).collect();
    absent.push(absent[0].clone());
    let rows = [json!({"Id":"7", "IndexNumber":7})];
    let entries = |show, open| season_rail(&rows, &absent, "2026-01-02", &open, show);
    let keys = |items: Vec<Value>| items.into_iter().map(|e| text(&e["key"]).to_owned()).collect::<Vec<_>>();
    assert_eq!(keys(entries(false, HashSet::new())), ["5", "7"]);
    assert_eq!(keys(entries(true, HashSet::new())), ["gap-run:1", "5", "6", "7", "8", "9"]);
    let expanded = entries(true, HashSet::from(["gap-run:1".to_owned()]));
    assert_eq!(expanded[0]["atEnd"], false);
    assert_eq!(expanded[5]["key"], "gap-run:1:end");
    assert_eq!(expanded[5]["atEnd"], true);
    assert_eq!(expanded[6]["gap"]["kind"], "upcoming");
}

#[test]
fn navigation_uses_coordinates_but_continuation_follows_the_rail() {
    let mut rows = vec![
        json!({"Id":"a","ParentIndexNumber":2,"IndexNumber":1,"IndexNumberEnd":2,"SpannedEpisodes":[{"Id":"b"}]}),
        json!({"Id":"c","ParentIndexNumber":2,"IndexNumber":3}),
        json!({"Id":"x","ParentIndexNumber":3,"IndexNumber":1}),
    ];
    assert_eq!(range_suffix(&rows[0], 2), "–E02");
    assert_eq!(offered_episode(&rows, None, Some("b")), Some(&rows[0]));
    rows[0] = apply_watched_state(&rows[0], true);
    assert_eq!(offered_episode(&rows, None, Some("b")), Some(&rows[1]));
    let reversed = [rows[1].clone(), rows[0].clone()];
    assert_eq!(next_episode_after(&reversed, 2, 1), Some(&rows[1]));
    assert_eq!(next_episode_after(&rows, 2, 1), Some(&rows[1]));
    assert_eq!(previous_episode_before(&rows, 3), Some(&rows[0]));
    assert_eq!(first_episode_of_season(&rows), Some(&rows[0]));
    assert_eq!(last_episode_of_season(&rows), Some(&rows[1]));
    assert!(series_started(&rows));
    let seasons = [
        json!({"IndexNumber":1, "EpisodeCount":0, "SeasonProgress":{"inProgress":1}}),
        json!({"IndexNumber":0, "EpisodeCount":4}),
        json!({"IndexNumber":2, "EpisodeCount":3}),
    ];
    assert_eq!(resume_season(&seasons), Some(&seasons[2]));
    assert_eq!(resume_season(&seasons[..1]), Some(&seasons[0]));
}

#[test]
fn missing_title_fields_null_and_zero_have_distinct_meanings() {
    let card = json!({"Id":"m","LibraryId":"4","RunTimeTicks":1000000000,"LogoUrl":"old",
        "UserData":{"PlaybackPositionTicks":550000000,"Played":false,"InWatchlist":true}});
    let merged = with_title_read(&card, &json!({"LogoUrl":null,"UserData":{"IsFavorite":true}}));
    assert_eq!(merged["LibraryId"], "4");
    assert_eq!(merged.get("LogoUrl"), Some(&Value::Null));
    assert_eq!(merged.get("PosterUrl"), None);
    assert_eq!(resume_position(&merged), 55.0);
    let restart = with_title_read(&merged, &json!({"UserData":{"PlaybackPositionTicks":0}}));
    assert_eq!(resume_position(&restart), 0.0);
    assert_eq!(restart["UserData"]["IsFavorite"], true);
    let current = apply_resume_state(&restart, 33.25);
    assert_eq!(resume_position(&current), 33.25);
    assert_eq!(current["UserData"]["PlayedPercentage"], 33.25);
    let watched = apply_watched_state(&current, true);
    assert_eq!(resume_position(&watched), 0.0);
    assert_eq!(watched["UserData"]["InWatchlist"], true);
    assert!(!is_resumable(30.0, 100.0));
    assert!(!is_resumable(95.0, 100.0));
    assert_eq!(remaining_label(crate::localize::Language::resolve_for_test("en"), 3599.8), "1h 0m left");
}

#[test]
fn remaining_time_formats_units_and_keeps_each_duration_field_once() {
    for language in crate::localize::available_for_test() {
        for (seconds, fields) in [(12., &["12"][..]),(1380., &["23"][..]),(14820., &["4","7"][..])] {
            let label = remaining_label(language, seconds);
            assert!(!label.contains(['{','}']), "{label}");
            for n in fields { assert_eq!(label.matches(*n).count(), 1, "{label}"); }
        }
    }
    let ja = crate::localize::Language::resolve_for_test("ja");
    assert_eq!(remaining_label(ja, 3599.8), "残り1時間0分");
    assert_eq!(remaining_label(ja, 12.0), "残り12秒");
}

#[test]
fn metadata_keeps_scores_credits_and_spoiler_provenance() {
    let cast = ["A","B","C","D"].map(|name| json!({"name":name}));
    assert_eq!(series_credit(false, &cast), "Starring A, B, C");
    assert_eq!(series_credit(true, &cast), "");
    assert_eq!(series_credit(false, &[]), "");
    let mut episode = json!({"Type":"Episode", "IndexNumber":3, "ParentIndexNumber":0,
        "IndexNumberEnd":4, "SpannedEpisodes":[{"Id":"e4"}], "RuntimeMinutes":81,
        "ImdbRating":7.5, "TmdbRating":8.25, "Ratings":[]});
    let facts = series_episode_facts(&episode);
    assert_eq!(facts["facts"], json!(["1h 21m", "2 episodes"]));
    assert_eq!(facts["sources"], json!(["Specials", "Episodes 3–4"]));
    assert_eq!(facts["ratings"], json!([]));
    let rating = home_rating(&episode).unwrap();
    assert!(is_tmdb(&rating));
    assert_eq!(rating["display"], "8.3");
    assert_eq!(order_picture(&episode, &json!({})), Some(""));
    assert_eq!(order_picture(&episode, &json!({"backdrop":"safe"})), Some("safe"));
    episode["BackdropIsEpisodeStill"] = json!(false);
    assert_eq!(order_picture(&episode, &json!({})), None);
    episode["EpisodeLabels"] = json!("air_date");
    episode["AirDate"] = json!("2024-02-29T22:00:00Z");
    assert_eq!(title_facts(&episode, None, false)["sources"], json!(["Specials"]));
    let crew = ["Director","Writer","Screenplay"].map(|role| json!({"role":role, "name":"Alex"}));
    let credits = facts_for(Some(&json!({"crew":crew})), vec![]);
    let writers = credits.iter().find(|row| row["label"] == "Writers").unwrap();
    assert_eq!(writers["value"], "Alex");
}

#[test]
fn person_ages_require_complete_dates_and_controls_require_seven_titles() {
    let today = calendar_day("2026-01-01").unwrap();
    assert_eq!(person_facts(&json!({"birthDate":"2024-01-02"}), today), ["Born Jan 2, 2024", "1 year old"]);
    assert_eq!(person_facts(&json!({"birthDate":"1940","deathDate":"1992"}), today), ["Born 1940","Died 1992"]);
    let mut films = vec![movie("m", 90); 6];
    assert_eq!(filmography_controls(&count_filmography(&films))["sort"], false);
    films.push(json!({"Type":"Series"}));
    assert_eq!(filmography_controls(&count_filmography(&films)), json!({"sort":true,"types":["movie","series"]}));
}

fn read(fill: Fill) -> Query {
    let Fill::Read(query) = fill else { panic!("expected a new page") };
    query
}

fn reply(items: Vec<Value>, more: bool) -> Option<PickPage> {
    Some(PickPage { items, more, personal: true })
}

fn current(visit: &PickVisit) -> &str {
    text(&visit.current().unwrap().candidate.item["Id"])
}

#[test]
fn pick_shares_reads_and_keeps_history_across_strict_length_changes() {
    let mut visit = PickVisit::new("one".into(), 0);
    let query = read(visit.start());
    assert!(matches!(visit.start(), Fill::Pending));
    let series = json!({"Id":"c","Type":"Series","RuntimeMinutes":45});
    assert!(fits_length(&json!({"Type":"Series"}), "any"));
    for (mode, minutes) in [("short",105), ("medium",135)] {
        assert!(fits_length(&movie("m", minutes - 1), mode));
        assert!(!fits_length(&movie("m", minutes), mode));
        assert!(!fits_length(&series, mode));
    }
    visit.complete(query, reply(vec![movie("a",105),movie("b",104),series], true), 1);
    visit.choose_length("short");
    assert_eq!(visit.moods, ["Drama"]);
    visit.show_suggestions(None);
    visit.take();
    assert_eq!(current(&visit), "b");
    let next = read(visit.fill(3, None));
    visit.complete(next, reply(vec![movie("a",105)], true), 2);
    assert!(matches!(visit.fill(3, None), Fill::Ready));
    visit.choose_length("any");
    visit.show_suggestions(None);
    visit.take();
    assert_eq!(current(&visit), "a");
    assert!(visit.previous());
    assert_eq!(visit.current().unwrap().answers["length"], "short");
    visit.take();
    assert_eq!(current(&visit), "a");
    visit.take();
    assert_eq!(current(&visit), "c");
    assert!(visit.take().is_none());
    assert!(visit.shown_any(None));
}

#[test]
fn pick_previous_and_back_win_over_a_pending_suggestion() {
    for previous in [true, false] {
        let mut visit = PickVisit::new("one".into(), 0);
        let first = read(visit.start());
        visit.complete(first, reply(vec![movie("a",90), movie("b",90)], true), 1);
        visit.show_suggestions(None);
        let (done, prefetch) = visit.advance(2);
        assert!(done);
        let pending = read(prefetch);
        assert!(visit.advance(3).0);
        assert_eq!(current(&visit), "b");
        assert!(!visit.advance(4).0);
        if previous { assert!(visit.previous()); } else { visit.back_to_questions(); }
        visit.complete(pending, reply(vec![movie("c",90)], false), 5);
        if previous {
            assert_eq!(current(&visit), "a");
            visit.advance(6);
            assert_eq!(current(&visit), "b");
        } else {
            assert_eq!(visit.step, "length");
            assert!(visit.current().is_none());
            visit.show_suggestions(None);
        }
        visit.advance(7);
        assert_eq!(current(&visit), "c");
    }
}

#[test]
fn pick_expiry_and_profile_switch_discard_old_replies_and_keep_used_art_separate() {
    let mut visits = Visits::default();
    let visit = visits.visit(&viewer("one"), 0);
    let expired = read(visit.start());
    assert!(visit.refresh_if_stale(1_200_000));
    let new = read(visit.start());
    assert!(!visit.complete(expired, reply(vec![movie("old",90)], false), 1_200_001));
    assert!(visit.after().is_none());
    visit.complete(new, reply(vec![movie("new",90), movie("unseen",90)], false), 1_200_002);
    visit.take();
    assert_eq!(current(visit), "new");
    assert!(visit.refresh_if_stale(2_400_002));
    assert!(visit.current_is_stale(2_400_002));
    assert!(visit.after().is_none());
    visit.update_shown(&json!({"Id":"new","PosterUrl":"fresh","LogoUrl":null,"Name":"ignored"}), 2_400_003);
    let item = &visit.current().unwrap().candidate.item;
    assert_eq!(item["PosterUrl"], "fresh");
    assert!(item.get("LogoUrl").is_none());
    assert_eq!(item["Name"], "new");
    let old = read(visit.start());
    let other = visits.visit(&viewer("two"), 2_400_004);
    assert!(other.current().is_none());
    assert_eq!(other.step, "length");
    assert!(!other.complete(old, reply(vec![movie("left",90)], false), 2_400_005));
}

#[test]
fn discover_requests_keep_repeated_exclusions_and_stop_on_server_limit() {
    let mut visit = PickVisit::new("one".into(), 0);
    let first = read(visit.start());
    let cards = ["a/b", "b+c"].map(|id| json!({"Id":id, "Type":"Movie", "Genres":["Science Fiction"]}));
    visit.complete(first, reply(cards.to_vec(), true), 1);
    visit.show_suggestions(Some("Science Fiction"));
    let query = read(visit.fill(3, None));
    assert_eq!(query.params(), [("mode","discover"), ("limit","20"), ("genres","Science Fiction"),
                                ("exclude_ids","a/b"), ("exclude_ids","b+c")]);
    let result = page(&json!({"has_more":true,"paging_limited":true,"is_cold":false,
        "items":[movie("m",90), {}]}), Value::clone);
    assert!(result.personal);
    assert!(!result.more);
    assert_eq!(result.items.len(), 1);
    visit.complete(query, Some(result), 2);
    assert!(matches!(visit.fill(4, None), Fill::Ready));
}

#[test]
fn pick_offer_retries_transient_failures_and_remembers_refusal_per_profile() {
    let mut offers = Offers::default();
    let who = viewer("one");
    assert!(offers.begin(&viewer("")).is_none());
    for code in [None, Some(401), Some(408), Some(429), Some(503)] {
        let owner = offers.begin(&who).unwrap();
        assert!(offers.begin(&who).is_none());
        offers.finish(owner, code);
    }
    let owner = offers.begin(&who).unwrap();
    offers.finish(owner, Some(404));
    assert!(!offers.offered(&who));
    assert!(offers.begin(&who).is_none());
    let other = viewer("two");
    let owner = offers.begin(&other).unwrap();
    offers.finish(owner, Some(200));
    assert!(offers.offered(&other));
}

#[test]
fn filters_keep_boolean_values_and_separate_facet_groups() {
    for (status, field, value) in [("unwatched", "watched", false), ("watched", "watched", true),
        ("in_progress", "in_progress", true), ("favorited", "favorited", true), ("watchlist", "in_watchlist", true)]
    {
        let groups = query_groups(&json!({"watch_status":[status], "dynamic_range":["hdr", "dolby_vision"]}));
        assert_eq!(groups, vec![
            json!({"match":"any","rules":[{"field":"hdr","op":"is","value":true},
                {"field":"dolby_vision","op":"is","value":true}]}),
            json!({"match":"all","rules":[{"field":field,"op":"is","value":value}]}),
        ]);
    }
}

#[test]
fn copies_keep_result_order_and_library_context_in_both_directions() {
    for ids in [["hd","uhd"],["uhd","hd"]] {
        let mut items = vec![];
        let cards = ids.map(|id| json!({"Id":id, "Name":"Meridian", "Type":"Movie"}));
        append_distinct(&mut items, cards.to_vec());
        append_distinct(&mut items, cards.to_vec());
        assert_eq!(items, cards);
        let mut selected = items[0].clone();
        selected["LibraryId"] = json!("4");
        assert!(!same_library(&selected, &items[0]));
        assert!(!same_library(&items[0], &selected));
        assert!(same_library(&selected, &selected));
        selected["LibraryId"] = Value::Null;
        assert!(!same_library(&items[0], &selected));
    }
}

#[test]
fn conflicting_import_keeps_the_local_record_and_a_library_save_leaves_home_alone() {
    let mut cache = HomeCache::default();
    let mut store = Store::default();
    let who = viewer("one");
    let reply = settings_reply(&["a","b"]);
    let layout = scoped(&reply);
    let local = json!({"order":["b","a"], "hidden":["b"]});
    write_local(&mut store, &who, &local);
    let mut loan = who.clone();
    loan["temporary"] = json!({});
    assert!(begin_import(&mut store, &loan, Scope::Home, &layout).is_none());
    let import = Change::Import(begin_import(&mut store, &who, Scope::Home, &layout).unwrap());
    let changed = plan(&who, Scope::Home, &layout, import, &settings_reply(&["a"]),
                       &json!({"items":[]}), || unreachable!()).unwrap();
    let done = changed.finish(&who, &mut store, &mut cache, Confirmation::NoWrite).unwrap();
    assert_eq!(done["outcome"], "changed-elsewhere");
    assert_eq!(read_local(&store, &who), local);
    let saved = cache.store(&store, &who, vec![rail("a"), rail("b")], 0);
    let edit = Change::Save(json!({"hidden":{"a":true}}));
    let change = plan(&who, Scope::Library(1), &layout, edit, &reply, &json!({"items":[]}), || "A".into()).unwrap();
    let result = change.finish(&who, &mut store, &mut cache, Confirmation::Saved(None)).unwrap();
    assert_eq!(result["rows"][0]["hidden"], true);
    assert_eq!(cache.cached(&who), Some(saved.as_slice()));
}

#[test]
fn pick_exclusion_budget_is_per_genre_and_shared_ids_keep_first_card() {
    let mut visit = PickVisit::new("one".into(), 0);
    let query = read(visit.start());
    let items = (0..160).map(|n| movie(&n.to_string(), 80)).collect();
    visit.complete(query, reply(items, true), 1);
    assert!(matches!(visit.fill(161, None), Fill::Ready));
    visit.show_suggestions(Some("Comedy"));
    let comedy = read(visit.fill(1, None));
    assert_eq!(comedy.params().len(), 3);
    visit.complete(comedy, reply(vec![movie("0", 120)], false), 2);
    assert_eq!(visit.take().unwrap().candidate.item["RuntimeMinutes"], 80);
}

#[test]
fn dismissal_preserves_later_local_progress_for_the_same_card() {
    let target = json!({"Id":"e", "Type":"Episode", "SeriesId":"s",
                        "ProgressUpdatedAt":"2026-01-02T10:00:00"});
    let rows = |stamp: &str| vec![json!({"id":"watch", "sectionType":"continue_watching",
        "items":[{"Id":"e", "Type":"Episode", "SeriesId":"s", "ProgressUpdatedAt":stamp}]})];
    for stamp in ["2026-01-02T11:00:00", "2026-01-02T10:00:00.001", "2026-01-02T10:01"] {
        let newer = rows(stamp);
        assert_eq!(without_removed(&newer, &[&target]), newer, "{stamp}");
    }
    for stamp in ["2026-01-02T09:59:59", "2026-01-02T10:00:00", "2026-01-02T10:00:00.0009", "invalid"] {
        assert!(without_removed(&rows(stamp), &[&target]).is_empty(), "{stamp}");
    }
}

#[test]
fn progress_uses_local_wall_time_but_keeps_date_only_and_explicit_offsets_absolute() {
    // Derive winter and summer wall times from the host without changing process TZ.
    for utc in ["2026-01-02T12:00:00Z", "2026-07-02T12:00:00Z"] {
        let at = timestamp_ms(utc).unwrap();
        let seconds = libc::time_t::try_from(at / 1000).unwrap();
        // SAFETY: localtime_r writes to the supplied tm and both pointers are valid.
        let local = unsafe {
            let mut tm: libc::tm = std::mem::zeroed();
            assert!(!libc::localtime_r(&seconds, &mut tm).is_null());
            tm
        };
        let wall = format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.123",
            local.tm_year + 1900, local.tm_mon + 1, local.tm_mday,
            local.tm_hour, local.tm_min, local.tm_sec);
        assert_eq!(timestamp_ms(&wall), Some(at + 123));
    }
    assert_eq!(timestamp_ms("2026-01-02"), timestamp_ms("2026-01-02T00:00:00Z"));
    assert_eq!(timestamp_ms("2026-01-02T11:00:00+01:00"), timestamp_ms("2026-01-02T10:00:00Z"));
}

#[test]
fn pick_late_completion_cannot_reopen_or_replace_a_new_visit_by_the_same_viewer() {
    let mut visits = Visits::default();
    let who = viewer("one");
    let abandoned = read(visits.visit(&who, 0).start());
    visits.end();
    assert!(!visits.complete(abandoned, reply(vec![movie("old", 90)], false), 1));
    let stale = read(visits.visit(&who, 2).start());
    visits.end();
    let fresh = read(visits.visit(&who, 3).start());
    assert!(!visits.complete(stale, reply(vec![movie("stale", 90)], false), 4));
    assert!(visits.complete(fresh, reply(vec![movie("fresh", 90)], false), 5));
    let visit = visits.visit(&who, 6);
    assert!(visit.current().is_none());
    assert_eq!(visit.after().unwrap().item["Id"], "fresh");
}

#[test]
fn end_of_day_rolls_before_local_or_explicit_zone_conversion() {
    for (end, next) in [
        ("2026-01-02T24:00", "2026-01-03T00:00:00"),
        ("2026-01-02T24:00:00.00000", "2026-01-03T00:00:00"),
        ("2024-02-29T24:00Z", "2024-03-01T00:00:00Z"),
        ("2026-12-31T24:00:00+02:30", "2026-12-31T21:30:00Z"),
        ("2026-03-29T24:00:00.0-0330", "2026-03-30T03:30:00Z"),
    ] {
        assert_eq!(timestamp_ms(end), Some(timestamp_ms(next).unwrap()), "{end}");
    }
    let target = json!({"Id":"m","ProgressUpdatedAt":"2026-01-02T23:59:59"});
    let rails = vec![json!({"sectionType":"in_progress","items":[
        {"Id":"m","ProgressUpdatedAt":"2026-01-02T24:00"}
    ]})];
    assert_eq!(without_removed(&rails, &[&target]), rails);
    for invalid in ["24", "24:01", "24:00:01Z", "24:00.0", "24:00:00.",
                    "24:00:00.0001", "24:00:00.001+01:00", "24:00+25:00", "24:00:00+010"] {
        assert_eq!(timestamp_ms(&format!("2026-01-02T{invalid}")), None, "{invalid}");
    }
}

#[test]
fn returning_sections_import_only_the_unconfigured_row_after_an_intervening_save() {
    let who = viewer("one");
    let mut store = Store::default();
    let mut cache = HomeCache::default();
    let local = json!({"order":[],"hidden":["b","c"]});
    write_local(&mut store, &who, &local);
    let first = settings_reply(&["a"]);
    let original = scoped(&first);
    assert!(begin_import(&mut store, &who, Scope::Home, &original).is_none());
    let edit = Change::Save(json!({"hidden":{"a":true}}));
    let save = plan(&who, Scope::Home, &original, edit, &first, &json!({"items":[]}), || "A".into()).unwrap();
    let mut raw = save.body.as_ref().unwrap()["overrides"].as_array().unwrap().clone();
    assert_eq!(raw[0]["section_id"], "a");
    save.finish(&who, &mut store, &mut cache, Confirmation::Saved(None)).unwrap();
    assert_eq!(read_local(&store, &who), local);

    let mut fresh = settings_reply(&["a","b","c"]);
    fresh["items"][0]["hidden"] = true.into();
    fresh["items"][2]["customized"] = true.into();
    raw.push(json!({"id":"C","section_id":"c","hidden":false,"title":"Keep"}));
    let current = scoped(&fresh);
    let import = begin_import(&mut store, &who, Scope::Home, &current).unwrap();
    let update = plan(&who, Scope::Home, &current, Change::Import(import),
        &fresh, &json!({"items":raw}), || "B".into()).unwrap();
    assert_eq!(update.body.as_ref().unwrap(), &json!({"listed_ids":["b"],"overrides":[
        {"id":"B","section_id":"b","hidden":true}
    ]}));
    let done = update.finish(&who, &mut store, &mut cache, Confirmation::Saved(None)).unwrap();
    let hidden: Vec<_> = list(&done["rows"]).iter().map(|r| r["hidden"].as_bool().unwrap()).collect();
    assert_eq!(hidden, [true, true, false]);
    assert!(store.get(&layout_key(&who)).is_none());
}

#[test]
fn unwatch_clears_a_rewatch_even_when_the_next_read_omits_position() {
    let item = json!({"Id":"m","Type":"Movie","LibraryId":"4","RunTimeTicks":9000000000_i64,
        "UserData":{"PlaybackPositionTicks":640000000,"PlayedPercentage":7,"Played":true,
            "IsFavorite":true,"InWatchlist":true}});
    let cleared = apply_watched_state(&item, false);
    assert_eq!(cleared["UserData"], json!({"PlaybackPositionTicks":0,"PlayedPercentage":0,
        "Played":false,"IsFavorite":true,"InWatchlist":true}));
    let fresh = with_title_read(&cleared, &json!({"UserData":{"Played":false}}));
    assert_eq!(fresh["LibraryId"], "4");
    assert_eq!(resume_position(&fresh), 0.0);
    assert!(!is_in_progress(&fresh));
    assert_eq!(resume_position(&item), 64.0);
}

#[test]
fn local_layout_keys_do_not_claim_an_ambiguous_prior_account() {
    let mut store = Store::default();
    let local = json!({"order":["b","a"],"hidden":["b"]});
    let empty = json!({"order":[],"hidden":[]});
    for profile in ["one", "", "a.|b"] {
        let who = viewer(profile);
        let mut other = who.clone();
        other["userId"] = json!("person.|two");
        let old = format!("silo-webos-home-sections.https://example.invalid.{profile}");
        store.set(old.clone(), local.to_string());
        assert_eq!(read_local(&store, &who), empty);
        assert!(begin_import(&mut store, &who, Scope::Home, &scoped(&settings_reply(&["a","b"]))).is_none());
        write_local(&mut store, &who, &local);
        assert_eq!(read_local(&store, &other), empty);
        write_local(&mut store, &other, &empty);
        assert_eq!(read_local(&store, &who), local);
        assert_eq!(store.get(&old), Some(local.to_string()));
        let mut loan = who.clone();
        loan["temporary"] = true.into();
        assert_eq!(read_local(&store, &loan), empty);
        write_local(&mut store, &loan, &empty);
        assert_eq!(read_local(&store, &who), local);
    }
    let mut left = viewer("part|profile");
    let mut right = viewer("profile");
    left["userId"] = json!("user");
    right["userId"] = json!("user|part");
    assert_ne!(layout_key(&left), layout_key(&right));
}

#[test]
fn incomplete_import_cannot_replay_confirmed_rank_or_visibility_on_reload() {
    for lost in [false, true] {
        let who = viewer("one");
        let mut store = Store::default();
        let mut cache = HomeCache::default();
        let local = json!({"order":["b","a","missing"],"hidden":["a","missing"]});
        write_local(&mut store, &who, &local);
        let mut before = settings_reply(&["b","a"]);
        before["items"][1]["hidden"] = true.into();
        let current = scoped(&before);
        assert!(begin_import(&mut store, &who, Scope::Home, &current).is_none());
        let raw = json!({"items":[{"id":"A","section_id":"a","hidden":true}]});
        let make = || plan(&who, Scope::Home, &current,
            Change::Save(json!({"order":["a","b"],"hidden":{"a":false}})),
            &before, &raw, || "B".into()).unwrap();
        assert!(make().finish(&who, &mut store, &mut cache, Confirmation::LostReply(&before)).is_none());
        assert_eq!(read_local(&store, &who), local);
        let after = settings_reply(&["a","b"]);
        let confirmation = if lost { Confirmation::LostReply(&after) } else { Confirmation::Saved(None) };
        let done = make().finish(&who, &mut store, &mut cache, confirmation).unwrap();
        assert_eq!(done["outcome"], "saved");
        assert_eq!(read_local(&store, &who), json!({"order":["missing"],"hidden":["missing"]}));
        let mut restarted = HomeCache::default();
        let rows = restarted.store(&store, &who, vec![rail("a"),rail("b"),rail("missing")], 1);
        assert_eq!(rows, [rail("a"),rail("b")]);
        let returned = scoped(&settings_reply(&["a","b","missing"]));
        assert!(begin_import(&mut store, &who, Scope::Home, &returned).is_some());
    }
}

#[test]
fn synced_layout_does_not_retire_a_watch_mark_during_home_refresh() {
    let mut store = Store::default();
    let mut cache = HomeCache::default();
    let who = viewer("one");
    let before = cache.store(&store, &who, vec![rail("a"), rail("b")], 1);
    let mut incoming = before.clone();
    cache.mark(&who, &WatchMark::new(&movie("a", 90), "a", true), Some(9));
    let reply = settings_reply(&["a", "b"]);
    let edit = json!({"order":["b","a"],"hidden":{}});
    let save = plan(&who, Scope::Home, &scoped(&reply), Change::Save(edit), &reply,
        &json!({"items":[]}), || "new".into()).unwrap();
    save.finish(&who, &mut store, &mut cache, Confirmation::Saved(None)).unwrap();
    assert_eq!(cache.cached(&who).unwrap()[0]["id"], "b");
    cache.reconcile_mark(&who, 9, &before, &mut incoming);
    assert!(is_watched(&incoming[0]["items"][0]));
}

#[test]
fn home_followup_layout_keeps_independent_marks_but_retires_conflicts_and_old_profiles() {
    let owner = viewer("first");
    let other = viewer("second");
    let mut store = Store::default();
    let mut cache = HomeCache::default();
    let before = cache.store(&store, &owner, vec![rail("a"), rail("new"), rail("b")], 1);
    let a = WatchMark::new(&before[0]["items"][0], "a", true);
    let b = WatchMark::new(&before[2]["items"][0], "b", true);
    let old_a = cache.prepare_mark(&owner, &a).unwrap();
    let pending_b = cache.prepare_mark(&owner, &b).unwrap();
    assert!(old_a.upgrade().is_some());
    let latest_a = cache.prepare_mark(&owner, &a).unwrap();
    assert!(old_a.upgrade().is_none());
    assert!(cache.prepare_mark(&other, &b).is_none());
    let order = json!({"order":["b","new","a"],"hidden":[]});
    write_local(&mut store, &owner, &order);
    cache.update_local(&owner, &order);
    assert!(pending_b.upgrade().is_some());
    cache.mark(&owner, &b, Some(4));
    assert!(latest_a.upgrade().is_some());
    cache.update_synced(&owner, &[rail("a"), rail("b")]);
    assert_eq!(cache.cached(&owner).unwrap()[1]["id"], "new");
    cache.mark(&owner, &a, Some(4));
    let mut late = before.clone();
    late[2]["items"][0]["Name"] = json!("Fresh");
    cache.reconcile_mark(&owner, 4, &before, &mut late);
    assert_eq!(late[2]["items"][0]["Name"], "Fresh");
    let saved = cache.store(&store, &owner, late, 2);
    assert_eq!(saved[0]["id"], "b");
    assert_eq!(saved[1]["id"], "new");
    assert_eq!(saved[2]["id"], "a");
    assert!(is_watched(&saved[0]["items"][0]) && is_watched(&saved[2]["items"][0]));
    let pending = cache.prepare_mark(&owner, &a).unwrap();
    assert_eq!(cache.store(&store, &other, before.clone(), 3), before);
    assert!(pending.upgrade().is_none());
    assert!(cache.cached(&owner).is_none());
}

#[test]
fn home_followup_series_and_episode_conflict_even_after_layout_hides_the_copy() {
    let owner = viewer("first");
    let mut cache = HomeCache::default();
    let episode = json!({"Id":"e","Type":"Episode","SeriesId":"s"});
    let series = json!({"Id":"s","Type":"Series"});
    let rows = vec![json!({"id":"one","items":[episode,series]}), rail("other")];
    cache.store(&Store::default(), &owner, rows, 1);
    let child = WatchMark::new(&episode, "e", false);
    let parent = WatchMark::new(&series, "s", true);
    let old = cache.prepare_mark(&owner, &parent).unwrap();
    let next = cache.prepare_mark(&owner, &child).unwrap();
    assert!(old.upgrade().is_none());
    cache.update_local(&owner, &json!({"order":[],"hidden":["one"]}));
    assert!(next.upgrade().is_some());
    cache.mark(&owner, &parent, None);
    assert!(next.upgrade().is_none());
}

#[test]
fn home_followup_current_confirmation_keeps_the_earlier_reads_guard() {
    let owner = viewer("first");
    let mut cache = HomeCache::default();
    let before = cache.store(&Store::default(), &owner, vec![rail("a"), rail("b")], 1);
    let mark = |id| WatchMark::new(&movie(id, 90), id, true);
    cache.mark(&owner, &mark("a"), Some(8));
    cache.mark(&owner, &mark("b"), None);
    let mut incoming = before.clone();
    cache.reconcile_mark(&owner, 8, &before, &mut incoming);
    assert!(incoming.iter().all(|row| is_watched(&row["items"][0])));
    let mut newer = before.clone();
    cache.reconcile_mark(&owner, 9, &before, &mut newer);
    assert_eq!(newer, before);
}
