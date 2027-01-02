//! Follow the viewer across Entry, Home and Search with one UI and registry.
use super::*;
use crate::runtime::{browse::Browse, catalog::browse::recent_searches};

struct Visits {
    f: Fixture,
    entry: Entry,
    browse: Browse,
    pending: Vec<(u64, Work)>,
}

impl Visits {
    fn new() -> Self {
        let f = Fixture::writable(viewer());
        f.saved.store.borrow_mut().set("silo-webos-device-id".into(), "synthetic-device".into());
        let ui = Ui::fixture(&f);
        Self { f, entry: Entry::new(ui.clone()), browse: Browse::new(ui), pending: vec![] }
    }

    fn switch(&mut self, profile: &str) {
        self.entry.forget_people();
        self.entry.forget();
        self.browse.forget();
        let mut next = viewer();
        next["profileId"] = profile.into();
        next["profileToken"] = format!("profile-{profile}").into();
        self.f.replace(next);
        self.f.tasks.drain();
    }

    fn show(&mut self, kind: &str, id: &str) {
        self.entry.on_show(kind);
        self.browse.on_show(kind);
        self.entry.ui.begin_page(kind, id);
        assert!(self.browse.show(kind, id));
        self.f.tasks.drain();
    }

    fn drain(&mut self) {
        self.f.tasks.drain();
        while let Some(work) = self.f.io.take() { self.pending.push(work); }
    }

    fn take(&mut self, select: impl Fn(&Work) -> bool) -> (u64, Work) {
        self.drain();
        let index = self.pending.iter().position(|(_, work)| select(work)).expect("missing operation");
        self.pending.remove(index)
    }

    fn fetch(&mut self, path: &str) -> (u64, Work) {
        let prefix = format!("{HOME}/api/v2{path}");
        self.take(|w| matches!(w, Work::Fetch { url, .. } if url.starts_with(&prefix)))
    }

    fn answer(&mut self, path: &str, data: Value) {
        let id = self.fetch(path).0;
        self.f.answer(id, 200, data);
    }

    fn last(&self, kind: &str) -> Value {
        let mut last = None;
        while let Some(event) = self.entry.ui.take() {
            if let Effect::Page(k, _, page) = event {
                if k == kind { last = Some(page); }
            }
        }
        last.expect("expected a page")
    }

    fn enter_home(&mut self) {
        self.entry.enter(false);
        self.answer("/settings/values/effective?keys=playback.preferred_quality", json!({"items":[]}));
        let mut home = false;
        while let Some(event) = self.entry.ui.take() {
            if let Effect::Show(k, id) = event { home = k == "rails" && id == "home"; }
        }
        assert!(home);
        self.show("rails", "home");
        self.answer("/images/capabilities", json!({}));
    }

    fn appearance(&mut self, profile: &str) -> u64 {
        let (id, Work::Fetch { url, heads, .. }) = self.fetch("/settings/") else { unreachable!() };
        assert!(url.ends_with(concat!("/settings/values/effective?keys=ui.title_art",
            "&keys=catalog.hide_unwatched_episode_images&keys=catalog.hide_unwatched_episode_overviews")));
        assert!(heads.lines().any(|line| line == format!("x-profile-id: {profile}")));
        id
    }

    fn episode(&mut self) -> Value {
        self.answer("/home/layout", json!({"sections":[
            {"id":"cw","title":"Continue Watching","section_type":"continue_watching"}
        ]}));
        self.answer("/home/sections/cw/items", json!({"items":[{
            "content_id":"e","type":"episode","series_id":"s","title":"First","series_title":"First",
            "season_number":1,"episode_number":2,"still_url":"/frame","still_is_episode_still":true,
            "overview":"Story","logo_url":"/logo"
        }]}));
        self.last("rails")["rows"][0]["cards"][0].take()
    }

    fn still(&self) -> Option<Value> {
        let who = self.entry.ui.session().unwrap();
        let cards = self.entry.ui.cards(&who).unwrap();
        let shown = cards.borrow().for_display(&json!({"Type":"Episode","PosterUrl":"/still"}));
        shown.get("PosterUrl").cloned()
    }
}

#[test]
fn home_reads_all_appearance_keys_once_per_viewer_and_repaints_cached_text() {
    let mut tv = Visits::new();
    tv.enter_home();
    let first = tv.appearance("one");
    let card = tv.episode();
    assert_eq!(card["title"], "First");
    assert_eq!(card["hero"]["logo"], "");
    tv.f.answer(first, 200, json!({"items":[{"key":"ui.title_art","value":false}]}));
    tv.show("rails", "home");
    assert_eq!(tv.episode()["hero"]["logo"], "");
    tv.drain();
    assert!(tv.pending.is_empty());

    tv.switch("two");
    tv.enter_home();
    let second = tv.appearance("two");
    let card = tv.episode();
    assert_eq!(card["title"], "First");
    assert_eq!(card["hero"]["logo"], "");
    tv.f.answer(second, 200, json!({"items":[{"key":"ui.title_art","value":true}]}));
    let frame = tv.last("rails");
    assert!(frame["rows"][0]["cards"][0]["hero"]["logo"].as_str().unwrap().ends_with("/logo"));
    tv.drain();
    assert!(tv.pending.is_empty());
}

