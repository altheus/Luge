use super::*;
use crate::runtime::details::shuffle::fixture_grid_shuffle;

fn data(current: &str, next: &str) -> Value {
    let card = |id: &str| json!({"content_id":id,"type":"movie","title":format!("Film {id}")});
    json!({"id":"private-handle","scope":{"kind":"library","id":"4"},
        "current":card(current),"next":card(next)})
}

fn ended() -> (Fixture, Rc<Play>, Rc<Bridge>, u64, impl Fn()) {
    let (mut f, play, host, who) = setup();
    play.ui.bind_room_player(&play);
    play.ui.begin_page("grid", "films");
    let (pick, replace) = fixture_grid_shuffle(&play.ui, &data("m","cached"));
    play.start_shuffle(who, pick, watch(), None);
    play.event(&json!({"is":"over","n":1,"how":"ended","endCause":"shuffle","at":90}));
    assert!(queued(&mut f).is_empty());
    stopped(&play);
    let id = fetch(&mut f, "/shuffles/private-handle");
    (f, play, host, id, replace)
}

fn offered_shuffle() -> (Fixture, Rc<Play>, Rc<Bridge>, u64) {
    let (mut f, play, host, id, _) = ended();
    f.answer(id, 200, data("m","fresh"));
    let shown = frame(&play);
    assert_eq!(shown["lines"][0]["under"], "Film fresh");
    assert_eq!(shown["lines"][1]["label"], "Pick Another");
    assert_eq!(shown["lines"][2]["label"], "Stop shuffling");
    assert!(!shown.to_string().contains("private-handle"));
    let panel = play.ui.current_panel();
    (f, play, host, panel)
}

fn write(f: &mut Fixture, verb: &str, suffix: &str, expected: Value) -> u64 {
    let mut work = queued(f);
    assert_eq!(work.len(), 1);
    let (id, Work::Fetch {method,url,body,heads}) = work.pop().unwrap() else { panic!() };
    assert_eq!(method, verb);
    assert!(url.ends_with(&format!("/shuffles/private-handle{suffix}")));
    assert!(heads.lines().any(|h| h == "x-profile-id: one"));
    if expected.is_null() { assert!(body.is_empty()); }
    else { assert_eq!(serde_json::from_str::<Value>(&body).unwrap(), expected); }
    id
}

#[test]
fn shuffle_pick_only_replaces_the_offer_and_play_checks_the_new_target() {
    let (mut f, play, host, panel) = offered_shuffle();
    play.ui.choose(panel, 1);
    play.ui.choose(panel, 1);
    play.ui.choose(panel, 0);
    let skip = write(&mut f,"POST","/skip",json!({"next_content_id":"fresh"}));
    f.answer(skip, 200, data("m","other"));
    assert_eq!(frame(&play)["lines"][0]["under"], "Film other");
    play.ui.choose(panel, 0);
    assert!(queued(&mut f).is_empty());
    play.ui.choose(play.ui.current_panel(), 0);
    let advance = write(&mut f,"POST","/advance",json!({"from_content_id":"m"}));
    f.answer(advance, 200, data("wrong","z"));
    assert!(queued(&mut f).is_empty());
    assert_eq!(host.all("open").len(), 1);
}

#[test]
fn shuffle_stop_or_back_retires_a_pending_pick() {
    for case in ["stop","back","room","viewer","page"] {
        let (mut f, play, host, panel) = offered_shuffle();
        play.ui.choose(panel, 1);
        let skip = write(&mut f,"POST","/skip",json!({"next_content_id":"fresh"}));
        match case {
            "stop" => {
                play.ui.choose(panel, 2);
                play.ui.choose(panel, 2);
                let id = write(&mut f,"DELETE","",Value::Null);
                f.answer(id, 500, json!({}));
            }
            "back" => play.ui.panel_back(panel),
            "room" => play.ui.cancel_room(),
            "viewer" => play.ui.forget(),
            _ => play.ui.begin_page("film","new"),
        }
        f.answer(skip, 200, data("m","other"));
        assert_eq!(play.ui.current_panel(), 0, "{case}");
        assert!(queued(&mut f).is_empty());
        assert_eq!(host.all("open").len(), 1);
    }
}

#[test]
fn shuffle_refuses_changed_current_scope_and_uncertain_skip() {
    for case in ["current","scope","skip","gone"] {
        let (mut f, play, _, id, _) = ended();
        let mut reply = data(if case == "current" { "wrong" } else { "m" }, "fresh");
        if case == "scope" { reply["scope"]["id"] = "elsewhere".into(); }
        f.answer(id, 200, reply);
        if matches!(case, "skip" | "gone") {
            let panel = play.ui.current_panel();
            play.ui.choose(panel, 1);
            let skip = write(&mut f,"POST","/skip",json!({"next_content_id":"fresh"}));
            f.answer(skip, if case == "gone" {409} else {500}, json!({}));
            play.ui.choose(panel, 1);
        }
        assert_eq!(play.ui.current_panel(), 0, "{case}");
        assert!(queued(&mut f).is_empty());
    }
}

#[test]
fn shuffle_replaced_slot_blocks_each_action_and_a_late_read() {
    for slot in [None, Some(0), Some(1), Some(2)] {
        let (mut f, play, _, id, replace) = ended();
        if slot.is_none() { replace(); }
        f.answer(id, 200, data("m","fresh"));
        if let Some(slot) = slot {
            let panel = play.ui.current_panel();
            assert_ne!(panel, 0);
            replace();
            play.ui.choose(panel, slot);
        }
        assert_eq!(play.ui.current_panel(), 0);
        assert!(queued(&mut f).is_empty());
    }
}

#[test]
fn shuffle_unchanged_pick_stays_manual_and_only_confirmed_play_reads_watch() {
    let (mut f, play, _, panel) = offered_shuffle();
    play.ui.choose(panel, 1);
    let skip = write(&mut f,"POST","/skip",json!({"next_content_id":"fresh"}));
    f.answer(skip, 200, data("m","fresh"));
    assert_ne!(panel, play.ui.current_panel());
    assert!(queued(&mut f).is_empty());
    play.ui.choose(play.ui.current_panel(), 0);
    let advance = write(&mut f,"POST","/advance",json!({"from_content_id":"m"}));
    f.answer(advance, 200, data("fresh","after"));
    let (_, command) = f.operation("watch");
    assert_eq!(command["id"], "fresh");
    assert_eq!(command["library"], "4");
}

#[test]
fn shuffle_no_distinct_next_offers_stop_only_and_never_uses_cache_on_error() {
    for status in [200, 500] {
        let (mut f, play, _, id, _) = ended();
        f.answer(id, status, data("m","m"));
        if status == 200 {
            let shown = frame(&play);
            assert_eq!(shown["lines"].as_array().unwrap().len(), 1);
            assert_eq!(shown["lines"][0]["label"], "Stop shuffling");
            play.ui.panel_back(play.ui.current_panel());
        }
        assert_eq!(play.ui.current_panel(), 0);
        assert!(queued(&mut f).is_empty());
    }
}
