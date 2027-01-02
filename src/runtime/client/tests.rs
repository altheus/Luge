use super::{fixture::*, *};

fn rotated() -> Value { json!({"accessToken":"renewed","refreshToken":"replacement"}) }
fn unauthorized() -> Value { json!({"error":{"status":401}}) }

fn profiles(f: &mut Fixture) -> Outcome<Result<Value>> {
    let who = f.client.session().unwrap();
    f.launch(|client| async move { client.call(&who, "profiles", json!({})).await })
}

fn read(f: &mut Fixture) -> Outcome<Result<Value>> {
    let who = f.client.session().unwrap();
    f.launch(|client| async move { client.get(&who, "/details").await })
}

#[test]
fn http_native_and_late_refusals_rotate_once_then_share_the_live_bearer() {
    let mut f = Fixture::new(viewer());
    let a = profiles(&mut f);
    let b = read(&mut f);
    let late = read(&mut f);
    let first = f.operation("profiles").0;
    let second = f.fetch().0;
    let third = f.fetch().0;
    f.reply(first, unauthorized());
    f.answer(second, 401, Value::Null);
    let (refresh, grant) = f.operation("renew");
    assert!(grant["refresh"] == "before" && f.io.take().is_none());
    f.reply(refresh, json!({"ok":rotated()}));
    let (retry, command) = f.operation("profiles");
    assert!(command["access"] == "renewed");
    let (other, work) = f.fetch();
    assert!(matches!(work, Work::Fetch { heads, .. } if heads.contains("authorization: Bearer renewed")));
    f.reply(retry, json!({"ok":[]}));
    f.answer(other, 200, json!(true));
    f.answer(third, 401, Value::Null);
    let (again, work) = f.fetch();
    assert!(matches!(work, Work::Fetch { heads, .. } if heads.contains("authorization: Bearer renewed")));
    f.answer(again, 200, json!(true));
    assert!(a.take().is_ok() && b.take().is_ok() && late.take().is_ok());
    assert!(f.saved.active().unwrap()["refreshToken"] == "replacement");
    assert!(f.io.take().is_none());
    // Default Store is memory-only, so the pair must survive a failed save.
    assert!(matches!(f.saved.event(), Some(AccountEvent::UnsavedRenewal)));
    assert!(f.saved.event().is_none());
}

#[test]
fn startup_without_bearer_refused_refresh_notifies_only_the_selected_owner() {
    let mut who = viewer();
    who["serverUrl"] = format!("{HOME}/").into();
    who["accessToken"] = "".into();
    who["profileIsChild"] = true.into();
    let mut f = Fixture::new(who);
    let a = read(&mut f);
    let b = profiles(&mut f);
    let refresh = f.operation("renew").0;
    assert!(f.io.take().is_none());
    f.reply(refresh, unauthorized());
    assert!(matches!(a.take(), Err(e) if e.code() == Some("auth_expired")));
    assert!(matches!(b.take(), Err(e) if e.code() == Some("auth_expired")));
    assert!(f.saved.active().is_none());
    assert!(f.saved.store.borrow().get("silo-webos-child-held-v1").is_some());
    assert!(matches!(f.saved.event(), Some(AccountEvent::UnsavedExpiry)));
    assert!(matches!(f.saved.event(), Some(AccountEvent::Expired { server,user }) if user == "reader" && server.trim_end_matches('/') == HOME));
    assert!(f.io.take().is_none() && f.saved.event().is_none());
}

#[test]
fn deferred_notification_is_consumed_only_if_the_expired_selection_remains() {
    let mut f = Fixture::new(viewer());
    let r = profiles(&mut f);
    let request = f.operation("profiles").0;
    f.reply(request, unauthorized());
    let refresh = f.operation("renew").0;
    f.reply(refresh, unauthorized());
    assert!(r.take().is_err());
    let mut another = viewer();
    another["refreshToken"] = "new-grant".into();
    f.replace(another);
    assert!(matches!(f.saved.event(), Some(AccountEvent::UnsavedExpiry)));
    assert!(f.saved.event().is_none());
    assert!(f.saved.active().is_some());
}

