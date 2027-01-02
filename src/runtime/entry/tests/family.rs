use super::*;

fn make(kind: &str,pin: bool) -> (Disk,Fixture,Entry) {
    let (disk, f, app)=saved(pin);
    let mut v=viewer();
    if kind=="child" { v["profileIsChild"]=true.into(); }
    if kind=="unknown" || kind=="first" { v.as_object_mut().unwrap().remove("profileIsChild"); }
    if kind=="first" {
        for k in ["profileId","profileToken"] { v.as_object_mut().unwrap().remove(k); }
    }
    f.replace(v);
    if kind=="adult" || kind=="first" { child::release_child(&mut f.saved.store.borrow_mut()).unwrap(); }
    (disk,f,app)
}

#[test]
fn household_navigation_and_chooser_matrix() {
    for kind in ["child","unknown","adult","first"] { for pin in [false,true] {
        let (_d,mut f,app)=make(kind,pin);
        let restricted = matches!(kind,"child"|"unknown");
        assert_eq!(app.family_limited(),restricted && !pin,"{kind} {pin}");
        chooser(&app,&mut f,true);
        let page=app.state.borrow().front.clone();
        for action in ["changeAccount","signOut","manageProfiles","addProfile"] {
            assert_eq!(rows(&page["actions"]).iter().any(|a| a[1]==action), !restricted || pin,"{kind} {pin} {action}");
        }
        if restricted && !pin {
            let previous=app.step();
            for action in ["changeAccount","whichAccount","changeServer","signOut","leaveAccount","manageProfiles","addProfile"] {
                app.action(action,&[]);
                send(&app,"act",action);
                assert!(previous==app.step() && app.ui.current_panel()==0);
            }
            f.tasks.drain();
            assert!(f.io.take().is_none());
            send(&app,"profile","primary");
            assert!(app.state.borrow().front["kind"]=="pin");
            send(&app,"pinBack","");
            f.tasks.drain();
            let read=f.operation("profiles").0;
            f.reply(read,json!({"ok":[{"id":"adult","isChild":false,"hasPin":false,"name":"Adult"}]}));
            assert!(app.family_limited());
            send(&app,"profile","adult");
            assert!(!app.family_limited());
        } else {
            app.action("changeAccount",&[]);
            if pin && restricted { assert!(app.state.borrow().pad.active()); }
            else { assert!(app.ui.panel_is("Change account")); }
        }
    }}
}

#[test]
fn offline_child_retries_or_reauthenticates_only_the_same_account() {
    for kind in ["child","unknown"] {
        let (_d,mut f,app)=make(kind,false);
        app.action("switchProfile",&[]);
        f.tasks.drain();
        let id=f.operation("profiles").0;
        f.reply(id,json!({"error":{"network":true}}));
        let page=app.state.borrow().front.clone();
        assert_eq!(page["actions"][0][1],"profiles");
        assert_eq!(page["actions"][1][1],"sameAccount");
        assert_eq!(rows(&page["actions"]).len(),2);
        send(&app,"act","sameAccount");
        f.tasks.drain();
        f.operation("pair");
        assert!(f.io.take().is_none());
        assert_eq!(app.state.borrow().front["same_account"],true);
        let step=app.step();
        send(&app,"changeServer","");
        assert!(step==app.step());
        let login=signin::Login::capture(&app).unwrap();
        assert!(app.signed_in(&login,&grant(HOME,"other")).is_err());
        assert!(f.saved.saved(HOME,"other").is_none());
        assert!(app.signed_in(&login,&grant(HOME,"reader")).is_ok());
        assert!(app.family_limited());
        let restarted=Entry::new(Ui::fixture(&f));
        assert!(restarted.family_limited());
        restarted.begin("");
        f.tasks.drain();
        assert!(restarted.ui.current_panel()==0);
    }
}

