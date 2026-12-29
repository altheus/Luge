use super::*;
use crate::runtime::client::fixture::as_loan;

const HDR_KEY: &str = "player.hdr_enabled";
const DV_KEY: &str = "player.dolby_vision_enabled";
const OLD: &str = r#"{
    "player.hdr_enabled":false, "player.dolby_vision_enabled":false,
    "player.dv_profile7_hdr10_fallback":true, "player.force_dv_profile7":true,
    "player.force_hdr_passthrough":true, "player.direct_play":"only", "player.true_black_bars":true
}"#;

fn active(app: &Settings) -> (bool, bool) {
    let v = app.ui.video_settings(&app.ui.session().unwrap());
    (v.hdr, v.dolby_vision)
}

#[test]
fn picture_details_are_read_only_and_close_without_changing_the_profile() {
    let (mut f, app, _) = ready();
    let _ = page(&app);
    let original = active(&app);
    ok(&app,"picture-output");
    let doc = page(&app);
    assert_eq!(doc["over"]["kind"], "read");
    assert_eq!(doc["over"]["parts"][1][0], "Dolby Vision");
    pick(&app,0);
    assert!(page(&app)["over"].is_null());
    f.tasks.drain();
    assert!(f.io.take().is_none());
    assert_eq!(original,active(&app));
}

#[cfg(feature = "player")]
#[test]
fn a_failed_setup_requires_another_support_check_before_offering_again() {
    use super::super::audio::Choice as Audio;
    let (mut f, app, _) = ready();
    let session = app.ui.session().unwrap();
    let primary = json!({"id":"one","isChild":false,"hasPin":true,"isPrimary":true});
    app.ui.lossless().observe(&app.ui,&session,&[primary]);
    app.state.borrow_mut().primary = true;
    app.state.borrow_mut().audio_setup = Some(Ok(()));
    let e = app.editor().unwrap();
    e.audio_choice(Audio::Enable);
    assert!(app.ui.lossless().busy());
    assert_eq!(app.state.borrow().audio_setup,None);
    f.tasks.drain();
    let request = f.operation("profiles").0;
    // Even an earlier status read that arrived during the check is stale.
    app.state.borrow_mut().audio_setup = Some(Ok(()));
    f.reply(request,json!({"error":{"status":503}}));
    assert!(!app.ui.lossless().busy());
    assert_eq!(app.state.borrow().audio_setup,None);
    e.audio_choice(Audio::Open);
    assert!(app.state.borrow().over.is_none());
    assert!(f.io.take().is_none());
}

#[test]
fn only_the_current_primary_adult_can_manage_access_and_back_does_nothing() {
    use crate::runtime::lossless::{owner,Consent};
    let (mut f, app, _) = ready();
    let session = app.ui.session().unwrap();
    let primary = json!({"id":"one","isChild":false,"hasPin":true,"isPrimary":true});
    assert!(owner(&session,std::slice::from_ref(&primary)));
    assert!(!owner(&session,&[json!({"id":"one","isChild":false,"hasPin":true})]));
    assert!(!owner(&session,&[primary.clone(),primary.clone()]));
    for (field, value) in [("id",json!("two")),("isChild",json!(true)),("hasPin",Value::Null),("isPrimary",json!(false))] {
        let mut other = primary.clone();
        other[field] = value;
        assert!(!owner(&session,&[other]));
    }
    let visitor = Fixture::new(viewer());
    let guest = visitor.client.loan(as_loan(viewer()), Rc::new(|| {})).unwrap();
    assert!(guest.temporary());
    assert!(!owner(&guest,std::slice::from_ref(&primary)));
    guest.end_loan();
    let (_,kid,_) = setup(true);
    assert!(!owner(&kid.ui.session().unwrap(),std::slice::from_ref(&primary)));
    let _ = page(&app);
    ok(&app,"lossless-remove");
    assert!(app.state.borrow().over.is_none());
    app.state.borrow_mut().primary = true;
    app.ui.lossless().observe(&app.ui,&session,std::slice::from_ref(&primary));
    assert!(app.ui.lossless().primary(&app.ui,&session));
    let e = app.editor().unwrap();
    e.draw();
    ok(&app,"lossless-remove");
    let doc = page(&app);
    assert_eq!(doc["over"]["kind"],"ask");
    assert!(text(&doc["over"]["text"]).contains("root access"));
    app.action("settingsClose",&[]);
    assert!(app.state.borrow().over.is_none());
    for support in [None, Some(Err(plx_os::tv::lossless::Problem::NoRoot)),
        Some(Err(plx_os::tv::lossless::Problem::Unsupported))] {
        app.state.borrow_mut().audio_setup = support;
        e.audio_choice(super::super::audio::Choice::Open);
        assert!(app.state.borrow().over.is_none());
    }
    app.state.borrow_mut().audio_setup = Some(Ok(()));
    e.audio_choice(super::super::audio::Choice::Open);
    let doc = page(&app);
    assert_eq!(doc["over"]["buttons"][0]["label"],"Maybe later");
    assert_eq!(doc["over"]["buttons"][1]["label"],"Enable lossless audio");
    let mut demoted = primary.clone();
    demoted["isPrimary"] = false.into();
    app.ui.set_profiles(&session,vec![demoted.clone()]);
    assert!(!app.ui.lossless().primary(&app.ui,&session));
    pick(&app,1);
    f.tasks.drain();
    assert!(f.io.take().is_none() && !app.ui.lossless().busy());
    assert_eq!(app.ui.lossless().state(&app.ui), Consent::Ask);
    app.ui.set_profiles(&session,vec![primary.clone()]);
    assert!(app.ui.lossless().primary(&app.ui,&session));
    app.ui.lossless().observe(&app.ui,&session,&[demoted]);
    assert!(!app.ui.lossless().primary(&app.ui,&session));
}

