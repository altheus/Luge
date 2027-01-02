use super::*;

fn discover(f: &mut Fixture, app: &Rc<Settings>) -> u64 {
    app.show();
    read_discovery(f)
}

fn read_discovery(f: &mut Fixture) -> u64 {
    fetch(f, "GET", "/account/me");
    let id = f.operation("profiles").0;
    fetch(f, "GET", api::CONTRACT);
    fetch(f, "GET", "/settings/values/effective?");
    id
}

fn reinstall(f: &Fixture) {
    let data = f.saved.active().unwrap();
    f.saved.edit(|reg, store| reg.save_session(store, &data, true, true, 200)).unwrap();
}

fn start_pages(app: &Settings) -> Vec<Value> {
    let mut pages = vec![];
    while let Some(effect) = app.ui.take() {
        if let Effect::Page(kind, _, doc) = effect {
            if kind == "start" { pages.push(doc); }
        }
    }
    pages
}

#[test]
fn saved_adult_reclassified_as_child_cannot_see_or_invoke_pin_actions() {
    let (mut f, app, _) = setup(false);
    let profiles = discover(&mut f, &app);
    let loading = page(&app);
    f.reply(profiles, json!({"ok":[{"id":"other","isChild":false},{"id":"one","isChild":true}]}));
    let child = page(&app);
    for key in ["child-pin", "child-pin-remove"] {
        assert!(!rows(&child).any(|r| r["key"] == key));
        assert!(!rows(&loading).any(|r| r["key"] == key));
        assert!(!app.state.borrow().runs.contains_key(key));
        ok(&app, key);
    }
    // A row captured before a redraw must also fail the invocation check.
    app.editor().unwrap().run(Action::Pin("set"));
    assert!(start_pages(&app).is_empty());
}

#[test]
fn a_new_visit_retires_the_pin_edit_before_rechecking_adulthood() {
    let (mut f, app, host) = setup(false);
    let id = discover(&mut f, &app);
    f.reply(id, json!({"ok":[{"id":"one","isChild":false}]}));
    assert!(rows(&page(&app)).any(|r| r["key"] == "child-pin"));
    ok(&app, "child-pin");
    let prompt = start_pages(&app).pop().unwrap();
    assert_eq!(prompt["kind"], "pin");

    app.ui.begin_page("settings", "");
    app.on_show("settings");
    let id = discover(&mut f, &app);
    let retired = start_pages(&app);
    f.reply(id, json!({"ok":[{"id":"one","isChild":true}]}));
    assert!(retired.iter().any(|p| p["kind"] == "none"));
    assert!(!rows(&page(&app)).any(|r| r["key"] == "child-pin"));
    host.entry.action("startAction", &[prompt["revision"].clone(), json!("pin"), json!("5".repeat(4))]);
    assert!(start_pages(&app).is_empty());
    assert!(!child::pin_set(&f.saved.store.borrow()));
}

#[test]
fn a_reinstalled_login_cannot_continue_the_same_pin_prompt() {
    let (f, app, host) = ready();
    ok(&app, "child-pin");
    let prompt = start_pages(&app).pop().unwrap();
    assert_eq!(prompt["kind"], "pin");
    reinstall(&f);
    host.entry.action("startAction", &[prompt["revision"].clone(), json!("pin"), json!("5".repeat(4))]);
    let pages = start_pages(&app);
    assert!(!pages.iter().any(|p| p["kind"] == "pin"));
    assert!(pages.iter().any(|p| p["kind"] == "none"));
}

#[test]
fn replacing_a_confirmed_login_invalidates_encryption_and_requires_discovery_again() {
    let (mut f, app, host) = setup(false);
    let profiles = discover(&mut f, &app);
    f.reply(profiles, json!({"ok":[{"id":"one","isChild":false}]}));
    ok(&app, "phone-encryption");
    assert_eq!(page(&app)["over"]["kind"], "ask");
    reinstall(&f);
    pick(&app, 1);
    assert!(host.calls.borrow().is_empty());
    assert!(app.editor().is_none());

    app.ui.begin_page("settings", "");
    let profiles = discover(&mut f, &app);
    let fresh = page(&app);
    assert!(fresh["over"].is_null());
    assert!(!rows(&fresh).any(|r| r["key"] == "phone-encryption" || r["key"] == "child-pin"));
    f.reply(profiles, json!({"ok":[{"id":"one","isChild":false}]}));
    ok(&app, "phone-encryption");
    pick(&app, 1);
    assert_eq!(&*host.calls.borrow(), &["enable"]);
}

