// Exercise the shared Details and Play objects, including the interval
// between an effect entering Ui's queue and the host consuming it.
use super::*;
use crate::runtime::client::fixture::as_loan;

fn pending_title(f: &mut Fixture, play: &Play, host: &Bridge, who: &Session) -> u64 {
    play.ui.cards(who).unwrap().borrow_mut().card(&movie(), false, false).unwrap();
    play.ui.begin_page("film", "m");
    host.details.on_show("film");
    assert!(host.details.show("film", "m"));
    assert!(host.details.action("play", &[json!("m"), json!(false)]));
    let reads = queued(f);
    let watch = operation(&reads, "watch");
    assert_eq!(local_starts(play), 0);
    watch
}

fn local_starts(play: &Play) -> usize {
    let mut starts = 0;
    while let Some(effect) = play.ui.take() {
        match effect {
            Effect::PlayReady(_, item, _, _, detail) => {
                assert_eq!(item["Id"], "m");
                assert_eq!(detail["user_data"]["position_seconds"], 90);
                starts += 1;
            }
            Effect::Play(..) | Effect::Failed(..) => panic!("unexpected title result"),
            _ => {}
        }
    }
    starts
}

#[test]
fn phone_and_device_launch_retire_pending_or_queued_title_without_navigation() {
    for device in [false, true] {
        for queued_first in [false, true] {
            let (mut f, play, host, who) = setup();
            let id = pending_title(&mut f, &play, &host, &who);
            if queued_first { f.reply(id, json!({"ok":watch()})); }
            let other = json!({"Id":"b","Name":"Other","Type":"Movie"});
            if device {
                play.start_remote(who, other, json!({"seek":42}), json!({"fileId":8}),
                    json!({"id":"device","attempt":"one","paused":false}));
            } else {
                let guest = f.client.loan(as_loan(viewer()), Rc::new(|| {})).unwrap();
                play.start(guest, other, Value::Null, json!({}));
            }
            if !queued_first { f.reply(id, json!({"ok":watch()})); }
            assert!(play.ui.at("film", "m"));
            assert_eq!(host.last("open")["item"], "b");
            assert_eq!(local_starts(&play), 0, "delayed title replaced the newer launch");
        }
    }
}

#[test]
fn unconditional_drop_cancels_even_without_an_open_film_but_rejected_starts_do_not() {
    for cancel in [false, true] {
        for queued_first in [false, true] {
            let (mut f, play, host, who) = setup();
            let id = pending_title(&mut f, &play, &host, &who);
            if queued_first { f.reply(id, json!({"ok":watch()})); }
            if cancel {
                play.drop_play(false);
            } else {
                play.drop_play(true);
                let refused = f.client.loan(as_loan(viewer()), Rc::new(|| {})).unwrap();
                refused.end_loan();
                play.start(refused, movie(), Value::Null, json!({}));
            }
            if !queued_first { f.reply(id, json!({"ok":watch()})); }
            assert!(host.all("open").is_empty() && host.all("drop").is_empty());
            assert_eq!(local_starts(&play), if cancel { 0 } else { 1 });
        }
    }
}

fn final_stop(f: &mut Fixture, play: &Rc<Play>, who: &Session) -> (u64, String) {
    play.start_ready(who.clone(), movie(), json!(0), json!({}), watch());
    queued(f);
    play.event(&json!({"is":"over","n":1,"how":"back","at":120}));
    assert!(play.playing().is_none());
    let body = json!({"installation_id":"fixture","stop_id":"once","sequence":4,
        "position":120,"is_paused":true}).to_string();
    play.event(&json!({"is":"ask","id":9,"n":1,"method":"DELETE","path":"/playback/session","body":body}));
    f.tasks.drain();
    let (id, Work::Fetch { method, url, body: sent, .. }) = f.fetch() else { panic!("expected stop") };
    assert_eq!(method, "DELETE");
    assert!(url.ends_with("/playback/session"));
    assert_eq!(sent, body);
    (id, body)
}

fn renew(f: &mut Fixture) {
    let (id, _) = f.operation("renew");
    assert!(f.io.take().is_none());
    f.reply(id, json!({"ok":{"accessToken":"renewed","refreshToken":"replacement"}}));
}