#[test]
fn only_confirmed_all_child_household_or_expiry_offers_escape() {
    for expired in [false,true] {
        let (_d,mut f,app)=make("child",false);
        if expired {
            let session=f.saved.active().unwrap();
            let _ = f.saved.edit(|r,s| r.expire_session(s,&session)).unwrap();
            app.begin("");
        } else {
            app.choose(""); f.tasks.drain();
            let get=f.operation("profiles").0;
            f.reply(get,json!({"ok":[{"id":"one","name":"Junior","isChild":true,"hasPin":false}]}));
        }
        send(&app,"act","escapeAccount");
        assert!(app.ui.current_panel()!=0);
        app.ui.choose(app.ui.current_panel(),0);
        assert!(app.ui.current_panel()==0);
        send(&app,"act","escapeOut");
        let question=app.ui.current_panel();
        assert!(question!=0);
        app.visibility(false,30,false);
        app.ui.choose(question,1);
        assert!(f.saved.selected().unwrap().unwrap()["activeAccountId"]=="a");
    }
}

#[test]
fn empty_household_allows_confirmed_exit_but_stale_escape_expires() {
    let (_d,mut f,app)=make("child",false);
    app.choose("");
    f.tasks.drain();
    let get=f.operation("profiles").0;
    f.reply(get,json!({"ok":[]}));
    send(&app,"act","escapeAccount");
    app.ui.choose(app.ui.current_panel(),1);
    assert!(app.ui.panel_is("Change account"));
    app.ui.panel_back(app.ui.current_panel());
    send(&app,"act","escapeOut");
    let stale=app.ui.current_panel();
    assert_ne!(stale,0);
    app.visibility(false,30,false);
    app.visibility(true,31,false);
    app.ui.choose(stale,1);
    f.tasks.drain();
    let get=f.operation("profiles").0;
    f.reply(get,json!({"ok":[{"id":"adult","isChild":false,"hasPin":true}]}));
    send(&app,"act","escapeOut");
    assert_eq!(app.ui.current_panel(),0);
    assert!(app.family_limited());
}

#[test]
fn back_and_restart_with_another_saved_server_keep_the_child_in_the_chooser() {
    for kind in ["child","unknown"] {
        let (_d,mut f,app)=make(kind,false);
        away(&f,true);
        f.saved.edit(|_,s|profile::Launch::EveryTime.write(s));
        app.begin("");
        f.tasks.drain();
        let id=f.operation("profiles").0;
        f.reply(id,json!({"ok":[{"id":"adult","isChild":false,"hasPin":true}]}));
        send(&app,"startBack","");
        assert!(app.family_limited() && app.ui.current_panel()==0);
        assert!(f.saved.active().unwrap()["userId"]=="reader");
    }
}

#[test]
fn account_server_and_household_routes_check_the_current_viewer() {
    for kind in ["child","unknown","adult","first"] { for pin in [false,true] {
        for route in ["whichAccount","changeAccount","changeServer","signOut","manageProfiles","addProfile","switchProfile","openSettings"] {
            let (_d,mut f,app)=make(kind,pin);
            chooser(&app,&mut f,true);
            while app.ui.take().is_some() {}
            let step=app.step();
            let restricted=matches!(kind,"child"|"unknown");
            app.action(route,&[]);
            if pin && restricted {
                assert!(app.state.borrow().pad.active(),"{kind} {route}");
                send(&app,"padForgot","");
                assert!(app.family_limited()==false);
                continue;
            }
            if route=="switchProfile" {
                assert!(app.step()!=step);
            } else if route=="openSettings" {
                assert!(app.ui.take().is_some());
            } else if restricted {
                assert!(app.step()==step && app.ui.current_panel()==0 && app.ui.take().is_none());
                f.tasks.drain();
                assert!(f.io.take().is_none());
            } else if matches!(route,"manageProfiles"|"addProfile") {
                assert_eq!(app.state.borrow().front["kind"],"pin");
            } else if route=="signOut" {
                assert!(app.ui.current_panel()!=0);
            } else {
                assert!(app.ui.panel_is("Change account"));
                let mut menu=Value::Null;
                while let Some(effect)=app.ui.take() {
                    if let Effect::Page(kind,_,doc)=effect {
                        if kind=="panel" && doc.is_object() { menu=doc; }
                    }
                }
                for label in ["Add an account","Add server","Remove a server"] {
                    assert!(rows(&menu["lines"]).iter().any(|r| r["label"]==label));
                }
            }
        }
    }}
}

