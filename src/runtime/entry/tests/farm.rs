use super::*;

const OLD: &str = "/api/v2/profile-avatars/farm-hen.old.png?exp=1&sig=old";
const RENEWED: &str = "/api/v2/profile-avatars/farm-hen.old.png?exp=4102444800&sig=renewed";
const NEW: &str = "/api/v2/profile-avatars/farm-hen.new.png?exp=4102444800&sig=new";
const COW: &str = "/api/v2/profile-avatars/farm-cow.one.png?exp=4102444800&sig=cow";

fn catalog(hen: &str) -> Value {
    json!({"ok":{"categories":[{"id":"animals","label":"Animals","presets":[
        {"id":"farm-hen","label":"Hen","image_url":hen},
        {"id":"farm-cow","label":"Cow","image_url":COW}
    ]}]}})
}

fn edit(f: &mut Fixture, app: &Entry, picture: &str, hen: &str) {
    chooser(app, f, false);
    send(app,"act","manageProfiles");
    send(app,"profile","one");
    f.tasks.drain();
    let libraries = f.operation("assignableLibraries").0;
    let profiles = f.operation("editableProfiles").0;
    f.reply(libraries, json!({"ok":[]}));
    f.reply(profiles, json!({"ok":{"farmAvatarsSupported":true,"profiles":[{
        "id":"one","name":"Viewer","avatarEmoji":"preset:farm-hen","avatarUrl":picture,
        "isChild":false,"hasPin":false,"libraryRestrictionsEnabled":false,
        "allowedLibraryIds":[],"requestsAllowed":false
    }]}}));
    let initial = f.operation("avatarCatalog").0;
    f.reply(initial, catalog(hen));
    assert!(app.ui.panel_is("Edit Profile") && f.io.take().is_none());
}

fn open(f: &mut Fixture, app: &Entry) {
    app.ui.choose(app.ui.current_panel(), 1);
    f.tasks.drain();
}

#[test]
fn farm_preview_reuses_only_a_current_matching_link_for_an_expired_profile_picture() {
    for (profile, expected) in [(OLD, NEW), (RENEWED, RENEWED)] {
        let (_disk, mut f, app) = saved(false);
        edit(&mut f, &app, profile, NEW);
        assert!(app.state.borrow().front["people"][0]["image"] == format!("{HOME}{expected}"));
        open(&mut f, &app);
        assert!(f.io.take().is_none());
        assert!(app.state.borrow().front["people"][0]["image"] == format!("{HOME}{NEW}"));
    }
}

#[test]
fn farm_expired_picker_rereads_once_and_keeps_order_selection_and_account_scope() {
    let (_disk, mut f, app) = saved(false);
    edit(&mut f, &app, OLD, OLD);
    open(&mut f, &app);
    let (read, command) = f.operation("avatarCatalog");
    assert!(command["access"] == "initial" && command.get("profile").is_none() && command.get("manager").is_none());
    let mut reply = catalog(NEW);
    reply["ok"]["categories"][0]["presets"].as_array_mut().unwrap().reverse();
    f.reply(read, reply);
    let page = app.state.borrow().front.clone();
    assert!(page["people"][0]["id"] == "preset:farm-hen" && page["people"][0]["image"] == format!("{HOME}{NEW}"));
    assert!(page["people"][1]["image"] == format!("{HOME}{COW}"));
    send(&app, "profile", "preset:farm-hen");
    assert!(app.state.borrow().front["people"][0]["image"] == format!("{HOME}{NEW}"));
    open(&mut f, &app);
    assert!(f.io.take().is_none());
}

#[test]
fn farm_new_expiry_alone_can_update_a_retained_tile_without_changing_the_profile() {
    let (_disk, mut f, app) = saved(false);
    edit(&mut f, &app, NEW, OLD);
    open(&mut f, &app);
    let read = f.operation("avatarCatalog").0;
    f.reply(read, catalog(RENEWED));
    assert!(app.state.borrow().front["people"][0]["image"] == format!("{HOME}{RENEWED}"));
    send(&app, "act", "avatarBack");
    assert!(app.state.borrow().front["people"][0]["image"] == format!("{HOME}{NEW}"));
    assert!(app.ui.panel_is("Edit Profile") && f.io.take().is_none());
}