#[test]
fn advanced_offers_only_supported_choices_and_never_acts_on_retired_keys() {
    let (mut f, app, _) = ready();
    f.saved.store.borrow_mut().set(local::LOCAL_SETTINGS_STORAGE.into(), OLD.into());
    let editor = app.editor().unwrap();
    editor.take(&json!({"player.dv_profile7_hdr10_fallback":{"value":true,"source":"profile_device"}}),
        &HashMap::new());
    editor.draw();
    let doc = page(&app);
    let advanced = list(&doc["sections"]).iter().find(|s| s["id"] == "advanced").unwrap();
    let keys: Vec<_> = list(&advanced["groups"]).iter().flat_map(|g| list(&g["rows"]))
        .map(|r| text(&r["key"])).collect();
    let mut expected = vec!["playback-advanced-back", HDR_KEY, DV_KEY, "force-audio-passthrough"];
    #[cfg(feature = "player")]
    expected.push("receiver-output");
    expected.push("picture-output");
    assert_eq!(keys, expected);
    for key in ["player.dv_profile7_hdr10_fallback", "player.force_hdr_passthrough",
        "player.force_dv_profile7", "direct-play", "player.true_black_bars"] {
        assert!(!app.state.borrow().runs.contains_key(key));
        ok(&app, key);
    }
    f.tasks.drain();
    assert!(f.io.take().is_none() && app.ui.take().is_none());
    assert_eq!(active(&app), (true, true));
    ok(&app, DV_KEY);
    let id = fetch(&mut f, "PUT", "/settings/values/player.dolby_vision_enabled?scope=profile_device").0;
    f.answer(id, 204, Value::Null);
    assert_eq!(active(&app), (true, false));
    assert_eq!(f.saved.store.borrow().get(local::LOCAL_SETTINGS_STORAGE).as_deref(), Some(OLD));
    ok(&app, "force-audio-passthrough");
    let stored = local::local_values(&f.saved.store.borrow());
    assert_eq!(stored["player.force_audio_passthrough"], "dts");
    assert_eq!(stored["player.dv_profile7_hdr10_fallback"], true);
}

#[test]
fn omitted_invalid_and_overlapping_reads_never_reset_confirmed_video() {
    let (mut f, app, _) = ready();
    let editor = app.editor().unwrap();
    editor.take(&json!({(HDR_KEY):{"value":false},(DV_KEY):{"value":false}}), &HashMap::new());
    for sparse in [json!({}), json!({(HDR_KEY):{"value":null},(DV_KEY):{"value":"true"}})] {
        editor.take(&sparse, &HashMap::new());
        editor.draw();
        assert_eq!(active(&app), (false, false));
        let doc = page(&app);
        assert_eq!(row(&doc, HDR_KEY)["on"], false);
        assert_eq!(row(&doc, DV_KEY)["on"], false);
    }
    let before = app.state.borrow().writes.clone();
    ok(&app, HDR_KEY);
    let first = fetch(&mut f, "PUT", "/settings/values/player.hdr_enabled").0;
    ok(&app, HDR_KEY);
    let second = fetch(&mut f, "PUT", "/settings/values/player.hdr_enabled").0;
    f.answer(first, 204, Value::Null);
    editor.take(&json!({(HDR_KEY):{"value":true},(DV_KEY):{"value":true}}), &before);
    assert_eq!(active(&app), (false, true));
    f.answer(second, 503, json!({}));
    assert_eq!(active(&app), (true, true));
    editor.take(&json!({(HDR_KEY):{"value":false}}), &before);
    assert_eq!(active(&app), (true, true));
    assert!(f.saved.store.borrow().get(local::LOCAL_SETTINGS_STORAGE).is_none());
}

