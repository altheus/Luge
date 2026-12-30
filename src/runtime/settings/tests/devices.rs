use super::*;

const SETTINGS: &str = "settings-devices";
const SIGNED: &str = "signed-in-devices";

fn registry() -> Value {
    json!({"items":[
        {"profile_id":"one","device_id":"test-tv","device_name":"Local","is_current_device":false},
        {"profile_id":"two","device_id":"foreign","device_name":"Foreign","is_current_device":false},
        {"profile_id":"one","device_id":"remote:tv","device_name":"Screen","custom_name":"Den","is_current_device":false,"changed_count":4}
    ]})
}

fn sessions() -> Value {
    json!({"current_session":{"id":"local-login","current":true},"items":[
        {"id":"local-login","current":true,"device_name":"Current"},
        {"id":"same-box","current":false,"device_id":"test-tv","device_name":"Old TV"},
        {"id":"other-login","current":false,"device_name":"Tablet","ip_address":"192.0.2.1","device_key_id":"private-key"}
    ]})
}

fn answer_list(f: &mut Fixture, key: &str, body: Value, allowed: bool) {
    let (cap, path) = if key == SETTINGS {
        ("/settings/contract/capabilities", "/devices?scope=profile&limit=30")
    } else { ("/auth/sessions/capabilities", "/auth/sessions?limit=30") };
    let id = fetch(f,"GET",cap).0;
    f.answer(id,200,json!({"state":"available","available":true,"supports_device_rename":allowed,
        "revoke_other_sessions":allowed}));
    let (id,Work::Fetch {method,url,heads,..}) = f.fetch() else { unreachable!() };
    assert_eq!(method,"GET");
    assert!(url.ends_with(path) && heads.contains("x-profile-id: one") && heads.contains("x-silo-device-id: test-tv"));
    f.answer(id,200,body);
}

fn verify(f: &mut Fixture, child: bool) {
    f.tasks.drain();
    let id = f.operation("profiles").0;
    f.reply(id,json!({"ok":[{"id":"one","isChild":child}]}));
}

#[test]
fn registry_changes_are_confirmed_profile_only_and_never_end_the_login() {
    for (label,method,path) in [
        ("Rename","PATCH","/devices/remote%3Atv"),
        ("Remove custom name","PATCH","/devices/remote%3Atv"),
        ("Clear settings","DELETE","/devices/remote%3Atv/settings"),
        ("Forget device","DELETE","/devices/remote%3Atv"),
    ] {
        let (mut f,app,_) = ready();
        ok(&app,SETTINGS);
        answer_list(&mut f,SETTINGS,registry(),true);
        let doc = page(&app);
        let over = doc["over"].to_string();
        for hidden in ["test-tv","remote:tv","Foreign","one","profile-one"] { assert!(!over.contains(hidden)); }
        assert_eq!(list(&doc["over"]["lines"]).len(),2);
        pick(&app,1);
        choose(&app,label);
        if label == "Rename" { choose(&app,"Office"); }
        let prompt = page(&app);
        assert_eq!(prompt["over"]["kind"],"ask");
        let warning = prompt["over"].to_string();
        assert_eq!(warning.contains("direct access"), label == "Forget device");
        if method == "DELETE" {
            assert!(warning.contains("signed in"));
            assert_eq!(warning.contains("stays listed"), label == "Clear settings");
        }
        assert!(f.io.take().is_none());
        pick(&app,1);
        verify(&mut f,false);
        answer_list(&mut f,SETTINGS,registry(),true);
        let (id,body) = fetch(&mut f,method,path);
        if method == "PATCH" {
            let name = if label=="Rename" { json!("Office") } else { Value::Null };
            assert_eq!(body,json!({"custom_name":name}));
            f.answer(id,200,json!({"device_id":"remote:tv","profile_id":"one","custom_name":name}));
        } else {
            assert!(body.is_null());
            f.answer(id,204,Value::Null);
        }
        let mut after = registry();
        if label == "Forget device" { after["items"].as_array_mut().unwrap().pop(); }
        if label == "Rename" { after["items"][2]["custom_name"]="Office".into(); }
        answer_list(&mut f,SETTINGS,after,true);
        let refreshed = page(&app)["over"].to_string();
        if label == "Forget device" { assert!(!refreshed.contains("Den")); }
        if label == "Rename" { assert!(refreshed.contains("Office")); }
        assert!(app.ui.session().is_ok() && f.io.take().is_none());
    }
}

