use serde_json::json;

fn applies(reply: &str) -> bool { super::classify(reply) == super::Model::CxGx }

#[test]
fn the_storage_change_is_limited_to_positive_cx_and_gx_replies() {
    let matches = |model: &str, sdk: &str| applies(&json!({
        "returnValue": true, "modelName": model, "sdkVersion": sdk
    }).to_string());
    for model in ["OLED48CX", "OLED55CX6LA", "OLED65CXPUA", "OLED77CX9LA", "OLED55GX",
        "OLED55GX6LA", "OLED65GXPUA", "OLED77GXPTA"] {
        assert!(matches(model, "5.5.0"), "{model}");
    }
    for model in ["", "OLED48GX", "OLED55BX", "OLED55C1", "OLED65G1", "OLED55C14LB",
        "OLED55CX6LA!", "not OLED55CX", "OLED55GX-plus", "CX", "OLED55CXX",
        "OLED83CX", "OLED55GX6LA beta", "oled55cx", "OLED55CX\0"] {
        assert!(!matches(model, "5.5.0"), "{model}");
    }
    for sdk in ["", "5a", "5.1.", "5.5.0.0", "05.0.0", "6.0.1", "4.5.3", "50.0.1"] {
        assert!(!matches("OLED55CX", sdk), "{sdk}");
    }
    for bad in ["", "{}", "[]", "malformed",
        r#"{"modelName":"OLED55GX","sdkVersion":"5.0.0"}"#,
        r#"{"returnValue":false,"modelName":"OLED55GX","sdkVersion":"5.0.0"}"#,
        r#"{"returnValue":true,"modelName":"OLED55C1","modelName":"OLED55GX","sdkVersion":"5.0.0"}"#,
        r#"{"returnValue":true,"modelName":"OLED55GX","sdkVersion":5}"#] {
        assert!(!applies(bad));
    }
}

use std::{fs, os::unix::fs::PermissionsExt, path::{Path, PathBuf}};
use super::super::REGISTRY;
use super::{fixture::Peer, Store};

fn login(store: &mut Store) -> bool {
    let rows = json!([{"id":"local","activeAccountId":"a","url":"https://silo.test",
        "accounts":[{"id":"a","userId":"reader","session":{"serverUrl":"https://silo.test",
            "userId":"reader","refreshToken":"synthetic-renewal","accessToken":""}}]}]);
    store.first_login(&json!([[REGISTRY,rows.to_string()],["silo-webos-active-server-v1","local"]]).to_string())
}

fn open(m: &Media, peer: &Peer) -> Store { Store::from_service(&m.0, peer.clone()).unwrap() }

fn active(m: &Media, peer: &Peer) -> Store {
    let mut store = open(m, peer);
    assert!(login(&mut store));
    store
}


struct Media(PathBuf);
impl Media {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("luge-test-{}", crate::core::random(12).unwrap()));
        fs::create_dir_all(root.join("developer/temp/io.github.altheus.luge-spool")).unwrap();
        fs::create_dir(root.join("internal")).unwrap();
        Self(root)
    }
    fn old(&self) -> PathBuf { self.0.join("developer/temp/io.github.altheus.luge-spool/spool.json") }
    fn sweep(&self) {
        fn widen(p: &Path) {
            if p.is_dir() {
                for f in fs::read_dir(p).unwrap() { widen(&f.unwrap().path()); }
            }
            fs::set_permissions(p, fs::Permissions::from_mode(0o775)).unwrap();
        }
        widen(&self.0.join("developer"));
    }
}
impl Drop for Media {
    fn drop(&mut self) { fs::remove_dir_all(&self.0).unwrap(); }
}

