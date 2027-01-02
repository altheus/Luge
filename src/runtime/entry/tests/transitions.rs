use super::*;

fn last_panel(app: &Entry) -> Value {
    let mut panel = None;
    while let Some(effect) = app.ui.take() {
        if let Effect::Page(kind, _, doc) = effect {
            if kind == "panel" && doc.is_object() { panel = Some(doc); }
        }
    }
    panel.expect("expected a panel")
}

#[test]
fn setup_and_invitation_reject_overlong_utf8_passwords_before_posting() {
    for first in [true, false] {
        let (_disk, mut f, app) = saved(false);
        f.saved.edit(|r,s| r.clear_session(s, HOME, Some("reader"))).unwrap();
        app.new_account(HOME, first);
        let pick = |i| app.ui.choose(app.ui.current_panel(), i);
        let password = format!("{} ", "é".repeat(36));
        let save = if first { 3 } else { 4 };
        let fields = ["Reader", "viewer@example.test", password.as_str(), "invite"];
        for (i, value) in fields.iter().take(save).enumerate() {
            pick(i);
            send(&app, "typed", value);
        }
        pick(save);
        f.tasks.drain();
        let panel = last_panel(&app);
        assert!(panel["at"] == 2 && text(&panel,"text").contains("72") && f.io.take().is_none());
    }
}

#[test]
fn setup_and_invitation_validate_locally_hide_refusals_and_retry_the_same_form() {
    for first in [true, false] {
        let (_disk, mut f, app) = saved(false);
        f.saved.edit(|r,s| r.clear_session(s, HOME, Some("reader"))).unwrap();
        app.new_account(HOME, first);
        let pick = |i| app.ui.choose(app.ui.current_panel(), i);
        let save = if first { 3 } else { 4 };
        pick(save);
        assert!(last_panel(&app)["at"] == 0);
        f.tasks.drain();
        assert!(f.io.take().is_none());
        for (i, value) in [" Reader ", " viewer@example.test ", "  synthetic  "].iter().enumerate() {
            pick(i);
            send(&app, "typed", value);
        }
        if !first {
            pick(save);
            assert!(last_panel(&app)["at"] == 3);
            f.tasks.drain();
            assert!(f.io.take().is_none());
            pick(3);
            send(&app, "typed", " invitation ");
        }
        let op = if first { "setup" } else { "signup" };
        for retry in [false, true] {
            pick(save);
            pick(save);
            f.tasks.drain();
            let (id, command) = f.operation(op);
            assert!(command["username"] == "Reader" && command["email"] == "viewer@example.test");
            assert!(command["password"] == "  synthetic  ");
            assert!(if first { command.get("invite").is_none() } else { command["invite"] == "invitation" });
            assert!(f.io.take().is_none());
            if !retry {
                f.reply(id, json!({"error":{"status":409,"message":"untrusted response"}}));
                let panel = last_panel(&app);
                assert!(!text(&panel,"text").is_empty() && !panel.to_string().contains("untrusted response"));
                assert!(!panel.to_string().contains("synthetic") && !panel.to_string().contains("invitation "));
                assert!(f.saved.active().is_none());
            } else {
                f.reply(id, json!({"ok":grant(HOME,"reader")}));
                assert!(f.saved.active().unwrap()["refreshToken"] == "next");
                assert!(app.ui.current_panel() == 0);
                let list = f.operation("profiles").0;
                f.reply(list, json!({"ok":[]}));
                let front = app.state.borrow().front.clone();
                assert!(front["kind"] == "profiles" && text(&front,"error").contains("Silo on the web"));
                assert!(front["actions"] == json!([
                    ["Try again","profiles"],["Change account","changeAccount"],["Sign out","signOut"]
                ]));
                assert!(f.io.take().is_none());
                send(&app, "act", "profiles");
                f.tasks.drain();
                let retry = f.operation("profiles").0;
                f.reply(retry, json!({"ok":[
                    {"id":"first","name":"First","isPrimary":true,"isChild":false,"hasPin":true}
                ]}));
                assert!(app.state.borrow().front["kind"] == "profiles");
                send(&app, "profile", "first");
                assert!(app.state.borrow().front["kind"] == "pin");
                let live = f.saved.active().unwrap();
                assert!(live.get("profileId").is_none() && live.get("profileToken").is_none());
                assert!(f.io.take().is_none());
                no_home(&app);
            }
        }
    }
}

