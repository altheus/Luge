use super::*;

fn grant(n: u64) -> Value {
    json!({"do":"lend","lent":n,"serverUrl":HOME,"userId":"guest","username":"Viewer",
        "profileId":"borrowing","profileToken":"synthetic-proof",
        "accessToken":"guest-access","refreshToken":"guest-refresh"})
}

fn guest(f: &mut Fixture, host: &Desk, app: &Phone) -> Session {
    app.wire(&grant(1));
    host.ready.set(10);
    app.wire(&json!({"do":"start","n":10,"lent":1,"contentId":"movie","choices":{}}));
    f.tasks.drain();
    let (id, command) = f.operation("catalogItem");
    assert!(command["profile"]["id"] == "borrowing" && command.get("library").is_none());
    f.reply(id, json!({"ok":{"content_id":"movie","type":"movie"}}));
    let who = host.playing().unwrap();
    assert!(who.temporary() && who.fields().get("accessToken").is_none());
    who
}

#[test]
fn an_unused_late_approval_returns_only_to_its_issuer() {
    let (mut f, _, app) = setup(false);
    f.saved.store.borrow_mut().remove("silo-webos-servers-v1");
    app.expired(HOME, "reader");
    let mut next = viewer();
    next["serverUrl"] = "https://another.test".into();
    f.replace(next);
    app.wire(&grant(3));
    f.tasks.drain();
    let Some((id, Work::Silo { server, command, .. })) = f.io.take() else { panic!("expected loan return") };
    assert!(server == HOME && command["op"] == "signOut" && command["profiles"] == false
        && command["refresh"] == "guest-refresh");
    f.reply(id, json!({"error":{"network":true}}));
    assert!(f.saved.active().unwrap()["serverUrl"] == "https://another.test" && f.io.take().is_none());
}

#[test]
fn no_page_action_or_incomplete_approval_can_end_a_saved_grant() {
    let (mut f, desk, app) = setup(false);
    let local = f.client.session().unwrap();
    app.away();
    assert!(!app.action("__phones", &[grant(1)]));
    for (n, field, value) in [(2,"accessToken","initial"),(3,"refreshToken","before"),
        (4,"profileToken",""),(5,"serverUrl","file:///tmp"),(6,"userId",""),
        (7,"accessToken","before"),(8,"refreshToken","initial")] {
        let mut loan = grant(n);
        loan[field] = value.into();
        app.wire(&loan);
    }
    let mut invalid = grant(9);
    invalid["temporary"] = false.into();
    app.wire(&invalid);
    f.tasks.drain();
    assert!(desk.last("refused").is_some() && f.io.take().is_none());
    assert!(f.client.check(&local).is_ok() && f.saved.active().unwrap() == viewer());
}

#[test]
fn control_is_revoked_immediately_but_both_native_stops_must_precede_logout() {
    let (mut f, desk, app) = setup(false);
    let who = guest(&mut f, &desk, &app);
    app.opened(11, &who, "movie", json!({}));
    app.closed(11, &who);
    app.opened(12, &who, "next", json!({}));
    assert!(desk.last("player").unwrap()["lent"] == 1);
    app.wire(&json!({"do":"end","lent":1,"stop":true}));
    app.wire(&json!({"do":"end","lent":1,"stop":true}));
    assert!(who.ended() && desk.dropped.borrow().as_slice() == [false, true]);
    app.wire(&json!({"do":"command","n":20,"command":{"name":"pause"}}));
    assert!(desk.commands.get() == 0);
    app.closed(12, &who);
    app.stopped(12, &who);
    app.stopped(11, &f.client.session().unwrap());
    f.tasks.drain();
    assert!(f.io.take().is_none());
    app.stopped(11, &who);
    app.stopped(11, &who);
    f.tasks.drain();
    let (id, command) = f.operation("signOut");
    assert!(command["profiles"] == false && command["refresh"] == "guest-refresh");
    f.reply(id, json!({"ok":{"ended":true}}));
    assert!(f.io.take().is_none() && f.saved.active().unwrap() == viewer());
}

