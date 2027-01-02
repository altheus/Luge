use super::*;
use crate::runtime::{account::child, client::fixture::{Fixture, viewer}};
use serde_json::json;

#[test]
fn revisiting_the_same_page_is_a_new_visit_but_only_forget_replaces_the_viewer() {
    let f = Fixture::new(viewer());
    let ui = Ui::fixture(&f);
    let viewer = ui.viewer();
    ui.begin_page("rails","home");
    let started = ui.visit();
    ui.begin_page("rails","home");
    assert_ne!(started, ui.visit());
    assert_eq!(viewer, ui.viewer());
    assert_eq!(ui.before(), ("rails".into(),"home".into()));
    ui.begin_page("film","a");
    ui.again();
    assert!(matches!(ui.take(),Some(Effect::Show(kind,id)) if kind == "film" && id == "a"));
    ui.forget();
    assert_ne!(viewer, ui.viewer());
    assert_eq!((ui.before(),ui.open()), (Page::default(),Page::default()));
    ui.again();
    assert!(matches!(ui.take(),Some(Effect::Forget)));
    assert!(ui.take().is_none());
}

#[test]
fn a_new_panel_cannot_receive_an_older_ok_or_back_and_callbacks_can_replace_it() {
    let f = Fixture::new(viewer());
    let ui = Ui::fixture(&f);
    let callback = ui.clone();
    let list = json!({"title":"List","resetFocus":true,"lines":[
        {"label":"Heading","heading":true},
        {"label":"Toggle","on":false,"more":true,"private":"local"},
        {"label":"Selected","on":true,"round":true}
    ]});
    let rev = ui.panel(list, move |n| {
        assert_eq!(n,1);
        callback.ask("Proceed?", "", "Continue", || panic!("stale choice"), "Stay", true);
    },None);
    let Some(Effect::Page(kind,id,data)) = ui.take() else { panic!("no panel") };
    assert!(kind == "panel" && id.is_empty() && data["reset"] == true && data["revision"] == rev);
    assert!(data["lines"][1].get("private").is_none());
    let drawn: crate::view::List = serde_json::from_value(data).unwrap();
    assert_eq!(drawn.at,-1);
    assert_eq!(drawn.lines.iter().map(|line| line.tick).collect::<Vec<_>>(),[0,1,2]);
    ui.choose(rev,0);
    ui.choose(rev,8);
    assert_eq!(ui.current_panel(), rev);
    ui.choose(rev,1);
    let newer = ui.current_panel();
    assert!(ui.panel_is("Proceed?") && newer != rev);
    assert!(matches!(ui.take(),Some(Effect::Page(_,_,panel)) if panel["at"] == 0));
    ui.choose(rev,1);
    ui.panel_back(rev);
    assert_eq!(ui.current_panel(),newer);
    ui.choose(newer,0);
    assert!(matches!(ui.take(), Some(Effect::Page(_,_,Value::Null))));
    assert!(ui.take().is_none());
    ui.choose(newer,1);
}

#[test]
fn changing_viewer_retires_panels_launches_and_cached_cards_before_any_more_input() {
    let f = Fixture::new(viewer());
    let ui = Ui::fixture(&f);
    let who = ui.session().unwrap();
    let old = ui.cards(&who).unwrap();
    assert!(Rc::ptr_eq(&old, &ui.cards(&ui.session().unwrap()).unwrap()));
    ui.set_profiles(&who, vec![json!({"id":"one"})]);
    assert!(ui.profiles_of(who.fields()).is_some());
    ui.ask("Leave?", "", "OK", || panic!("no longer valid"), "Cancel", true);
    let rev = ui.current_panel();
    ui.page("rails", "home", json!({}));
    ui.action("profile",vec!["one".into()]);
    ui.show("film","old");
    ui.youtube("old");
    ui.play(&who,json!({"Id":"movie"}),0.into(),json!({}));
    ui.phones_away();
    ui.drop_play();
    ui.forget();
    ui.choose(rev,1);
    ui.set_profiles(&who,vec![json!({"id":"late"})]);
    assert!(ui.profiles_of(who.fields()).is_none());
    assert!(ui.cards(&who).is_err());
    let current = ui.session().unwrap();
    assert!(!Rc::ptr_eq(&old,&ui.cards(&current).unwrap()));
    assert!(matches!(ui.take(),Some(Effect::PhonesAway)));
    assert!(matches!(ui.take(),Some(Effect::DropPlay)));
    assert!(matches!(ui.take(),Some(Effect::Page(kind,_,Value::Null)) if kind == "panel"));
    assert!(matches!(ui.take(),Some(Effect::Forget)));
    assert!(ui.take().is_none());
}