#[test]
fn a_reinstalled_login_cannot_clear_shared_art_or_renew_a_refused_write() {
    for status in [204, 401] {
        let (mut f, app, _) = ready();
        app.editor().unwrap().title_art(false, false, true);
        let put = fetch(&mut f, "PUT", "/settings/values/ui.title_art?scope=profile_device").0;
        page(&app);
        reinstall(&f);
        f.answer(put, status, Value::Null);
        assert!(f.io.take().is_none(), "continued after {status}");
        assert!(app.ui.take().is_none());
    }
}

#[test]
fn ordinary_rotation_preserves_the_editor_and_shares_one_renewal() {
    let (mut f, app, host) = ready();
    let editor = app.editor().unwrap();
    editor.title_art(false, false, true);
    ok(&app, CREDITS);
    ok(&app, "phone-encryption");
    let art = fetch(&mut f, "PUT", "/settings/values/ui.title_art").0;
    let credits = fetch(&mut f, "PUT", "/settings/values/playback.auto_skip_credits").0;
    f.answer(art, 401, Value::Null);
    f.answer(credits, 401, Value::Null);
    let renew = f.operation("renew").0;
    assert!(f.io.take().is_none());
    f.reply(renew, json!({"ok":{"accessToken":"renewed","refreshToken":"replacement"}}));
    assert!(editor.live());
    let retries = [f.fetch(), f.fetch()];
    assert!(f.io.take().is_none());
    for (id, work) in retries {
        assert!(matches!(work, Work::Fetch {method:"PUT", heads, ..} if heads.contains("authorization: Bearer renewed")));
        f.answer(id, 204, Value::Null);
    }
    fetch(&mut f, "DELETE", "/settings/values/ui.title_art?scope=profile&");
    assert!(f.io.take().is_none());
    pick(&app, 1);
    assert_eq!(&*host.calls.borrow(), &["enable"]);
}

#[test]
fn failed_rapid_toggles_restore_the_last_confirmed_value_and_source_in_either_order() {
    for reverse in [false, true] {
        for first_ok in [false, true] {
            let (mut f, app, _) = ready();
            app.state.borrow_mut().sources.insert(CREDITS.into(), "profile".into());
            ok(&app, CREDITS);
            let path = "/settings/values/playback.auto_skip_credits";
            let (a, first) = fetch(&mut f, "PUT", path);
            ok(&app, CREDITS);
            let (b, second) = fetch(&mut f, "PUT", path);
            assert_eq!(first["value"], false);
            assert_eq!(second["value"], true);
            for id in if reverse { [b, a] } else { [a, b] } {
                f.answer(id, if id == a && first_ok { 204 } else { 503 }, Value::Null);
            }
            let doc = page(&app);
            let s = app.state.borrow();
            assert_eq!(s.values[CREDITS], !first_ok);
            assert_eq!(s.sources[CREDITS], if first_ok { "profile_device" } else { "profile" });
            assert_eq!(row(&doc, CREDITS)["on"], !first_ok);
            assert_eq!(row(&doc, CREDITS)["custom"], first_ok);
            assert!(!s.saving.contains(CREDITS) && !s.error.is_empty());
        }
    }
}

#[test]
fn refused_caption_edits_restore_the_confirmed_preview() {
    for brightness in [false, true] {
        let (mut f, app, _) = ready();
        let original = page(&app)["preview"].clone();
        let editor = app.editor().unwrap();
        let mut ids = vec![];
        for value in [40, 50] {
            if brightness {
                editor.set_brightness("sdr", value);
            } else {
                ok(&app, "subtitle-appearance-fontSize");
            }
            f.tasks.drain();
            ids.push(f.fetch().0);
        }
        for id in ids { f.answer(id, 503, Value::Null); }
        assert_eq!(page(&app)["preview"], original);
    }
}

