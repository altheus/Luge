use super::*;

fn together() -> Trial {
    let mut t = prepared(json!({"storedSubtitle":downloaded_choice()}), 8,
        json!([pinned_download(0,40),pinned_download(1,41)]));
    start(&mut t, -1);
    assert_eq!(t.order().selected_subtitle.as_deref(), Some("s0"));
    assert_eq!(t.order().secondary_candidates, ["s0", "s1"]);
    assert_eq!(t.order().secondary_subtitle, None);
    t.picture();
    report(&mut t, Some("s0"), Some("s1"));
    t
}

fn report(t: &mut Trial, primary: Option<&str>, second: Option<&str>) {
    t.event(Event::Tracks { order_id: t.order().id.clone(), audio: Some("a0".into()),
        subtitle: primary.map(str::to_owned), secondary_subtitle: second.map(str::to_owned) });
}

fn renew(t: &mut Trial, inventory: Value) {
    t.wants(Want::NewLink, false);
    let req = t.asked("/replan");
    assert!(req["body"].get("secondary_subtitle").is_none());
    let mut reply = response(8, inventory);
    reply["playback_plan"]["session_id"] = "s1".into();
    t.answer(&req, 200, reply);
}

#[test]
fn a_pair_follows_both_exact_ids_and_never_writes_a_primary_preference() {
    let mut t = together();
    let old = t.order().id.clone();
    renew(&mut t, json!([pinned_download(0,41),pinned_download(1,40)]));
    t.dress(1);
    assert_eq!(t.order().selected_subtitle.as_deref(), Some("s1"));
    assert_eq!(t.order().secondary_subtitle.as_deref(), Some("s0"));
    assert!(t.order().subtitle_notice.is_none());
    t.picture();
    t.event(Event::Tracks { order_id: old, audio: None, subtitle: None, secondary_subtitle: None });
    renew(&mut t, json!([pinned_download(0,40),pinned_download(1,41)]));
    t.dress(1);
    assert_eq!(t.order().secondary_subtitle.as_deref(), Some("s1"));
    assert!(!t.pages.iter().any(|p| p["is"] == "subtitle" || p["is"] == "storedLost"));
}

#[test]
fn a_changed_binding_cannot_be_renewed_in_place_or_replace_a_lost_second_copy() {
    let mut t = together();
    let mut fake = pinned_download(1,41);
    fake["url"] = "/stream/s1/subtitles/1.vtt?file_id=8&downloaded_subtitle_id=42".into();
    renew(&mut t, json!([pinned_download(0,40),fake]));
    assert!(!t.player.iter().any(|c| matches!(c, Command::Renew { .. })));
    t.dress(1);
    assert_eq!(t.order().selected_subtitle.as_deref(), Some("s0"));
    assert!(t.order().secondary_subtitle.is_none());
    assert_eq!(t.order().subtitle_notice.as_deref(), Some("Second subtitle unavailable."));
    assert!(t.order().secondary_candidates.is_empty());
    t.picture();
    renew(&mut t, json!([pinned_download(0,41),pinned_download(1,40)]));
    t.dress(1);
    assert!(t.order().secondary_subtitle.is_none() && t.order().subtitle_notice.is_none());
    assert_eq!(t.order().selected_subtitle.as_deref(), Some("s1"));
}

#[test]
fn secondary_off_duplicate_and_unknown_ids_never_auto_select_another_track() {
    for second in [None, Some("s0"), Some("s9"), Some("a1"), Some("s01")] {
        let mut t = together();
        report(&mut t, Some("s0"), second);
        renew(&mut t, json!([pinned_download(0,41),pinned_download(1,40)]));
        t.dress(1);
        assert!(t.order().secondary_subtitle.is_none());
        assert_eq!(t.order().selected_subtitle.as_deref(), Some("s1"));
        assert!(!t.pages.iter().any(|p| p["is"] == "subtitle"));
    }
}