#[test]
fn a_loan_has_separate_assets_and_cannot_supply_household_metadata() {
    let f = Fixture::new(viewer());
    let ui = Ui::fixture(&f);
    let tv = ui.session().unwrap();
    let mut guest = viewer();
    guest["userId"] = "guest".into();
    let guest = ui.client().loan(crate::runtime::client::fixture::as_loan(guest), Rc::new(||{})).unwrap();
    let cards = ui.cards(&tv).unwrap();
    ui.set_profiles(&tv,vec![json!({"id":"mine"})]);
    let other = ui.cards(&guest).unwrap();
    assert!(!Rc::ptr_eq(&cards,&other));
    ui.set_profiles(&guest,vec![json!({"id":"guest"})]);
    assert!(ui.profiles_of(guest.fields()).is_none());
    assert!(ui.profiles_of(tv.fields()).unwrap()[0]["id"] == "mine");
    guest.end_loan();
    ui.end_loan(&guest);
    assert!(ui.cards(&guest).is_err());
    assert!(Rc::ptr_eq(&cards,&ui.cards(&tv).unwrap()));
}

#[test]
fn only_the_first_home_payload_failure_or_cancellation_releases_the_waiter() {
    for exit in ["data","failure","leave","forget"] {
        let mut f = Fixture::new(viewer());
        let ui = Ui::fixture(&f);
        let u = ui.clone();
        let done = f.launch(|_| async move { u.home().await });
        assert!(matches!(ui.take(), Some(Effect::Show(k,i)) if k == "rails" && i == "home"));
        ui.begin_page("rails","home");
        ui.page("bar","",json!({}));
        ui.page("rails","other",json!({}));
        f.tasks.drain();
        assert!(done.pending());
        match exit {
            "data" => ui.page("rails","home",json!({})),
            "failure" => ui.failed("rails","home","Try again."),
            "leave" => ui.begin_page("grid","search"),
            _ => ui.forget(),
        }
        f.tasks.drain();
        done.take();
    }
}

#[test]
fn old_resolution_cannot_override_a_new_load_or_cross_viewers() {
    let mut f = Fixture::new(viewer());
    let ui = Ui::fixture(&f);
    let who = ui.session().unwrap();
    ui.load_resolution(&who);
    f.tasks.drain();
    let first = f.fetch().0;
    ui.load_resolution(&who);
    f.tasks.drain();
    let second = f.fetch().0;
    let settings = |value:&str| json!({"items":[{"key":"playback.preferred_quality","value":value}]});
    f.answer(second,200,settings("1080p"));
    f.answer(first,200,settings("720p"));
    assert_eq!(ui.resolution(),1080);
    ui.load_resolution(&who);
    f.tasks.drain();
    let last = f.fetch().0;
    ui.forget();
    f.answer(last,200,settings("480p"));
    assert_eq!(ui.resolution(),2160);
}

