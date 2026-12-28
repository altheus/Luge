use super::*;

fn directory() -> Value {
    json!({"mine":"tv","moves":true,"groups":true,"launch":true,
        "devices":[
            {"id":"tv","name":"Display","leader":true,"paused":false,"position":72.25,"session":"playing","group":"pair"},
            {"id":"second","name":"Satellite","leader":false,"paused":true,"session":"follower","group":"pair"},
            {"id":"idle","name":"Ready","leader":false,"paused":false,"session":null,"position":null},
            {"id":"other","name":"Ready","leader":false,"paused":false}
        ],"saved":[{"id":"saved","name":"Family","members":["second","idle","sleeping"]}]})
}

fn sync(app: &Phone) {
    app.devices(&json!({"epoch":1,"id":2,"task":"request","route":"sync","body":{"revision":3}}));
}

#[test]
fn sync_uses_the_tv_lane_and_changes_the_menu_only_for_current_answers() {
    let (mut f, desk, app) = setup(false);
    desk.menu.replace(directory());
    sync(&app);
    f.tasks.drain();
    let Some((id, Work::Silo { poll, command, .. })) = f.io.take() else { panic!("expected sync") };
    assert!(poll && command["op"] == "deviceCall" && command["profile"]["id"] == "one"
        && command["route"] == "sync" && command["body"]["revision"] == 3);
    f.reply(id, json!({"ok":{"revision":4}}));
    let answer = desk.film_order("deviceAnswer").unwrap();
    assert!(answer["id"] == 2 && answer["epoch"] == 1 && answer["data"]["revision"] == 4 && answer["status"] == 200);
    assert!(app.ui.has_screens());
    assert!(matches!(app.ui.take(),Some(Effect::Action(name,_)) if name == "devicesChanged"));
    desk.menu.replace(Value::Null);
    sync(&app);
    f.tasks.drain();
    let id = f.operation("deviceCall").0;
    f.reply(id, json!({"error":{"status":403}}));
    let denied = desk.film_order("deviceAnswer").unwrap();
    assert!(denied["status"] == 403 && denied.get("data").is_none() && !app.ui.has_screens());
}

#[test]
fn a_new_epoch_discards_an_old_poll_even_when_the_same_viewer_returns() {
    let (mut f, desk, app) = setup(false);
    sync(&app);
    f.tasks.drain();
    let request = f.operation("deviceCall").0;
    app.ui.forget();
    app.forget();
    app.viewer_for();
    sync(&app);
    f.reply(request, json!({"ok":{"revision":1}}));
    assert!(desk.film_order("deviceAnswer").is_none() && f.io.take().is_none());
    assert!(desk.film_order("viewer").unwrap()["epoch"] == 2);
}

fn open(app: &Phone, file: &str, episode: Value) {
    app.devices(&json!({"epoch":1,"id":"command","task":"open",
        "start":{"item":"film","position":13.25,"episode":episode,
            "choices":{"fileId":file,"audioIndex":2},
            "remote":{"id":"command","attempt":"attempt","paused":true}}}));
}

#[test]
fn opening_rechecks_the_target_command_title_and_exact_file() {
    for case in ["right","profile","cancel","different","extra","large","leading-zero"] {
        let (mut f, desk, app) = setup(false);
        desk.accepts.set(case != "cancel");
        let file = match case { "large" => "9007199254740993", "leading-zero" => "017", _ => "17" };
        open(&app, file, Value::Null);
        f.tasks.drain();
        let id = f.operation("catalogItem").0;
        if case == "profile" { app.away(); }
        let content = if case == "different" { "wrong" } else { "film" };
        let kind = if case == "extra" { "extra" } else { "movie" };
        f.reply(id, json!({"ok":{"content_id":content,"type":kind}}));
        let starts = desk.starts.borrow();
        assert!(starts.len() == usize::from(case == "right"));
        if case == "right" {
            let play = &starts[0];
            assert!(play["start"]["seek"] == 13.25 && play["choices"]["fileId"] == 17
                && play["choices"]["audioIndex"] == 2 && play["remote"]["paused"] == true);
        } else if case != "profile" { assert!(desk.film_order("deviceFailed").is_some()); }
    }
}

