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
    assert_eq!(home.media_badge.as_deref(), Some("4K"));
    assert_eq!(home.progress, 0.25);
    assert_eq!(home.meta, "Movie · 2025");

    item["UserData"]["Played"] = true.into();
    item["Resolution"] = "1080p".into();
    let mut grid = cards.card(&item, false, false).unwrap();
    let mut current: Card = serde_json::from_value(grid.clone()).unwrap();
    assert!(current.watched);
    assert_eq!(current.media_badge.take().as_deref(), Some("1080p"));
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
