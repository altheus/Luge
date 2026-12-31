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
fn rc2_enabler_homebrew_requires_a_current_confirmation_and_has_a_listing_fallback() {
    // The test port cannot open apps. No Settings choice issues an install.
    let (mut f, app, _) = ready();
    let session = app.ui.session().unwrap();
    let primary = json!({"id":"one","isChild":false,"hasPin":true,"isPrimary":true});
    app.ui.lossless().observe(&app.ui,&session,std::slice::from_ref(&primary));
    app.state.borrow_mut().primary = true;
    app.editor().unwrap().draw();
    let _ = page(&app);
    ok(&app,"dts-enabler");
    pick(&app,0);
    f.tasks.drain();
    assert!(f.io.take().is_none() && app.state.borrow().over.is_none());
    ok(&app,"dts-enabler");
    pick(&app,1);
    f.tasks.drain();
    let request = f.operation("profiles").0;
    assert!(app.state.borrow().opening_homebrew.upgrade().is_some());
    pick(&app,1);
    f.tasks.drain();
    assert!(f.io.take().is_none());
    f.reply(request,json!({"error":{"status":503}}));
    assert!(app.state.borrow().opening_homebrew.upgrade().is_none());
    assert!(app.state.borrow().over.is_none());
    assert!(f.io.take().is_none());
    ok(&app,"dts-enabler");
    pick(&app,1);
    f.tasks.drain();
    let request = f.operation("profiles").0;
    let initial_calls = audio::OPEN_CALLS.with(Cell::get);
    f.reply(request,json!({"ok":[primary]}));
    assert_eq!(audio::OPEN_CALLS.with(Cell::get),initial_calls+1);
    for _ in 0..40 {
        let Some((id, work)) = f.io.take() else { break };
        assert!(matches!(work, Work::Timer(_)));
        std::thread::sleep(std::time::Duration::from_millis(1));
        f.io.deliver(id, Reply::Elapsed);
        f.tasks.drain();
    }
    let doc = page(&app);
    let fallback = &doc["over"];
    assert_eq!(fallback["kind"],"code");
    assert_eq!(fallback["address"],"https://repo.webosbrew.org/apps/io.github.josippapez.dtsenabler/");
    assert!(!list(&fallback["qr"]).is_empty());
    assert_eq!(fallback["buttons"].as_array().unwrap().len(),1);
    pick(&app,0);
    assert!(app.state.borrow().over.is_none());
    assert!(f.io.take().is_none());
    assert!(f.saved.store.borrow().get("luge-lossless-consent-v1").is_none());
}

#[cfg(feature = "player")]
#[test]
fn rc2_enabler_only_the_current_primary_adult_can_open_homebrew_and_back_does_nothing() {
    use crate::runtime::lossless::owner;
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
    ok(&app,"dts-enabler");
    assert!(app.state.borrow().over.is_none());
    app.state.borrow_mut().primary = true;
    app.ui.lossless().observe(&app.ui,&session,std::slice::from_ref(&primary));
    assert!(app.ui.lossless().primary(&app.ui,&session));
    let e = app.editor().unwrap();
    e.draw();
    ok(&app,"dts-enabler");
    let doc = page(&app);
    assert_eq!(doc["over"]["kind"],"ask");
    assert!(text(&doc["over"]["text"]).contains("supported rooted TV"));
    assert!(text(&doc["over"]["text"]).contains("turn it on"));
    app.action("settingsClose",&[]);
    assert!(app.state.borrow().over.is_none());
    assert!(f.io.take().is_none());
    ok(&app,"dts-enabler");
    let doc = page(&app);
    assert_eq!(doc["over"]["buttons"][0]["label"],"Cancel");
    assert_eq!(doc["over"]["buttons"][1]["label"],"Open Homebrew");
    let mut demoted = primary.clone();
    demoted["isPrimary"] = false.into();
    app.ui.set_profiles(&session,vec![demoted.clone()]);
    assert!(!app.ui.lossless().primary(&app.ui,&session));
    pick(&app,1);
    f.tasks.drain();
    assert!(f.io.take().is_none());
    assert!(app.state.borrow().opening_homebrew.upgrade().is_none());
    app.ui.set_profiles(&session,vec![primary.clone()]);
    assert!(app.ui.lossless().primary(&app.ui,&session));
    app.ui.lossless().observe(&app.ui,&session,&[demoted]);
    assert!(!app.ui.lossless().primary(&app.ui,&session));
}

