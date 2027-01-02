//! Synthetic core queue and the real account registry. Assertions never
//! include a complete grant, command, PIN, or screen in failure output.
use super::*;
use crate::{
    runtime::{client::fixture::{self, Fixture, HOME, viewer}, transport::{Work, Reply}, ui::Effect},
    store::Store,
};
use std::{cell::Cell, fs, path::PathBuf, sync::atomic::{AtomicUsize, Ordering}};

mod cxgx;
mod viewer_pages;
mod household;
mod allowances;

const PIN: &str = "silo-webos-child-pin-v1";
const HELD: &str = "silo-webos-child-held-v1";
const SERVERS: &str = "silo-webos-servers-v1";
const AWAY: &str = "https://away.test";

struct Disk(PathBuf);
impl Drop for Disk {
    fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
}

mod return_path;

fn saved(child_profile: bool) -> (Disk, Fixture, Entry) {
    static SERIAL: AtomicUsize = AtomicUsize::new(0);
    let id = SERIAL.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!("entry-{}-{id}", std::process::id()));
    fs::create_dir(&path).unwrap();
    let mut store = Store::open(vec![path.join("prefs")]);
    let mut session = viewer();
    session["profileIsChild"] = child_profile.into();
    fixture::seed(&mut store, session.clone());
    if child_profile {
        store.set(HELD.into(), json!({"userId":"reader","serverUrl":HOME}).to_string());
        static PROOF: std::sync::OnceLock<String> = std::sync::OnceLock::new();
        let proof = PROOF.get_or_init(|| {
            child::begin_set(&store, &"5".repeat(4)).unwrap().run().finish_set(&mut store).unwrap();
            store.get(PIN).unwrap()
        });
        store.set(PIN.into(), proof.clone());
    }
    store.save();
    let f = Fixture::new(session);
    f.saved.store.replace(store);
    let app = Entry::new(Ui::fixture(&f));
    (Disk(path), f, app)
}

fn away(f: &Fixture, signed_in: bool) {
    let mut store = f.saved.store.borrow_mut();
    let mut rows: Vec<Value> = serde_json::from_str(&store.get(SERVERS).unwrap()).unwrap();
    let mut account = json!({"id":"b","username":"Other","userId":"other"});
    if signed_in { account["session"] = grant(AWAY, "other"); }
    rows.push(json!({"id":"second","url":AWAY,"name":"Server","activeAccountId":"b","accounts":[account]}));
    store.set(SERVERS.into(), json!(rows).to_string());
    store.save();
}

fn grant(url: &str, user: &str) -> Value {
    json!({"serverUrl":url,"userId":user,"username":"Reader","accessToken":"replacement","refreshToken":"next"})
}

fn send(app: &Entry, name: &str, arg: &str) {
    let revision = app.state.borrow().revision;
    assert!(app.action("startAction", &[json!(revision), json!(name), json!(arg)]));
}

fn derivation(f: &mut Fixture) -> (u64, child::PinWork) {
    f.tasks.drain();
    let Some((id, Work::Pin(work))) = f.io.take() else { panic!("expected PIN work") };
    (id,work)
}

fn approve(f: &mut Fixture, app: &Entry) {
    send(app,"pin",&"5".repeat(4));
    let (id, work) = derivation(f);
    f.io.deliver(id, Reply::Pin(Rc::new(work.run())));
    f.tasks.drain();
}

fn recover(app: &Entry) {
    app.action("switchProfile",&[]);
    send(app,"padForgot","");
    send(app,"act","padSignIn");
    assert!(app.state.borrow().front["kind"] == "code" && app.state.borrow().recovery.is_some());
}

fn no_home(app: &Entry) {
    while let Some(event) = app.ui.take() {
        assert!(!matches!(event, Effect::PhonesFor));
        assert!(!matches!(event, Effect::Show(k,i) if k == "rails" && i == "home"));
    }
}

fn wake(app: &Entry) {
    app.ui.saved().edit(|_,s| profile::Launch::AfterHour.write(s));
    app.visibility(true, 1, false);
    app.visibility(false, 10, false);
    app.visibility(false, 60, false);
    app.visibility(true, 3_600_010, false);
}