#[test]
fn returned_loan_waits_for_pending_rotation_and_never_uses_the_tv_grant() {
    let (mut f, desk, app) = setup(false);
    app.wire(&grant(1));
    app.wire(&json!({"do":"start","n":4,"lent":1,"contentId":"movie"}));
    f.tasks.drain();
    let request = f.operation("catalogItem").0;
    f.reply(request, json!({"error":{"status":401}}));
    let rotate = f.operation("renew").0;
    app.wire(&json!({"do":"end","lent":1,"stop":true}));
    f.tasks.drain();
    assert!(f.io.take().is_none());
    f.reply(rotate, json!({"ok":{"accessToken":"new-guest","refreshToken":"rotated-guest"}}));
    let (id, command) = f.operation("signOut");
    assert!(command["refresh"] == "rotated-guest" && command["profiles"] == false);
    f.reply(id, json!({"ok":{"ended":true}}));
    assert!(desk.starts.borrow().is_empty() && f.saved.active().unwrap() == viewer());
}

#[test]
fn a_refused_loan_retires_only_its_number_and_cannot_drop_local_playback() {
    let (mut f, desk, app) = setup(false);
    desk.install(f.client.session().unwrap());
    app.wire(&grant(1));
    app.wire(&json!({"do":"start","n":4,"lent":1,"contentId":"movie"}));
    f.tasks.drain();
    let request = f.operation("catalogItem").0;
    f.reply(request, json!({"error":{"status":401}}));
    let rotate = f.operation("renew").0;
    f.reply(rotate, json!({"error":{"status":401}}));
    assert!(desk.last("refused").unwrap()["n"] == 1);
    app.wire(&json!({"do":"end","lent":1,"stop":true}));
    assert!(desk.dropped.borrow().is_empty() && f.saved.active().unwrap() == viewer());
}

#[test]
fn a_missing_loan_or_withdrawn_approval_never_falls_back_to_tv_playback() {
    let (mut f, desk, app) = setup(false);
    app.wire(&json!({"do":"start","n":4,"lent":100,"contentId":"movie"}));
    f.tasks.drain();
    assert!(f.io.take().is_none() && desk.last("failed").unwrap()["n"] == 4);
    app.wire(&grant(2));
    app.wire(&json!({"do":"start","n":5,"lent":2,"contentId":"movie"}));
    desk.ready.set(5);
    f.tasks.drain();
    let request = f.operation("catalogItem").0;
    app.wire(&json!({"do":"end","lent":2,"stop":false}));
    f.reply(request, json!({"ok":{"content_id":"movie","type":"movie"}}));
    assert!(desk.starts.borrow().is_empty() && desk.dropped.borrow().is_empty());
}

#[test]
fn old_close_balances_the_loan_once_without_retiring_the_replacement() {
    let (mut f, desk, app) = setup(false);
    let who = guest(&mut f, &desk, &app);
    app.opened(11, &who, "movie", json!({}));
    app.opened(12, &who, "next", json!({}));
    app.closed(11, &who);
    app.closed(11, &who);
    assert!(desk.last("closed").unwrap() == json!({"do":"closed","n":11,"lent":1}));
    assert!(desk.orders.borrow().iter().filter(|order| order["do"] == "closed").count() == 1);
    desk.snap.replace(Some(json!({"isPlaying":true})));
    app.wire(&json!({"do":"look"}));
    assert!(desk.last("film").unwrap()["n"] == 12);
}

#[test]
fn decline_rechecks_the_current_grants_before_the_queued_request() {
    let (mut f, _, app) = setup(false);
    app.away();
    let mut late = grant(1);
    late["userId"] = viewer()["userId"].clone();
    app.wire(&late);
    let mut replacement = viewer();
    replacement["accessToken"] = late["accessToken"].clone();
    replacement["refreshToken"] = late["refreshToken"].clone();
    f.replace(replacement.clone());
    let saved = f.client.session().unwrap();
    f.tasks.drain();
    assert!(f.io.take().is_none() && f.client.check(&saved).is_ok());
    assert!(f.saved.active().unwrap() == replacement);
}

