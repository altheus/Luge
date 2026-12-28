//! A phone can suggest a file or explicitly ask for that version.
use super::*;

fn launch(choices: Value, fixed: bool) -> Trial {
    let mut t = Trial::new();
    t.open(1, json!({ "choices": choices }));
    let caps = t.asked("/capabilities");
    let features = if fixed { vec!["fixed_media_file_v1"] } else { Vec::new() };
    t.answer(&caps, 200, json!({ "installation_id": "i", "features": features }));
    t.watch(1);
    t
}

#[test]
fn missing_pinned_files_never_fall_back_to_another_version() {
    for pinned in [json!({"fileId": 99, "pinsVersion": true}), json!({"pinsVersion": true})] {
        let t = launch(pinned, true);
        assert!(t.quiet("/start"));
        assert_eq!(t.orders(), 0);
        assert_eq!(t.over()["how"], "cannot");
    }
    let mut automatic = launch(json!({"fileId": 99}), true);
    let start = automatic.asked("/start");
    assert_eq!(start["body"]["file_id"], "8");
    assert!(start["body"].get("allow_alternate_versions").is_none());
}

#[test]
fn only_servers_advertising_fixed_files_get_the_option() {
    for fixed in [false, true] {
        let mut t = launch(json!({"fileId": 7, "pinsVersion": true}), fixed);
        let start = t.asked("/start");
        assert_eq!(start["body"]["file_id"], "7");
        assert_eq!(start["body"]["allow_alternate_versions"].as_bool(), fixed.then_some(false));
        t.answer(&start, 200, plan("s1", 7, "/f"));
        t.dress(1);
        t.extras(1, json!({}));
        assert_eq!(t.orders(), 1);
    }
}

#[test]
fn an_unconfirmed_pinned_file_is_closed_without_playing_or_recording_a_position() {
    for effective in [Some(8), None] {
        let mut t = launch(json!({"fileId": 7, "pinsVersion": true}), true);
        let start = t.asked("/start");
        let mut answer = plan("s1", 8, "/g");
        if effective.is_none() { answer["playback_plan"].as_object_mut().unwrap().remove("effective_media_file_id"); }
        t.answer(&start, 200, answer);
        let stop = t.asked("/playback/s1");
        assert!(stop["body"].get("position").is_none());
        assert_eq!(t.orders(), 0);
        assert!(t.quiet("/progress") && t.quiet("/start") && t.quiet("/playback/s1"));
    }
}

#[test]
fn a_replan_cannot_switch_the_pinned_version() {
    let mut t = launch(json!({"fileId": 7, "pinsVersion": true}), true);
    let start = t.asked("/start");
    t.answer(&start, 200, plan("s1", 7, "/f"));
    t.dress(1);
    t.extras(1, json!({}));
    t.picture();
    t.wants(Want::NewLink, false);
    let ask = t.asked("/replan");
    t.answer(&ask, 200, plan("s1", 8, "/g"));
    assert_eq!(t.orders(), 1);
    assert!(!t.player.iter().any(|c| matches!(c, Command::Renew { .. })));
    t.asked("/playback/s1");
    assert!(t.quiet("/playback/s1"));
}