#[test]
fn server_rename_uses_the_selected_row_without_connecting() {
    let (_disk, mut f, app) = saved(false);
    away(&f, false);
    app.accounts(false);
    let account_panel = || {
        let mut panel = None;
        while let Some(effect) = app.ui.take() {
            if let Effect::Page(kind, _, doc) = effect {
                if kind == "panel" { panel = Some(doc); }
            }
        }
        panel.unwrap()
    };
    let accounts = account_panel();
    let rename = rows(&accounts["lines"]).iter().position(|line| line["label"] == "Rename Server").unwrap();
    app.ui.choose(app.ui.current_panel(),rename);
    let panel = account_panel();
    let at = rows(&panel["lines"]).iter().position(|line| line["value"] == AWAY).unwrap();
    app.ui.choose(app.ui.current_panel(),at);
    let edit = app.state.borrow().front.clone();
    assert_eq!(edit["kind"],"type");
    assert_eq!(edit["title"],"Rename Server");
    if let Some(folder) = std::env::var_os("LUGE_CAPTURE_SETTINGS") {
        let folder = std::path::PathBuf::from(folder);
        fs::write(folder.join("rename-server-menu-runtime.json"),panel.to_string()).unwrap();
        fs::write(folder.join("rename-server-entry-runtime.json"),edit.to_string()).unwrap();
    }
    send(&app,"typed","Film room");
    let returned = account_panel();
    assert_eq!(returned["at"],at);
    assert!(rows(&returned["lines"]).iter().any(|line| line["label"] == "Film room"));
    assert_eq!(app.destination().unwrap().url,HOME);
    f.tasks.drain();
    assert!(f.io.take().is_none());
}

#[test]
fn explicit_http_needs_confirmation_before_the_first_probe() {
    let (_disk, mut f, app) = saved(false);
    app.ask_server("", "", None);
    let address = "http://example.test:8096/Media";
    send(&app,"serverOptions",address);
    let mut menu = None;
    while let Some(effect) = app.ui.take() {
        if let Effect::Page(kind,_,doc) = effect {
            if kind == "panel" { menu = Some(doc); }
        }
    }
    let menu = menu.unwrap();
    assert_eq!(menu["lines"][0]["value"],"HTTP");
    assert_eq!(menu["lines"][1]["value"],"8096");
    app.ui.choose(app.ui.current_panel(),2);

    send(&app,"server",address);
    let mut warning = None;
    while let Some(effect) = app.ui.take() {
        if let Effect::Page(kind,_,doc) = effect {
            if kind == "panel" { warning = Some(doc); }
        }
    }
    let warning = warning.unwrap();
    assert!(warning["text"].as_str().unwrap().contains(address));
    f.tasks.drain();
    assert!(f.io.take().is_none());
    if let Some(folder) = std::env::var_os("LUGE_CAPTURE_SETTINGS") {
        let folder = std::path::PathBuf::from(folder);
        let start = app.state.borrow().front.clone();
        fs::write(folder.join("setup-server-runtime.json"),start.to_string()).unwrap();
        fs::write(folder.join("setup-advanced-runtime.json"),menu.to_string()).unwrap();
        fs::write(folder.join("setup-cleartext-runtime.json"),warning.to_string()).unwrap();
    }
    app.ui.choose(app.ui.current_panel(),0);
    f.tasks.drain();
    assert!(f.io.take().is_none());
    send(&app,"server",address);
    app.ui.choose(app.ui.current_panel(),1);
    f.tasks.drain();
    assert!(matches!(f.io.take(),Some((_,Work::Timer(_)))));
    let _ = f.operation("checkAddress");
}

