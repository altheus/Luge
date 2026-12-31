use super::*;
use crate::runtime::account::access;

fn open_editor(app: &Entry, f: &mut Fixture, id: &str, tags: bool) {
    chooser(app,f,false);
    send(app,"act","manageProfiles");
    send(app,"profile",id);
    f.tasks.drain();
    let libraries = f.operation("assignableLibraries").0;
    let profiles = f.operation("editableProfiles").0;
    f.reply(libraries,json!({"ok":[{"id":7,"name":"Films","type":"movies"}]}));
    f.reply(profiles,json!({"ok":{"excludedTagsSupported":tags,"profiles":[
        {"id":"primary","isPrimary":true,"name":"Manager","isChild":false,"hasPin":false,
          "libraryRestrictionsEnabled":false,"allowedLibraryIds":[],"requestsAllowed":true},
        {"id":"one","isPrimary":false,"name":"Viewer","isChild":false,"hasPin":false,
          "libraryRestrictionsEnabled":false,"allowedLibraryIds":[],"requestsAllowed":true,
          "excludedTags":["violence"],"avatarUrl":"/images/current"}
    ]}}));
    assert!(app.ui.panel_is("Edit Profile"));
}

fn panel(app: &Entry) -> Value {
    let mut list = None;
    while let Some(effect) = app.ui.take() {
        if let Effect::Page(kind,_,data) = effect {
            if kind=="panel" && data.is_object() { list=Some(data); }
        }
    }
    list.expect("missing profile panel")
}

fn pick(app: &Entry, label: &str) {
    let page = panel(app);
    let at = rows(&page["lines"]).iter().position(|row| row["label"]==label)
        .unwrap_or_else(|| panic!("missing editor action {label}"));
    app.ui.choose(app.ui.current_panel(),at);
}

#[test]
fn primary_rename_preserves_the_adult_manager_and_never_sets_library_limits() {
    let (_disk, mut f, app) = saved(false);
    open_editor(&app,&mut f,"primary",false);
    pick(&app,"Name");
    send(&app,"typed","New name");
    let page = panel(&app);
    let lines = rows(&page["lines"]);
    assert!(!lines.iter().any(|r| r["label"]=="Libraries" || r["label"]=="Child Profile"));
    app.ui.choose(app.ui.current_panel(),lines.iter().position(|r| r["label"]=="Save Changes").unwrap());
    f.tasks.drain();
    let (save, command) = f.operation("updateProfile");
    let fields = &command["fields"];
    assert_eq!(fields["name"],"New name");
    assert!(fields.get("is_child").is_none());
    assert!(fields.get("library_restrictions_enabled").is_none());
    assert!(fields.get("allowed_library_ids").is_none());
    f.reply(save,json!({"ok":{}}));
    let profiles = f.operation("profiles").0;
    let updated = json!({"ok":[
        {"id":"primary","name":"New name","isChild":false,"hasPin":false,"isPrimary":true},
        {"id":"one","name":"Viewer","isChild":false,"hasPin":false,"isPrimary":false}
    ]});
    f.reply(profiles,updated.clone());
    assert_eq!(app.state.borrow().front["title"],"Manage Profiles");
    send(&app,"act","doneManaging");
    f.tasks.drain();
    let refreshed = f.operation("profiles").0;
    f.reply(refreshed,updated);
    assert!(rows(&app.state.borrow().front["actions"]).iter().any(|a| a[1]=="manageProfiles"));
}

#[test]
fn silo_receives_a_full_length_decomposed_tag_for_canonical_normalization() {
    let (_disk, mut f, app) = saved(false);
    open_editor(&app,&mut f,"one",true);
    pick(&app,"Excluded tags");
    pick(&app,"Add tag");
    let spelling = "e\u{301}".repeat(64);
    send(&app,"typed",&spelling);
    app.ui.panel_back(app.ui.current_panel());
    pick(&app,"Save Changes");
    f.tasks.drain();
    let (_, command) = f.operation("updateProfile");
    assert_eq!(command["fields"]["excluded_tags"],json!(["violence",spelling]));
}

#[test]
fn tag_editor_sends_only_intentional_changes_and_keeps_the_current_photo() {
    for action in ["Add tag","Clear exclusions","Rename","Unsupported"] {
        let (_disk, mut f, app) = saved(false);
        open_editor(&app,&mut f,"one",action!="Unsupported");
        if action=="Unsupported" {
            assert!(!rows(&panel(&app)["lines"]).iter().any(|r| r["label"]=="Excluded tags"));
            continue;
        }
        if action=="Rename" {
            pick(&app,"Name");
            send(&app,"typed","New name");
        } else {
            pick(&app,"Excluded tags");
            pick(&app,action);
            if action=="Add tag" {
                send(&app,"typed","  flash   effects  ");
            } else {
                pick(&app,"Clear");
            }
            app.ui.panel_back(app.ui.current_panel());
        }
        pick(&app,"Save Changes");
        f.tasks.drain();
        let (_,command) = f.operation("updateProfile");
        let fields = &command["fields"];
        assert!(fields.get("avatar").is_none());
        match action {
            "Add tag" => assert_eq!(fields["excluded_tags"],json!(["violence","flash effects"])),
            "Clear exclusions" => assert_eq!(fields["excluded_tags"],json!([])),
            _ => assert!(fields.get("excluded_tags").is_none()),
        }
    }
}

#[test]
fn secondary_child_edit_requires_a_library_and_keeps_unrelated_fields_intact() {
    let (_disk, mut f, app) = saved(false);
    open_editor(&app,&mut f,"one",false);
    pick(&app,"Child Profile");
    pick(&app,"Save Changes");
    assert_eq!(panel(&app)["text"],access::CHOOSE_LIBRARY);
    assert!(app.ui.panel_is("Edit Profile"));
}