#[test]
fn passthrough_heading_and_row_share_the_viewer_language_and_keep_the_same_key() {
    let (mut f, app, _) = ready();
    app.ui.load_resolution(&app.ui.session().unwrap());
    f.tasks.drain();
    let (id, work) = f.fetch();
    assert!(matches!(work, Work::Fetch { method: "GET", url, .. } if url.ends_with("&keys=ui.app_language")));
    f.answer(id, 200, json!({"items":[{"key":"ui.app_language","value":"ja"}]}));
    app.editor().unwrap().draw();
    let key = "force-audio-passthrough";
    assert_eq!(row(&page(&app), key)["label"], "パススルー");
    ok(&app, key);
    assert_eq!(page(&app)["over"]["title"], "パススルー");
    app.action("settingsClose", &[]);
    assert!(f.io.take().is_none());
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
        .map(|r| text(&r["key"])).filter(|k| !k.is_empty()).collect();
    let mut expected = vec!["playback-advanced-back", HDR_KEY, DV_KEY];
    #[cfg(feature = "player")]
    expected.push("dolby-vision-profile7");
    expected.push("picture-output");
    expected.push("force-audio-passthrough");
    #[cfg(feature = "player")]
    expected.push("receiver-output");
    expected.push("signal-info");
    #[cfg(feature = "player")]
    expected.push("fel-availability");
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
    choose(&app, "Always DTS-HD and DTS:X");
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

#[cfg(feature = "player")]
#[test]
fn rc2_enabler_lists_only_formats_the_player_can_send() {
    use crate::runtime::lossless::output;
    use plx_os::tv::receiver::{Link,Output,Status};
    let mut state = Status { link: Link {
        output: Output::Earc, pass_through: true, dts_hd: 8, true_hd: 8, ac3_51: false,
    }, ..Status::default() };
    assert!(!output(state,"auto").contains("DTS-HD"));
    assert!(!output(state,"auto").contains("TrueHD"));
    state.device = true;
    assert!(output(state,"auto").contains("TrueHD"));
    assert!(output(state,"auto").contains("DTS-HD"));
    assert!(!output(state,"dts").contains("TrueHD"));
    state.link.dts_hd = 0;
    assert!(!output(state,"dts").contains("DTS-HD"));
    assert!(!output(state,"auto").contains("DTS-HD"));
    assert!(output(state,"auto").contains("TrueHD"));
    assert_eq!(crate::runtime::lossless::reason(state,"dts_truehd"),
        "Luge can send TrueHD. DTS-HD passthrough is unavailable.");
    let dts = Status { link: Link { true_hd: 0, dts_hd: 8, ..state.link }, ..state };
    assert_eq!(crate::runtime::lossless::reason(dts,"dts_truehd"),
        "Luge can send DTS-HD. TrueHD passthrough is unavailable.");
    state.link.pass_through = false;
    assert!(!output(state,"auto").contains("TrueHD"));
}

#[cfg(feature = "player")]
#[test]
fn rc2_enabler_delayed_owner_reply_is_cancelled_by_back_or_background() {
    for cancel in ["back","cancel","hide","same-id","different-viewer"] {
        delayed_owner_reply(cancel);
    }
}

#[cfg(feature = "player")]
fn delayed_owner_reply(cancel: &str) {
    let (mut f, app, _) = ready();
    let session = app.ui.session().unwrap();
    let primary = json!({"id":"one","isChild":false,"hasPin":true,"isPrimary":true});
    app.ui.lossless().observe(&app.ui,&session,std::slice::from_ref(&primary));
    app.state.borrow_mut().primary = true;
    app.editor().unwrap().draw();
    ok(&app,"dts-enabler");
    pick(&app,1);
    f.tasks.drain();
    let request = f.operation("profiles").0;
    let pending = page(&app);
    let initial_calls = audio::OPEN_CALLS.with(Cell::get);
    assert_eq!(pending["over"]["buttons"][0]["label"],"Cancel");
    match cancel {
        "hide" => { app.cancel_homebrew(); app.editor().unwrap().draw(); }
        "cancel" => pick(&app,0),
        "same-id" | "different-viewer" => {
            let mut data = f.saved.active().unwrap();
            if cancel == "different-viewer" { data["profileId"] = "two".into() }
            f.saved.edit(|reg,store| reg.save_session(store,&data,true,true,200)).unwrap();
            app.on_show("settings");
        }
        _ => { app.action("settingsClose",&[]); }
    }
    assert!(app.state.borrow().over.is_none());
    f.reply(request,json!({"ok":[primary]}));
    assert!(app.state.borrow().over.is_none());
    assert!(app.state.borrow().opening_homebrew.upgrade().is_none());
    assert_eq!(audio::OPEN_CALLS.with(Cell::get),initial_calls);
    assert!(f.io.take().is_none(), "must not dispatch a launcher or show a fallback");
}

#[cfg(feature = "player")]
static OUTPUT_CHECK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(feature = "player")]
#[test]
fn rc2_enabler_refresh_does_not_repeat_a_stale_receiver_claim() {
    let _guard = OUTPUT_CHECK.lock().unwrap_or_else(|e| e.into_inner());
    use plx_os::tv::receiver::{self, Link, Output, Status};
    let (mut f, app, _) = ready();
    let before = Status { link: Link { output: Output::Earc, pass_through: true, dts_hd: 8, true_hd: 8, ac3_51: false },
        device: true, checking: false, dts_core: false };
    let previous = receiver::request();
    receiver::publish(before,previous);
    app.editor().unwrap().draw();
    assert!(text(&row(&page(&app),"receiver-output")["value"]).contains("TrueHD"));
    ok(&app,"receiver-output");
    f.tasks.drain();
    let detail=page(&app);
    assert_eq!(detail["over"]["kind"], "read");
    assert!(detail["over"]["parts"].to_string().contains("Checking"));
    assert_eq!(row(&detail,"receiver-output")["value"],"Checking…");
    receiver::publish(before,previous);
    assert!(receiver::menu_status().checking);
    let after = Status { link: Link { true_hd: 0, dts_hd: 0, ..before.link }, device: false, checking: false, dts_core: false };
    receiver::publish(after,receiver::request());
    let (id, work) = f.io.take().unwrap();
    assert!(matches!(work,Work::Timer(_)));
    f.io.deliver(id, Reply::Elapsed);
    f.tasks.drain();
    let detail=page(&app);
    assert!(detail["over"]["parts"].to_string().contains("hasn’t confirmed"));
    assert!(!detail["over"]["parts"].to_string().contains("TrueHD · Pass"));
    assert!(app.action("settingsClose",&[]));
    assert!(!text(&row(&page(&app),"receiver-output")["value"]).contains("TrueHD"));
    receiver::publish(before,receiver::request());
    app.show();
    let first = page(&app);
    assert_eq!(row(&first,"receiver-output")["value"],"Checking…");
    receiver::publish(Status::default(),receiver::request());
}

