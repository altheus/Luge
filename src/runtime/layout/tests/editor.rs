use super::*;
use crate::runtime::transport::Reply;

const FLAGS: &str = "/profile/sections/flags";
const SETTINGS: &str = "/profile/sections/settings?scope=home";
const RAW: &str = "/profile/sections?scope=home";
const LIBRARY: &str = "/profile/sections/settings?scope=library&library_id=7";

fn rows() -> Value {
    json!({"items":[{"id":"a","title":"A"},{"id":"b","title":"B","position":1}]})
}

impl Tv {
    fn open_editor(&mut self) -> u64 {
        self.visit("arrange");
        assert_eq!(self.page()["message"], "Loading Home sections...");
        self.f.operation("libraries").0
    }

    fn home(&mut self) {
        let menu = self.open_editor();
        self.f.reply(menu, json!({"ok":[{"id":7,"name":"Movies"}]}));
        assert_eq!(self.page()["pages"][1]["name"], "Movies");
        self.answer(FLAGS, json!({"scoped_override_replace":true}));
        self.answer(SETTINGS, rows());
    }

    fn snapshot(&mut self, current: Value, overrides: Value) {
        let settings = self.get(SETTINGS);
        let raw = self.get(RAW);
        self.f.answer(raw, 200, json!({"items":overrides}));
        self.f.answer(settings, 200, current);
    }

    fn put(&self) -> (u64, Value) {
        let (id, work) = self.f.fetch();
        let Work::Fetch { method:"PUT", url, body, .. } = work else { panic!("expected PUT") };
        assert_eq!(url, format!("{HOME}/api/v2{RAW}"));
        (id, serde_json::from_str(&body).unwrap())
    }

    fn cache(&self) {
        let who = self.f.client.session().unwrap();
        self.app.browse.with_home_cache(&who, |cache| {
            let rails = vec![
                json!({"id":"a","title":"A","items":[{"Name":"private"}]}),
                json!({"id":"b","title":"B","items":[{},{}]}),
            ];
            cache.store(&self.f.saved.store.borrow(), who.fields(), rails, 1);
            cache.outdate(who.fields());
        }).unwrap();
    }

    fn local(&self, data: Value) -> String {
        let key = layout::layout_key(&viewer());
        self.f.saved.store.borrow_mut().set(key.clone(), data.to_string());
        key
    }
}

#[test]
fn menu_is_independent_and_only_home_can_fall_back_to_local_rows() {
    let mut tv = Tv::new();
    tv.cache();
    tv.f.saved.store.borrow_mut().set("silo-webos-local-settings".into(),
        json!({"nav.show_audiobooks":false}).to_string());
    let menu = tv.open_editor();
    tv.answer(FLAGS, json!({}));
    tv.answer(SETTINGS, rows());
    let loaded = tv.page();
    assert_eq!(loaded["pages"], json!([]));
    assert_eq!(loaded["rows"][0]["detail"], "1 item");
    assert_eq!(loaded["rows"][1]["detail"], "2 items");
    assert!(!loaded.to_string().contains("private"));
    tv.f.reply(menu, json!({"ok":[{"id":2,"name":"Audio","type":"audio_books"},
        {"id":7,"name":"Movies","type":"movies","unused":"private"}]}));
    assert_eq!(tv.page()["pages"], json!([{"name":"Home","on":true},{"name":"Movies","on":false}]));
    tv.act("arrangePage", &[json!(1)]);
    assert_eq!(tv.page()["title"], "Movies");
    tv.answer(FLAGS, json!({}));
    let read = tv.get(LIBRARY);
    tv.f.answer(read, 404, json!({"message":"private"}));
    assert_eq!(tv.page()["message"], "Can't load these sections. Check the connection to Silo and try again.");
    tv.idle();
}

