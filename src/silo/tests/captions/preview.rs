use super::*;

// Simulate the runtime's already confirmed, authorised stored-row action.
// Keep a *different* selected row with the same language to catch stealing.
fn playing() -> Trial {
    let mut t = Trial::new();
    t.open(1, json!({"captionTools":true}));
    t.watch(1);
    let caps = t.asked("/capabilities");
    t.answer(&caps, 200, json!({"installation_id":"i","features":["plan_invalidated_v1"]}));
    let req = t.asked("/start");
    let mut initial = plan("s1", 8, "/unchanged");
    initial["playback_plan"]["subtitle"] = json!({"inventory":[pinned_download(0,41),pinned_download(1,42)]});
    t.answer(&req, 200, initial);
    start(&mut t, 0);
    t.picture();
    assert_eq!(t.order().selected_subtitle.as_deref(), Some("s0"));
    assert!(t.order().caption_tools.is_some());
    t
}

fn request(t: &mut Trial) -> Value {
    let order_id = t.order().id.clone();
    t.event(Event::CaptionTool { order_id, epoch: 0, revision: 1, row: 0, at_ms: 43_000 });
    let mut ask = t.pages.pop().unwrap();
    assert_eq!(ask["is"], "captionTool");
    ask["do"] = "captions".into();
    ask["op"] = "use".into();
    ask["pick"] = downloaded_choice();
    assert_eq!(t.tell(ask), true);
    t.asked("/replan")
}

fn refreshed() -> Value {
    let mut value = plan("s1", 8, "/refreshed");
    value["playback_plan"]["subtitle"] = json!({"inventory":[pinned_download(0,41),pinned_download(1,42),pinned_download(2,40)]});
    value
}

fn finish(t: &mut Trial) {
    if let Some(msg) = t.pages.iter().rev().find(|msg| msg["is"] == "dress") {
        let reply = json!({"do":"dress", "n":1, "savedRequest":msg["savedRequest"],
            "dress":{"title":{"main":"Movie"},"subtitle":-1}});
        t.tell(reply);
    }
}

fn original(t: &Trial) {
    let p = t.films.play.as_ref().unwrap();
    let a = p.active.as_ref().unwrap();
    assert_eq!(a.session(), "s1");
    assert_eq!(a.file(), "8");
    assert_eq!(a.plan["stream"]["url"], "/unchanged");
    assert_eq!(p.sound, Some(0));
    assert_eq!(t.orders(), 1);
    assert!(!p.busy());
}

#[test]
fn saved_subtitle_refresh_keeps_the_automatic_mix_without_writing_a_preference() {
    let mut t = playing();
    t.event(Event::AudioObserved { order_id:t.order().id.clone(), audio:"a1".into() });
    assert_eq!(t.tell(json!({"do":"snapshot"}))["selectedAudioTrackId"],1);
    let req = request(&mut t);
    let mut reply = refreshed();
    reply["playback_plan"]["selected_tracks"]["audio"]["index"] = 1.into();
    t.answer(&req, 200, reply);
    finish(&mut t);
    let ok = response(&t, true);
    t.event(ok);
    let p = t.films.play.as_ref().unwrap();
    assert_eq!(p.order.as_ref().unwrap().selected_audio.as_deref(),Some("a1"));
    assert_eq!(p.order.as_ref().unwrap().selected_subtitle.as_deref(),Some("s2"));
    assert!(t.pages.iter().all(|msg| msg["is"] != "sound"));
}

#[test]
fn live_saved_rejects_another_file_session_audio_or_missing_result_before_adoption() {
    for case in 0..8 {
        let mut t = playing();
        let req = request(&mut t);
        let mut reply = refreshed();
        let p = &mut reply["playback_plan"];
        match case {
            0 => p["effective_media_file_id"] = 7.into(),
            1 => p["session_id"] = "s2".into(),
            2 => p["selected_tracks"]["audio"]["index"] = 1.into(),
            3 => p["subtitle"]["inventory"] = json!([pinned_download(0,41)]),
            4 => p["effective_media_file_id"] = Value::Null,
            5 => p["source"]["dynamic_range"] = "hdr10".into(),
            6 => p["source"]["video_codec"] = "vp9".into(),
            _ => p["selected_tracks"]["audio"] = Value::Null,
        }
        t.answer(&req, 200, reply);
        finish(&mut t);
        original(&t);
        assert_eq!(t.films.play.as_ref().unwrap().subtitle, Some(0));
    }
}

#[test]
fn live_saved_respects_off_or_a_new_pick_during_either_async_read() {
    for during_dress in [false, true] {
        for selected in [None, Some("s1"), Some("s0")] {
            let mut t = playing();
            let req = request(&mut t);
            if during_dress { t.answer(&req, 200, refreshed()); }
            let order_id = t.order().id.clone();
            t.event(Event::Tracks { order_id: order_id.clone(), audio: Some("a0".into()),
                subtitle: selected.map(str::to_owned), secondary_subtitle: None });
            t.event(Event::CaptionDismissed { order_id, epoch: 1 });
            if !during_dress { t.answer(&req, 200, refreshed()); }
            finish(&mut t);
            original(&t);
            assert_eq!(t.films.play.as_ref().unwrap().subtitle,
                selected.map(|s| if s == "s1" { 1 } else { 0 }));
        }
    }
}