#[test]
fn a_pair_survives_an_in_place_refresh_and_phone_audio_but_never_primary_off() {
    let mut t = together();
    let mut refreshed = pinned_download(1,41);
    refreshed["url"] = "/stream/s1/subtitles/1.vtt?file_id=8&downloaded_subtitle_id=41&st=next".into();
    renew(&mut t, json!([pinned_download(0,40),refreshed]));
    assert!(t.player.iter().any(|c| matches!(c, Command::Renew { subtitles, .. }
        if subtitles["s1"].url.0.ends_with("st=next"))));
    assert_eq!(t.orders(), 1);
    assert_eq!(t.tell(json!({"do":"command","name":"select_audio_track","trackId":1})), Value::Null);
    assert!(matches!(t.player.last(), Some(Command::Tracks { audio:Some(a), subtitle:Some(p), secondary_subtitle:Some(s), .. })
        if a=="a1" && p=="s0" && s=="s1"));
    assert_eq!(t.tell(json!({"do":"command","name":"select_subtitle_track","trackId":-1})), Value::Null);
    assert!(matches!(t.player.last(), Some(Command::Tracks { subtitle:None, secondary_subtitle:None, .. })));
    renew(&mut t, json!([pinned_download(0,41),pinned_download(1,40)]));
    t.dress(1);
    assert!(t.order().selected_subtitle.is_none() && t.order().secondary_subtitle.is_none());
}

#[test]
fn a_second_subtitle_is_scoped_to_the_original_even_if_a_new_copy_reuses_ids() {
    let mut t = together();
    let other = |idx, id| {
        let mut row = pinned_download(idx, id);
        row["url"] = format!("/stream/s2/subtitles/{idx}.vtt?file_id=7&downloaded_subtitle_id={id}").into();
        row
    };
    switch(&mut t, json!([other(0,40),other(1,41)]), 0);
    assert_eq!(t.order().secondary_candidates.len(), 2);
    assert!(t.order().secondary_subtitle.is_none());
}

#[test]
fn secondary_candidates_require_two_unique_file_bound_playable_text_links() {
    let pin = "f".repeat(64);
    let external = json!({"source":"external","combined_index":1,"language":"en","codec":"srt",
        "url":format!("/stream/s1/subtitles/1.srt?file_id=8&original=1&external_subtitle_key={pin}")});
    let valid = json!([pinned_download(0,40),external]);
    let mut t = prepared(json!({}), 8, valid.clone());
    start(&mut t, 0);
    assert_eq!(t.order().secondary_candidates, ["s0","s1"]);
    for (field, value) in [("source",json!("embedded")), ("stored_subtitle_id",json!(43)),
        ("delivery",json!("burn_in_only")), ("unplayable",json!(true)), ("url",json!("/stream/s1/subtitles/1.vtt")),
        ("url",json!(format!("/stream/s1/subtitles/1.ass?file_id=8&external_subtitle_key={pin}"))),
        ("url",json!(format!("/stream/s1/subtitles/1.vtt?file_id=9&external_subtitle_key={pin}")))] {
        let mut changed = valid.clone();
        changed[1][field] = value;
        let mut t = prepared(json!({}), 8, changed);
        start(&mut t, 0);
        assert!(t.order().secondary_candidates.is_empty(), "{field}");
    }
    let mut hidden = pinned_download(2, 40);
    hidden["unplayable"] = true.into();
    let mut t = prepared(json!({}), 8, json!([pinned_download(0,40), external, hidden]));
    start(&mut t, 0);
    assert!(t.order().secondary_candidates.is_empty());
}