#[test]
fn no_revocation_on_transport_bad_result_unavailable_or_second_401() {
    for reply in [
        json!({"error":{"network":true}}), json!({"error":{"status":503}}),
        json!({"ok":{"accessToken":"partial"}}), json!({}), json!({"ok":rotated()}),
    ] {
        let mut f = Fixture::new(viewer());
        let a = read(&mut f);
        let id = f.fetch().0;
        f.answer(id, 401, json!({}));
        let refresh = f.operation("renew").0;
        let replacing = reply["ok"] == rotated();
        f.reply(refresh, reply);
        if replacing {
            let id = f.fetch().0;
            f.answer(id, 401, json!({}));
            assert!(matches!(f.saved.event(), Some(AccountEvent::UnsavedRenewal)));
        }
        assert!(a.take().is_err() && f.io.take().is_none());
        let live = f.saved.active().unwrap();
        assert!(live["accessToken"] == if replacing { "renewed" } else { "initial" });
        assert!(f.saved.event().is_none());
    }
}

#[test]
fn replacement_login_wins_over_late_renewal_or_refusal() {
    for reply in [unauthorized(), json!({"ok":rotated()})] {
        let mut f = Fixture::new(viewer());
        let a = profiles(&mut f);
        let id = f.operation("profiles").0;
        f.reply(id, unauthorized());
        let rotation = f.operation("renew").0;
        let mut next = viewer();
        next["refreshToken"] = "another".into();
        next["accessToken"] = "installed".into();
        f.replace(next);
        f.reply(rotation, reply);
        assert!(matches!(a.take(), Err(Error::Changed)));
        assert!(f.io.take().is_none() && f.saved.event().is_none());
        assert!(f.saved.active().unwrap()["accessToken"] == "installed");
    }
}

#[test]
fn a_new_profile_can_share_inflight_rotation_but_not_its_old_reply() {
    let mut f = Fixture::new(viewer());
    let a = read(&mut f);
    let id = f.fetch().0;
    f.answer(id, 401, Value::Null);
    let renew = f.operation("renew").0;
    let mut next = viewer();
    next["profileId"] = "two".into();
    next["profileToken"] = "proof-two".into();
    f.replace(next);
    f.client.forget();
    let b = read(&mut f);
    let id = f.fetch().0;
    f.answer(id, 401, Value::Null);
    assert!(f.io.take().is_none());
    f.reply(renew, json!({"ok":rotated()}));
    assert!(matches!(a.take(), Err(Error::Changed)));
    let (id, work) = f.fetch();
    assert!(matches!(work, Work::Fetch { heads, .. } if heads.contains("x-profile-id: two") && heads.contains("x-profile-token: proof-two")));
    f.answer(id, 200, json!(true));
    assert!(b.take().is_ok() && f.io.take().is_none());
}

#[test]
fn stale_requests_do_not_publish_after_a_viewer_or_restriction_change() {
    for (field, value) in [
        ("serverUrl", json!("https://other.test")), ("userId",json!("other")),
        ("profileId", json!("two")), ("profileToken",json!("two")), ("profileIsChild", json!(true)),
        ("generation",Value::Null),
    ] {
        let mut f = Fixture::new(viewer());
        let a = profiles(&mut f);
        let b = read(&mut f);
        let native = f.operation("profiles").0;
        let http = f.fetch().0;
        if field == "generation" { f.client.forget() }
        else { let mut changed = viewer(); changed[field] = value; f.replace(changed); }
        f.reply(native, json!({"ok":[{}]}));
        f.answer(http, 200, json!({}));
        assert!(matches!(a.take(), Err(Error::Changed)) && matches!(b.take(), Err(Error::Changed)));
        assert!(f.io.take().is_none());
    }
}

#[test]
fn signout_during_rotation_uses_the_replacement_solely_for_logout() {
    let mut f = Fixture::new(viewer());
    let request = read(&mut f);
    let id = f.fetch().0;
    f.answer(id, 401, Value::Null);
    let renew = f.operation("renew").0;
    f.saved.store.borrow_mut().remove("silo-webos-servers-v1");
    let logout = f.launch(|client| async move { client.logout(&viewer(), true).await });
    assert!(f.io.take().is_none() && logout.pending());
    f.reply(renew, json!({"ok":rotated()}));
    let (id, op) = f.operation("signOut");
    assert!(op["refresh"] == "replacement" && op["profiles"] == true);
    f.reply(id, json!({"ok":{"profiles":[],"ended":true}}));
    assert!(logout.take().is_ok() && matches!(request.take(), Err(Error::Changed)));
    assert!(matches!(f.saved.event(), Some(AccountEvent::ForgetHomeRails { server, user })
        if user == "reader" && server.trim_end_matches('/') == HOME));
    assert!(f.saved.active().is_none() && f.saved.event().is_none() && f.io.take().is_none());
}