#[test]
fn live_saved_uses_exact_result_and_preserves_a_distinct_upper_track() {
    let mut t = playing();
    let order_id = t.order().id.clone();
    t.event(Event::Tracks { order_id, audio: Some("a0".into()), subtitle: Some("s0".into()),
        secondary_subtitle: Some("s1".into()) });
    let req = request(&mut t);
    t.answer(&req, 200, refreshed());
    finish(&mut t);
    let response = response(&t, true);
    let p = t.films.play.as_ref().unwrap();
    assert_eq!(p.active.as_ref().unwrap().plan["stream"]["url"], "/unchanged");
    assert_eq!(p.order.as_ref().unwrap().selected_subtitle.as_deref(), Some("s0"));
    assert!(p.busy());
    t.event(response);
    let p = t.films.play.as_ref().unwrap();
    assert!(!p.busy());
    assert_eq!(p.active.as_ref().unwrap().plan["stream"]["url"], "/refreshed");
    let order = p.order.as_ref().unwrap();
    assert_eq!(order.selected_subtitle.as_deref(), Some("s2"));
    assert_eq!(order.secondary_subtitle.as_deref(), Some("s1"));
    assert_eq!(order.selected_audio.as_deref(), Some("a0"));
    assert_eq!(t.films.play.as_ref().unwrap().active.as_ref().unwrap().file(), "8");
}

fn agreeing(t: &mut Trial) -> Value {
    let order_id = t.order().id.clone();
    t.event(Event::CaptionTool { order_id, epoch: 0, revision: 1, row: 0, at_ms: 43_017 });
    let mut ask = t.pages.pop().unwrap();
    assert_eq!(ask["is"], "captionTool");
    assert_eq!(ask["at"], 43_017);
    ask["do"] = "captions".into();
    ask["op"] = "prepare".into();
    ask["instance"] = 1.into();
    assert_eq!(t.tell(ask.clone()), true);
    ask["op"] = "attach".into();
    ask["job"] = "9007199254740995".into();
    ask
}

fn receive(t: &mut Trial, key: u64, text: &str) {
    t.films.socket(t.now, key, &crate::socket::News::Received(json!({
        "type":"event", "session_id":"s1", "name":"subtitle_translation_cues",
        "payload":{"session_id":"s1","file_id":8,"job_id":9007199254740995u64,
            "track_key":"ai-9007199254740995","cues":[{"start":43.0,"end":44.5,"text":text}]}
    })));
    t.take();
}

fn updates(t: &Trial) -> Vec<&'static str> {
    use spool_handoff::LiveUpdate;
    t.player.iter().filter_map(|msg| match msg {
        Command::LiveText { epoch: 0, instance: 1, order_id, update } if order_id == &t.order().id =>
            Some(match update {
                LiveUpdate::Begin => "begin",
                LiveUpdate::Append { cues } => {
                    assert_eq!(cues.len(), 1);
                    assert_eq!(cues[0].text.0, "chosen");
                    "cues"
                }
                LiveUpdate::Clear => "clear",
            }),
        Command::LiveText { .. } => panic!("a different selection received live cues"),
        _ => None,
    }).collect()
}

#[test]
fn live_socket_loss_before_or_after_receipt_never_rebinds_the_preview() {
    for attached in [false, true] {
        let mut t = playing();
        let key = super::super::control::connect(&mut t);
        let receipt = agreeing(&mut t);
        receive(&mut t, key + 1, "other");
        receive(&mut t, key, "chosen");
        assert!(updates(&t).is_empty());
        if attached {
            assert_eq!(t.tell(receipt.clone()), true);
            receive(&mut t, key, "chosen");
            assert_eq!(updates(&t), ["begin","cues"]);
        }
        t.films.socket(t.now, key, &crate::socket::News::Closed);
        t.take();
        assert_eq!(t.pages.last().unwrap()["reason"], "detached");
        t.wait(1000);
        let next = super::super::control::connect(&mut t);
        assert_ne!(next, key);
        assert_ne!(t.tell(receipt), true);
        receive(&mut t, key, "old");
        receive(&mut t, next, "new");
        if attached { assert_eq!(updates(&t), ["begin","cues","clear"]); }
        else { assert_eq!(updates(&t), ["clear"]); }
        original(&t);
    }
}

#[test]
fn live_manual_change_before_receipt_drops_early_text_and_ignores_later_frames() {
    let mut t = playing();
    let key = super::super::control::connect(&mut t);
    let mut receipt = agreeing(&mut t);
    receive(&mut t, key, "chosen");
    for field in ["n", "order", "epoch", "session", "file", "revision", "instance"] {
        let mut stale = receipt.clone();
        stale[field] = Value::Null;
        assert_ne!(t.tell(stale), true);
    }
    t.event(Event::CaptionDismissed { order_id: t.order().id.clone(), epoch: 1 });
    assert_ne!(t.tell(receipt.clone()), true);
    receipt["epoch"] = 1.into();
    assert_ne!(t.tell(receipt), true);
    receive(&mut t, key, "late");
    assert!(updates(&t).is_empty());
    assert!(t.pages.iter().any(|m| m["is"] == "captionGone"));
    original(&t);
}