const NEW: &str = "https://new.test";

fn failed(f: &mut Fixture, app: &Entry) {
    f.tasks.drain();
    let get=f.operation("profiles").0;
    f.reply(get,json!({"error":{"network":true}}));
    assert_eq!(app.state.borrow().front["kind"],"profiles");
}

fn offer_move(f: &mut Fixture, app: &Entry) {
    app.choose("");
    failed(f,app);
    let offered=|| rows(&app.state.borrow().front["actions"]).iter().any(|a| a[1]=="newAddress");
    assert!(!offered());
    send(app,"act","profiles");
    failed(f,app);
    assert!(offered());
    send(app,"act","newAddress");
    if app.state.borrow().pad.active() { approve(f,app); }
    assert!(app.ui.current_panel()!=0);
}

fn begin_move(f: &mut Fixture, app: &Entry, url: &str) -> u64 {
    offer_move(f,app);
    app.ui.choose(app.ui.current_panel(),1);
    assert_eq!(app.state.borrow().front["kind"],"server");
    send(app,"server",url);
    assert_eq!(app.state.borrow().front["kind"],"code");
    f.tasks.drain();
    let Some((id,Work::Silo{server,command,..}))=f.io.take() else { panic!("expected pair") };
    assert!(server==url && command["op"]=="pair" && command["saved"].is_null());
    assert!(f.io.take().is_none());
    id
}

fn new_poll(f: &mut Fixture, pair: u64) -> u64 {
    f.reply(pair,json!({"ok":{"code":"example","url":"https://pair.test","qr":"example","saved":"fresh","wait":1}}));
    let Some((id,Work::Timer(_))) = f.io.take() else { panic!("poll timer missing") };
    f.io.deliver(id,Reply::Elapsed);
    f.tasks.drain();
    let (poll,args)=f.operation("poll");
    assert!(args["saved"]=="fresh");
    poll
}

#[test]
fn replacing_a_household_is_atomic_and_uses_only_new_credentials() {
    for (kind,pin,url,code) in [("child",false,NEW,false),("unknown",false,AWAY,true),("child",true,NEW,true)] {
        let (disk,mut f,app)=make(kind,pin);
        away(&f,true);
        let key=format!("silo-webos-pairing-v1:{url}");
        {
            let mut store=f.saved.store.borrow_mut();
            store.set(key.clone(),"previous".into());
            store.set(crate::phones::KEY.into(),"approved".into());
            store.set(crate::phones::SECRET.into(),"old".into());
            store.set("luge-accent-v1".into(),"blue".into());
            store.save();
        }
        let old=f.saved.active().unwrap();
        let marker=app.account_lifetime().unwrap();
        let prior=f.saved.store.borrow().get(SERVERS);
        let pair=begin_move(&mut f,&app,url);
        assert!(f.saved.store.borrow().get(SERVERS)==prior);
        assert!(!app.network_scope());
        let viewer = app.ui.viewer();
        let next=grant(url,"reader");
        if code {
            let poll=new_poll(&mut f,pair);
            f.reply(poll,json!({"ok":{"status":"approved","session":next}}));
        } else {
            send(&app,"password","");
            send(&app,"typed","reader");
            send(&app,"typed","synthetic");
            f.tasks.drain();
            let Some((id,Work::Silo{server,command,..}))=f.io.take() else { panic!("expected password") };
            assert!(server==url && command["op"]=="password");
            f.reply(id,json!({"ok":next}));
            f.reply(pair,json!({"error":{"network":true}}));
        }
        assert_ne!(app.ui.viewer(), viewer);
        assert!(marker.upgrade().is_none());
        assert!(f.saved.renew(&old,&json!({"accessToken":"late","refreshToken":"late"})).is_err());
        assert!(f.saved.saved(HOME,"reader").is_none() && f.saved.saved(AWAY,"other").is_none());
        assert!(f.saved.active().unwrap()["serverUrl"]==url);
        assert!(f.io.take().is_some() && f.io.take().is_none());
        // Another viewer reset before the driver drains must keep the phone retirement.
        app.ui.forget();
        let mut retired = 0;
        while let Some(effect) = app.ui.take() {
            if matches!(effect, Effect::RetireHouseholds) { retired += 1; }
        }
        assert_eq!(retired, 1);
        let mut disk=Store::open(vec![disk.0.join("prefs")]);
        assert!(child::held_by(&disk).is_none() && child::pin_set(&disk)==pin);
        assert!(disk.get(&key).is_none() && disk.get(crate::phones::KEY).is_none());
        assert!(disk.get(crate::phones::SECRET).is_some_and(|s| s!="old"));
        assert_eq!(disk.get("luge-accent-v1").as_deref(),Some("blue"));
        let mut registry=account::Registry::default();
        assert_eq!(registry.saved_accounts(&disk).unwrap(),3);
        assert!(registry.session_for(&disk,HOME,"reader").unwrap().is_none());
        assert!(registry.session_for(&disk,AWAY,"other").unwrap().is_none());
        assert!(account::network_disabled(&disk));
        let old_id=registry.all(&disk).unwrap().into_iter().find(|r| r["url"]==HOME).unwrap()["id"].clone();
        registry.remove(&mut disk,old_id.as_str().unwrap()).unwrap();
        registry.upsert(&mut disk,HOME,None,91).unwrap();
        assert!(account::network_disabled(&disk));
        for (root,user,blocked) in [(NEW,"reader",true),(HOME,"other",true),(HOME,"reader",false)] {
            let v=grant(root,user);
            registry.with_credentials(&v,|r| child::install_login(r,&mut disk,&v,None,92)).unwrap();
            assert_eq!(account::network_disabled(&disk),blocked);
        }
    }
}