#[test]
fn player_headers_follow_the_live_grant_and_never_expose_refresh_tokens() {
    let mut f = Fixture::new(viewer());
    let who = f.client.session().unwrap();
    let headers = |token: &str| json!({"Authorization":format!("Bearer {token}"),
        "X-Profile-Id":"one","X-Profile-Token":"profile-one"});
    assert!(f.client.account_headers(&who).unwrap() == headers("initial"));
    let pending = profiles(&mut f);
    let id = f.operation("profiles").0;
    f.reply(id, unauthorized());
    let id = f.operation("renew").0;
    f.reply(id, json!({"ok":rotated()}));
    let id = f.operation("profiles").0;
    f.reply(id, json!({"ok":[]}));
    assert!(pending.take().is_ok());
    assert!(f.client.account_headers(&who).unwrap() == headers("renewed"));
    let loan = f.client.loan(as_loan(viewer()), Rc::new(|| {})).unwrap();
    assert!(f.client.account_headers(&loan).unwrap() == json!({
        "Authorization":"Bearer synthetic-guest",
        "X-Profile-Id":"one","X-Profile-Token":"synthetic-guest-proof"}));
    loan.end_loan();
    assert!(f.client.account_headers(&loan).is_err());
    f.client.forget();
    assert!(f.client.account_headers(&who).is_err());
}

#[test]
fn missing_optional_fields_and_unsafe_bearers_in_player_headers() {
    let mut data = viewer();
    data["accessToken"] = "".into();
    data["profileId"] = Value::Null;
    data["profileToken"] = Value::Null;
    let f = Fixture::new(data.clone());
    let who = f.client.session().unwrap();
    assert!(f.client.account_headers(&who).unwrap() == json!({}));
    data["accessToken"] = "synthetic\nmalformed".into();
    let f = Fixture::new(data);
    assert!(f.client.session().and_then(|who| f.client.account_headers(&who)).is_err());
}

#[test]
fn a_malformed_or_saved_loan_cannot_be_used_or_returned() {
    let mut f = Fixture::new(viewer());
    let live = f.client.session().unwrap();
    for (field, value) in [("accessToken","initial"), ("refreshToken","before"),
        ("refreshToken","initial"), ("accessToken","before"), ("accessToken","synthetic-guest-rotation"),
        ("profileToken",""), ("refreshToken","bad\nvalue"), ("temporary","true")] {
        let mut data = as_loan(viewer());
        data[field] = value.into();
        assert!(f.client.loan(data.clone(), Rc::new(|| {})).is_err());
        let reply = f.launch(|client| async move { client.return_unused_loan(&data).await });
        assert!(f.io.take().is_none());
        assert!(matches!(reply.take(), Err(Error::Changed)));
    }
    assert!(f.client.check(&live).is_ok() && f.saved.active().unwrap() == viewer());
}

#[test]
fn loan_refusal_and_rotation_never_change_a_saved_account() {
    for accepted in [true, false] {
        let mut f = Fixture::new(viewer());
        let lost = Rc::new(Cell::new(false));
        let lost_cb = lost.clone();
        let mut guest = viewer();
        guest["profileId"] = "loan".into();
        guest["userId"] = "guest".into();
        let who = f.client.loan(crate::runtime::client::fixture::as_loan(guest), Rc::new(move || lost_cb.set(true))).unwrap();
        assert!(who.fields()["temporary"] == true && f.client.snapshot(&who).is_err());
        let copy = who.clone();
        let a = f.launch(|client| async move { client.get(&copy, "/details").await });
        let id = f.fetch().0;
        f.answer(id, 401, Value::Null);
        let id = f.operation("renew").0;
        if accepted {
            let b = f.launch(|client| async move { client.return_loan(&who).await });
            assert!(b.pending() && f.io.take().is_none());
            f.reply(id, json!({"ok":rotated()}));
            let (end, grant) = f.operation("signOut");
            assert!(grant["refresh"] == "replacement" && grant["profiles"] == false);
            f.reply(end, json!({"ok":{"profiles":[],"ended":true}}));
            assert!(b.take().is_ok() && !lost.get());
        } else {
            f.reply(id, unauthorized());
            assert!(lost.get() && who.ended());
        }
        assert!(a.take().is_err() && f.io.take().is_none());
        assert!(f.saved.active().unwrap() == viewer() && f.saved.event().is_none());
    }
}