#[test]
fn missing_or_local_definitions_never_expose_unscoped_video_edits() {
    let (mut f, app, _) = ready();
    f.saved.store.borrow_mut().set(local::LOCAL_SETTINGS_STORAGE.into(), OLD.into());
    app.state.borrow_mut().contract = Some(json!({"definitions":[
        {"key":DV_KEY,"persistence":"client_local","value_schema":{"type":"boolean"}}
    ]}));
    let editor = app.editor().unwrap();
    editor.take(&json!({(HDR_KEY):{"value":false},(DV_KEY):{"value":false}}), &HashMap::new());
    editor.draw();
    let doc = page(&app);
    for key in [HDR_KEY, DV_KEY] {
        assert!(!rows(&doc).any(|r| r["key"] == key));
        ok(&app, key);
    }
    f.tasks.drain();
    assert!(f.io.take().is_none());
    assert_eq!(active(&app), (true, true));
    assert_eq!(f.saved.store.borrow().get(local::LOCAL_SETTINGS_STORAGE).as_deref(), Some(OLD));
}

#[test]
fn a_loan_cannot_read_or_change_the_tvs_video_choices() {
    let (mut f, app, _) = ready();
    ok(&app, HDR_KEY);
    let put = fetch(&mut f, "PUT", "/settings/values/player.hdr_enabled").0;
    f.answer(put, 204, Value::Null);
    assert_eq!(active(&app), (false, true));
    let guest = f.client.loan(as_loan(viewer()), Rc::new(|| {})).unwrap();
    app.owner.replace(Some(guest.clone()));
    let editor = app.editor().unwrap();
    editor.take(&json!({(HDR_KEY):{"value":true},(DV_KEY):{"value":false}}), &HashMap::new());
    editor.draw();
    ok(&app, DV_KEY);
    f.tasks.drain();
    assert!(f.io.take().is_none());
    let loan = app.ui.video_settings(&guest);
    assert!(loan.hdr && loan.dolby_vision);
    assert_eq!(active(&app), (false, true));
    assert!(f.saved.store.borrow().get(local::LOCAL_SETTINGS_STORAGE).is_none());
}

#[test]
fn replacing_a_grant_retires_both_the_pending_video_read_and_write() {
    let (mut f, app, _) = ready();
    let editor = app.editor().unwrap();
    editor.load();
    let schema = fetch(&mut f, "GET", api::CONTRACT).0;
    let read = fetch(&mut f, "GET", "/settings/values/effective?").0;
    f.answer(schema, 200, contract());
    ok(&app, DV_KEY);
    let put = fetch(&mut f, "PUT", "/settings/values/player.dolby_vision_enabled").0;
    let mut next = viewer();
    next["profileToken"] = "replacement".into();
    f.replace(next);
    f.answer(put, 204, Value::Null);
    f.answer(read, 200, json!({"items":[{"key":HDR_KEY,"value":false}]}));
    assert_eq!(active(&app), (true, true));
    assert!(f.saved.store.borrow().get(local::LOCAL_SETTINGS_STORAGE).is_none());
}

const PLAYBACK_READ: &str = "/settings/values/effective?keys=playback.preferred_quality";

#[test]
fn late_playback_read_repaints_sparse_video_rows_and_rebuilds_both_actions() {
    let (mut f, app, _) = ready();
    let editor = app.editor().unwrap();
    app.ui.load_resolution(&editor.who);
    let read = fetch(&mut f, "GET", PLAYBACK_READ).0;
    editor.take(&json!({(QUALITY):{"value":"720p"}}), &HashMap::new());
    editor.draw();
    let before = page(&app);
    for key in [HDR_KEY, DV_KEY] { assert_eq!(row(&before, key)["on"], true); }

    f.answer(read, 200, json!({"items":[
        {"key":HDR_KEY,"value":false}, {"key":DV_KEY,"value":false}, {"key":QUALITY,"value":"2160p"}
    ]}));
    assert_eq!(active(&app), (false, false));
    let after = page(&app);
    for key in [HDR_KEY, DV_KEY] {
        assert_eq!(row(&after, key)["on"], false);
        ok(&app, key);
        let (put, body) = fetch(&mut f, "PUT", &format!("/settings/values/{key}?scope=profile_device"));
        assert_eq!(body["value"], true);
        f.answer(put, 204, Value::Null);
    }
    assert_eq!(active(&app), (true, true));
    assert_eq!(app.ui.resolution(), 720);
}