fn unmasked_episodes() -> Value {
    // Successful reads release spoiler protection only after both values
    // are confirmed. Omitted values remain unknown and keep content masked.
    let [images, descriptions] = crate::runtime::titles::cards::EPISODE_SPOILERS;
    json!({"items":[{"key":images,"value":false},{"key":descriptions,"value":false}]})
}

#[test]
fn incomplete_success_keeps_spoilers_hidden_and_retry_available() {
    use crate::runtime::titles::cards::{spoiler_values, EPISODE_SPOILERS};
    let [images, descriptions] = EPISODE_SPOILERS;
    for items in [json!([]), json!([{"key":images,"value":false}]),
        json!([{"key":images,"value":false},{"key":descriptions,"value":"false"}])] {
        let mut tv = Visits::new();
        tv.enter_home();
        let read = tv.appearance("one");
        tv.episode();
        tv.f.answer(read, 200, json!({"items":items}));

        let who = tv.entry.ui.session().unwrap();
        let cards = tv.entry.ui.cards(&who).unwrap();
        let episode = json!({"Type":"Episode","PosterUrl":"/still","Overview":"Story"});
        let masked = cards.borrow().for_display(&episode);
        assert!(masked["PosterUrl"].is_null() && masked["Overview"].is_null());
        assert!(cards.borrow().spoilers_unresolved());

        let revision = cards.borrow_mut().begin_spoiler_retry().unwrap();
        let confirmed = crate::runtime::prefs::settings::effective_rows(&unmasked_episodes()).unwrap();
        assert!(cards.borrow_mut().finish_spoiler_retry(revision, spoiler_values(&confirmed)));
        let visible = cards.borrow().for_display(&episode);
        assert_eq!(visible["PosterUrl"],"/still");
        assert_eq!(visible["Overview"],"Story");
        assert!(!cards.borrow().spoilers_unresolved());
    }
}

#[test]
fn old_server_spoilers_require_a_separate_unsupported_response() {
    for status in [422, 503, 200] {
        let mut tv = Visits::new();
        tv.enter_home();
        let combined = tv.appearance("one");
        tv.episode();
        tv.f.answer(combined, 422, json!({}));
        let only_spoilers = tv.fetch(concat!("/settings/values/effective?keys=catalog.hide_unwatched_episode_images",
            "&keys=catalog.hide_unwatched_episode_overviews")).0;
        assert_eq!(tv.still(),None);
        tv.f.answer(only_spoilers,status,if status == 200 { unmasked_episodes() } else { json!({}) });
        let art = tv.fetch("/settings/values/effective?keys=ui.title_art").0;
        tv.f.answer(art,200,json!({"items":[{"key":"ui.title_art","value":true}]}));
        assert_eq!(tv.still(),(status != 503).then(|| json!("/still")));
        let who = tv.entry.ui.session().unwrap();
        let cards = tv.entry.ui.cards(&who).unwrap();
        assert_eq!(cards.borrow().spoilers_unresolved(),status == 503);
    }
}

#[test]
fn stale_preferences_cannot_reveal_stills_after_a_switch_or_a_newer_choice() {
    let mut tv = Visits::new();
    tv.enter_home();
    let first = tv.appearance("one");
    tv.episode();
    assert_eq!(tv.still(), None);
    tv.switch("two");
    tv.enter_home();
    let second = tv.appearance("two");
    tv.episode();
    tv.f.answer(first, 200, unmasked_episodes());
    assert_eq!(tv.still(), None);
    while let Some(event) = tv.entry.ui.take() {
        assert!(!matches!(event, Effect::Page(k, _, _) if k == "rails"));
    }
    tv.browse.choose_title_art(false);
    tv.browse.choose_spoilers(true, false);
    tv.f.answer(second, 200, unmasked_episodes());
    assert_eq!(tv.still(), None);
    let frame = tv.last("rails");
    assert_eq!(frame["rows"][0]["cards"][0]["hero"]["overview"], "Story");
    assert_eq!(frame["rows"][0]["cards"][0]["hero"]["logo"], "");

    tv.switch("three");
    tv.enter_home();
    let third = tv.appearance("three");
    tv.episode();
    tv.f.answer(third, 200, unmasked_episodes());
    assert_eq!(tv.still(), Some(json!("/still")));
    assert!(tv.last("rails")["rows"][0]["cards"][0]["hero"]["logo"].as_str().unwrap().ends_with("/logo"));
    tv.switch("four");
    assert_eq!(tv.still(), None);
}

