use super::*;

fn resumed() -> Trial {
    let mut t = Trial::new();
    t.open(1, json!({}));
    t.server();
    t.tell(
        json!({"do":"watch","n":1,"watch":{"versions":[file(8,"2160p")],
        "user_data":{"position_seconds":1145}}}),
    );
    let start = t.asked("/start");
    assert_eq!(start["body"]["start_position"], 1138.0);
    let mut playable = plan("s1", 8, "/movie.mkv");
    playable["playback_plan"]["source"]["duration_seconds"] = 5400.into();
    t.answer(&start, 200, playable);
    t.dress(1);
    t.extras(1, json!({}));
    assert_eq!(t.order().start_ms, 1_138_000);
    t
}

#[test]
fn remux_back_before_first_picture_preserves_saved_position() {
    for stale in [0, 1, 1_138_000] {
        let mut t = resumed();
        t.now += 35000;
        t.progress(stale, State::Buffering);
        if !t.quiet("/progress") {
            assert_eq!(t.asked("/progress")["body"]["position"], 1145.0);
        }
        t.event(Event::Closing {
            order_id: Some(t.order().id.clone()),
            at_ms: 0,
            exit_app: false,
        });
        assert_eq!(t.asked("/playback/s1")["body"]["position"], 1145.0);
        assert_eq!(t.over()["at"], 1145.0);
        assert!(t.quiet("/playback/s1") && t.quiet("/start"));
        assert_eq!(t.orders(), 1);
    }
}

#[test]
fn remux_first_picture_returns_ownership_to_the_playback_clock() {
    let mut t = resumed();
    let id = t.order().id.clone();
    t.event(Event::Started {
        order_id: id.clone(),
        at_ms: 1_138_000,
        took: Default::default(),
    });
    t.event(Event::Closing {
        order_id: Some(id),
        at_ms: 1_140_500,
        exit_app: false,
    });
    assert_eq!(t.asked("/playback/s1")["body"]["position"], 1140.5);
}

#[test]
fn remux_failed_seek_does_not_replace_the_saved_position_or_rewind_on_retry() {
    let mut t = resumed();
    t.progress(1, State::Buffering);
    t.fails(Failure::Network);
    let next = t.asked("/replan");
    assert_eq!(next["body"]["position_seconds"], 1138.0);
    t.answer(&next, 200, plan("s1", 8, "/main.mkv"));
    t.dress(1);
    assert_eq!(t.order().start_ms, 1_138_000);
    assert_eq!(t.orders(), 2);
    t.event(Event::Closing {
        order_id: Some(t.order().id.clone()),
        at_ms: 1,
        exit_app: false,
    });
    assert_eq!(t.asked("/playback/s1")["body"]["position"], 1145.0);
    assert_eq!(t.over()["at"], 1145.0);
    assert!(t.quiet("/start"));
}

#[test]
fn remux_unexpected_eof_at_resume_does_not_finish_the_movie() {
    let mut t = resumed();
    t.event(Event::Ended {
        order_id: t.order().id.clone(),
        at_ms: 5_400_000,
    });
    assert_eq!(t.asked("/playback/s1")["body"]["position"], 1145.0);
    let over = t.over();
    assert_eq!(over["at"], 1145.0);
    assert_eq!(over["how"], "back");
    assert!(t.quiet("/start") && t.quiet("/replan"));
}

fn before_picture(t: &mut Trial, session: &str, saved: f64) {
    t.now += 35000;
    t.progress(12, State::Buffering);
    if !t.quiet("/progress") {
        assert_eq!(t.asked("/progress")["body"]["position"], saved);
    }
    t.event(Event::Closing {
        order_id: Some(t.order().id.clone()),
        at_ms: 0,
        exit_app: false,
    });
    assert_eq!(t.asked(session)["body"]["position"], saved);
    assert_eq!(t.over()["at"], saved);
    assert!(t.quiet("/start"));
}

#[test]
fn remux_seek_then_back_before_first_picture_preserves_bookmark() {
    let mut t = resumed();
    seek(&mut t, 1610.0);
    before_picture(&mut t, "/playback/s1", 1145.0);
}

#[test]
fn remux_start_over_takes_effect_only_after_the_first_picture() {
    for shows_picture in [false, true] {
        let mut t = Trial::new();
        t.open(1, json!({"start":0}));
        t.server();
        t.watch(1);
        let ask = t.asked("/start");
        t.answer(&ask, 200, plan("s1", 8, "/movie.mkv"));
        t.dress(1);
        t.extras(1, json!({}));
        assert_eq!(t.order().start_ms, 0);
        if shows_picture {
            let id = t.order().id.clone();
            t.event(Event::Started {
                order_id: id.clone(),
                at_ms: 0,
                took: Default::default(),
            });
            t.event(Event::Closing {
                order_id: Some(id),
                at_ms: 900,
                exit_app: false,
            });
            assert_eq!(t.asked("/playback/s1")["body"]["position"], 0.9);
        } else {
            before_picture(&mut t, "/playback/s1", 50.0);
        }
    }
}

#[test]
fn remux_local_audio_retry_keeps_old_bookmark_until_picture() {
    let mut t = Trial::playing("/file");
    t.fails(Failure::Passthrough);
    let offer = t.over().clone();
    assert_eq!(offer["at"], 43.0);
    t.open(
        2,
        json!({"start":43,"explicit":true,"localAudio":"8","audioMix":offer["audioMix"],
        "choices":{"fileId":"8","audioIndex":0,"pinsVersion":true}}),
    );
    t.watch(2);
    let stop = t.asked("/playback/s1");
    assert_eq!(stop["body"]["position"], 50.0);
    t.answer(&stop, 200, json!({}));
    let ask = t.asked("/start");
    t.answer(&ask, 200, plan("s2", 8, "/file"));
    t.dress(2);
    t.extras(2, json!({}));
    assert_eq!(t.order().start_ms, 43_000);
    before_picture(&mut t, "/playback/s2", 50.0);
}

#[test]
fn remux_invalid_position_never_enters_network_recovery() {
    for active in [false, true] {
        let mut t = resumed();
        if active {
            t.picture();
            t.progress(1_172_000, State::Playing);
        }
        t.fails(Failure::Position);
        assert!(t.quiet("/replan") && t.quiet("/start"));
        let end = t.asked("/playback/s1");
        assert_eq!(
            end["body"]["position"],
            if active { 1172.0 } else { 1145.0 }
        );
        assert_eq!(t.over()["how"], "back");
        assert_eq!(
            t.over()["notice"],
            "Couldn’t find that position in this file."
        );
        t.wait(180_000);
        assert_eq!(t.orders(), 1);
        assert!(t.quiet("/replan") && t.quiet("/start"));
    }
}