#[test]
fn malformed_profile_replies_do_not_offer_first_profile_setup_or_cached_tiles() {
    let (_disk, mut f, app) = saved(false);
    chooser(&app, &mut f, true);
    for reply in [json!({"ok":null}), json!({"ok":{}}), json!({"error":{"status":503}})] {
        app.action("profiles", &[]);
        f.tasks.drain();
        let list = f.operation("profiles").0;
        f.reply(list, reply);
        let front = app.state.borrow().front.clone();
        assert!(front["kind"] == "profiles" && front["people"] == json!([]));
        assert!(!text(&front, "error").is_empty() && !text(&front, "error").contains("Silo on the web"));
        assert!(app.chooser().is_none() && f.io.take().is_none());
    }
}

#[test]
fn expiry_is_mount_sensitive_and_retires_the_panel_pin_player_and_viewer_together() {
    for (saved_suffix, reported_suffix) in [("", "///"), ("/", "")] {
        let (_disk, f, app) = saved(true);
        let mut current = f.saved.active().unwrap();
        current["serverUrl"] = format!("{HOME}{saved_suffix}").into();
        f.replace(current);
        let old = app.step();
        let reply = Rc::new(Cell::new(None));
        let out = reply.clone();
        app.request_pin("Phone", Rc::new(move |ok| out.set(Some(ok)))).unwrap();
        app.ui.panel(json!({"title":"Pending","lines":[{"label":"Stay"}]}), |_| {}, None);
        while app.ui.take().is_some() {}
        app.expired(HOME, "reader");
        f.saved.edit(|r,s| r.clear_session(s, HOME, Some("reader"))).unwrap();
        app.expired(&HOME.replace("Media", "media"), "reader");
        app.expired(HOME, "other");
        app.expired(AWAY, "reader");
        assert!(app.ui.take().is_none() && app.step() == old && reply.get().is_none());
        app.expired(&format!("{HOME}{reported_suffix}"), "reader");
        let (mut drop_play, mut forget, mut away, mut code) = (false, false, false, false);
        while let Some(effect) = app.ui.take() {
            match effect {
                Effect::DropPlay => drop_play = true,
                Effect::Forget => forget = true,
                Effect::PhonesAway => away = true,
                Effect::Page(kind, _, page) if kind == "start" =>
                    code = page["kind"] == "code" && text(&page, "text").contains("signed out"),
                Effect::PhonesFor => panic!("unexpected phone registration"),
                _ => {}
            }
        }
        assert!(drop_play && forget && away && code);
        assert!(app.ui.current_panel() == 0 && app.step() != old && reply.get() == Some(false));
        assert!(app.locked() && !app.allows_phone_rebind());
    }
}

#[test]
fn back_retires_both_the_first_server_probe_and_its_timeout() {
    let (_disk, mut f, app) = saved(false);
    f.saved.edit(|r,s| r.remove(s, "local")).unwrap();
    app.action("begin", &[]);
    send(&app,"server", AWAY);
    f.tasks.drain();
    let Some((timer,Work::Timer(_))) = f.io.take() else { panic!("expected timeout") };
    let probe = f.operation("checkAddress").0;
    assert!(app.state.borrow().front["kind"] == "wait");
    send(&app,"startBack","");
    let revision = app.state.borrow().revision;
    f.reply(probe, json!({"ok":false}));
    f.io.deliver(timer, Reply::Elapsed);
    f.tasks.drain();
    assert!(app.state.borrow().front["kind"] == "server" && app.state.borrow().revision == revision);
    assert!(f.saved.edit(|r,s| r.all(s)).unwrap().is_empty() && f.io.take().is_none());
}