#[test]
fn transient_appearance_failure_keeps_stills_hidden_until_home_retries_successfully() {
    let mut tv = Visits::new();
    tv.enter_home();
    let first = tv.appearance("one");
    tv.episode();
    tv.f.answer(first, 503, json!({}));
    assert_eq!(tv.still(), None);
    assert_eq!(tv.last("rails")["rows"][0]["cards"][0]["image"], "");
    tv.show("rails", "home");
    let retry = tv.appearance("one");
    tv.episode();
    assert_eq!(tv.still(), None);
    tv.f.answer(retry, 200, unmasked_episodes());
    assert_eq!(tv.still(), Some(json!("/still")));
}

fn layout(first: &str, second: &str) -> Value {
    json!({"sections":[
        {"id":first,"title":first,"section_type":"latest"},
        {"id":second,"title":second,"section_type":"latest"}
    ]})
}

fn movie(id: &str) -> Value {
    json!({"items":[{"content_id":id,"type":"movie","title":id}]})
}

#[test]
fn older_home_refresh_cannot_reorder_visible_or_cached_rows_of_the_same_profile() {
    let mut tv = Visits::new();
    tv.enter_home();
    let settings = tv.appearance("one");
    tv.f.answer(settings, 200, json!({"items":[]}));
    tv.answer("/home/layout", layout("a", "b"));
    let old_a = tv.fetch("/home/sections/a/items").0;
    let old_b = tv.fetch("/home/sections/b/items").0;
    tv.show("rails", "home");
    tv.answer("/home/layout", layout("b", "a"));
    tv.answer("/home/sections/a/items", movie("a"));
    tv.answer("/home/sections/b/items", movie("b"));
    tv.f.answer(old_a, 200, movie("a"));
    tv.f.answer(old_b, 200, movie("b"));

    let frame = tv.last("rails");
    let who = tv.entry.ui.session().unwrap();
    let cached = tv.browse.cached_home_rails(&who).unwrap();
    assert_eq!(frame["rows"].as_array().unwrap().len(), 2);
    assert_eq!(cached.len(), 2);
    for (i, id) in ["b", "a"].into_iter().enumerate() {
        assert_eq!(frame["rows"][i]["cards"][0]["id"], id);
        assert_eq!(cached[i]["items"][0]["Id"], id);
    }
}

impl Visits {
    fn elapse(&mut self, ms: u128) {
        let id = self.take(|w| matches!(w, Work::Timer(d) if d.as_millis() == ms)).0;
        self.f.io.deliver(id, Reply::Elapsed);
        self.f.tasks.drain();
    }

    fn search(&mut self, query: &str, bearer: &str) -> u64 {
        assert!(self.browse.action("gridType", &[json!(query)]));
        self.elapse(350);
        self.answer("/catalog/search/capabilities", json!({}));
        let (people, Work::Silo { command, .. }) =
            self.take(|w| matches!(w, Work::Silo { command, .. } if command["op"] == "searchPeople"))
            else { unreachable!() };
        assert!(command["access"] == bearer && command["query"] == query);
        self.f.reply(people, json!({"error":{"status":404}}));
        self.answer("/images/capabilities", json!({}));
        self.answer("/catalog/box-sets?", json!({"items":[]}));
        let (titles, Work::Fetch { heads, .. }) = self.fetch("/catalog?") else { unreachable!() };
        assert!(heads.lines().any(|line| line == format!("authorization: Bearer {bearer}")));
        titles
    }
}

#[test]
fn first_search_after_rotation_uses_the_new_grant_and_survives_missing_people() {
    let mut tv = Visits::new();
    tv.show("grid", "search");
    let who = tv.entry.ui.session().unwrap();
    let result = tv.f.launch(|client| async move { client.call(&who, "profiles", json!({})).await });
    let initial = tv.f.operation("profiles").0;
    tv.f.reply(initial, json!({"error":{"status":401}}));
    let renew = tv.f.operation("renew").0;
    tv.f.reply(renew, json!({"ok":{"accessToken":"renewed","refreshToken":"replacement"}}));
    let retry = tv.f.operation("profiles").0;
    tv.f.reply(retry, json!({"ok":[]}));
    assert!(result.take().is_ok());

    let titles = tv.search("movie", "renewed");
    tv.f.answer(titles, 200, movie("film"));
    let grid = tv.last("grid");
    assert_eq!(grid["cards"][0]["id"], "film");
    assert_eq!(grid["tabs"], json!([[{"what":"retry","label":"Retry · People","on":false}]]));
    assert_eq!(grid["error"], "");
}