#[test]
fn pin_derivation_returns_to_the_original_core_request_once() {
    let mut f = Fixture::new(viewer());
    let ui = Ui::fixture(&f);
    let folder = std::env::temp_dir().join(format!("pin-ui-{}", std::process::id()));
    std::fs::create_dir(&folder).unwrap();
    let path = folder.join("prefs");
    f.saved.store.replace(crate::store::Store::open(vec![path.clone()]));
    let work = child::begin_set(&f.saved.store.borrow(),"2468").unwrap();
    let job = f.launch(|_| async move { ui.pin(work).await });
    let Some((id, Work::Pin(work))) = f.io.take() else { panic!("missing derivation") };
    assert!(!child::pin_set(&f.saved.store.borrow()));
    f.io.deliver(id,Reply::Pin(Rc::new(work.run())));
    f.tasks.drain();
    job.take().finish_set(&mut f.saved.store.borrow_mut()).unwrap();
    assert!(child::pin_set(&f.saved.store.borrow()));
    assert!(child::pin_set(&crate::store::Store::open(vec![path])));
    std::fs::remove_dir_all(folder).unwrap();
}

fn video(ui: &Ui, who: &Session) -> (bool, bool) {
    let values = ui.video_settings(who);
    (values.hdr, values.dolby_vision)
}

fn load_video(ui: &Ui, who: &Session, f: &mut Fixture) -> u64 {
    ui.load_resolution(who);
    f.tasks.drain();
    f.fetch().0
}

#[test]
fn video_start_reads_quality_and_both_switches_together_without_device_mirrors() {
    let mut f = Fixture::new(viewer());
    let ui = Ui::fixture(&f);
    let who = ui.session().unwrap();
    ui.client().device_id().unwrap();
    let before = f.saved.store.borrow().keys();
    assert_eq!(video(&ui, &who), (true, true));
    ui.load_resolution(&who);
    f.tasks.drain();
    let (id, work) = f.fetch();
    assert!(matches!(work, Work::Fetch { method:"GET", url, heads, .. }
        if url.ends_with("/settings/values/effective?keys=playback.preferred_quality&keys=player.hdr_enabled&keys=player.dolby_vision_enabled&keys=ui.card_presentation&keys=ui.app_language")
        && heads.contains("x-profile-id: one") && heads.contains("x-silo-client-family: tv")));
    f.answer(id, 200, json!({"items":[
        {"key":"playback.preferred_quality","value":"1080p"},
        {"key":"player.hdr_enabled","value":false},
        {"key":"player.dolby_vision_enabled","value":false}
    ]}));
    assert_eq!(video(&ui, &who), (false, false));
    assert_eq!(ui.resolution(), 1080);
    ui.accept_video_settings(&who, &json!({"player.hdr_enabled":true}));
    assert_eq!(video(&ui, &who), (true, false));
    assert!(f.io.take().is_none() && f.saved.store.borrow().keys() == before);
}

#[test]
fn video_confirmation_before_or_during_start_keeps_the_other_switch_and_quality() {
    for early in [true, false] {
        let mut f = Fixture::new(viewer());
        let ui = Ui::fixture(&f);
        let who = ui.session().unwrap();
        let confirm = || ui.accept_video_settings(&who, &json!({"player.dolby_vision_enabled":true}));
        if early { confirm(); }
        let id = load_video(&ui, &who, &mut f);
        if !early { confirm(); }
        f.answer(id, 200, json!({"items":[
            {"key":"player.hdr_enabled","value":false},
            {"key":"player.dolby_vision_enabled","value":false},
            {"key":"playback.preferred_quality","value":"720p"}
        ]}));
        assert_eq!(video(&ui, &who), (false, true));
        assert_eq!(ui.resolution(), 720);
        ui.accept_video_settings(&who, &json!({"player.dolby_vision_enabled":false}));
        let refresh = load_video(&ui, &who, &mut f);
        assert_eq!(ui.resolution(), 720);
        f.answer(refresh, 200, json!({"items":[
            {"key":"player.hdr_enabled","value":true},
            {"key":"player.dolby_vision_enabled","value":true},
            {"key":"playback.preferred_quality","value":"auto"}
        ]}));
        assert_eq!(video(&ui, &who), (false, false));
        assert_eq!(ui.resolution(), 2160);
    }
}