#[test]
fn a_manual_download_rejects_another_address_and_recovers_its_original_identity() {
    for fault in ["download", "file", "session", "missing", "ambiguous", "sync"] {
        let mut t = together();
        report(&mut t, Some("s1"), Some("s0"));
        let mut moved = pinned_download(0, 41);
        let mut rows = vec![pinned_download(1,40)];
        match fault {
            "download" => moved["url"] = "/stream/s1/subtitles/0.vtt?file_id=8&downloaded_subtitle_id=42".into(),
            "file" => moved["url"] = "/stream/s1/subtitles/0.vtt?file_id=9&downloaded_subtitle_id=41".into(),
            "session" => moved["url"] = "/stream/s2/subtitles/0.vtt?file_id=8&downloaded_subtitle_id=41".into(),
            "missing" => moved["url"] = "/fr.vtt".into(),
            "ambiguous" => {
                let mut hidden = pinned_download(2, 41);
                hidden["unplayable"] = true.into();
                rows.push(hidden);
            }
            "sync" => moved["sync_key"] = "stored-42".into(),
            _ => unreachable!(),
        }
        rows.insert(0, moved);
        renew(&mut t, Value::Array(rows));
        assert!(!t.player.iter().any(|c| matches!(c, Command::Renew { .. })));
        t.dress(1);
        assert!(t.order().selected_subtitle.is_none(), "{fault}");
        assert!(t.order().secondary_subtitle.is_none(), "{fault}");
        assert!(t.order().subtitle_notice.is_some(), "{fault}");
        t.picture();
        renew(&mut t, json!([pinned_download(0,41),pinned_download(1,40)]));
        t.dress(1);
        assert_eq!(t.order().selected_subtitle.as_deref(), Some("s0"), "{fault}");
        assert!(t.order().secondary_subtitle.is_none());
        assert_eq!(t.pages.iter().filter(|v| v["is"]=="subtitle").count(), 1);
    }
}

// The PGS track is hidden in the menu but still occupies file ordinal zero.
fn mixed_inventory() -> Value {
    json!([
        {"source":"embedded","combined_index":0,"stream_index":4,"codec":"hdmv_pgs_subtitle",
         "track_id":"file:8:subtitle:0","unplayable":true},
        {"source":"embedded","combined_index":1,"stream_index":5,"codec":"subrip",
         "track_id":"file:8:subtitle:1","delivery":"sidecar","language":"en","label":"Orchard"},
        pinned_download(2, 40)
    ])
}

#[test]
fn mixed_primary_reopens_only_with_the_same_decoder_and_separate_text() {
    let mut t = prepared(json!({"subtitleIndex":1}), 8, mixed_inventory());
    start(&mut t, 1);
    assert_eq!(t.order().selected_subtitle.as_deref(), Some("s1"));
    assert_eq!(t.order().secondary_candidates, ["s2"]);
    assert!(t.order().secondary_subtitle.is_none());
    t.picture();
    report(&mut t, Some("s1"), Some("s2"));
    let mut again = mixed_inventory();
    again[2] = pinned_download(3,40);
    renew(&mut t, again);
    t.dress(1);
    assert_eq!(t.order().selected_subtitle.as_deref(), Some("s1"));
    assert_eq!(t.order().secondary_subtitle.as_deref(), Some("s3"));
}

#[test]
fn mixed_primary_keeps_the_file_ordinal_and_separates_file_picks_from_links() {
    use spool_handoff::SubtitleSource;
    let mut t = prepared(json!({"subtitleIndex":1}), 8, mixed_inventory());
    start(&mut t, 1);
    let order = t.order();
    assert_eq!(order.subtitles.len(), 2);
    assert_eq!(order.subtitles[0].id, "s1");
    assert_eq!(order.subtitles[0].source, SubtitleSource::File { ordinal: 1 });
    assert_eq!(order.embedded_primaries.len(), 1);
    assert_eq!(order.embedded_primaries[0].id, "s1");
    assert_eq!(order.embedded_primaries[0].stream_index, 5);
    assert_eq!(order.embedded_secondaries, ["s1"]);
    assert_eq!(order.secondary_candidates, ["s2"]);
}