#[test]
fn settled_search_is_saved_only_for_the_viewer_who_stayed_and_kept_history() {
    for action in ["stay", "clear", "switch"] {
        let mut tv = Visits::new();
        tv.show("grid", "search");
        let titles = tv.search("movie", "initial");
        tv.f.answer(titles, 200, movie("film"));
        assert_eq!(tv.last("grid")["cards"][0]["id"], "film");
        assert!(recent_searches(&tv.f.saved.store.borrow(), &viewer()).is_empty());
        match action {
            "clear" => assert!(tv.browse.action("gridClearWords", &[])),
            "switch" => tv.switch("two"),
            _ => {}
        }
        tv.elapse(5000);
        let store = tv.f.saved.store.borrow();
        let original = recent_searches(&store, &viewer());
        if action == "stay" { assert_eq!(original, ["movie"]); }
        else { assert!(original.is_empty()); }
        let mut other = viewer();
        other["profileId"] = "two".into();
        assert!(recent_searches(&store, &other).is_empty());
    }
}

#[test]
fn retired_search_cannot_draw_or_save_and_the_next_viewer_can_save_normally() {
    let mut tv = Visits::new();
    tv.show("grid", "search");
    let old = tv.search("old", "initial");
    tv.switch("two");
    tv.show("grid", "search");
    tv.f.answer(old, 200, movie("old"));
    let frame = tv.last("grid");
    assert_eq!(frame["query"], "");
    assert_eq!(frame["cards"], json!([]));
    tv.drain();
    assert!(!tv.pending.iter().any(|(_, w)| matches!(w, Work::Timer(d) if d.as_secs() == 5)));
    let current = tv.search("new", "initial");
    tv.f.answer(current, 200, movie("new"));
    assert_eq!(tv.last("grid")["cards"][0]["id"], "new");
    tv.elapse(5000);
    let next = tv.f.saved.active().unwrap();
    let store = tv.f.saved.store.borrow();
    assert!(recent_searches(&store, &viewer()).is_empty());
    assert_eq!(recent_searches(&store, &next), ["new"]);
}

fn profile_read(work: &Work) -> bool {
    matches!(work, Work::Silo { command, .. } if command["op"] == "profiles")
}

fn start_switch(tv: &mut Visits) -> (u64, u64) {
    tv.f.saved.store.borrow_mut().set(PIN.into(), "synthetic".into());
    tv.entry.ui.begin_page("rails", "home");
    tv.browse.bar();
    let sidebar = tv.take(profile_read).0;
    assert!(tv.entry.action("switchProfile", &[]));
    let chooser = tv.take(profile_read).0;
    assert!(tv.last("start")["kind"] == "wait");
    (sidebar, chooser)
}

fn sidebar_child(tv: &mut Visits, sidebar: u64) {
    tv.f.reply(sidebar, json!({"ok":[{"id":"one","isChild":true}]}));
    assert!(tv.entry.locked() && !tv.entry.allows_phone_rebind());
    while let Some(effect) = tv.entry.ui.take() {
        if matches!(effect, Effect::RestrictViewer) { return; }
    }
    panic!("expected sidebar restriction")
}

fn sidebar_during_switch(tv: &mut Visits) -> u64 {
    let (sidebar, chooser) = start_switch(tv);
    sidebar_child(tv, sidebar);
    chooser
}

fn displayed_switch(tv: &mut Visits) -> u64 {
    let (sidebar, chooser) = start_switch(tv);
    tv.f.reply(chooser, json!({"ok":[
        {"id":"one","name":"Viewer","isChild":false,"hasPin":false},
        {"id":"adult","name":"Manager","isChild":false,"hasPin":false,"isPrimary":true},
        {"id":"protected","name":"Locked","isChild":false,"hasPin":true}
    ]}));
    assert!(tv.last("start")["kind"] == "profiles");
    assert!(tv.entry.chooser().is_some() && !tv.entry.locked());
    sidebar
}

#[test]
fn sidebar_restriction_after_tiles_replaces_the_adult_chooser_once_and_checks_the_pin() {
    let mut tv = Visits::new();
    let sidebar = displayed_switch(&mut tv);
    let stale = tv.entry.state.borrow().revision;
    sidebar_child(&mut tv, sidebar);
    tv.entry.restrict_viewer();
    tv.show("rails", "home");
    assert!(!tv.entry.allows_phone_rebind() && tv.entry.chooser().is_none());
    assert!(tv.entry.state.borrow().revision != stale && tv.entry.state.borrow().front["kind"] == "wait");
    let fresh = tv.take(profile_read).0;
    let old_ok = [json!(stale), json!("profile"), json!("adult")];
    tv.entry.action("startAction", &old_ok);
    assert!(!tv.entry.state.borrow().pad.active());
    tv.f.reply(fresh, json!({"ok":[
        {"id":"one","name":"Viewer","isChild":true,"hasPin":false},
        {"id":"adult","name":"Manager","isChild":false,"hasPin":false,"isPrimary":true}
    ]}));
    let page = tv.last("start");
    assert!(page["kind"] == "profiles" && page["people"].as_array().unwrap().len() == 2);
    assert!(tv.entry.chooser().is_some_and(|s| s.fields()["profileIsChild"] == true));
    tv.entry.action("startAction", &old_ok);
    assert!(!tv.entry.state.borrow().pad.active());
    send(&tv.entry, "profile", "adult");
    assert!(tv.entry.state.borrow().pad.active());
    send(&tv.entry, "pinBack", "");
    assert!(tv.entry.locked() && !tv.entry.allows_phone_rebind());
    no_home(&tv.entry);
    tv.drain();
    assert!(!tv.pending.iter().any(|(_, work)| profile_read(work)));
}