#[test]
fn session_capability_is_rechecked_and_current_tv_uses_existing_sign_out() {
    for scenario in ["limited","cancel","lost","forbidden","success","current"] {
        let (mut f,app,_) = ready();
        ok(&app,SIGNED);
        answer_list(&mut f,SIGNED,sessions(),scenario!="limited");
        let doc = page(&app);
        let visible = doc["over"].to_string();
        for hidden in ["other-login","local-login","private-key","192.0.2.1","Old TV"] {
            assert!(!visible.contains(hidden));
        }
        if scenario=="limited" || scenario=="current" {
            if scenario=="limited" { assert!(!visible.contains("Tablet")); }
            pick(&app,0);
            assert!(page(&app)["over"]["text"].as_str().unwrap().contains("This TV will forget"));
            pick(&app,0);
            assert!(f.io.take().is_none());
            continue
        }
        pick(&app,1);
        assert!(page(&app)["over"]["text"].as_str().unwrap().contains("app key"));
        if scenario=="cancel" { pick(&app,0); f.tasks.drain(); assert!(f.io.take().is_none()); continue }
        pick(&app,1);
        verify(&mut f,false);
        answer_list(&mut f,SIGNED,sessions(),scenario!="lost");
        if scenario!="lost" {
            let (id,_) = fetch(&mut f,"DELETE","/auth/sessions/other-login");
            if scenario=="success" {
                f.answer(id,204,Value::Null);
                answer_list(&mut f,SIGNED,sessions(),false);
                assert!(!page(&app)["over"].to_string().contains("Tablet"));
            } else { f.answer(id,403,json!({"message":"private-key"})); }
        }
        if scenario!="success" { assert_eq!(page(&app)["over"]["title"],"Change not confirmed"); }
        assert!(f.io.take().is_none() && app.ui.session().is_ok());
    }
}

#[test]
fn device_access_requires_current_adult_and_discards_late_or_retargeted_answers() {
    for scenario in ["child","back","switch","removed","changed","late"] {
        let (mut f,app,_) = ready();
        if scenario=="child" {
            app.state.borrow_mut().adult=false;
            ok(&app,SETTINGS);
            f.tasks.drain();
            assert!(app.state.borrow().over.is_none() && f.io.take().is_none());
            continue
        }
        ok(&app,SETTINGS);
        if matches!(scenario,"back"|"switch") {
            let id = fetch(&mut f,"GET","/settings/contract/capabilities").0;
            if scenario=="back" { app.action("settingsClose",&[]); } else { switch(&f); }
            f.answer(id,200,json!({"state":"available"}));
            assert!(f.io.take().is_none());
            continue
        }
        answer_list(&mut f,SETTINGS,registry(),true);
        choose(&app,"Den");
        choose(&app,"Forget device");
        pick(&app,1);
        verify(&mut f,scenario=="removed");
        if scenario=="removed" {
            assert_eq!(app.ui.session().unwrap().fields()["profileIsChild"], true);
            assert!(!app.state.borrow().adult);
            continue
        }
        let mut fresh = registry();
        if scenario=="changed" { fresh["items"][2]["is_current_device"]=true.into(); }
        answer_list(&mut f,SETTINGS,fresh,true);
        if scenario=="late" {
            let id = fetch(&mut f,"DELETE","/devices/remote%3Atv").0;
            app.action("settingsClose",&[]);
            f.answer(id,204,Value::Null);
            assert!(app.state.borrow().over.is_none());
        }
        assert!(f.io.take().is_none());
    }
}

