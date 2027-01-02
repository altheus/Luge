//! Use the same entry queue as the TV, with synthetic Silo replies.
use super::*;
use crate::store::cxgx::fixture::Peer;

fn account(session: Option<Value>) -> (Disk, Peer, Fixture, Entry) {
    let path = std::env::temp_dir().join(crate::core::random(16).unwrap());
    fs::create_dir_all(path.join("developer/temp")).unwrap();
    let peer = Peer::without_keys();
    let mut store = Store::from_service(&path, peer.clone()).unwrap();
    if let Some(session) = session {
        fixture::seed(&mut store, session);
        let rows = store.get(SERVERS).unwrap();
        assert!(store.first_login(&json!([[SERVERS,rows]]).to_string()));
        drop(store);
        store = Store::from_service(&path, peer.clone()).unwrap();
    }
    let f = Fixture::new(viewer());
    f.saved.store.replace(store);
    let app = Entry::new(Ui::fixture(&f));
    (Disk(path), peer, f, app)
}

fn signed_in(app: &Entry, login: &Value) -> Result<()> {
    app.ui.saved().edit(|reg, store| reg.upsert(store, HOME, None, app.ui.now())).unwrap();
    app.signed_in(&signin::Login::capture(app).unwrap(), login)
}

#[test]
fn a_new_login_and_a_restart_both_wait_for_silo_and_its_profile_pin() {
    for cold in [false, true] {
        let (_disk, _peer, mut f, app) = account(cold.then(viewer));
        app.begin("");
        if !cold {
            assert!(app.state.borrow().front["kind"] == "server");
            assert!(signed_in(&app, &viewer()).is_ok());
            assert!(f.saved.active().unwrap().get("profileId").is_none());
        }
        no_home(&app);
        f.tasks.drain();
        let id = f.operation("profiles").0;
        no_home(&app);
        f.reply(id, json!({"ok":[{"id":"one","name":"Junior","isChild":true,"hasPin":true}]}));
        assert!(app.state.borrow().front["kind"] == "profiles");
        send(&app, "profile", "one");
        assert!(app.state.borrow().front["kind"] == "pin");
        no_home(&app);
        send(&app, "pin", &"6".repeat(4));
        f.tasks.drain();
        let verify = f.operation("verifyPin").0;
        no_home(&app);
        f.reply(verify, json!({"ok":"verified"}));
        assert!(app.state.borrow().front["kind"] == "none");
        let active = f.saved.active().unwrap();
        assert!(active["profileIsChild"] == true && active["profileToken"] == "verified");
        assert!(child::held_by(&f.saved.store.borrow()).is_some());
    }
}

#[test]
fn ambiguous_profile_replies_and_borrowed_grants_admit_no_viewer() {
    let (_disk, _peer, f, app) = account(None);
    app.begin("");
    assert!(signed_in(&app, &fixture::as_loan(viewer())).is_err());
    assert!(f.saved.active().is_none());
    no_home(&app);
    let (_disk, _peer, mut queue, start) = account(Some(viewer()));
    let tile = json!({"id":"one","name":"Junior","isChild":true,"hasPin":true});
    for reply in [
        json!([{"id":"one","name":"Viewer","hasPin":false}]),
        json!([{"id":"one","name":"Viewer","isChild":false}]),
        json!([{"id":"one","name":"Viewer","isChild":false,"hasPin":false},tile]),
        json!([tile,{"id":"two","name":"Viewer","isChild":"true","hasPin":false}]),
        json!([{"id":" ","name":"Viewer","isChild":false,"hasPin":false}]),
        json!([]),
    ] {
        start.begin("");
        queue.tasks.drain();
        let id = queue.operation("profiles").0;
        queue.reply(id, json!({"ok":reply}));
        assert!(start.state.borrow().people.is_empty());
        assert!(start.chooser().is_none());
        send(&start, "profile", "one");
        no_home(&start);
    }

}

fn restart(disk: &Disk, peer: &Peer) -> (Fixture, Entry) {
    let store = Store::from_service(&disk.0, peer.clone()).unwrap();
    let f = Fixture::new(viewer());
    f.saved.store.replace(store);
    let app = Entry::new(Ui::fixture(&f));
    app.begin("");
    (f, app)
}

