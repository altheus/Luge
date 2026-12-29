use super::*;

const OFFER: &str = "silo-webos-child-pin-offered-v1";

fn primary() -> Value {
    json!({"id":"primary","name":"Manager","isChild":false,"hasPin":false,"isPrimary":true})
}

fn tile(id: &str, child: bool) -> Value {
    json!({"id":id,"name":id,"isChild":child,"hasPin":false,"isPrimary":false})
}

fn answer(f: &mut Fixture, people: Value) {
    f.tasks.drain();
    let get = f.operation("profiles").0;
    f.reply(get, json!({"ok":people}));
}

fn manage_other(f: &mut Fixture, app: &Entry) -> u64 {
    app.choose("");
    answer(f, json!([primary(), tile("one",false), tile("two",false)]));
    send(app,"act","manageProfiles");
    send(app,"profile","two");
    f.tasks.drain();
    let libraries = f.operation("assignableLibraries").0;
    let edit = f.operation("editableProfiles").0;
    f.reply(libraries, json!({"ok":[{"id":1,"name":"Films","type":"movies"}]}));
    edit
}

fn save_child(f: &mut Fixture, app: &Entry, own: bool) {
    if own { edit_selected(app, f); }
    else {
        let edit = manage_other(f, app);
        f.reply(edit, json!({"ok":{"profiles":[tile("one",false),
            {"id":"two","name":"Other","isChild":false,"hasPin":false,
             "libraryRestrictionsEnabled":true,"allowedLibraryIds":[1],"requestsAllowed":true}]}}));
    }
    app.ui.choose(app.ui.current_panel(),2);
    app.ui.choose(app.ui.current_panel(),5);
    f.tasks.drain();
    let (patch, command) = f.operation("updateProfile");
    assert!(command["fields"]["is_child"] == true);
    f.reply(patch, json!({"ok":null}));
}

#[test]
fn first_pin_offer_requires_one_fresh_adult_and_an_adult_saved_viewer() {
    for case in ["self","changed","missing","unknown","duplicate","conflict","adult"] {
        let (_disk, mut f, app) = saved(false);
        save_child(&mut f, &app, case == "self");
        let mut people = vec![primary(), tile("two",true)];
        match case {
            "missing" => {}
            "unknown" => people.push(json!({"id":"one","hasPin":false})),
            "changed" => people.push(tile("one",true)),
            "duplicate" | "conflict" => people.extend([tile("one",false),tile("one",case == "conflict")]),
            _ => people.push(tile("one",false)),
        }
        answer(&mut f, json!(people));
        let offer = case == "adult";
        assert!(app.ui.panel_is("Set a children's PIN?") == offer, "case {case}");
        assert!(f.saved.store.borrow().get(OFFER).is_some() == offer, "case {case}");
        let restricted = matches!(case, "self" | "changed" | "conflict");
        assert!(f.saved.active().unwrap()["profileIsChild"] == restricted, "case {case}");
    }
}

fn reinstall(f: &Fixture) {
    let same = f.saved.active().unwrap();
    f.saved.edit(|r,s| r.save_session(s,&same,true,true,15)).unwrap();
}

#[test]
fn first_pin_authority_expires_at_each_callback_and_at_derivation_completion() {
    for point in ["reload","offer","confirm","commit","proof","allowed"] {
        let (_disk, mut f, app) = saved(false);
        save_child(&mut f, &app, false);
        if point == "reload" { reinstall(&f); }
        answer(&mut f, json!([primary(),tile("one",false),tile("two",true)]));
        if point == "reload" {
            assert!(app.ui.current_panel() == 0 && f.saved.store.borrow().get(OFFER).is_none());
            continue;
        }
        assert!(app.ui.panel_is("Set a children's PIN?"));
        if point == "offer" { reinstall(&f); }
        app.ui.choose(app.ui.current_panel(),1);
        if point == "offer" { assert!(!app.state.borrow().pad.active()); continue; }
        send(&app, "pin", &"5".repeat(4));
        if point == "confirm" { reinstall(&f); }
        send(&app, "pin", &"5".repeat(4));
        if point == "confirm" {
            f.tasks.drain();
            assert!(f.io.take().is_none() && !app.state.borrow().pad.active());
            continue;
        }
        let (id, work) = derivation(&mut f);
        if point == "commit" { reinstall(&f); }
        if point == "proof" {
            let mut changed = viewer();
            changed["profileToken"] = "different-proof".into();
            f.replace(changed);
        }
        f.io.deliver(id, Reply::Pin(Rc::new(work.run())));
        f.tasks.drain();
        assert!(child::pin_set(&f.saved.store.borrow()) == (point == "allowed"), "case {point}");
    }
}