#[test]
fn signal_information_explains_live_measurements_without_profile_or_tv_changes() {
    let (mut f, app, _) = ready();
    let _ = page(&app);
    let original = active(&app);
    ok(&app,"signal-info");
    let doc = page(&app);
    assert_eq!(doc["over"]["kind"], "read");
    assert_eq!(doc["over"]["title"], "Signal Information");
    assert!(doc["over"]["parts"].to_string().contains("More"));
    assert!(doc["over"]["parts"].to_string().contains("Unknown"));
    pick(&app,0);
    assert!(page(&app)["over"].is_null());
    f.tasks.drain();
    assert!(f.io.take().is_none());
    assert_eq!(original,active(&app));
}

#[cfg(feature = "player")]
#[test]
fn passthrough_is_one_dropdown_and_sound_now_opens_the_breakdown() {
    let _guard = OUTPUT_CHECK.lock().unwrap_or_else(|e| e.into_inner());
    use plx_os::tv::receiver::{self,Status};
    let (mut f,app,_) = ready();
    local::set_local_force_audio_passthrough(&mut f.saved.store.borrow_mut(),"off");
    app.editor().unwrap().draw();
    assert_eq!(row(&page(&app),"force-audio-passthrough")["value"],"Decode on TV");
    for (label, saved) in [("Always, All Formats","dts_truehd"),("Always DTS-HD and DTS:X","dts"),("Automatic","auto")] {
        ok(&app,"force-audio-passthrough");
        let doc = page(&app);
        let lines = doc["over"]["lines"].as_array().unwrap();
        assert_eq!(lines.len(), 4);
        assert_eq!(lines.iter().filter(|line| line["on"] == true).count(), 1);
        assert!(lines.iter().all(|line| line["detail"].as_str().is_some_and(|s| !s.is_empty())));
        let off = lines.iter().find(|line| line["label"] == "Decode on TV").unwrap();
        assert!(off["detail"].as_str().unwrap().contains("TV handles Dolby Digital, DD+ and DTS"));
        assert!(off["detail"].as_str().unwrap().contains("channels, Atmos or DTS:X"));
        // The fixture drains the displayed page. Select from that same list.
        pick(&app, lines.iter().position(|line| line["label"] == label).unwrap());
        assert_eq!(row(&page(&app),"force-audio-passthrough")["value"],label);
        assert_eq!(local::local_force_audio_passthrough(&f.saved.store.borrow()),saved);
    }
    ok(&app,"receiver-output");
    let doc = page(&app);
    let over = &doc["over"];
    assert_eq!(over["kind"],"read");
    assert_eq!(over["title"],"Audio output · Automatic");
    let detail = over["parts"].to_string();
    for format in ["PCM","AAC","FLAC","ALAC","Opus","Dolby Digital 5.1","Dolby Digital Plus 7.1",
        "Atmos over DD+","TrueHD","Atmos over TrueHD","DTS core","DTS-HD HR","DTS-HD MA","DTS:X",
        "Receiver","TV","HDMI inputs","DTS Enabler","Unknown"] {
        assert!(detail.contains(format),"missing {format}");
    }
    assert_eq!(over["buttons"],json!([]));
    f.tasks.drain();
    let (id,Work::Timer(_)) = f.io.take().unwrap() else { panic!("no refresh") };
    assert!(app.action("settingsClose",&[]));
    assert!(page(&app)["over"].is_null());
    receiver::publish(Status::default(),receiver::request());
    f.io.deliver(id,Reply::Elapsed);
    f.tasks.drain();
    assert!(app.state.borrow().over.is_none());
    assert!(app.ui.take().is_none() && f.io.take().is_none());
    assert_eq!(local::local_force_audio_passthrough(&f.saved.store.borrow()),"auto");
}