#[test]
fn stale_profile_save_cannot_redraw_after_departure_or_a_new_management_visit() {
    for reopen in [true, false] {
        for refuse in [true, false] {
            let (_disk, mut f, app) = saved(false);
            edit_selected(&app, &mut f);
            app.ui.choose(app.ui.current_panel(), 5);
            f.tasks.drain();
            let patch = f.operation("updateProfile").0;
            if reopen {
                app.ui.panel_back(app.ui.current_panel());
                send(&app, "act", "doneManaging");
                f.tasks.drain();
                let reload = f.operation("profiles").0;
                f.reply(reload,json!({"ok":[{"id":"primary","name":"Manager","isPrimary":true,
                    "isChild":false,"hasPin":false},{"id":"one","name":"Viewer","isChild":false,"hasPin":false}]}));
                send(&app, "act", "manageProfiles");
                assert!(app.state.borrow().front["title"] == "Manage Profiles");
            } else {
                app.ui.forget();
                app.forget();
            }
            while app.ui.take().is_some() {}
            let step = app.step();
            let result = if refuse { json!({"error":{"status":409}}) } else { json!({"ok":null}) };
            f.reply(patch,result);
            assert!(app.step() == step && app.ui.current_panel() == 0);
            assert!(app.ui.take().is_none() && f.io.take().is_none());
        }
    }
}

#[test]
fn setup_after_expiry_keeps_cancelled_fields_and_rejects_an_obsolete_pin_result() {
    let (_disk, mut f, app) = saved(true);
    f.saved.edit(|r,s| r.clear_session(s, HOME, Some("reader"))).unwrap();
    app.action("begin", &[]);
    f.tasks.drain();
    let setup = f.operation("needsSetup").0;
    let _ = f.operation("invites");
    let _ = f.operation("pair");
    send(&app,"startBack","");
    send(&app,"pin",&"5".repeat(4));
    let (id, work) = derivation(&mut f);
    f.reply(setup,json!({"ok":true}));
    app.ui.panel_back(app.ui.current_panel());
    for i in 0..3 {
        app.ui.choose(app.ui.current_panel(),i);
        assert!(app.state.borrow().front["kind"] == "type");
        send(&app,"typeBack","");
        assert!(app.ui.panel_is("Set up your server") && app.locked());
    }
    app.ui.choose(app.ui.current_panel(),4);
    let revision = app.state.borrow().revision;
    f.io.deliver(id, Reply::Pin(Rc::new(work.run())));
    f.tasks.drain();
    assert!(app.state.borrow().revision == revision && app.state.borrow().pad.active());
    assert!(app.locked() && app.destination().is_some_and(|d| d.url == HOME));
    send(&app,"pinBack","");
    assert!(app.ui.panel_is("Set up your server") && !app.allows_phone_rebind());
}

#[test]
fn a_newly_opened_viewer_ignores_initial_hidden_and_waits_for_a_free_return() {
    let (_disk, mut f, app) = saved(false);
    f.saved.edit(|_,s| profile::Launch::EveryTime.write(s));
    let visible = |seen, at, free| {
        assert!(app.action("profileVisibility",&[json!(seen),json!(at),json!(free)]));
    };
    visible(false,1000,false);
    visible(true,2000,true);
    assert!(app.allows_phone_rebind());
    f.saved.edit(|_,s| profile::Launch::AfterHour.write(s));
    visible(false,3000,true);
    visible(false,3200,true);
    visible(true,3_603_000,false);
    f.tasks.drain();
    assert!(app.allows_phone_rebind() && f.io.take().is_none());
    visible(true,3_603_000,true);
    f.tasks.drain();
    let load = f.operation("profiles").0;
    f.reply(load,json!({"ok":[]}));
    assert!(app.state.borrow().front["kind"] == "profiles" && !app.allows_phone_rebind());
    send(&app,"startBack","");
    assert!(!app.allows_phone_rebind());
    no_home(&app);
}

#[test]
fn shared_renewal_recovers_on_the_next_request_without_exchanging_again() {
    let (disk, mut f, app) = saved(false);
    let mut stored = viewer();
    stored["accessToken"] = "".into();
    f.replace(stored);
    f.saved.store.borrow_mut().save();
    let before = f.saved.store.borrow().get(SERVERS);
    fs::create_dir(disk.0.join("prefs.new")).unwrap();
    let read = |f: &mut Fixture| {
        let session = app.ui.session().unwrap();
        f.launch(|client| async move { client.call(&session, "profiles", json!({})).await })
    };
    let first = read(&mut f);
    let second = read(&mut f);
    let renew = f.operation("renew").0;
    assert!(f.io.take().is_none());
    f.reply(renew,json!({"ok":{"accessToken":"memory-only","refreshToken":"updated"}}));
    for _ in 0..2 {
        let (id, command) = f.operation("profiles");
        assert!(command["access"] == "memory-only");
        f.reply(id,json!({"ok":[]}));
    }
    assert!(first.take().is_ok() && second.take().is_ok());
    assert!(matches!(f.saved.event(),Some(client::AccountEvent::UnsavedRenewal)));
    assert!(f.saved.event().is_none() && f.saved.store.borrow().get(SERVERS) == before);
    fs::remove_dir(disk.0.join("prefs.new")).unwrap();
    let third = read(&mut f);
    let (id, command) = f.operation("profiles");
    assert!(command["access"] == "memory-only");
    f.reply(id,json!({"ok":[]}));
    assert!(third.take().is_ok() && f.io.take().is_none() && f.saved.event().is_none());
    let file = Store::open(vec![disk.0.join("prefs")]);
    let row = account::Registry::default().active(&file).unwrap().unwrap();
    let live = &row["session"];
    assert!(live["accessToken"] == "" && live["refreshToken"] == "updated" && live["profileToken"] == "profile-one");
    assert!(!file.get(SERVERS).unwrap().contains("memory-only"));
}

