use super::*;

#[test]
fn back_from_unsigned_destination_retires_device_code_before_reloading_cached_profiles() {
    let (_disk, mut f, app) = saved(false);
    away(&f, false);
    chooser(&app, &mut f, false);
    app.change_account();
    app.ui.choose(app.ui.current_panel(), 4);
    assert!(app.state.borrow().front["kind"] == "code");
    let old = app.state.borrow().revision;
    send(&app, "startBack", "");
    assert!(app.destination().unwrap().url == HOME);
    app.action("startAction", &[json!(old), json!("password")]);
    send(&app, "typed", "viewer");
    send(&app, "typed", "synthetic");
    assert!(app.state.borrow().revision != old && app.state.borrow().front["kind"] == "wait");
    f.tasks.drain();
    let _ = f.operation("profiles");
    assert!(f.io.take().is_none());
}

#[test]
fn a_code_screen_cannot_start_password_entry_for_a_replaced_selection() {
    let (_disk, mut f, app) = saved(false);
    away(&f, false);
    f.saved.edit(|r,s| r.activate(s, "second", 1)).unwrap();
    app.current_code(false);
    f.saved.edit(|r,s| r.activate(s, "local", 2)).unwrap();
    send(&app, "password", "");
    send(&app, "typed", "viewer");
    send(&app, "typed", "synthetic");
    f.tasks.drain();
    while let Some((_, work)) = f.io.take() {
        if let Work::Silo { command, .. } = work { assert!(command["op"] != "password"); }
    }
}

fn confirm_delete(app: &Entry) {
    app.ui.choose(app.ui.current_panel(), 6);
    app.ui.choose(app.ui.current_panel(), 1);
}

fn assert_deselected(disk: &Disk) {
    let store = Store::open(vec![disk.0.join("prefs")]);
    let mut reg = account::Registry::default();
    let row = reg.active(&store).unwrap().unwrap();
    let who = &row["session"];
    assert!(who["userId"] == "reader" && who["refreshToken"] == "before");
    for key in ["profileId", "profileToken", "profileAvatar", "profileIsChild", "profileMetadataLoaded"] {
        assert!(who.get(key).is_none());
    }
    assert!(reg.at_launch(&store, 10, false) == Ok(profile::Destination::Profiles));
}

#[test]
fn selected_delete_is_durable_before_the_request_and_back_cannot_restore_the_tile() {
    let (disk, mut f, app) = saved(false);
    edit_selected(&app, &mut f);
    confirm_delete(&app);
    f.tasks.drain();
    let (remove, args) = f.operation("deleteProfile");
    assert!(args["manager"]["id"] == "primary" && args["id"] == "one");
    assert_deselected(&disk);
    send(&app, "startBack", "");
    f.tasks.drain();
    // Never draw a profile list fetched before deletion settled.
    assert!(f.io.take().is_none());
    f.reply(remove, json!({"ok":null}));
    assert_deselected(&disk);
    let list = f.operation("profiles").0;
    f.reply(list, json!({"ok":[]}));
    assert!(app.state.borrow().front["kind"] == "profiles");
    no_home(&app);
}

#[test]
fn refused_local_clear_keeps_the_selection_and_never_issues_delete() {
    let (disk, mut f, app) = saved(false);
    edit_selected(&app, &mut f);
    let before = f.saved.store.borrow().get(SERVERS);
    fs::create_dir(disk.0.join("prefs.new")).unwrap();
    confirm_delete(&app);
    f.tasks.drain();
    assert!(f.io.take().is_none() && app.ui.panel_is("Edit Profile"));
    assert!(f.saved.store.borrow().get(SERVERS) == before);
    assert!(f.saved.active().unwrap()["profileToken"] == "profile-one");
}