#[test]
fn replacement_is_bound_to_the_failed_viewer_and_cancels_on_back_or_sleep() {
    for case in ["cancel","back","sleep","late","changed","failed"] {
        let (disk,mut f,app)=make("unknown",false);
        away(&f,true);
        let prior=f.saved.store.borrow().get(SERVERS);
        if case=="cancel" {
            offer_move(&mut f,&app);
            app.ui.choose(app.ui.current_panel(),0);
            assert!(!app.moving());
        } else {
            let pair=begin_move(&mut f,&app,NEW);
            let poll=new_poll(&mut f,pair);
            match case {
                "back" => {
                    send(&app,"startBack","");
                    assert_eq!(app.state.borrow().front["kind"],"server");
                    send(&app,"startBack","");
                }
                "sleep" => app.visibility(false,30,false),
                "late" => { send(&app,"password",""); }
                "changed" => f.replace(viewer()),
                "failed" => { fs::create_dir(disk.0.join("prefs.new")).unwrap(); }
                _ => unreachable!(),
            }
            f.reply(poll,json!({"ok":{"status":"approved","session":grant(NEW,"reader")}}));
            assert_eq!(f.saved.store.borrow().fenced(),case=="failed");
        }
        assert!(f.saved.saved(NEW,"reader").is_none());
        assert!(Store::open(vec![disk.0.join("prefs")]).get(SERVERS)==prior);
    }
}

#[test]
fn repeating_recovery_does_not_promote_a_replacement_to_a_trusted_household() {
    let (_disk,f,app)=make("child",false);
    f.saved.edit(|r,s| {
        let first = grant(NEW,"reader");
        let second = grant("https://second.test","reader");
        r.relocate(s,&first,1).unwrap();
        r.relocate(s,&second,2).unwrap();
        r.with_credentials(&first,|r| child::install_login(r,s,&first,None,3)).unwrap();
        assert!(account::network_disabled(s));
        let original = grant(HOME,"reader");
        child::install_login(r,s,&original,None,4).unwrap();
        assert!(account::network_disabled(s));
        r.with_credentials(&original,|r| child::install_login(r,s,&original,None,5)).unwrap();
        assert!(!account::network_disabled(s));
    });
    assert!(app.ui.current_panel()==0);
}