fn response(t: &Trial, accepted: bool) -> Event {
    let offered: Vec<_> = t.player.iter().filter_map(|command| match command {
        Command::PlaySaved { order_id, epoch, order, .. } => Some(Event::SavedResponse {
            order_id: order_id.clone(), epoch: *epoch, replacement: order.id.clone(), accepted,
        }),
        _ => None,
    }).collect();
    assert_eq!(offered.len(), 1);
    offered.into_iter().next().unwrap()
}

#[test]
fn live_saved_rejection_keeps_the_old_order_even_before_the_dismissal_arrives() {
    let mut t = playing();
    let req = request(&mut t);
    t.answer(&req, 200, refreshed());
    finish(&mut t);
    let order_id = t.order().id.clone();
    let yes = response(&t, true);
    for stale in [0, 1, 2] {
        let mut reply = yes.clone();
        let Event::SavedResponse { order_id, epoch, replacement, .. } = &mut reply else { unreachable!() };
        match stale {
            0 => *order_id = "another".into(),
            1 => *epoch += 1,
            _ => *replacement = "another".into(),
        }
        t.event(reply);
        assert!(t.films.play.as_ref().unwrap().busy());
    }
    t.event(response(&t, false));
    original(&t);
    t.event(Event::Tracks { order_id: order_id.clone(), audio: Some("a0".into()),
        subtitle: None, secondary_subtitle: None });
    t.event(Event::CaptionDismissed { order_id, epoch: 1 });
    t.event(yes);
    original(&t);
    assert_eq!(t.films.play.as_ref().unwrap().subtitle, None);
}

#[test]
fn live_phone_off_and_reselection_are_explicit_even_with_the_same_underlying_track() {
    let mut t = playing();
    for at in [0, -1, -1] {
        let n = t.player.len();
        assert_eq!(t.tell(json!({"do":"command","name":"select_subtitle_track","trackId":at})), Value::Null);
        let [Command::Tracks { audio: None, subtitle, .. }] = &t.player[n..] else {
            panic!("a manual subtitle choice must reach the player")
        };
        assert_eq!(subtitle.as_deref(), (at == 0).then_some("s0"));
        assert_eq!(t.films.play.as_ref().unwrap().sound, Some(0));
    }
}

#[test]
fn live_saved_preserves_a_manual_audio_change_made_before_the_request() {
    let mut t = playing();
    t.event(Event::Tracks { order_id: t.order().id.clone(), audio: Some("a1".into()),
        subtitle: Some("s0".into()), secondary_subtitle: None });
    let req = request(&mut t);
    let mut plan = refreshed();
    plan["playback_plan"]["selected_tracks"]["audio"]["index"] = 1.into();
    t.answer(&req, 200, plan);
    finish(&mut t);
    t.event(response(&t, true));
    let p = t.films.play.as_ref().unwrap();
    assert_eq!(p.sound, Some(1));
    assert_eq!(p.order.as_ref().unwrap().selected_audio.as_deref(), Some("a1"));
    assert_eq!(p.order.as_ref().unwrap().selected_subtitle.as_deref(), Some("s2"));
}

#[test]
fn healthy_parser_does_not_displace_the_base_on_a_saved_subtitle_refresh() {
    use crate::silo::play::p7::TEST_FAILED;
    let mut film = file(8, "2160p");
    film["video_tracks"] = json!([{"dv_profile":7,"dv_bl_compat_id":6,"dv_el_present":true}]);
    let mut first = Trial::new();
    first.open(1, json!({"choices":{"audioIndex":0}}));
    first.server();
    first.tell(json!({"do":"watch","n":1,"watch":{"versions":[film]}}));
    let ask = first.asked("/start");
    first.answer(&ask, 200, plan("fel", 8, "/film"));
    start(&mut first, -1);
    TEST_FAILED.with(|p| p.set(true));
    first.fails(Failure::Decoder);
    let mut t = Trial::new();
    t.open(1, json!({"captionTools":true,"localP81":"8","p81Mix":first.over()["p81Mix"],
        "choices":{"fileId":"8","pinsVersion":true,"audioIndex":0}}));
    t.tell(json!({"do":"watch","n":1,"watch":{"versions":[film]}}));
    let caps = t.asked("/capabilities");
    t.answer(&caps, 200, json!({"installation_id":"i","features":["plan_invalidated_v1"]}));
    let ask = t.asked("/start");
    t.answer(&ask, 200, plan("s1", 8, "/film"));
    start(&mut t, -1);
    t.picture();
    assert!(t.order().local_p81 && !TEST_FAILED.with(|p| p.get()));
    let req = request(&mut t);
    t.answer(&req, 200, refreshed());
    finish(&mut t);
    t.event(response(&t, true));
    let order = t.films.play.as_ref().unwrap().order.as_ref().unwrap();
    assert!(order.local_p81);
    assert_eq!(order.selected_subtitle.as_deref(), Some("s2"));
}
