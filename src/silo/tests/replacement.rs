//! A delivery address can change without changing the original file.
//! A different original needs a new order with its own tracks.
use super::*;

fn first(codec: &str) -> Trial {
    let mut t = Trial::new();
    t.open(1, json!({"video":{"hdr":false}}));
    t.server();
    let mut high = file(8, "2160p");
    let mut low = file(7, "1080p");
    let mix = json!({"codec":codec,"language":"en","channels":8});
    let other = json!({"codec":"ac3","language":"en","channels":2});
    high["audio_tracks"] = json!([mix, other]);
    low["audio_tracks"] = json!([other, mix]);
    t.tell(json!({"do":"watch","n":1,"watch":{"versions":[high,low]}}));
    let ask = t.asked("/start");
    assert_eq!(ask["body"]["file_id"], "8");
    t.answer(&ask, 200, plan("s1", 8, "https://node.test/f"));
    t.dress(1);
    t.extras(1, json!({}));
    assert_eq!(t.order().selected_audio.as_deref(), Some("a0"));
    t
}

fn next(session: &str) -> Value {
    let mut reply = plan(session, 7, "/other");
    reply["playback_plan"]["selected_tracks"]["audio"]["index"] = 1.into();
    reply
}

fn changed(t: &mut Trial, codec: &str) {
    t.dress(1);
    assert_eq!(t.orders(), 2);
    assert_eq!(t.order().video.height, 1080);
    assert_eq!(t.order().selected_audio.as_deref(), Some("a1"));
    assert_eq!(t.order().audio[1].codec, codec);
    assert!(!t.player.iter().any(|c| matches!(c, Command::Renew { .. })));
}

#[test]
fn only_ordinary_renewal_can_adopt_a_different_file_with_its_own_mix() {
    for codec in ["truehd", "dts"] {
        for route in ["node", "renew"] {
            let mut t = first(codec);
            if route == "node" {
                t.fails(Failure::Media);
            } else {
                t.picture();
                t.wants(Want::NewLink, false);
            }
            let request = t.asked("/replan");
            t.answer(&request, 200, next("s1"));
            if route == "node" {
                assert!(t.films.play.is_none() && t.orders() == 1);
            } else {
                changed(&mut t, codec);
            }
        }
    }
}

#[test]
fn replacement_file_matches_the_mix_when_the_plan_omits_sound() {
    let mut t = first("truehd");
    t.picture();
    t.wants(Want::NewLink, false);
    let request = t.asked("/replan");
    let mut answer = next("s1");
    answer["playback_plan"]["selected_tracks"] = Value::Null;
    t.answer(&request, 200, answer);
    changed(&mut t, "truehd");
}

#[test]
fn a_new_session_cannot_renew_a_different_file_in_place() {
    for (status, error) in [(404, json!({})), (409, problem("plan_conflict"))] {
        let mut t = first("dts");
        t.picture();
        t.wants(Want::NewLink, false);
        let replan = t.asked("/replan");
        t.answer(&replan, status, error);
        let stop = t.asked("/playback/s1");
        t.answer(&stop, 404, json!({}));
        let start = t.asked("/start");
        t.answer(&start, 200, next("s2"));
        changed(&mut t, "dts");
        assert_eq!(t.order().start_ms, 100_000);
    }
}

#[test]
fn a_phone_switch_rejected_by_plan_only_hdr_keeps_the_old_film() {
    let mut t = first("truehd");
    t.picture();
    let change = switch_to(&mut t, 7, "s1");
    let mut answer = next("s2");
    answer["playback_plan"]["source"]["dynamic_range"] = "HDR10".into();
    t.answer(&change, 200, answer);
    let stop = t.asked("/playback/s2");
    assert!(t.quiet("/start"));
    t.answer(&stop, 200, json!({}));
    let back = t.asked("/start");
    assert_eq!(back["body"]["file_id"], "8");
    t.answer(&back, 200, plan("s3", 8, "/old"));
    t.dress(1);
    assert!(matches!(&t.player[t.player.len() - 2..], [Command::Renew { .. }, Command::Refused { .. }]));
    assert_eq!(t.orders(), 1);
    assert!(!t.player.iter().any(|c| matches!(c, Command::Stop)));
}