#[test]
fn a_late_sidebar_restriction_cannot_replace_the_next_prompt_editor_or_account() {
    for case in ["account", "signOut", "profilePin", "manage", "editor", "approval", "login", "other", "visit"] {
        let mut tv = Visits::new();
        let sidebar = displayed_switch(&mut tv);
        match case {
            "account" => send(&tv.entry, "act", "changeAccount"),
            "signOut" => send(&tv.entry, "act", "signOut"),
            "profilePin" => send(&tv.entry, "profile", "protected"),
            "manage" | "editor" => {
                send(&tv.entry, "act", "manageProfiles");
                assert!(tv.entry.state.borrow().front["title"] == "Manage Profiles");
                if case == "editor" { send(&tv.entry, "profile", "protected"); }
            }
            "approval" => {
                assert!(tv.entry.request_pin("Approve", Rc::new(|_| {})).is_some());
            }
            "visit" => tv.show("grid", "search"),
            _ => {}
        }
        let panel = tv.entry.ui.current_panel();
        if matches!(case, "account" | "signOut") { assert_ne!(panel, 0); }
        let revision = tv.entry.state.borrow().revision;
        let step = tv.entry.step();
        sidebar_child(&mut tv, sidebar);
        if matches!(case, "login" | "other") {
            let mut next = tv.f.saved.active().unwrap();
            if case == "other" { next["userId"] = "other".into(); }
            tv.f.saved.edit(|r,s| r.save_session(s, &next, true, true, 15)).unwrap();
        }
        tv.entry.restrict_viewer();
        tv.drain();
        assert!(tv.entry.step() == step && tv.entry.state.borrow().revision == revision, "case {case}");
        assert_eq!(tv.entry.ui.current_panel(), panel);
        if case == "approval" { assert!(tv.entry.state.borrow().pad.active()); }
        assert!(!tv.pending.iter().any(|(_, work)| profile_read(work)), "case {case}");
        assert!(tv.entry.locked() && !tv.entry.allows_phone_rebind());
    }
}

#[test]
fn sidebar_restriction_restarts_only_the_pending_switch_and_keeps_departure_locked() {
    for late in [false, true] {
        let mut tv = Visits::new();
        let old = sidebar_during_switch(&mut tv);
        tv.entry.restrict_viewer();
        // The sidebar also asks the driver to refresh the underlying page.
        tv.show("rails", "home");
        let retired = json!({"ok":[{"id":"obsolete","isChild":false,"hasPin":false}]});
        if !late { tv.f.reply(old, retired.clone()); }
        let fresh = tv.take(profile_read).0;
        tv.f.reply(fresh, json!({"ok":[
            {"id":"one","name":"Viewer","isChild":true,"hasPin":false},
            {"id":"adult","name":"Manager","isChild":false,"hasPin":false,"isPrimary":true}
        ]}));
        if late { tv.f.reply(old, retired); }
        let page = tv.last("start");
        assert!(page["kind"] == "profiles" && page["people"][0]["id"] == "one");
        assert!(tv.entry.chooser().is_some_and(|s| s.fields()["profileIsChild"] == true));
        assert!(tv.entry.locked() && !tv.entry.allows_phone_rebind());
        send(&tv.entry, "profile", "adult");
        assert!(tv.entry.state.borrow().pad.active());
        send(&tv.entry, "pinBack", "");
        assert!(tv.f.saved.active().is_some_and(|s| s["profileId"] == "one" && s["profileIsChild"] == true));
        no_home(&tv.entry);
        tv.drain();
        assert!(!tv.pending.iter().any(|(_, work)| profile_read(work)));
    }
}

