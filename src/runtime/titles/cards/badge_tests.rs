use super::*;
use crate::runtime::{client::fixture, library::cards::catalog_card};
use crate::view::Card;

#[test]
fn catalog_resolution_survives_home_and_grid_without_changing_other_fields() {
    let f = fixture::Fixture::new(fixture::viewer());
    let mut cards = Cards::new(&f.client, &f.client.session().unwrap());
    cards.badges.enabled = true;
    let mut item = catalog_card(&json!({
        "content_id":"m", "type":"movie", "title":"Flight", "year":2025,
        "overlay_summary":{"resolution":" 2160P "}, "user_data":{"progress_percent":25}
    }));
    let row = cards.row(&json!({"id":"r","title":"Films","items":[item]}), true).unwrap();
    let home: Card = serde_json::from_value(row["cards"][0].clone()).unwrap();
    assert_eq!(home.media_badge, Some(crate::view::MediaBadges::Single("4K".into())));
    assert_eq!(home.progress, 0.25);
    assert_eq!(home.meta, "Movie · 2025");

    item["UserData"]["Played"] = true.into();
    item["Resolution"] = "1080p".into();
    let mut grid = cards.card(&item, false, false).unwrap();
    let mut current: Card = serde_json::from_value(grid.clone()).unwrap();
    assert!(current.watched);
    assert_eq!(current.media_badge.take(), Some(crate::view::MediaBadges::Single("1080p".into())));
    grid.as_object_mut().unwrap().remove("mediaBadge");
    assert_eq!(current, serde_json::from_value::<Card>(grid).unwrap());
}

#[test]
fn skip_unknown_quality_and_non_title_cards() {
    let f = fixture::Fixture::new(fixture::viewer());
    let mut cards = Cards::new(&f.client, &f.client.session().unwrap());
    cards.badges.enabled = true;
    let mut item = json!({"Id":"m","Name":"4K HDR","Type":"Movie"});
    assert!(cards.card(&item, false, false).unwrap().get("mediaBadge").is_none());
    for bad in [json!(null), json!(" "), json!(2160), json!("4K HDR"), json!("2160p\nDV"), json!({})] {
        item["Resolution"] = bad;
        assert!(cards.card(&item, true, true).unwrap().get("mediaBadge").is_none());
    }
    for mut other in [
        json!({"Id":"request:m","Type":"Movie"}), json!({"Type":"Person"}),
        json!({"Type":"Series","CollectionCard":{}}), json!({"Type":"Movie","BoxSet":{}}),
    ] {
        other["Resolution"] = "UHD".into();
        assert!(cards.card(&other, false, false).unwrap().get("mediaBadge").is_none());
    }
    for (raw, expected) in [("uhd","4K"), ("4320p","8K"), ("720P","720p"), ("1080i","1080i")] {
        assert_eq!(resolution_badge(&json!(raw)), Some(expected));
    }
}

#[test]
fn availability_uses_only_valid_server_counts_and_obeys_profile_visibility() {
    let f = fixture::Fixture::new(fixture::viewer());
    let mut cards = Cards::new(&f.client, &f.client.session().unwrap());
    cards.badges.document = json!({"items":{"availability":{"enabled":true}}});
    for (kind, season, have, total, expected) in [
        ("series", 0, 2, 3, Some("2/3")), ("season", 1, 7, 10, Some("7/10")),
        ("season", 0, 1, 2, None), ("movie", 1, 2, 3, None),
        ("season", 2, 2, 0, None), ("series", 0, 4, 3, None),
    ] {
        let item = catalog_card(&json!({"content_id":"x","type":kind,"season_number":season,
            "availability":{"have":have,"total":total}}));
        cards.badges.enabled = false;
        assert!(cards.card(&item,false,false).unwrap()["mediaBadge"].is_null());
        cards.badges.enabled = true;
        assert_eq!(cards.card(&item,false,false).unwrap()["mediaBadge"].as_str(), expected);
        if kind == "season" { assert_eq!(cards.season_fraction(&item), expected); }
    }
    let missing = catalog_card(&json!({"type":"series","season_count":4,"availability":{"have":2}}));
    assert!(missing.get("Availability").is_none());
}

#[test]
fn ranked_custom_and_technical_badges_follow_profile_order_and_combination_rules() {
    let f = fixture::Fixture::new(fixture::viewer());
    let mut cards = Cards::new(&f.client, &f.client.session().unwrap());
    let item = catalog_card(&json!({"content_id":"m","type":"movie","title":"Film",
        "overlay_summary":{"resolution":"2160p","hdr":"HDR10","audio":"Atmos"},
        "custom_overlays":[{"id":"custom:chart","rank":7},{"id":"custom:other","value":"Other"}]}));
    cards.badges.enabled = true;
    cards.badges.document = json!({"items":{"resolution":{"enabled":false}},"order":["audio","hdr"]});
    cards.badges.definitions = json!([
        {"id":"custom:other","default_enabled":true,"label_mode":"static","sort_order":1},
        {"id":"custom:chart","default_enabled":true,"label_mode":"rank","label":"Chart","sort_order":2}
    ]);
    cards.badges.custom = json!({"order":["custom:chart"],"items":{"custom:chart":{"position":"bottom-left"}}});
    let doc = cards.card(&item,false,false).unwrap();
    let _: Card = serde_json::from_value(doc.clone()).unwrap();
    let rows = doc["mediaBadge"].as_array().unwrap();
    assert_eq!(rows.iter().map(|r| text(&r["label"])).collect::<Vec<_>>(), ["Atmos","HDR10","#7 Chart","Other"]);
    assert_eq!(rows[2]["position"], "bottom-left");
    cards.badges.custom = json!({"items":{"custom:chart":{"enabled":false},"custom:other":{"enabled":false}}});
    cards.badges.document = json!({"items":{"resolution_hdr_audio":{"enabled":true}}});
    assert_eq!(cards.card(&item,false,false).unwrap()["mediaBadge"], "4K HDR Atmos");
}