#[test]
fn video_partial_and_failed_reads_preserve_confirmed_values_and_quality() {
    let mut f = Fixture::new(viewer());
    let ui = Ui::fixture(&f);
    let who = ui.session().unwrap();
    let id = load_video(&ui, &who, &mut f);
    f.answer(id, 200, json!({"items":[
        {"key":"playback.preferred_quality","value":"480p"},
        {"key":"player.dolby_vision_enabled","value":false},
        {"key":"player.hdr_enabled","value":"false"}
    ]}));
    assert_eq!(video(&ui, &who), (true, false));
    ui.accept_video_settings(&who, &json!({"player.hdr_enabled":0,"player.dolby_vision_enabled":null}));
    ui.accept_video_settings(&who, &json!({"player.dolby_vision_enabled":{"value":true}}));
    ui.accept_video_settings(&who, &Value::Null);
    for (status, data) in [
        (503, json!({})), (200, json!({"items":{}})), (200, json!({"items":[]})),
        (200, json!({"items":[{"key":"playback.preferred_quality","value":"invalid"}]})),
        (200, json!({"items":[{"key":"playback.preferred_quality","value":false}]})),
    ] {
        let read = load_video(&ui, &who, &mut f);
        f.answer(read, status, data);
        assert_eq!(video(&ui, &who), (true, false));
        assert_eq!(ui.resolution(), 480);
    }
}

#[test]
fn video_loan_and_missing_profile_cannot_load_or_change_saved_choices() {
    let mut f = Fixture::new(viewer());
    let ui = Ui::fixture(&f);
    let who = ui.session().unwrap();
    ui.accept_video_settings(&who, &json!({"player.hdr_enabled":false}));
    let guest = ui.client().loan(crate::runtime::client::fixture::as_loan(viewer()), Rc::new(||{})).unwrap();
    ui.load_resolution(&guest);
    ui.accept_video_settings(&guest, &json!({"player.dolby_vision_enabled":false}));
    assert_eq!(video(&ui, &guest), (true, true));
    assert_eq!(video(&ui, &who), (false, true));
    guest.end_loan();
    ui.end_loan(&guest);
    ui.forget();
    let mut account = viewer();
    account.as_object_mut().unwrap().remove("profileId");
    account.as_object_mut().unwrap().remove("profileToken");
    f.replace(account);
    let account = ui.session().unwrap();
    ui.load_resolution(&account);
    ui.accept_video_settings(&account, &json!({"player.hdr_enabled":false}));
    f.tasks.drain();
    assert_eq!(video(&ui, &account), (true, true));
    assert!(f.io.take().is_none());
}

#[test]
fn video_switch_and_reselection_reject_old_reads_and_acknowledgements() {
    for (field, value) in [("serverUrl","https://other.test"), ("userId","other"), ("profileId","two")] {
        let mut f = Fixture::new(viewer());
        let ui = Ui::fixture(&f);
        let who = ui.session().unwrap();
        ui.accept_video_settings(&who, &json!({"player.hdr_enabled":false}));
        let stale = load_video(&ui, &who, &mut f);
        let mut next = viewer();
        next[field] = value.into();
        f.replace(next);
        let other = ui.session().unwrap();
        assert_eq!(video(&ui, &other), (true, true));
        ui.accept_video_settings(&other, &json!({"player.dolby_vision_enabled":false}));
        ui.accept_video_settings(&who, &json!({"player.hdr_enabled":false}));
        assert_eq!(video(&ui, &other), (true, false));
        assert_eq!(video(&ui, &who), (true, true));
        ui.forget();
        f.replace(viewer());
        let current = ui.session().unwrap();
        let fresh = load_video(&ui, &current, &mut f);
        f.answer(stale, 200, json!({"items":[
            {"key":"player.dolby_vision_enabled","value":false},
            {"key":"playback.preferred_quality","value":"480p"}
        ]}));
        ui.accept_video_settings(&who, &json!({"player.hdr_enabled":false}));
        assert_eq!(video(&ui, &current), (true, true));
        assert_eq!(ui.resolution(), 2160);
        f.answer(fresh, 200, json!({"items":[{"key":"player.hdr_enabled","value":false}]}));
        assert_eq!(video(&ui, &current), (false, true));
    }
}