#[test]
fn farm_unusable_reread_keeps_cached_fallback_without_retry_or_cross_origin_fetch() {
    for reply in [json!({"error":{"network":true}}), catalog(OLD), catalog(COW),
                  catalog(&format!("https://other.test{NEW}"))] {
        let (_disk, mut f, app) = saved(false);
        edit(&mut f, &app, OLD, OLD);
        open(&mut f, &app);
        let read = f.operation("avatarCatalog").0;
        f.reply(read, reply);
        let page = app.state.borrow().front.clone();
        let tile = &page["people"][0];
        assert!(tile["image"] == format!("{HOME}{OLD}") && tile["initial"] == "H");
        assert!(f.io.take().is_none());
        send(&app, "profile", "preset:farm-hen");
        f.tasks.drain();
        assert!(app.ui.panel_is("Edit Profile") && f.io.take().is_none());
        assert!(app.state.borrow().front["people"][0]["image"] == format!("{HOME}{OLD}"));
    }
}

#[test]
fn farm_late_catalog_cannot_replace_the_editor_after_back_reauthentication_or_server_switch() {
    for action in ["back", "reauthenticate", "switch"] {
        let (_disk, mut f, app) = saved(false);
        edit(&mut f, &app, OLD, OLD);
        open(&mut f, &app);
        let read = f.operation("avatarCatalog").0;
        if action == "back" {
            send(&app, "startBack", "");
            assert!(app.ui.panel_is("Edit Profile"));
        } else if action == "switch" {
            away(&f, true);
            f.saved.edit(|r,s| r.activate(s, "second", 1)).unwrap();
        } else {
            let same = f.saved.active().unwrap();
            f.saved.edit(|r,s| r.save_session(s,&same,true,true,200)).unwrap();
        }
        let revision = app.state.borrow().revision;
        f.reply(read, catalog(NEW));
        assert!(app.state.borrow().revision == revision && f.io.take().is_none());
    }
}

#[test]
fn farm_tile_expiring_while_picker_is_open_renews_once_and_keeps_the_selection() {
    const AGED: &str = "/api/v2/profile-avatars/farm-cow.one.png?exp=101&sig=aged";
    const FRESH: &str = "/api/v2/profile-avatars/farm-cow.two.png?exp=4102444800&sig=fresh";
    let mut renewed = catalog(NEW);
    renewed["ok"]["categories"][0]["presets"][1]["image_url"] = json!(FRESH);
    for (reply, expected) in [(renewed, FRESH), (json!({"error":{"network":true}}), AGED)] {
        let (_disk, mut f, app) = saved(false);
        edit(&mut f, &app, NEW, NEW);
        open(&mut f, &app);
        assert!(app.state.borrow().front["people"][1]["image"] == format!("{HOME}{COW}"));
        assert!(f.io.take().is_none());

        // The picker opened at second 100, before the retained link expired.
        // Select a different preset from the one already on the profile.
        app.age_avatar_tile("farm-cow", AGED, 100);
        send(&app, "profile", "preset:farm-cow");
        f.tasks.drain();
        let read = f.operation("avatarCatalog").0;
        assert!(app.state.borrow().front["kind"] == "wait" && f.io.take().is_none());
        f.reply(read, reply);
        assert!(app.ui.panel_is("Edit Profile") && f.io.take().is_none());
        assert!(app.state.borrow().front["people"][0]["image"] == format!("{HOME}{expected}"));
    }
}

const AGED_HEN: &str = "/api/v2/profile-avatars/farm-hen.new.png?exp=101&sig=aged";

fn finish_aged_edit(f: &mut Fixture, app: &Entry, index: usize, input: &str) -> u64 {
    app.ui.choose(app.ui.current_panel(), index);
    // Both links were valid when typing began. Age the two copies separately.
    app.age_avatar_preview(OLD, AGED_HEN);
    send(app, "typed", input);
    f.tasks.drain();
    let (read, command) = f.operation("avatarCatalog");
    assert!(command["access"] == "initial" && command.get("manager").is_none() && command.get("profile").is_none());
    assert!(app.state.borrow().front["kind"] == "wait" && f.io.take().is_none());
    read
}