#[cfg(feature = "player")]
#[test]
fn fel_row_is_informational_and_never_arms_the_parser_or_changes_preferences() {
    let (mut f, app, _) = ready();
    let before=active(&app);
    let doc=page(&app);
    let field=row(&doc,"fel-availability");
    assert_eq!(field["label"],"Profile 7 Details");
    assert_eq!(field["kind"],"value");
    assert_eq!(field["value"],"Not checked yet");
    ok(&app,"fel-availability");
    let doc=page(&app);
    let detail=doc["over"]["parts"].to_string();
    for label in ["FEL","MEL","no picture detail lost","Parser","Unknown"] { assert!(detail.contains(label),"{label}") }
    assert!(app.action("settingsClose",&[]));
    assert!(page(&app)["over"].is_null());
    assert_eq!(active(&app),before);
    f.tasks.drain();
    assert!(f.io.take().is_none());
}

#[cfg(feature = "player")]
#[test]
fn profile_7_follows_dolby_vision_and_keeps_its_own_choice() {
    let (f, app, _) = ready();
    f.saved.store.borrow_mut().set(local::LOCAL_SETTINGS_STORAGE.into(), OLD.into());
    app.editor().unwrap().draw();
    assert_eq!(row(&page(&app),"dolby-vision-profile7")["value"],"Automatic", "a retired key is not a choice");
    ok(&app,"dolby-vision-profile7");
    choose(&app,"Always");
    assert_eq!(row(&page(&app),"dolby-vision-profile7")["value"],"Always");
    assert!(local::profile7_always(&f.saved.store.borrow()));
    ok(&app,DV_KEY);
    let doc = page(&app);
    assert_eq!(row(&doc,"dolby-vision-profile7")["dim"],true);
    ok(&app,"dolby-vision-profile7");
    while let Some(effect) = app.ui.take() {
        if let Effect::Page(_, _, doc) = effect { assert!(doc["over"].is_null(), "a dimmed row opens nothing"); }
    }
    ok(&app,HDR_KEY);
    assert_eq!(row(&page(&app),DV_KEY)["dim"],true);
    assert!(local::profile7_always(&f.saved.store.borrow()), "kept while Dolby Vision is off");
}

