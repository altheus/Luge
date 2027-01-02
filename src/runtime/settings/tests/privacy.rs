use super::*;
use std::time::Duration;

fn timer(f: &mut Fixture, ms: u64) -> u64 {
    f.tasks.drain();
    let Some((id, Work::Timer(wait))) = f.io.take() else { panic!("missing timer") };
    assert_eq!(wait, Duration::from_millis(ms));
    id
}

fn elapsed(f: &mut Fixture, id: u64) {
    f.io.deliver(id, Reply::Elapsed);
    f.tasks.drain();
}

#[test]
fn phones_retain_opaque_keys_across_reordering_and_forget_only_once() {
    let (_, app, host) = ready();
    host.phones.replace(vec![("opaque-a".into(),"Left".into()), ("opaque-b".into(),"Right".into())]);
    app.action("phoneAccessChanged", &[]);
    let first = page(&app);
    let key = text(&rows(&first).find(|r| r["label"] == "Left").unwrap()["key"]);
    let other = text(&rows(&first).find(|r| r["label"] == "Right").unwrap()["key"]);
    assert_ne!(key, other);
    assert!(!first.to_string().contains("opaque-"));
    host.phones.borrow_mut().reverse();
    app.action("phoneAccessChanged", &[]);
    assert_eq!(row(&page(&app), key)["label"], "Left");
    host.writable.set(false);
    ok(&app, key);
    assert!(matches!(app.ui.take(), Some(Effect::Notice(s)) if s.contains("still has access")));
    assert!(app.ui.take().is_none());
    host.writable.set(true);
    ok(&app, key);
    let Some(Effect::Page(kind, _, doc)) = app.ui.take() else { panic!("missing redraw") };
    assert_eq!(kind, "settings");
    assert_eq!(row(&doc, other)["label"], "Right");
    assert!(!rows(&doc).any(|r| r["key"] == key));
    assert!(matches!(app.ui.take(), Some(Effect::Notice(s)) if s == "Phone forgotten."));
    ok(&app, key);
    assert!(app.ui.take().is_none());
    assert_eq!(&*host.calls.borrow(), &["opaque-a","opaque-a"]);
    assert_eq!(host.phones.borrow()[0].1, "Right");
    ok(&app, other);
    assert_eq!(&*host.calls.borrow(), &["opaque-a","opaque-a","opaque-b"]);
    assert!(host.phones.borrow().is_empty());
}

#[test]
fn encryption_rechecks_authority_and_only_the_matching_code_expires() {
    let (mut f, app, host) = ready();
    ok(&app, "phone-encryption");
    assert_eq!(page(&app)["over"]["buttons"][1]["danger"], true);
    host.security.set("hidden");
    pick(&app, 1);
    assert!(host.calls.borrow().is_empty());
    host.security.set("plain");
    app.action("phoneAccessChanged", &[]);
    ok(&app, "phone-encryption");
    pick(&app, 1);
    assert_eq!(&*host.calls.borrow(), &["enable"]);
    ok(&app, "phone-connect");
    assert_eq!(page(&app)["over"]["qr"], json!(["101","010","101"]));
    let old = timer(&mut f, 120_000);
    app.action("phoneAccessChanged", &[]);
    assert!(page(&app)["over"].is_null());
    ok(&app, "phone-connect");
    let new = timer(&mut f, 120_000);
    elapsed(&mut f, old);
    assert_eq!(page(&app)["over"]["kind"], "code");
    elapsed(&mut f, new);
    assert!(page(&app)["over"].is_null());
    host.security.set("damaged");
    app.action("phoneAccessChanged", &[]);
    ok(&app, "phone-connect");
    assert!(page(&app)["over"].is_null());
    ok(&app, "phone-reset");
    pick(&app, 1);
    assert_eq!(&*host.calls.borrow(), &["enable","rotate"]);
}

#[test]
fn child_or_unconfirmed_viewer_cannot_invoke_diagnostics_or_phone_commands() {
    let (mut f, app, host) = setup(true);
    app.show();
    f.tasks.drain();
    while let Some((id, work)) = f.io.take() {
        if let Work::Silo { .. } = work {
            f.reply(id, json!({"ok":[{"id":"one","isChild":false}]}));
        }
    }
    let doc = page(&app);
    for key in ["child-pin","phone-encryption","phone-reset","diag-debug-logging","report-problem"] {
        assert!(!rows(&doc).any(|r| r["key"] == key));
        ok(&app, key);
    }
    assert!(host.calls.borrow().is_empty() && app.ui.take().is_none());
    assert!(f.saved.store.borrow().get("silo-webos-debug-logging").is_none());
}