#[test]
fn the_loan_stays_scoped_to_its_accepting_tv_and_profile() {
    let f = Fixture::new(viewer());
    let mut guest = viewer();
    guest["serverUrl"] = "https://other.test".into();
    assert!(f.client.loan(crate::runtime::client::fixture::as_loan(guest.clone()), Rc::new(|| {})).is_err());
    guest["serverUrl"] = HOME.into();
    guest["profileId"] = "guest".into();
    let loan = f.client.loan(crate::runtime::client::fixture::as_loan(guest), Rc::new(|| {})).unwrap();
    let mut next = viewer();
    next["profileId"] = "two".into();
    f.replace(next);
    assert!(f.client.check(&loan).is_err());
}

#[test]
fn profile_and_installation_headers_are_owned_by_the_client() {
    let mut f = Fixture::new(viewer());
    let who = f.client.session().unwrap();
    assert!(who.fields().get("accessToken").is_none() && who.fields().get("refreshToken").is_none());
    let device = f.client.device_id().unwrap();
    assert!(device.starts_with("webos-") && device.len() == 38);
    let read = f.launch(|client| async move {
        client.request(&who, Request::write("PUT", "/settings/values/example", Some(&json!({"value":3}))).television()).await
    });
    let (id, work) = f.fetch();
    let Work::Fetch { method, url, heads, body } = work else { unreachable!() };
    assert!(method == "PUT" && url == format!("{HOME}/api/v2/settings/values/example"));
    assert!(heads.lines().any(|h| h == "x-profile-id: one") && heads.lines().any(|h| h == "x-profile-token: profile-one"));
    assert!(heads.lines().any(|h| h == format!("x-silo-device-id: {device}")));
    assert!(heads.lines().any(|h| h == "x-silo-client-family: tv"));
    assert!(serde_json::from_str::<Value>(&body).ok() == Some(json!({"value":3})));
    f.answer(id, 204, Value::Null);
    assert!(matches!(read.take(), Ok(Value::Null)));
    let who = f.client.session().unwrap();
    let measure = Request::get("/playback/bandwidth-probe?bytes=100");
    let work = measure.work(who.fields(), "initial", &f.client.device_id().unwrap()).unwrap();
    assert!(matches!(work, Work::Fetch { method:"COUNT", heads, .. } if heads.contains(&device)));
    let mut login = json!({"client_device":"ignored"});
    let request = f.launch(|client| async move { client.public(HOME, "password", login.take()).await });
    let (id, command) = f.operation("password");
    assert!(command["client_device"] == device);
    f.reply(id,json!({"ok":{}}));
    assert!(request.take().is_ok());
}

#[test]
fn addresses_and_paths_cannot_change_the_tv_request_scope() {
    assert!(root(" HTTPS://example.test/Mount/// ").unwrap() == "https://example.test/Mount");
    assert!(root("http://[::1]:8096/api").is_ok());
    for address in ["x", "bad://a", "https:///empty", "https://silo.test:112345", "https://silo.test?query", "https://silo.test/#fragment"] {
        assert!(root(address).is_err());
    }
    for path in ["details", "//details", "/a/..", "/a/%2e.", "/a\nb", "/#fragment"] {
        assert!(Request::get(path).work(&viewer(), "initial", "").is_err());
    }
    let mut bad = viewer();
    bad["profileId"] = "one\ntwo".into();
    assert!(Fixture::new(bad.clone()).client.session().is_err());
    assert!(Request::get("/details").work(&bad, "initial", "").is_err());
    bad["profileId"] = 7.into();
    assert!(Fixture::new(bad).client.session().is_err());
}

#[test]
fn a_new_pair_code_survives_late_creation_poll_and_cancellation() {
    let mut f = Fixture::new(viewer());
    let one = f.launch(|client| async move { client.pair(HOME).await });
    let two = f.launch(|client| async move { client.pair(&format!("{HOME}/")).await });
    let first = f.operation("pair").0;
    assert!(f.io.take().is_none());
    f.client.clear_pairing(HOME).unwrap();
    let three = f.launch(|client| async move { client.pair(HOME).await });
    let next = f.operation("pair").0;
    f.reply(next, json!({"ok":{"status":"pending","saved":"latest"}}));
    f.reply(first, json!({"ok":{"status":"pending","saved":"old"}}));
    assert!(one.take().is_ok() && two.take().is_ok() && three.take().is_ok());
    let poll = f.launch(|client| async move { client.poll(HOME,"old").await });
    let (id, args) = f.operation("poll");
    assert!(args["client_device"] == f.client.device_id().unwrap());
    f.reply(id, json!({"ok":{"status":"expired"}}));
    assert!(poll.take().is_ok());
    let key = Client::pairing_key(HOME).unwrap();
    assert!(f.saved.store.borrow().get(&key).as_deref() == Some("latest"));
    f.client.clear_pairing(HOME).unwrap();
    assert!(f.saved.store.borrow().get(&key).is_none());
}