#[test]
fn moving_requires_a_failed_retry_and_current_pin_before_confirmation() {
    for case in ["child","unknown","adult","first"] {
        let (_disk,mut f,app)=make(case,true);
        app.choose("");
        failed(&mut f,&app);
        let old=app.state.borrow().revision;
        send(&app,"act","profiles");
        failed(&mut f,&app);
        app.action("startAction",&[old.into(),json!("act"),json!("newAddress")]);
        assert!(app.ui.current_panel()==0 && !app.state.borrow().pad.active());
        send(&app,"act","newAddress");
        assert_eq!(app.state.borrow().pad.active(),matches!(case,"child"|"unknown"));
        assert_eq!(app.ui.current_panel(),0);
    }
}

#[test]
fn pin_refreshes_an_expired_login_once_and_only_opens_on_success() {
    for accepted in [false, true] {
        let (_disk, mut f, app) = make("child", false);
        chooser(&app, &mut f, true);
        send(&app, "profile", "primary");
        send(&app, "pin", "1234");
        f.tasks.drain();
        let first = f.operation("verifyPin").0;
        f.reply(first, json!({"error":{"status":401}}));
        let renew = f.operation("renew").0;
        assert!(f.io.take().is_none());
        f.reply(renew, json!({"ok":{"accessToken":"new","refreshToken":"next"}}));
        let (second, args) = f.operation("verifyPin");
        assert!(args["access"] == "new" && args["id"] == "primary" && args["pin"] == "1234");
        if accepted {
            f.reply(second, json!({"ok":"verified"}));
            let active = f.saved.active().unwrap();
            assert!(active["profileId"] == "primary" && active["profileToken"] == "verified");
        } else {
            f.reply(second, json!({"error":{"status":401}}));
            assert!(app.state.borrow().front["kind"] == "pin");
            assert!(f.saved.active().unwrap()["profileId"] == "one");
        }
        while let Some((_, work)) = f.io.take() {
            if let Work::Silo { command, .. } = work {
                assert!(command["op"] != "verifyPin" && command["op"] != "renew");
            }
        }
    }
}

#[test]
fn trust_followup_pin_failure_never_dispatches_a_second_attempt() {
    for reply in [
        json!({"error":{"network":true}}),
        json!({"error":{"message":"The PIN was not accepted."}}),
        json!({"error":{"status":429}}),
    ] {
        let (_d,mut f,app)=make("child",false);
        chooser(&app,&mut f,true);
        send(&app,"profile","primary");
        send(&app,"pin","1234");
        f.tasks.drain();
        let id=f.operation("verifyPin").0;
        f.reply(id,reply);
        assert!(f.io.take().is_none());
        let s=app.state.borrow();
        assert!(s.front["kind"]=="pin" && !text(&s.front,"error").is_empty());
    }
}

#[test]
fn trust_followup_expired_household_cannot_use_network_after_tv_pin() {
    for kind in ["child","unknown"] {
        let (_disk,mut f,app)=make(kind,true);
        let old=f.saved.active().unwrap();
        let _=f.saved.edit(|r,s|r.expire_session(s,&old)).unwrap();
        app.sign_in(HOME,true,"");
        app.action("changeServer",&[]);
        f.tasks.drain();
        for name in ["needsSetup","invites","pair"] { f.operation(name); }
        approve(&mut f,&app);
        assert!(app.approved() && !app.network_scope());
        app.ui.panel_back(app.ui.current_panel());
        assert_eq!(app.state.borrow().front["kind"],"code");
        assert!(!app.network_scope());
        send(&app,"password","");
        assert_eq!(app.state.borrow().front["kind"],"type");
    }
}