#[test]
fn chooser_uses_current_child_evidence_even_when_the_atomic_write_fails() {
    let (disk, mut f, app) = saved(false);
    f.saved.store.borrow_mut().set(PIN.into(), "synthetic".into());
    fs::create_dir(disk.0.join("prefs.new")).unwrap();
    app.choose("");
    answer(&mut f, json!([primary(),tile("one",true)]));
    assert!(app.locked() && f.saved.active().unwrap()["profileIsChild"] == true);
    assert!(child::held_by(&f.saved.store.borrow()).is_some());
    send(&app,"profile","primary");
    assert!(app.state.borrow().pad.active());
    fs::remove_dir(disk.0.join("prefs.new")).unwrap();
    f.saved.store.borrow_mut().save();
    let disk = Store::open(vec![disk.0.join("prefs")]);
    let row = account::Registry::default().active(&disk).unwrap().unwrap();
    assert!(row["session"]["profileIsChild"] == true && child::held_by(&disk).is_some());
}

#[test]
fn editable_list_cannot_keep_a_reclassified_viewer_in_an_unlocked_editor() {
    let (_disk, mut f, app) = saved(false);
    f.saved.store.borrow_mut().set(PIN.into(), "synthetic".into());
    let edit = manage_other(&mut f, &app);
    f.reply(edit, json!({"ok":{"profiles":[tile("one",true),tile("two",false)]}}));
    assert!(app.locked() && app.chooser().is_some_and(|who| who.fields()["profileIsChild"] == true));
    assert!(!app.ui.panel_is("Edit Profile"));
    let mut refresh = false;
    while let Some(effect) = app.ui.take() { refresh |= matches!(effect, Effect::PhonesFor); }
    assert!(refresh);
}

#[test]
fn later_metadata_cannot_unlock_a_child_but_verified_selection_still_works() {
    let (_disk, mut f, app) = saved(true);
    chooser(&app, &mut f, false);
    assert!(app.locked() && f.saved.active().unwrap()["profileIsChild"] == true);
    send(&app,"profile","one");
    assert!(app.state.borrow().pad.active());
    approve(&mut f,&app);
    assert!(f.saved.active().unwrap()["profileIsChild"] == false && !app.locked());
}

#[test]
fn self_edit_can_finish_but_cannot_resume_management_under_a_new_child_lock() {
    for case in ["success","refusal","back"] {
        let (_disk, mut f, app) = saved(false);
        f.saved.store.borrow_mut().set(PIN.into(), "synthetic".into());
        edit_selected(&app,&mut f);
        app.ui.choose(app.ui.current_panel(),2);
        app.ui.choose(app.ui.current_panel(),5);
        f.tasks.drain();
        let patch = f.operation("updateProfile").0;
        if case == "back" {
            if app.ui.current_panel() != 0 { app.ui.panel_back(app.ui.current_panel()); }
            else { send(&app, "startBack", ""); }
        }
        let result = if case == "refusal" { json!({"error":{"status":409}}) } else { json!({"ok":null}) };
        f.reply(patch,result);
        assert!(app.locked() && !app.ui.panel_is("Edit Profile"));
        assert!(app.state.borrow().front["title"] != "Manage Profiles");
        answer(&mut f, json!([primary(), tile("one",true)]));
        assert!(app.state.borrow().front["title"] == "Who's watching?");
        send(&app,"act","manageProfiles");
        assert!(app.state.borrow().pad.active());
    }
}

fn restrict(f: &Fixture, app: &Entry) {
    let owner = app.account_lifetime().unwrap();
    let who = app.ui.session().unwrap();
    assert!(observe_profiles(&app.ui, &who, &owner, &[tile("one", true)]).is_some());
    app.restrict_viewer();
    assert!(app.locked());
    assert!(child::pin_set(&f.saved.store.borrow()));
}