#[test]
fn an_unlisted_replacement_never_inherits_the_previous_file_description() {
    let mut t = first("truehd");
    t.fails(Failure::Media);
    let request = t.asked("/replan");
    t.answer(&request, 200, plan("s1", 99, "/unexpected"));
    assert!(!t.quiet("/playback/s1"));
    assert!(!t.pages.iter().any(|p| p["is"] == "dress"));
    assert_eq!(t.orders(), 1);
}

#[test]
fn a_refused_phone_switch_cannot_restore_an_unrelated_file() {
    let mut t = first("dts");
    t.picture();
    let change = switch_to(&mut t, 7, "s1");
    t.answer(&change, 200, json!({"outcome":"terminal","terminal":{"reason":"no"}}));
    let back = t.asked("/start");
    assert_eq!(back["body"]["file_id"], "8");
    t.answer(&back, 200, next("s2"));
    assert!(!t.quiet("/playback/s2"));
    assert!(!t.pages.iter().any(|p| p["is"] == "dress"));
    assert_eq!(t.orders(), 1);
}

fn unconfirmed(session: &str) -> Value {
    let mut reply = plan(session, 7, "/unknown");
    reply["playback_plan"].as_object_mut().unwrap().remove("effective_media_file_id");
    reply
}

#[test]
fn a_phone_switch_must_confirm_the_requested_original() {
    let mut t = first("truehd");
    t.picture();
    let request = switch_to(&mut t, 7, "s1");
    t.answer(&request, 200, unconfirmed("unknown"));
    let stop = t.asked("/playback/unknown");
    assert!(stop["body"].get("position").is_none());
    t.answer(&stop, 200, json!({}));
    assert_eq!(t.asked("/start")["body"]["file_id"], "8");
    assert_eq!(t.orders(), 1);
}

#[test]
fn a_restoration_without_a_file_id_cannot_refresh_the_old_order() {
    let mut t = first("dts");
    t.picture();
    let change = switch_to(&mut t, 7, "s1");
    t.answer(&change, 200, json!({"outcome":"terminal","terminal":{"reason":"no"}}));
    let back = t.asked("/start");
    t.answer(&back, 200, unconfirmed("unknown"));
    assert!(!t.quiet("/playback/unknown"));
    assert!(t.quiet("/start"));
    assert!(!t.pages.iter().any(|p| p["is"] == "dress"));
    assert!(!t.player.iter().any(|c| matches!(c, Command::Renew { .. })));
}

#[test]
fn a_new_link_needs_the_identity_of_the_file_already_playing() {
    let mut t = first("dts");
    t.picture();
    t.wants(Want::NewLink, false);
    let request = t.asked("/replan");
    t.answer(&request, 200, unconfirmed("s1"));
    assert!(!t.player.iter().any(|c| matches!(c, Command::Renew { .. })));
    assert!(!t.quiet("/playback/s1"));
}

#[test]
fn outgoing_tracks_cannot_replace_the_new_mix_while_the_page_is_dressing_it() {
    let mut t = first("truehd");
    t.picture();
    let old = t.order().id.clone();
    t.wants(Want::NewLink, false);
    let request = t.asked("/replan");
    t.answer(&request, 200, next("s1"));
    let messages = t.pages.len();
    t.event(Event::Tracks { order_id: old, audio: Some("a0".into()), subtitle: Some("s2".into()), secondary_subtitle:None });
    assert_eq!(t.pages.len(), messages);
    changed(&mut t, "truehd");
    let current = t.order().id.clone();
    t.event(Event::Tracks { order_id: current, audio: Some("a0".into()), subtitle: None, secondary_subtitle:None });
    assert_eq!(t.pages.last().unwrap()["is"], "sound");
    assert_eq!(t.pages.last().unwrap()["index"], 0);
}