#[test]
fn a_lost_delete_reply_leaves_the_child_owner_held_through_restart() {
    let (disk, mut f, app) = saved(true);
    chooser(&app, &mut f, false);
    app.action("manageProfiles", &[]);
    approve(&mut f, &app);
    send(&app, "profile", "one");
    f.tasks.drain();
    let libraries = f.operation("assignableLibraries").0;
    let profiles = f.operation("editableProfiles").0;
    f.reply(libraries, json!({"ok":[]}));
    f.reply(profiles, json!({"ok":{"profiles":[{"id":"one","name":"Viewer","isChild":true,
        "hasPin":false,"libraryRestrictionsEnabled":true,"allowedLibraryIds":[1],"requestsAllowed":false}]}}));
    confirm_delete(&app);
    f.tasks.drain();
    let remove = f.operation("deleteProfile").0;
    f.reply(remove, json!({"error":{"network":true}}));
    assert_deselected(&disk);
    let store = Store::open(vec![disk.0.join("prefs")]);
    assert!(child::pin_set(&store) && child::leaving_needs_pin(&store, None));
    assert!(app.owner().is_some() && app.locked());
    no_home(&app);
}

#[test]
fn a_replaced_local_selector_invalidates_delete_even_when_the_session_is_identical() {
    let (_disk, mut f, app) = saved(false);
    edit_selected(&app, &mut f);
    app.ui.choose(app.ui.current_panel(), 6);
    let mut data: Value = serde_json::from_str(&f.saved.store.borrow().get(SERVERS).unwrap()).unwrap();
    data[0]["activeAccountId"] = "replacement".into();
    data[0]["accounts"][0]["id"] = "replacement".into();
    f.saved.store.borrow_mut().set(SERVERS.into(), data.to_string());
    app.ui.choose(app.ui.current_panel(), 1);
    f.tasks.drain();
    assert!(f.io.take().is_none() && f.saved.active().unwrap().get("profileToken").is_some());
}

#[test]
fn a_late_delete_does_not_clear_a_replacement_profile_or_its_searches() {
    let (_disk, mut f, app) = saved(false);
    edit_selected(&app, &mut f);
    confirm_delete(&app);
    f.tasks.drain();
    let remove = f.operation("deleteProfile").0;
    let mut replacement = viewer();
    replacement["profileId"] = "new".into();
    replacement["profileToken"] = "different".into();
    f.replace(replacement.clone());
    let history = format!("luge-recent-searches-v1|{HOME}|reader|new");
    f.saved.store.borrow_mut().set(history.clone(), "[]".into());
    f.reply(remove, json!({"ok":null}));
    assert!(f.saved.active().as_ref() == Some(&replacement));
    assert!(f.saved.store.borrow().get(&history).is_some());
    assert!(f.io.take().is_none());
}

#[test]
fn offline_sign_out_unions_chooser_and_bar_ids_without_crossing_mounts() {
    let (_disk, mut f, app) = saved(false);
    chooser(&app, &mut f, false);
    let who = app.ui.session().unwrap();
    app.ui.set_profiles(&who, vec![json!({"id":"bar-only"})]);
    let chooser_key = format!("silo.browsePrefs.{HOME}.primary.sort");
    let bar_key = format!("silo-webos-home-sections.{HOME}.bar-only");
    let other_key = format!("silo.browsePrefs.{HOME}/other.primary.sort");
    {
        let mut store = f.saved.store.borrow_mut();
        for key in [&chooser_key, &bar_key, &other_key] { store.set(key.to_owned(), "keep".into()); }
        store.set(account::NAVIGATION_KEY.into(), json!({"serverUrl":HOME,"userId":"reader","profileId":"primary"}).to_string());
    }
    app.end_sign_in(&viewer()).unwrap();
    {
        let store = f.saved.store.borrow();
        assert!(store.get(&chooser_key).is_none() && store.get(&bar_key).is_none());
        assert!(store.get(account::NAVIGATION_KEY).is_none() && store.get(&other_key).is_some());
    }
    f.tasks.drain();
    let logout = f.operation("signOut").0;
    f.reply(logout, json!({"error":{"network":true}}));
    assert!(f.saved.store.borrow().get(&other_key).is_some());
}