#[cfg(feature = "player")]
#[test]
fn every_passthrough_format_shows_where_its_sound_goes() {
    use plx_os::tv::receiver::{Link, Output, Status};
    use crate::runtime::lossless::formats;
    let link = Link { output: Output::Earc, pass_through: true, dts_hd: 8, true_hd: 8, ac3_51: true };
    let good = Status { link, device: true, checking: false, dts_core: false };
    let caps = plx_os::devcaps::Caps::assumed().with_app_lossy_as_last_resort();
    let mut restored = caps.clone();
    restored.audio.push_str(",dts");
    restored.audio_channels.insert("dts".into(),6);
    restored.dts_restored = true;
    let now = |status, mode| formats(status, mode, &caps, false).map(|row| row.1);
    assert_eq!(formats(good,"dts_truehd",&restored,false)[3].1, "DTS Enabler");
    let unavailable = Status { device: false, ..good };
    assert_eq!(formats(unavailable,"dts_truehd",&restored,false)[2].1, "DTS core · TV");
    assert_eq!(formats(unavailable,"dts_truehd",&restored,false)[3].1, "DTS Enabler");
    assert_eq!(formats(good,"dts_truehd",&restored,true)[3].1, "Dolby Digital 5.1");
    let mut limited = caps.clone();
    limited.audio_channels.insert("ac3".into(),2);
    assert_eq!(formats(good,"auto",&limited,false)[4].1, "Stereo");
    assert_eq!(now(good,"auto"), ["LG Pass Through","Passthrough · up to 8 ch","Passthrough · up to 8 ch","Dolby Digital 5.1","Dolby Digital 5.1"]);
    assert_eq!(now(good,"dts")[1..3], ["Dolby Digital 5.1","Passthrough · up to 8 ch"]);
    assert_eq!(now(good,"off")[1..], ["Stereo";4]);
    assert_eq!(now(Status { device: false, ..good },"dts_truehd")[1..3], ["Dolby Digital 5.1","Dolby Digital 5.1"]);
    for output in [Output::Optical,Output::Arc,Output::Speakers] {
        let status = Status { link: Link { output, pass_through: output != Output::Speakers, ..Default::default() }, ..Default::default() };
        let expected = if output == Output::Speakers { "Stereo" } else { "Dolby Digital 5.1" };
        assert_eq!(now(status,"auto")[1..], [expected;4]);
        assert_eq!(formats(status,"auto",&restored,false)[3].1,"DTS Enabler");
        if output != Output::Speakers {
            let core = Status { dts_core: true, ..status };
            assert_eq!(formats(core,"auto",&restored,false)[2].1, "DTS core · 5.1");
            assert_eq!(formats(core,"auto",&restored,false)[3].1, "Passthrough · 5.1");
        }
    }
    let names = formats(good,"auto",&caps,false).map(|row| row.0).join(" ");
    for name in ["Dolby Digital","DD+","DD+ Atmos","TrueHD","TrueHD Atmos","DTS-HD","DTS:X","FLAC","ALAC","PCM"] { assert!(names.contains(name),"{name}"); }
}