#[test]
fn ordinary_and_recovery_password_replies_keep_the_original_scheme_and_local_slot() {
    for recovery in [false, true] {
        let (_disk, mut f, app) = saved(recovery);
        let stored = "HtTpS://silo.test:8443/Media";
        let mut original = f.saved.active().unwrap();
        original["serverUrl"] = stored.into();
        f.replace(original);
        away(&f, true);
        if recovery {
            f.saved.store.borrow_mut().set(HELD.into(), json!({"userId":"reader","serverUrl":stored}).to_string());
            recover(&app);
        } else { app.sign_in(stored, false, ""); }
        send(&app, "password", "");
        send(&app, "typed", "reader");
        send(&app, "typed", "synthetic");
        f.tasks.drain();
        let Some((id, Work::Silo {server,command,..})) = f.io.take() else { panic!("expected password") };
        assert!(server == HOME && command["op"] == "password");
        f.reply(id, json!({"ok":grant(HOME,"reader")}));
        let row = f.saved.selected().unwrap().unwrap();
        assert!(row["url"] == stored && row["id"] == "local" && row["activeAccountId"] == "a");
        assert!(row["session"]["serverUrl"] == stored && row["session"]["refreshToken"] == "next");
        assert!(f.saved.saved(AWAY,"other").is_some() && !child::pin_set(&f.saved.store.borrow()));
    }
}

#[test]
fn abandoned_sign_ins_never_restore_removed_rows_or_end_saved_or_borrowed_grants() {
    for case in ["account", "server", "same", "other", "loan", "reinstalled"] {
        let (_disk, mut f, app) = saved(false);
        let attempt = signin::Login::capture(&app).unwrap();
        let mut unused = grant(HOME, "reader");
        match case {
            "account" => f.saved.edit(|r,s| r.remove_account(s,HOME,Some("reader"))).unwrap(),
            "server" => f.saved.edit(|r,s| r.remove(s,"local")).unwrap(),
            "same" => unused = viewer(),
            "loan" => unused = fixture::as_loan(unused),
            "other" => unused = grant(HOME,"other"),
            _ => {}
        }
        app.advance();
        assert!(app.signed_in(&attempt, &unused).is_err());
        if case == "reinstalled" {
            f.saved.edit(|r,s| r.save_session(s,&unused,true,true,15)).unwrap();
        }
        f.tasks.drain();
        if matches!(case, "other" | "account" | "server") {
            let (_, command) = f.operation("signOut");
            assert!(command["profiles"] == false && command["access"] == "replacement");
        }
        assert!(f.io.take().is_none() && f.saved.saved(HOME,"other").is_none());
        match case {
            "server" => assert!(f.saved.edit(|r,s| r.all(s)).unwrap().is_empty()),
            "account" => assert!(f.saved.edit(|r,s| r.saved_accounts(s)).unwrap() == 0),
            "reinstalled" => assert!(f.saved.active().unwrap()["refreshToken"] == "next"),
            _ => assert!(f.saved.active().unwrap() == viewer()),
        }
    }
}