#[test]
fn refresh_refusal_stops_the_revoked_run_once_before_returning_the_loan() {
    let (mut f, desk, app) = setup(false);
    let who = guest(&mut f, &desk, &app);
    app.opened(11, &who, "movie", json!({}));
    let caller = who.clone();
    let read = f.launch(|client| async move { client.get(&caller, "/details").await });
    let request = f.fetch().0;
    f.answer(request, 401, Value::Null);
    let renew = f.operation("renew").0;
    f.reply(renew, json!({"error":{"status":401}}));
    assert!(read.take().is_err() && desk.last("refused").unwrap()["n"] == 1);
    assert!(who.ended() && desk.playing().is_none() && desk.playing.borrow().is_some());

    for _ in 0..2 { app.wire(&json!({"do":"end","lent":1,"stop":true})); }
    assert!(desk.dropped.borrow().as_slice() == [false, true] && desk.playing.borrow().is_none());
    assert!(desk.retired.borrow().len() == 1 && desk.retired.borrow()[0].same_login(&who));
    app.closed(11, &who);
    f.tasks.drain();
    assert!(f.io.take().is_none());
    app.stopped(11, &who);
    f.tasks.drain();
    let (id, command) = f.operation("signOut");
    assert!(command["refresh"] == "guest-refresh" && command["profiles"] == false);
    f.reply(id, json!({"ok":{"ended":true}}));
    assert!(f.io.take().is_none() && f.saved.active().unwrap() == viewer());
}

#[test]
fn retiring_a_loan_cleans_up_only_that_identity_even_without_a_stop() {
    for stop in [false, true] {
        let (mut f, desk, app) = setup(false);
        let first = guest(&mut f, &desk, &app);
        let mut next = grant(2);
        next["accessToken"] = "next-guest".into();
        next["refreshToken"] = "next-rotation".into();
        app.wire(&next);
        desk.ready.set(20);
        app.wire(&json!({"do":"start","n":20,"lent":2,"contentId":"second"}));
        f.tasks.drain();
        let id = f.operation("catalogItem").0;
        f.reply(id, json!({"ok":{"content_id":"second","type":"movie"}}));
        let second = desk.playing().unwrap();
        assert!(!first.same_login(&second) && first.fields() == second.fields());
        app.wire(&json!({"do":"end","lent":1,"stop":stop}));
        assert!(first.ended() && desk.playing().unwrap().same_login(&second));
        assert!(desk.dropped.borrow().as_slice() == [false, false]);
        assert!(desk.retired.borrow().len() == 1 && desk.retired.borrow()[0].same_login(&first));
    }
}

#[test]
fn a_pending_loan_rotation_cannot_return_the_saved_pair() {
    let (mut f, desk, app) = setup(false);
    let saved = f.client.session().unwrap();
    app.wire(&grant(1));
    app.wire(&json!({"do":"start","n":4,"lent":1,"contentId":"movie"}));
    f.tasks.drain();
    let request = f.operation("catalogItem").0;
    f.reply(request, json!({"error":{"status":401}}));
    let rotate = f.operation("renew").0;
    app.wire(&json!({"do":"end","lent":1,"stop":true}));
    f.tasks.drain();
    assert!(f.io.take().is_none());
    f.reply(rotate, json!({"ok":{"accessToken":"initial","refreshToken":"before"}}));
    let (id, command) = f.operation("signOut");
    assert!(command["access"] == "guest-access" && command["refresh"] == "guest-refresh"
        && command["profiles"] == false);
    f.reply(id, json!({"ok":{"ended":true}}));
    assert!(f.io.take().is_none() && f.client.check(&saved).is_ok());
    assert!(desk.starts.borrow().is_empty() && f.saved.active().unwrap() == viewer());
}

#[test]
fn only_the_newest_borrowed_catalog_answer_can_replace_local_playback() {
    let (mut f, desk, app) = setup(false);
    desk.install(app.ui.session().unwrap());
    app.wire(&grant(1));
    let launch = |f: &mut Fixture, n: u64, title: &str| {
        desk.ready.set(n);
        app.wire(&json!({"do":"start","n":n,"lent":1,"contentId":title}));
        f.tasks.drain();
        let (id, command) = f.operation("catalogItem");
        assert!(command["profile"]["id"] == "borrowing");
        id
    };
    let old = launch(&mut f,1,"old");
    let new = launch(&mut f,2,"new");
    f.reply(new,json!({"ok":{"content_id":"new","type":"movie"}}));
    f.reply(old,json!({"ok":{"content_id":"old","type":"movie"}}));
    let other = launch(&mut f,3,"other");
    let mut next = viewer();
    next["profileId"] = "different".into();
    f.replace(next);
    f.reply(other,json!({"ok":{"content_id":"other","type":"movie"}}));
    let starts = desk.starts.borrow();
    assert!(starts.len() == 1 && starts[0]["item"]["Id"] == "new");
    assert!(desk.dropped.borrow().as_slice() == [false]);
    assert!(desk.last("failed").unwrap()["n"] == 3);
}