#[test]
fn sidebar_restriction_cannot_restart_a_departed_or_replaced_chooser() {
    for change in ["back", "visit", "proof", "profile", "login"] {
        let mut tv = Visits::new();
        let old = sidebar_during_switch(&mut tv);
        let mut current = tv.f.saved.active().unwrap();
        match change {
            "back" => send(&tv.entry, "startBack", ""),
            "visit" => tv.show("grid", "search"),
            "login" => {
                tv.f.saved.edit(|r,s| r.save_session(s, &current, true, true, 15)).unwrap();
            }
            _ => {
                let key = if change == "proof" { "profileToken" } else { "profileId" };
                current[key] = "changed".into();
                tv.f.replace(current);
            }
        }
        let revision = tv.entry.state.borrow().revision;
        tv.entry.restrict_viewer();
        tv.f.reply(old, json!({"ok":[{"id":"obsolete","isChild":false}]}));
        tv.drain();
        assert!(!tv.pending.iter().any(|(_, work)| profile_read(work)), "case {change}");
        assert!(tv.entry.state.borrow().revision == revision && tv.entry.chooser().is_none());
    }
}

#[test]
fn a_child_report_from_the_chooser_itself_finishes_without_another_read() {
    let mut tv = Visits::new();
    tv.f.saved.store.borrow_mut().set(PIN.into(), "synthetic".into());
    assert!(tv.entry.action("switchProfile", &[]));
    let chooser = tv.take(profile_read).0;
    tv.f.reply(chooser, json!({"ok":[{"id":"one","isChild":true,"hasPin":false}]}));
    tv.drain();
    assert!(tv.entry.locked() && tv.entry.chooser().is_some());
    assert!(tv.last("start")["kind"] == "profiles" && tv.pending.is_empty());
}

#[test]
fn failed_restricted_read_offers_retry_and_a_late_adult_list_cannot_replace_it() {
    let mut tv = Visits::new();
    let old = sidebar_during_switch(&mut tv);
    tv.entry.restrict_viewer();
    let retry = tv.take(profile_read).0;
    tv.f.reply(retry, json!({"error":{"network":true}}));
    tv.f.reply(old, json!({"ok":[{"id":"one","isChild":false}]}));
    let page = tv.last("start");
    assert!(page["kind"] == "profiles" && page["actions"][0][1] == "profiles");
    assert!(tv.entry.chooser().is_none() && tv.entry.locked());
    send(&tv.entry, "act", "profiles");
    let manual = tv.take(profile_read).0;
    let same = tv.f.saved.active().unwrap();
    tv.f.saved.edit(|r,s| r.save_session(s, &same, true, true, 15)).unwrap();
    let revision = tv.entry.state.borrow().revision;
    tv.f.reply(manual, json!({"ok":[{"id":"obsolete","isChild":false}]}));
    assert!(tv.entry.state.borrow().revision == revision && tv.entry.chooser().is_none());
    assert!(tv.entry.locked() && !tv.entry.allows_phone_rebind());
}

impl Visits {
    fn legacy_home(&mut self) -> u64 {
        let mut legacy = viewer();
        legacy.as_object_mut().unwrap().remove("profileIsChild");
        self.f.replace(legacy);
        self.enter_home();
        let art = self.appearance("one");
        self.f.answer(art, 200, unmasked_episodes());
        assert_eq!(self.episode()["hero"]["overview"], "Story");
        self.take(|w| matches!(w, Work::Silo { command, .. } if command["op"] == "profiles")).0
    }

    fn adult_reply(&mut self, id: u64) {
        self.f.reply(id, json!({"ok":[{"id":"one","isChild":false}]}));
    }
}

#[test]
fn legacy_home_reloads_appearance_under_the_confirmed_profile() {
    for protect in [false, true] {
        let mut tv = Visits::new();
        let id = tv.legacy_home();
        let before = tv.entry.ui.session().unwrap();
        tv.adult_reply(id);
        assert!(tv.f.client.check(&before).is_err());
        let mut redraw = false;
        while let Some(effect) = tv.entry.ui.take() {
            if let Effect::Show(k, page) = effect { redraw = k == "rails" && page == "home"; }
        }
        assert!(redraw, "no Home refresh for the confirmed viewer");
        tv.show("rails", "home");
        assert_eq!(tv.still(), None);
        tv.answer("/images/capabilities", json!({}));
        let appearance = tv.fetch("/settings/values/effective?keys=ui.title_art").0;
        tv.f.answer(appearance, 200, json!({"items":[
            {"key":"catalog.hide_unwatched_episode_images", "value":protect},
            {"key":"catalog.hide_unwatched_episode_overviews", "value":protect}
        ]}));
        let card = tv.episode();
        assert_eq!(card["hero"]["overview"], if protect { "" } else { "Story" });
        assert_eq!(tv.still().is_some(), !protect);
    }
}