fn mixed_keys(rows: Value) -> Vec<crate::silo::order::CaptionKey> {
    let reply = response(8, rows);
    let mut plan = reply["playback_plan"].clone();
    plan["session_id"] = "s1".into();
    crate::silo::order::caption_keys(&plan, &json!({"file_id":8}))
}

#[test]
fn mixed_primary_rejects_an_ambiguous_decoder_or_an_unbound_second_track() {
    use crate::silo::order::{candidates, Pair};
    for (field, value) in [
        ("stream_index", json!(4)), ("stream_index", Value::Null), ("stream_index", json!(2147483648u64)),
        ("track_id", json!("file:9:subtitle:1")), ("file_id", json!(9)),
        ("unplayable", json!(true)), ("source", json!("unknown")), ("delivery", json!("burn_in_only")),
        ("codec", json!("ass")), ("codec", json!("pgs")), ("container_track_id", json!("")),
        ("stored_subtitle_id", json!(42)), ("sync_key", json!("stored-40")),
    ] {
        let mut rows = mixed_inventory();
        rows[1][field] = value;
        let keys = mixed_keys(rows);
        let (links, files) = candidates(&keys);
        assert!(links.is_empty() && files.is_empty(), "{field}");
        assert!(Pair::reported(&keys, Some(1), Some("s1"), Some("s2")).is_none(), "{field}");
        assert!(Pair::reported(&keys, Some(2), Some("s2"), Some("s1")).is_none(), "{field}");
    }
    let mut rows = mixed_inventory();
    rows[2]["url"] = "/stream/s1/subtitles/2.vtt?file_id=8&downloaded_subtitle_id=41".into();
    let (links, files) = candidates(&mixed_keys(rows));
    assert!(links.is_empty() && files.is_empty());
}

#[test]
fn mixed_primary_requires_exact_ownership_across_replacement_and_off() {
    use crate::silo::order::Pair;
    let keys = mixed_keys(mixed_inventory());
    let pair = Pair::reported(&keys, Some(1), Some("s1"), Some("s2")).unwrap();
    let reverse = Pair::reported(&keys, Some(2), Some("s2"), Some("s1")).unwrap();
    assert_eq!(reverse.id(), "s1");
    assert!(Pair::reported(&keys, None, None, Some("s2")).is_none());
    assert!(pair.follow(&keys, &keys, None).is_none());
    for variant in ["ordinal", "stream", "container", "other"] {
        let mut rows = mixed_inventory();
        match variant {
            "ordinal" => { rows.as_array_mut().unwrap().remove(0); }
            "stream" => rows[1]["stream_index"] = 9.into(),
            "container" => rows[1]["container_track_id"] = "other".into(),
            "other" => rows[2] = pinned_download(2, 41),
            _ => unreachable!(),
        }
        let next = mixed_keys(rows);
        assert!(pair.follow(&keys, &next, Some(1)).is_none(), "{variant}");
        assert!(reverse.follow(&keys, &next, Some(2)).is_none(), "{variant}");
    }
    let mut rows = mixed_inventory();
    rows.as_array_mut().unwrap().reverse();
    assert_eq!(pair.follow(&keys, &mixed_keys(rows), Some(1)).unwrap().id(), "s2");
}

fn upper_trial(seed: Value, temporary: bool, second: Value) -> Trial {
    let mut t = Trial::new();
    t.open(1, json!({"user":"reader", "temporary":temporary, "upperPrefs":seed,
                     "choices":{"storedSubtitle":downloaded_choice()}}));
    t.server();
    t.watch(1);
    let req = t.asked("/start");
    let mut reply = plan("s1", 8, "/film");
    reply["playback_plan"]["subtitle"] = json!({"inventory":[pinned_download(0,40),second]});
    t.answer(&req, 200, reply);
    start(&mut t, -1);
    t
}