#[test]
fn sign_out_only_hands_off_the_still_active_account() {
    for changed in [true, false] {
        let (f, app, _) = ready();
        assert!(app.action("settingsSignOut", &[]));
        let doc = page(&app);
        assert_eq!(doc["over"]["kind"], "ask");
        assert!(!doc.to_string().contains("profile-one"));
        if changed { switch(&f); }
        pick(&app, 1);
        if changed { assert!(app.ui.take().is_none()); }
        else { assert!(matches!(app.ui.take(), Some(Effect::Action(name,args)) if name == "leaveAccount" && args.is_empty())); }
    }
}

#[test]
fn legacy_debug_consent_and_history_are_retired_at_start() {
    let f = Fixture::writable(viewer());
    let keys = ["silo-webos-debug-logs", "silo-webos-debug-logging"];
    for key in keys { f.saved.store.borrow_mut().set(key.into(), "true".into()); }
    let (f, app, _) = setup_with(f);
    for key in keys { assert!(f.saved.store.borrow().get(key).is_none()); }
    assert!(app.ui.debug_snapshot().is_none());
}

#[cfg(feature = "player")]
#[test]
fn debug_requires_a_current_primary_adult_even_for_direct_actions() {
    let _guard = crate::runtime::DEBUG_TEST.lock().unwrap();
    let (f, app, _) = ready();
    let editor = app.editor().unwrap();
    assert!(!rows(&page(&app)).any(|r| r["key"] == "diag-debug-logging"));
    editor.run(Action::Logging(true));
    assert!(app.ui.debug_snapshot().is_none());
    let owner = json!({"id":"one","isPrimary":true,"isChild":false});
    app.ui.lossless().observe(&app.ui,&editor.who,std::slice::from_ref(&owner));
    app.state.borrow_mut().primary = true;
    editor.run(Action::Logging(true));
    assert!(app.ui.debug_snapshot().is_none(), "missing PIN flag cannot grant access");
    let mut verified = owner;
    verified["hasPin"] = true.into();
    app.ui.lossless().observe(&app.ui,&editor.who,&[verified]);
    editor.draw();
    assert!(rows(&page(&app)).any(|r| r["key"] == "diag-debug-logging"));
    ok(&app, "diag-debug-logging");
    assert!(app.ui.debug_snapshot().is_some());
    assert!(f.saved.store.borrow().get("silo-webos-debug-logging").is_none());
    let job = app.ui.debug_play().unwrap();
    editor.run(Action::Logs);
    assert!(app.state.borrow().over.as_ref().unwrap().debug);
    app.ui.lossless().observe(&app.ui, &editor.who, &[]);
    assert!(!plx_base::diag::timing::TIMELINE.enabled());
    app.expire_debug();
    assert!(app.state.borrow().over.is_none());
    editor.run(Action::Logs);
    editor.run(Action::Logging(true));
    plx_base::diag::timing::TIMELINE.mark(job,plx_base::diag::timing::Step::Picture);
    assert!(app.ui.debug_snapshot().is_none());
    assert!(app.state.borrow().over.is_none());
    assert!(f.saved.store.borrow().get("silo-webos-debug-logs").is_none());
}

#[test]
fn report_encodes_form_fields_and_drops_plan_lines_before_summary() {
    let big = format!("Plan {}", "x".repeat(2050));
    let (url, kept) = support::report_url("a & b", "TV+1", &[&big, "Size 4K", "Wi-Fi"]);
    assert!(kept && url.ends_with("&more=Luge+a+%26+b&tv=TV%2B1&playback=Size+4K%0AWi-Fi"));
    let (url, kept) = support::report_url("1", "", &[&big]);
    assert!(!kept && !url.contains("&playback="));
    let (f, app, _) = ready();
    let doc = page(&app);
    let caption = text(&row(&doc, "report-problem")["caption"]);
    assert!(caption.contains("app version") && !caption.contains("TV model"));
    ok(&app, "report-problem");
    let doc = page(&app);
    let code = &doc["over"];
    let (link, _) = support::report_url(version(), "", &[]);
    assert_eq!(code["qr"], json!(app.ui.qr(&link)));
    assert_eq!(code["address"], "");
    assert_eq!(list(&code["buttons"]).len(), 1);
    assert!(f.io.take().is_none());
}

#[test]
fn acknowledgements_use_the_packaged_notices_and_restore_focus() {
    let (_, app, _) = ready();
    ok(&app, "acknowledgements");
    assert_eq!(list(&page(&app)["over"]["parts"]).len(), 6);
    pick(&app, 1);
    let doc = page(&app);
    let parts = list(&doc["over"]["parts"]);
    assert_eq!(parts.len(), 8);
    assert_eq!(parts[2][1], include_str!("../../../../notices/AGPL-3.0.txt"));
    assert_eq!(parts[6][1], include_str!("../../../../notices/OFL.txt"));
    assert_eq!(parts[7][1], include_str!("../../../../notices/Apache-2.0.txt"));
    app.action("settingsClose", &[]);
    assert_eq!(page(&app)["over"]["at"], 1);
}

