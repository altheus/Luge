use super::*;
use crate::runtime::browse::Browse;

fn begin_poll(f: &mut Fixture, saved: &str) -> u64 {
    f.tasks.drain();
    let (pair, request) = f.operation("pair");
    assert!(request["saved"].is_null());
    f.reply(pair, json!({"ok":{"code":saved,"url":"https://pair.test","qr":"sample","saved":saved,"wait":1}}));
    let Some((timer, Work::Timer(_))) = f.io.take() else { panic!("expected poll delay") };
    f.io.deliver(timer, Reply::Elapsed);
    f.tasks.drain();
    let (poll, command) = f.operation("poll");
    assert!(command["saved"] == saved);
    poll
}

#[test]
fn back_from_approved_change_server_polls_the_new_code_even_if_the_old_one_expires() {
    let (_disk, mut f, app) = saved(true);
    recover(&app);
    let old = begin_poll(&mut f, "old");
    send(&app, "changeServer", "");
    approve(&mut f, &app);
    assert!(app.ui.panel_is("Change account"));
    app.ui.panel_back(app.ui.current_panel());
    f.tasks.drain();
    for op in ["needsSetup", "invites"] {
        let id = f.operation(op).0;
        f.reply(id, json!({"ok":false}));
    }
    let fresh = begin_poll(&mut f, "fresh");
    f.reply(old, json!({"ok":{"status":"expired"}}));
    assert!(app.state.borrow().front["code"] == "fresh" && app.state.borrow().recovery.is_none());
    f.reply(fresh, json!({"ok":{"status":"pending","saved":"next","wait":2}}));
    let Some((timer, Work::Timer(wait))) = f.io.take() else { panic!("expected next poll") };
    assert_eq!(wait.as_secs(), 2);
    f.io.deliver(timer, Reply::Elapsed);
    f.tasks.drain();
    let (_, command) = f.operation("poll");
    assert!(command["saved"] == "next" && f.io.take().is_none());
    assert!(child::pin_set(&f.saved.store.borrow()) && app.owner().is_some());
    no_home(&app);
}

#[test]
fn closing_after_approved_selection_preserves_the_original_household_through_disk_restart() {
    for expired in [false, true] {
        let (disk, mut f, app) = saved(true);
        away(&f, false);
        if expired { f.saved.edit(|r,s| r.clear_session(s, HOME, Some("reader"))).unwrap(); }
        app.action("changeServer", &[]);
        approve(&mut f, &app);
        app.ui.choose(app.ui.current_panel(), 4);
        assert!(app.destination().is_some_and(|d| d.url == AWAY && !d.live));
        assert!(app.state.borrow().front["kind"] == "code");
        drop((app, f));

        let mut f = Fixture::new(viewer());
        f.saved.store.replace(Store::open(vec![disk.0.join("prefs")]));
        let app = Entry::new(Ui::fixture(&f));
        app.action("begin", &[]);
        assert!(app.locked() && app.owner().is_none());
        for option in [0, 1] {
            send(&app, "startBack", "");
            assert!(app.state.borrow().pad.active());
            send(&app, "padForgot", "");
            send(&app, "act", "padSignIn");
            assert!(app.ui.panel_is("Return to the original account?"));
            assert!(app.destination().is_some_and(|d| d.url == AWAY && !d.live));
            assert!(app.state.borrow().recovery.is_none());
            app.ui.choose(app.ui.current_panel(), option);
            assert!(app.locked() && child::pin_set(&f.saved.store.borrow()));
            if option == 0 {
                assert!(app.destination().is_some_and(|d| d.url == AWAY));
                assert!(app.state.borrow().recovery.is_none());
            }
            no_home(&app);
        }
        assert!(app.destination().is_some_and(|d| d.url == HOME && d.live != expired));
        assert!(app.state.borrow().recovery.is_some() && app.owner().is_some());
        let poll = begin_poll(&mut f, "confirm");
        assert!(child::pin_set(&f.saved.store.borrow()));
        f.reply(poll, json!({"ok":{"status":"approved","session":grant(HOME, "reader")}}));
        let disk_store = Store::open(vec![disk.0.join("prefs")]);
        assert!(!child::pin_set(&disk_store) && child::held_by(&disk_store).is_none());
        assert!(f.saved.active().is_some_and(|s| s["userId"] == "reader" && s["serverUrl"] == HOME));
        no_home(&app);
    }
}