#[test]
fn pin_confirmation_must_still_own_the_original_pin_even_after_verification() {
    for existing in [false, true] {
        let (_disk, mut f, app) = saved(existing);
        let result = Rc::new(Cell::new(None));
        let out = result.clone();
        app.edit_child_pin(if existing { "change" } else { "set" }, Rc::new(move |ok| out.set(Some(ok))));
        if existing { approve(&mut f, &app); }
        send(&app, "pin", &"7".repeat(4));
        let replacement = {
            let mut store = f.saved.store.borrow_mut();
            child::begin_set(&store, &"9".repeat(4)).unwrap().run().finish_set(&mut store).unwrap();
            store.get(PIN).unwrap()
        };
        send(&app, "pin", &"7".repeat(4));
        f.tasks.drain();
        if let Some((id, Work::Pin(work))) = f.io.take() {
            f.io.deliver(id, Reply::Pin(Rc::new(work.run())));
            f.tasks.drain();
        }
        assert!(f.saved.store.borrow().get(PIN).as_ref() == Some(&replacement));
        assert!(result.get() == Some(false) && !app.state.borrow().pad.active());
    }
}

#[test]
fn late_sidebar_and_account_actions_ask_again_after_a_child_report() {
    for route in ["sidebar", "switch", "add", "server", "remove"] {
        let (_disk, f, app) = saved(false);
        f.saved.store.borrow_mut().set(PIN.into(), "synthetic".into());
        if route != "sidebar" { away(&f, true); }
        let pick = |n| app.ui.choose(app.ui.current_panel(), n);
        assert!(app.action(if route == "sidebar" { "signOut" } else { "changeAccount" }, &[]));
        if route == "remove" { pick(8); pick(0); }
        restrict(&f, &app);
        pick(match route { "switch" => 4, "add" => 2, "server" => 7, _ => 1 });
        assert!(app.state.borrow().pad.active(), "{route}");
        assert!(app.ui.current_panel() == 0, "{route}");
        send(&app, "pinBack", "");
        assert!(!app.state.borrow().pad.active() && app.locked());
        assert!(f.saved.active().unwrap()["profileIsChild"] == true);
        assert!(f.saved.edit(|r,s| r.saved_accounts(s)).unwrap() == if route == "sidebar" { 1 } else { 2 });
    }
}

#[test]
fn account_panels_never_transfer_to_a_reinstalled_login() {
    for route in ["sidebar", "switch", "add", "server", "remove", "inactive"] {
        let (_disk, f, app) = saved(false);
        away(&f, true);
        assert!(app.action(if route == "sidebar" { "signOut" } else { "changeAccount" }, &[]));
        let pick = |n| app.ui.choose(app.ui.current_panel(), n);
        if matches!(route, "remove" | "inactive") { pick(8); pick(if route == "inactive" { 1 } else { 0 }); }
        if route == "inactive" {
            let other = f.saved.saved(AWAY,"other").unwrap();
            f.saved.edit(|r,s| r.save_session(s,&other,false,true,20)).unwrap();
        } else { reinstall(&f); }
        pick(match route { "switch" => 4, "add" => 2, "server" => 7, _ => 1 });
        assert!(f.saved.edit(|r,s| r.saved_accounts(s)).unwrap() == 2 && app.destination().is_some_and(|d| d.url == HOME && d.live), "{route}");
        assert!(app.state.borrow().front["kind"] == "none", "{route}");
    }
}

#[test]
fn an_approved_sidebar_confirmation_expires_with_its_household_pin() {
    let (_disk, mut f, app) = saved(true);
    assert!(app.action("signOut", &[]));
    approve(&mut f, &app);
    assert!(app.ui.panel_is("Sign out?"));
    f.saved.store.borrow_mut().set(PIN.into(), "replacement".into());
    app.ui.choose(app.ui.current_panel(),1);
    assert!(f.saved.active().is_some() && app.locked());
}

#[test]
fn a_late_server_probe_cannot_move_a_newly_restricted_viewer() {
    let (_disk, mut f, app) = saved(false);
    f.saved.store.borrow_mut().set(PIN.into(), "synthetic".into());
    assert!(app.action("changeAccount", &[]));
    app.ui.choose(app.ui.current_panel(), 4);
    send(&app,"server", AWAY);
    f.tasks.drain();
    let Some((_, Work::Timer(_))) = f.io.take() else { panic!("expected server timeout") };
    let probe = f.operation("checkAddress").0;
    restrict(&f, &app);
    f.reply(probe, json!({"ok":false}));
    assert!(app.state.borrow().pad.active());
    send(&app,"pinBack","");
    assert!(app.destination().is_some_and(|d| d.url == HOME && d.live));
    assert!(app.locked() && app.state.borrow().front["kind"] == "server");
}