#[test]
fn profile_badges_keep_style_and_metadata_separate_from_watch_status() {
    let f = fixture::Fixture::new(fixture::viewer());
    let mut cards = Cards::new(&f.client, &f.client.session().unwrap());
    let item = catalog_card(&json!({"content_id":"s","type":"series","title":"The Coast",
        "year":2024,"runtime":55,"networks":["","HBO"],"show_status":"Returning Series",
        "rating_rt_critic":94,"advisory_age":13,"content_rating":"PG-13",
        "user_state":{"watched_count":2,"unplayed_count":3},
        "overlay_summary":{"resolution":"2160p","hdr":"DV","audio":"Atmos","audio_channels":"7.1"}}));
    assert_eq!(cards.card(&item,false,false).unwrap()["mediaBadge"]["remaining"],3);
    assert!(cards.card(&item,true,false).unwrap().get("mediaBadge").is_none());
    cards.badges.enabled = true;
    cards.badges.document = json!({"version":2,"preset":"square","style":{
        "size":0.75,"shape":"pill","fontWeight":"regular","background":"#00000000","uppercase":false},
        "order":["resolution_hdr_audio","audio_channels","show_status","runtime","network","rating_rt","content_rating","advisory_age"],
        "items":{"resolution_hdr_audio":{"enabled":true},"audio_channels":{"enabled":true},
        "show_status":{"enabled":true,"position":"top-right"},"runtime":{"enabled":true},
        "network":{"enabled":true},"rating_rt":{"enabled":true},"advisory_age":{"enabled":true},"content_rating":{"enabled":true}}});
    let doc = cards.card(&item,false,false).unwrap();
    let _: Card = serde_json::from_value(doc.clone()).unwrap();
    let badges = doc["mediaBadge"]["items"].as_array().unwrap();
    assert_eq!(badges.iter().map(|r| text(&r["label"])).collect::<Vec<_>>(),
        ["4K DV Atmos","7.1","Returning","55m","HBO","RT 94%","PG-13","13+"]);
    assert_eq!(badges[0]["style"]["size"],0.75);
    assert_eq!(badges[0]["style"]["background"],"#00000000");
    assert_eq!(badges[2]["position"],"right-edge");
    assert_eq!(badges[4]["position"],"bottom-right");
    assert_eq!(doc["mediaBadge"]["remaining"],3);
}

#[test]
fn compact_format_keeps_raw_image_keys_and_sparse_custom_overrides() {
    let f = fixture::Fixture::new(fixture::viewer());
    let mut cards = Cards::new(&f.client, &f.client.session().unwrap());
    cards.badges.enabled = true;
    cards.badges.images.insert("listed".to_owned(),"local-image".to_owned());
    cards.badges.document = json!({"preset":"minimal","items":{
        "resolution_hdr_audio":{"enabled":true,"valueImages":{"2160p DV HDR10 TrueHD Atmos":"listed"}},
        "rating_tmdb":{"enabled":true}}});
    cards.badges.definitions = json!([{"id":"custom:chart","name":"Rank","label_mode":"rank",
        "label":"Chart","default_enabled":true,"default_accent":"#ffdd00","image":"listed",
        "value_images":{"7":"listed"}}]);
    cards.badges.custom = json!({"items":{"custom:chart":{"image":null,"accentColor":null}}});
    let item = catalog_card(&json!({"content_id":"m","type":"movie","title":"Test","rating_tmdb":7.35,
        "overlay_summary":{"resolution":"2160p","hdr":"DV HDR10","audio":"TrueHD Atmos"},
        "custom_overlays":[{"id":"custom:chart","rank":7}]}));
    let doc = cards.card(&item,false,false).unwrap();
    let rows = doc["mediaBadge"].as_array().unwrap();
    assert_eq!(rows[0]["label"],"4K DV TrueHD Atmos");
    assert_eq!(rows[0]["replacement"],"local-image");
    assert_eq!(rows[0]["second"],"TrueHD Atmos");
    assert_eq!(rows[1]["label"],"TMDB 7.4");
    assert!(rows[2]["image"].is_null() && rows[2]["accentColor"].is_null());
    assert_eq!(rows[2]["replacement"],"local-image");
}