#[test]
fn late_playback_read_keeps_pending_video_visible_until_rollback() {
    let (mut f, app, _) = ready();
    app.ui.load_resolution(&app.ui.session().unwrap());
    let read = fetch(&mut f, "GET", PLAYBACK_READ).0;
    ok(&app, HDR_KEY);
    let first = fetch(&mut f, "PUT", "/settings/values/player.hdr_enabled").0;
    ok(&app, HDR_KEY);
    let second = fetch(&mut f, "PUT", "/settings/values/player.hdr_enabled").0;
    f.answer(read, 200, json!({"items":[{"key":HDR_KEY,"value":false},{"key":DV_KEY,"value":false}]}));
    let pending = page(&app);
    assert_eq!(row(&pending, HDR_KEY)["on"], true);
    assert_eq!(row(&pending, DV_KEY)["on"], false);
    f.answer(first, 503, Value::Null);
    f.answer(second, 503, Value::Null);
    assert_eq!(row(&page(&app), HDR_KEY)["on"], false);
    assert_eq!(active(&app), (false, false));
}

#[test]
fn newer_video_success_retires_an_older_put_before_or_during_renewal() {
    for renewing in [false, true] {
        let (mut f, app, _) = ready();
        let path = "/settings/values/player.hdr_enabled";
        ok(&app, HDR_KEY);
        let (first, off) = fetch(&mut f, "PUT", path);
        assert_eq!(off["value"], false);
        ok(&app, HDR_KEY);
        let (second, on) = fetch(&mut f, "PUT", path);
        assert_eq!(on["value"], true);
        if renewing {
            f.answer(first, 401, Value::Null);
            let renew = f.operation("renew").0;
            f.answer(second, 204, Value::Null);
            f.reply(renew, json!({"ok":{"accessToken":"renewed","refreshToken":"replacement"}}));
        } else {
            f.answer(second, 204, Value::Null);
            f.answer(first, 401, Value::Null);
        }
        assert!(f.io.take().is_none(), "retired edit renewed or replayed");
        assert_eq!(active(&app), (true, true));
        assert_eq!(row(&page(&app), HDR_KEY)["on"], true);
        assert!(app.state.borrow().error.is_empty());
    }
}

#[test]
fn confirmed_settings_quality_recovers_a_failed_refresh_without_forwarding_defaults() {
    let (mut f, app, _) = ready();
    let editor = app.editor().unwrap();
    let old = app.state.borrow().writes.clone();
    assert_eq!(app.ui.resolution(), 2160);
    ok(&app, QUALITY);
    choose(&app, "720p");
    let put = fetch(&mut f, "PUT", "/settings/values/playback.preferred_quality").0;
    f.answer(put, 204, Value::Null);
    let read = fetch(&mut f, "GET", PLAYBACK_READ).0;
    f.answer(read, 503, Value::Null);

    let now = app.state.borrow().writes.clone();
    editor.take(&json!({(QUALITY):{"value":"720p","source":"profile_device"}}), &now);
    editor.draw();
    assert_eq!(row(&page(&app), QUALITY)["value"], "720p");
    assert_eq!(app.ui.resolution(), 720);
    editor.take(&json!({(QUALITY):{"value":"2160p"}}), &old);
    editor.take(&json!({}), &now);
    editor.take(&json!({(QUALITY):{"value":null}}), &now);
    app.state.borrow_mut().contract = Some(json!({"definitions":[
        {"key":QUALITY,"persistence":"client_local","default_value":"auto"}
    ]}));
    editor.take(&json!({(QUALITY):{"value":"2160p"}}), &now);
    assert_eq!(app.ui.resolution(), 720);
}

#[test]
fn inherited_quality_reaches_playback_from_the_effective_reply() {
    let (mut f, app, _) = ready();
    ok(&app, QUALITY);
    choose(&app, "Use profile setting");
    let clear = fetch(&mut f, "DELETE", "/settings/values/playback.preferred_quality").0;
    f.answer(clear, 204, Value::Null);
    let read = fetch(&mut f, "GET", PLAYBACK_READ).0;
    f.answer(read, 200, json!({"items":[{"key":QUALITY,"value":"1080p","source":"profile"}]}));
    assert_eq!(row(&page(&app), QUALITY)["value"], "1080p");
    assert_eq!(app.ui.resolution(), 1080);
}
