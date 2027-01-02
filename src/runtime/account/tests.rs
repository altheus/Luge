//! Synthetic v1 snapshots only. Keep complete sessions, grants and PIN
//! records out of assertion diffs, even when testing a failed save.
use super::*;
use child::{Check, StartCheck};
use serde_json::json;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

const SERVERS: &str = "silo-webos-servers-v1";
const SELECTED: &str = "silo-webos-active-server-v1";
const HOME: &str = "https://home.test/Library";
const AWAY: &str = "https://away.test";
const PIN: &str = "silo-webos-child-pin-v1";
const TRIES: &str = "silo-webos-child-pin-tries-v1";
const HELD: &str = "silo-webos-child-held-v1";

struct Disk(PathBuf);

impl Disk {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("luge-account-{}-{id}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }

    fn open(&self) -> Store {
        Store::open(vec![self.0.join("prefs")])
    }

    fn block(&self) {
        fs::create_dir(self.0.join("prefs.new")).unwrap();
    }

    fn allow(&self) {
        fs::remove_dir(self.0.join("prefs.new")).unwrap();
    }
}

impl Drop for Disk {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn login(url: &str, user: &str) -> Value {
    json!({"userId":user, "serverUrl":url, "username":"Viewer",
        "accessToken":"runtime-only", "refreshToken":"initial"})
}

fn row(id: &str, url: &str) -> Value {
    let mut session = login(url, "viewer");
    session["accessToken"] = json!("");
    session["profileId"] = json!("p");
    session["profileToken"] = json!("synthetic");
    session["profileIsChild"] = json!(true);
    session["profileMetadataLoaded"] = json!(true);
    session["extension"] = json!([7]);
    let local = format!("local-{id}");
    json!({"id":id, "url":url, "lastUsedAt":1, "name":"Test", "extension":false,
        "activeAccountId":local, "accounts":[{"id":local, "userId":"viewer",
        "username":"Name", "lastUsedAt":1, "extension":2, "session":session}]})
}

fn fixture() -> (Disk, Store, Registry) {
    let disk = Disk::new();
    let mut store = disk.open();
    store.set(SERVERS.into(), json!([row("one", HOME), row("two", AWAY)]).to_string());
    store.set(SELECTED.into(), "one".into());
    store.set("silo-webos-local-settings".into(), "keep".into());
    store.save();
    (disk, store, Registry::default())
}

fn active(reg: &mut Registry, store: &Store) -> Value {
    reg.active(store).unwrap().unwrap()["session"].clone()
}

fn pair(token: &str) -> Value {
    json!({"accessToken":"runtime-only", "refreshToken":token})
}

#[test]
fn renaming_a_server_updates_only_its_display_name() {
    let (_disk, mut store, mut reg) = fixture();
    let before = reg.active(&store).unwrap().unwrap();
    let original = json!(reg.all(&store).unwrap());
    assert!(matches!(reg.rename_server(&mut store, "two", HOME, "Test", "Other"), Err(Error::Changed)));
    reg.rename_server(&mut store, "two", AWAY, "Test", "  Film room  ").unwrap();
    assert_eq!(reg.active(&store).unwrap(), Some(before));
    let after = reg.all(&store).unwrap();
    let renamed = after.iter().find(|row| row["id"] == "two").unwrap();
    assert_eq!(renamed["name"], "Film room");
    let mut renamed = renamed.clone();
    renamed["name"] = json!("Test");
    assert_eq!(&renamed, original.as_array().unwrap().iter().find(|row| row["id"] == "two").unwrap());
    assert!(matches!(reg.rename_server(&mut store, "two", AWAY, "Test", "Other"), Err(Error::Changed)));
}

#[test]
fn legacy_adoption_retries_without_reading_or_destroying_an_opaque_sibling() {
    let (disk, mut store, mut reg) = fixture();
    let mut first = row("one", HOME);
    let mut old = remove(&mut first, "accounts").unwrap()[0]["session"].clone();
    remove(&mut old, "profileIsChild");
    remove(&mut old, "profileMetadataLoaded");
    old["accessToken"] = json!("runtime-only");
    first["session"] = old;
    remove(&mut first, "activeAccountId");
    let mut second = row("two", AWAY);
    remove(&mut second["accounts"][0]["session"], "refreshToken");
    let original = json!([first, second, {"id":"three", "url":"https://other.test", "accounts":null}]).to_string();
    store.set(SERVERS.into(), original.clone());
    store.save();
    disk.block();
    assert_eq!(reg.migrate_sign_ins(&mut store), Err(Error::Save));
    assert!(disk.open().get(SERVERS).unwrap() == original);
    disk.allow();
    reg.migrate_sign_ins(&mut store).unwrap();
    assert!(active(&mut reg, &store)["accessToken"] == "runtime-only");
    let file = disk.open();
    let raw = file.get(SERVERS).unwrap();
    assert!(!raw.contains("runtime-only"));
    let rows: Value = serde_json::from_str(&raw).unwrap();
    assert!(rows[0]["activeAccountId"] == "acct-one");
    assert!(rows[1]["accounts"][0]["session"]["extension"] == json!([7]));
    assert!(rows[2].get("activeAccountId").is_none());
    let mut restart = Registry::default();
    assert!(restart.session_for(&file, AWAY, "viewer").unwrap().is_none());
    let viewer = active(&mut restart, &file);
    assert!(viewer.get("profileIsChild").is_none() && profile::childs_app(&viewer));
    assert!(viewer["accessToken"] == "");
}

#[test]
fn current_registry_is_untouched_on_boot_and_bad_input_is_never_replaced() {
    let (disk, mut store, mut reg) = fixture();
    let original = format!("  {}", store.get(SERVERS).unwrap());
    store.set(SERVERS.into(), original.clone());
    disk.block();
    reg.migrate_sign_ins(&mut store).unwrap();
    assert!(store.get(SERVERS).unwrap() == original);
    for broken in ["{", "{}", "[null]", r#"[{"accounts":"opaque"}]"#] {
        store.set(SERVERS.into(), broken.into());
        assert_eq!(reg.migrate_sign_ins(&mut store), Err(Error::InvalidRegistry));
        assert!(child::install_login(&mut reg, &mut store, &login(HOME, "viewer"), None, 5).is_err());
        assert!(store.get(SERVERS).unwrap() == broken);
    }
}

#[test]
fn account_binding_hides_cross_origin_wrong_user_and_phone_rows() {
    let (_disk, mut store, mut reg) = fixture();
    for (field, value) in [("serverUrl", json!(HOME.to_lowercase())), ("userId", json!("another")),
                           ("temporary", json!({"ended":false}))] {
        let mut first = row("one", HOME);
        first["accounts"][0]["session"][field] = value;
        store.set(SERVERS.into(), json!([first]).to_string());
        assert!(active(&mut reg, &store).is_null());
        assert!(reg.session_for(&store, HOME, "viewer").unwrap().is_none());
    }
    let mut borrowed = login(HOME, "viewer");
    borrowed["temporary"] = json!({});
    assert_eq!(child::install_login(&mut reg, &mut store, &borrowed, None, 1), Err(Error::Temporary));
    assert!(matches!(reg.add_sign_in(&mut store, &borrowed, true, 1), Err(Error::Temporary)));
    assert_eq!(reg.expire_session(&mut store, &borrowed).unwrap(), Renewal::Obsolete);
    assert_eq!(reg.renew_session(&mut store, &borrowed, &pair("next")).unwrap(), Renewal::Obsolete);
}

#[test]
fn picker_commits_destination_and_profile_reset_or_keeps_the_old_owner() {
    let (disk, mut store, mut reg) = fixture();
    let mut away = row("two", AWAY);
    away["accounts"][0]["session"]["accessToken"] = json!("legacy");
    away["accounts"][0]["session"]["profileName"] = json!("Old");
    store.set(SERVERS.into(), json!([row("one", HOME), away]).to_string());
    store.save();
    let before = store.get(SERVERS);
    disk.block();
    let pick = |r: &mut Registry, s: &mut Store| r.activate_account(s, "two", "local-two", Selection::ChooseProfile, 5);
    assert!(matches!(pick(&mut reg, &mut store), Err(Error::Save)));
    assert!(store.get(SERVERS) == before && disk.open().get(SERVERS) == before);
    assert!(active(&mut reg, &store)["serverUrl"] == HOME);
    disk.allow();
    let now = pick(&mut reg, &mut store).unwrap().unwrap();
    assert!(now["session"]["accessToken"] == "legacy");
    let file = disk.open();
    assert!(!file.get(SERVERS).unwrap().contains("legacy"));
    let current = active(&mut Registry::default(), &file);
    assert!(current["serverUrl"] == AWAY && current["accessToken"] == "");
    assert!(current.as_object().unwrap().keys().all(|k| !k.starts_with("profile")));
    assert!(reg.session_for(&store, HOME, "viewer").unwrap().unwrap()["profileId"] == "p");
    reg.clear_session(&mut store, AWAY, None).unwrap();
    let expired = pick(&mut reg, &mut store).unwrap().unwrap();
    assert!(expired.get("session").is_none());
    assert_eq!(reg.saved_accounts(&store).unwrap(), 2);
}

#[test]
fn add_and_restore_preserve_scope_local_ids_extensions_and_nulls() {
    let (disk, mut store, mut reg) = fixture();
    let mut next = login(HOME, "viewer");
    next["extra"] = Value::Null;
    let id = reg.add_sign_in(&mut store, &next, true, 3).unwrap();
    assert!(id == "local-one");
    let saved = active(&mut reg, &store);
    assert!(saved.get("profileId").is_none() && saved.get("profileToken").is_none());
    assert!(saved.get("extra") == Some(&Value::Null) && saved["extension"] == json!([7]));
    let other = reg.add_sign_in(&mut store, &login(HOME, "other"), false, 4).unwrap();
    assert!(other.starts_with("acct-") && other.len() == 37);
    assert!(active(&mut reg, &store)["userId"] == "viewer");
    let new = reg.upsert(&mut store, " https://HOST.test:81/Base/// ", None, 7).unwrap();
    assert!(new["name"] == "host.test" && new["url"] == "https://HOST.test:81/Base");
    let latest = reg.all(&store).unwrap();
    assert!(latest[0]["id"] == new["id"]);
    reg.activate(&mut store, "one", 9).unwrap();
    let restored = reg.activate_account(&mut store, "one", &other, Selection::Restore, 10).unwrap().unwrap();
    assert!(restored["session"]["userId"] == "other" && restored["extension"] == false);
    assert!(restored["accounts"][0]["extension"] == 2);
    assert!(!disk.open().get(SERVERS).unwrap().contains("runtime-only"));
    reg.remove(&mut store, "one").unwrap();
    assert!(reg.active(&store).unwrap().is_none() && disk.open().get(SELECTED).is_none());
}

#[test]
fn retry_uses_original_grant_across_two_rotations_and_a_ten_second_backoff() {
    let (disk, mut store, mut reg) = fixture();
    let old = active(&mut reg, &store);
    let before = store.get(SERVERS);
    disk.block();
    assert_eq!(reg.renew_session(&mut store, &old, &pair("one")).unwrap(), Renewal::DeferredRenewal);
    let first = active(&mut reg, &store);
    assert!(first["accessToken"] == "runtime-only" && first["refreshToken"] == "one");
    assert_eq!(reg.renew_session(&mut store, &first, &pair("two")).unwrap(), Renewal::DeferredRenewal);
    assert_eq!(reg.replace_profile(&mut store, &old, &old, 6), Err(Error::Changed));
    reg.retry_renewals(&mut store, 100).unwrap();
    disk.allow();
    reg.retry_renewals(&mut store, 10_099).unwrap();
    assert!(store.get(SERVERS) == before && disk.open().get(SERVERS) == before);
    reg.retry_renewals(&mut store, 10_100).unwrap();
    let file = disk.open();
    assert!(!file.get(SERVERS).unwrap().contains("runtime-only"));
    let mut restart = Registry::default();
    let now = active(&mut restart, &file);
    assert!(now["refreshToken"] == "two" && now["accessToken"] == "" && now["profileToken"] == "synthetic");
    let other = restart.session_for(&file, AWAY, "viewer").unwrap().unwrap();
    assert!(other["refreshToken"] == "initial");
}

#[test]
fn refusal_during_outage_hides_the_proof_and_a_switch_flushes_expiry() {
    let (disk, mut store, mut reg) = fixture();
    let old = active(&mut reg, &store);
    disk.block();
    assert_eq!(reg.renew_session(&mut store, &old, &pair("now-refused")).unwrap(), Renewal::DeferredRenewal);
    let stale = active(&mut reg, &store);
    assert_eq!(reg.expire_session(&mut store, &stale).unwrap(), Renewal::DeferredExpiry);
    assert!(active(&mut reg, &store).is_null());
    assert_eq!(reg.replace_profile(&mut store, &stale, &stale, 2), Err(Error::Changed));
    disk.allow();
    reg.activate(&mut store, "two", 3).unwrap();
    let file = disk.open();
    assert!(Registry::default().session_for(&file, HOME, "viewer").unwrap().is_none());
    assert!(active(&mut reg, &file)["serverUrl"] == AWAY);
}

#[test]
fn later_selection_survives_a_delayed_grant_and_a_failed_interactive_write() {
    let (disk, mut store, mut reg) = fixture();
    let old = active(&mut reg, &store);
    reg.activate(&mut store, "two", 3).unwrap();
    disk.block();
    assert_eq!(reg.renew_session(&mut store, &old, &pair("updated")).unwrap(), Renewal::DeferredRenewal);
    assert_eq!(child::install_login(&mut reg, &mut store, &login(HOME, "other"), None, 4), Err(Error::Save));
    assert!(active(&mut reg, &store)["serverUrl"] == AWAY);
    assert!(reg.session_for(&store, HOME, "other").unwrap().is_none());
    disk.allow();
    reg.activate(&mut store, "one", 5).unwrap();
    let current = active(&mut reg, &store);
    let tile = json!({"id":"next","name":"Next","isChild":false,"hasPin":true});
    reg.select_profile(&mut store, &current, &tile, Some("next-proof"), 6).unwrap();
    let now = active(&mut Registry::default(), &disk.open());
    assert!(now["refreshToken"] == "updated" && now["profileToken"] == "next-proof");
    assert!(now["profileId"] == "next" && now["accessToken"] == "");
}

#[test]
fn no_revival_after_login_clear_account_or_server_removal() {
    for action in ["login", "clear", "account", "server", "replaced-on-disk"] {
        let (disk, mut store, mut reg) = fixture();
        let old = active(&mut reg, &store);
        disk.block();
        assert_eq!(reg.renew_session(&mut store, &old, &pair("unsaved")).unwrap(), Renewal::DeferredRenewal);
        let stale = active(&mut reg, &store);
        disk.allow();
        match action {
            "login" => {
                let mut next = login(HOME, "viewer");
                next["refreshToken"] = json!("new");
                child::install_login(&mut reg, &mut store, &next, None, 3).unwrap();
            }
            "clear" => reg.clear_session(&mut store, HOME, Some("viewer")).unwrap(),
            "account" => reg.remove_account(&mut store, HOME, None).unwrap(),
            "server" => reg.remove(&mut store, "one").unwrap(),
            _ => {
                let mut first = row("one", HOME);
                first["accounts"][0]["session"]["refreshToken"] = json!("new");
                store.set(SERVERS.into(), json!([first]).to_string());
                store.save();
            }
        }
        reg.retry_renewals(&mut store, 1).unwrap();
        for owner in [&stale, &old] {
            assert_eq!(reg.expire_session(&mut store, owner).unwrap(), Renewal::Obsolete);
            assert_eq!(reg.renew_session(&mut store, owner, &pair("late")).unwrap(), Renewal::Obsolete);
        }
        let current = reg.session_for(&store, HOME, "viewer").unwrap();
        if action == "login" || action == "replaced-on-disk" {
            let session = current.unwrap();
            assert!(session["refreshToken"] == "new");
            if action == "replaced-on-disk" {
                assert!(session["accessToken"] == "");
            }
        } else {
            assert!(current.is_none());
        }
        assert!(!disk.open().get(SERVERS).unwrap().contains("unsaved"));
    }
}

fn check(store: &mut Store, input: &str, now: u64) -> Result<Check> {
    match child::begin_check(store, input, now)? {
        StartCheck::Done(result) => Ok(result),
        StartCheck::Derive(work) => work.run().finish_check(store),
    }
}

fn set_pin(store: &mut Store) -> Result<()> {
    child::begin_set(store, &"4".repeat(4))?.run().finish_set(store)
}

#[test]
fn pin_proof_and_wait_survive_restart_clock_rollback_and_write_failure() {
    let (disk, mut store, _reg) = fixture();
    assert!(!child::valid_pin("１２３４") && !child::valid_pin("123") && !child::valid_pin("12345"));
    assert!(child::take_pin_offer(&mut store) && !child::take_pin_offer(&mut store));
    let work = child::begin_set(&store, &"4".repeat(4)).unwrap().run();
    disk.block();
    assert_eq!(work.finish_set(&mut store), Err(Error::Save));
    assert!(!child::pin_set(&store));
    disk.allow();
    set_pin(&mut store).unwrap();
    let proof: Value = serde_json::from_str(&store.get(PIN).unwrap()).unwrap();
    assert!(proof["iterations"] == 100_000);
    assert!(data_encoding::BASE64.decode(proof["salt"].as_str().unwrap().as_bytes()).unwrap().len() == 16);
    disk.block();
    assert_eq!(check(&mut store, &"4".repeat(4), 5000), Err(Error::Save));
    assert_eq!(child::clear_pin(&mut store), Err(Error::Save));
    assert!(child::pin_set(&store));
    disk.allow();
    assert_eq!(check(&mut store, &"3".repeat(4), 5000), Ok(Check::Denied { wait_ms: 0 }));
    for n in 2..=5 {
        assert_eq!(check(&mut store, "invalid", 5000), Ok(Check::Denied { wait_ms: child::wait_after(n) }));
    }
    let mut store = disk.open();
    assert_eq!(child::pin_wait_left(&store, 4000), 30_000);
    assert_eq!(check(&mut store, &"4".repeat(4), 5001), Ok(Check::Denied { wait_ms: 29_999 }));
    assert_eq!(child::pin_wait_left(&store, 5000 + 86_400_000), 0);
    let StartCheck::Derive(work) = child::begin_check(&mut store, &"4".repeat(4), 35_000).unwrap()
        else { panic!("expected proof work") };
    disk.block();
    assert_eq!(work.run().finish_check(&mut store), Err(Error::Save));
    disk.allow();
    assert_eq!(child::pin_wait_left(&disk.open(), 35_000), 60_000);
    assert_eq!(check(&mut store, &"4".repeat(4), 95_000), Ok(Check::Passed));
    assert!(disk.open().get(TRIES).is_none());
    assert_eq!((4..=11).map(child::wait_after).collect::<Vec<_>>(),
        [0, 30_000, 60_000, 300_000, 900_000, 1_800_000, 3_600_000, 3_600_000]);
}

#[test]
fn obsolete_pin_results_cannot_reset_another_attempt_or_approve_another_prompt() {
    let (_disk, mut store, _reg) = fixture();
    set_pin(&mut store).unwrap();
    let mut prompts = child::Prompts::default();
    let first = prompts.ask(false).unwrap();
    assert!(prompts.ask(true).is_none());
    let StartCheck::Derive(work) = prompts.submit(&mut store, first, &"4".repeat(4), 1).unwrap()
        else { panic!("expected proof work") };
    assert!(prompts.withdraw(first));
    let second = prompts.ask(false).unwrap();
    assert!(!prompts.withdraw(first));
    assert!(matches!(prompts.submit(&mut store, first, "bad", 2), Err(Error::Changed)));
    assert_eq!(prompts.finish(&mut store, second, work.run()), Err(Error::Changed));
    let request = prompts.current().unwrap();
    assert!(request.id == second && !request.can_forget);
    let StartCheck::Derive(work) = prompts.submit(&mut store, second, &"4".repeat(4), 3).unwrap()
        else { panic!("expected proof work") };
    assert_eq!(check(&mut store, "bad", 4), Ok(Check::Denied { wait_ms: 0 }));
    assert_eq!(prompts.finish(&mut store, second, work.run()), Err(Error::Changed));
    assert!(store.get(TRIES).is_some());
    let StartCheck::Derive(work) = prompts.submit(&mut store, second, &"4".repeat(4), 5).unwrap()
        else { panic!("expected proof work") };
    store.set(PIN.into(), "damaged".into());
    assert_eq!(prompts.finish(&mut store, second, work.run()), Err(Error::Changed));
    assert_eq!(check(&mut store, &"4".repeat(4), 6), Ok(Check::Denied { wait_ms: 30_000 }));
    assert!(child::pin_set(&store));
}

#[test]
fn expired_child_recovery_requires_same_account_and_a_successful_save() {
    let (disk, mut store, mut reg) = fixture();
    set_pin(&mut store).unwrap();
    let current = active(&mut reg, &store);
    child::note_current_profile(&mut reg, &mut store).unwrap();
    assert_eq!(reg.expire_session(&mut store, &current).unwrap(), Renewal::Saved);
    let mut store = disk.open();
    assert!(child::leaving_needs_pin(&store, None));
    child::clear_pin_without_accounts(&mut reg, &mut store).unwrap();
    assert!(child::pin_set(&store));
    let owner = child::Owner::capture(&store, None).unwrap();
    for other in [login(&HOME.to_lowercase(), "viewer"), login(HOME, "someone else")] {
        assert_eq!(child::install_login(&mut reg, &mut store, &other, None, 2), Err(Error::Locked));
        assert_eq!(child::install_login(&mut reg, &mut store, &other, Some(&owner), 2), Err(Error::Locked));
    }
    let right = login(&format!("{HOME}/"), "viewer");
    let mut invalid = right.clone();
    remove(&mut invalid, "accessToken");
    assert_eq!(child::install_login(&mut reg, &mut store, &invalid, Some(&owner), 3), Err(Error::InvalidIdentity));
    let proof = store.get(PIN).unwrap();
    store.set(PIN.into(), "replaced".into());
    assert_eq!(child::install_login(&mut reg, &mut store, &right, Some(&owner), 3), Err(Error::Locked));
    store.set(PIN.into(), proof);
    disk.block();
    assert_eq!(child::install_login(&mut reg, &mut store, &right, Some(&owner), 3), Err(Error::Save));
    assert!(child::leaving_needs_pin(&store, None) && active(&mut reg, &store).is_null());
    disk.allow();
    child::install_login(&mut reg, &mut store, &right, Some(&owner), 4).unwrap();
    assert!(!child::pin_set(&disk.open()) && !child::leaving_needs_pin(&store, None));
    assert!(child::held_by(&store).is_none());
}

#[test]
fn failed_removal_or_last_pin_cleanup_preserves_the_lock() {
    let (disk, mut store, mut reg) = fixture();
    store.set(PIN.into(), "damaged".into());
    store.set(HELD.into(), "damaged".into());
    assert!(child::Owner::capture(&store, Some(&active(&mut reg, &store))).is_none());
    assert!(child::leaving_needs_pin(&store, None));
    reg.remove(&mut store, "two").unwrap();
    disk.block();
    assert_eq!(reg.remove_account(&mut store, HOME, None), Err(Error::Save));
    assert_eq!(reg.saved_accounts(&disk.open()).unwrap(), 1);
    disk.allow();
    reg.remove_account(&mut store, HOME, None).unwrap();
    disk.block();
    assert_eq!(child::clear_pin_without_accounts(&mut reg, &mut store), Err(Error::Save));
    assert!(child::leaving_needs_pin(&disk.open(), None));
    disk.allow();
    child::clear_pin_without_accounts(&mut reg, &mut store).unwrap();
    assert!(!child::pin_set(&store) && store.get(HELD).is_none());
}

#[test]
fn selection_replaces_proof_and_a_downgrade_cannot_be_undone_by_stale_metadata() {
    let (disk, mut store, mut reg) = fixture();
    let mut one = row("one", HOME);
    let old = &mut one["accounts"][0]["session"];
    old["profileAvatar"] = json!("previous");
    old["profileName"] = json!("old");
    remove(old, "profileIsChild");
    remove(old, "profileMetadataLoaded");
    store.set(SERVERS.into(), json!([one]).to_string());
    store.set(PIN.into(), "damaged".into());
    let legacy = active(&mut reg, &store);
    child::note_profile(&mut store, &legacy).unwrap();
    assert!(profile::childs_app(&legacy) && child::leaving_needs_pin(&store, Some(&legacy)));
    assert!(!reg.learn_profile_kind(&mut store, &legacy, &[json!({"id":"p"})], 1).unwrap());
    let adult_info = [json!({"id":"p", "isChild":false})];
    assert!(reg.learn_profile_kind(&mut store, &legacy, &adult_info, 2).unwrap());
    let adult = active(&mut reg, &store);
    assert!(!profile::childs_app(&adult) && child::held_by(&store).is_none());
    disk.block();
    assert_eq!(reg.restrict_before_edit(&mut store, &adult, "p", 3), Err(Error::Save));
    assert!(child::held_by(&store).is_none());
    disk.allow();
    reg.restrict_before_edit(&mut store, &adult, "p", 4).unwrap();
    assert_eq!(reg.learn_profile_kind(&mut store, &legacy, &adult_info, 5), Err(Error::Changed));
    let restricted = active(&mut reg, &store);
    assert!(profile::childs_app(&restricted) && child::held_by(&store).is_some());
    let tile = json!({"id":"new", "name":"New", "isChild":true, "hasPin":false});
    reg.select_profile(&mut store, &restricted, &tile, None, 6).unwrap();
    let next = active(&mut reg, &store);
    assert!(next["username"] == "New" && next["profileId"] == "new");
    for key in ["profileAvatar", "profileName", "profileToken"] {
        assert!(next.get(key).is_none());
    }
    assert!(next["extension"] == json!([7]) && next["profileMetadataLoaded"] == true);
    let locked = json!({"id":"adult", "name":"Adult", "isChild":false, "hasPin":true,
                        "avatarEmoji":"preset:farm-hen", "avatarUrl":"/ignored"});
    assert_eq!(reg.select_profile(&mut store, &next, &locked, None, 7), Err(Error::Locked));
    reg.select_profile(&mut store, &next, &locked, Some("proof"), 8).unwrap();
    let chosen = active(&mut reg, &store);
    assert!(chosen["profileAvatar"] == "preset:farm-hen" && chosen["profileToken"] == "proof");
    assert!(child::held_by(&store).is_none());
    assert_eq!(reg.clear_profile(&mut store, &next, 9), Err(Error::Changed));
    reg.clear_profile(&mut store, &chosen, 10).unwrap();
    let cleared = active(&mut reg, &store);
    assert!(cleared.as_object().unwrap().keys().all(|k| !k.starts_with("profile")));
    assert!(!child::choosing_leaves_child(Some("p"), "p") && child::choosing_leaves_child(None, "p"));
}

#[test]
fn cleanup_removes_only_the_departed_users_home_layouts() {
    let (_disk, mut store, mut reg) = fixture();
    let key = |server: &str, user: &str, profile: &str| {
        format!("luge-home-sections-v2|{}", json!([server, user, profile]))
    };
    let remove = [key(HOME, "viewer", ""), key(&format!("{HOME}/"), "viewer", "p.|")];
    let keep = [
        key(HOME, "second", "p.|"), key(HOME, "viewer2", ""),
        key(&format!("{HOME}/other"), "viewer", ""), key(AWAY, "viewer", "p.|"),
        format!("luge-home-sections-v2|{}", json!([HOME, "viewer", "", "extra"])),
        format!("luge-home-sections-v2|{}", json!([HOME, "viewer", null])),
    ];
    for k in remove.iter().chain(&keep) { store.set(k.clone(), "layout".into()); }
    assert_eq!(reg.forget_account_data(&mut store, HOME, "viewer", &[]).unwrap(), Cleanup::StillSignedIn);
    assert!(remove.iter().all(|k| store.get(k).is_some()));
    reg.remove_account(&mut store, HOME, Some("viewer")).unwrap();
    assert_eq!(reg.forget_account_data(&mut store, HOME, "viewer", &[]).unwrap(), Cleanup::ForgetHomeRails);
    assert!(remove.iter().all(|k| store.get(k).is_none()));
    assert!(keep.iter().all(|k| store.get(k).is_some()));
}

#[test]
fn cleanup_protects_shared_preferences_across_accounts_and_servers() {
    let (_disk, mut store, mut reg) = fixture();
    let mut other = login(HOME, "second");
    other["profileId"] = json!("p");
    reg.add_sign_in(&mut store, &other, false, 2).unwrap();
    let browse = format!("silo.browsePrefs.{HOME}.p.sort");
    let sections = format!("silo-webos-home-sections.{HOME}.p");
    let history = format!("luge-recent-searches-v1|{HOME}|viewer|p");
    let subtitle = "silo.subtitleMatchesDevice.p";
    for key in [browse.as_str(), &sections, &history, subtitle] {
        store.set(key.into(), "keep".into());
    }
    store.set(NAVIGATION_KEY.into(), json!({"serverUrl":HOME, "profileId":"p"}).to_string());
    let accent = "luge-profile-accent-v1";
    store.set(accent.into(), json!({(format!("{HOME}|p")):"blue", "other":"keep"}).to_string());
    assert_eq!(reg.forget_account_data(&mut store, HOME, "viewer", &["p"]).unwrap(), Cleanup::StillSignedIn);
    assert!(store.get(&history).is_some());
    reg.remove_account(&mut store, HOME, Some("viewer")).unwrap();
    assert_eq!(reg.forget_account_data(&mut store, HOME, "viewer", &["p"]).unwrap(), Cleanup::ForgetHomeRails);
    assert!(store.get(&history).is_none() && store.get(&browse).is_some());
    reg.remove_account(&mut store, HOME, Some("second")).unwrap();
    assert_eq!(reg.forget_account_data(&mut store, HOME, "second", &["p"]).unwrap(), Cleanup::ForgetHomeRails);
    assert!(store.get(&browse).is_none() && store.get(&sections).is_none() && store.get(NAVIGATION_KEY).is_none());
    assert!(store.get(accent).unwrap() == json!({"other":"keep"}).to_string());
    assert!(store.get(subtitle).is_some() && store.get("silo-webos-local-settings").is_some());
}

#[test]
fn launch_starts_one_timer_per_absence_and_defers_a_busy_return() {
    use profile::{Launch, Visibility, requires_selection};
    let mut store = Store::default();
    let mut events = Visibility::default();
    Launch::EveryTime.write(&mut store);
    assert!(requires_selection(&store, 1, true));
    assert!(!events.update(&mut store, false, false, 1000));
    assert!(!events.update(&mut store, true, true, 2000));
    Launch::AfterHour.write(&mut store);
    assert!(!events.update(&mut store, false, false, 3000));
    assert!(!events.update(&mut store, false, false, 3050));
    assert!(!requires_selection(&store, 3_602_999, true));
    assert!(requires_selection(&store, 3_603_000, true));
    assert!(!events.update(&mut store, true, false, 3_603_000));
    assert!(events.update(&mut store, true, true, 3_603_001));
    Launch::AfterTwelveHours.write(&mut store);
    assert!(requires_selection(&store, 43_203_000, true));
    Launch::Automatic.write(&mut store);
    assert!(!requires_selection(&store, 43_203_000, true));
}

#[test]
fn edits_keep_both_drafts_and_do_not_resend_filtered_libraries() {
    let mut child = access::Limits::default();
    child.set_child(true);
    assert!(child.needs_library(None, Some(&[2])));
    child.set_library(12, true);
    child.set_library(2, true);
    let before = child.clone();
    child.set_child(false);
    assert!(child.update_fields(&before, Some(&[]), true).get("max_content_rating") == Some(&Value::Null));
    child.set_child(true);
    assert!(!child.needs_library(Some(&before), Some(&[])));
    assert_eq!(child.update_fields(&before, Some(&[]), true), json!({"is_child":true}));
    let create = child.create_fields(true);
    assert_eq!(create["allowed_library_ids"], json!(["2","12"]));
    assert!(create["max_content_rating"] == "PG" && create["requests_allowed"] == false);
    child.set_library(5, true);
    child.set_requests(true);
    child.set_rating(None);
    let patch = child.update_fields(&before, Some(&[2,5]), false);
    assert!(patch.get("requests_allowed").is_none());
    assert_eq!(patch["allowed_library_ids"], json!(["2","5"]));
    assert!(patch.get("max_content_rating") == Some(&Value::Null));
    let mut adult = access::Limits::default();
    adult.set_rating(None);
    adult.set_requests(true);
    adult.set_restricted(false);
    adult.set_child(true);
    assert!(adult.rating.is_none() && adult.requests && !adult.restricted);
    let profiles = [json!({"id":"one","name":" Sam ","hasPin":false,"isChild":false})];
    assert!(access::has_profile_named(&profiles, "sam", None));
    assert!(!access::has_profile_named(&profiles, "sam", Some("one")));
    assert!(profile::household_primary(&profiles).is_some());
}

#[test]
fn child_display_suppresses_external_content_and_respects_explicit_sizes() {
    assert!(profile::hidden_from_child("requests") && profile::hidden_from_child("calendar"));
    let items = [json!({"kind":"local","contentId":"one"}), json!({"kind":"local"}), json!({"kind":"youtube"})];
    assert_eq!(profile::child_trailers(&items), vec![items[0].clone()]);
    let facts = profile::child_facts(&json!({"RuntimeMinutes":85, "Ratings":[1]}), None);
    assert_eq!(facts, json!({"facts":["1h 25m"],"ratings":[],"sources":[]}));
    let series = profile::child_facts(&json!({"Type":"Series","SeasonCount":2}), Some(1));
    assert_eq!(series["facts"], json!(["1 Season"]));
    let compact = json!(r#"{"poster_size":"compact"}"#);
    assert_eq!(profile::poster_size(&compact, None, true), "large");
    assert_eq!(profile::poster_size(&compact, Some("device"), true), "compact");
    assert_eq!(profile::poster_size(&Value::Null, Some("profile"), true), "standard");
}

#[test]
fn avatars_only_accept_signed_revisions_for_the_exact_preset() {
    let signed = "/api/v2/profile-avatars/farm-hen.rev_2.png?q=1";
    let item = json!({"id":"farm-hen","label":"Hen","image_url":signed});
    let groups = avatars::picker_categories(&json!({"categories":[
        {"id":"farm","label":"Farm","presets":[item,item,{"id":"../x","label":"X"}]},
        {"id":"other","label":"Other","presets":[{"id":"farm-cow","label":"Cow","image_url":signed}]}
    ]}));
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0]["presets"].as_array().unwrap().len(), 1);
    let reference = avatars::preset_ref("farm-hen");
    assert!(avatars::saved(Some(&reference), Some(signed)) == Some(reference.as_str()));
    assert!(avatars::url(HOME, Some(&reference), Some(signed)) == format!("{HOME}{signed}"));
    for invalid in ["/other", "https://other.test/x", "/api/v2/profile-avatars/farm-hen.x.png?q#x"] {
        assert!(avatars::url(HOME, Some(&reference), Some(invalid)) == format!("{HOME}/profile-avatars/farm-hen.png"));
    }
    assert!(avatars::url(HOME, Some("preset:../x"), None).is_empty());
    assert!(avatars::url(HOME, Some("/image.SVG?x"), None).is_empty());
    assert_eq!(avatars::avatar_text(Some("upload:one"), " name"), "N");
    assert_eq!(avatars::avatar_text(Some("🐻"), "Other"), "🐻");
    let bundled = avatars::bundled_categories();
    assert!(avatars::shown_category(&bundled, None, Some("preset:farm-corn")).unwrap()["id"] == "harvest");
}
#[test]
fn startup_and_late_approval_respect_expiry_and_held_child() {
    use profile::{Destination, Launch};
    let (_disk, mut store, mut reg) = fixture();
    assert_eq!(reg.at_launch(&store, 1, false).unwrap(), Destination::Home);
    Launch::EveryTime.write(&mut store);
    assert_eq!(reg.at_launch(&store, 1, false).unwrap(), Destination::Accounts);
    store.set(PIN.into(), "opaque".into());
    child::note_current_profile(&mut reg, &mut store).unwrap();
    assert_eq!(reg.at_launch(&store, 1, false).unwrap(), Destination::Profiles);
    let current = active(&mut reg, &store);
    assert!(!reg.should_discard_login(&store, &current).unwrap());
    assert_eq!(reg.expire_session(&mut store, &current).unwrap(), Renewal::Saved);
    assert!(reg.visible_expiry(&store, HOME, "viewer").unwrap());
    assert!(!reg.visible_expiry(&store, AWAY, "viewer").unwrap());
    assert!(!reg.visible_expiry(&store, HOME, "someone else").unwrap());
    assert_eq!(reg.at_launch(&store, 1, false).unwrap(), Destination::SignIn);
    let mut abandoned = login(HOME, "viewer");
    assert!(reg.should_discard_login(&store, &abandoned).unwrap());
    abandoned["temporary"] = json!({});
    assert!(!reg.should_discard_login(&store, &abandoned).unwrap());
    assert!(active(&mut reg, &store).is_null());
    let replacement = login(HOME, "viewer");
    child::install_login(&mut reg, &mut store, &replacement, None, 2).unwrap();
    assert!(!reg.visible_expiry(&store, HOME, "viewer").unwrap());
    assert!(!reg.should_discard_login(&store, &replacement).unwrap());
    assert!(child::pin_set(&store));
}

#[test]
fn malformed_selection_cannot_open_an_account_picker_or_change_the_locked_owner() {
    for id in [json!(7), json!(true), json!([]), json!({}), json!("  ")] {
        let (_disk, mut store, mut reg) = fixture();
        let mut first = row("one", HOME);
        let selected = &mut first["accounts"][0]["session"];
        selected["profileId"] = id;
        remove(selected, "profileIsChild");
        remove(selected, "profileMetadataLoaded");
        store.set(SERVERS.into(), json!([first, row("two", AWAY)]).to_string());
        store.set(PIN.into(), "opaque".into());
        let current = active(&mut reg, &store);
        assert!(profile::childs_app(&current));
        assert!(child::leaving_needs_pin(&store, Some(&current)));
        assert_eq!(reg.at_launch(&store, 1, false).unwrap(), profile::Destination::Profiles);
        profile::Launch::EveryTime.write(&mut store);
        assert_eq!(reg.at_launch(&store, 2, false).unwrap(), profile::Destination::Profiles);
        assert_eq!(child::install_login(&mut reg, &mut store, &login(AWAY, "viewer"), None, 3),
            Err(Error::Locked));
        child::note_current_profile(&mut reg, &mut store).unwrap();
        assert!(child::leaving_needs_pin(&store, None));
        let mut received = login(HOME, "viewer");
        received["profileId"] = json!(7);
        assert!(child::install_login(&mut reg, &mut store, &received, None, 4).is_err());
    }
}

fn held(url: &str) -> String {
    json!({"serverUrl":url, "userId":"viewer"}).to_string()
}

#[test]
fn previous_held_owner_cannot_recover_or_replace_the_live_restricted_viewer() {
    let (disk, mut store, mut reg) = fixture();
    store.set(PIN.into(), "proof".into());
    store.set(HELD.into(), held(AWAY));
    store.save();
    // Capture while the old account is still selected, then simulate
    // a legacy switch that did not replace its held marker.
    store.set(SELECTED.into(), "two".into());
    let previous = child::Owner::capture(&store, Some(&active(&mut reg, &store))).unwrap();
    store.set(SELECTED.into(), "one".into());
    let before = store.get(SERVERS);
    let stale = login(AWAY, "viewer");
    for recovery in [Some(&previous), None] {
        assert_eq!(child::install_login(&mut reg, &mut store, &stale, recovery, 2), Err(Error::Locked));
        assert!(store.get(SERVERS) == before && disk.open().get(SERVERS) == before);
        assert!(child::pin_set(&store) && child::pin_set(&disk.open()));
    }
    child::note_current_profile(&mut reg, &mut store).unwrap();
    assert!(disk.open().get(HELD) == Some(held(HOME)));
    assert_eq!(child::install_login(&mut reg, &mut store, &login(HOME, "viewer"), Some(&previous), 3),
        Err(Error::Locked));
}

#[test]
fn recovery_and_regular_login_release_the_marker_in_the_same_durable_write() {
    for recover in [true, false] {
        let (disk, mut store, mut reg) = fixture();
        store.set(PIN.into(), "proof".into());
        store.set(TRIES.into(), json!({"count":3, "at":1}).to_string());
        store.set(HELD.into(), held(HOME));
        store.save();
        let original = store.get(SERVERS);
        let viewer = active(&mut reg, &store);
        let owner = child::Owner::capture(&store, Some(&viewer)).unwrap();
        let recovery = recover.then_some(&owner);
        let fresh = login(HOME, "viewer");
        disk.block();
        assert_eq!(child::install_login(&mut reg, &mut store, &fresh, recovery, 5), Err(Error::Save));
        for file in [&store, &disk.open()] {
            assert!(file.get(HELD) == Some(held(HOME)) && file.get(SERVERS) == original);
            assert!(child::pin_set(file) && file.get(TRIES).is_some());
        }
        disk.allow();
        child::install_login(&mut reg, &mut store, &fresh, recovery, 5).unwrap();
        let file = disk.open();
        assert!(file.get(HELD).is_none());
        assert_eq!(child::pin_set(&file), !recover);
        assert_eq!(file.get(TRIES).is_some(), !recover);
        assert!(active(&mut Registry::default(), &file).get("profileId").is_none());
    }
}

#[test]
fn profile_transition_and_owner_survive_together_or_fail_together() {
    let (disk, mut store, mut reg) = fixture();
    let mut first = row("one", HOME);
    first["accounts"][0]["session"]["profileIsChild"] = json!(false);
    store.set(SERVERS.into(), json!([first]).to_string());
    store.set(PIN.into(), "proof".into());
    store.save();
    let adult = active(&mut reg, &store);
    disk.block();
    assert_eq!(reg.restrict_before_edit(&mut store, &adult, "p", 3), Err(Error::Save));
    assert!(store.get(HELD).is_none() && disk.open().get(HELD).is_none());
    disk.allow();
    reg.restrict_before_edit(&mut store, &adult, "p", 3).unwrap();
    let file = disk.open();
    let child = active(&mut Registry::default(), &file);
    assert!(child["profileIsChild"] == true && file.get(HELD) == Some(held(HOME)));
    let tile = json!({"id":"adult", "name":"Adult", "isChild":false, "hasPin":true});
    disk.block();
    assert_eq!(reg.select_profile(&mut store, &child, &tile, Some("proof"), 4), Err(Error::Save));
    assert!(store.get(HELD) == Some(held(HOME)) && disk.open().get(HELD) == Some(held(HOME)));
    disk.allow();
    reg.select_profile(&mut store, &child, &tile, Some("proof"), 4).unwrap();
    let file = disk.open();
    assert!(file.get(HELD).is_none() && active(&mut Registry::default(), &file)["profileIsChild"] == false);
}

#[test]
fn expiry_normalises_only_the_address_boundary_and_holds_the_live_child_even_when_deferred() {
    for blocked in [false, true] {
        let (disk, mut store, mut reg) = fixture();
        let mut first = row("one", HOME);
        let url = format!("{HOME}/");
        first["accounts"][0]["session"]["serverUrl"] = json!(url);
        store.set(SERVERS.into(), json!([first, row("two", AWAY)]).to_string());
        store.set(PIN.into(), "proof".into());
        store.set(HELD.into(), held(AWAY));
        store.save();
        let viewer = active(&mut reg, &store);
        if blocked { disk.block(); }
        let outcome = reg.expire_session(&mut store, &viewer).unwrap();
        assert_eq!(outcome, if blocked { Renewal::DeferredExpiry } else { Renewal::Saved });
        assert!(reg.visible_expiry(&store, &url, "viewer").unwrap());
        assert!(reg.visible_expiry(&store, HOME, "viewer").unwrap());
        assert!(!reg.visible_expiry(&store, AWAY, "viewer").unwrap());
        assert!(!reg.visible_expiry(&store, &HOME.to_lowercase(), "viewer").unwrap());
        assert!(!reg.visible_expiry(&store, HOME, "other").unwrap());
        assert!(child::leaving_needs_pin(&store, None));
        let owner = child::Owner::capture(&store, None).unwrap();
        assert!(owner.matches(&login(HOME, "viewer")) && !owner.matches(&login(AWAY, "viewer")));
        if blocked {
            assert!(active(&mut Registry::default(), &disk.open())["profileIsChild"] == true);
            disk.allow();
            reg.retry_renewals(&mut store, 10).unwrap();
        }
        let file = disk.open();
        assert!(active(&mut Registry::default(), &file).is_null());
        assert!(child::Owner::capture(&file, None).unwrap().matches(&login(HOME, "viewer")));
        assert!(reg.session_for(&file, AWAY, "viewer").unwrap().is_some());
    }
}

#[test]
fn expiry_of_an_inactive_child_never_displaces_the_held_owner() {
    let (disk, mut store, mut reg) = fixture();
    store.set(PIN.into(), "opaque".into());
    store.set(HELD.into(), held(HOME));
    store.save();
    let away = reg.session_for(&store, AWAY, "viewer").unwrap().unwrap();
    assert_eq!(reg.expire_session(&mut store, &away).unwrap(), Renewal::Saved);
    assert!(disk.open().get(HELD) == Some(held(HOME)));
    assert!(!reg.visible_expiry(&store, AWAY, "viewer").unwrap());
}

#[test]
fn legacy_access_only_survives_unrelated_writes_and_profile_choice_until_reauthentication() {
    for missing in [true, false] {
        let (disk, mut store, mut reg) = fixture();
        let mut first = row("one", HOME);
        let old = &mut first["accounts"][0]["session"];
        old["accessToken"] = json!("legacy-only");
        if missing { remove(old, "refreshToken"); } else { old["refreshToken"] = Value::Null; }
        store.set(SERVERS.into(), json!([first, row("two", AWAY)]).to_string());
        store.save();
        reg.add_sign_in(&mut store, &login(AWAY, "other"), false, 3).unwrap();
        let mut restart = Registry::default();
        let mut file = disk.open();
        assert!(active(&mut restart, &file)["accessToken"] == "legacy-only");
        assert!(!file.get(SERVERS).unwrap().contains("runtime-only"));
        restart.activate_account(&mut file, "one", "local-one", Selection::ChooseProfile, 4).unwrap();
        let chosen = active(&mut Registry::default(), &disk.open());
        assert!(chosen["accessToken"] == "legacy-only" && chosen.get("profileId").is_none());
        assert_eq!(chosen.get("refreshToken").is_none(), missing);
        let tile = json!({"id":"new", "name":"New", "isChild":true, "hasPin":false});
        restart.select_profile(&mut file, &chosen, &tile, None, 5).unwrap();
        assert!(active(&mut Registry::default(), &disk.open())["accessToken"] == "legacy-only");
        child::install_login(&mut restart, &mut file, &login(HOME, "viewer"), None, 6).unwrap();
        let raw = disk.open().get(SERVERS).unwrap();
        assert!(!raw.contains("legacy-only") && !raw.contains("runtime-only"));
    }
}

#[test]
fn primary_selection_requires_trustworthy_adult_metadata_and_respects_an_explicit_negative() {
    let sole = json!({"id":"one", "name":"Only", "isChild":false, "hasPin":true});
    assert!(profile::household_primary(std::slice::from_ref(&sole)).is_some());
    for (field, invalid) in [("isPrimary", json!(false)), ("isPrimary", json!("yes")),
                             ("isPrimary", Value::Null), ("isChild", json!(true)),
                             ("isChild", json!("false")), ("hasPin", Value::Null)] {
        let mut bad = sole.clone();
        bad[field] = invalid;
        assert!(profile::household_primary(&[bad]).is_none());
    }
    let mut child = sole.clone();
    child["isPrimary"] = json!(true);
    child["isChild"] = json!(true);
    assert!(profile::household_primary(&[child]).is_none());
    let mut adult = sole.clone();
    adult["isPrimary"] = json!(true);
    assert!(profile::household_primary(&[sole, adult]).is_some());
}

#[test]
fn an_expired_destination_cannot_accept_the_previous_accounts_recovery() {
    for same_server in [false, true] {
        let (disk, mut store, mut reg) = fixture();
        let (server, account) = if same_server {
            let id = reg.add_sign_in(&mut store, &login(HOME, "second"), false, 1).unwrap();
            reg.clear_session(&mut store, HOME, Some("second")).unwrap();
            ("one", id)
        } else {
            reg.clear_session(&mut store, AWAY, None).unwrap();
            ("two", "local-two".into())
        };
        store.set(PIN.into(), "proof".into());
        child::note_current_profile(&mut reg, &mut store).unwrap();
        let viewer = active(&mut reg, &store);
        let owner = child::Owner::capture(&store, Some(&viewer)).unwrap();
        reg.activate_account(&mut store, server, &account, Selection::Restore, 2).unwrap();
        let before = store.get(SERVERS);
        assert!(active(&mut reg, &store).is_null());
        let reply = login(HOME, "viewer");
        assert_eq!(child::install_login(&mut reg, &mut store, &reply, Some(&owner), 3), Err(Error::Locked));
        assert!(child::Owner::capture(&store, None).is_none());
        assert_eq!(child::install_login(&mut reg, &mut store, &reply, None, 3), Err(Error::Locked));
        for file in [&store, &disk.open()] {
            assert!(file.get(SERVERS) == before && file.get(SELECTED).as_deref() == Some(server));
            assert!(child::pin_set(file) && file.get(HELD) == Some(held(HOME)));
        }
    }
}

#[test]
fn recovery_rechecks_local_ids_and_refuses_missing_or_ambiguous_destinations() {
    for change in ["server", "account", "missing", "no-selector", "redirect", "duplicate-user", "user", "path"] {
        let (_disk, mut store, mut reg) = fixture();
        store.set(PIN.into(), "proof".into());
        let current = active(&mut reg, &store);
        let owner = child::Owner::capture(&store, Some(&current)).unwrap();
        assert_eq!(reg.expire_session(&mut store, &current).unwrap(), Renewal::Saved);
        let mut rows: Value = serde_json::from_str(&store.get(SERVERS).unwrap()).unwrap();
        match change {
            "server" => {
                rows[0]["id"] = json!("replacement");
                store.set(SELECTED.into(), "replacement".into());
            }
            "account" => {
                rows[0]["activeAccountId"] = json!("replacement");
                rows[0]["accounts"][0]["id"] = json!("replacement");
            }
            "missing" => { remove(&mut rows[0], "activeAccountId"); }
            "no-selector" => store.remove(SELECTED),
            "redirect" => rows.as_array_mut().unwrap().insert(0, row("shadow", &format!("{HOME}/"))),
            "duplicate-user" => rows[0]["accounts"].as_array_mut().unwrap().insert(0,
                json!({"id":"shadow", "userId":"viewer"})),
            "user" => rows[0]["accounts"][0]["userId"] = json!("other"),
            _ => rows[0]["url"] = json!(HOME.to_lowercase()),
        }
        let before = rows.to_string();
        store.set(SERVERS.into(), before.clone());
        assert_eq!(child::install_login(&mut reg, &mut store, &login(HOME, "viewer"), Some(&owner), 4),
            Err(Error::Locked));
        if !matches!(change, "server" | "account") {
            assert!(child::Owner::capture(&store, None).is_none());
        }
        assert!(store.get(SERVERS) == Some(before) && child::pin_set(&store));
    }
}

#[test]
fn recovery_can_finish_after_expiry_of_the_same_local_selection() {
    let (disk, mut store, mut reg) = fixture();
    store.set(PIN.into(), "proof".into());
    let current = active(&mut reg, &store);
    let owner = child::Owner::capture(&store, Some(&current)).unwrap();
    assert_eq!(reg.expire_session(&mut store, &current).unwrap(), Renewal::Saved);
    child::install_login(&mut reg, &mut store, &login(&format!("{HOME}/"), "viewer"), Some(&owner), 4).unwrap();
    let file = disk.open();
    assert!(!child::pin_set(&file) && file.get(HELD).is_none());
    assert!(active(&mut Registry::default(), &file)["userId"] == "viewer");
}

#[test]
fn a_stale_snapshot_cannot_reverse_a_child_edit_or_reselect_an_inactive_account() {
    let (disk, mut store, mut reg) = fixture();
    store.set(PIN.into(), "proof".into());
    let first = active(&mut reg, &store);
    let tile = json!({"id":"adult","name":"Adult","isChild":false,"hasPin":true});
    reg.select_profile(&mut store, &first, &tile, Some("verified"), 2).unwrap();
    let adult = active(&mut reg, &store);
    reg.restrict_before_edit(&mut store, &adult, "adult", 3).unwrap();
    let before = store.get(SERVERS);
    for activate in [true, false] {
        assert_eq!(reg.save_session(&mut store, &adult, activate, false, 4), Err(Error::Changed));
    }
    assert_eq!(reg.select_profile(&mut store, &adult, &tile, Some("verified"), 4), Err(Error::Changed));
    assert_eq!(reg.clear_profile(&mut store, &adult, 4), Err(Error::Changed));
    assert!(store.get(SERVERS) == before && disk.open().get(HELD) == Some(held(HOME)));
    let child = active(&mut reg, &store);
    assert!(profile::childs_app(&child));
    reg.select_profile(&mut store, &child, &tile, Some("new-proof"), 5).unwrap();
    let live = active(&mut reg, &store);
    assert!(!profile::childs_app(&live) && disk.open().get(HELD).is_none());
    reg.activate(&mut store, "two", 6).unwrap();
    for activate in [false, true] {
        assert_eq!(reg.save_session(&mut store, &live, activate, false, 7), Err(Error::Changed));
    }
    assert_eq!(reg.restrict_before_edit(&mut store, &live, "adult", 7), Err(Error::Changed));
    assert!(active(&mut reg, &store)["serverUrl"] == AWAY);
}

#[test]
fn metadata_and_profile_edits_must_use_the_actual_selected_basis() {
    let (_disk, mut store, mut reg) = fixture();
    let mut first = row("one", HOME);
    remove(&mut first["accounts"][0]["session"], "profileIsChild");
    remove(&mut first["accounts"][0]["session"], "profileMetadataLoaded");
    store.set(SERVERS.into(), json!([first]).to_string());
    let legacy = active(&mut reg, &store);
    let mut wrong = legacy.clone();
    wrong["profileMetadataLoaded"] = Value::Null;
    let reply = [json!({"id":"p","isChild":false})];
    assert_eq!(reg.learn_profile_kind(&mut store, &wrong, &reply, 2), Err(Error::Changed));
    assert_eq!(reg.restrict_before_edit(&mut store, &wrong, "p", 2), Err(Error::Changed));
    assert!(reg.learn_profile_kind(&mut store, &legacy, &reply, 3).unwrap());
    let adult = active(&mut reg, &store);
    assert!(!profile::childs_app(&adult));
    let mut forged = adult.clone();
    forged["profileToken"] = json!("different");
    assert_eq!(reg.replace_profile(&mut store, &forged, &forged, 4), Err(Error::Changed));
    reg.replace_profile(&mut store, &adult, &adult, 4).unwrap();
    let mut rows: Value = serde_json::from_str(&store.get(SERVERS).unwrap()).unwrap();
    rows.as_array_mut().unwrap().insert(0, row("shadow", &format!("{HOME}/")));
    store.set(SERVERS.into(), rows.to_string());
    assert_eq!(reg.restrict_before_edit(&mut store, &adult, "p", 5), Err(Error::Changed));
    assert!(store.get(SELECTED).as_deref() == Some("one"));
}

#[test]
fn cleanup_matches_trailing_slash_variants_without_matching_neighboring_scopes() {
    for suffix in ["", "/", "///"] {
        let (disk, mut store, mut reg) = fixture();
        reg.clear_session(&mut store, HOME, Some("viewer")).unwrap();
        let mut removed = Vec::new();
        let mut palette = json!({"other":"keep"});
        for variant in ["", "/", "//"] {
            let url = format!("{HOME}{variant}");
            removed.extend([
                format!("silo-webos-home-sections.{url}.p"),
                format!("silo.browsePrefs.{url}.p.sort"),
                format!("silo.browsePrefs.{url}.p.movies"),
                format!("silo.browsePrefs.{url}.p.all.state"),
                format!("silo.browsePrefs.{url}.p.14.type-series.preserve"),
                format!("luge-recent-searches-v1|{url}|viewer|p"),
            ]);
            palette[format!("{url}|p")] = json!("blue");
        }
        let other_path = HOME.to_lowercase();
        let keep = [
            format!("silo-webos-home-sections.{other_path}.p"),
            format!("silo-webos-home-sections.{HOME}/.p2"),
            format!("silo.browsePrefs.{HOME}Extra.p.sort"),
            format!("silo.browsePrefs.{HOME}/.p2.sort"),
            format!("silo.browsePrefs.{HOME}.p.other.all.state"),
            format!("silo.browsePrefs.{HOME}.p.unknown"),
            format!("luge-recent-searches-v1|{HOME}/|viewer2|p"),
            format!("luge-recent-searches-v1|{HOME}|viewer|extra|p"),
            format!("luge-recent-searches-v1|{other_path}|viewer|p"),
            format!("luge-recent-searches-v1|{AWAY}|viewer|p"),
            "luge-accent-v1".into(), "silo.subtitleMatchesDevice.p".into(),
            "silo-webos-local-settings".into(),
        ];
        for key in removed.iter().chain(keep.iter()) {
            store.set(key.clone(), "value".into());
        }
        palette[format!("{other_path}|p")] = json!("red");
        palette[format!("{HOME}/|p2")] = json!("green");
        store.set("luge-profile-accent-v1".into(), palette.to_string());
        let target = format!("{HOME}{suffix}");
        let route = if suffix.is_empty() { format!("{HOME}/") } else { HOME.to_owned() };
        store.set(NAVIGATION_KEY.into(), json!({"serverUrl":route, "profileId":"p"}).to_string());
        assert_eq!(reg.forget_account_data(&mut store, &target, "viewer", &["p"]).unwrap(), Cleanup::ForgetHomeRails);
        store.save();
        let file = disk.open();
        assert!(file.get(NAVIGATION_KEY).is_none());
        assert!(removed.iter().all(|key| file.get(key).is_none()));
        assert!(keep.iter().all(|key| file.get(key).is_some()));
        let saved: Value = serde_json::from_str(&file.get("luge-profile-accent-v1").unwrap()).unwrap();
        assert_eq!(saved.as_object().unwrap().len(), 3);
        assert!(saved[format!("{other_path}|p")] == "red" && saved[format!("{HOME}/|p2")] == "green");
    }
}

#[test]
fn cleanup_keeps_shared_and_reauthenticated_owners_even_under_aliases() {
    let (_disk, mut store, mut reg) = fixture();
    let alias = format!("{HOME}/");
    let mut second = login(&alias, "second");
    second["profileId"] = json!("p");
    reg.add_sign_in(&mut store, &second, false, 1).unwrap();
    let shared = format!("silo.browsePrefs.{alias}.p.all.state");
    let search = format!("luge-recent-searches-v1|{alias}|second|p");
    store.set(shared.clone(), "state".into());
    store.set(search.clone(), "[]".into());
    store.set(NAVIGATION_KEY.into(), json!({"serverUrl":alias, "profileId":"p"}).to_string());
    reg.clear_session(&mut store, HOME, Some("viewer")).unwrap();
    let mut dotted = login(HOME, "dotted");
    dotted["profileId"] = json!("left.other");
    reg.add_sign_in(&mut store, &dotted, false, 2).unwrap();
    let ambiguous = format!("silo.browsePrefs.{alias}.left.other.state");
    store.set(ambiguous.clone(), "keep".into());
    assert_eq!(reg.forget_account_data(&mut store, HOME, "viewer", &["p","left"]).unwrap(), Cleanup::ForgetHomeRails);
    assert!(store.get(&ambiguous).is_some());
    assert!(store.get(&shared).is_some() && store.get(NAVIGATION_KEY).is_some() && store.get(&search).is_some());
    assert_eq!(reg.forget_account_data(&mut store, HOME, "second", &["p"]).unwrap(), Cleanup::StillSignedIn);
    assert!(store.get(&search).is_some());
    let mut rows: Value = serde_json::from_str(&store.get(SERVERS).unwrap()).unwrap();
    let mut duplicate = row("retired", &alias);
    duplicate["accounts"] = json!([]);
    rows.as_array_mut().unwrap().insert(0, duplicate);
    store.set(SERVERS.into(), rows.to_string());
    assert_eq!(reg.forget_account_data(&mut store, &alias, "second", &["p"]).unwrap(), Cleanup::StillSignedIn);
    assert!(store.get(&search).is_some());
}

#[test]
fn selecting_only_a_server_keeps_the_existing_household_marker() {
    for update in [false, true] {
        let (disk, mut store, mut reg) = fixture();
        store.set(HELD.into(), held(HOME));
        store.set(PIN.into(), "proof".into());
        store.save();
        if update {
            reg.upsert(&mut store, AWAY, None, 3).unwrap();
        } else {
            reg.activate(&mut store, "two", 3).unwrap();
        }
        let file = disk.open();
        assert!(file.get(SELECTED).as_deref() == Some("two"));
        assert!(file.get(HELD) == Some(held(HOME)));
        assert!(child::pin_set(&file));
    }
}

#[test]
fn verified_departure_only_releases_the_old_marker_for_a_different_live_profileless_destination() {
    for case in ["plain", "approved", "same", "child", "expired"] {
        let (disk, mut store, mut reg) = fixture();
        let same = case == "same";
        let server = if same { "one" } else { "two" };
        let mut rows = json!([row("one", HOME),row("two", AWAY)]);
        let destination = &mut rows[if same {0usize} else {1}]["accounts"][0];
        if case == "expired" {
            remove(destination,"session");
        } else if case != "child" {
            let url = if same { HOME } else { AWAY };
            destination["session"] = login(url,"viewer");
            destination["session"]["accessToken"] = "".into();
        }
        store.set(SERVERS.into(),rows.to_string());
        store.set(HELD.into(),held(HOME));
        store.set(PIN.into(),"proof".into());
        store.save();
        let mode = if case == "plain" { Selection::ChooseProfile } else { Selection::ChooseAfterPin };
        let id = format!("local-{server}");
        disk.block();
        assert!(matches!(reg.activate_account(&mut store,server,&id,mode,2), Err(Error::Save)));
        assert!(store.get(HELD) == Some(held(HOME)) && store.get(SERVERS) == Some(rows.to_string()));
        disk.allow();
        let view = reg.activate_account(&mut store,server,&id,mode,3).unwrap().unwrap();
        let file = disk.open();
        let expected = match case { "approved" => None, "child" => Some(held(AWAY)), _ => Some(held(HOME)) };
        assert!(file.get(HELD) == expected && store.get(HELD) == expected);
        assert!(child::pin_set(&file) && file.get(SELECTED).as_deref() == Some(server));
        assert!(view["session"].get("profileId").is_none());
        assert!(view["session"].get("profileToken").is_none());
        assert_eq!(view["session"].is_object(),case != "expired");
    }
}

#[test]
fn pin_approved_login_replaces_only_the_marker_and_keeps_the_pin_and_attempts() {
    let (disk, mut store, mut reg) = fixture();
    store.set(HELD.into(),held(HOME));
    store.set(PIN.into(),"proof".into());
    store.set(TRIES.into(),"attempts".into());
    store.save();
    let mut next = login(AWAY,"viewer");
    assert_eq!(child::install_login(&mut reg,&mut store,&next,None,2),Err(Error::Locked));
    for (key,value) in [("temporary", json!(true)),("profileId",json!(false)),("accessToken",json!(""))] {
        let mut bad = next.clone();
        bad[key] = value;
        assert!(child::install_approved_login(&mut reg,&mut store,&bad,3).is_err());
    }
    disk.block();
    assert_eq!(child::install_approved_login(&mut reg,&mut store,&next,4),Err(Error::Save));
    assert!(store.get(HELD) == Some(held(HOME)) && disk.open().get(HELD) == Some(held(HOME)));
    disk.allow();
    child::install_approved_login(&mut reg,&mut store,&next,5).unwrap();
    let file = disk.open();
    assert!(file.get(HELD).is_none());
    assert!(file.get(PIN).as_deref() == Some("proof") && file.get(TRIES).as_deref() == Some("attempts"));
    next["profileId"] = "child".into();
    next["profileIsChild"] = true.into();
    child::install_approved_login(&mut reg,&mut store,&next,6).unwrap();
    assert!(disk.open().get(HELD) == Some(held(AWAY)));
}

#[test]
fn only_unique_adult_metadata_unlocks_an_unknown_saved_profile() {
    for case in ["one","double","conflict","missing"] {
        let (_disk, mut store, mut reg) = fixture();
        let mut first = row("one", HOME);
        remove(&mut first["accounts"][0]["session"],"profileIsChild");
        store.set(SERVERS.into(),json!([first]).to_string());
        let unknown = active(&mut reg,&store);
        let mut rows = vec![json!({"id":"p","isChild":false})];
        match case {
            "double" => rows.push(rows[0].clone()),
            "conflict" => rows.push(json!({"id":"p","isChild":true})),
            "missing" => rows.clear(),
            _ => {}
        }
        reg.learn_profile_kind(&mut store,&unknown,&rows,1).unwrap();
        let live = active(&mut reg,&store);
        assert!(profile::childs_app(&live) == (case != "one"));
        if case == "conflict" { assert!(live["profileIsChild"] == true); }
    }
}

#[test]
fn previous_registry_formats_keep_expired_tiles_and_renew_only_the_original_slot() {
    for legacy in [true, false] {
        let disk = Disk::new();
        let mut store = disk.open();
        let mut reg = Registry::default();
        assert_eq!(reg.saved_accounts(&store).unwrap(), 0);
        let mut home = row("one", HOME);
        let mut away = row("two", AWAY);
        if legacy {
            for server in [&mut home, &mut away] {
                let session = &mut server["accounts"][0]["session"];
                remove(session, "profileIsChild");
                remove(session, "profileMetadataLoaded");
            }
        }
        home["accounts"].as_array_mut().unwrap().push(json!({"id":"expired","userId":"also"}));
        let original = json!([home, away, {"id":"empty","url":"https://empty.test","accounts":[]}]).to_string();
        store.set(SERVERS.into(), original.clone());
        store.set(SELECTED.into(), "one".into());
        store.set("silo-webos-local-settings".into(), "keep".into());
        store.save();
        reg.migrate_sign_ins(&mut store).unwrap();
        assert!(store.get(SERVERS).as_ref() == Some(&original));
        let grant = active(&mut reg, &store);
        assert!(profile::childs_app(&grant) && grant["accessToken"] == "");
        assert_eq!(reg.saved_accounts(&store).unwrap(), 3);
        reg.activate_account(&mut store, "two", "local-two", Selection::Restore, 2).unwrap().unwrap();
        assert_eq!(reg.renew_session(&mut store, &grant, &pair("rotated")).unwrap(), Renewal::Saved);
        let live = reg.session_for(&store, HOME, "viewer").unwrap().unwrap();
        assert!(live["accessToken"] == "runtime-only");
        let mut file = disk.open();
        let mut restart = Registry::default();
        restart.migrate_sign_ins(&mut file).unwrap();
        assert!(file.get(SELECTED).as_deref() == Some("two"));
        assert!(file.get("silo-webos-local-settings").as_deref() == Some("keep"));
        assert!(active(&mut restart, &file)["refreshToken"] == "initial");
        let rows = restart.all(&file).unwrap();
        let server = rows.iter().find(|r| r["id"] == "one").unwrap();
        let account = &server["accounts"][0];
        let session = &account["session"];
        assert!(server["extension"] == false && server["accounts"].as_array().unwrap().len() == 2);
        assert!(account["id"] == "local-one" && account["username"] == "Name" && account["extension"] == 2);
        assert!(session["extension"] == json!([7]) && session["profileToken"] == "synthetic");
        assert!(session.get("profileIsChild").is_none() == legacy && session.get("profileMetadataLoaded").is_none() == legacy);
        assert!(session["accessToken"] == "" && session["refreshToken"] == "rotated");
        assert!(!file.get(SERVERS).unwrap().contains("runtime-only"));
    }
}

#[test]
fn child_restriction_and_rotation_survive_either_order_of_failed_writes_and_expiry() {
    for rotation_first in [false, true] {
        for expire in [false, true] {
            let (disk, mut store, mut reg) = fixture();
            let mut selected = row("one", HOME);
            selected["accounts"][0]["session"]["profileIsChild"] = false.into();
            store.set(SERVERS.into(), json!([selected, row("two",AWAY)]).to_string());
            store.set(PIN.into(), "synthetic".into());
            store.save();
            let owner = active(&mut reg, &store);
            let login = reg.selected_lifetime(&store).unwrap();
            let people = [json!({"id":"p","isChild":true})];
            disk.block();
            if rotation_first {
                assert_eq!(reg.renew_session(&mut store, &owner, &pair("after")).unwrap(), Renewal::DeferredRenewal);
            }
            let latest = active(&mut reg, &store);
            assert_eq!(reg.learn_profile_kind(&mut store, &latest, &people, 5), Err(Error::Save));
            if !rotation_first {
                assert_eq!(reg.renew_session(&mut store, &owner, &pair("after")).unwrap(), Renewal::DeferredRenewal);
            }
            let restricted = active(&mut reg, &store);
            assert!(restricted["profileIsChild"] == true && restricted["refreshToken"] == "after");
            assert!(reg.selected_lifetime(&store).unwrap().ptr_eq(&login));
            assert!(child::leaving_needs_pin(&store, Some(&restricted)) && child::leaving_needs_pin(&store, None));
            assert!(active(&mut Registry::default(), &disk.open())["profileIsChild"] == false);
            if expire {
                assert_eq!(reg.expire_session(&mut store, &restricted).unwrap(), Renewal::DeferredExpiry);
                assert!(active(&mut reg, &store).is_null() && child::leaving_needs_pin(&store, None));
            }
            disk.allow();
            reg.retry_renewals(&mut store, 20_000).unwrap();
            let file = disk.open();
            let mut restart = Registry::default();
            let saved = active(&mut restart, &file);
            assert!(child::leaving_needs_pin(&file, None));
            if expire { assert!(saved.is_null()); }
            else {
                assert!(saved["profileIsChild"] == true && saved["refreshToken"] == "after");
                assert!(saved["accessToken"] == "" && saved["profileToken"] == "synthetic");
            }
            assert!(restart.session_for(&file, AWAY, "viewer").unwrap().unwrap()["refreshToken"] == "initial");
        }
    }
}

#[test]
fn legacy_home_layout_survives_another_accounts_departure() {
    let (_disk, mut store, mut reg) = fixture();
    let mut other = login(HOME, "second");
    other["profileId"] = json!("different");
    reg.add_sign_in(&mut store, &other, false, 2).unwrap();
    let key = format!("silo-webos-home-sections.{HOME}.p");
    store.set(key.clone(), json!({"order":["a"], "hidden":[]}).to_string());
    reg.remove_account(&mut store, HOME, Some("viewer")).unwrap();
    assert_eq!(reg.forget_account_data(&mut store, HOME, "viewer", &["p"]).unwrap(), Cleanup::ForgetHomeRails);
    assert!(store.get(&key).is_some());
}

#[test]
fn home_followup_legacy_cleanup_waits_for_the_last_account_on_the_mount() {
    let (_disk, mut store, mut reg) = fixture();
    let mut other = login(HOME, "second");
    other["profileId"] = json!("different");
    reg.add_sign_in(&mut store, &other, false, 2).unwrap();
    let key = format!("silo-webos-home-sections.{HOME}/.p");
    let sibling = format!("silo-webos-home-sections.{HOME}/.p2");
    let away = format!("silo-webos-home-sections.{AWAY}.p");
    for name in [&key, &sibling, &away] { store.set(name.clone(), "layout".into()); }
    reg.remove_account(&mut store, HOME, Some("viewer")).unwrap();
    assert_eq!(reg.forget_account_data(&mut store, HOME, "viewer", &["p"]).unwrap(), Cleanup::ForgetHomeRails);
    assert!(store.get(&key).is_some());
    reg.remove_account(&mut store, HOME, Some("second")).unwrap();
    assert_eq!(reg.forget_account_data(&mut store, HOME, "second", &["p","different"]).unwrap(), Cleanup::ForgetHomeRails);
    assert!(store.get(&key).is_none());
    assert!(store.get(&sibling).is_some() && store.get(&away).is_some());
}

#[test]
fn home_recheck_disjoint_departures_release_only_known_legacy_layouts_on_that_mount() {
    for selected in ["different", "p"] {
        let (_disk, mut store, mut reg) = fixture();
        let mut other = login(HOME, "second");
        other["profileId"] = json!(selected);
        reg.add_sign_in(&mut store, &other, false, 2).unwrap();
        let legacy = |url: &str, profile: &str| format!("silo-webos-home-sections.{url}.{profile}");
        let first = legacy(&format!("{HOME}/"), "p");
        let second = legacy(HOME, "different");
        let active = format!("luge-home-sections-v2|{}", json!([HOME, "second", "p"]));
        let keep = [legacy(HOME, "p2"), legacy(AWAY, "p"), legacy(&format!("{HOME}/other"), "p"),
            format!("luge-home-sections-v2|{}", json!([AWAY, "viewer", "p"]))];
        for key in [&first, &second, &active].into_iter().chain(keep.iter()) {
            store.set(key.clone(), "layout".into());
        }
        reg.remove_account(&mut store, HOME, Some("viewer")).unwrap();
        assert_eq!(reg.forget_account_data(&mut store, HOME, "viewer", &["p"]).unwrap(), Cleanup::ForgetHomeRails);
        assert!(store.get(&first).is_some() && store.get(&second).is_some() && store.get(&active).is_some());
        // A later logout response repeats only the departing account's list.
        assert_eq!(reg.forget_account_data(&mut store, HOME, "viewer", &["p"]).unwrap(), Cleanup::ForgetHomeRails);
        assert!(store.get(&first).is_some());
        reg.remove_account(&mut store, HOME, Some("second")).unwrap();
        let ids = if selected == "p" { vec!["p", "different"] } else { vec!["different"] };
        assert_eq!(reg.forget_account_data(&mut store, &format!("{HOME}/"), "second", &ids).unwrap(), Cleanup::ForgetHomeRails);
        assert!(store.get(&first).is_none() && store.get(&second).is_none() && store.get(&active).is_none());
        assert!(keep.iter().all(|key| store.get(key).is_some()));
    }
}

#[test]
fn home_removal_restart_releases_only_existing_proven_legacy_keys() {
    let (disk, mut store, mut reg) = fixture();
    let mut second = login(HOME, "second");
    second["profileId"] = json!("q");
    reg.add_sign_in(&mut store, &second, false, 2).unwrap();
    let legacy = |mount: &str, id: &str| format!("silo-webos-home-sections.{mount}.{id}");
    let first = legacy(&format!("{HOME}///"), "p");
    let last = legacy(HOME, "q");
    let keep = [legacy(HOME, "p2"), legacy(&format!("{HOME}.extra"), "p"),
        legacy(&format!("{HOME}/other"), "p"), legacy(AWAY, "p"),
        format!("silo.browsePrefs.{HOME}.p.movies")];
    for key in [&first, &last].into_iter().chain(keep[..4].iter()) {
        store.set(key.clone(), "old".into());
    }
    reg.remove_account(&mut store, HOME, Some("viewer")).unwrap();
    let _ = reg.forget_account_data(&mut store, HOME, "viewer", &["p", "absent"]).unwrap();
    store.save();
    drop((store, reg));
    let mut store = disk.open();
    let mut reg = Registry::default();
    assert!(store.get(&first).is_some() && store.get(&last).is_some());
    let late = legacy(HOME, "absent");
    store.set(late.clone(), "new".into());
    store.set(keep[4].clone(), "new".into());
    reg.remove_account(&mut store, HOME, Some("second")).unwrap();
    let _ = reg.forget_account_data(&mut store, &format!("{HOME}/"), "second", &["q"]).unwrap();
    store.save();
    let file = disk.open();
    assert!(file.get(&first).is_none() && file.get(&last).is_none());
    assert!(file.get(&late).is_some() && keep.iter().all(|key| file.get(key).is_some()));
}

#[test]
fn home_removal_corrupt_deferred_values_cannot_name_arbitrary_targets() {
    let (_disk, mut store, mut reg) = fixture();
    reg.add_sign_in(&mut store, &login(HOME, "second"), false, 2).unwrap();
    let old = format!("silo-webos-home-sections.{HOME}.p");
    let neighbor = format!("silo-webos-home-sections.{HOME}.extra.p");
    let unrelated = format!("silo-webos-home-sections.{HOME}.p2");
    for key in [&old, &neighbor, &unrelated] { store.set(key.clone(), "old".into()); }
    reg.remove_account(&mut store, HOME, Some("viewer")).unwrap();
    let before = store.keys();
    let _ = reg.forget_account_data(&mut store, HOME, "viewer", &["p"]).unwrap();
    for key in store.keys().into_iter().filter(|k| !before.contains(k)) {
        assert!(!key.contains(HOME) && !store.get(&key).unwrap().contains(HOME));
        store.set(key, json!([neighbor, unrelated, SERVERS]).to_string());
    }
    reg.remove_account(&mut store, HOME, Some("second")).unwrap();
    let _ = reg.forget_account_data(&mut store, HOME, "second", &[]).unwrap();
    assert!(store.get(&neighbor).is_some() && store.get(&unrelated).is_some() && store.get(SERVERS).is_some());
}

#[test]
fn home_atomic_removal_and_retry_publish_one_complete_snapshot() {
    for server in [false, true] {
        let (disk, mut store, mut reg) = fixture();
        let marker = reg.selected_lifetime(&store).unwrap();
        reg.remember_profiles(&store, &marker, &[json!({"id":"chooser"})]);
        let gone = [format!("luge-home-sections-v2|{}", json!([HOME,"viewer","hidden"])),
            format!("luge-recent-searches-v1|{HOME}/|viewer|p"),
            format!("silo-webos-home-sections.{HOME}.p"),
            format!("silo-webos-home-sections.{HOME}/.chooser"),
            format!("silo.browsePrefs.{HOME}.p.movies")];
        let keep = [format!("luge-home-sections-v2|{}", json!([AWAY,"viewer","p"])),
            format!("silo-webos-home-sections.{HOME}.unknown"),
            format!("silo-webos-home-sections.{HOME}.extra.p"),
            format!("luge-recent-searches-v1|{AWAY}|viewer|p")];
        for k in gone.iter().chain(keep.iter()) { store.set(k.clone(), "synthetic".into()); }
        store.set(PIN.into(), "unchanged".into());
        store.save();
        let remove = |reg: &mut Registry, store: &mut Store| {
            if server { reg.remove_household(store, "one", HOME).map(|_| ()) }
            else { reg.remove_account(store, HOME, Some("viewer")) }
        };
        disk.block();
        assert_eq!(remove(&mut reg, &mut store), Err(Error::Save));
        assert!(marker.upgrade().is_some());
        for before in [&store, &disk.open()] {
            assert!(gone.iter().chain(keep.iter()).all(|k| before.get(k).is_some()));
            assert!(Registry::default().saved_accounts(before).unwrap() == 2);
        }
        disk.allow();
        remove(&mut reg, &mut store).unwrap();
        // Simulate exit before the UI callback or logout response, without Store::save.
        let after = disk.open();
        assert!(marker.upgrade().is_none());
        assert!(Registry::default().saved_accounts(&after).unwrap() == 1);
        assert!(gone.iter().all(|k| after.get(k).is_none() && store.get(k).is_none()));
        assert!(keep.iter().all(|k| after.get(k).is_some()));
        assert!(after.get(PIN).as_deref() == Some("unchanged"));
    }
}

#[test]
fn home_atomic_live_server_then_expired_alias_releases_only_proven_keys_after_restart() {
    let (disk, mut store, mut reg) = fixture();
    let mut rows: Value = serde_json::from_str(&store.get(SERVERS).unwrap()).unwrap();
    rows.as_array_mut().unwrap().push(json!({"id":"alias","url":format!("{HOME}/"),
        "accounts":[{"id":"expired","userId":"viewer"}]}));
    store.set(SERVERS.into(), rows.to_string());
    let old = format!("silo-webos-home-sections.{HOME}/.p");
    let other = format!("silo-webos-home-sections.{HOME}.p2");
    let layout = format!("luge-home-sections-v2|{}", json!([HOME,"viewer","p"]));
    let search = format!("luge-recent-searches-v1|{HOME}|viewer|p");
    for key in [&old, &other, &layout, &search] { store.set(key.clone(), "keep".into()); }
    store.save();
    let departed = reg.remove_household(&mut store, "one", HOME).unwrap();
    for (user, profiles) in departed {
        let ids = profiles.iter().map(String::as_str).collect::<Vec<_>>();
        assert_eq!(reg.cleanup_departure(&mut store, HOME, &user, &ids).unwrap(), Cleanup::StillSignedIn);
    }
    drop((store, reg));
    let mut store = disk.open();
    assert!([&old, &other, &layout, &search].iter().all(|k| store.get(k).is_some()));
    let marks = store.keys().into_iter().filter(|k| k.starts_with("luge-home-deferred-v1|")).collect::<Vec<_>>();
    assert_eq!(marks.len(), 1);
    assert!(!marks[0].contains(HOME) && !store.get(&marks[0]).unwrap().contains(HOME));
    let mut reg = Registry::default();
    disk.block();
    assert_eq!(reg.remove_account(&mut store, HOME, Some("viewer")), Err(Error::Save));
    assert!(disk.open().get(&marks[0]).is_some() && store.get(&old).is_some());
    disk.allow();
    reg.remove_account(&mut store, HOME, Some("viewer")).unwrap();
    let after = disk.open();
    assert!([&old, &layout, &search, &marks[0]].iter().all(|k| after.get(k).is_none()));
    assert!(after.get(&other).is_some());
}

#[test]
fn home_atomic_dotted_legacy_collision_survives_either_departure_and_late_reply() {
    for remove_long in [true, false] {
        let (disk, mut store, mut reg) = fixture();
        let long = format!("{HOME}.extra");
        let mut rows: Value = serde_json::from_str(&store.get(SERVERS).unwrap()).unwrap();
        rows[0]["accounts"][0]["session"]["profileId"] = json!("extra.p");
        rows.as_array_mut().unwrap().push(row("long", &long));
        store.set(SERVERS.into(), rows.to_string());
        let overlap = format!("silo-webos-home-sections.{long}.p");
        let (server, url, profile) = if remove_long { ("long", long.as_str(), "p") }
            else { ("one", HOME, "extra.p") };
        store.set(overlap.clone(), "shared".into());
        store.save();
        reg.remove_household(&mut store, server, url).unwrap();
        let _ = reg.cleanup_departure(&mut store, url, "viewer", &[profile]).unwrap();
        assert!(store.get(&overlap).is_some() && disk.open().get(&overlap).is_some());
    }
}

#[test]
fn home_atomic_corrupt_or_transplanted_marker_never_selects_a_key() {
    let (disk, mut store, mut reg) = fixture();
    reg.add_sign_in(&mut store, &login(HOME, "second"), false, 2).unwrap();
    let old = format!("silo-webos-home-sections.{HOME}.p");
    let neighbor = format!("silo-webos-home-sections.{AWAY}.p");
    let keep = format!("silo-webos-home-sections.{HOME}.unrelated");
    for key in [&old, &neighbor, &keep] { store.set(key.clone(), "synthetic".into()); }
    reg.remove_account(&mut store, HOME, Some("viewer")).unwrap();
    let mut store = disk.open();
    let marker = store.keys().into_iter().find(|k| k.starts_with("luge-home-deferred-v1|")).unwrap();
    let proof = store.get(&marker).unwrap();
    store.set(marker.clone(), json!([keep, neighbor, SERVERS]).to_string());
    store.save();
    let mut store = disk.open();
    let mut reg = Registry::default();
    reg.remove_account(&mut store, HOME, Some("second")).unwrap();
    let mut store = disk.open();
    assert!(store.get(&marker).is_none());
    assert!(store.get(SERVERS).is_some() && [&old, &neighbor, &keep].iter().all(|k| store.get(k).is_some()));
    // A copy of the old list stored under an unrelated address cannot authorize deletion.
    let mut other = login(AWAY, "remaining");
    other["profileId"] = json!("another");
    reg.add_sign_in(&mut store, &other, false, 3).unwrap();
    reg.remove_account(&mut store, AWAY, Some("viewer")).unwrap();
    let mut store = disk.open();
    let away_marker = store.keys().into_iter().find(|k| k.starts_with("luge-home-deferred-v1|")).unwrap();
    assert!(marker != away_marker);
    store.set(away_marker.clone(), proof);
    store.save();
    let mut store = disk.open();
    Registry::default().remove_account(&mut store, AWAY, Some("remaining")).unwrap();
    assert!(disk.open().get(&neighbor).is_some() && disk.open().get(&away_marker).is_none());
}

#[test]
fn home_atomic_registry_allowlist_and_exact_layout_scope() {
    let (disk, mut store, _) = fixture();
    let key = format!("luge-home-sections-v2|{}", json!([HOME,"viewer","p"]));
    let keep = format!("luge-home-sections-v2|{}", json!([HOME,"viewer","p","extra"]));
    for k in [&key, &keep] { store.set(k.clone(), "keep".into()); }
    store.save();
    let rows = json!([row("two", AWAY)]).to_string();
    assert!(!store.commit_account(&json!([[SERVERS,rows],[key,null]]).to_string()));
    assert!(disk.open().get(&key).is_some());
    assert!(store.commit_account(&json!([[SERVERS,rows]]).to_string()));
    assert!(disk.open().get(&key).is_none() && disk.open().get(&keep).is_some());
}

#[test]
fn home_atomic_browse_dotted_mount_protects_both_directions_and_late_replies() {
    for remove_long in [true, false] {
        for expired in [true, false] {
            let (disk, mut store, mut reg) = fixture();
            let long = format!("{HOME}.extra");
            let mut rows: Value = serde_json::from_str(&store.get(SERVERS).unwrap()).unwrap();
            rows[0]["accounts"][0]["session"]["profileId"] = json!("extra.p");
            rows.as_array_mut().unwrap().push(row("long", &format!("{long}/")));
            if expired {
                let survivor = if remove_long { 0usize } else { 2usize };
                rows[survivor]["accounts"][0].as_object_mut().unwrap().remove("session");
            }
            store.set(SERVERS.into(), rows.to_string());
            let (id, url, profile, other) = if remove_long {
                ("long", format!("{long}/"), "p", HOME)
            } else {
                ("one", HOME.to_owned(), "extra.p", long.as_str())
            };
            let base = format!("silo.browsePrefs.{long}.p");
            let shared = ["all.state", "all.preserve", "14.type-series.state",
                          "14.type-series.preserve", "sort", "movies", "series"]
                .map(|field| format!("{base}.{field}"));
            let late = format!("{base}.77.preserve");
            let other_layout = format!("luge-home-sections-v2|{}", json!([other,"viewer","p"]));
            let other_history = format!("luge-recent-searches-v1|{other}|viewer|p");
            let own_layout = format!("luge-home-sections-v2|{}", json!([url,"viewer",profile]));
            for k in shared.iter().chain([&other_layout, &other_history, &own_layout]) {
                store.set(k.clone(), "synthetic".into());
            }
            store.save();
            reg.remove_household(&mut store, id, &url).unwrap();
            let mut reopened = disk.open();
            assert!(reopened.get(&own_layout).is_none());
            assert!(shared.iter().all(|k| reopened.get(k).as_deref() == Some("synthetic")));
            // Recreate a collision independently of the first pass, before a late logout reply.
            reopened.set(late.clone(), "false".into());
            reopened.save();
            let mut restart = Registry::default();
            let _ = restart.cleanup_departure(&mut reopened, &url, "viewer", &[profile]).unwrap();
            let after = disk.open();
            assert!(after.get(&late).as_deref() == Some("false"));
            assert!(shared.iter().chain([&other_layout, &other_history])
                .all(|k| after.get(k).as_deref() == Some("synthetic")));
        }
    }
}

#[test]
fn home_atomic_browse_unselected_neighbor_and_nonoverlapping_keys() {
    let (disk, mut store, mut reg) = fixture();
    let long = format!("{HOME}.extra");
    let mut rows: Value = serde_json::from_str(&store.get(SERVERS).unwrap()).unwrap();
    rows[0]["accounts"][0]["session"]["profileId"] = json!("extra.p");
    let mut neighbor = row("neighbor", &long);
    neighbor["accounts"][0]["session"]["profileId"] = json!("unrelated");
    rows.as_array_mut().unwrap().push(neighbor);
    store.set(SERVERS.into(), rows.to_string());
    let keep = [
        format!("silo.browsePrefs.{long}.p.all.state"),
        format!("silo.browsePrefs.{long}.p.all.preserve"),
        format!("silo.browsePrefs.{long}.unrelated.movies"),
        format!("silo.browsePrefs.{HOME}Extra.extra.p.sort"),
        format!("silo.browsePrefs.{HOME}/other.extra.p.sort"),
        format!("silo.browsePrefs.{HOME}.private.unknown"),
        format!("silo.browsePrefs.{HOME}.private2.all.state"),
    ];
    let gone = [
        format!("silo.browsePrefs.{HOME}/.extra.p.all.state"),
        format!("silo.browsePrefs.{HOME}.private.all.preserve"),
        format!("silo.browsePrefs.{HOME}.private.14.type-movie.state"),
        format!("silo.browsePrefs.{HOME}.extra2.p.movies"),
    ];
    for key in keep.iter().chain(gone.iter()) { store.set(key.clone(), "synthetic".into()); }
    store.save();
    reg.remove_account(&mut store, HOME, Some("viewer")).unwrap();
    assert!(disk.open().get(&gone[0]).is_none());
    let _ = reg.cleanup_departure(&mut store, HOME, "viewer", &["extra.p","private","extra2.p"]).unwrap();
    let after = disk.open();
    assert!(keep.iter().all(|key| after.get(key).is_some()));
    assert!(gone.iter().all(|key| after.get(key).is_none()));
}

#[test]
fn privacy_departure_protects_another_accounts_unselected_profile_after_retry() {
    for evidence in ["chooser", "layout", "upper", "search"] {
        let (disk, mut store, mut reg) = fixture();
        let mut second = login(HOME, "second");
        second["profileId"] = json!("q");
        reg.add_sign_in(&mut store, &second, true, 2).unwrap();
        let marker = reg.selected_lifetime(&store).unwrap();
        reg.remember_profiles(&store, &marker, &[json!({"id":"p"})]);
        let key = match evidence {
            "layout" => format!("luge-home-sections-v2|{}", json!([HOME,"second","p"])),
            "upper" => format!("luge-upper-v1|{}", json!([HOME,"second","p"])),
            "search" => format!("luge-recent-searches-v1|{HOME}/|second|p"),
            _ => String::new(),
        };
        if !key.is_empty() { store.set(key.clone(), "[]".into()); }
        let browse = format!("silo.browsePrefs.{HOME}.p.all.state");
        let private = format!("luge-recent-searches-v1|{HOME}|viewer|p");
        let accent = "luge-profile-accent-v1";
        let palette = json!({(format!("{HOME}|p")):"blue"}).to_string();
        store.set(accent.into(), palette.clone());
        store.set(browse.clone(), "keep".into());
        store.set(private.clone(), "[]".into());
        store.save();
        if evidence != "chooser" {
            drop((reg, store));
            reg = Registry::default();
            store = disk.open();
        }
        disk.block();
        assert_eq!(reg.remove_account(&mut store, HOME, Some("viewer")), Err(Error::Save));
        assert!(disk.open().get(&private).is_some() && store.get(&browse).is_some());
        disk.allow();
        reg.remove_account(&mut store, HOME, Some("viewer")).unwrap();
        for late in [false, true] {
            if late { let _ = reg.cleanup_departure(&mut store, HOME, "viewer", &["p"]).unwrap(); }
            let saved = disk.open();
            assert!(saved.get(&private).is_none());
            assert!(saved.get(&browse).is_some(), "{evidence}");
            assert!(saved.get(accent).as_ref() == Some(&palette));
            assert!(key.is_empty() || saved.get(&key).is_some());
        }
    }
}

#[test]
fn privacy_account_bound_navigation_retires_even_after_a_profile_switch() {
    for profile in ["p", "previous"] {
        let (disk, mut store, mut reg) = fixture();
        let mut second = login(HOME, "second");
        second["profileId"] = json!("p");
        reg.add_sign_in(&mut store, &second, false, 2).unwrap();
        store.set(NAVIGATION_KEY.into(), json!({"serverUrl":HOME,"userId":"viewer","profileId":profile}).to_string());
        reg.remove_account(&mut store, HOME, Some("viewer")).unwrap();
        assert!(disk.open().get(NAVIGATION_KEY).is_none());
    }
}

#[test]
fn privacy_restart_only_installed_owners_protect_matching_preference_scopes() {
    let (disk, mut store, mut reg) = fixture();
    let mut rows: Value = serde_json::from_str(&store.get(SERVERS).unwrap()).unwrap();
    rows[1]["accounts"][0]["session"]["profileId"] = json!("q");
    store.set(SERVERS.into(), rows.to_string());
    let browse = format!("silo.browsePrefs.{HOME}.p.all.state");
    let matches = "silo.subtitleMatchesDevice.p";
    let away = format!("luge-upper-v1|{}", json!([AWAY,"viewer","p"]));
    let orphan = format!("luge-home-sections-v2|{}", json!([HOME,"gone","p"]));
    for key in [browse.as_str(), matches, &away, &orphan] {
        store.set(key.into(), "keep".into());
    }
    store.save();
    drop(store);
    reg.remove_account(&mut disk.open(), HOME, Some("viewer")).unwrap();
    let saved = disk.open();
    assert!(saved.get(&browse).is_none());
    assert!(saved.get(matches).is_some());
    assert!(saved.get(&away).is_some() && saved.get(&orphan).is_some());
}