#[test]
fn launch_offer_applies_once_after_an_explicit_unprotected_profile_pick() {
    for remember in [false,true] {
        let (_disk, mut f, app) = saved(false);
        profile::arm_launch_offer(&mut f.saved.store.borrow_mut());
        assert!(profile::launch_offer_pending(&f.saved.store.borrow()));
        chooser(&app,&mut f,false);
        send(&app,"profile","primary");
        assert!(app.ui.panel_is("Open Manager automatically?"),"front {:?}, pending {}, locked {}",
            app.state.borrow().front["kind"],profile::launch_offer_pending(&f.saved.store.borrow()),app.locked());
        if let Some(folder) = std::env::var_os("LUGE_CAPTURE_SETTINGS") {
            let folder = std::path::PathBuf::from(folder);
            let start = app.state.borrow().front.clone();
            fs::write(folder.join("launch-start-runtime.json"),start.to_string()).unwrap();
            while let Some(effect) = app.ui.take() {
                if let Effect::Page(kind,_,doc) = effect {
                    if kind == "panel" { fs::write(folder.join("launch-offer-runtime.json"),doc.to_string()).unwrap(); }
                }
            }
        }
        app.ui.choose(app.ui.current_panel(),usize::from(remember));
        let store = f.saved.store.borrow();
        assert!(!profile::launch_offer_pending(&store));
        assert_eq!(profile::Launch::read(&store), if remember { profile::Launch::Automatic } else { profile::Launch::EveryTime });
    }
}

#[test]
fn setup_fields_validate_unicode_and_preserve_password_spacing() {
    assert!(signin::address(" example.test/Media/// ") == "https://example.test/Media");
    assert!(signin::address(" HTTP://example.test/ ") == "HTTP://example.test");
    assert!(signin::address(" /// ").is_empty());
    let mut form = signup::Form::default();
    assert!(form.wrong().unwrap().0 == 0);
    form.fields = [" name ".into(), "x@y@z".into(), "  spaces  ".into(), "".into()];
    assert!(form.wrong().unwrap().0 == 1);
    form.fields[1] = " test@example.test ".into();
    assert!(form.wrong().unwrap().0 == 3);
    form.first = true;
    assert!(form.wrong().is_none() && form.args().get("invite").is_none());
    assert!(form.args()["password"] == form.fields[2] && form.args()["username"] == "name");
    for password in ["🦉".repeat(7), "x".repeat(73), format!("{} ", "🦉".repeat(18))] {
        form.fields[2] = password;
        assert!(form.wrong().unwrap().0 == 2);
    }
    for password in ["🦉".repeat(8), "x".repeat(72), "🦉".repeat(18)] {
        form.fields[2] = password;
        assert!(form.wrong().is_none() && form.args()["password"] == form.fields[2]);
    }
}

#[test]
fn queued_input_and_an_old_derivation_cannot_answer_a_second_phone() {
    let (_disk, mut f, app) = saved(true);
    let answers = Rc::new(RefCell::new(Vec::new()));
    let callback = |out: Rc<RefCell<Vec<bool>>>| Rc::new(move |ok| out.borrow_mut().push(ok));
    let one = app.request_pin("First", callback(answers.clone())).unwrap();
    let revision = app.state.borrow().revision;
    send(&app, "pin", &"5".repeat(4));
    let (id, work) = derivation(&mut f);
    app.withdraw_pin(one);
    let two = app.request_pin("Second", callback(answers.clone())).unwrap();
    assert!(one != two);
    app.withdraw_pin(one);
    app.action("startAction",&[json!(revision),json!("pinBack")]);
    app.action("startAction",&[json!(revision),json!("pin"),json!("5".repeat(4))]);
    f.io.deliver(id, Reply::Pin(Rc::new(work.run())));
    f.tasks.drain();
    assert!(f.io.take().is_none() && *answers.borrow() == [false]);
    approve(&mut f, &app);
    assert!(*answers.borrow() == [false,true] && app.locked());
}

#[test]
fn an_answer_for_a_different_expiry_cannot_dismiss_a_prompt() {
    let (_disk, f, app) = saved(true);
    let result = Rc::new(Cell::new(None));
    let out = result.clone();
    app.request_pin("Phone", Rc::new(move |ok| out.set(Some(ok)))).unwrap();
    app.expired(HOME,"reader");
    assert!(result.get().is_none());
    f.saved.edit(|r,s| r.clear_session(s, HOME, Some("reader"))).unwrap();
    app.expired(AWAY,"reader");
    assert!(result.get().is_none());
    app.expired(HOME,"reader");
    assert!(result.get() == Some(false) && app.locked());
    send(&app,"startBack","");
    assert!(app.ui.current_panel() == 0 && app.state.borrow().pad.active());
    send(&app,"pinBack","");
    assert!(app.state.borrow().front["kind"] == "code" && app.locked());
}