#[test]
fn inactive_sign_out_does_not_apply_the_current_chooser_to_another_server() {
    let (_disk, mut f, app) = saved(false);
    away(&f, true);
    chooser(&app, &mut f, false);
    let key = format!("silo.browsePrefs.{AWAY}.primary.sort");
    f.saved.store.borrow_mut().set(key.clone(), "keep".into());
    let other = f.saved.saved(AWAY,"other").unwrap();
    app.end_sign_in(&other).unwrap();
    assert!(f.saved.store.borrow().get(&key).is_some());
}

#[test]
fn a_normalized_transport_scheme_matches_only_the_original_server_and_mount() {
    let (_disk, f, app) = saved(false);
    let stored = "HtTpS://silo.test:8443/Media";
    let mut original = viewer();
    original["serverUrl"] = stored.into();
    f.replace(original);
    let login = signin::Login::capture(&app).unwrap();
    for other in ["http://silo.test:8443/Media", "https://silo.test:8443/media", "https://silo.test:8443/Media/sub"] {
        assert!(app.signed_in(&login, &grant(other, "reader")).is_err());
    }
    app.signed_in(&login, &grant(HOME, "reader")).unwrap();
    let all = f.saved.edit(|r,s| r.all(s)).unwrap();
    assert!(all.len() == 1 && all[0]["id"] == "local" && all[0]["url"] == stored);
    assert!(all[0]["activeAccountId"] == "a" && all[0]["session"]["serverUrl"] == stored);
    assert!(f.saved.active().unwrap()["refreshToken"] == "next");
}

#[test]
fn required_wake_waits_for_delete_even_after_the_viewer_login_is_recreated() {
    let (disk, mut f, app) = saved(false);
    edit_selected(&app, &mut f);
    confirm_delete(&app);
    f.tasks.drain();
    let remove = f.operation("deleteProfile").0;
    wake(&app);
    f.tasks.drain();
    assert!(app.state.borrow().front["kind"] == "wait" && f.io.take().is_none());
    send(&app, "profile", "one");
    assert_deselected(&disk);
    f.reply(remove, json!({"ok":null}));
    let list = f.operation("profiles").0;
    f.reply(list, json!({"ok":[]}));
    assert!(app.state.borrow().front["kind"] == "profiles" && f.io.take().is_none());
    assert_deselected(&disk);
    no_home(&app);
}

fn mandatory_refresh(f: &mut Fixture, app: &Entry) -> u64 {
    f.saved.edit(|_,s| profile::Launch::EveryTime.write(s));
    app.begin("");
    f.tasks.drain();
    let list = f.operation("profiles").0;
    f.reply(list, json!({"ok":[{"id":"chooser-only","name":"Viewer","isChild":false,"hasPin":false}]}));
    send(app,"startBack","");
    f.tasks.drain();
    assert!(app.state.borrow().front["kind"] == "profiles" && app.chooser().is_none());
    f.operation("profiles").0
}

fn cleanup_during_refresh(failed: bool) {
    let (_disk, mut f, app) = saved(false);
    let list = mandatory_refresh(&mut f, &app);
    if failed { f.reply(list, json!({"error":{"network":true}})); }
    let key = format!("silo.browsePrefs.{HOME}.chooser-only.sort");
    let other = format!("silo.browsePrefs.{HOME}.outside.sort");
    {
        let mut store = f.saved.store.borrow_mut();
        for name in [&key, &other] { store.set(name.to_owned(), "keep".into()); }
        store.set(account::NAVIGATION_KEY.into(), json!({"serverUrl":HOME,"userId":"reader","profileId":"chooser-only"}).to_string());
    }
    app.end_sign_in(&viewer()).unwrap();
    f.tasks.drain();
    let logout = f.operation("signOut").0;
    f.reply(logout, json!({"error":{"network":true}}));
    if !failed { f.reply(list, json!({"ok":[{"id":"outside"}]})); }
    let store = f.saved.store.borrow();
    assert!(store.get(&key).is_none() && store.get(account::NAVIGATION_KEY).is_none());
    assert!(store.get(&other).is_some());
}

#[test]
fn offline_sign_out_during_mandatory_refresh_keeps_verified_cleanup_ids() {
    cleanup_during_refresh(false);
}

