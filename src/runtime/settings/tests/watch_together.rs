use super::*;
use crate::runtime::{client::fixture::as_loan, play::room_fixture, rooms};

const ROW: &str = "watch-together";
const KEY: &str = "silo-webos-watch-together";
const CANCEL: usize = 0;
const OFF: usize = 1;

fn general(app: &Rc<Settings>) -> Value {
    assert!(app.action("settingsAppearance", &[]));
    app.editor().unwrap().draw();
    page(app)
}

fn on(f: &Fixture) -> bool { rooms::enabled(&f.saved.store.borrow()) }
fn shown(doc: &Value) -> bool { rows(doc).any(|r| r["key"] == ROW) }
// A login the client refuses outright is offered nothing either.
fn offered(app: &Settings) -> bool { app.ui.session().is_ok_and(|who| rooms::offered(&app.ui, &who)) }

#[test]
fn watch_together_is_on_when_unset_and_says_it_is_for_this_tv() {
    let (f, app, _) = ready();
    let doc = general(&app);
    assert_eq!(row(&doc, ROW)["on"], true);
    assert_eq!(row(&doc, ROW)["label"], "Watch together · This device only");
    assert!(f.saved.store.borrow().get(KEY).is_none());
    assert!(offered(&app));
}

#[test]
fn turning_off_waits_for_yes_and_on_is_immediate_and_both_persist() {
    let (f, app, _) = ready();
    general(&app);
    ok(&app, ROW);
    assert!(on(&f));
    pick(&app, CANCEL);
    assert!(on(&f));
    ok(&app, ROW);
    assert!(app.action("settingsClose", &[]));
    assert!(on(&f));

    ok(&app, ROW);
    pick(&app, OFF);
    assert!(!on(&f));
    assert!(!offered(&app));
    assert_eq!(row(&page(&app), ROW)["on"], false);
    // A fresh editor, and another profile's sign-in, read the same choice.
    assert!(!rooms::enabled(&f.saved.store.borrow()));
    let reopened = Settings::new(app.ui.clone(), ready().2);
    app.ui.begin_level("settings", "", 1, false);
    reopened.on_show("settings");
    assert!(!rooms::offered(&reopened.ui, &reopened.ui.session().unwrap()));

    let (f, app, _) = ready();
    f.saved.store.borrow_mut().set(KEY.into(), "0".into());
    general(&app);
    ok(&app, ROW);
    assert!(on(&f));
    assert!(f.saved.store.borrow().get(KEY).is_none());
}

#[test]
fn only_a_checked_adult_can_see_or_use_the_switch() {
    // Child and unknown profiles have no adult grant for the visit.
    for child in [true, false] {
        let (f, app, _) = setup(child);
        app.show();
        let doc = general(&app);
        assert!(!shown(&doc));
        ok(&app, ROW);
        assert!(on(&f));
    }
    for change in ["temporary", "missing", "unknown"] {
        let mut profile = viewer();
        match change {
            "temporary" => profile = as_loan(profile),
            "missing" => profile["profileId"] = "".into(),
            _ => profile["profileIsChild"] = Value::Null,
        }
        let (f, app, _) = setup_with(Fixture::writable(profile));
        app.owner.replace(app.ui.session().ok());
        app.state.borrow_mut().adult = true;
        assert!(!offered(&app), "{change}");
        // Without an editor there is nothing to press at all.
        let Some(editor) = app.editor() else { continue };
        assert!(!editor.may_switch_rooms(&app.state.borrow()), "{change}");
        editor.run(Action::Local(ROW, false.into()));
        assert!(on(&f), "{change}");
    }
}

#[test]
fn losing_the_grant_or_the_viewer_while_asked_leaves_the_choice_alone() {
    let (f, app, _) = ready();
    general(&app);
    ok(&app, ROW);
    app.state.borrow_mut().adult = false;
    pick(&app, OFF);
    assert!(on(&f));

    let (f, app, _) = ready();
    general(&app);
    ok(&app, ROW);
    app.ui.forget();
    app.action("settingsPick", &[OFF.into()]);
    assert!(on(&f));
}

#[test]
fn a_room_menu_drawn_before_switching_off_cannot_enter_a_room() {
    for row in [0, 1] {
        let (ui, play, _) = room_fixture();
        ui.bind_room_player(&play);
        rooms::menu(&ui, json!({"Id":"m","Name":"Title","Type":"Movie"}), json!({}));
        let menu = ui.current_panel();
        assert_ne!(menu, 0);
        rooms::set_enabled(&mut ui.saved().store.borrow_mut(), false);
        ui.choose(menu, row);
        assert_eq!(ui.current_panel(), menu, "no connecting panel or keyboard");
        ui.close();
        rooms::menu(&ui, json!({"Id":"m","Name":"Title","Type":"Movie"}), json!({}));
        assert_eq!(ui.current_panel(), 0);
        rooms::set_enabled(&mut ui.saved().store.borrow_mut(), true);
    }
}

#[test]
fn the_question_offers_cancel_in_the_viewers_language() {
    for tag in ["en", "fr", "ro", "ar"] {
        let (mut f, app, _) = ready();
        app.ui.load_resolution(&app.ui.session().unwrap());
        f.tasks.drain();
        let (id, _) = f.fetch();
        f.answer(id, 200, json!({"items":[{"key":"ui.app_language","value":tag}]}));
        general(&app);
        ok(&app, ROW);
        let buttons = page(&app)["over"]["buttons"].clone();
        let word = crate::localize::Language::resolve_for_test(tag).word(crate::localize::Key::CommonCancel);
        assert_eq!(buttons[CANCEL]["label"], word, "{tag}");
        assert_eq!(word == "Cancel", tag == "en", "{tag}");
        // The first button still only closes the question.
        pick(&app, CANCEL);
        assert!(on(&f), "{tag}");
    }
}