#[test]
fn expired_device_write_is_not_replayed_after_renewal() {
    let (mut f,app,_) = ready();
    ok(&app,SETTINGS);
    answer_list(&mut f,SETTINGS,registry(),true);
    choose(&app,"Den");
    choose(&app,"Rename");
    choose(&app,"X");
    choose(&app,"Use this name");
    pick(&app,1);
    verify(&mut f,false);
    answer_list(&mut f,SETTINGS,registry(),true);
    let (id,body) = fetch(&mut f,"PATCH","/devices/remote%3Atv");
    assert_eq!(body,json!({"custom_name":"X"}));
    f.answer(id,401,Value::Null);
    let renew = f.operation("renew").0;
    f.reply(renew,json!({"ok":{"accessToken":"renewed","refreshToken":"replacement"}}));
    assert!(f.io.take().is_none());
    assert_eq!(page(&app)["over"]["title"],"Change not confirmed");
}

#[test]
fn borrowed_or_unverified_viewers_cannot_manage_devices_and_cursors_stay_private() {
    use crate::runtime::client::fixture::as_loan;
    let (mut f,app,_) = ready();
    let visitor = Fixture::new(viewer());
    let guest = visitor.client.loan(as_loan(viewer()), Rc::new(|| {})).unwrap();
    assert!(!super::super::devices::allowed(&guest,&app.state.borrow()));
    guest.end_loan();
    ok(&app,SETTINGS);
    let mut list = registry();
    list["page"] = json!({"has_more":true,"next_cursor":"opaque&scope=household"});
    answer_list(&mut f,SETTINGS,list,false);
    let doc = page(&app);
    assert!(!doc["over"].to_string().contains("opaque"));
    pick(&app,2);
    let id = fetch(&mut f,"GET","/settings/contract/capabilities").0;
    f.answer(id,200,json!({"state":"available"}));
    let (id,Work::Fetch {url,..}) = f.fetch() else { unreachable!() };
    assert!(url.ends_with("/devices?scope=profile&limit=30&cursor=opaque%26scope%3Dhousehold"));
    f.answer(id,403,json!({"message":"opaque"}));
    assert_eq!(page(&app)["over"]["title"],"Devices unavailable");
    app.action("settingsClose",&[]);
    ok(&app,SIGNED);
    let id = fetch(&mut f,"GET","/auth/sessions/capabilities").0;
    f.answer(id,200,json!({"state":"available","allowed":false,"available":true,"revoke_other_sessions":true}));
    assert!(f.io.take().is_none());
    assert_eq!(page(&app)["over"]["title"],"Devices unavailable");
}

#[test]
fn matching_long_names_keep_sign_in_times_visible_before_selection() {
    let (mut f, app, _) = ready();
    let name = "Upstairs West Wing Family Room Television by the North Window near the kitchen in the guest apartment on floor 3";
    let mut body = sessions();
    body["items"] = json!([
        {"id":"private-first","current":false,"device_name":name,"created_at":"2026-12-29T12:30:25+01:00"},
        {"id":"private-second","current":false,"device_name":name,"created_at":"2026-12-29T11:30:01Z"}
    ]);
    ok(&app, SIGNED);
    answer_list(&mut f, SIGNED, body, true);
    let doc = page(&app);
    let lines = &doc["over"]["lines"];
    assert_eq!(lines[1]["label"], name);
    assert_eq!(lines[2]["label"], name);
    assert_eq!(lines[1]["detail"], "Signed in 2026-12-29 11:30:25 UTC · Sign out");
    assert_eq!(lines[2]["detail"], "Signed in 2026-12-29 11:30:01 UTC · Sign out");
    assert!(!doc["over"].to_string().contains("private-"));
    pick(&app, 2);
    let confirm = page(&app);
    let words = text(&confirm["over"]["text"]);
    assert!(words.contains(name) && words.contains("11:30:01 UTC") && !words.contains("11:30:25"));
    pick(&app, 0);
    f.tasks.drain();
    assert!(f.io.take().is_none());
}