#[test]
fn local_server_uses_populated_home_rows_and_preserves_absent_choices() {
    let mut tv = Tv::new();
    let key = tv.local(json!({"order":["absent"],"hidden":["old"]}));
    tv.cache();
    let who = tv.f.client.session().unwrap();
    let cached = |tv: &Tv| tv.app.browse.cached_home_rails(&who).unwrap();
    let menu = tv.open_editor();
    tv.f.reply(menu, json!({"error":{"status":500}}));
    let flags = tv.get(FLAGS);
    tv.f.answer(flags, 404, Value::Null);
    tv.answer("/home/layout", json!({"sections":[{"id":"a","title":"A"},{"id":"b","title":"B"}]}));
    tv.answer("/images/capabilities", json!({}));
    for id in ["a", "b"] {
        tv.answer(&format!("/home/sections/{id}/items"),
            json!({"items":[{"id":"item","type":"movie","title":"private"}]}));
    }
    let frame = tv.page();
    assert_eq!(frame["rows"][0]["detail"], "1 item");
    assert!(!frame.to_string().contains("private"));
    tv.act("arrangeMove", &[json!("b"), json!(-1)]);
    assert_eq!(tv.page()["rows"][0]["id"], "b");
    assert_eq!(cached(&tv)[0]["id"], "b");
    tv.act("arrangeShow", &[json!("b")]);
    assert_eq!(tv.page()["rows"][0]["shown"], false);
    let saved = tv.f.saved.store.borrow().get(&key).unwrap();
    assert_eq!(serde_json::from_str::<Value>(&saved).unwrap(),
        json!({"order":["b","a","absent"],"hidden":["old","b"]}));
    let visible = cached(&tv);
    assert_eq!(visible.len(), 1);
    assert_eq!(visible[0]["id"], "a");
    assert_eq!(visible[0]["items"][0]["Name"], "private");
    tv.act("arrangeShow", &[json!("b")]);
    assert_eq!(tv.page()["rows"][0]["shown"], true);
    assert_eq!(cached(&tv), visible, "no invented cards before Home reloads");
    tv.cache();
    let reloaded = cached(&tv);
    assert_eq!(reloaded.len(), 2);
    assert_eq!(reloaded[0]["id"], "b");
    assert_eq!(reloaded[1]["id"], "a");
    tv.idle();
}

#[test]
fn migration_confirms_lost_response_once_and_projects_the_shared_snapshot() {
    let mut tv = Tv::new();
    tv.cache();
    let key = tv.local(json!({"order":["b","a"],"hidden":[]}));
    tv.home();
    tv.snapshot(rows(), json!([]));
    let (put, body) = tv.put();
    assert_eq!(body["listed_ids"], json!(["b","a"]));
    assert_eq!(body["overrides"][0]["id"].as_str().unwrap().len(), 32);
    tv.f.io.deliver(put, Reply::Http(None));
    tv.f.tasks.drain();
    assert!(tv.f.saved.store.borrow().get(&key).is_some());
    tv.answer(SETTINGS, json!({"items":[{"id":"b","title":"B"},{"id":"a","title":"A","position":1}]}));
    assert_eq!(tv.page()["rows"][0]["id"], "b");
    assert!(tv.f.saved.store.borrow().get(&key).is_none());
    let who = tv.f.client.session().unwrap();
    assert_eq!(tv.app.browse.cached_home_rails(&who).unwrap()[0]["id"], "b");
    assert!(tv.app.browse.recent_home_rails(&who).is_empty());
    tv.idle();
}

#[test]
fn failed_import_keeps_the_preference_and_never_switches_to_local_editing() {
    let mut tv = Tv::new();
    let key = tv.local(json!({"order":[],"hidden":["a"]}));
    tv.home();
    tv.snapshot(rows(), json!([]));
    let (put, _) = tv.put();
    tv.f.answer(put, 404, Value::Null);
    tv.answer(SETTINGS, rows());
    assert!(tv.page()["message"].as_str().unwrap().starts_with("Can't load"));
    assert!(tv.f.saved.store.borrow().get(&key).is_some());
    tv.idle();
}

#[test]
fn detached_edits_finish_before_a_return_to_the_same_scope() {
    let mut tv = Tv::new();
    tv.home();
    tv.page();
    tv.act("arrangeShow", &[json!("a")]);
    assert_eq!(tv.page()["rows"][0]["shown"], false);
    tv.snapshot(rows(), json!([]));
    let (first, body) = tv.put();
    assert_eq!(body["listed_ids"], json!(["a"]));
    tv.act("arrangeShow", &[json!("b")]);
    assert_eq!(tv.page()["rows"][1]["shown"], false);
    tv.visit("film");
    let menu = tv.open_editor();
    tv.f.reply(menu, json!({"error":{"status":500}}));
    tv.idle();
    tv.f.answer(first, 204, Value::Null);
    let mut confirmed = rows();
    confirmed["items"][0]["hidden"] = true.into();
    tv.snapshot(confirmed.clone(), body["overrides"].clone());
    let (second, edit) = tv.put();
    assert_eq!(edit["listed_ids"], json!(["b"]));
    tv.idle();
    tv.f.answer(second, 204, Value::Null);
    tv.answer(FLAGS, json!({}));
    confirmed["items"][1]["hidden"] = true.into();
    tv.answer(SETTINGS, confirmed);
    assert!(tv.page()["rows"].as_array().unwrap().iter().all(|r| r["shown"] == false));
    tv.idle();
}