fn starting(f: &mut Fixture, retired: Rc<Cell<bool>>) -> Outcome<Result<Rc<Answer>>> {
    let who = f.client.session().unwrap();
    f.launch(|client| async move {
        let start = Request::write("POST", "/playback/start", Some(&json!({})));
        client.response(&who, &start, &|| retired.get()).await
    })
}

#[test]
fn same_viewer_retired_play_cannot_start() {
    let mut f = Fixture::new(viewer());
    let start = starting(&mut f, Rc::new(Cell::new(true)));
    assert!(f.io.take().is_none());
    assert!(matches!(start.take(), Err(Error::Changed)));
}

#[test]
fn same_viewer_retired_play_cannot_renew_on_refusal() {
    let mut f = Fixture::new(viewer());
    let retired = Rc::new(Cell::new(false));
    let start = starting(&mut f, retired.clone());
    let id = f.fetch().0;
    retired.set(true);
    f.answer(id, 401, Value::Null);
    assert!(f.io.take().is_none());
    assert!(matches!(start.take(), Err(Error::Changed)));
}

#[test]
fn same_viewer_retired_play_cannot_retry_after_a_shared_renewal() {
    let mut f = Fixture::new(viewer());
    let retired = Rc::new(Cell::new(false));
    let start = starting(&mut f, retired.clone());
    let id = f.fetch().0;
    f.answer(id, 401, Value::Null);
    let id = f.operation("renew").0;
    retired.set(true);
    f.reply(id, json!({"ok":rotated()}));
    assert!(f.io.take().is_none());
    assert!(matches!(start.take(), Err(Error::Changed)));
    assert!(f.client.session().unwrap().bearer() == "renewed");
}

#[test]
fn same_viewer_retired_play_gets_only_an_id_for_stop() {
    let mut f = Fixture::new(viewer());
    let retired = Rc::new(Cell::new(false));
    let start = starting(&mut f, retired.clone());
    let id = f.fetch().0;
    retired.set(true);
    f.answer(id, 200, json!({"outcome":"playable","playback_plan":{"session_id":"late","private":"hidden"}}));
    let safe = start.take().unwrap();
    assert!(safe.heads.is_empty());
    assert!(serde_json::from_slice::<Value>(&safe.body).unwrap() == json!({"outcome":"playable","playback_plan":{"session_id":"late"}}));
}

#[test]
fn same_viewer_retired_stop_is_sent_only_once() {
    let mut f = Fixture::new(viewer());
    let who = f.client.session().unwrap();
    let stop = f.launch(|client| async move {
        let request = Request::write("DELETE","/playback/late",Some(&json!({"stop_id":"once"})));
        client.response(&who, &request, &|| true).await
    });
    let (id, work) = f.fetch();
    assert!(matches!(work, Work::Fetch { method:"DELETE", heads, .. } if heads.contains("x-profile-id: one")));
    f.answer(id, 401, Value::Null);
    assert!(f.io.take().is_none());
    assert!(stop.take().unwrap().status == 401);
}

#[test]
fn retired_play_receives_only_a_cleanup_id_and_no_new_grant() {
    let mut f = Fixture::new(viewer());
    let old = f.client.session().unwrap();
    let retired = Rc::new(Cell::new(false));
    let launch = starting(&mut f, retired.clone());
    let id = f.fetch().0;
    retired.set(true);
    f.client.forget();
    f.answer(id, 200, json!({"outcome":"playable","playback_plan":{"session_id":"late","private":"hidden"}}));
    let safe = launch.take().unwrap();
    assert!(safe.heads.is_empty());
    assert!(serde_json::from_slice::<Value>(&safe.body).unwrap() == json!({"outcome":"playable","playback_plan":{"session_id":"late"}}));
    let caller = old.clone();
    let stop = f.launch(|client| async move {
        let request = Request::write("DELETE","/playback/late",Some(&json!({"stop_id":"once"})));
        client.response(&caller, &request, &|| true).await
    });
    let (id, work) = f.fetch();
    assert!(matches!(work, Work::Fetch { method:"DELETE", heads, .. } if heads.contains("x-profile-id: one")));
    f.answer(id, 401, Value::Null);
    assert!(stop.take().unwrap().status == 401);
    let denied = f.launch(|client| async move {
        client.response(&old, &Request::get("/playback/start"), &|| true).await
    });
    assert!(matches!(denied.take(), Err(Error::Changed)) && f.io.take().is_none());
}

