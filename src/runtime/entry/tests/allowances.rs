use super::*;

fn profiles() -> Value {
    json!({"ok":{"profiles":[
        {"id":"primary","name":"Manager","isChild":false,"hasPin":false,"isPrimary":true},
        {"id":"one","name":"Viewer","isChild":false,"hasPin":false,"isPrimary":false,
         "maxContentRating":"PG","libraryRestrictionsEnabled":false,"allowedLibraryIds":[],"requestsAllowed":false}
    ]}})
}

fn begin(app: &Entry, f: &mut Fixture) -> u64 {
    chooser(app,f,false);
    send(app,"act","manageProfiles");
    send(app,"profile","one");
    f.tasks.drain();
    let libraries = f.operation("assignableLibraries").0;
    let edit = f.operation("editableProfiles").0;
    f.reply(libraries,json!({"ok":[]}));
    f.reply(edit,profiles());
    app.ui.choose(app.ui.current_panel(),7);
    assert!(app.ui.panel_is("Viewer"));
    app.ui.choose(app.ui.current_panel(),0);
    f.tasks.drain();
    f.operation("editableProfiles").0
}

fn next(f: &Fixture, action: &str) -> u64 {
    let (id,command) = f.operation("profileAllowance");
    assert!(command["request"]["action"] == action);
    assert!(command["target"] == "one" && command["manager"]["id"] == "primary");
    assert!(command.get("profile").is_none() && command["manager"].get("token").is_none());
    id
}

#[test]
fn fresh_pin_requirement_or_changed_target_ends_management_before_catalog_access() {
    for index in [0usize,1] {
        let (_disk,mut f,app) = saved(false);
        let id = begin(&app,&mut f);
        let mut changed = profiles();
        changed["ok"]["profiles"][index]["hasPin"] = true.into();
        f.reply(id,changed);
        assert!(app.ui.current_panel() == 0);
        f.operation("profiles");
    }
}

#[test]
fn back_cancels_manager_page_and_drops_late_title_cards() {
    let (_disk,mut f,app) = saved(false);
    let id = begin(&app,&mut f);
    f.reply(id,profiles());
    let cap = next(&f,"capability");
    f.reply(cap,json!({"ok":{"state":"available"}}));
    let list = next(&f,"list");
    send(&app,"startBack","");
    let rev = app.state.borrow().revision;
    f.reply(list,json!({"ok":{"items":[{"content_id":"m","type":"movie","title":"Film"}],
        "page":{"has_more":false}}}));
    assert!(app.ui.current_panel() == 0 && rev == app.state.borrow().revision);
    f.operation("profiles");
}

fn fresh(f: &mut Fixture) {
    let get = f.operation("editableProfiles").0;
    f.reply(get,profiles());
}

fn capability(f: &mut Fixture) {
    let id = next(f,"capability");
    f.reply(id,json!({"ok":{"state":"available"}}));
}

fn title(f: &mut Fixture, present: bool) {
    let id = next(f,"list");
    let mut items = Vec::new();
    if present { items.push(json!({"content_id":"m","type":"movie","title":"Film"})); }
    f.reply(id,json!({"ok":{"items":items,"page":{"has_more":false}}}));
}

#[test]
fn remove_requires_confirmation_and_fresh_membership_readback() {
    for still_present in [true,false] {
        let (_disk,mut f,app) = saved(false);
        let id = begin(&app,&mut f);
        f.reply(id,profiles());
        capability(&mut f);
        title(&mut f,true);
        fresh(&mut f);
        assert!(app.ui.panel_is("Allowed titles"));
        app.ui.choose(app.ui.current_panel(),1);
        assert!(app.ui.panel_is("Film"));
        let confirm = app.ui.current_panel();
        app.ui.choose(confirm,1);
        app.ui.choose(confirm,1);
        f.tasks.drain();
        fresh(&mut f);
        capability(&mut f);
        title(&mut f,true);
        fresh(&mut f);
        let (write,command) = f.operation("profileAllowance");
        let request = &command["request"];
        assert!(request["action"] == "change" && request["add"] == false && request["item"] == "m");
        f.reply(write,json!({"ok":null}));
        fresh(&mut f);
        title(&mut f,still_present);
        if still_present {
            assert!(app.ui.current_panel() == 0);
            f.operation("profiles");
        } else {
            let standing = next(&f,"standing");
            f.reply(standing,json!({"ok":{"items":[{"profile_id":"one","state":"allowed_by_collection"}]}}));
            title(&mut f,false);
            fresh(&mut f);
            assert!(app.ui.panel_is("Allowed titles"));
            app.restrict_viewer();
            assert!(app.ui.current_panel() == 0);
        }
    }
}