#[test]
fn profile_evidence_restricts_settings_and_rebinds_phones_only_for_the_original_login() {
    for case in ["child","conflict","duplicates","replaced","adult"] {
        let (mut f, app, host) = setup(false);
        f.saved.store.borrow_mut().set("silo-webos-child-pin-v1".into(), "synthetic".into());
        let reply = discover(&mut f, &app);
        if case == "replaced" { reinstall(&f); }
        let mut rows = vec![json!({"id":"one","isChild":matches!(case,"child" | "replaced")})];
        if matches!(case,"duplicates" | "conflict") {
            rows.push(json!({"id":"one","isChild":case == "conflict"}));
        }
        f.reply(reply,json!({"ok":rows}));
        let restricted = matches!(case,"child" | "conflict");
        let active = f.saved.active().unwrap();
        assert!(active["profileIsChild"] == restricted, "case {case}");
        assert!(child::leaving_needs_pin(&f.saved.store.borrow(),Some(&active)) == restricted);
        assert!(app.state.borrow().adult == (case == "adult"));
        let mut rebound = false;
        while let Some(event) = app.ui.take() { rebound |= matches!(event, Effect::PhonesFor); }
        assert!(rebound == restricted);
        if case != "adult" {
            ok(&app,"phone-encryption");
            pick(&app,1);
            assert!(host.calls.borrow().is_empty());
        }
    }
}

fn install_pin(f: &Fixture) {
    let mut store = f.saved.store.borrow_mut();
    child::begin_set(&store, &"5".repeat(4)).unwrap().run().finish_set(&mut store).unwrap();
}

fn departure(other: bool) -> (Fixture, Rc<Settings>, Rc<Services>) {
    let (f, app, host) = setup(true);
    if other {
        let grant = json!({"serverUrl":HOME,"userId":"other","username":"Other",
            "accessToken":"other-access","refreshToken":"other-refresh"});
        f.saved.edit(|reg,s| reg.add_sign_in(s,&grant,false,3)).unwrap();
    }
    install_pin(&f);
    app.owner.replace(Some(app.ui.session().unwrap()));
    app.visit.set(app.ui.visit());
    app.state.borrow_mut().contract = Some(contract());
    app.editor().unwrap().draw();
    (f, app, host)
}

fn confirm_departure(app: &Rc<Settings>, host: &Services, route: &str) -> Value {
    if route == "rail" { assert!(app.action("settingsSignOut", &[])); }
    else { ok(app, route); }
    assert!(page(app)["over"]["kind"] == "ask");
    pick(app,1);
    while let Some(effect) = app.ui.take() {
        match effect {
            Effect::Action(name,args) => { assert!(host.entry.action(&name,&args)); }
            Effect::Page(kind,_,doc) if kind == "start" && doc["kind"] == "pin" => return doc["revision"].clone(),
            _ => {}
        }
    }
    panic!("expected a household PIN request")
}

#[test]
fn settings_departure_rechecks_the_login_before_applying_a_pin_reply() {
    for route in ["rail", "account-0", "account-1"] {
        let other = route == "account-1";
        let (mut f, app, host) = departure(other);
        let revision = confirm_departure(&app, &host, route);
        host.entry.action("startAction", &[revision, json!("pinBack"), json!("")]);
        assert!(f.saved.active().is_some() && child::pin_set(&f.saved.store.borrow()));
        assert!(f.saved.saved(HOME,"other").is_some() == other);

        let revision = confirm_departure(&app, &host, route);
        host.entry.action("startAction", &[revision, json!("pin"), json!("5".repeat(4))]);
        f.tasks.drain();
        let Some((id, Work::Pin(work))) = f.io.take() else { panic!("expected PIN work") };
        if other {
            let grant = f.saved.saved(HOME,"other").unwrap();
            f.saved.edit(|r,s| r.save_session(s,&grant,false,true,4)).unwrap();
        } else { reinstall(&f); }
        f.io.deliver(id, Reply::Pin(Rc::new(work.run())));
        f.tasks.drain();
        assert!(f.saved.active().is_some() && child::pin_set(&f.saved.store.borrow()), "{route}");
        assert!(f.saved.saved(HOME,"other").is_some() == other);
        assert!(f.io.take().is_none());
    }
}

