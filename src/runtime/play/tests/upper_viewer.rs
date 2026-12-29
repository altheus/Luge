use super::*;
use crate::{runtime::client::fixture::{self, HOME}, store::Store};

fn slot() -> String { format!("luge-upper-v1|{}", json!([HOME,"reader","one"])) }

fn look() -> Value {
    json!({"size":"extra_large","font":"arimo","edge":"thick_outline",
           "background":"translucent","color":"yellow"})
}

fn step(n: u64, key: &str, ms: i32) -> Value {
    json!({"is":"upperPrefs","n":n,"key":key,"delay_ms":ms})
}

fn open(play: &Rc<Play>, host: &Bridge, who: Session) -> Value {
    play.start_ready(who, movie(), json!(0), json!({}), watch());
    host.last("open")["upperPrefs"].clone()
}

fn saved(f: &Fixture) -> Value {
    serde_json::from_str(&f.saved.store.borrow().get(&slot()).unwrap()).unwrap()
}

#[test]
fn upper_viewer_reload_partial_edits_and_track_reset_never_select() {
    let (f, play, host, who) = setup();
    let (a, b) = ("a".repeat(64), "b".repeat(64));
    assert_eq!(open(&play, &host, who.clone()), json!({}));
    play.event(&step(1, &a, -60_000));
    play.event(&json!({"is":"upperPrefs","n":1,"key":a,"style":look()}));
    play.event(&step(1, &b, 60_000));
    let expected = json!({"style":look(),"offsets_ms":{(a.clone()):-60_000,(b.clone()):60_000}});
    assert_eq!(saved(&f), expected);
    assert_eq!(open(&play, &host, who), expected);
    assert_eq!(host.last("open")["choices"], json!({}));
    play.event(&step(2, &a, 0));
    assert_eq!(saved(&f), json!({"style":look(),"offsets_ms":{(b.clone()):60_000}}));
    play.event(&step(2, &b, 0));
    assert_eq!(saved(&f), json!({"style":look()}));
    assert!(host.all("log").is_empty());
}

#[test]
fn upper_viewer_stale_run_viewer_proof_and_closed_session_are_inert() {
    let key = "c".repeat(64);
    for case in ["replaced", "viewer", "proof", "closed", "unknown"] {
        let (f, play, host, who) = setup();
        open(&play, &host, who.clone());
        let mut event = step(1, &key, 700);
        match case {
            "replaced" => { open(&play, &host, who); }
            "viewer" => play.ui.forget(),
            "proof" => {
                let mut other = viewer();
                other["profileToken"] = "synthetic-replacement".into();
                f.replace(other);
            }
            "closed" => play.drop_play(false),
            _ => event["n"] = json!(999),
        }
        play.event(&event);
        assert!(f.saved.store.borrow().get(&slot()).is_none(), "{case}");
    }
}

#[test]
fn upper_viewer_identity_comes_only_from_the_live_account_and_mount() {
    let (f, play, host, who) = setup();
    let key = "d".repeat(64);
    open(&play, &host, who);
    play.event(&step(1, &key, 900));
    let original = saved(&f);
    for (field, value) in [("profileId","two"), ("userId","another"),
                           ("serverUrl","https://silo.test:8443/media"),
                           ("serverUrl","https://silo.test:8443/Media.extra")] {
        let mut other = viewer();
        other[field] = value.into();
        f.replace(other.clone());
        assert_eq!(open(&play, &host, play.ui.session().unwrap()), json!({}));
        let n = play.active.get().unwrap();
        let mut edit = step(n, &key, -300);
        edit["profileId"] = "one".into();
        edit["server"] = HOME.into();
        play.event(&edit);
        let other_slot = format!("luge-upper-v1|{}", json!([other["serverUrl"],other["userId"],other["profileId"]]));
        assert!(f.saved.store.borrow().get(&other_slot).is_some());
        assert_eq!(saved(&f), original);
    }
    let mut same = viewer();
    same["serverUrl"] = format!("{HOME}///").into();
    f.replace(same);
    assert_eq!(open(&play, &host, play.ui.session().unwrap()), original);
}