#[test]
fn an_existing_installation_is_reused_without_requesting_device_metadata() {
    let f = Fixture::new(viewer());
    f.saved.store.borrow_mut().set("silo-webos-device-id".into(), "existing-installation".into());
    assert_eq!(f.client.device_id().unwrap(), "existing-installation");
    assert!(f.io.take().is_none());
}

#[test]
fn problem_messages_keep_retry_details_but_do_not_repeat_server_text() {
    for (status, words) in [(408, "timed out"), (409, "newer"), (412, "newer"), (429, "Wait"), (502, "later")] {
        let reply = crate::http::Answer {
            status,
            heads: vec![("Retry-After".into(), "12".into())],
            body: json!({"type":"problem/rate_limited","detail":"synthetic private detail"}).to_string().into_bytes(),
        };
        let problem = Error::http(&reply);
        assert!(problem.reason().contains(words), "status {status}");
        assert!(!problem.text("Try again").contains("synthetic private detail"));
        assert!(matches!(problem, Error::Api { retry: Some(12), ref code, .. }
            if code.as_deref() == Some("rate_limited")));
    }
}

#[test]
fn unsafe_fields_never_reach_a_command_or_error_message() {
    let mut f = Fixture::new(viewer());
    for args in [json!({"access":"replacement"}),json!({"profile":{"id":"other"}}),json!({"refresh":"stale"})] {
        let who = f.client.session().unwrap();
        let r = f.launch(|client| async move { client.call(&who,"profiles",args).await });
        assert!(matches!(r.take(), Err(Error::Changed)) && f.io.take().is_none());
    }
    for status in [401,403,404,408,409,429,500] {
        let reason = Error::native("profiles", &json!({"status":status,"path":"/private","message":"private","code":"private"}));
        assert!(!format!("{reason:?} {}", reason.refusal("Action")).contains("private"));
    }
}

#[test]
fn legacy_access_only_snapshots_keep_exact_absent_and_null_fields() {
    for null in [false, true] {
        let mut data = viewer();
        let fields = data.as_object_mut().unwrap();
        fields.remove("refreshToken");
        if null { fields.insert("refreshToken".into(), Value::Null); }
        let f = Fixture::new(data.clone());
        let who = f.client.session().unwrap();
        let snapshot = f.client.snapshot(&who).unwrap();
        assert!(snapshot == data && snapshot == f.saved.active().unwrap());
        assert!(who.fields().get("accessToken").is_none());
    }
}

#[test]
fn failed_detached_logout_uses_cleanup_ids_and_reports_the_revocation_failure() {
    let mut f = Fixture::new(viewer());
    {
        let mut store = f.saved.store.borrow_mut();
        store.remove("silo-webos-servers-v1");
        store.set("silo.subtitleMatchesDevice.one".into(), "true".into());
        store.set("silo.subtitleMatchesDevice.other".into(), "true".into());
    }
    let logout = f.launch(|client| async move { client.logout(&viewer(), true).await });
    let id = f.operation("signOut").0;
    f.reply(id, json!({"ok":{"profiles":["one"],"ended":false}}));
    assert!(matches!(logout.take(), Err(Error::Network)));
    let store = f.saved.store.borrow();
    assert!(store.get("silo.subtitleMatchesDevice.one").is_none());
    assert!(store.get("silo.subtitleMatchesDevice.other").is_some());
}

#[test]
fn a_failed_loan_revocation_is_not_a_successful_handback() {
    let mut f = Fixture::new(viewer());
    let mut guest = viewer();
    guest["userId"] = "guest".into();
    let loan = f.client.loan(crate::runtime::client::fixture::as_loan(guest), Rc::new(|| {})).unwrap();
    let job = f.launch(|client| async move { client.return_loan(&loan).await });
    let (id, command) = f.operation("signOut");
    assert!(command["profiles"] == false);
    f.reply(id, json!({"ok":{"profiles":[],"ended":false}}));
    assert!(matches!(job.take(), Err(Error::Network)));
    assert!(f.saved.active().unwrap() == viewer() && f.saved.event().is_none());
}