fn approve_removal(f: &mut Fixture, host: &Services, revision: Value) {
    host.entry.action("startAction", &[revision, json!("pin"), json!("5".repeat(4))]);
    f.tasks.drain();
    let Some((id, Work::Pin(work))) = f.io.take() else { panic!("expected PIN work") };
    f.io.deliver(id, Reply::Pin(Rc::new(work.run())));
    f.tasks.drain();
}

#[test]
fn an_inactive_row_signs_out_only_its_own_login_after_approval() {
    let (mut f, app, host) = departure(true);
    let revision = confirm_departure(&app, &host, "account-1");
    approve_removal(&mut f, &host, revision);
    assert!(f.saved.active().unwrap()["userId"] == "reader");
    assert!(f.saved.saved(HOME,"other").is_none() && child::pin_set(&f.saved.store.borrow()));
    f.operation("signOut");
    assert!(f.io.take().is_none());
}

#[test]
fn a_queued_settings_sign_out_cannot_remove_a_reinstalled_login() {
    let (f, app, host) = ready();
    assert!(app.action("settingsSignOut", &[]));
    assert!(page(&app)["over"]["kind"] == "ask");
    pick(&app,1);
    let Some(Effect::Action(name,args)) = app.ui.take() else { panic!("expected a sign-out action") };
    reinstall(&f);
    assert!(host.entry.action(&name,&args));
    assert!(f.saved.active().is_some());
}

#[test]
fn an_offline_revisit_ignores_an_earlier_visits_adult_answer() {
    let (mut f, app, host) = setup(false);
    let initial = discover(&mut f, &app);
    f.reply(initial, json!({"ok":[{"id":"one","isChild":false}]}));
    let doc = page(&app);
    for key in ["child-pin", "phone-encryption"] { assert!(rows(&doc).any(|r| r["key"] == key)); }
    app.ui.begin_page("settings", "");
    let late = discover(&mut f, &app);
    let pending = page(&app);
    app.ui.begin_page("settings", "");
    let current = discover(&mut f, &app);
    f.reply(current, json!({"error":{"network":true}}));
    f.reply(late, json!({"ok":[{"id":"one","isChild":false}]}));
    let offline = page(&app);
    for key in ["child-pin", "phone-encryption", "diag-debug-logging"] {
        assert!(!rows(&pending).chain(rows(&offline)).any(|r| r["key"] == key));
        assert!(!app.state.borrow().runs.contains_key(key));
        ok(&app, key);
    }
    assert!(app.ui.take().is_none() && host.calls.borrow().is_empty());
}

#[test]
fn only_an_unambiguous_adult_answer_unlocks_the_current_visit() {
    for (saved_child, report) in [
        (true, json!([{"id":"one","isChild":false}])),
        (false, json!([{"id":"one","isChild":null}])),
        (false, json!([{"id":"one"}])),
        (false, json!([{"id":"other","isChild":false}])),
        (false, json!([])),
    ] {
        let (mut f, app, host) = setup(saved_child);
        let id = discover(&mut f, &app);
        f.reply(id, json!({"ok":report}));
        let doc = page(&app);
        for key in ["child-pin", "phone-encryption", "phone-reset"] {
            assert!(!rows(&doc).any(|r| r["key"] == key));
            ok(&app, key);
        }
        pick(&app, 1);
        assert!(host.calls.borrow().is_empty() && start_pages(&app).is_empty());
    }
}

