use super::*;

#[test]
fn room_pins_one_paused_timeline_and_only_applied_commands_move_it() {
    let mut t = Trial::new();
    t.open(1, json!({"room":4, "start":43, "explicit":true, "choices":{"fileId":"7","pinsVersion":true},
        "remote":{"attempt":"webos:trial","paused":true}}));
    t.server();
    t.watch(1);
    let ask = t.asked("/start");
    assert_eq!(ask["body"]["file_id"], "7");
    assert_eq!(ask["body"]["allow_alternate_versions"], false);
    assert_eq!(ask["body"]["start_position"].as_f64(), Some(43.0));
    t.answer(&ask, 200, plan("s1", 7, "/file"));
    t.dress(1);
    t.extras(1, json!({}));
    assert!(t.player.iter().any(|c| matches!(c, Command::Pause)));
    t.picture();
    t.progress(43_000, State::Paused);
    let sample = t.tell(json!({"do":"roomSample","n":1}));
    assert_eq!(sample["session"], "s1");
    assert_eq!(sample["ready"], true);
    let order = t.order().id.clone();
    t.player.clear();
    t.films.group_press(t.now, &json!({"order":"old","name":"play"}));
    t.films.group_press(t.now, &json!({"order":order,"name":"seek","seconds":52}));
    t.take();
    assert_eq!(t.pages.iter().filter(|v| v["is"]=="roomPress").count(), 1);
    assert!(t.player.is_empty());
    t.tell(json!({"do":"roomApply","n":2,"name":"seek","seconds":52}));
    assert!(t.player.is_empty());
    t.tell(json!({"do":"roomApply","n":1,"name":"seek","seconds":52}));
    assert!(matches!(t.player.last(), Some(Command::Seek { to_ms: 52_000 })));
}