#[test]
fn logout_does_not_offer_an_empty_refresh_to_the_native_client() {
    for null in [false, true] {
        let mut data = viewer();
        data.as_object_mut().unwrap().remove("refreshToken");
        if null { data["refreshToken"] = Value::Null; }
        let mut f = Fixture::new(data.clone());
        let job = f.launch(|client| async move { client.logout(&data, false).await });
        let (id, command) = f.operation("signOut");
        assert!(command["refresh"].is_null());
        f.reply(id, json!({"ok":{"profiles":[],"ended":true}}));
        assert!(job.take().is_ok());
    }
}

#[test]
fn loan_rotation_rejects_saved_fields_and_duplicate_tokens_before_replay() {
    for (access, refresh) in [
        ("initial","new-refresh"), ("new-access","before"),
        ("before","new-refresh"), ("new-access","initial"),
        ("duplicate","duplicate"),
    ] {
        let mut f = Fixture::new(viewer());
        let saved = f.client.session().unwrap();
        let refused = Rc::new(Cell::new(0));
        let count = refused.clone();
        let loan = f.client.loan(as_loan(viewer()), Rc::new(move || count.set(count.get() + 1))).unwrap();
        let who = loan.clone();
        let read = f.launch(|client| async move { client.get(&who, "/details").await });
        let id = f.fetch().0;
        f.answer(id, 401, Value::Null);
        let id = f.operation("renew").0;
        f.reply(id, json!({"ok":{"accessToken":access,"refreshToken":refresh}}));
        assert!(f.io.take().is_none() && read.take().is_err());
        assert!(loan.ended() && refused.get() == 1 && f.client.account_headers(&loan).is_err());
        assert!(f.client.check(&saved).is_ok() && f.saved.active().unwrap() == viewer());
    }
}

#[test]
fn handback_rechecks_registry_and_memory_after_loan_admission() {
    for memory_only in [false, true] {
        let mut f = Fixture::new(viewer());
        let data = as_loan(viewer());
        let loan = f.client.loan(data.clone(), Rc::new(|| {})).unwrap();
        let mut later = viewer();
        later["refreshToken"] = data["accessToken"].clone();
        f.replace(later.clone());
        if memory_only {
            let _ = f.client.session().unwrap();
            f.replace(viewer());
        }
        let done = f.launch(|client| async move { client.return_loan(&loan).await });
        assert!(f.io.take().is_none() && matches!(done.take(), Err(Error::Changed)));
        let expected = if memory_only { viewer() } else { later };
        assert!(f.saved.active().unwrap() == expected && f.saved.event().is_none());
    }
}

#[test]
fn retired_loan_stop_only_uses_a_still_distinct_pair() {
    for collision in [false, true] {
        let mut f = Fixture::new(viewer());
        let data = as_loan(viewer());
        let loan = f.client.loan(data.clone(), Rc::new(|| {})).unwrap();
        loan.end_loan();
        if collision {
            let mut later = viewer();
            later["accessToken"] = data["refreshToken"].clone();
            f.replace(later);
        }
        let stop = f.launch(|client| async move {
            let request = Request::write("DELETE", "/playback/late", Some(&json!({"stop_id":"once"})));
            client.response(&loan, &request, &|| true).await
        });
        if collision {
            assert!(f.io.take().is_none() && matches!(stop.take(), Err(Error::Changed)));
        } else {
            let (id, work) = f.fetch();
            assert!(matches!(work, Work::Fetch { method:"DELETE", heads, .. }
                if heads.contains("Bearer synthetic-guest") && !heads.contains("Bearer initial")));
            f.answer(id, 200, Value::Null);
            assert!(stop.take().is_ok() && f.io.take().is_none());
        }
    }
}

fn reinstall_identical(f: &Fixture) {
    let same = f.saved.active().unwrap();
    f.saved.edit(|reg, store| reg.save_session(store, &same, true, true, 200)).unwrap();
}

#[test]
fn replacing_a_saved_login_retires_its_viewer_and_borrowed_profile_even_with_identical_fields() {
    let f = Fixture::writable(viewer());
    let saved = f.client.session().unwrap();
    let loan = f.client.loan(as_loan(viewer()), Rc::new(|| {})).unwrap();
    assert!(f.client.check(&loan).is_ok());
    reinstall_identical(&f);
    assert!(f.client.check(&saved).is_err());
    assert!(f.client.check(&loan).is_err());
    let again = f.client.session().unwrap();
    assert!(!saved.same_login(&again));
    assert!(f.client.check(&again).is_ok());
}