#[test]
fn late_legacy_adult_reply_keeps_the_open_page_until_a_fresh_home_check() {
    let mut tv = Visits::new();
    let pending = tv.legacy_home();
    let initial = tv.entry.ui.session().unwrap();
    tv.entry.ui.begin_page("series", "s");
    tv.adult_reply(pending);
    assert!(tv.f.client.check(&initial).is_ok(), "an old reply retired the active title");
    assert!(tv.entry.ui.at("series", "s"));
    while let Some(event) = tv.entry.ui.take() {
        assert!(!matches!(event, Effect::Show(..) | Effect::PhonesFor));
    }
    tv.show("rails", "home");
    tv.episode();
    let next = tv.take(|w| matches!(w, Work::Silo { command, .. } if command["op"] == "profiles")).0;
    tv.adult_reply(next);
    assert_eq!(tv.entry.ui.session().unwrap().fields()["profileIsChild"], false);
}

impl Visits {
    fn confirm_child_away_from_home(&mut self, pending: u64) {
        self.f.reply(pending, json!({"ok":[{"id":"one","isChild":true}]}));
        assert_eq!(self.entry.ui.session().unwrap().fields()["profileIsChild"], true);
        while let Some(event) = self.entry.ui.take() {
            if matches!(event, Effect::Bar) { self.browse.bar(); }
            assert!(!matches!(event, Effect::Show(..)));
        }
        self.drain();
    }
}

#[test]
fn legacy_confirmation_keeps_the_loaded_resolution_limit() {
    for child in [true, false] {
        let mut tv = Visits::new();
        let pending = tv.legacy_home();
        let ui = tv.entry.ui.clone();
        ui.load_resolution(&ui.session().unwrap());
        tv.answer("/settings/values/effective?keys=playback.preferred_quality",
            json!({"items":[{"key":"playback.preferred_quality","value":"1080p"}]}));
        assert_eq!(ui.resolution(), 1080);
        tv.f.reply(pending, json!({"ok":[{"id":"one","isChild":child}]}));
        assert_eq!(ui.resolution(), 1080);
        tv.drain();
        assert!(!tv.pending.iter().any(|(_, w)| matches!(w, Work::Fetch { url, .. }
            if url.contains("playback.preferred_quality"))));
    }
}

#[test]
fn late_legacy_child_confirmation_keeps_search_responsive() {
    let mut tv = Visits::new();
    let pending = tv.legacy_home();
    tv.show("grid", "search");
    tv.last("grid");
    tv.confirm_child_away_from_home(pending);
    assert!(tv.browse.action("gridType", &[json!("north")]));
    tv.elapse(350);
    tv.answer("/catalog/search/capabilities", json!({}));
    let (_, Work::Silo { command, .. }) = tv.take(|w| matches!(w, Work::Silo { command, .. }
        if command["op"] == "searchPeople")) else { unreachable!() };
    assert!(command["query"] == "north");
    assert_eq!(tv.still(), Some(json!("/still")));
}

#[test]
fn late_legacy_child_confirmation_keeps_the_scoped_rail_load() {
    let mut tv = Visits::new();
    let pending = tv.legacy_home();
    tv.show("rails", "movies:5");
    let id = tv.take(|w| matches!(w, Work::Silo { command, .. } if command["op"] == "libraries")).0;
    tv.f.reply(id, json!({"ok":[{"id":5,"name":"West","type":"mixed"}]}));
    let layout = tv.fetch("/library/5/layout").0;
    tv.confirm_child_away_from_home(pending);
    tv.f.answer(layout,404,json!({}));
    assert_eq!(tv.last("lead"), json!([["rails","movies:5"],["grid","browse:movies:5"]]));
}

#[test]
fn legacy_confirmation_replaces_only_the_unfinished_resolution_read() {
    let mut tv = Visits::new();
    let pending = tv.legacy_home();
    let ui = tv.entry.ui.clone();
    ui.load_resolution(&ui.session().unwrap());
    let path = "/settings/values/effective?keys=playback.preferred_quality";
    let stale = tv.fetch(path).0;
    tv.adult_reply(pending);
    let live = tv.fetch(path).0;
    let settings = |limit: &str| json!({"items":[{"key":"playback.preferred_quality","value":limit}]});
    tv.f.answer(live, 200, settings("720p"));
    tv.f.answer(stale, 200, settings("1080p"));
    assert_eq!(ui.resolution(), 720);
}

#[test]
fn sidebar_child_restriction_replaces_only_the_unfinished_playback_read() {
    let path = "/settings/values/effective?keys=playback.preferred_quality";
    for pending in [true, false] {
        let mut tv = Visits::new();
        let ui = tv.entry.ui.clone();
        let adult = ui.session().unwrap();
        tv.entry.enter(false);
        let first = tv.fetch(path).0;
        let settings = json!({"items":[
            {"key":"playback.preferred_quality","value":"480p"},
            {"key":"player.hdr_enabled","value":false},
            {"key":"player.dolby_vision_enabled","value":false}
        ]});
        if !pending { tv.f.answer(first, 200, settings.clone()); }
        ui.begin_page("rails","home");
        tv.browse.bar();
        let sidebar = tv.take(profile_read).0;
        tv.f.reply(sidebar, json!({"ok":[{"id":"one","isChild":true}]}));
        let child = ui.session().unwrap();
        assert!(child.fields()["profileIsChild"] == true && ui.client().check(&adult).is_err());
        if pending {
            let replacement = tv.fetch(path).0;
            tv.f.answer(first, 200, json!({"items":[{"key":"player.hdr_enabled","value":true}]}));
            tv.f.answer(replacement, 200, settings);
        }
        let video = ui.video_settings(&child);
        assert!(!video.hdr && !video.dolby_vision);
        assert_eq!(ui.resolution(), 480);
        tv.drain();
        assert!(!tv.pending.iter().any(|(_, work)| matches!(work, Work::Fetch { url, .. } if url.contains(path))));
    }
}