#[test]
fn video_reauthentication_keeps_confirmations_but_retires_the_pending_grant() {
    for (field, value) in [("profileIsChild",json!(true)), ("profileToken",json!("new-proof"))] {
        let mut f = Fixture::new(viewer());
        let ui = Ui::fixture(&f);
        let who = ui.session().unwrap();
        let first = load_video(&ui, &who, &mut f);
        f.answer(first, 200, json!({"items":[{"key":"playback.preferred_quality","value":"1080p"}]}));
        ui.accept_video_settings(&who, &json!({"player.hdr_enabled":false}));
        let stale = load_video(&ui, &who, &mut f);
        let mut changed = viewer();
        changed[field] = value;
        f.replace(changed);
        let current = ui.session().unwrap();
        ui.complete_resolution(&current);
        f.tasks.drain();
        let live = f.fetch().0;
        ui.accept_video_settings(&who, &json!({"player.hdr_enabled":true}));
        f.answer(stale, 200, json!({"items":[
            {"key":"player.dolby_vision_enabled","value":false},
            {"key":"playback.preferred_quality","value":"480p"}
        ]}));
        assert_eq!(video(&ui, &current), (false, true));
        assert_eq!(ui.resolution(), 1080);
        f.answer(live, 200, json!({"items":[{"key":"playback.preferred_quality","value":"720p"}]}));
        assert_eq!(ui.resolution(), 720);
        ui.complete_resolution(&current);
        f.tasks.drain();
        assert!(f.io.take().is_none());
    }
}

#[test]
fn video_renewal_keeps_the_read_live_but_an_older_load_cannot_fill_a_missing_switch() {
    let mut f = Fixture::new(viewer());
    let ui = Ui::fixture(&f);
    let who = ui.session().unwrap();
    let stale = load_video(&ui, &who, &mut f);
    let older = load_video(&ui, &who, &mut f);
    let read = load_video(&ui, &who, &mut f);
    f.answer(stale, 401, Value::Null);
    assert!(f.io.take().is_none());
    f.answer(read, 401, Value::Null);
    let renew = f.operation("renew").0;
    ui.accept_video_settings(&who, &json!({"player.hdr_enabled":false}));
    f.reply(renew, json!({"ok":{"accessToken":"renewed","refreshToken":"replacement"}}));
    let retry = f.fetch().0;
    f.answer(older, 200, json!({"items":[{"key":"player.dolby_vision_enabled","value":false}]}));
    let current = ui.session().unwrap();
    assert_eq!(video(&ui, &current), (false, true));
    f.answer(retry, 200, json!({"items":[
        {"key":"player.hdr_enabled","value":true},
        {"key":"player.dolby_vision_enabled","value":false},
        {"key":"playback.preferred_quality","value":"1080p"}
    ]}));
    assert_eq!(video(&ui, &current), (false, false));
    assert_eq!(ui.resolution(), 1080);
}

#[test]
fn video_same_profile_reinstalled_grant_preserves_only_acknowledged_values() {
    let mut f = Fixture::writable(viewer());
    let ui = Ui::fixture(&f);
    let old = ui.session().unwrap();
    ui.accept_video_settings(&old, &json!({"player.hdr_enabled":false}));
    let stale = load_video(&ui, &old, &mut f);
    let saved = f.saved.active().unwrap();
    f.saved.edit(|reg, store| reg.save_session(store, &saved, true, true, 200)).unwrap();
    let live = ui.session().unwrap();
    assert!(!live.same_login(&old));
    ui.accept_video_settings(&old, &json!({"player.hdr_enabled":true}));
    f.answer(stale, 200, json!({"items":[{"key":"player.dolby_vision_enabled","value":false}]}));
    assert_eq!(video(&ui, &live), (false, true));
    ui.forget();
    assert_eq!(video(&ui, &ui.session().unwrap()), (true, true));
}