#[test]
fn legacy_home_child_report_retires_both_pending_and_accepted_departure_approval() {
    for pending in [true, false] {
        let (_disk, mut f, app) = saved(true);
        let mut legacy = viewer();
        legacy.as_object_mut().unwrap().remove("profileIsChild");
        f.replace(legacy);
        app.enter(true);
        f.tasks.drain();
        let _quality = f.fetch();
        app.ui.begin_page("rails","home");
        app.ui.page("rails","home",json!({}));
        f.tasks.drain();
        let profiles = f.operation("profiles").0;

        assert!(app.action("signOut", &[]));
        assert!(app.state.borrow().pad.active() && app.allows_phone_rebind());
        send(&app, "pin", &"5".repeat(4));
        let (id, work) = derivation(&mut f);
        let mut reply = Some(Reply::Pin(Rc::new(work.run())));
        if !pending {
            f.io.deliver(id, reply.take().unwrap());
            f.tasks.drain();
            assert!(app.ui.panel_is("Sign out?"));
        }
        f.reply(profiles, json!({"ok":[tile("one",true)]}));
        assert!(f.saved.active().unwrap()["profileIsChild"] == true);
        if pending {
            f.io.deliver(id, reply.take().unwrap());
            f.tasks.drain();
            assert!(app.ui.current_panel() == 0 && !app.state.borrow().pad.active());
        } else {
            app.ui.choose(app.ui.current_panel(),1);
            assert!(app.state.borrow().pad.active());
            send(&app,"pinBack","");
        }
        assert!(app.locked() && f.saved.active().is_some() && child::pin_set(&f.saved.store.borrow()));
        assert!(f.io.take().is_none());
    }
}

#[test]
fn legacy_home_metadata_only_rebinds_phones_on_the_original_app_front() {
    for case in ["home","chooser","conflict","proof"] {
        let (_disk, mut f, app) = saved(false);
        let mut legacy = viewer();
        legacy.as_object_mut().unwrap().remove("profileIsChild");
        f.replace(legacy.clone());
        app.enter(false);
        f.tasks.drain();
        let _quality = f.fetch();
        app.ui.begin_page("rails","home");
        app.ui.page("rails","home",json!({}));
        f.tasks.drain();
        let pending = f.operation("profiles").0;
        if case == "chooser" {
            app.action("profiles",&[]);
            answer(&mut f, json!([primary(),tile("one",true)]));
            assert!(!app.allows_phone_rebind() && app.chooser().is_some());
        }
        if case == "proof" {
            legacy["profileToken"] = "new-proof".into();
            f.replace(legacy);
        }
        while app.ui.take().is_some() {}
        let mut list = vec![tile("one",case == "proof")];
        if case == "conflict" { list.push(tile("one",true)); }
        f.reply(pending, json!({"ok":list}));
        let mut rebound = false;
        while let Some(effect) = app.ui.take() { rebound |= matches!(effect, Effect::PhonesFor); }
        let live = f.saved.active().unwrap();
        match case {
            "home" => assert!(live["profileIsChild"] == false && rebound && app.allows_phone_rebind()),
            "chooser" => assert!(live["profileIsChild"] == true && !rebound && !app.allows_phone_rebind()),
            "conflict" => assert!(live["profileIsChild"] == true && rebound),
            _ => assert!(live.get("profileIsChild").is_none() && !rebound && live["profileToken"] == "new-proof"),
        }
    }
}

#[test]
fn a_post_save_child_chooser_handles_the_next_tile_as_a_real_profile_choice() {
    let (_disk, mut f, app) = saved(false);
    f.saved.store.borrow_mut().set(PIN.into(),"synthetic".into());
    save_child(&mut f, &app, false);
    answer(&mut f, json!([primary(),tile("one",true),tile("two",true)]));
    assert!(app.state.borrow().front["title"] == "Who's watching?");
    assert!(!app.allows_phone_rebind() && app.locked() && app.ui.current_panel() == 0);
    send(&app, "profile", "primary");
    assert!(app.state.borrow().pad.active());
    send(&app, "pinBack", "");
    f.tasks.drain();
    assert!(f.io.take().is_none() && f.saved.active().unwrap()["profileId"] == "one");
    assert!(app.state.borrow().front["title"] == "Who's watching?" && app.locked());
}