fn rotate_viewer(f: &mut Fixture) {
    let pending = f.launch(|client| async move {
        client.get(&client.session().unwrap(), "/account/me").await
    });
    let request = fetch(f, "GET", "/account/me").0;
    f.answer(request, 401, Value::Null);
    let renew = f.operation("renew").0;
    f.reply(renew, json!({"ok":{"accessToken":"new","refreshToken":"replacement"}}));
    let retry = fetch(f, "GET", "/account/me").0;
    f.answer(retry, 200, json!({}));
    assert!(pending.take().is_ok());
}

#[test]
fn queued_sensitive_actions_require_the_same_visit_login_and_profile_proof() {
    for change in ["login", "proof", "leave", "rotate"] {
        let (mut f, app, host) = setup(false);
        host.phones.replace(vec![("synthetic-device".into(), "Handset".into())]);
        let id = discover(&mut f, &app);
        f.reply(id, json!({"ok":[{"id":"one","isChild":false}]}));
        let doc = page(&app);
        let key = text(&rows(&doc).find(|r| r["value"] == "Forget").unwrap()["key"]);
        let editor = app.editor().unwrap();
        let forget = app.state.borrow().runs[key].clone();
        let pin = app.state.borrow().runs["child-pin"].clone();
        ok(&app, "phone-encryption");
        assert_eq!(page(&app)["over"]["kind"], "ask");
        match change {
            "login" => reinstall(&f),
            "proof" => {
                let mut next = viewer();
                next["profileToken"] = "new-proof".into();
                f.replace(next);
            }
            "leave" => {
                app.ui.begin_page("rails", "home");
                app.on_show("rails");
            }
            _ => rotate_viewer(&mut f),
        }
        // Keep the phone available while checking both independent callbacks.
        host.writable.set(false);
        pick(&app, 1);
        editor.run(forget);
        editor.run(pin);
        let opened = start_pages(&app).iter().any(|p| p["kind"] == "pin");
        if change == "rotate" {
            assert_eq!(&*host.calls.borrow(), &["enable", "synthetic-device"]);
            assert!(opened);
        } else {
            assert!(host.calls.borrow().is_empty() && !opened, "{change}");
        }
        assert!(f.io.take().is_none());
    }
}

#[test]
fn forgotten_row_keys_cannot_write_after_departure() {
    let (mut f, app, _) = ready();
    let old = page(&app);
    assert!(rows(&old).any(|r| r["key"] == CREDITS));
    app.forget();
    ok(&app, CREDITS);
    ok(&app, "reduce-motion");
    f.tasks.drain();
    assert!(app.state.borrow().runs.is_empty());
    assert!(app.ui.take().is_none() && f.io.take().is_none());
    assert!(!local::motion_reduced(&f.saved.store.borrow()));
}

fn report_child(f: &mut Fixture, profiles: u64) {
    f.reply(profiles, json!({"ok":[{"id":"one","isChild":true}]}));
    assert!(f.saved.active().unwrap()["profileIsChild"] == true);
    // Leave the new child-scoped discovery reads pending.
    read_discovery(f);
}

#[test]
fn settings_rail_signs_out_the_last_account_once_and_only_prompts_a_child() {
    for restricted in [true, false] {
        let (mut f, app, host) = setup(false);
        install_pin(&f);
        let profiles = discover(&mut f, &app);
        if restricted { report_child(&mut f, profiles); }
        assert!(app.action("settingsSignOut", &[]));
        assert_eq!(page(&app)["over"]["kind"], "ask");
        pick(&app, 1);
        let Some(Effect::Action(name, args)) = app.ui.take() else { panic!("expected sign-out action") };
        assert_eq!(name, "leaveAccount");
        assert!(host.entry.action(&name, &args));
        let prompts: Vec<_> = start_pages(&app).into_iter().filter(|p| p["kind"] == "pin").collect();
        if restricted {
            assert_eq!(prompts.len(), 1);
            assert!(f.saved.saved(HOME, "reader").is_some() && child::pin_set(&f.saved.store.borrow()));
            approve_removal(&mut f, &host, prompts[0]["revision"].clone());
        } else {
            assert!(prompts.is_empty());
        }
        assert!(f.saved.saved(HOME, "reader").is_none());
        assert!(!child::pin_set(&f.saved.store.borrow()));
        assert!(host.entry.action(&name, &args));
        f.tasks.drain();
        let mut ended = 0;
        while let Some((_, work)) = f.io.take() {
            match work {
                Work::Silo { command, .. } if command["op"] == "signOut" => {
                    assert!(command["refresh"] == "before");
                    ended += 1;
                }
                Work::Pin(_) => panic!("unexpected additional PIN check"),
                _ => {} // The empty account list starts a new sign-in.
            }
        }
        assert_eq!(ended, 1);
    }
}