#[test]
fn renewal_cannot_replace_or_expire_a_fresh_login_with_the_same_fields() {
    for reply in [unauthorized(), json!({"ok":rotated()})] {
        let mut f = Fixture::writable(viewer());
        let waiting = profiles(&mut f);
        let id = f.operation("profiles").0;
        f.reply(id, unauthorized());
        let renewing = f.operation("renew").0;
        reinstall_identical(&f);
        f.reply(renewing, reply);
        assert!(f.saved.active().is_some_and(|s| s["accessToken"] == "initial" && s["refreshToken"] == "before"));
        assert!(!waiting.pending() && matches!(waiting.take(), Err(Error::Changed)));
        assert!(f.io.take().is_none() && f.saved.event().is_none());
    }
}

#[test]
fn conditional_put_requires_one_strong_tag_and_leaves_other_requests_alone() {
    let path = "/subtitles/stored/42/timing";
    let session = viewer();
    let work = |r: Request| r.work(&session, "initial", "");
    for tag in ["", "*", "v1", "\"\"", "W/\"v1\"", "\"a\", \"b\"", "\"a b\"",
                "\"a\r\nx-profile-id: two\"", "\"a\0b\"", "\"é\""] {
        assert!(work(Request::write("PUT", path, None).if_match(tag)).is_err());
    }
    assert!(work(Request::get(path).if_match("\"v1\"")).is_err());
    assert!(matches!(work(Request::get(path)), Ok(Work::Fetch { heads, .. })
        if !heads.contains("if-match")));
}

#[test]
fn conditional_reset_sends_the_observed_tag_once_even_after_renewal() {
    let mut f = Fixture::new(viewer());
    let who = f.client.session().unwrap();
    let result = f.launch(|client| async move {
        let request = Request::write("PUT", "/subtitles/stored/42/timing",
            Some(&json!({"scale":1,"offset_ms":0}))).if_match("\"v1.a,B\"").without_replay();
        client.request(&who, request).await
    });
    let (id, work) = f.fetch();
    let Work::Fetch { method, heads, .. } = work else { panic!("expected reset") };
    assert_eq!(method, "PUT");
    assert_eq!(heads.lines().filter(|h| h.starts_with("if-match:")).collect::<Vec<_>>(),
        ["if-match: \"v1.a,B\""]);
    assert!(heads.lines().any(|h| h == "x-profile-id: one"));
    f.answer(id, 401, Value::Null);
    let refresh = f.operation("renew").0;
    f.reply(refresh, json!({"ok":rotated()}));
    assert!(result.take().is_err());
    assert!(f.io.take().is_none());
    assert_eq!(f.saved.active().unwrap()["accessToken"], "renewed");
}

#[test]
fn room_snapshot_can_refresh_once_but_room_writes_are_never_replayed() {
    for (method, tail, fresh_status) in [("POST","/ws-ticket",0),("PUT","/staged-selection",0),
        ("GET","",200),("GET","",401)] {
        let mut f=Fixture::new(viewer());
        let who=f.client.session().unwrap();
        let reply=f.launch(|client| async move {
            let mut req=Request::write(method,format!("/watch-together/rooms/first{tail}"),None).without_replay();
            req.room_token=Some("room-proof".into());
            client.room_response(&who,&req,&||false).await.map(|response|response.status)
        });
        let (id, _)=f.fetch();
        f.answer(id,401,Value::Null);
        let refresh=f.operation("renew").0;
        f.reply(refresh,json!({"ok":rotated()}));
        if fresh_status!=0 {
            let (id,work)=f.fetch();
            let Work::Fetch { method,heads,.. }=work else { panic!("room snapshot") };
            assert_eq!(method,"GET");
            assert!(heads.lines().any(|h|h=="x-room-token: room-proof"));
            assert!(heads.lines().any(|h|h=="authorization: Bearer renewed"));
            f.answer(id,fresh_status,json!({}));
        }
        assert_eq!(reply.take().unwrap(),if fresh_status==0 {401} else {fresh_status});
        assert!(f.io.take().is_none());
    }
}

#[test]
fn refused_profile_limit_patch_is_never_replayed_after_renewal() {
    for key in ["max_advisory_age","require_advisory_age","max_playback_quality"] {
        let mut f = Fixture::new(viewer());
        let who = f.client.session().unwrap();
        let result = f.launch(|client| async move {
            client.call(&who,"updateProfile",json!({"id":"two","manager":{"id":"primary"},"fields":{(key):null}})).await
        });
        let (patch,_) = f.operation("updateProfile");
        f.reply(patch,unauthorized());
        assert!(result.take().is_err() && f.io.take().is_none());
    }
}