#[test]
fn trust_followup_child_sign_out_requires_credentials_across_restart() {
    for kind in ["adult","child","unknown","expired"] {
        let (disk,mut f,app)=make(if kind=="expired" { "child" } else { kind },false);
        if kind=="expired" {
            let old=f.saved.active().unwrap();
            let _=f.saved.edit(|r,s| r.expire_session(s,&old)).unwrap();
            app.begin("");
            send(&app,"act","escapeOut");
        } else if kind=="adult" {
            app.sign_out();
        } else {
            app.choose("");
            f.tasks.drain();
            let get=f.operation("profiles").0;
            f.reply(get,json!({"ok":[{"id":"one","isChild":true,"hasPin":false}]}));
            send(&app,"act","escapeOut");
        }
        let question=app.ui.current_panel();
        assert_ne!(question,0);
        let viewer = app.ui.viewer();
        app.ui.choose(question,1);
        assert_ne!(app.ui.viewer(), viewer);
        assert!(f.saved.active().is_none());
        assert_eq!(app.network_scope(),kind=="adult","{kind}");
        let mut store=Store::open(vec![disk.0.join("prefs")]);
        assert_eq!(account::network_disabled(&store),kind!="adult");
        if kind=="adult" { continue; }
        let mut r=account::Registry::default();
        for (root,user,blocked) in [(AWAY,"reader",true),(HOME,"reader",false)] {
            let data=grant(root,user);
            r.with_credentials(&data,|r| child::install_login(r,&mut store,&data,None,73)).unwrap();
            assert_eq!(account::network_disabled(&store),blocked);
        }
    }
}

fn move_page(f: &mut Fixture, app: &Entry) {
    away(f,true);
    offer_move(f,app);
    app.ui.choose(app.ui.current_panel(),1);
    assert_eq!(app.state.borrow().front["kind"],"server");
}

fn last_panel(app: &Entry) -> Value {
    let mut panel = Value::Null;
    while let Some(effect) = app.ui.take() {
        if let Effect::Page(kind,_,doc) = effect {
            if kind == "panel" { panel = doc; }
        }
    }
    panel
}

#[test]
fn moving_to_http_needs_confirmation_and_keeps_saved_rows_until_then() {
    let url = "http://new.test";
    for answer in [Some(0),None,Some(1)] {
        let (_disk,mut f,app) = make("child",false);
        move_page(&mut f,&app);
        let prior = f.saved.store.borrow().get(SERVERS);
        last_panel(&app);
        send(&app,"server",url);
        assert_ne!(app.ui.current_panel(),0,"no cleartext warning");
        assert!(last_panel(&app)["text"].as_str().unwrap().contains(url));
        f.tasks.drain();
        assert!(f.io.take().is_none());
        match answer {
            Some(n) => { app.ui.choose(app.ui.current_panel(),n); }
            None => { app.ui.panel_back(app.ui.current_panel()); }
        }
        f.tasks.drain();
        assert!(f.saved.store.borrow().get(SERVERS)==prior);
        if answer == Some(1) {
            assert_eq!(app.state.borrow().front["kind"],"code");
            let Some((_,Work::Silo{server,command,..}))=f.io.take() else { panic!("expected pair") };
            assert!(server==url && command["op"]=="pair" && command["saved"].is_null());
        } else {
            assert_eq!(app.state.borrow().front["kind"],"server");
            assert_eq!(app.state.borrow().front["value"],url);
            assert!(f.io.take().is_none());
        }
    }
}

#[test]
fn a_cleartext_move_answer_cannot_outlive_its_visit() {
    let (_disk,mut f,app) = make("child",false);
    move_page(&mut f,&app);
    send(&app,"server","http://new.test");
    let panel = app.ui.current_panel();
    assert_ne!(panel,0,"no cleartext warning");
    let prior = f.saved.store.borrow().get(SERVERS);
    app.begin("");
    f.tasks.drain();
    while f.io.take().is_some() {}
    app.ui.choose(panel,1);
    f.tasks.drain();
    assert!(app.replacement().is_none());
    assert!(f.saved.store.borrow().get(SERVERS)==prior);
    assert!(f.io.take().is_none());
}

#[test]
fn advanced_options_open_while_moving_a_server() {
    let (_disk,mut f,app) = make("child",false);
    move_page(&mut f,&app);
    last_panel(&app);
    send(&app,"serverOptions","https://new.test:8443");
    assert_ne!(app.ui.current_panel(),0,"Advanced Options did nothing");
    assert_eq!(last_panel(&app)["lines"][1]["value"],"8443");
    app.ui.choose(app.ui.current_panel(),2);
    assert_eq!(app.state.borrow().front["value"],"https://new.test:8443");
    f.tasks.drain();
    assert!(f.io.take().is_none());
}