#[test]
fn a_late_child_report_keeps_the_chosen_sign_out_across_viewer_rotation() {
    let (mut f, app, host) = setup(false);
    install_pin(&f);
    for (user, label) in [("other", "Other"), ("remaining", "Remaining")] {
        let grant = json!({"serverUrl":HOME,"userId":user,"username":label,
            "accessToken":format!("{user}-access"),"refreshToken":format!("{user}-refresh")});
        f.saved.edit(|reg, store| reg.add_sign_in(store, &grant, false, 3)).unwrap();
    }
    let profiles = discover(&mut f, &app);
    let account_count = |doc: &Value| rows(doc).filter(|r| text(&r["key"]).starts_with("account-")).count();
    let before = page(&app);
    assert_eq!(account_count(&before), 3);
    assert_eq!(row(&before, "account-1")["label"], "Other");
    ok(&app, "account-1");
    let question = page(&app)["over"].clone();
    assert_eq!(question["kind"], "ask");
    report_child(&mut f, profiles);
    assert_eq!(page(&app)["over"], question);
    pick(&app, 1);
    let prompt = start_pages(&app).pop().unwrap();
    assert_eq!(prompt["kind"], "pin");
    assert!(f.saved.saved(HOME, "other").is_some());
    rotate_viewer(&mut f);
    approve_removal(&mut f, &host, prompt["revision"].clone());

    let viewer = f.saved.active().unwrap();
    assert!(viewer["userId"] == "reader" && viewer["profileIsChild"] == true);
    assert!(viewer["refreshToken"] == "replacement" && child::pin_set(&f.saved.store.borrow()));
    assert!(f.saved.saved(HOME, "other").is_none() && f.saved.saved(HOME, "remaining").is_some());
    let after = page(&app);
    assert_eq!(account_count(&after), 2);
    assert!(text(&row(&after, "account-0")["label"]).ends_with(" (current)"));
    assert_eq!(row(&after, "account-1")["label"], "Remaining");
    assert!(!rows(&after).any(|r| r["label"] == "Other"));
    assert!(f.operation("signOut").1["refresh"] == "other-refresh");
    assert!(f.io.take().is_none());
}

#[test]
fn a_child_report_keeps_the_current_sign_out_question_but_retires_other_confirmations() {
    for key in ["account-0", "subtitle-appearance-reset"] {
        let (mut f, app, host) = setup(false);
        install_pin(&f);
        let profiles = discover(&mut f, &app);
        app.state.borrow_mut().contract = Some(contract());
        app.editor().unwrap().draw();
        ok(&app, key);
        assert_eq!(page(&app)["over"]["kind"], "ask");
        report_child(&mut f, profiles);
        let restricted = page(&app);
        if key == "account-0" {
            assert_eq!(restricted["over"]["kind"], "ask");
            pick(&app, 1);
            let Some(Effect::Action(name, args)) = app.ui.take() else { panic!("expected sign-out action") };
            assert_eq!(name, "leaveAccount");
            assert!(host.entry.action(&name, &args));
            let prompt = start_pages(&app).pop().unwrap();
            assert_eq!(prompt["kind"], "pin");
            host.entry.action("startAction", &[prompt["revision"].clone(), json!("pinBack"), json!("")]);
        } else {
            assert!(restricted["over"].is_null());
            pick(&app, 1);
            assert!(app.ui.take().is_none());
        }
        f.tasks.drain();
        assert!(f.saved.saved(HOME, "reader").is_some() && child::pin_set(&f.saved.store.borrow()));
        assert!(f.io.take().is_none());
    }
}