#[test]
fn video_old_read_stays_retired_when_the_original_proof_becomes_current_again() {
    let mut f = Fixture::new(viewer());
    let ui = Ui::fixture(&f);
    let who = ui.session().unwrap();
    let stale = load_video(&ui, &who, &mut f);
    let mut changed = viewer();
    changed["profileToken"] = "new-proof".into();
    f.replace(changed);
    let current = ui.session().unwrap();
    ui.accept_video_settings(&current, &json!({"player.hdr_enabled":false}));
    f.replace(viewer());
    let live = ui.session().unwrap();
    assert!(ui.client().check(&who).is_ok());
    f.answer(stale, 200, json!({"items":[
        {"key":"playback.preferred_quality","value":"480p"},
        {"key":"player.dolby_vision_enabled","value":false}
    ]}));
    assert_eq!(video(&ui, &live), (false, true));
    assert_eq!(ui.resolution(), 2160);
}

#[test]
fn playback_quality_is_private_to_the_live_saved_viewer() {
    let mut f = Fixture::new(viewer());
    let ui = Ui::fixture(&f);
    let host = ui.session().unwrap();
    let read = load_video(&ui, &host, &mut f);
    f.answer(read, 200, json!({"items":[{"key":"playback.preferred_quality","value":"480p"}]}));
    let loan = ui.client().loan(crate::runtime::client::fixture::as_loan(viewer()), Rc::new(||{})).unwrap();
    assert_eq!(ui.resolution_for(&host), 480);
    assert_eq!(ui.resolution_for(&loan), 2160);
    ui.accept_quality(&loan, &json!("720p"));
    assert_eq!(ui.resolution_for(&host), 480);
    loan.end_loan();
    ui.end_loan(&loan);
    ui.forget();
    let current = ui.session().unwrap();
    ui.accept_quality(&current, &json!("1080p"));
    ui.accept_quality(&host, &json!("480p"));
    assert_eq!(ui.resolution_for(&host), 2160);
    assert_eq!(ui.resolution_for(&current), 1080);
    assert!(f.io.take().is_none());
}

#[test]
fn playback_confirmed_quality_wins_without_discarding_the_late_video_switches() {
    let mut f = Fixture::new(viewer());
    let ui = Ui::fixture(&f);
    let who = ui.session().unwrap();
    let read = load_video(&ui, &who, &mut f);
    ui.accept_quality(&who, &json!("720p"));
    assert_eq!(ui.resolution(), 720);
    f.answer(read, 200, json!({"items":[
        {"key":"playback.preferred_quality","value":"2160p"},
        {"key":"player.hdr_enabled","value":false},
        {"key":"player.dolby_vision_enabled","value":false}
    ]}));
    assert_eq!(ui.resolution(), 720);
    assert_eq!(video(&ui, &who), (false, false));
    let failed = load_video(&ui, &who, &mut f);
    f.answer(failed, 503, json!({}));
    ui.accept_quality(&who, &json!("480p"));
    for invalid in [Value::Null, json!(720), json!("not-720p"), json!({"value":"720p"})] {
        ui.accept_quality(&who, &invalid);
    }
    assert_eq!(ui.resolution(), 480);
    let next = load_video(&ui, &who, &mut f);
    f.answer(next, 200, json!({"items":[{"key":"playback.preferred_quality","value":"auto"}]}));
    assert_eq!(ui.resolution(), 2160);
}