#[test]
fn upper_viewer_loan_and_missing_profile_neither_read_nor_write() {
    for borrowed in [true, false] {
        let (f, play, host, _) = setup();
        let seed = json!({"style":look()}).to_string();
        f.saved.store.borrow_mut().set(slot(), seed.clone());
        let who = if borrowed {
            f.client.loan(fixture::as_loan(viewer()), Rc::new(|| {})).unwrap()
        } else {
            let mut none = viewer();
            none["profileId"] = Value::Null;
            none["profileToken"] = Value::Null;
            f.replace(none);
            play.ui.session().unwrap()
        };
        assert_eq!(open(&play, &host, who), json!({}));
        play.event(&step(1, &"e".repeat(64), 100));
        let store = f.saved.store.borrow();
        assert!(store.get(&slot()).as_ref() == Some(&seed));
        assert_eq!(store.keys().iter().filter(|k| k.starts_with("luge-upper-v1|")).count(), 1);
    }
}

#[test]
fn upper_viewer_invalid_digests_styles_and_delays_cannot_partially_write() {
    let (f, play, host, who) = setup();
    let key = "a".repeat(64);
    f.saved.store.borrow_mut().set(slot(), "broken".into());
    assert_eq!(open(&play, &host, who.clone()), json!({}));
    for bad in ["A".repeat(64), "0".repeat(63), "1".repeat(65), "g".repeat(64)] {
        play.event(&step(1, &bad, 200));
    }
    for bad in [json!(-60001), json!(60001), json!(1.5), json!("100"), Value::Null] {
        play.event(&json!({"is":"upperPrefs","n":1,"key":key,"delay_ms":bad,"style":look()}));
    }
    for bad in [json!({"position":"top"}), json!(["small","white","inter","none","off"]), Value::Null] {
        play.event(&json!({"is":"upperPrefs","n":1,"key":key,"delay_ms":500,"style":bad}));
    }
    assert!(f.saved.store.borrow().get(&slot()).as_deref() == Some("broken"));
    let bad = json!({"offsets_ms":{(key.clone()):0,"wrong":123},"style":{"color":"red"},"selection":3});
    f.saved.store.borrow_mut().set(slot(), bad.to_string());
    assert_eq!(open(&play, &host, who), json!({}));
    play.event(&step(2, &key, 500));
    play.event(&step(2, &key, 0));
    assert!(f.saved.store.borrow().get(&slot()).is_none());
}

#[test]
fn upper_viewer_bounded_offsets_preserve_update_and_newest_insertion() {
    let (f, play, host, who) = setup();
    open(&play, &host, who);
    for i in 1..=128 { play.event(&step(1, &format!("{i:064x}"), 100)); }
    play.event(&step(1, &format!("{:064x}", 2), 300));
    assert_eq!(saved(&f)["offsets_ms"].as_object().unwrap().len(), 128);
    play.event(&step(1, &"0".repeat(64), 500));
    let data = saved(&f);
    let map = data["offsets_ms"].as_object().unwrap();
    assert_eq!(map.len(), 128);
    assert!(!map.contains_key(&format!("{:064x}", 1)));
    assert_eq!(map[&format!("{:064x}", 2)], 300);
    assert_eq!(map[&"0".repeat(64)], 500);
}

#[test]
fn upper_viewer_failed_store_save_retries_and_reopens() {
    use std::{fs, path::PathBuf};
    struct Dir(PathBuf);
    impl Drop for Dir {
        fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
    }
    let path = std::env::temp_dir().join(format!("upper-viewer-{}", std::process::id()));
    fs::create_dir(&path).unwrap();
    let dir = Dir(path);
    let file = dir.0.join("prefs");
    let blocked = dir.0.join("prefs.new");
    let (f, play, host, who) = setup();
    let mut store = Store::open(vec![file.clone()]);
    fixture::seed(&mut store, viewer());
    store.save();
    f.saved.store.replace(store);
    open(&play, &host, who);
    let key = "b".repeat(64);
    play.event(&step(1, &key, 350));
    fs::create_dir(&blocked).unwrap();
    f.saved.store.borrow_mut().save();
    assert!(Store::open(vec![file.clone()]).get(&slot()).is_none());
    fs::remove_dir(blocked).unwrap();
    f.saved.store.borrow_mut().save();
    let (next, player, bridge, owner) = setup();
    next.saved.store.replace(Store::open(vec![file]));
    assert_eq!(open(&player, &bridge, owner), json!({"offsets_ms":{(key):350}}));
}
