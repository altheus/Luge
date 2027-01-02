use super::*;
use spool_handoff::SleepChoice::{EndOfEpisode, Minutes, Off};

#[test]
fn sleep_choices_validate_the_order_revision_and_preserve_the_deadline() {
    let mut t = Trial::playing("/f");
    t.picture();
    let id = t.order().id.clone();
    let press = |revision, choice| Event::SetSleep { order_id: id.clone(), revision, choice };
    assert_eq!(t.order().sleep.unwrap().choice, Off);
    for invalid in [EndOfEpisode, Minutes(0), Minutes(6), Minutes(u16::MAX)] {
        t.event(press(0, invalid));
        assert_eq!(t.films.desk.sleep.at, None);
    }
    t.event(press(0, Minutes(90)));
    let at = t.now + 90 * 60_000;
    assert_eq!(t.films.desk.sleep.at, Some(at));
    assert!(matches!(t.player.last(), Some(Command::SleepChanged { menu, .. }) if menu.choice == Minutes(90)));
    t.now += 30_000;
    t.event(press(0, Off));
    t.event(Event::SetSleep { order_id: "stale".into(), revision: 1, choice: Off });
    assert_eq!(t.films.desk.sleep.at, Some(at));
    t.event(press(1, Off));
    assert_eq!(t.films.desk.sleep.at, None);
    t.event(press(2, Minutes(5)));
    let at = t.now + 300_000;
    assert_eq!(t.films.desk.sleep.at, Some(at));
    t.open(2, json!({ "goes_on": true }));
    assert_eq!(t.films.desk.sleep.at, Some(at));
    assert_eq!(t.films.desk.sleep.minutes, Some(5));
}

#[test]
fn sleep_after_an_episode_stops_automatic_next() {
    let mut t = Trial::new();
    t.open(1, json!({ "kind": "Episode" }));
    t.server();
    t.tell(json!({ "do": "watch", "n": 1, "watch": { "series_id": "series",
        "versions": [file(7, "1080p"), file(8, "2160p")] }}));
    let start = t.asked("/start");
    t.answer(&start, 200, plan("s1", 8, "/f"));
    t.dress(1);
    t.extras(1, json!({ "plays_on": true, "next": { "main": "B" } }));
    t.picture();
    let order_id = t.order().id.clone();
    assert!(t.order().sleep.unwrap().can_end_episode);
    t.event(Event::SetSleep { order_id: order_id.clone(), revision: 0, choice: EndOfEpisode });
    assert!(matches!(t.player.last(), Some(Command::SleepChanged { auto_next: false, .. })));
    t.event(Event::Ended { order_id, at_ms: 120_000 });
    assert_eq!(t.over()["how"], "ended");
    assert_eq!(t.player.iter().filter(|c| matches!(c, Command::Stop)).count(), 1);
}

#[test]
fn the_deadline_wins_over_a_simultaneous_cancel_and_stops_once() {
    let mut t = Trial::playing("/f");
    t.picture();
    let order_id = t.order().id.clone();
    t.event(Event::SetSleep { order_id: order_id.clone(), revision: 0, choice: Minutes(5) });
    t.now = t.films.desk.sleep.at.unwrap();
    t.event(Event::SetSleep { order_id, revision: 1, choice: Off });
    t.wait(1);
    assert!(text(&t.over()["notice"]).contains("sleep timer"));
    assert_eq!(t.player.iter().filter(|c| matches!(c, Command::Stop)).count(), 1);
    assert_eq!(t.player.iter().filter(|c| matches!(c, Command::SleepChanged { .. })).count(), 1);
    assert_eq!(t.films.desk.sleep.at, None);
}

#[test]
#[cfg(feature = "player")]
fn autoplay_confirmation_changes_the_active_episode_without_bypassing_holds() {
    for (enabled, guided, advance) in [(true, false, true), (true, true, false), (false, false, false)] {
        let mut t = Trial::new();
        t.open(1, json!({"kind":"Episode","guided":guided}));
        t.server();
        t.watch(1);
        let start = t.asked("/start");
        t.answer(&start, 200, plan("s1", 8, "/f"));
        t.dress(1);
        t.extras(1, json!({"show_next":true,"plays_on":!enabled,"next":{"main":"B"}}));
        t.picture();
        let order_id = t.order().id.clone();
        t.tell(json!({"do":"autoplay","n":1,"order":"old","enabled":enabled}));
        assert_eq!(t.films.play.as_ref().unwrap().extras["plays_on"], !enabled);
        let commands = t.player.len();
        t.tell(json!({"do":"autoplay","n":1,"order":order_id,"enabled":null}));
        assert!(!t.films.play.as_ref().unwrap().order.as_ref().unwrap().up_next.unwrap().auto);
        t.progress(44_000, State::Buffering);
        assert!(!t.films.shelf_current(1, &order_id));
        assert!(t.films.autoplay_current(1, &order_id));
        assert!(!t.films.autoplay_current(1, "stale"));
        t.tell(json!({"do":"autoplay","n":1,"order":order_id,"enabled":enabled}));
        t.progress(44_000, State::Paused);
        assert_eq!(t.player.len(), commands);
        assert_eq!(t.films.play.as_ref().unwrap().order.as_ref().unwrap().up_next.unwrap().auto, advance);
        t.event(Event::Ended {order_id, at_ms:120_000});
        assert_eq!(t.over()["how"] == "next", advance);
    }
}

#[test]
#[cfg(feature = "player")]
fn dismiss_next_holds_both_eof_orders_and_keeps_manual_play() {
    for shuffle in [false, true] {
        for reverse in [false, true] {
            for action in ["dismiss", "stale", "manual"] {
                let mut t = Trial::new();
                t.open(1, json!({"kind":"Episode","shuffle":shuffle}));
                t.server();
                t.watch(1);
                let start = t.asked("/start");
                t.answer(&start, 200, plan("s1", 8, "/f"));
                t.dress(1);
                t.extras(1, json!({"show_next":true,"plays_on":true,"next":{"main":"B"}}));
                t.picture();
                let id = t.order().id.clone();
                t.films.dismiss_next(if action == "stale" { "old" } else { &id });
                let want = |auto| Event::Wanted { order_id:id.clone(), what:Want::Next, auto, at_ms:119_000, reason:None };
                if action == "manual" { t.event(want(false)); }
                let mut events = [want(true), Event::Ended {order_id:id.clone(), at_ms:120_000}];
                if reverse { events.reverse(); }
                for e in events { t.event(e); }
                assert_eq!(t.over()["how"], if action == "dismiss" { "ended" } else { "next" });
                if action == "dismiss" { assert_eq!(t.over()["endCause"], "interrupted"); }
                if action == "manual" { assert_eq!(t.over()["count"], 0); }
                assert_eq!(t.pages.iter().filter(|v| v["is"] == "over").count(), 1);
            }
        }
    }
}