#[test]
fn port_zero_is_refused_before_any_work() {
    for moving in [false,true] {
        let (_disk,mut f,app) = make(if moving {"child"} else {"adult"},false);
        if moving { move_page(&mut f,&app); } else { app.ask_server("","",None); }
        send(&app,"server","https://new.test:0");
        assert_eq!(app.state.borrow().front["kind"],"server","moving {moving}");
        assert_eq!(app.state.borrow().front["error"],
            crate::localize::device().word(crate::localize::Key::LugeSetupInvalidPort));
        f.tasks.drain();
        assert!(f.io.take().is_none());
    }
}

const OFFER: &str = "Open Manager automatically?";

#[test]
fn backing_out_of_the_launch_offer_keeps_asking_and_an_abandoned_offer_does_nothing() {
    for abandoned in [false,true] {
        let (_disk,mut f,app) = saved(false);
        profile::arm_launch_offer(&mut f.saved.store.borrow_mut());
        chooser(&app,&mut f,false);
        let unanswered = profile::Launch::read(&f.saved.store.borrow());
        send(&app,"profile","primary");
        assert!(app.ui.panel_is(OFFER));
        let panel = app.ui.current_panel();
        if abandoned {
            app.begin("");
            app.ui.choose(panel,1);
        } else { app.ui.panel_back(panel); }
        let store = f.saved.store.borrow();
        assert_eq!(profile::launch_offer_pending(&store),abandoned);
        assert_eq!(profile::Launch::read(&store),if abandoned { unanswered } else { profile::Launch::EveryTime });
    }
}

#[test]
fn child_and_pin_profiles_never_get_the_launch_offer() {
    for (child_profile,pin) in [(true,false),(false,true)] {
        let (_disk,mut f,app) = saved(false);
        profile::arm_launch_offer(&mut f.saved.store.borrow_mut());
        app.choose("");
        f.tasks.drain();
        let get = f.operation("profiles").0;
        f.reply(get,json!({"ok":[{"id":"primary","name":"Manager","isChild":child_profile,"hasPin":pin}]}));
        let unanswered = profile::Launch::read(&f.saved.store.borrow());
        send(&app,"profile","primary");
        if pin {
            send(&app,"pin","1234");
            f.tasks.drain();
            let verify = f.operation("verifyPin").0;
            f.reply(verify,json!({"ok":"verified"}));
        }
        assert!(f.saved.active().unwrap()["profileId"] == "primary");
        assert!(!app.ui.panel_is(OFFER),"child {child_profile}, PIN {pin}");
        assert_eq!(profile::Launch::read(&f.saved.store.borrow()),unanswered);
    }
}

#[test]
fn a_tv_that_locks_during_a_server_rename_keeps_the_old_name() {
    let (_disk,mut f,app) = saved(false);
    away(&f,false);
    app.accounts(false);
    let panel = last_panel(&app);
    let lines = rows(&panel["lines"]);
    let rename = lines.iter().position(|line| line["label"] == "Rename Server").unwrap();
    app.ui.choose(app.ui.current_panel(),rename);
    let panel = last_panel(&app);
    let lines = rows(&panel["lines"]);
    let at = lines.iter().position(|line| line["value"] == AWAY).unwrap();
    app.ui.choose(app.ui.current_panel(),at);
    assert_eq!(app.state.borrow().front["kind"],"type");
    let (_other,locked,_) = saved(true);
    {
        let from = locked.saved.store.borrow();
        let mut store = f.saved.store.borrow_mut();
        for key in [PIN,HELD] { store.set(key.into(),from.get(key).unwrap()); }
        store.save();
    }
    let mut child_viewer = viewer();
    child_viewer["profileIsChild"] = true.into();
    f.replace(child_viewer);
    assert!(app.locked());
    let prior = f.saved.store.borrow().get(SERVERS);
    send(&app,"typed","Film room");
    assert!(f.saved.store.borrow().get(SERVERS)==prior);
}