fn check_update(f: &mut Fixture, app: &Entry, fields: Value) {
    assert!(app.ui.panel_is("Edit Profile"));
    app.ui.choose(app.ui.current_panel(), 6);
    f.tasks.drain();
    let (save, command) = f.operation("updateProfile");
    assert!(command["id"] == "one" && command["fields"] == fields);
    f.reply(save, json!({"error":{"status":409}}));
    assert!(f.io.take().is_none());
}

#[test]
fn farm_name_edit_renews_a_stale_preview_and_cancel_keeps_the_edited_name() {
    let (_disk, mut f, app) = saved(false);
    edit(&mut f, &app, NEW, NEW);
    let read = finish_aged_edit(&mut f, &app, 0, "Renamed");
    f.reply(read, catalog(RENEWED));
    assert!(app.ui.panel_is("Edit Profile") && f.io.take().is_none());
    let page = app.state.borrow().front.clone();
    assert!(page["people"][0]["name"] == "Renamed" && page["people"][0]["image"] == format!("{HOME}{RENEWED}"));
    open(&mut f, &app);
    assert!(f.io.take().is_none());
    send(&app, "act", "avatarBack");
    check_update(&mut f, &app, json!({"name":"Renamed","is_child":false}));
}

#[test]
fn farm_failed_preview_read_keeps_name_and_pin_without_retrying_on_redraw() {
    for reply in [json!({"error":{"network":true}}), catalog(AGED_HEN), catalog(COW)] {
        let (_disk, mut f, app) = saved(false);
        edit(&mut f, &app, NEW, NEW);
        let read = finish_aged_edit(&mut f, &app, 0, "Renamed");
        f.reply(read, reply);
        assert!(app.ui.panel_is("Edit Profile") && f.io.take().is_none());
        assert!(app.state.borrow().front["people"][0]["image"] == format!("{HOME}{OLD}"));
        let pin = "6".repeat(4);
        app.ui.choose(app.ui.current_panel(), 2);
        send(&app, "typed", &pin);
        f.tasks.drain();
        assert!(f.io.take().is_none());
        check_update(&mut f, &app, json!({"name":"Renamed","is_child":false,"pin":pin}));
    }
}

#[test]
fn farm_back_during_pin_preview_renewal_keeps_the_edit_and_retires_the_read() {
    let (_disk, mut f, app) = saved(false);
    edit(&mut f, &app, NEW, NEW);
    let pin = "6".repeat(4);
    let read = finish_aged_edit(&mut f, &app, 2, &pin);
    send(&app, "startBack", "");
    assert!(app.ui.panel_is("Edit Profile"));
    let revision = app.state.borrow().revision;
    f.reply(read, catalog(RENEWED));
    assert!(app.state.borrow().revision == revision && f.io.take().is_none());
    check_update(&mut f, &app, json!({"name":"Viewer","is_child":false,"pin":pin}));
}

#[test]
fn farm_picker_renewal_saves_only_a_changed_preset_identity() {
    for change in [false, true] {
        let (_disk, mut f, app) = saved(false);
        edit(&mut f, &app, OLD, OLD);
        open(&mut f, &app);
        let read = f.operation("avatarCatalog").0;
        f.reply(read, catalog(NEW));
        let mut fields = json!({"name":"Viewer","is_child":false});
        if change {
            send(&app, "profile", "preset:farm-cow");
            fields["avatar"] = json!("preset:farm-cow");
        } else {
            send(&app, "act", "avatarBack");
        }
        check_update(&mut f, &app, fields);
    }
}

#[test]
fn farm_name_redraw_uses_either_still_valid_link_before_requesting_a_catalog() {
    for (profile, tile, expected) in [(OLD, NEW, NEW), (RENEWED, AGED_HEN, RENEWED)] {
        let (_disk, mut f, app) = saved(false);
        edit(&mut f, &app, RENEWED, NEW);
        app.ui.choose(app.ui.current_panel(), 0);
        app.age_avatar_preview(profile, tile);
        send(&app, "typed", "Renamed");
        f.tasks.drain();
        assert!(app.ui.panel_is("Edit Profile") && f.io.take().is_none());
        assert!(app.state.borrow().front["people"][0]["image"] == format!("{HOME}{expected}"));
    }
}