fn look() -> spool_handoff::SecondaryStyle {
    serde_json::from_value(json!({"size":"large","edge":"outline","color":"yellow",
                                 "font":"arimo","background":"off"})).unwrap()
}

fn step(t: &mut Trial, ms: Option<i32>, style: Option<spool_handoff::SecondaryStyle>) {
    t.event(Event::SecondaryAdjustment {
        order_id: t.order().id.clone(), subtitle: "s0".into(), secondary_subtitle: "s1".into(),
        delay_ms: ms, style,
    });
}

fn edits(t: &Trial) -> Vec<&Value> { t.pages.iter().filter(|v| v["is"] == "upperPrefs").collect() }

#[test]
fn upper_settings_follow_verified_download_after_reordering_without_writing_primary() {
    let mut t = upper_trial(json!({}), false, pinned_download(1,41));
    t.picture();
    report(&mut t, Some("s0"), Some("s1"));
    let old = t.order().id.clone();
    let before = t.asks.len();
    step(&mut t, Some(-1500), Some(look()));
    assert_eq!(t.asks.len(), before);
    let edit = edits(&t)[0];
    assert_eq!(edit["n"], 1);
    assert_eq!(edit["delay_ms"], -1500);
    assert_eq!(edit["style"], json!(look()));
    let key = edit["key"].as_str().unwrap().to_owned();
    assert_eq!(key.len(), 64);
    assert!(key.bytes().all(|b| b.is_ascii_hexdigit()));
    renew(&mut t, json!([pinned_download(0,41),pinned_download(1,40)]));
    t.dress(1);
    let settings = t.order().secondary_settings.as_ref().unwrap();
    assert_eq!(settings.offsets_ms.len(), 1);
    assert_eq!(settings.offsets_ms["s0"], -1500);
    assert_eq!(settings.style, Some(look()));
    assert!(!serde_json::to_string(t.order()).unwrap().contains(&key));
    t.picture();
    report(&mut t, Some("s1"), Some("s0"));
    t.event(Event::SecondaryAdjustment { order_id: old, subtitle: "s1".into(),
        secondary_subtitle: "s0".into(), delay_ms: Some(23), style: None });
    assert_eq!(edits(&t).len(), 1);
    assert!(!t.pages.iter().any(|p| p["is"] == "subtitle" || p["is"] == "storedLost"));
}

#[test]
fn upper_settings_appear_on_a_new_play_without_restoring_selection_or_other_offsets() {
    let mut t = upper_trial(json!({}), false, pinned_download(1,41));
    t.picture();
    report(&mut t, Some("s0"), Some("s1"));
    step(&mut t, Some(1200), None);
    let key = edits(&t)[0]["key"].as_str().unwrap().to_owned();
    let seed = json!({"offsets_ms":{(key.clone()):1200,("a".repeat(64)):490},"style":look()});
    let mut later = upper_trial(seed.clone(), false, pinned_download(1,41));
    let settings = later.order().secondary_settings.as_ref().unwrap();
    assert_eq!(later.order().secondary_subtitle, None);
    assert_eq!(settings.offsets_ms.len(), 1);
    assert_eq!(settings.offsets_ms["s1"], 1200);
    later.picture();
    report(&mut later, Some("s0"), Some("s1"));
    step(&mut later, Some(0), None);
    assert_eq!(edits(&later)[0]["key"], key);
    assert!(edits(&later)[0].get("style").is_none());
    renew(&mut later, json!([pinned_download(1,40),pinned_download(0,41)]));
    later.dress(1);
    let reset = later.order().secondary_settings.as_ref().unwrap();
    assert!(reset.offsets_ms.is_empty());
    assert_eq!(reset.style, Some(look()));
    let other = upper_trial(seed.clone(), false, pinned_download(1,42));
    assert!(other.order().secondary_settings.as_ref().unwrap().offsets_ms.is_empty());
    let mut guest = upper_trial(seed, true, pinned_download(1,41));
    assert!(guest.order().secondary_settings.is_none());
    guest.picture();
    report(&mut guest, Some("s0"), Some("s1"));
    step(&mut guest, Some(700), Some(look()));
    assert!(edits(&guest).is_empty());
}

