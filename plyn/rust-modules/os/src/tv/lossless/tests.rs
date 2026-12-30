use super::*;
use std::cell::Cell;
use serde_json::json;

fn link() -> receiver::Link {
    receiver::Link { output: receiver::Output::Earc, pass_through: true, true_hd: 8, dts_hd: 8 }
}

fn reply(s: &str) -> String {
    json!({"returnValue":true,"stdoutString":s}).to_string()
}

#[test]
fn exact_install_and_known_firmware_only() {
    let dir = "/media/developer/apps/usr/palm/applications/io.github.altheus.luge";
    assert!(installed(Path::new(dir), paths::SPOOL_APP_ID));
    for other in ["", "io.github.altheus.luge.beta", "io.github.altheus.luge/.."] {
        assert!(!installed(Path::new(dir), other));
        assert!(!installed(&Path::new(dir).join(other), other));
    }
    assert!(!installed(Path::new("/tmp/io.github.altheus.luge"), paths::SPOOL_APP_ID));
    let valid = json!({"returnValue":true,"modelName":"OLED65C14LB","sdkVersion":"6.5.3","firmwareVersion":"03.53.45"});
    assert!(supported(&valid.to_string(),"4.4.84\n"));
    assert!(!supported(&valid.to_string(),"4.4.84-other"));
    for (field, value) in [("modelName","OLED65C10-other"),("modelName","OLED65C24LB"),
        ("firmwareVersion","03.53.46"), ("sdkVersion","6beta"), ("sdkVersion","7.0.0"), ("returnValue","true")] {
        let mut tv = valid.clone();
        tv[field] = value.into();
        assert!(!supported(&tv.to_string(), "4.4.84"));
    }
}