#[test]
fn required_chooser_never_returns_home_after_abandoned_recovery_or_wake() {
    for wake_during_recovery in [false,true] {
        let (_disk, f, app) = saved(true);
        if !wake_during_recovery {
            f.saved.edit(|_,s| profile::Launch::EveryTime.write(s));
            app.begin("");
            assert!(app.state.borrow().front["kind"] == "wait");
        }
        recover(&app);
        let old = signin::Login::capture(&app).unwrap();
        if wake_during_recovery { wake(&app); }
        send(&app,"startBack","");
        assert!(app.signed_in(&old,&grant(HOME,"reader")).is_err());
        assert!(app.locked() && app.state.borrow().recovery.is_none());
        assert!(app.state.borrow().front["kind"] == "wait");
        no_home(&app);
    }
}

#[test]
fn recovery_from_home_can_return_to_the_same_restricted_viewer() {
    let (_disk, _f, app) = saved(true);
    recover(&app);
    send(&app,"startBack","");
    assert!(app.state.borrow().front["kind"] == "none" && app.locked());
}

#[test]
fn pin_approval_is_retired_by_wake_even_with_the_account_panel_open() {
    let (_disk, mut f, app) = saved(true);
    app.change_account();
    approve(&mut f,&app);
    let old = app.ui.current_panel();
    assert!(old != 0 && !app.locked());
    wake(&app);
    app.ui.choose(old, 2);
    assert!(app.locked() && app.ui.current_panel() == 0);
    app.change_account();
    assert!(app.state.borrow().pad.active());
    no_home(&app);
}

#[test]
fn server_change_retires_recovery_and_password_stays_with_its_destination() {
    let (_disk, mut f, app) = saved(true);
    away(&f, false);
    recover(&app);
    let old = signin::Login::capture(&app).unwrap();
    send(&app, "changeServer", "");
    // Let the recovery pair request start before delivering the PIN reply.
    f.tasks.drain();
    let pair = f.operation("pair").0;
    approve(&mut f,&app);
    assert!(app.state.borrow().recovery.is_none());
    app.ui.choose(app.ui.current_panel(),4);
    assert!(app.destination().unwrap().url == AWAY);
    assert!(!old.current(&app));
    send(&app, "password", "");
    send(&app, "typed", "viewer");
    send(&app, "typed", "synthetic");
    f.tasks.drain();
    let Some((_, Work::Silo {server,command,..})) = f.io.take() else { panic!("expected password dispatch") };
    assert!(server == AWAY && command["op"] == "password");
    f.reply(pair, json!({"error":{"network":true}}));
    assert!(app.state.borrow().front["kind"] == "wait" && child::pin_set(&f.saved.store.borrow()));
}

#[test]
fn changing_the_selection_between_typed_lines_never_sends_the_password() {
    let (_disk, mut f, app) = saved(true);
    away(&f, false);
    recover(&app);
    send(&app,"password","");
    send(&app,"typed","viewer");
    f.saved.edit(|r,s| r.activate(s,"second",1)).unwrap();
    send(&app,"typed","synthetic");
    f.tasks.drain();
    while let Some((_,work)) = f.io.take() {
        if let Work::Silo { command, .. } = work { assert!(command["op"] != "password"); }
    }
    assert!(child::pin_set(&f.saved.store.borrow()));
}

#[test]
fn profileless_switch_releases_only_the_previous_marker_after_approval() {
    let (_disk, mut f, app) = saved(true);
    away(&f, true);
    app.change_account();
    approve(&mut f,&app);
    app.ui.choose(app.ui.current_panel(),4);
    assert!(app.destination().unwrap().url == AWAY);
    assert!(child::pin_set(&f.saved.store.borrow()) && child::held_by(&f.saved.store.borrow()).is_none());
    assert!(app.state.borrow().front["kind"] == "wait");
}

#[test]
fn expired_tile_and_back_preserve_the_original_household() {
    let (_disk, mut f, app) = saved(true);
    away(&f, true);
    app.change_account();
    approve(&mut f,&app);
    f.saved.edit(|r,s| r.clear_session(s, AWAY,Some("other"))).unwrap();
    app.ui.choose(app.ui.current_panel(),4);
    assert!(f.saved.active().is_none() && app.state.borrow().front["kind"] == "code");
    let late = signin::Login::capture(&app).unwrap();
    send(&app,"startBack","");
    assert!(app.signed_in(&late,&grant(AWAY,"other")).is_err());
    assert!(app.destination().unwrap().url == HOME && app.locked() && app.owner().is_some());
}