#[test]
fn self_edit_to_child_replaces_the_pending_playback_read() {
    let mut tv = Visits::new();
    let ui = tv.entry.ui.clone();
    let path = "/settings/values/effective?keys=playback.preferred_quality";
    tv.entry.enter(false);
    let first = tv.fetch(path).0;
    edit_selected(&tv.entry, &mut tv.f);
    ui.choose(ui.current_panel(), 2);
    ui.choose(ui.current_panel(), 5);
    let replacement = tv.fetch(path).0;
    let child = ui.session().unwrap();
    assert!(child.fields()["profileIsChild"] == true);
    tv.f.answer(replacement, 200, json!({"items":[{"key":"player.dolby_vision_enabled","value":false}]}));
    tv.f.answer(first, 200, json!({"items":[{"key":"player.dolby_vision_enabled","value":true}]}));
    assert!(!ui.video_settings(&child).dolby_vision);
}

impl Visits {
    fn double_child_report(&mut self, home: u64, bar: u64, sidebar_first: bool) {
        let ui = self.entry.ui.clone();
        let original = ui.session().unwrap();
        let visit = ui.visit();
        self.entry.approve_destination();
        assert!(self.entry.approved());
        for reply in if sidebar_first { [bar, home] } else { [home, bar] } {
            self.f.reply(reply, json!({"ok":[{"id":"one","isChild":true}]}));
            while let Some(effect) = ui.take() {
                match effect {
                    Effect::RestrictViewer => self.entry.restrict_viewer(),
                    Effect::Show(..) => panic!("child confirmation restarted the open page"),
                    Effect::Bar => self.browse.bar(),
                    _ => {}
                }
            }
            assert!(!self.entry.approved());
            assert_eq!(visit, ui.visit());
            let current = ui.session().unwrap();
            assert!(current.fields()["profileIsChild"] == true);
            assert!(original.same_page_scope(&current));
        }
        self.drain();
        assert!(!self.pending.iter().any(|(_, work)| profile_read(work)));
    }
}

#[test]
fn same_child_scope_keeps_the_original_library_reply_in_both_orders() {
    for sidebar_first in [false, true] {
        let mut tv = Visits::new();
        let home = tv.legacy_home();
        tv.show("rails", "movies:5");
        tv.browse.bar();
        let bar = tv.take(profile_read).0;
        let libraries = tv.take(|w| matches!(w, Work::Silo { command, .. } if command["op"] == "libraries")).0;
        tv.f.reply(libraries, json!({"ok":[{"id":5,"name":"West","type":"mixed"}]}));
        let layout = tv.fetch("/library/5/layout").0;
        tv.double_child_report(home, bar, sidebar_first);
        tv.f.answer(layout, 404, json!({}));
        assert_eq!(tv.last("lead"), json!([["rails","movies:5"],["grid","browse:movies:5"]]));
        tv.drain();
        assert!(!tv.pending.iter().any(|(_, w)| matches!(w, Work::Fetch { url, .. } if url.contains("/library/5/layout"))));
    }
}

#[test]
fn same_child_scope_keeps_the_original_search_in_both_orders() {
    for sidebar_first in [false, true] {
        let mut tv = Visits::new();
        let home = tv.legacy_home();
        tv.show("grid", "search");
        tv.browse.bar();
        let bar = tv.take(profile_read).0;
        assert!(tv.browse.action("gridType", &[json!("north")]));
        tv.elapse(350);
        tv.answer("/catalog/search/capabilities", json!({}));
        let people = tv.take(|w| matches!(w, Work::Silo { command, .. } if command["op"] == "searchPeople")).0;
        tv.f.reply(people, json!({"error":{"status":404}}));
        tv.answer("/catalog/box-sets?", json!({"items":[]}));
        let titles = tv.fetch("/catalog?").0;
        tv.double_child_report(home, bar, sidebar_first);
        tv.f.answer(titles, 200, movie("north"));
        let grid = tv.last("grid");
        assert!(grid["query"] == "north" && grid["cards"][0]["id"] == "north");
    }
}