#[test]
fn offering_setup_requires_a_supported_tv_and_positive_read_only_root_status() {
    let tv = json!({"returnValue":true,"modelName":"OLED65C14LB","sdkVersion":"6.5.3",
        "firmwareVersion":"03.53.45"}).to_string();
    assert_eq!(prerequisites("4.4.83", |_| panic!("no call")), Err(Problem::Unsupported));
    for model in ["OLED55B16LA", "86QNED919PA"] {
        assert_eq!(prerequisites("4.4.84", |req| {
            assert!(req.command().is_none() && !req.checks_root());
            Ok(tv.replace("OLED65C14LB", model))
        }), Err(Problem::Unsupported));
    }
    assert_eq!(prerequisites("4.4.84", |req| {
        assert!(req.command().is_none() && !req.checks_root());
        Ok("{}".into())
    }), Err(Problem::Unsupported));
    for (reply,expected) in [
        (r#"{"returnValue":true}"#, Ok(())),
        (r#"{"returnValue":false}"#, Err(Problem::NoRoot)),
        (r#"{"returnValue":"true"}"#, Err(Problem::Unavailable)),
        (r#"{"returnValue":true,"errorCode":1}"#, Err(Problem::Unavailable)),
        ("garbage", Err(Problem::Unavailable)),
    ] {
        let calls = std::cell::Cell::new(0);
        assert_eq!(prerequisites("4.4.84", |req| {
            assert!(req.command().is_none());
            assert_eq!(req.checks_root(),calls.get() == 1);
            calls.set(calls.get() + 1);
            Ok(if req.checks_root() { reply.into() } else { tv.clone() })
        }),expected);
        assert_eq!(calls.get(),2);
    }
}

#[test]
fn permission_and_receiver_are_both_checked_before_privileged_work() {
    let never = || -> ResultOf<bool> { panic!("no system query") };
    let mut env = Environment {
        known: &never, link: &link, access: &|_| false, call: &|_| panic!("no service"),
        download: &|_,_| panic!("no download"), permitted: &|| false,
    };
    for action in [Action::Enable, Action::Repair, Action::Remove] {
        assert_eq!(env.perform(action), Err(Problem::Cancelled));
    }
    env.permitted = &|| true;
    env.link = &receiver::Link::default;
    assert_eq!(env.perform(Action::Repair),Err(Problem::Receiver));
    env.link = &link;
    env.access = &|_| true;
    assert_eq!(env.perform(Action::Enable), Ok(Outcome::Existing));
    env.access = &|_| false;
    env.known = &|| Ok(false);
    assert_eq!(env.perform(Action::Enable), Err(Problem::Unsupported));
    assert_eq!(env.perform(Action::Repair), Err(Problem::Unsupported));
}

#[test]
fn a_service_marker_is_never_proof_of_public_app_access() {
    let count = Cell::new(0);
    let access = Cell::new(false);
    let grant = |req: &Request| {
        if req.command().unwrap().starts_with("operation=confirm\n") {
            assert!(access.get());
            return Ok(reply("LUGE_APPROVED"));
        }
        assert!(req.command().unwrap().starts_with("operation=enable\n"));
        count.set(count.get()+1);
        access.set(count.get()==2);
        Ok(reply("LUGE_READY"))
    };
    let env = Environment { known: &|| Ok(true), link: &link, access: &|_| access.get(),
        call: &grant, download: &|_,_| panic!("reuse"), permitted: &|| true };
    assert_eq!(env.perform(Action::Enable), Err(Problem::Access));
    assert_eq!(env.perform(Action::Enable), Ok(Outcome::Ready));
    assert_eq!(env.perform(Action::Repair), Ok(Outcome::Existing));
    assert_eq!(count.get(),2);
}

#[test]
fn untrusted_replies_and_wrong_artifacts_cannot_succeed() {
    for s in ["", "{}", r#"{"returnValue":false,"stdoutString":"LUGE_READY"}"#,
        r#"{"returnValue":true,"errorCode":3,"stdoutString":"LUGE_READY"}"#,
        r#"{"returnValue":true,"error":"refused","stdoutString":"LUGE_READY"}"#,
        r#"{"returnValue":true,"stderrBytes":"eA==","stdoutString":"LUGE_READY"}"#,
        &reply("LUGE_READY\n"), &reply("prefix LUGE_READY"), &reply("LUGE_READY extra")] {
        assert!(provider::reply(s).is_err());
    }
    let count = Cell::new(0);
    let fetch = |_: &Request| { count.set(count.get()+1); Ok(reply("LUGE_FETCH")) };
    let bad = |url: &str, len: usize| {
        assert!(url.starts_with("https://raw.githubusercontent.com/sostk/native-jelly/dd309e3a1c4d4c85a3b2687594dc05c16f402a24/"));
        assert!(url.ends_with("/earc_route-4.4.ko"));
        assert_eq!(len,15240);
        Some(vec![0;len])
    };
    let mut env = Environment { known: &|| Ok(true), link: &link, access: &|_| false,
        call: &fetch, download: &bad, permitted: &|| true };
    assert_eq!(env.perform(Action::Enable), Err(Problem::Integrity));
    assert_eq!(count.get(),1);
    env.download = &|_,_| None;
    assert_eq!(env.perform(Action::Repair), Err(Problem::Download));
    assert_eq!(count.get(),2);
}

#[test]
fn cleanup_after_a_firmware_change_has_no_receiver_or_download_dependency() {
    let env = Environment {
        known: &|| panic!("firmware does not control revocation"),
        access: &|_| panic!("do not open the device"),
        link: &|| panic!("no sound query"),
        download: &|_,_| panic!("no download"),
        call: &|req| {
            let cmd = req.command().unwrap();
            assert!(cmd.starts_with("operation=remove\n") && cmd.contains("module_data=''\nloader_data=''"));
            Ok(reply("LUGE_REMOVED"))
        }, permitted: &|| true,
    };
    assert_eq!(env.perform(Action::Remove),Ok(Outcome::Removed));
}

#[test]
fn withdrawal_during_a_receiver_or_access_read_prevents_dispatch() {
    let permitted = Cell::new(true);
    let mut env = Environment {
        known: &|| Ok(true), link: &|| { permitted.set(false); link() }, access: &|_| false,
        call: &|_| panic!("permission withdrawn"), download: &|_,_| panic!("no download"),
        permitted: &|| permitted.get(),
    };
    assert_eq!(env.perform(Action::Enable),Err(Problem::Cancelled));
    permitted.set(true);
    env.link = &link;
    let cancel = |_| { permitted.set(false); false };
    env.access = &cancel;
    assert_eq!(env.perform(Action::Repair),Err(Problem::Cancelled));
}

#[test]
fn approval_does_not_outlive_failed_postconditions() {
    let phase = Cell::new(0);
    let mut env = Environment {
        known: &|| Ok(true), link: &link, access: &|_| phase.get()==1,
        call: &|req| {
            let cmd = req.command().unwrap();
            if cmd.starts_with("operation=enable\n") {
                phase.set(1);
                return Ok(reply("LUGE_READY"))
            }
            assert!(cmd.starts_with("operation=confirm\n"));
            phase.set(2);
            Ok(reply("LUGE_APPROVED"))
        },
        download: &|_,_| panic!("no download"), permitted: &|| true,
    };
    assert_eq!(env.perform(Action::Enable), Err(Problem::Access));
    phase.set(0);
    let replaced = || if phase.get()==0 { link() } else { receiver::Link::default() };
    env.link = &replaced;
    assert_eq!(env.perform(Action::Enable), Err(Problem::Unconfirmed));
    assert_eq!(phase.get(),1);
}

#[test]
fn removal_is_independent_of_the_receiver_and_never_installs() {
    let mut env = Environment { known: &|| panic!("no firmware query on removal"), link: &|| panic!("no receiver needed"),
        access: &|_| panic!("do not claim a lease"), call: &|req| {
            assert!(req.command().unwrap().starts_with("operation=remove\n"));
            Ok(reply("LUGE_REMOVED"))
        }, download: &|_,_| panic!("no fetch"), permitted: &|| true };
    assert_eq!(env.perform(Action::Remove),Ok(Outcome::Removed));
    env.call = &|_| Ok(reply("LUGE_FETCH"));
    assert_eq!(env.perform(Action::Remove),Err(Problem::Unconfirmed));
    env.link = &link;
    env.known = &|| Ok(true);
    env.access = &|_| false;
    env.call = &|_| Ok(reply("LUGE_APPROVAL"));
    assert_eq!(env.perform(Action::Repair),Err(Problem::Consent));
}

#[test]
fn a_late_revoke_or_disconnect_stops_the_download() {
    for revoke in [true,false] {
        let seen = Cell::new(false);
        let mut env = Environment { known: &|| Ok(true), link: &|| if !revoke && seen.get() {
            receiver::Link::default()
        } else { link() }, access: &|_| false, call: &|_| {
            seen.set(true); Ok(reply("LUGE_FETCH"))
        }, download: &|_,_| panic!("revoked"), permitted: &|| !revoke || !seen.get() };
        assert_eq!(env.perform(Action::Repair), Err(if revoke {Problem::Cancelled} else {Problem::Receiver}));
        seen.set(false);
        env.call = &|_| Err(Problem::Unconfirmed);
        assert_eq!(env.perform(Action::Enable),Err(Problem::Unconfirmed));
    }
}