#[test]
fn recovery_install_rechecks_pin_and_storage_before_releasing_anything() {
    let (disk, f, app) = saved(true);
    recover(&app);
    let login = signin::Login::capture(&app).unwrap();
    fs::create_dir(disk.0.join("prefs.new")).unwrap();
    assert!(app.signed_in(&login,&grant(HOME,"reader")).is_err());
    assert!(app.owner().is_some() && f.saved.active().unwrap()["profileIsChild"] == true);
    fs::remove_dir(disk.0.join("prefs.new")).unwrap();
    f.saved.store.borrow_mut().set(PIN.into(), "changed".into());
    assert!(app.signed_in(&login,&grant(HOME,"reader")).is_err());
    assert!(app.locked() && child::held_by(&f.saved.store.borrow()).is_some());
}

#[test]
fn failed_local_signout_never_dispatches_a_revocation() {
    let (disk, mut f, app) = saved(false);
    fs::create_dir(disk.0.join("prefs.new")).unwrap();
    assert!(app.end_sign_in(&viewer()).is_err());
    f.tasks.drain();
    assert!(f.io.take().is_none() && f.saved.active().is_some());
    fs::remove_dir(disk.0.join("prefs.new")).unwrap();
    assert!(app.end_sign_in(&viewer()).is_ok());
    assert!(f.saved.active().is_none());
    f.tasks.drain();
    assert!(f.operation("signOut").1["profiles"] == true);
}
fn chooser(app: &Entry, f: &mut Fixture, pin: bool) {
    app.choose("");
    f.tasks.drain();
    let get = f.operation("profiles").0;
    f.reply(get, json!({"ok":[
        {"id":"primary","name":"Manager","isChild":false,"hasPin":pin,"isPrimary":true},
        {"id":"one","name":"Viewer","isChild":false,"hasPin":false,"isPrimary":false}
    ]}));
    assert!(app.state.borrow().front["kind"] == "profiles");
}

#[test]
fn profile_pin_is_for_one_tile_and_the_next_unlocked_profile_has_no_proof() {
    let (_disk, mut f, app) = saved(false);
    chooser(&app, &mut f, true);
    send(&app, "profile", "primary");
    send(&app, "pin", &"6".repeat(4));
    f.tasks.drain();
    let verify = f.operation("verifyPin").0;
    send(&app, "pinBack", "");
    f.reply(verify, json!({"ok":"old-proof"}));
    assert!(f.saved.active().unwrap()["profileId"] == "one");
    let list = f.operation("profiles").0;
    f.reply(list, json!({"ok":[{"id":"other","name":"Other","hasPin":false,"isChild":true}]}));
    send(&app, "profile", "other");
    let active = f.saved.active().unwrap();
    assert!(active["profileId"] == "other" && active.get("profileToken").is_none());
    assert!(active["profileIsChild"] == true && child::held_by(&f.saved.store.borrow()).is_some());
}

#[test]
fn back_during_direct_add_retires_authority_before_the_form_can_open() {
    let (_disk, mut f, app) = saved(false);
    chooser(&app, &mut f, true);
    send(&app, "act", "addProfile");
    send(&app, "pin", &"6".repeat(4));
    f.tasks.drain();
    let verify = f.operation("verifyPin").0;
    f.reply(verify, json!({"ok":"manager-proof"}));
    let libraries = f.operation("assignableLibraries").0;
    let profiles = f.operation("editableProfiles").0;
    send(&app, "startBack", "");
    f.reply(libraries, json!({"ok":[]}));
    f.reply(profiles, json!({"ok":{"profiles":[]}}));
    let get = f.operation("profiles").0;
    f.reply(get, json!({"ok":[{"id":"primary","name":"Manager","isChild":false,"hasPin":true}]}));
    send(&app, "act", "addProfile");
    assert!(app.state.borrow().front["kind"] == "pin" && app.ui.current_panel() == 0);
    assert!(f.saved.active().unwrap()["profileToken"] == "profile-one");
}