#[test]
fn subtitle_boundary_late_settings_restriction_removes_provider_metadata() {
    for writable in [false, true] {
        let (mut f, app, _host) = if writable { setup(false) } else { setup_with(Fixture::new(viewer())) };
        let profiles = discover(&mut f, &app);
        page(&app);
        app.on_show("film");
        app.ui.begin_level("film", "m", 1, true);
        app.ui.panel(json!({"title":"Playback Options","lines":[{"label":"Provider result"}]}), |_| {}, None);
        assert_ne!(app.ui.current_panel(), 0);
        f.reply(profiles, json!({"ok":[{"id":"one","isChild":true}]}));
        assert_eq!(f.saved.active().unwrap()["profileIsChild"], true);
        assert_eq!(app.ui.current_panel(), 0);
        let mut closed = false;
        while let Some(effect) = app.ui.take() {
            if let Effect::Page(kind, _, doc) = effect {
                if kind == "panel" { closed = doc.is_null(); }
            }
        }
        assert!(closed);
    }
}

#[test]
fn a_child_reply_after_back_locks_departure_and_rebinds_phones_even_when_saving_fails() {
    for case in ["saved", "save failed", "refreshed"] {
        let (mut f, app, host) = if case == "save failed" { setup_with(Fixture::new(viewer())) } else { setup(false) };
        f.saved.store.borrow_mut().set("silo-webos-child-pin-v1".into(), "synthetic".into());
        let profiles = discover(&mut f, &app);
        page(&app);
        app.on_show("rails");
        app.ui.begin_level("rails", "home", 1, true);
        if case == "refreshed" { rotate_viewer(&mut f); }
        f.reply(profiles, json!({"ok":[{"id":"one","isChild":true}]}));

        let active = f.saved.active().unwrap();
        assert_eq!(active["profileIsChild"], true, "{case}");
        if case == "refreshed" { assert_eq!(active["refreshToken"], "replacement"); }
        assert!(child::held_by(&f.saved.store.borrow()).is_some());
        assert!(child::leaving_needs_pin(&f.saved.store.borrow(), Some(&active)));
        let mut phones = vec![];
        let mut warned = false;
        while let Some(effect) = app.ui.take() {
            match effect {
                Effect::PhonesAway => phones.push("away"),
                Effect::PhonesFor => phones.push("rebind"),
                Effect::Notice(_) => warned = true,
                Effect::Show(kind, id) => assert!(kind == "rails" && id == "home"),
                Effect::Page(kind, _, _) => assert_ne!(kind, "settings"),
                _ => {}
            }
        }
        assert_eq!(phones, ["away", "rebind"]);
        assert_eq!(warned, case == "save failed");
        assert!(f.io.take().is_none());
        assert!(host.entry.action("openSettings", &[]));
        assert_eq!(start_pages(&app).pop().unwrap()["kind"], "pin");
    }
}

#[test]
fn a_departed_visit_cannot_unlock_or_restrict_another_login_or_profile() {
    for case in ["login", "proof", "profile", "adult"] {
        let (mut f, app, _) = setup(false);
        let profiles = discover(&mut f, &app);
        page(&app);
        app.on_show("rails");
        app.ui.begin_level("rails", "home", 1, true);
        match case {
            "login" => reinstall(&f),
            "proof" => {
                let mut next = viewer();
                next["profileToken"] = "different".into();
                f.replace(next);
            }
            "profile" => switch(&f),
            _ => {}
        }
        let before = f.saved.active().unwrap();
        f.reply(profiles, json!({"ok":[{"id":"one","isChild":case != "adult"}]}));
        assert_eq!(f.saved.active().unwrap(), before, "{case}");
        assert!(!app.state.borrow().adult);
        assert!(app.ui.take().is_none() && f.io.take().is_none());
    }
}