#[test]
fn playback_loaded_notifies_after_commit_only_for_a_current_successful_read() {
    let mut f = Fixture::new(viewer());
    let ui = Rc::new(Ui::fixture(&f));
    let who = ui.session().unwrap();
    let notified = Rc::new(Cell::new(0));
    let calls = notified.clone();
    let weak = Rc::downgrade(&ui);
    ui.bind_playback_loaded(move |live| {
        let ui = weak.upgrade().unwrap();
        assert_eq!(video(&ui, live), (false, true));
        assert_eq!(ui.resolution(), 1080);
        calls.set(calls.get() + 1);
        ui.bind_playback_loaded(|_| panic!("unexpected second notification"));
    });
    let old = load_video(&ui, &who, &mut f);
    let failed = load_video(&ui, &who, &mut f);
    let settings = json!({"items":[
        {"key":"playback.preferred_quality","value":"1080p"},
        {"key":"player.hdr_enabled","value":false}
    ]});
    f.answer(old, 200, settings.clone());
    f.answer(failed, 503, json!({}));
    let malformed = load_video(&ui, &who, &mut f);
    f.answer(malformed, 200, json!({"items":"invalid"}));
    ui.accept_quality(&who, &json!("720p"));
    ui.accept_video_settings(&who, &json!({"player.dolby_vision_enabled":true}));
    assert_eq!(notified.get(), 0);
    let current = load_video(&ui, &who, &mut f);
    f.answer(current, 200, settings.clone());
    assert_eq!(notified.get(), 1);
    let retired = load_video(&ui, &who, &mut f);
    ui.forget();
    f.answer(retired, 200, settings);
}

#[test]
fn language_and_video_are_read_together_without_saving_or_changing_media_choices() {
    let mut f = Fixture::new(viewer());
    let ui = Ui::fixture(&f);
    let who = ui.session().unwrap();
    ui.client().device_id().unwrap();
    let before = f.saved.store.borrow().keys();
    ui.load_resolution(&who);
    f.tasks.drain();
    let (id, work) = f.fetch();
    assert!(matches!(work, Work::Fetch {method:"GET", url, heads,..}
        if url.ends_with("&keys=ui.app_language")
        && !url.contains("audio_language") && !url.contains("metadata")
        && heads.contains("x-profile-id: one") && heads.contains("x-silo-client-family: tv")));
    f.answer(id, 200, json!({"items":[
        {"key":"ui.app_language","value":"pt-PT"},
        {"key":"playback.preferred_quality","value":"720p"},
        {"key":"player.dolby_vision_enabled","value":false}
    ]}));
    assert_eq!(video(&ui, &who), (true, false));
    assert_eq!(ui.resolution(), 720);
    assert!(f.saved.store.borrow().keys() == before && f.io.take().is_none());
}

#[test]
fn language_on_an_older_contract_still_loads_all_three_video_choices() {
    let mut f = Fixture::new(viewer());
    let ui = Ui::fixture(&f);
    let who = ui.session().unwrap();
    let id = load_video(&ui, &who, &mut f);
    f.answer(id, 422, json!({}));
    let (next, work) = f.fetch();
    assert!(matches!(work, Work::Fetch {method:"GET", url,..} if url.ends_with(
        "/settings/values/effective?keys=playback.preferred_quality&keys=player.hdr_enabled&keys=player.dolby_vision_enabled"
    )));
    f.answer(next, 200, json!({"items":[
        {"key":"playback.preferred_quality","value":"1080p"},
        {"key":"player.hdr_enabled","value":false},
        {"key":"player.dolby_vision_enabled","value":false}
    ]}));
    assert_eq!(video(&ui,&who), (false,false));
    assert_eq!(ui.resolution(), 1080);
    for _ in 0..2 {
        let id = f.fetch().0;
        f.answer(id, 422, json!({}));
    }
    assert!(f.io.take().is_none());
}