#[test]
fn signed_out_stays_signed_out_and_a_revoked_old_copy_cannot_resume() {
    let (disk, peer, mut f, app) = account(None);
    app.begin("");
    signed_in(&app, &viewer()).unwrap();
    f.tasks.drain();
    let profiles = f.operation("profiles").0;
    f.reply(profiles, json!({"ok":[{"id":"one","name":"Reader","isChild":false,"hasPin":false}]}));
    send(&app, "profile", "one");
    assert!(app.state.borrow().front["kind"] == "none");
    drop((app, f));

    let (mut f, app) = restart(&disk, &peer);
    f.tasks.drain();
    no_home(&app);
    let (renew, request) = f.operation("renew");
    assert!(request["refresh"] == "before");
    f.reply(renew, json!({"ok":{"accessToken":"renewed","refreshToken":"replacement"}}));
    let profiles = f.operation("profiles").0;
    no_home(&app);
    f.reply(profiles, json!({"ok":[{"id":"one","name":"Reader","isChild":false,"hasPin":false}]}));
    let prior = peer.0.lock().unwrap().object.clone();
    let current = f.saved.active().unwrap();
    app.end_sign_in(&current).unwrap();
    assert!(f.saved.active().is_none());
    f.tasks.drain();
    let (ticket, request) = f.operation("signOut");
    assert!(request["refresh"] == "replacement" && request["profiles"] == true);
    f.reply(ticket, json!({"ok":{"ended":true,"profiles":["one"]}}));
    drop((app, f));
    let (mut f, app) = restart(&disk, &peer);
    f.tasks.drain();
    assert!(f.saved.active().is_none());
    // The address is remembered. The only traffic after sign-out is
    // public setup and the request for a new sign-in code.
    for op in ["needsSetup", "invites", "pair"] {
        let (_, request) = f.operation(op);
        assert!(request.get("access").is_none() && request.get("refresh").is_none());
    }
    assert!(f.io.take().is_none());
    no_home(&app);
    drop((app, f));

    // The database alone does not establish freshness. A revoked refresh
    // grant must fail before any profile, Home or phone access.
    peer.0.lock().unwrap().object = prior;
    let (mut f, app) = restart(&disk, &peer);
    f.tasks.drain();
    let renew = f.operation("renew").0;
    f.reply(renew, json!({"error":{"status":401}}));
    assert!(f.saved.active().is_none());
    assert!(f.io.take().is_none());
    no_home(&app);
}

#[test]
fn failed_remote_logout_explains_how_to_retire_the_session() {
    let (_disk, _peer, mut f, app) = account(Some(viewer()));
    let gone = f.saved.active().unwrap();
    app.end_sign_in(&gone).unwrap();
    f.tasks.drain();
    let id = f.operation("signOut").0;
    f.reply(id, json!({"ok":{"ended":false,"profiles":[]}}));
    assert!(f.saved.active().is_none());
    let mut warned = false;
    while let Some(effect) = app.ui.take() {
        if let Effect::Notice(words) = effect { warned |= words.contains("Silo") && words.contains("session"); }
    }
    assert!(warned);
}

#[test]
fn an_expired_child_login_keeps_its_lock_across_restart_and_new_authentication() {
    let mut restricted = viewer();
    restricted["profileIsChild"] = true.into();
    let (disk, peer, f, app) = account(Some(restricted));
    f.saved.edit(|reg, store| {
        child::begin_set(store, &"5".repeat(4)).unwrap().run().finish_set(store).unwrap();
        child::note_current_profile(reg, store).unwrap();
        reg.clear_session(store, HOME, Some("reader")).unwrap();
    });
    let original = f.saved.store.borrow().get(PIN);
    assert!(app.locked() && original.is_some());
    drop((f, app));
    let (mut f, app) = restart(&disk, &peer);
    assert!(app.locked() && f.saved.active().is_none());
    let login = signin::Login::capture(&app).unwrap();
    assert!(app.signed_in(&login, &viewer()).is_ok());
    assert!(app.locked());
    f.tasks.drain();
    let profiles = f.operation("profiles").0;
    f.reply(profiles, json!({"ok":[{"id":"adult","name":"Reader","isChild":false,"hasPin":false}]}));
    send(&app, "profile", "adult");
    assert!(app.state.borrow().pad.active());
    assert!(f.saved.store.borrow().get(PIN) == original);
    assert!(child::held_by(&f.saved.store.borrow()).is_some());
    no_home(&app);
    approve(&mut f, &app);
    assert!(app.state.borrow().front["kind"] == "none");
    assert!(f.saved.active().unwrap()["profileIsChild"] == false);
}