#[test]
fn closed_play_renews_once_and_retries_the_identical_final_position_for_its_owner() {
    for status in [200, 401] {
        let (mut f, play, host, who) = setup();
        let (id, original) = final_stop(&mut f, &play, &who);
        assert_eq!(host.last("left")["position"].as_f64(), Some(120.0));
        f.answer(id, 401, Value::Null);
        renew(&mut f);
        let (retry, Work::Fetch { method, url, heads, body }) = f.fetch() else { panic!("missing stop retry") };
        assert_eq!(method, "DELETE");
        assert!(url.ends_with("/playback/session"));
        assert!(heads.contains("authorization: Bearer renewed"));
        assert_eq!(body, original);
        assert!(host.all("answer").is_empty());
        f.answer(retry, status, json!({"stop_id":"once"}));
        assert!(f.io.take().is_none());
        assert_eq!(host.all("answer").len(), 1);
        let answer = host.last("answer");
        assert_eq!(answer["id"], 9);
        assert_eq!(answer["status"], status);
        assert_eq!(answer["heads"], json!({}));
        assert!(host.all("settled").is_empty());
        play.event(&json!({"is":"stopped","n":1}));
        assert_eq!(host.last("settled")["ids"], json!(["m"]));
    }
}

#[test]
fn revocation_before_the_stop_response_or_during_renewal_blocks_replay() {
    for loan in [false, true] {
        for renewing in [false, true] {
            let (mut f, play, host, viewer_session) = setup();
            let who = if loan { f.client.loan(as_loan(viewer()), Rc::new(|| {})).unwrap() }
                else { viewer_session };
            let (id, _) = final_stop(&mut f, &play, &who);
            if renewing { f.answer(id, 401, Value::Null); }
            if loan { who.end_loan(); } else { play.ui.forget(); }
            if renewing { renew(&mut f); } else { f.answer(id, 401, Value::Null); }
            assert!(f.io.take().is_none(), "retired request was retried");
            assert_eq!(host.all("answer").len(), 1);
            let answer = host.last("answer");
            assert_eq!(answer["status"], 401);
            assert_eq!(answer["heads"], json!({}));
            play.event(&json!({"is":"stopped","n":1}));
            assert_eq!(host.all("stopped").len(), 1);
            assert!(host.all("settled").is_empty());
        }
    }
}

#[test]
fn returning_the_active_loan_drops_its_film_even_after_control_was_revoked() {
    let (mut f, play, host, who) = setup();
    let loan = f.client.loan(as_loan(viewer()), Rc::new(|| {})).unwrap();
    play.start_ready(loan.clone(), movie(), json!(0), json!({}), watch());
    assert!(play.playing().unwrap().same_login(&loan));
    let local = pending_title(&mut f, &play, &host, &who);
    loan.end_loan();
    play.ui.end_loan(&loan);
    assert!(play.playing().is_none());
    assert!(play.command(&json!({"name":"pause"})).is_err());
    play.drop_loan(&loan);
    play.drop_loan(&loan);
    assert_eq!(host.all("closed"), [json!({"do":"closed","n":1})]);
    assert_eq!(host.all("drop"), [json!({"do":"drop","n":1})]);
    assert!(host.all("stopped").is_empty());
    assert!(host.all("outdate").is_empty());
    play.event(&json!({"is":"stopped","n":1}));
    assert_eq!(host.all("stopped"), [json!({"do":"stopped","n":1})]);
    f.reply(local, json!({"ok":watch()}));
    assert_eq!(local_starts(&play), 1, "loan return cancelled a local selection");
}

#[test]
fn late_return_cannot_drop_a_different_loan_for_the_same_profile_or_a_local_film() {
    let (_f, play, host, who) = setup();
    let client = play.ui.client();
    let old = client.loan(as_loan(viewer()), Rc::new(|| {})).unwrap();
    let mut other = as_loan(viewer());
    other["accessToken"] = "other-guest".into();
    other["refreshToken"] = "other-rotation".into();
    let new = client.loan(other, Rc::new(|| {})).unwrap();
    assert!(!old.same_login(&new));
    play.start_ready(old.clone(), movie(), json!(0), json!({}), watch());
    play.start_ready(new.clone(), movie(), json!(0), json!({}), watch());
    old.end_loan();
    play.drop_loan(&old);
    assert!(play.playing().unwrap().same_login(&new));
    play.start_ready(who.clone(), movie(), json!(0), json!({}), watch());
    new.end_loan();
    play.drop_loan(&new);
    play.drop_loan(&who);
    assert!(play.playing().unwrap().same_login(&who));
    assert!(host.all("drop").is_empty());
}