#[test]
fn layout_picker_keeps_the_viewers_visible_library_order() {
    let mut tv = Tv::new();
    let menu = tv.open_editor();
    tv.f.reply(menu,json!({"ok":[{"id":3,"name":"Third","type":"movies"},{"id":1,"name":"First","type":"movies"}]}));
    let page = tv.page();
    let names = page["pages"].as_array().unwrap().iter().map(|p| p["name"].as_str().unwrap()).collect::<Vec<_>>();
    assert_eq!(names,["Home","Third","First"]);
}

#[test]
fn a_library_read_waits_for_home_and_a_late_conflict_does_not_replace_the_new_page() {
    let mut tv = Tv::new();
    tv.home();
    tv.page();
    tv.act("arrangeShow", &[json!("a")]);
    tv.page();
    tv.act("arrangePage", &[json!(1)]);
    assert_eq!(tv.page()["title"], "Movies");
    let settings = tv.get(SETTINGS);
    let raw = tv.get(RAW);
    tv.idle();
    tv.f.answer(settings, 200, rows());
    tv.f.answer(raw, 200, json!({"items":[{"section_id":"a","hidden":true}]}));
    assert!(matches!(tv.app.ui.take(), Some(Effect::Notice(words))
        if words.starts_with("The layout changed on another device.")));
    tv.answer(FLAGS, json!({}));
    tv.answer(LIBRARY, rows());
    assert_eq!(tv.page()["rows"][0]["detail"], "Visible");
    tv.idle();
}

#[test]
fn lost_unconfirmed_save_recovers_without_replaying_and_discards_dependent_edits() {
    let mut tv = Tv::new();
    tv.home();
    tv.page();
    tv.act("arrangeShow", &[json!("a")]);
    tv.page();
    tv.snapshot(rows(), json!([]));
    let (put, _) = tv.put();
    tv.act("arrangeMove", &[json!("b"), json!(-1)]);
    assert_eq!(tv.page()["rows"][0]["id"], "b");
    tv.f.answer(put, 503, Value::Null);
    tv.answer(SETTINGS, rows());
    assert_eq!(tv.page()["notice"], "Checking the last saved layout…");
    tv.answer(FLAGS, json!({}));
    tv.answer(SETTINGS, rows());
    let actual = tv.page();
    assert_eq!(actual["rows"][0]["id"], "a");
    assert_eq!(actual["rows"][0]["shown"], true);
    assert_eq!(actual["notice"], "Couldn't save the changes. Showing the last confirmed layout.");
    tv.idle();
}

#[test]
fn a_changed_login_cannot_trigger_a_check_read_recovery_or_a_queued_save() {
    for (field, value) in [
        ("serverUrl", json!("https://other.test")), ("userId", json!("other")),
        ("profileId", json!("two")), ("profileToken", json!("changed")),
        ("profileIsChild", json!(true)), ("temporary", json!({"ended":false})),
        ("forget", Value::Null),
    ] {
        let mut tv = Tv::new();
        tv.home();
        tv.page();
        tv.act("arrangeShow", &[json!("a")]);
        tv.page();
        tv.snapshot(rows(), json!([]));
        let (put, _) = tv.put();
        tv.act("arrangeShow", &[json!("b")]);
        tv.page();
        if field == "forget" {
            tv.app.forget();
        } else {
            let mut session = viewer();
            session[field] = value;
            tv.f.replace(session);
        }
        tv.f.answer(put, 503, Value::Null);
        tv.act("arrangeShow", &[json!("b")]);
        tv.idle();
    }
}