#[test]
fn upper_settings_require_a_live_matching_pair_and_valid_values() {
    let mut t = upper_trial(json!({}), false, pinned_download(1,41));
    report(&mut t, Some("s0"), Some("s1"));
    step(&mut t, Some(1), None);
    t.picture();
    step(&mut t, None, None);
    for ms in [-60001, 60001, i32::MIN] { step(&mut t, Some(ms), Some(look())); }
    for (first, second) in [("s1","s0"),("s00","s1"),("s0","s01"),("s0","s8")] {
        t.event(Event::SecondaryAdjustment { order_id: t.order().id.clone(), subtitle: first.into(),
            secondary_subtitle: second.into(), delay_ms: Some(1), style: None });
    }
    report(&mut t, Some("s0"), None);
    step(&mut t, Some(1), Some(look()));
    report(&mut t, Some("s0"), Some("s1"));
    t.wants(Want::NewLink, false);
    step(&mut t, Some(1), Some(look()));
    assert!(edits(&t).is_empty());
}

#[test]
fn upper_settings_use_the_external_pin_across_a_renewed_signed_link() {
    let row = |pin: char, ticket: &str| {
        let pin = pin.to_string().repeat(64);
        json!({"combined_index":1, "source":"external", "language":"en", "codec":"srt",
            "label":"English", "sync_key":format!("external-{pin}"),
            "url":format!("/stream/s1/subtitles/1.vtt?file_id=8&external_subtitle_key={pin}&st={ticket}")})
    };
    let mut t = upper_trial(json!({}), false, row('a', "first"));
    t.picture();
    report(&mut t, Some("s0"), Some("s1"));
    step(&mut t, Some(400), None);
    let key = edits(&t)[0]["key"].as_str().unwrap().to_owned();
    let seed = json!({"offsets_ms":{(key):400}});
    let again = upper_trial(seed.clone(), false, row('a', "next"));
    assert_eq!(again.order().secondary_settings.as_ref().unwrap().offsets_ms["s1"], 400);
    let other = upper_trial(seed, false, row('b', "next"));
    assert!(other.order().secondary_settings.is_none());
}

fn embedded_copy(index: i64, stream: u32) -> Value {
    json!({"source":"embedded","combined_index":index,"stream_index":stream,"codec":"subrip",
           "track_id":format!("file:8:subtitle:{index}"),"delivery":"sidecar","language":"en",
           "label":"Orchard","container_track_id":format!("mkv-{stream}")})
}

#[test]
fn embedded_upper_needs_distinct_verified_in_file_tracks_even_without_links() {
    use crate::silo::order::Pair;
    let mut inventory = mixed_inventory();
    inventory[2] = embedded_copy(2, 6);
    let mut t = prepared(json!({"subtitleIndex":1}), 8, inventory.clone());
    start(&mut t, 1);
    let order = t.order();
    assert!(order.secondary_candidates.is_empty());
    assert_eq!(order.embedded_secondaries, ["s1", "s2"]);
    assert_eq!(order.embedded_primaries.iter().map(|t| t.stream_index).collect::<Vec<_>>(), [5, 6]);
    assert!(order.secondary_subtitle.is_none());
    let keys = mixed_keys(inventory.clone());
    assert!(Pair::reported(&keys, Some(1), Some("s1"), Some("s1")).is_none());
    assert!(Pair::reported(&keys, Some(1), Some("s1"), Some("s0")).is_none());
    let pair = Pair::reported(&keys, Some(1), Some("s1"), Some("s2")).unwrap();
    let mut next = inventory.clone();
    next[2] = embedded_copy(3, 6);
    let moved = mixed_keys(next);
    assert_eq!(pair.follow(&keys, &moved, Some(1)).unwrap().id(), "s3");
    assert_eq!(pair.with_saved(&keys, &moved, 1).unwrap().id(), "s3");
    assert!(pair.with_saved(&keys, &moved, 3).is_none());
    for (field, value) in [("stream_index", json!(5)), ("track_id", json!("file:8:subtitle:1")),
                            ("delivery", json!("burn_in_only")), ("codec", json!("ass"))] {
        let mut bad = inventory.clone();
        bad[2][field] = value;
        let next = mixed_keys(bad);
        assert!(pair.follow(&keys, &next, Some(1)).is_none(), "{field}");
        assert!(pair.with_saved(&keys, &next, 1).is_none(), "{field}");
        assert_eq!(crate::silo::order::candidates(&next), Default::default(), "{field}");
    }
}