#[test]
fn an_expired_child_rejects_an_unrelated_approval_and_needs_the_pin_to_list_accounts() {
    let (_disk, mut f, app) = saved(true);
    f.saved.edit(|r,s| r.clear_session(s, HOME, Some("reader"))).unwrap();
    let attempt = signin::Login::capture(&app).unwrap();
    assert!(app.signed_in(&attempt,&grant(HOME,"other")).is_err());
    f.tasks.drain();
    let (_, command) = f.operation("signOut");
    assert!(command["profiles"] == false && f.saved.active().is_none() && app.locked());
    app.action("begin",&[]);
    f.tasks.drain();
    let _ = f.operation("needsSetup");
    let _ = f.operation("invites");
    let _ = f.operation("pair");
    send(&app,"startBack","");
    send(&app,"pinBack","");
    assert!(app.state.borrow().front["kind"] == "code" && app.ui.current_panel() == 0);
    send(&app,"startBack","");
    approve(&mut f,&app);
    assert!(app.ui.panel_is("Change account") && child::pin_set(&f.saved.store.borrow()));
}

#[test]
fn password_next_trims_only_the_identifier_and_back_preserves_it() {
    let (_disk, mut f, app) = saved(false);
    app.sign_in(HOME, false, "");
    let qr = signin::Login::capture(&app).unwrap();
    send(&app, "password", "");
    assert!(!qr.current(&app));
    assert!(app.state.borrow().front["text"] == "Username or email");
    assert!(app.state.borrow().front["label"] == "Next");
    send(&app, "typed", "   ");
    assert!(app.state.borrow().front["label"] == "Next");
    send(&app, "typed", "  reader@example.test  ");
    assert!(app.state.borrow().front["secret"] == true);
    send(&app, "typeBack", "");
    assert!(app.state.borrow().front["value"] == "reader@example.test");
    send(&app, "typed", "  reader  ");
    send(&app, "typed", "  synthetic  ");
    f.tasks.drain();
    let (_, command) = f.operation("password");
    assert!(command["username"] == "reader");
    assert!(command["password"] == "  synthetic  ");
}

#[test]
fn back_from_identifier_returns_to_code_and_retires_the_form() {
    let (_disk, _f, app) = saved(false);
    app.sign_in(HOME, false, "");
    send(&app, "password", "");
    let form = signin::Login::capture(&app).unwrap();
    send(&app, "typeBack", "");
    assert!(app.state.borrow().front["kind"] == "code");
    assert!(!form.current(&app));
    let returned = signin::Login::capture(&app).unwrap();
    send(&app, "startBack", "");
    assert!(!returned.current(&app));
}

fn network_request(app: &Entry, f: &mut Fixture) -> u64 {
    f.saved.edit(|r,s| r.clear_session(s, HOME, Some("reader"))).unwrap();
    app.sign_in(HOME,false,"");
    f.tasks.drain();
    let _ = f.operation("needsSetup");
    let invites = f.operation("invites").0;
    let _ = f.operation("pair");
    f.reply(invites,json!({"ok":false}));
    let discovery = f.operation("providers").0;
    f.reply(discovery,json!({"ok":[{"id":"plugin:5:lan","installation":"5","name":"Example"}]}));
    send(app,"password","");
    let menu = last_panel(app);
    assert!(text(&menu["lines"][1],"label").contains("Example"));
    assert!(f.io.take().is_none());
    app.ui.choose(app.ui.current_panel(),1);
    f.tasks.drain();
    f.operation("networkLogin").0
}

#[test]
fn network_login_waits_for_explicit_result_consent_and_revokes_every_decline() {
    for case in ["cancel","back","timeout","stale","accept"] {
        let (_disk, mut f, app) = saved(false);
        let post = network_request(&app,&mut f);
        if case=="stale" { app.advance(); }
        let mut candidate = grant(HOME,"second");
        candidate["username"] = "Second account".into();
        f.reply(post,json!({"ok":candidate}));
        assert!(f.saved.saved(HOME,"second").is_none());
        if case!="stale" {
            let page = last_panel(&app);
            assert!(text(&page,"title") == "Second account" && text(&page,"text").contains(HOME));
            assert_eq!(page["at"],0);
            let Some((timer,Work::Timer(_))) = f.io.take() else { panic!("missing consent timeout") };
            let revision = app.ui.current_panel();
            match case {
                "cancel" => app.ui.choose(revision,0),
                "back" => app.ui.panel_back(revision),
                "accept" => app.ui.choose(revision,1),
                _ => {}
            }
            f.io.deliver(timer,Reply::Elapsed);
            f.tasks.drain();
            app.ui.choose(revision,1);
        }
        let mut revoked = 0;
        while let Some((_,work)) = f.io.take() {
            if let Work::Silo {command,..} = work {
                if command["op"]=="signOut" {
                    assert!(command["access"]=="replacement" && command["profiles"]==false);
                    revoked += 1;
                }
            }
        }
        assert_eq!(revoked,usize::from(case!="accept"),"{case}");
        assert_eq!(f.saved.saved(HOME,"second").is_some(),case=="accept","{case}");
    }
}