#[test]
fn first_pin_offer_allows_a_real_rotation_but_not_renewed_navigation_or_a_child() {
    for change in ["choice", "child", "rotation"] {
        let (_disk, mut f, app) = saved(false);
        save_child(&mut f, &app, false);
        answer(&mut f, json!([primary(),tile("one",false),tile("two",true)]));
        assert!(app.ui.panel_is("Set a children's PIN?"));
        let offer = app.ui.current_panel();
        let who = app.ui.session().unwrap();
        let login = app.account_lifetime().unwrap();
        let downgrade = || {
            let restricted = observe_profiles(&app.ui,&who,&login,&[tile("one",true)]).unwrap();
            assert!(restricted.fields()["profileIsChild"] == true);
            app.restrict_viewer();
        };
        match change {
            "choice" => { app.action("doneManaging", &[]); }
            "child" => downgrade(),
            _ => {
                let read = who.clone();
                let result = f.launch(|client| async move { client.call(&read,"profiles",json!({})).await });
                let first = f.operation("profiles").0;
                f.reply(first,json!({"error":{"status":401}}));
                let renew = f.operation("renew").0;
                f.reply(renew,json!({"ok":{"accessToken":"renewed","refreshToken":"replacement"}}));
                let (retry, command) = f.operation("profiles");
                assert!(command["access"] == "renewed");
                f.reply(retry,json!({"ok":[]}));
                assert!(result.take().is_ok());
            }
        }
        app.ui.choose(offer,1);
        assert!(app.state.borrow().pad.active() == (change == "rotation"));
        if change == "rotation" {
            send(&app,"pin",&"7".repeat(4));
            downgrade();
            assert!(!app.state.borrow().pad.active());
            send(&app,"pin",&"7".repeat(4));
            f.tasks.drain();
            assert!(f.io.take().is_none());
        }
        assert!(!child::pin_set(&f.saved.store.borrow()));
    }
}

#[test]
fn home_removal_server_cleans_live_and_expired_rows_only_after_commit() {
    for blocked in [true, false] {
        let (disk, f, app) = saved(false);
        away(&f, true);
        let mut store = f.saved.store.borrow_mut();
        let mut rows: Value = serde_json::from_str(&store.get(SERVERS).unwrap()).unwrap();
        rows[1]["accounts"][0]["session"]["profileId"] = json!("away");
        rows[1]["accounts"].as_array_mut().unwrap().push(json!({"id":"c","userId":"expired"}));
        store.set(SERVERS.into(), rows.to_string());
        let layout = |url: &str, user: &str| format!("luge-home-sections-v2|{}", json!([url,user,"p"]));
        let gone = [layout(AWAY,"other"), layout(AWAY,"expired"),
            format!("luge-recent-searches-v1|{AWAY}|expired|p"),
            format!("silo-webos-home-sections.{AWAY}.away")];
        let keep = [layout(HOME,"reader"), layout(&format!("{AWAY}/more"),"other"),
            format!("luge-recent-searches-v1|{HOME}|reader|p")];
        for key in gone.iter().chain(keep.iter()) { store.set(key.clone(), "old".into()); }
        store.save();
        drop(store);
        if blocked { fs::create_dir(disk.0.join("prefs.new")).unwrap(); }
        assert!(app.action("changeAccount", &[]));
        for n in [9, 1, 1] { app.ui.choose(app.ui.current_panel(), n); }
        assert!(f.saved.active().unwrap()["userId"] == "reader");
        assert!(f.saved.edit(|r,s| r.saved_accounts(s)).unwrap() == if blocked { 3 } else { 1 });
        let store = f.saved.store.borrow();
        assert!(gone.iter().all(|k| store.get(k).is_some() == blocked));
        assert!(keep.iter().all(|k| store.get(k).is_some()));
    }
}

#[test]
fn home_removal_server_preserves_expired_alias_ownership() {
    let (_disk, f, app) = saved(false);
    away(&f, true);
    let mut store = f.saved.store.borrow_mut();
    let mut rows: Value = serde_json::from_str(&store.get(SERVERS).unwrap()).unwrap();
    rows.as_array_mut().unwrap().push(json!({
        "id":"alias","url":format!("{AWAY}/"),"name":"Alias",
        "accounts":[{"id":"retired","userId":"other"}]
    }));
    store.set(SERVERS.into(), rows.to_string());
    let keys = [format!("luge-home-sections-v2|{}", json!([AWAY,"other","p"])),
        format!("luge-recent-searches-v1|{AWAY}|other|p")];
    for key in &keys { store.set(key.clone(), "keep".into()); }
    store.save();
    drop(store);
    assert!(app.action("changeAccount", &[]));
    for n in [11, 1, 1] { app.ui.choose(app.ui.current_panel(), n); }
    let servers = f.saved.edit(|r,s| r.all(s)).unwrap();
    assert!(servers.len() == 2 && servers.iter().any(|r| r["id"] == "alias"));
    assert!(f.saved.active().unwrap()["userId"] == "reader");
    assert!(keys.iter().all(|k| f.saved.store.borrow().get(k).is_some()));
}