fn edit_selected(app: &Entry, f: &mut Fixture) {
    chooser(app, f, false);
    send(app,"act","manageProfiles");
    send(app,"profile","one");
    f.tasks.drain();
    let libraries = f.operation("assignableLibraries").0;
    let profiles = f.operation("editableProfiles").0;
    f.reply(libraries, json!({"ok":[{"id":1,"name":"Films","type":"movies"}]}));
    f.reply(profiles, json!({"ok":{"profiles":[{"id":"one","name":"Viewer","isChild":false,
        "hasPin":false,"libraryRestrictionsEnabled":true,"allowedLibraryIds":[1],"requestsAllowed":true}]}}));
    assert!(app.ui.panel_is("Edit Profile"));
}

#[test]
fn a_downgrade_is_durable_before_dispatch_and_late_errors_do_not_reopen_the_editor() {
    let (_disk, mut f, app) = saved(false);
    edit_selected(&app,&mut f);
    app.ui.choose(app.ui.current_panel(),2);
    app.ui.choose(app.ui.current_panel(),5);
    assert!(f.saved.active().unwrap()["profileIsChild"] == true);
    f.tasks.drain();
    let (patch, command) = f.operation("updateProfile");
    assert!(command["manager"]["id"] == "primary" && command["manager"].get("token").is_none());
    assert!(command["fields"]["is_child"] == true);
    assert!(app.ui.current_panel() == 0 && app.family_limited());
    send(&app, "startBack", "");
    let revision = app.state.borrow().revision;
    f.reply(patch,json!({"error":{"status":409}}));
    assert!(app.state.borrow().revision == revision && app.ui.current_panel() == 0);
    assert!(f.saved.active().unwrap()["profileIsChild"] == true);
}

#[test]
fn deleting_the_active_profile_ends_management_and_removes_its_local_proof() {
    let (_disk, mut f, app) = saved(false);
    edit_selected(&app,&mut f);
    app.ui.choose(app.ui.current_panel(),6);
    app.ui.choose(app.ui.current_panel(),1);
    f.tasks.drain();
    let remove = f.operation("deleteProfile").0;
    f.reply(remove, json!({"ok":null}));
    let current = f.saved.active().unwrap();
    assert!(current.get("profileId").is_none() && current.get("profileToken").is_none());
    let list = f.operation("profiles").0;
    f.reply(list,json!({"ok":[{"id":"primary","name":"Manager","isChild":false,"hasPin":true}]}));
    send(&app,"profile","primary");
    assert!(app.state.borrow().front["kind"] == "pin" && app.ui.current_panel() == 0);
}

#[test]
fn an_expired_child_cannot_create_an_administrator_or_change_server_without_the_pin() {
    let (_disk, mut f, app) = saved(true);
    f.saved.edit(|r,s| r.clear_session(s, HOME, Some("reader"))).unwrap();
    app.begin("");
    f.tasks.drain();
    let setup = f.operation("needsSetup").0;
    let _ = f.operation("invites");
    let _ = f.operation("pair");
    send(&app,"startBack","");
    let old = app.state.borrow().revision;
    f.reply(setup, json!({"ok":true}));
    assert!(app.ui.panel_is("Set up your server") && !app.state.borrow().pad.active());
    for (n, input) in ["Name","viewer@example.test","  spaces  "].into_iter().enumerate() {
        app.ui.choose(app.ui.current_panel(),n);
        if n == 2 { assert!(app.state.borrow().front.get("value").is_none()); }
        send(&app,"typed",input);
    }
    app.ui.choose(app.ui.current_panel(),3);
    app.action("startAction",&[json!(old),json!("pinBack")]);
    assert!(app.state.borrow().pad.active());
    send(&app,"pinBack","");
    assert!(app.ui.panel_is("Set up your server"));
    app.ui.choose(app.ui.current_panel(),4);
    assert!(app.state.borrow().pad.active() && f.io.take().is_none());
    approve(&mut f, &app);
    assert!(app.state.borrow().front["kind"] == "server");
}