fn start_probe(f: &mut Fixture, app: &Rc<Settings>) -> u64 {
    app.state.borrow_mut().connection.shown = true;
    app.editor().unwrap().draw();
    ok(app, "playback-connection-speed");
    ok(app, "playback-connection-speed");
    assert_eq!(row(&page(app), "playback-connection-speed")["value"], "Testing...");
    let id = fetch(f, "COUNT", "/playback/bandwidth-probe?size=16000000&media_path=true").0;
    assert!(f.io.take().is_none());
    id
}

#[test]
fn connection_checks_require_server_support_and_identify_this_tv() {
    for supported in [false, true] {
        let (mut f, app, _) = ready();
        let editor = app.editor().unwrap();
        let result = f.launch(move |_| async move { editor.connection().await });
        let (caps, _) = fetch(&mut f, "GET", "/playback/capabilities");
        let features = if supported { json!(["connection_speed_v1"]) } else { json!([]) };
        f.answer(caps, 200, json!({"features": features,"bandwidth_probe_url":"/advertised"}));
        if supported {
            let (request, _) = fetch(&mut f, "GET", "/playback/connection");
            f.answer(request, 200, json!({}));
        }
        result.take();
        assert_eq!(app.state.borrow().connection.shown, supported);
        assert!(f.io.take().is_none());
    }
}

#[test]
fn probe_posts_only_the_count_timing_and_receipt_and_keeps_unsaved_result() {
    let (mut f, app, _) = ready();
    let id = start_probe(&mut f, &app);
    f.io.deliver(id, Reply::Http(Some(Rc::new(crate::http::Answer {
        status: 200, heads: vec![("Silo-Connection-Receipt".into(),"receipt".into())],
        body: b"16000000".to_vec(),
    }))));
    let (save, result) = fetch(&mut f, "POST", "/playback/bandwidth-probe/results");
    assert_eq!(result["bytes"], 16_000_000);
    assert_eq!(result["connection_receipt"], "receipt");
    assert_eq!(result["manual"], true);
    assert_eq!(result["transport"], "other");
    assert!(result["duration_ms"].as_u64().unwrap() >= 1);
    assert_eq!(result.as_object().unwrap().len(), 7);
    f.answer(save, 503, json!({}));
    let refresh = fetch(&mut f, "GET", "/playback/connection").0;
    f.answer(refresh, 200, json!({}));
    let doc = page(&app);
    assert!(rows(&doc).any(|r| text(&r["label"]).contains("measured just now")));
    assert!(rows(&doc).any(|r| r["label"] == "Run the test again to save a new result."));
    assert!(!doc.to_string().contains("receipt"));
}

#[test]
fn a_probe_count_never_follows_a_profile_switch() {
    let (mut f, app, _) = ready();
    let id = start_probe(&mut f, &app);
    switch(&f);
    f.answer(id, 200, json!(16_000_000));
    assert!(f.io.take().is_none() && app.ui.take().is_none());
}

#[test]
fn queued_confirmations_and_old_code_timers_cannot_escape_their_visit() {
    let (mut f, app, host) = ready();
    host.security.set("sealed");
    app.action("phoneAccessChanged", &[]);
    ok(&app, "phone-connect");
    let id = timer(&mut f, 120_000);
    app.action("settingsClose", &[]);
    ok(&app, "phone-reset");
    assert_eq!(page(&app)["over"]["kind"], "ask");
    app.ui.begin_page("rails", "home");
    app.on_show("rails");
    pick(&app, 1);
    elapsed(&mut f, id);
    assert!(host.calls.borrow().is_empty() && app.ui.take().is_none());
}

#[test]
fn connection_prefers_manual_measurements_then_shows_the_sample_lower_bound() {
    let mut c = connection::Connection::default();
    let at = "1970-01-01T00:00:00Z";
    c.data = json!({"probe":{"transport":"wifi","kbps":12000,"measured_at":at,"lower_bound":false},
        "playback_sample":{"kbps":1500,"measured_at":at}});
    assert_eq!(c.words(60_000), "12 Mbps · Wi-Fi · 1 minute ago");
    c.data["probe"]["lower_bound"] = true.into();
    assert_eq!(c.words(7_200_000), "Faster than 12 Mbps · Wi-Fi · 2 hours ago");
    c.data["probe"] = Value::Null;
    assert_eq!(c.words(1), "Faster than 1.5 Mbps · Playback sample just now");
}