#[test]
fn network_discovery_is_unavailable_during_child_recovery() {
    let (_disk, mut f, app) = saved(true);
    recover(&app);
    f.tasks.drain();
    f.operation("pair");
    assert!(app.state.borrow().providers.is_empty() && f.io.take().is_none());
}

#[test]
fn network_consent_is_bound_to_the_original_server_and_page() {
    let (_disk, mut f, app) = saved(false);
    let post = network_request(&app,&mut f);
    f.reply(post,json!({"ok":grant(HOME,"second")}));
    let Some((timer,Work::Timer(_))) = f.io.take() else { panic!("missing consent timeout") };
    let revision = app.ui.current_panel();
    away(&f,false);
    f.saved.edit(|r,s| r.activate(s,"second",1)).unwrap();
    app.ui.choose(revision,1);
    f.io.deliver(timer,Reply::Elapsed);
    f.tasks.drain();
    let Some((_,Work::Silo{server,command,..})) = f.io.take() else { panic!("no revocation") };
    assert!(server==HOME && command["op"]=="signOut" && f.io.take().is_none());
    assert!(f.saved.saved(HOME,"second").is_none() && app.destination().unwrap().url==AWAY);
}

#[test]
fn abandoned_network_login_warns_if_logout_cannot_be_confirmed() {
    let (_disk, mut f, app) = saved(false);
    let post = network_request(&app,&mut f);
    app.advance();
    f.reply(post,json!({"ok":grant(HOME,"second")}));
    let revoke = f.operation("signOut").0;
    f.reply(revoke,json!({"ok":{"profiles":[],"ended":false}}));
    let mut warned = false;
    while let Some(effect) = app.ui.take() {
        if let Effect::Notice(words) = effect { warned |= words.contains("may still"); }
    }
    assert!(warned);
}

fn network_household(pin: bool) -> Value {
    json!([{"id":"one","name":"Junior","isChild":true,"hasPin":false},
           {"id":"adult","name":"Adult","isChild":false,"hasPin":pin}])
}

fn child_network_menu(app: &Entry, f: &mut Fixture, pin: bool, unknown: bool) -> Value {
    let mut child = viewer();
    if unknown { child.as_object_mut().unwrap().remove("profileIsChild"); }
    else { child["profileIsChild"] = true.into(); }
    f.replace(child);
    away(f,false);
    app.approve_destination();
    app.change_account();
    f.tasks.drain();
    let get = f.operation("profiles").0;
    f.reply(get,json!({"ok":network_household(pin)}));
    last_panel(app)
}

#[test]
fn no_network_provider_after_regular_add_for_child_or_unknown_viewer() {
    for unknown in [false,true] {
        let (_disk, mut f, app) = saved(true);
        let menu = child_network_menu(&app,&mut f,false,unknown);
        let lines = rows(&menu["lines"]);
        assert!(!lines.iter().any(|r| r["under"]=="Adult"));
        let add = lines.iter().rposition(|r| r["label"]=="Add an account").unwrap();
        app.ui.choose(app.ui.current_panel(),add);
        f.tasks.drain();
        f.operation("needsSetup");
        let invites = f.operation("invites").0;
        f.operation("pair");
        f.reply(invites,json!({"ok":false}));
        assert!(f.io.take().is_none() && !app.network_scope());
        app.state.borrow_mut().providers = vec![json!({"name":"stale"})];
        send(&app,"password","");
        assert!(app.state.borrow().front["kind"]=="type" && !app.network_scope());
    }
}