#[test]
fn offline_sign_out_after_mandatory_refresh_failure_keeps_verified_cleanup_ids() {
    cleanup_during_refresh(true);
}

#[test]
fn replacement_login_in_the_same_local_slot_never_inherits_cleanup_ids() {
    let (_disk, mut f, app) = saved(false);
    let list = mandatory_refresh(&mut f, &app);
    let next = grant(HOME, "reader");
    f.saved.edit(|reg,s| reg.save_session(s, &next, true, true, 10)).unwrap();
    f.reply(list, json!({"ok":[{"id":"late"}]}));
    let keys = ["chooser-only","late"].map(|id| format!("silo.browsePrefs.{HOME}.{id}.sort"));
    for key in &keys { f.saved.store.borrow_mut().set(key.clone(), "keep".into()); }
    app.end_sign_in(&f.saved.active().unwrap()).unwrap();
    assert!(keys.iter().all(|key| f.saved.store.borrow().get(key).is_some()));
}

#[test]
fn a_new_login_in_the_same_slot_does_not_wait_for_an_old_delete() {
    let (_disk, mut f, app) = saved(false);
    edit_selected(&app, &mut f);
    confirm_delete(&app);
    f.tasks.drain();
    let remove = f.operation("deleteProfile").0;
    let next = grant(HOME, "reader");
    f.saved.edit(|reg,s| reg.save_session(s, &next, true, true, 10)).unwrap();
    wake(&app);
    f.tasks.drain();
    let list = f.operation("profiles").0;
    f.reply(list, json!({"ok":[{"id":"new"}]}));
    let revision = app.state.borrow().revision;
    f.reply(remove, json!({"ok":null}));
    assert!(app.state.borrow().revision == revision && f.io.take().is_none());
    assert!(app.state.borrow().people[0]["id"] == "new");
}

#[test]
fn home_only_ids_survive_an_offline_required_wake_without_preserving_tiles() {
    let (_disk, mut f, app) = saved(false);
    let home = app.ui.session().unwrap();
    app.ui.set_profiles(&home, vec![json!({"id":"home-only"})]);
    let key = format!("silo-webos-home-sections.{HOME}.home-only");
    f.saved.store.borrow_mut().set(key.clone(), "remove".into());
    app.action("switchProfile", &[]);
    wake(&app);
    f.tasks.drain();
    let list = f.operation("profiles").0;
    f.reply(list, json!({"error":{"network":true}}));
    assert!(app.ui.profiles_of(home.fields()).is_none() && app.chooser().is_none());
    app.end_sign_in(&viewer()).unwrap();
    assert!(f.saved.store.borrow().get(&key).is_none());
}

#[test]
fn a_new_sign_in_in_the_same_slot_cannot_use_an_old_home_list() {
    let (_disk, f, app) = saved(false);
    let home = app.ui.session().unwrap();
    app.ui.set_profiles(&home, vec![json!({"id":"home-only"})]);
    let key = format!("silo-webos-home-sections.{HOME}.home-only");
    f.saved.store.borrow_mut().set(key.clone(), "keep".into());
    f.saved.edit(|reg,s| reg.save_session(s, &viewer(), true, true, 10)).unwrap();
    let installed = f.saved.active().unwrap();
    app.end_sign_in(&installed).unwrap();
    assert!(f.saved.store.borrow().get(&key).is_some());
}

fn wake_during_delete(app: &Entry, f: &mut Fixture) -> (u64, String) {
    edit_selected(app, f);
    let key = format!("luge-recent-searches-v1|{HOME}|reader|one");
    f.saved.store.borrow_mut().set(key.clone(), "saved".into());
    confirm_delete(app);
    f.tasks.drain();
    let remove = f.operation("deleteProfile").0;
    wake(app);
    f.tasks.drain();
    assert!(f.io.take().is_none());
    (remove, key)
}

fn remaining_manager() -> Value {
    json!({"id":"primary","name":"Manager","isPrimary":true,"isChild":false,"hasPin":false})
}