#[test]
fn a_rejected_optional_key_keeps_the_other_optional_setting() {
    for rejected in ["ui.card_presentation","ui.app_language"] {
        for code in [400, 422] {
            let mut f = Fixture::new(viewer());
            let ui = Ui::fixture(&f);
            let who = ui.session().unwrap();
            let id = load_video(&ui, &who, &mut f);
            f.answer(id, code, json!({}));
            let id = f.fetch().0;
            f.answer(id, 200, json!({"items":[{"key":"player.hdr_enabled","value":false}]}));
            assert!(!video(&ui,&who).0, "video choices apply before the optional reads");
            let mut read = vec![];
            while let Some((id, Work::Fetch {method:"GET", url, ..})) = f.io.take() {
                let key = url.split_once("effective?keys=").unwrap().1.to_owned();
                if key == rejected { f.answer(id, code, json!({})); }
                else {
                    let value = if key == "ui.app_language" { json!("de") } else { json!({"poster_size":"large"}) };
                    f.answer(id, 200, json!({"items":[{"key":key,"value":value,"source":"profile_family"}]}));
                }
                read.push(key);
            }
            assert_eq!(read, ["ui.card_presentation","ui.app_language"]);
            assert_eq!(ui.0.language.get().map(|l| l.tag()),
                (rejected != "ui.app_language").then_some("de"), "{rejected} {code}");
            let size = if rejected == "ui.card_presentation" { crate::view::PosterSize::Standard }
                else { crate::view::PosterSize::Large };
            assert!(ui.cards(&who).unwrap().borrow().poster_size == size, "{rejected} {code}");
        }
    }
}

#[test]
fn a_failed_language_read_on_its_own_keeps_the_current_language() {
    let mut f = Fixture::new(viewer());
    let ui = Ui::fixture(&f);
    let who = ui.session().unwrap();
    let id = load_video(&ui, &who, &mut f);
    f.answer(id, 200, json!({"items":[{"key":"ui.app_language","value":"de"}]}));
    let id = load_video(&ui, &who, &mut f);
    f.answer(id, 422, json!({}));
    for code in [200, 422, 503] {
        let id = f.fetch().0;
        f.answer(id, code, json!({"items":[]}));
    }
    assert!(f.io.take().is_none());
    assert_eq!(ui.0.language.get().map(|l| l.tag()), Some("de"));
}

#[test]
fn language_changes_follow_the_current_viewer_and_ignore_late_replies() {
    let mut f = Fixture::new(viewer());
    let ui = Ui::fixture(&f);
    let who = ui.session().unwrap();
    let stale = load_video(&ui, &who, &mut f);
    let active = load_video(&ui, &who, &mut f);
    let body = |tag: Value| json!({"items":[{"key":"ui.app_language","value":tag}]});
    f.answer(active, 200, body(json!("de-DE")));
    assert!(matches!(ui.take(),Some(Effect::Language(Some(language))) if language.tag() == "de"));
    f.answer(stale, 200, body(json!("es")));
    assert!(ui.take().is_none());
    let current = load_video(&ui, &who, &mut f);
    f.answer(current, 200, body(Value::Null));
    assert!(matches!(ui.take(),Some(Effect::Language(None))));
    let now = load_video(&ui, &who, &mut f);
    f.answer(now, 200, body(json!("fr")));
    let last = load_video(&ui, &who, &mut f);
    ui.forget();
    f.replace(viewer());
    f.answer(last, 200, body(json!("es")));
    while let Some(event) = ui.take() {
        assert!(!matches!(event,Effect::Language(Some(_))));
    }
    assert!(ui.0.language.get().is_none());
}

#[test]
fn permission_errors_do_not_retry_another_projection() {
    for code in [403, 429, 500] {
        let mut f = Fixture::new(viewer());
        let ui = Ui::fixture(&f);
        let id = load_video(&ui, &ui.session().unwrap(), &mut f);
        f.answer(id, code, json!({}));
        assert!(f.io.take().is_none());
        assert!(ui.0.language.get().is_none());
    }
}