#[test]
fn an_older_visits_child_reply_retires_the_current_visits_adult_prompt() {
    let (mut f, app, host) = setup(false);
    let earlier = discover(&mut f, &app);
    page(&app);
    app.on_show("settings");
    app.ui.begin_page("settings", "");
    let later = discover(&mut f, &app);
    f.reply(later, json!({"ok":[{"id":"one","isChild":false}]}));
    assert!(rows(&page(&app)).any(|r| r["key"] == "child-pin"));
    ok(&app, "child-pin");
    let prompt = start_pages(&app).pop().unwrap();
    assert_eq!(prompt["kind"], "pin");

    f.reply(earlier, json!({"ok":[{"id":"one","isChild":true}]}));
    assert_eq!(f.saved.active().unwrap()["profileIsChild"], true);
    let restricted = page(&app);
    assert!(!rows(&restricted).any(|r| r["key"] == "child-pin" || r["key"] == "phone-encryption"));
    assert!(restricted["over"].is_null());
    let refresh = read_discovery(&mut f);
    host.entry.action("startAction", &[prompt["revision"].clone(), json!("pin"), json!("5".repeat(4))]);
    f.reply(refresh, json!({"ok":[{"id":"one","isChild":false}]}));
    assert!(start_pages(&app).is_empty());
    assert!(!app.state.borrow().adult && !child::pin_set(&f.saved.store.borrow()));
    assert!(f.io.take().is_none());
}

#[test]
fn home_removal_expired_settings_row_forgets_only_its_account_after_approval() {
    let (mut f, app, host) = departure(true);
    f.saved.edit(|r,s| r.clear_session(s, HOME, Some("other"))).unwrap();
    app.editor().unwrap().draw();
    let layout = |user: &str| format!("luge-home-sections-v2|{}", json!([HOME,user,"hidden"]));
    let search = |user: &str| format!("luge-recent-searches-v1|{HOME}|{user}|hidden");
    let shared = format!("silo-webos-home-sections.{HOME}.hidden");
    for key in [layout("other"), search("other"), layout("reader"), search("reader"), shared.clone()] {
        f.saved.store.borrow_mut().set(key, "keep".into());
    }
    let revision = confirm_departure(&app, &host, "account-1");
    assert!(f.saved.store.borrow().get(&layout("other")).is_some());
    approve_removal(&mut f, &host, revision);
    assert!(f.saved.active().unwrap()["userId"] == "reader");
    assert!(f.saved.edit(|r,s| r.saved_accounts(s)).unwrap() == 1);
    let store = f.saved.store.borrow();
    assert!(store.get(&layout("other")).is_none() && store.get(&search("other")).is_none());
    assert!(store.get(&layout("reader")).is_some() && store.get(&search("reader")).is_some());
    assert!(store.get(&shared).is_some() && child::pin_set(&store));
    assert!(f.io.take().is_none());
}

#[test]
fn a_supported_caption_family_is_offered_saved_and_restored_when_refused() {
    use crate::runtime::ui::CAPTION_FACES;
    // A failed assertion must not leave the face named for the next test on this thread.
    struct Clear;
    impl Drop for Clear { fn drop(&mut self) { CAPTION_FACES.set(None) } }
    let _clear = Clear;
    CAPTION_FACES.set(Some(spool_handoff::SubtitleFamily::Serif));
    for status in [200, 503] {
        let (mut f, app, _) = ready();
        app.editor().unwrap().draw();
        let doc = page(&app);
        let offered = list(&row(&doc,"subtitle-appearance-fontFamily")["pills"]).len();
        assert_eq!(offered,2,"sans and serif only: {}",row(&doc,"subtitle-appearance-fontFamily"));
        let original = app.state.borrow().look["fontFamily"].clone();
        ok(&app,"subtitle-appearance-fontFamily");
        f.tasks.drain();
        let id = f.fetch().0;
        f.answer(id,status,json!({}));
        let shown = app.state.borrow().look["fontFamily"].clone();
        assert_eq!(shown,if status == 200 { json!("serif") } else { original });
    }
}