#[test]
fn a_group_episode_change_cannot_cross_series_or_start_a_movie() {
    for (kind, series, ok) in [("movie","series",false),("episode","other",false),
        ("episode","",false),("episode","series",true)] {
        let (mut f, desk, app) = setup(false);
        desk.accepts.set(true);
        open(&app, "17", json!({"series":"series"}));
        f.tasks.drain();
        let id = f.operation("catalogItem").0;
        f.reply(id, json!({"ok":{"content_id":"film","series_id":series,"type":kind}}));
        assert!(desk.starts.borrow().is_empty() != ok);
    }
}

#[test]
fn menu_binds_original_target_and_source_even_if_screen_names_collide() {
    let (_f, desk, app) = setup(false);
    desk.menu.replace(directory());
    desk.accepts.set(true);
    assert!(app.action("openScreens", &[]));
    let root = panel(&app.ui);
    assert!(root["title"] == "Other Screens" && root["lines"][0]["label"] == "This TV");
    assert!(root["lines"][0]["under"] == "Playing · 1:12 · Group leader");
    choose(&app.ui, 0);
    let controls = app.ui.current_panel();
    choose(&app.ui, 0);
    app.ui.choose(controls, 1);
    let targets = panel(&app.ui);
    assert!(targets["lines"][0]["label"] == targets["lines"][1]["label"]);
    desk.menu.replace(Value::Null);
    choose(&app.ui, 1);
    assert!(desk.film_order("deviceOperation").unwrap() == json!({"do":"deviceOperation","epoch":1,
        "action":"move","source":"tv","session":"playing","targets":["other"]}));
}

#[test]
fn saved_groups_use_only_present_idle_members_and_stop_requires_confirmation() {
    let (_f, desk, app) = setup(false);
    desk.menu.replace(directory());
    desk.accepts.set(true);
    app.open_screens();
    choose(&app.ui, 0);
    choose(&app.ui, 2);
    let sent = desk.film_order("deviceOperation").unwrap();
    assert!(sent["action"] == "add" && sent["targets"] == json!(["idle"]));
    app.open_screens();
    choose(&app.ui, 0);
    choose(&app.ui, 8);
    assert!(app.ui.panel_is("Stop Everywhere?"));
    choose(&app.ui, 0);
    assert!(desk.film_order("deviceOperation").unwrap() == sent);
    choose(&app.ui, 8);
    choose(&app.ui, 1);
    assert!(desk.film_order("deviceOperation").unwrap()["action"] == "stop_all");
}

#[test]
fn group_selection_preserves_order_and_rejects_stale_viewer_operations() {
    let (_f, desk, app) = setup(false);
    desk.menu.replace(directory());
    desk.accepts.set(true);
    app.open_screens();
    choose(&app.ui, 3);
    choose(&app.ui, 3);
    choose(&app.ui, 0);
    let group = panel(&app.ui);
    assert!(group["lines"][0]["tick"] == 2 && group["lines"][4]["value"] == "2");
    choose(&app.ui, 4);
    let saved = desk.film_order("deviceOperation").unwrap();
    assert!(saved["name"] == "This TV + Ready" && saved["targets"] == json!(["tv","other"]));
    app.open_screens();
    choose(&app.ui, 2);
    app.away();
    choose(&app.ui, 1);
    assert!(desk.film_order("deviceOperation").unwrap() == saved);
}