#[test]
fn try_again_after_offline_profile_loading_keeps_the_same_child_login_restricted() {
    let (_disk, mut f, app) = saved(true);
    f.saved.edit(|_, s| profile::Launch::EveryTime.write(s));
    app.action("begin", &[]);
    let login = app.account_lifetime().unwrap();
    f.tasks.drain();
    let first = f.operation("profiles").0;
    f.reply(first, json!({"error":{"network":true}}));
    assert!(app.chooser().is_none() && app.locked());
    assert!(app.state.borrow().front["actions"][0][1] == "profiles");
    send(&app, "act", "profiles");
    f.tasks.drain();
    let retry = f.operation("profiles").0;
    f.reply(retry, json!({"ok":[{"id":"one","name":"Viewer","isChild":true,"hasPin":false}]}));
    assert!(app.account_lifetime().is_some_and(|live| live.ptr_eq(&login)));
    assert!(app.chooser().is_some() && app.locked());
    assert!(app.state.borrow().front["people"][0]["id"] == "one");
    send(&app, "act", "changeAccount");
    assert!(app.state.borrow().pad.active());
    no_home(&app);
}

fn home_card(app: &Entry) -> Value {
    let mut last = None;
    while let Some(event) = app.ui.take() {
        if let Effect::Page(kind, id, page) = event {
            if kind == "rails" && id == "home" { last = Some(page); }
        }
    }
    last.expect("expected Home")["rows"][0]["cards"][0].take()
}

#[test]
fn offline_home_retries_appearance_on_the_same_login_before_showing_episode_art() {
    let (_disk, mut f, app) = saved(false);
    f.saved.store.borrow_mut().set("silo-webos-device-id".into(), "synthetic-device".into());
    let browse = Browse::new(app.ui.clone());
    let show = || {
        app.on_show("rails");
        browse.on_show("rails");
        app.ui.begin_page("rails", "home");
        assert!(browse.show("rails", "home"));
    };
    let who = app.ui.session().unwrap();
    show();
    f.tasks.drain();
    let mut attempted = false;
    while let Some((id, work)) = f.io.take() {
        let Work::Fetch { url, .. } = work else { panic!("expected Home request") };
        attempted |= url.contains("keys=catalog.hide_unwatched_episode_images");
        f.io.deliver(id, Reply::Http(None));
    }
    f.tasks.drain();
    assert!(attempted && matches!(app.ui.take(), Some(Effect::Page(k, i, data))
        if k == "rails" && i == "home" && data["rows"] == json!([]) && data["empty"]["settings"] == true));

    show();
    f.tasks.drain();
    let mut appearance = None;
    while let Some((id, work)) = f.io.take() {
        let Work::Fetch { url, .. } = work else { panic!("expected Home retry") };
        if url.contains("keys=catalog.hide_unwatched_episode_images") {
            assert!(appearance.replace(id).is_none());
        } else if url.ends_with("/images/capabilities") {
            f.answer(id, 200, json!({}));
        } else if url.ends_with("/home/layout") {
            f.answer(id, 200, json!({"sections":[
                {"id":"cw","title":"Continue Watching","section_type":"continue_watching"}
            ]}));
        } else if url.ends_with("/home/sections/cw/items") {
            f.answer(id, 200, json!({"items":[{
                "content_id":"episode","type":"episode","title":"First","overview":"Story",
                "still_url":"/frame","still_is_episode_still":true,"series_backdrop_url":"/series"
            }]}));
        } else { panic!("unexpected Home request"); }
    }
    let hidden = home_card(&app);
    assert!(hidden["image"] == format!("{HOME}/series") && hidden["hero"]["overview"] == "");
    f.answer(appearance.expect("expected appearance retry"), 200, json!({"items":[
        {"key":"catalog.hide_unwatched_episode_images","value":false},
        {"key":"catalog.hide_unwatched_episode_overviews","value":false}
    ]}));
    let shown = home_card(&app);
    assert!(shown["image"] == format!("{HOME}/frame") && shown["hero"]["overview"] == "Story");
    assert!(shown["hero"]["backdrop"] == format!("{HOME}/series"));
    assert!(who.same_login(&app.ui.session().unwrap()) && f.io.take().is_none());
}