#[test]
fn adult_network_pin_belongs_to_one_household_and_one_visit() {
    for case in ["cancel","changed","wrong","sleep","no longer adult","accepted","back"] {
        let (_disk, mut f, app) = saved(true);
        let menu = child_network_menu(&app,&mut f,true,false);
        let choice = rows(&menu["lines"]).iter().rposition(|r| r["under"]=="Adult").unwrap();
        app.ui.choose(app.ui.current_panel(),choice);
        assert!(app.state.borrow().front["kind"]=="pin");
        if case=="changed" {
            let mut other = viewer();
            other["profileId"]="another".into();
            f.replace(other);
        }
        send(&app,if case=="cancel" {"pinBack"} else {"pin"},"1234");
        f.tasks.drain();
        if matches!(case,"cancel"|"changed") {
            assert!(app.state.borrow().network_permit.is_none());
            while let Some((_,w))=f.io.take() {
                if let Work::Silo{command,..}=w { assert!(command["op"]!="verifyPin" && command["op"]!="networkLogin"); }
            }
            continue;
        }
        let (verify,command)=f.operation("verifyPin");
        assert!(command["id"]=="adult");
        if case=="sleep" { app.visibility(false,30,false); }
        if case=="wrong" {
            f.reply(verify,json!({"error":{"status":403}}));
            assert!(app.state.borrow().front["kind"]=="pin" && !app.network_scope());
            continue;
        }
        f.reply(verify,json!({"ok":"verified"}));
        if case=="sleep" { assert!(f.io.take().is_none() && !app.network_scope()); continue; }
        let get=f.operation("profiles").0;
        let mut people=network_household(true);
        if case=="no longer adult" { people[1]["isChild"]=true.into(); }
        f.reply(get,json!({"ok":people}));
        if case=="no longer adult" { assert!(app.state.borrow().network_permit.is_none()); continue; }
        assert!(app.network_scope(),"{case}");
        f.operation("needsSetup");
        let invites=f.operation("invites").0;
        f.operation("pair");
        f.reply(invites,json!({"ok":false}));
        let get=f.operation("providers").0;
        f.reply(get,json!({"ok":[{"id":"plugin:5:lan","installation":"5","name":"Example"}]}));
        send(&app,"password","");
        let rev=app.ui.current_panel();
        if case=="back" { app.ui.panel_back(rev); assert!(!app.network_scope()); }
        app.ui.choose(rev,1);
        app.ui.choose(rev,1);
        f.tasks.drain();
        if case=="accepted" { f.operation("networkLogin"); }
        assert!(f.io.take().is_none());
    }
}

#[cfg(feature = "player")]
#[test]
fn return_policy_owns_first_presented_page() {
    use profile::Launch::*;
    for (policy, elapsed, due) in [
        (Automatic, 43_200_001, false), (EveryTime, 1, true),
        (AfterHour, 3_599_999, false), (AfterHour, 3_600_000, true),
        (AfterTwelveHours, 43_199_999, false), (AfterTwelveHours, 43_200_000, true),
    ] {
        let (_disk, mut f, app) = saved(false);
        f.saved.edit(|_, store| policy.write(store));
        app.visibility(true, 1, true);
        app.visibility(false, 1000, false);
        app.visibility(true, 1000 + elapsed, true);
        f.tasks.drain();
        let mut messages = vec![];
        while let Some(effect) = app.ui.take() {
            if let Effect::Page(kind, id, data) = effect {
                messages.push(crate::view::Message::read(&kind, id, &data.to_string()).unwrap());
            }
        }
        crate::inside::opening::check_return(messages, due);
    }
}

#[cfg(feature = "player")]
#[test]
fn retained_menu_return_requires_a_viewer_decision() {
    for (player, policy, due) in [
        (false, profile::Launch::EveryTime, true), (false, profile::Launch::Automatic, false),
        (true, profile::Launch::EveryTime, true), (true, profile::Launch::Automatic, false),
    ] {
        let (_disk, mut f, app) = saved(false);
        f.saved.edit(|_, store| policy.write(store));
        app.visibility(true, 1, true);
        app.visibility(false, 1000, false);
        crate::inside::opening::check_menu_return(due, player, |action| {
            assert_eq!(action.name, "profileVisibility");
            assert_eq!(action.args[0], true);
            assert!(app.action(&action.name, &action.args));
            f.tasks.drain();
            if due && action.args[1] == true {
                let load = f.operation("profiles").0;
                f.reply(load, json!({"ok":[]}));
                assert_eq!(app.state.borrow().front["kind"], "profiles");
            }
            let mut messages = vec![];
            while let Some(effect) = app.ui.take() {
                if let Effect::Page(kind, id, data) = effect {
                    messages.push(crate::view::Message::read(&kind, id, &data.to_string()).unwrap());
                }
            }
            messages
        });
    }
}