#[test]
fn title_handoff_checks_panel_revision_single_file_and_track_before_dispatch() {
    for case in ["valid","abandoned","multipart","text-total","offline"] {
        let (mut f, desk, app) = setup(false);
        desk.menu.replace(directory());
        desk.accepts.set(true);
        assert!(app.ui.launch_line(&json!({"Type":"Series"})).is_none());
        let launch = app.ui.launch_line(&json!({"Id":"m","Type":"Movie","LibraryId":"3"})).unwrap();
        launch();
        choose(&app.ui, 0);
        f.tasks.drain();
        let (id, command) = f.operation("watch");
        assert!(command["library"] == "3");
        if case == "abandoned" { app.ui.panel_back(app.ui.current_panel()); }
        let total = match case { "multipart" => json!(2), "text-total" => json!("2"), _ => json!(1) };
        if case == "offline" { f.reply(id, json!({"error":{"network":true}})); }
        else { f.reply(id, json!({"ok":{"versions":[{"file_id":17,"resolution":"1080p",
            "effective_audio_track_index":0,"presentation_part_total":total}]}})); }
        let sent = desk.film_order("deviceOperation");
        if case == "valid" {
            let op = sent.unwrap();
            assert!(op["action"] == "launch" && op["file"] == "17" && op["audio"] == 0 && op["targets"] == json!(["idle"]));
        } else { assert!(sent.is_none()); }
    }
}

fn audio_change(f: &mut Fixture, app: &Phone, key: &str, failed: bool) {
    let who = app.ui.session().unwrap();
    let _done = app.ui.watches().write_audio(&app.ui, &who, key, None);
    f.tasks.drain();
    let (delete, _) = f.operation("clearSeriesAudio");
    if failed { f.reply(delete, json!({"error":{"status":503}})); }
}

#[test]
fn audio_review_phone_refusal_keeps_current_play_and_answers_the_phone() {
    for failed in [false, true] {
        let (mut f, desk, app) = setup(false);
        desk.install(f.client.session().unwrap());
        desk.ready.set(23);
        audio_change(&mut f, &app, "film", failed);
        app.wire(&json!({"do":"start","n":23,"contentId":"film"}));
        f.tasks.drain();
        let (id, _) = f.operation("catalogItem");
        f.reply(id, json!({"ok":{"content_id":"film","type":"movie"}}));
        assert!(desk.dropped.borrow().is_empty() && desk.playing().is_some());
        assert!(desk.starts.borrow().is_empty());
        assert_eq!(desk.last("failed").unwrap()["n"], 23);
    }
}

#[test]
fn audio_review_device_refusal_answers_without_replacing_playback() {
    for failed in [false, true] {
        let (mut f, desk, app) = setup(false);
        desk.install(f.client.session().unwrap());
        desk.accepts.set(true);
        audio_change(&mut f, &app, "s", failed);
        open(&app, "17", json!({"series":"s"}));
        f.tasks.drain();
        let (id, _) = f.operation("catalogItem");
        f.reply(id, json!({"ok":{"content_id":"film","type":"episode","series_id":"s"}}));
        assert!(desk.dropped.borrow().is_empty() && desk.playing().is_some());
        assert!(desk.starts.borrow().is_empty());
        assert_eq!(desk.film_order("deviceFailed").unwrap()["id"], "command");
    }
}

#[test]
fn audio_review_another_screen_cannot_receive_an_unsettled_track() {
    for failed in [false, true] {
        let (mut f, desk, app) = setup(false);
        desk.menu.replace(directory());
        desk.accepts.set(true);
        audio_change(&mut f, &app, "m", failed);
        let launch = app.ui.launch_line(&json!({"Id":"m","Type":"Movie"})).unwrap();
        launch();
        choose(&app.ui, 0);
        f.tasks.drain();
        if let Some((id, Work::Silo { command, .. })) = f.io.take() {
            assert_eq!(command["op"], "watch");
            f.reply(id, json!({"ok":{"content_id":"m","versions":[{"file_id":17,"resolution":"1080p",
                "effective_audio_track_index":4}]}}));
        }
        assert!(desk.film_order("deviceOperation").is_none());
        assert!(std::iter::from_fn(|| app.ui.take()).any(|effect|
            matches!(effect, Effect::Notice(words) if words.to_lowercase().contains("audio"))));
    }
}