#[test]
fn wake_during_delete_reconciles_searches_only_after_the_original_manager_confirms_absence() {
    let (_disk, mut f, app) = saved(false);
    let (remove, key) = wake_during_delete(&app, &mut f);
    let other = format!("luge-recent-searches-v1|{HOME}|reader|one.more");
    f.saved.store.borrow_mut().set(other.clone(), "keep".into());
    f.reply(remove, json!({"ok":null}));
    for incomplete in [
        json!({"error":{"network":true}}), json!({"ok":[]}),
        json!({"ok":[{"id":"other","isPrimary":false}]}),
        json!({"ok":[{"id":"other","isPrimary":true,"hasPin":false,"isChild":false}]}),
        json!({"ok":[remaining_manager(),{"id":null}]}),
    ] {
        let list = f.operation("profiles").0;
        f.reply(list, incomplete);
        assert!(f.saved.store.borrow().get(&key).is_some());
        app.choose("");
        f.tasks.drain();
    }
    let list = f.operation("profiles").0;
    f.reply(list, json!({"ok":[remaining_manager()]}));
    assert!(f.saved.store.borrow().get(&key).is_none());
    assert!(f.saved.store.borrow().get(&other).is_some());
    no_home(&app);
}

#[test]
fn wake_during_delete_keeps_history_if_the_tile_survives_even_after_another_refresh() {
    let (_disk, mut f, app) = saved(false);
    let (remove, key) = wake_during_delete(&app, &mut f);
    f.reply(remove, json!({"error":{"network":true}}));
    let list = f.operation("profiles").0;
    f.reply(list, json!({"ok":[remaining_manager(),{"id":"one","isChild":false,"hasPin":false}]}));
    app.choose("");
    f.tasks.drain();
    let next = f.operation("profiles").0;
    f.reply(next, json!({"ok":[remaining_manager()]}));
    assert!(f.saved.store.borrow().get(&key).is_some());
}

#[test]
fn wake_during_delete_never_reconciles_against_a_replacement_login() {
    let (_disk, mut f, app) = saved(false);
    let (remove, key) = wake_during_delete(&app, &mut f);
    f.reply(remove, json!({"ok":null}));
    let list = f.operation("profiles").0;
    f.reply(list, json!({"error":{"network":true}}));
    let same = f.saved.active().unwrap();
    f.saved.edit(|reg,s| reg.save_session(s, &same, true, true, 20)).unwrap();
    app.choose("");
    f.tasks.drain();
    let next = f.operation("profiles").0;
    f.reply(next, json!({"ok":[remaining_manager()]}));
    assert!(f.saved.store.borrow().get(&key).is_some());
}

#[test]
fn wake_during_delete_reacquires_the_current_rotated_grant_for_the_chooser() {
    let (_disk, mut f, app) = saved(false);
    let (remove, _) = wake_during_delete(&app, &mut f);
    let original = f.saved.active().unwrap();
    f.saved.renew(&original, &json!({"accessToken":"rotated","refreshToken":"next"})).unwrap();
    f.reply(remove, json!({"ok":null}));
    let (list, request) = f.operation("profiles");
    assert!(request["access"] == "rotated");
    f.reply(list, json!({"ok":[remaining_manager()]}));
    assert!(app.state.borrow().front["kind"] == "profiles");
}

#[test]
fn rejected_password_keeps_identifier_and_saved_accounts_intact() {
    let (_disk, mut f, app) = saved(false);
    let before = f.saved.store.borrow().get(SERVERS);
    app.current_code(false);
    send(&app,"password","");
    send(&app,"typed","  reader@example.test  ");
    send(&app,"typed","  synthetic  ");
    f.tasks.drain();
    let (id,command) = f.operation("password");
    assert_eq!(command["password"],"  synthetic  ");
    f.reply(id,json!({"error":{"network":true}}));
    let state = app.state.borrow();
    assert_eq!(state.front["value"],"reader@example.test");
    assert!(!state.front.to_string().contains("synthetic"));
    assert_eq!(f.saved.store.borrow().get(SERVERS),before);
}