#[test]
fn embedded_upper_persists_delay_for_exact_stream_only_and_never_restores_the_pick() {
    let second = embedded_copy(1, 5);
    let mut t = upper_trial(json!({}), false, second.clone());
    assert_eq!(t.order().secondary_candidates, ["s0"]);
    assert_eq!(t.order().embedded_secondaries, ["s1"]);
    t.picture();
    report(&mut t, Some("s0"), Some("s1"));
    let before = t.asks.len();
    step(&mut t, Some(-1300), Some(look()));
    assert_eq!(t.asks.len(), before);
    let key = edits(&t)[0]["key"].as_str().unwrap();
    let seed = json!({"offsets_ms":{(key):-1300},"style":look()});
    let again = upper_trial(seed.clone(), false, embedded_copy(2, 5));
    let settings = again.order().secondary_settings.as_ref().unwrap();
    assert_eq!(settings.offsets_ms.len(), 1);
    assert_eq!(settings.offsets_ms["s2"], -1300);
    assert!(again.order().secondary_subtitle.is_none());
    assert!(!serde_json::to_string(again.order()).unwrap().contains(key));
    for (field, value) in [("stream_index",json!(6)), ("container_track_id",json!("mkv-other")),
                            ("language",json!("fr")), ("hearing_impaired",json!(true))] {
        let mut different = second.clone();
        different[field] = value;
        let next = upper_trial(seed.clone(), false, different);
        let settings = next.order().secondary_settings.as_ref().unwrap();
        assert_eq!(settings.style, Some(look()));
        assert!(settings.offsets_ms.is_empty(), "{field}");
    }
    let guest = upper_trial(seed, true, second);
    assert!(guest.order().secondary_settings.is_none());
}

#[test]
fn embedded_upper_follows_a_renewal_but_never_another_stream_or_off() {
    let mut t = upper_trial(json!({}), false, embedded_copy(1,5));
    t.picture();
    report(&mut t, Some("s0"), Some("s1"));
    step(&mut t, Some(500), None);
    renew(&mut t, json!([pinned_download(0,40),embedded_copy(2,5)]));
    t.dress(1);
    assert_eq!(t.order().secondary_subtitle.as_deref(), Some("s2"));
    assert_eq!(t.order().secondary_settings.as_ref().unwrap().offsets_ms["s2"], 500);
    t.picture();
    renew(&mut t, json!([pinned_download(0,40),embedded_copy(2,6)]));
    t.dress(1);
    assert_eq!(t.order().selected_subtitle.as_deref(), Some("s0"));
    assert_eq!(t.order().subtitle_notice.as_deref(), Some("Second subtitle unavailable."));
    assert!(t.order().secondary_subtitle.is_none());
    assert!(t.order().secondary_settings.is_none());
    t.picture();
    report(&mut t, Some("s0"), Some("s2"));
    assert_eq!(t.tell(json!({"do":"command","name":"select_subtitle_track","trackId":-1})), Value::Null);
    assert!(matches!(t.player.last(), Some(Command::Tracks { subtitle:None, secondary_subtitle:None, .. })));
}