#[test]
fn closing_change_server_after_pin_approval_requests_a_new_code() {
    let (_disk, mut f, app) = saved(true);
    recover(&app);
    f.tasks.drain();
    let pair = f.operation("pair").0;
    f.reply(pair,json!({"ok":{"code":"sample","url":"https://pair.test","qr":"sample","saved":"old","wait":2}}));
    assert!(matches!(f.io.take(),Some((_,Work::Timer(_)))));
    send(&app,"changeServer","");
    approve(&mut f,&app);
    app.ui.panel_back(app.ui.current_panel());
    f.tasks.drain();
    let _ = f.operation("needsSetup");
    let _ = f.operation("invites");
    let (_, command) = f.operation("pair");
    assert!(command["saved"].is_null() && app.state.borrow().recovery.is_none());
}

#[test]
fn delayed_device_approval_after_back_revokes_only_an_abandoned_grant() {
    let (_disk, mut f, app) = saved(true);
    recover(&app);
    f.tasks.drain();
    let pair = f.operation("pair").0;
    f.reply(pair,json!({"ok":{"code":"test","url":"https://pair.test","qr":"test","saved":"p","wait":1}}));
    let Some((timer,Work::Timer(_))) = f.io.take() else { panic!("expected poll delay") };
    f.io.deliver(timer,Reply::Elapsed);
    f.tasks.drain();
    let poll = f.operation("poll").0;
    send(&app,"startBack","");
    f.reply(poll,json!({"ok":{"status":"approved","session":grant(HOME,"reader")}}));
    let mut sign_outs = 0;
    while let Some((_,work)) = f.io.take() {
        if let Work::Silo {command,..} = work {
            assert!(command["op"] == "signOut" && command["profiles"] == false);
            sign_outs += 1;
        }
    }
    assert!(sign_outs == 1 && app.locked() && f.saved.active().unwrap()["refreshToken"] == "before");
}
#[test]
fn restart_on_an_unsigned_destination_requires_explicit_return_and_fresh_recovery() {
    let (_disk, f, app) = saved(true);
    away(&f, false);
    f.saved.edit(|r,s| r.activate(s,"second",1)).unwrap();
    app.begin("");
    send(&app,"startBack","");
    send(&app,"padForgot","");
    send(&app,"act","padSignIn");
    assert!(app.ui.panel_is("Return to the original account?"));
    assert!(app.destination().unwrap().url == AWAY && app.state.borrow().recovery.is_none());
    app.ui.choose(app.ui.current_panel(),1);
    assert!(app.destination().unwrap().url == HOME && app.state.borrow().recovery.is_some());
    assert!(app.locked() && child::pin_set(&f.saved.store.borrow()));
    send(&app,"startBack","");
    no_home(&app);
}

#[test]
fn only_the_current_approved_departure_installs_another_login_without_resetting_the_pin() {
    let (_disk, mut f, app) = saved(true);
    away(&f, false);
    app.change_account();
    approve(&mut f, &app);
    app.ui.choose(app.ui.current_panel(),4);
    let login = signin::Login::capture(&app).unwrap();
    assert!(app.signed_in(&login,&grant(AWAY,"other")).is_ok());
    assert!(child::pin_set(&f.saved.store.borrow()));
    assert!(child::held_by(&f.saved.store.borrow()).is_none());
    assert!(f.saved.active().unwrap()["userId"] == "other");
    assert!(!login.current(&app));
}

#[test]
fn pin_edit_requires_a_matching_confirmation_and_a_current_worker_result() {
    let (_disk, mut f, app) = saved(false);
    let result = Rc::new(Cell::new(None));
    let out = result.clone();
    app.edit_child_pin("set", Rc::new(move |ok| out.set(Some(ok))));
    send(&app, "pin", &"5".repeat(4));
    send(&app, "pin", &"6".repeat(4));
    assert!(result.get().is_none() && !child::pin_set(&f.saved.store.borrow()));
    send(&app, "pin", &"5".repeat(4));
    send(&app, "pin", &"5".repeat(4));
    let (id,work) = derivation(&mut f);
    send(&app, "pinBack", "");
    f.io.deliver(id, Reply::Pin(Rc::new(work.run())));
    f.tasks.drain();
    assert!(result.get() == Some(false) && !child::pin_set(&f.saved.store.borrow()));
}

mod recheck;
mod permissions;
mod transitions;
mod farm;
mod family;