#[test]
fn rotation_during_read_keeps_the_viewer_but_a_proof_change_blocks_import() {
    let mut tv = Tv::new();
    let key = tv.local(json!({"order":[],"hidden":["a"]}));
    let menu = tv.open_editor();
    let first = tv.get(FLAGS);
    tv.f.answer(first, 401, Value::Null);
    let renew = tv.f.operation("renew").0;
    tv.f.reply(renew, json!({"ok":{"accessToken":"renewed","refreshToken":"replacement"}}));
    tv.answer(FLAGS, json!({}));
    tv.answer(SETTINGS, rows());
    let settings = tv.get(SETTINGS);
    let raw = tv.get(RAW);
    tv.f.answer(raw, 200, json!({"items":[]}));
    let mut changed = tv.f.saved.active().unwrap();
    changed["profileToken"] = "new-proof".into();
    tv.f.replace(changed);
    tv.f.answer(settings, 200, rows());
    tv.f.reply(menu, json!({"ok":[{"id":7,"name":"Old"}]}));
    assert!(tv.f.saved.store.borrow().get(&key).is_some());
    tv.idle();
}

#[test]
fn library_custom_save_preserves_the_recipe_and_refreshes_titles_without_touching_home() {
    let mut tv = Tv::new();
    tv.cache();
    tv.home();
    tv.page();
    tv.act("arrangePage", &[json!(1)]);
    tv.page();
    let mut custom = rows();
    custom["items"][0]["is_custom"] = true.into();
    tv.answer(FLAGS, json!({"scoped_override_replace":true}));
    tv.answer(LIBRARY, custom.clone());
    tv.page();
    tv.act("arrangeShow", &[json!("a")]);
    tv.page();
    tv.answer(LIBRARY, custom.clone());
    let path = "/profile/sections?scope=library&library_id=7";
    tv.answer(path, json!({"items":[{"id":"a","recipe":{"kind":"recent"},"updated_at":"old"}]}));
    let (id, work) = tv.f.fetch();
    let Work::Fetch { method:"PUT", url, body, .. } = work else { panic!("expected library PUT") };
    assert_eq!(url, format!("{HOME}/api/v2{path}"));
    assert_eq!(serde_json::from_str::<Value>(&body).unwrap(), json!({
        "listed_ids":["a"],"overrides":[{"id":"a","recipe":{"kind":"recent"},"hidden":true}]
    }));
    tv.f.answer(id, 204, Value::Null);
    custom["items"][0]["title"] = "Renamed".into();
    custom["items"][0]["hidden"] = true.into();
    tv.answer(LIBRARY, custom);
    assert_eq!(tv.page()["rows"][0]["title"], "Renamed");
    let who = tv.f.client.session().unwrap();
    assert_eq!(tv.app.browse.cached_home_rails(&who).unwrap().len(), 2);
    tv.idle();
}

#[test]
fn local_layout_preserves_owner_watch_confirmation_and_read_age() {
    use crate::runtime::catalog::{episodes::WatchMark, home::HomeCache};
    use crate::store::Store;
    let owner = json!({"serverUrl":"https://one.test","profileId":"one","userId":"reader"});
    let mut cache = HomeCache::default();
    let before = cache.store(&Store::default(), &owner, vec![
        json!({"id":"a","items":[{"Id":"first"}]}),
        json!({"id":"b","items":[{"Id":"second","Name":"original"}]}),
    ], 1);
    let mark = WatchMark::new(&before[1]["items"][0], "second", true);
    let pending = cache.prepare_mark(&owner, &mark).unwrap();
    let local = json!({"order":["b","a"],"hidden":["a"]});
    for (field, value) in [("profileId", json!("two")), ("userId", json!("other")),
                           ("serverUrl", json!("https://two.test")), ("temporary", json!(true))] {
        let mut other = owner.clone();
        other[field] = value;
        cache.update_local(&other, &local);
        assert!(cache.cached(&other).is_none());
        assert_eq!(cache.cached(&owner).unwrap(), before.as_slice());
    }
    cache.update_local(&owner, &local);
    assert!(pending.upgrade().is_some());
    assert_eq!(cache.recent(&owner, 600_000).unwrap(), &before[1..]);
    assert!(cache.recent(&owner, 600_001).is_none());
    cache.mark(&owner, &mark, Some(7));
    cache.update_local(&owner, &json!({"order":["a","b"],"hidden":[]}));
    let mut incoming = before.clone();
    cache.reconcile_mark(&owner, 7, &before, &mut incoming);
    assert_eq!(incoming[1]["items"][0]["UserData"]["Played"], true);
    assert_eq!(cache.cached(&owner).unwrap()[0]["items"][0]["Name"], "original");
}
