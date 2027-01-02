use super::*;
use crate::runtime::prefs::style::caption_style;
use crate::runtime::client::fixture::{viewer, Fixture};
use serde_json::json;

fn reply() -> Value {
    json!({"returnValue":true,"category":"caption","method":"getSystemSettings","subscribed":false,
        "settings":{"captionStyle":"manual","captionSize":"large","captionTextColor":"yellow",
          "captionTextOpacity":"transparent","captionBgColor":"black","captionBgOpacity":"translucent",
          "captionEdgeType":"uniform","captionEdgeColor":"white"}})
}

#[test]
fn tv_style_only_overlays_supported_fields_on_a_complete_manual_reply() {
    let patch = caption_style(&reply()).unwrap();
    let mut look = json!({"position":"top", "fontFamily":"serif","textOpacity":75});
    apply_style(&mut look, patch);
    assert_eq!(look, json!({"position":"top","fontFamily":"serif","textOpacity":75,"fontSize":"xlarge",
        "fontColor":"#facc15","backgroundColor":"#000000",
        "backgroundOpacity":60,"backgroundStyle":"box","textOutline":true,
        "textOutlineColor":"#ffffff"}));
}

#[test]
fn tv_style_rejects_denied_partial_unknown_and_automatic() {
    let good = reply();
    for (field, invalid) in [("captionStyle", json!("auto")), ("captionSize", json!(-90)),
        ("captionTextColor", json!("blue\n")), ("captionTextOpacity", json!(400)),
        ("captionBgColor", Value::Null), ("captionBgOpacity", json!("flash")),
        ("captionEdgeType", json!("unknown")), ("captionEdgeColor", json!(false))] {
        let mut bad = good.clone();
        bad["settings"][field] = invalid;
        assert!(caption_style(&bad).is_none(), "{field}");
        bad["settings"].as_object_mut().unwrap().remove(field);
        assert!(caption_style(&bad).is_none(), "{field}");
    }
    for (field, invalid) in [("returnValue", json!(false)), ("returnValue", json!("true")),
        ("category", json!("picture")), ("subscribed", json!(true))] {
        let mut bad = good.clone();
        bad[field] = invalid;
        assert!(caption_style(&bad).is_none(), "{field}");
    }
}

#[test]
fn tv_caption_choice_is_scoped_and_unqualified_ui_never_reads() {
    let f = Fixture::new(viewer());
    let ui = Ui::fixture(&f);
    let first = ui.session().unwrap();
    local::write_device_caption_choice(&mut ui.saved().store.borrow_mut(), &first, true);
    assert!(local::device_caption_choice(&ui.saved().store.borrow(), &first));
    assert!(!ui.follow_tv_caption_style_available());
    assert!(ui.device_caption_style_at_open(&first).is_none());

    let mut other = viewer();
    other["profileId"] = json!("different-profile");
    f.replace(other);
    let second = ui.session().unwrap();
    assert!(!local::device_caption_choice(&ui.saved().store.borrow(), &second));
}

#[test]
fn the_first_film_keeps_the_app_style_when_the_server_answers_first() {
    let now = Instant::now();
    let mut slot = CaptionSnapshot::default();
    let (tx, rx) = mpsc::sync_channel(1);
    slot.pending = Some(PendingStyle { rx, deadline: now + READ_BUDGET });
    let first_film = slot.snapshot();
    assert!(first_film.is_none());
    tx.send((now, caption_style(&reply()))).unwrap();
    // The arriving result changes only the next order's snapshot.
    let second_film = slot.snapshot();
    assert!(first_film.is_none());
    assert_eq!(second_film.unwrap()["fontSize"], "xlarge");
}

#[test]
fn late_or_failed_reads_do_not_supply_a_tv_style_to_the_next_order() {
    let now = Instant::now();
    for (finished, answer) in [
        (now + READ_BUDGET + Duration::from_millis(1), caption_style(&reply())),
        (now, None),
    ] {
        let (tx, rx) = mpsc::sync_channel(1);
        let mut slot = CaptionSnapshot { last: caption_style(&reply()),
            pending: Some(PendingStyle { rx, deadline: now + READ_BUDGET }) };
        assert!(slot.snapshot().is_some(), "refreshing retains the last complete style");
        tx.send((finished, answer)).unwrap();
        assert!(slot.snapshot().is_none());
    }
}

#[test]
fn the_memory_snapshot_is_retired_when_the_viewer_changes() {
    let f = Fixture::new(viewer());
    let first = f.client.session().unwrap();
    let mut cache = CaptionCache::default();
    cache.scope(&first, true).unwrap().last = caption_style(&reply());
    let mut other = viewer();
    other["profileId"] = json!("another-profile");
    f.replace(other);
    let second = f.client.session().unwrap();
    assert!(cache.scope(&second, true).unwrap().snapshot().is_none());
    assert!(cache.scope(&first, false).is_none());
}