#[test]
fn sign_in_without_a_usable_grant_cannot_create_storage() {
    for field in ["accessToken","refreshToken"] {
        for missing in [Value::Null, json!(""), json!("  ")] {
            let (_disk, peer, f, app) = account(None);
            app.begin("");
            let mut login = viewer();
            login[field] = missing;
            assert!(signed_in(&app, &login).is_err());
            assert!(f.saved.active().is_none());
            assert!(peer.0.lock().unwrap().object.is_none());
            no_home(&app);
        }
    }
}

#[test]
fn a_retained_lock_blocks_even_a_second_begin_and_survives_restart() {
    let (disk, peer, mut f, app) = account(None);
    let internal = disk.0.join("internal");
    fs::create_dir(&internal).unwrap();
    let mut prior = Store::open(vec![internal.join(".io.github.altheus.luge-spool.json")]);
    child::begin_set(&prior,"4321").unwrap().run().finish_set(&mut prior).unwrap();
    f.saved.store.replace(Store::from_service(&disk.0, peer.clone()).unwrap());
    app.begin("");
    signed_in(&app, &viewer()).unwrap();
    assert!(f.saved.store.borrow().pin_required());
    assert!(!app.allows_phone_rebind());
    app.begin("");
    app.choose("");
    f.tasks.drain();
    assert!(f.io.take().is_none());
    no_home(&app);
    assert!(!f.saved.store.borrow_mut().confirm_pin("1234", 10000).unwrap());
    let saved = f.saved.store.borrow().get("silo-webos-child-pin-tries-v1");
    assert!(saved.is_some());
    drop((app, f));
    let (mut f, app) = restart(&disk, &peer);
    assert!(f.saved.store.borrow().pin_required());
    assert!(f.saved.store.borrow().get("silo-webos-child-pin-tries-v1") == saved);
    f.tasks.drain();
    assert!(f.io.take().is_none());
    no_home(&app);
    assert!(f.saved.store.borrow_mut().confirm_pin("4321", 500000).unwrap());
    app.begin("");
    f.tasks.drain();
    no_home(&app);
    let id = f.operation("renew").0;
    f.reply(id, json!({"ok":{"accessToken":"new","refreshToken":"updated"}}));
    let _ = f.operation("profiles");
    no_home(&app);
    let next = Store::from_service(&disk.0,peer).unwrap();
    assert!(!next.pin_required() && child::pin_set(&next));
}

#[test]
fn recovery_needs_exact_readback_and_reopens_only_the_new_snapshot() {
    for interrupt in [false,true] {
        let mut old = viewer();
        old["profileIsChild"]=true.into();
        let (disk,peer,f,_) = account(Some(old));
        {
            let mut db=peer.0.lock().unwrap();
            db.lose_reply = !interrupt;
            db.interrupt = interrupt;
        }
        let result=f.saved.edit(|reg,s|reg.relocate(s,&grant(AWAY,"other"),88));
        assert_eq!(result.is_err(),interrupt);
        assert_eq!(f.saved.store.borrow().fenced(),interrupt);
        if interrupt {
            let mut db=peer.0.lock().unwrap();
            db.interrupt=false;
            db.unavailable=false;
        }
        let store=Store::from_service(&disk.0,peer.clone()).unwrap();
        let mut reg=account::Registry::default();
        assert!(account::network_disabled(&store));
        assert!(reg.session_for(&store,HOME,"reader").unwrap().is_none());
        assert!(reg.active(&store).unwrap().unwrap()["session"]["userId"]=="other");
    }
}