#[test]
fn an_independent_private_pin_survives_without_copying_an_account_or_phone() {
    use crate::runtime::cxgx_child as child;
    let m = Media::new();
    let internal = m.0.join("internal/.io.github.altheus.luge-spool.json");
    let mut previous = super::Store::open(vec![internal.clone()]);
    child::begin_set(&previous, "9821").unwrap().run().finish_set(&mut previous).unwrap();
    let tries = json!({"count":5,"at":9000}).to_string();
    let pin = previous.get("silo-webos-child-pin-v1");
    assert!(previous.commit_account(&json!([
        [REGISTRY,"do not import"],
        ["silo-webos-child-held-v1",r#"{"serverUrl":"retired","userId":"gone"}"#],
        ["silo-webos-child-pin-tries-v1", tries]
    ]).to_string()));
    previous.set("silo-webos-allowed-phones-v1".into(), "refused".into());
    previous.save();
    let old = fs::read(&internal).unwrap();
    let peer = Peer::without_keys();
    let mut store = open(&m, &peer);
    assert!(store.retained_pin());
    assert!(login(&mut store));
    assert!(store.get("silo-webos-child-pin-v1") == pin);
    assert!(!store.get(REGISTRY).unwrap().contains("do not import"));
    assert!(store.get("silo-webos-allowed-phones-v1").is_none());
    assert!(store.get("silo-webos-child-held-v1").is_none());
    assert!(store.pin_required());
    assert!(!store.confirm_pin("9821", 9001).unwrap());
    assert!(!store.confirm_pin("1042", 9000 + 86_400_000).unwrap());
    drop(store);
    m.sweep();
    let mut store = open(&m, &peer);
    assert!(store.pin_required());
    assert!(store.confirm_pin("9821", 9000 + 2 * 86_400_000).unwrap());
    assert!(!store.pin_required());
    drop(store);
    let store = open(&m, &peer);
    assert!(!store.pin_required());
    assert!(store.get("silo-webos-child-pin-v1") == pin);
    assert_eq!(fs::read(&internal).unwrap(), old);
}

#[test]
fn startup_reads_neither_seed_nor_legacy_account_on_affected_sets() {
    use super::{Opening, Store};
    let id = "io.github.altheus.luge";
    let info = |model: &str| json!({"returnValue":true,"modelName":model,"sdkVersion":"5.0.2"}).to_string();
    let seed = json!({ (REGISTRY):"package"}).to_string();
    for model in ["OLED55GX6LA", "OLED48CXPUA"] {
        let m = Media::new();
        let other = m.0.join(format!("developer/{id}-spool.json"));
        let old = json!({ (REGISTRY):"unsafe"}).to_string();
        fs::write(&other, &old).unwrap();
        fs::write(m.old(), &old).unwrap();
        m.sweep();
        let mut start = Store::for_tv(&m.0, id, Some(&info(model)), &seed);
        assert!(start.is_empty());
        assert!(matches!(start.opening.take(), Some(Opening::Database(_))));
        assert_eq!(fs::read_to_string(other).unwrap(), old);
        assert_eq!(fs::read_to_string(m.old()).unwrap(), old);
        let peer = Peer::without_keys();
        let db = open(&m, &peer);
        assert!(db.provisional() && db.get(REGISTRY).is_none());
        assert_eq!(peer.0.lock().unwrap().writes, 0);
        let next = Store::for_tv(&m.0, id, None, &seed);
        assert!(next.is_empty());
        assert!(next.opening.is_some());
    }
    for reply in [Some(info("OLED55G1")), Some(info("OLED55BX")), Some(info("UNLISTED99"))] {
        let m = Media::new();
        let open = || Store::for_tv(&m.0, id, reply.as_deref(), &seed);
        let mut first = open();
        assert!(first.opening.is_none());
        assert!(!first.protected());
        assert!(first.get(REGISTRY).as_deref() == Some("package"));
        assert!(first.commit_account(&json!([[REGISTRY,"prior"]]).to_string()));
        assert!(open().get(REGISTRY).as_deref() == Some("prior"));

    }
}

#[test]
fn an_incomplete_first_lookup_and_inaccessible_temp_never_release_old_accounts() {
    let m = Media::new();
    let flat = m.0.join("developer/io.github.altheus.luge-spool.json");
    let old = json!({ (REGISTRY):"suspect"}).to_string();
    fs::write(&flat, &old).unwrap();
    m.sweep();
    for mode in [0o775, 0o000] {
        let temp = m.0.join("developer/temp");
        fs::set_permissions(&temp, fs::Permissions::from_mode(mode)).unwrap();
        for reply in [None, Some("{}"), Some("bad reply"),
            Some(r#"{"returnValue":false,"modelName":"OLED55C1","sdkVersion":"5.0.2"}"#),
            Some(r#"{"returnValue":true,"modelName":"","sdkVersion":"5.0.2"}"#),
            Some(r#"{"returnValue":true,"modelName":"  OLED55GX6LA","sdkVersion":"5.0.2"}"#),
            Some(r#"{"returnValue":true,"modelName":"oled55cx","sdkVersion":"5.0.2"}"#),
            Some(r#"{"returnValue":true,"modelName":"OLED55GX6LA","sdkVersion":"?"}"#)] {
            let mut first = super::Store::for_tv(&m.0, "io.github.altheus.luge", reply, &old);
            assert!(first.opening.is_some() && first.is_empty());
            assert!(!first.commit_account(&json!([[REGISTRY,"test"]]).to_string()));
            assert_eq!(fs::read_to_string(&flat).unwrap(), old);
        }
        fs::set_permissions(temp, fs::Permissions::from_mode(0o775)).unwrap();
    }
}

#[test]
fn a_temporarily_unreadable_private_lock_cannot_be_treated_as_missing() {
    use crate::runtime::cxgx_child as child;
    let m = Media::new();
    let folder = m.0.join("internal");
    let mut previous = super::Store::open(vec![folder.join(".io.github.altheus.luge-spool.json")]);
    child::begin_set(&previous, "2109").unwrap().run().finish_set(&mut previous).unwrap();
    let tries = json!({"count":5,"at":9000}).to_string();
    assert!(previous.commit_account(&json!([["silo-webos-child-pin-tries-v1", tries]]).to_string()));
    // A non-directory in place of the parent fails even for a privileged
    // test runner. Also exercise denied traversal in the non-root suite.
    let displaced = m.0.join("unmounted");
    let privileged = unsafe { libc::geteuid() } == 0;
    if privileged {
        fs::rename(&folder, &displaced).unwrap();
        fs::write(&folder, []).unwrap();
    } else { fs::set_permissions(&folder, fs::Permissions::from_mode(0o000)).unwrap(); }
    let peer = Peer::without_keys();
    let attempts = (0..2).map(|_| Store::from_service(&m.0, peer.clone()).is_err()).collect::<Vec<_>>();
    if privileged {
        fs::remove_file(&folder).unwrap();
        fs::rename(&displaced, &folder).unwrap();
    } else { fs::set_permissions(&folder, fs::Permissions::from_mode(0o700)).unwrap(); }
    assert_eq!(attempts, [true, true]);
    assert!(peer.0.lock().unwrap().object.is_none());
    let current = active(&m, &peer);
    assert!(current.pin_required() && child::pin_wait_left(&current, 9001) > 0);
}

#[cfg(target_os = "linux")]
#[test]
fn older_verifiable_locks_use_their_own_parameters() {
    use data_encoding::BASE64;
    let m = Media::new();
    let file = m.0.join("internal/.io.github.altheus.luge-spool.json");
    let mut previous = super::Store::open(vec![file.clone()]);
    let salt = [83; 24];
    let rounds = 80_000;
    let digits = "7".repeat(4);
    let hash = pbkdf2::pbkdf2_hmac_array::<sha2::Sha256, 32>(digits.as_bytes(), &salt, rounds);
    let pin = json!({"iterations":rounds,"salt":BASE64.encode(&salt),"hash":BASE64.encode(&hash)}).to_string();
    assert!(previous.commit_account(&json!([["silo-webos-child-pin-v1",pin]]).to_string()));
    fs::set_permissions(&file, fs::Permissions::from_mode(0o400)).unwrap();
    let mut store = active(&m, &Peer::without_keys());
    assert!(store.pin_required());
    assert!(store.confirm_pin(&digits, 5000).unwrap());
}

#[test]
fn setup_stays_in_memory_and_only_a_fresh_login_may_create_the_account_document() {
    let m = Media::new();
    let peer = Peer::without_keys();
    let mut store = open(&m, &peer);
    assert!(store.provisional());
    assert!(store.commit_account(&json!([[REGISTRY,"[]"]]).to_string()));
    store.set(crate::core::SETTINGS.into(), "{}".into());
    store.save();
    assert!(peer.0.lock().unwrap().object.is_none());
    assert!(!store.commit_account(&json!([[REGISTRY,"bad"]]).to_string()));
    assert!(login(&mut store));
    assert!(!store.provisional());
    assert!(open(&m,&peer).get(REGISTRY).is_some());
}

#[test]
fn the_helper_rejects_a_plain_first_write_and_a_downgrade_of_encrypted_state() {
    use plx_os::storage::{client, state::{Generation, PublicPayload}, wire::*};
    let m = Media::new();
    let mut peer = Peer::default();
    let attempt = |peer: &mut Peer, expected, protection| {
        let mutation = WireMutation::ReplaceAuth { public: serde_json::to_value(PublicPayload::default()).unwrap(),
            payload: SecretString("unverified".into()), protection };
        let _ = client::commit_with(peer, expected, Generation::random().unwrap(), mutation);
    };
    attempt(&mut peer, None, ProtectionRequest::Db8AclOnlyExplicit);
    assert!(peer.0.lock().unwrap().object.is_none());
    drop(active(&m,&peer));
    let client::Load::Present(snapshot) = client::load_spool_with(&mut peer).unwrap() else { panic!() };
    let before = peer.0.lock().unwrap().object.clone();
    peer.0.lock().unwrap().no_key = true;
    for choice in [ProtectionRequest::Db8AclOnlyExplicit,ProtectionRequest::KeymanagerWithAclFallback] {
        attempt(&mut peer, Some((&snapshot.db_rev,snapshot.state.expected())), choice);
        assert!(peer.0.lock().unwrap().object == before);
    }
}

#[test]
fn an_encrypted_account_cannot_be_replaced_during_a_key_service_outage() {
    let m = Media::new();
    let peer = Peer::default();
    let mut store = active(&m, &peer);
    let encrypted = peer.0.lock().unwrap().object.clone();
    assert!(!encrypted.as_ref().unwrap().to_string().contains("synthetic-renewal"));
    peer.0.lock().unwrap().no_key = true;
    assert!(!store.commit_account(&json!([[REGISTRY,"[]"]]).to_string()));
    assert!(store.fenced());
    assert!(Store::from_service(&m.0, peer.clone()).is_err());
    assert!(peer.0.lock().unwrap().object == encrypted);
    peer.0.lock().unwrap().no_key = false;
    assert!(open(&m,&peer).get(REGISTRY).unwrap().contains("synthetic-renewal"));
}

#[test]
fn cxgx_handles_first_login_seal_and_readback_fallback_and_a_delayed_sweep() {
    let m = Media::new();
    let old = json!({ (REGISTRY):"exposed","silo-webos-allowed-phones-v1":"exposed"}).to_string();
    fs::write(m.old(), &old).unwrap();
    for readback in [false,true] {
        let peer = Peer::default();
        { let mut db=peer.0.lock().unwrap(); db.no_key=!readback; db.fail_readback=readback; }
        let mut store = active(&m, &peer);
        let object = peer.0.lock().unwrap().object.clone().unwrap();
        assert!(object.to_string().contains("db8-acl-only-v1"));
        assert!(object.to_string().contains(if readback {"postwrite_readback_repair"} else {"seal"}));
        m.sweep();
        assert!(store.get(crate::phones::KEY).is_none());
        assert!(store.commit_account(&json!([[REGISTRY,"[]"]]).to_string()));
        m.sweep();
        assert_eq!(open(&m,&peer).get(REGISTRY).as_deref(),Some("[]"));
        assert_eq!(fs::read_to_string(m.old()).unwrap(), old);
    }
}

#[test]
fn an_unstable_pin_source_requires_a_new_setup_check() {
    use crate::runtime::cxgx_child as child;
    let m = Media::new();
    let peer = Peer::without_keys();
    let mut store = open(&m, &peer);
    let mut prior = Store::open(vec![m.0.join("internal/.io.github.altheus.luge-spool.json")]);
    child::begin_set(&prior, "4321").unwrap().run().finish_set(&mut prior).unwrap();
    assert!(!login(&mut store) && store.fenced());
    assert!(peer.0.lock().unwrap().object.is_none());
    assert!(active(&m, &peer).pin_required());
}

#[test]
fn a_racing_creator_loses_and_a_lost_reply_needs_exact_readback() {
    for peer in [Peer::default(), Peer::without_keys()] {
        let m = Media::new();
        let mut stale = open(&m, &peer);
        peer.0.lock().unwrap().lose_reply = true;
        let mut current = active(&m, &peer);
        let prior = peer.0.lock().unwrap().object.clone();
        assert!(!login(&mut stale) && stale.fenced());
        assert!(peer.0.lock().unwrap().object == prior);
        peer.0.lock().unwrap().lose_reply = true;
        assert!(current.commit_account(&json!([[REGISTRY,"[]"]]).to_string()));
        assert_eq!(open(&m,&peer).get(REGISTRY).as_deref(),Some("[]"));
    }
}

#[test]
fn interrupted_removal_never_resumes_the_outgoing_login() {
    for peer in [Peer::default(), Peer::without_keys()] {
        let m = Media::new();
        let mut store = active(&m, &peer);
        peer.0.lock().unwrap().interrupt = true;
        assert!(!store.commit_account(&json!([[REGISTRY,"[]"]]).to_string()));
        assert!(store.fenced());
        assert!(Store::from_service(&m.0, peer.clone()).is_err());
        { let mut db = peer.0.lock().unwrap(); db.interrupt = false; db.unavailable = false; }
        assert_eq!(open(&m,&peer).get(REGISTRY).as_deref(), Some("[]"));
        assert!(!login(&mut store));
    }
}
