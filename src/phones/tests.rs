use super::*;

const SERVER: &str = "https://silo.example.com";
/// The sockets, the server and Luge's code, played by the test.
struct Room { t: Phones, now: Instant, out: Vec<Out>, saves: Vec<String> }
impl Room {
    fn new(kept: Option<&str>, tv: Value) -> Room {
        let now = Instant::now();
        let mut r = Room { t: Phones::new(kept, now), now, out: vec![], saves: vec![] };
        let mut on = json!({"do": "on", "server": SERVER, "origin": SERVER, "name": "Home", "userId": "u1", "deviceId": "tv-1", "profile": {"id": "p1", "name": "Alex"}});
        for (k, v) in tv.as_object().unwrap() { on[k] = v.clone() }
        r.tell(on);
        let (id, url, ..) = r.asked();
        assert!(url.ends_with("/api/v2/system/identity"));
        r.server(id, json!({"server_id": "srv"}));
        r
    }
    fn plain() -> Room { Room::new(Some(r#"[{"deviceId":"d1","name":"Pixel","allowedAt":1760000000000}]"#), json!({})) }
    fn forget(&mut self, device: &str) {
        use crate::store::Store;
        let path = std::env::temp_dir().join(format!("luge-test-forget-{device}-{}.json", std::process::id()));
        let mut store = Store::open(vec![path.clone()]);
        self.tell(json!({"do":"profile","profile":{"id":"p1","name":"Alex","adult":true}}));
        assert!(self.t.forget_phone(&mut store, device));
        self.take();
        std::fs::remove_file(path).unwrap();
    }
    fn take(&mut self) { let new = self.t.orders(); self.out.extend(new) }
    fn tell(&mut self, order: Value) {
        self.t.told(&order, self.now, |list| { self.saves.push(list); true });
        self.take();
    }
    fn tell_and_save(&mut self, order: Value, store: &mut crate::store::Store) {
        self.t.told(&order, self.now, |list| store.save_approvals(KEY, list));
        self.take();
    }
    fn server(&mut self, id: i64, body: Value) { self.t.answered(id, 200, body.to_string().as_bytes(), self.now); self.take() }
    fn broken(&mut self, id: i64) { self.t.answered(id, 0, b"", self.now); self.take() }
    fn says(&mut self, id: &str, message: Value) { self.t.heard(json!({"type": "message", "id": id, "message": message}), self.now); self.take() }
    fn later(&mut self, seconds: f64) {
        let end = self.now + Duration::from_secs_f64(seconds);
        while let Some(at) = self.t.next().filter(|at| *at <= end) { self.now = self.now.max(at); self.t.tick(self.now); self.take() }
        self.now = end;
    }
    fn comes(&mut self, id: &str, device: &str, more: Value) {
        self.t.heard(json!({"type": "connected", "id": id, "generation":self.t.generation}), self.now);
        let mut hello = json!({"role": "phone", "deviceName": "Pixel", "deviceId": device, "serverId": wire::server_id(SERVER), "supportedVersions": [2], "features": ["close_reason", "resume_token", "replace_confirmation", "handoff_approved", "command_receipt_v1"]});
        for (k, v) in more.as_object().unwrap() { hello[k] = v.clone() }
        self.says(id, json!({"type": "hello", "v": 2, "hello": hello}));
    }
    fn offers(&mut self, id: &str, request: &str, profile: &str, more: Value) {
        let mut offer = json!({"requestId": request, "serverId": wire::server_id(SERVER), "serverURL": SERVER, "profileId": profile, "profileName": "Sam", "serverEndpoints": [{"url": "https://other", "kind": "public"}]});
        for (k, v) in more.as_object().unwrap() { offer[k] = v.clone() }
        self.says(id, json!({"type": "handoff_offer", "v": 2, "handoffOffer": offer}));
    }
    fn launches(&mut self, id: &str, content: &str) { self.says(id, json!({"type": "launch", "launch": {"serverId": wire::server_id(SERVER), "playback": {"contentId": content, "startFromBeginning": false, "subtitleTrackIndex": -1, "fileId": 7, "libraryId": 3, "pinsVersion": true}}})) }
    fn commands(&mut self, id: &str, name: &str, tag: Option<&str>) { self.says(id, json!({"type": "control", "control": {"name": name, "commandId": tag}})) }
    fn plays(&mut self, n: u64, content: &str, lent: Option<u64>) { self.tell(json!({"do": "player", "n": n, "contentId": content, "profileId": if lent.is_some() { "p2" } else { "p1" }, "userId": "u1", "lent": lent, "film": {"contentId": content, "title": "Sintel", "currentTime": 3.5}})) }

    /// The last of what was asked of the server; nothing before it counts any more.
    fn asked(&mut self) -> (i64, String, String, String) {
        let at = self.out.iter().rposition(|o| matches!(o, Out::Ask { .. })).expect("a question to the server");
        let Out::Ask { id, url, body, token, .. } = self.out.drain(..=at).next_back().unwrap() else { unreachable!() };
        (id, url, body, token)
    }
    fn asks(&self) -> bool { self.out.iter().any(|o| matches!(o, Out::Ask { .. })) }
    /// What went to one phone since the last look, by kind.
    fn got(&mut self, id: &str) -> Vec<Value> {
        let all = std::mem::take(&mut self.out);
        let (mine, others) = all.into_iter().partition(|o| matches!(o, Out::Remote(v) if v["id"] == id && v["do"] != "start"));
        self.out = others;
        mine.into_iter().map(|o| match o { Out::Remote(v) if v["do"] == "send" => v["message"].clone(), Out::Remote(v) => v, _ => unreachable!() }).collect()
    }
    fn last(&mut self, id: &str) -> Value { self.got(id).pop().unwrap_or_default() }
    /// The last message to Luge's code of one kind.
    fn core(&mut self, what: &str) -> Option<Value> {
        let at = self.out.iter().rposition(|o| matches!(o, Out::Core(v) if v["do"] == what))?;
        let Out::Core(v) = self.out.remove(at) else { unreachable!() };
        Some(v)
    }
    /// Another profile's offer up to the codes on the phone; the waiting question comes next.
    fn challenged(&mut self, id: &str, request: &str) {
        self.offers(id, request, "p2", json!({"userId": "u1"}));
        let n = self.core("permit").expect("the PIN first")["n"].clone();
        self.tell(json!({"do": "permitted", "n": n, "ok": true}));
        let (ask, url, ..) = self.asked();
        assert!(url.ends_with("/auth/device/capability"));
        self.server(ask, json!({"state": "available", "remote_playback_handoff": true, "protocol_versions": [1, 2]}));
        let (ask, _, body, _) = self.asked();
        assert!(body.contains("remote_playback") && body.contains("\"temporary\":true"));
        self.server(ask, json!({"device_code": "code", "user_code": "1234-5678", "match_code": "42", "expires_at": "x", "expires_in": 900, "interval": 5, "client_purpose": "remote_playback", "temporary": true}));
        assert_eq!(self.last(id)["handoffChallenge"]["matchCode"], "42");
    }
    fn approved() -> Value { json!({"status": "approved", "tokens": {"access_token": "a", "refresh_token": "r", "user": {"id": "u1", "username": "Sam"}}, "profile_id": "p2", "profile_token": "t", "temporary": true, "session_expires_at": "2099-01-01T00:00:00Z"}) }
    /// To the end of it. Returns the number of what was lent, and the proof.
    fn lends(&mut self, id: &str) -> (u64, String) {
        self.challenged(id, "r2");
        self.later(2.1);
        let (ask, ..) = self.asked();
        self.server(ask, Room::approved());
        let ready = self.last(id)["handoffReady"].clone();
        assert_eq!((&ready["profileId"], &ready["reused"]), (&json!("p2"), &json!(false)));
        (self.core("lend").unwrap()["lent"].as_u64().unwrap(), ready["resumeToken"].as_str().unwrap().into())
    }
}
fn no(m: &Value) -> (&str, &str) { (m["type"].as_str().unwrap_or(""), m["error"]["code"].as_str().or(m["handoffCancel"]["reason"].as_str()).unwrap_or("")) }

#[test]
fn messages_are_read_as_agreed_or_not_at_all() {
    let kind = |v: Value| format!("{:?}", wire::read(v)).split(['(', ' ']).next().unwrap().to_string();
    for bad in [json!({"v": 2}), json!(null), json!("x"), json!({"type": "hello", "hello": {"role": "phone"}}), json!({"type": "launch", "launch": {"serverId": "s", "playback": {"contentId": "c"}}}), json!({"type": "control", "control": {"name": "seek", "seconds": "ten"}}),
        json!({"type": "hello", "hello": {"role": "phone", "deviceName": "", "deviceId": "x".repeat(300), "supportedVersions": [2]}}), json!({"type": "handoff_approved"}), json!({"type": "hello", "hello": {"role": "remote", "deviceName": "", "deviceId": "", "supportedVersions": [2]}})] { assert_eq!(kind(bad.clone()), "Nonsense", "{bad}") }
    for other in ["something_new", "state", "command_receipt", "set_hdr_enabled"] { assert_eq!(kind(json!({"type": other})), "Other") }
    // Fields and commands of a newer phone.
    assert_eq!(kind(json!({"type": "control", "control": {"name": "context_action", "value": "x", "new": {}, "trackId": null}})), "Control");
}
#[test]
fn a_server_is_known_by_its_address_or_its_name() {
    let id = wire::server_id;
    assert_eq!(id("https://silo.example.com/"), "aHR0cHM6Ly9zaWxvLmV4YW1wbGUuY29t");
    assert_eq!((id("a"), id("ab"), id("abc")), ("YQ".into(), "YWI".into(), "YWJj".into()));
    let same = |a: &str, i: &str| wire::same_server(&id(a), i, "https://silo.example.com", "srv");
    assert!(same(SERVER, "") && same("HTTPS://Silo.Example.com:443/", "") && same("http://192.168.1.5:8080", "srv"));
    assert!(!same("https://silo.example.com:8443", "") && !same("http://silo.example.com", "") && !same("http://192.168.1.5:8080", "other") && !same("nonsense", ""));
    assert!(!wire::same_server("", "", SERVER, "") && !wire::same_server("!!", " ", SERVER, " "));
}
#[test]
fn times_are_the_servers() {
    assert_eq!(wire::time(1_766_707_200), "2025-12-26T00:00:00Z");
    for t in ["2025-12-26T00:00:00Z", "2025-12-26T00:00:00.123456789Z", "2025-12-26T01:30:00+01:30", "2025-12-25T19:00:00.5-05:00"] { assert_eq!(wire::seconds(t), Some(1_766_707_200), "{t}") }
    for t in ["", "tomorrow", "2025-12-26", "2025-12-26T00:00:00", "2025-12-26T00:00:00é"] { assert_eq!(wire::seconds(t), None, "{t}") }
}
#[test]
fn an_android_phone_finds_every_key_it_insists_on() {
    for film in [Film::idle(), Film::loading("m1"), film(&json!({"contentId": "m1", "title": "Sintel", "isMuted": true, "subtitleTracks": [{"trackId": 2, "title": "French", "detail": ""}]})).unwrap()] {
        let s = film.state();
        for key in ["title", "isPlaying", "isLoading", "isBuffering", "currentTime", "duration", "audioTracks", "subtitleTracks", "qualityOptions", "activeQualityId", "isQualitySwitching", "playbackSpeed", "videoGravity", "hdrEnabled", "supportsVideoGravity", "supportsHDRToggle", "volume", "isMuted", "hasNextEpisode"] { assert!(!s["state"][key].is_null(), "{key}") }
    }
    assert_eq!(Film::idle().state()["state"]["contentId"], Value::Null);
}
#[test]
fn what_the_web_app_kept_is_read_and_written_back() {
    let kept = r#"[{"deviceId":"d1","name":"Pixel","allowedAt":1760000000000},{"deviceId":"","name":"x","allowedAt":1},{"name":"half"},7,{"deviceId":"d2","name":"iPhone","allowedAt":1760000000000.5}]"#;
    let mut a = Allowed::read(Some(kept));
    assert!(a.has("d1") && a.has("d2") && !a.has("") && !a.has("d3"));
    a.forget("d1");
    a.add("d3", " \n ", 5.0);
    let all: Vec<Value> = serde_json::from_str(&a.json()).unwrap();
    assert_eq!((all.len(), &all[1]["deviceId"], &all[1]["name"], all[1]["allowedAt"].as_f64()), (2, &json!("d3"), &json!("Phone"), Some(5.0)));
    for n in 0..60 { a.add(&format!("n{n}"), "x", 1.0); }
    assert!(!a.has("d2") && a.has("n10") && !a.has("n9") && a.has("n59"));
    for bad in [None, Some(""), Some("{}"), Some("null")] { assert_eq!(Allowed::read(bad).json(), "[]") }
}

#[test]
fn a_new_phone_waits_for_the_viewer_and_its_offer_with_it() {
    let mut r = Room::new(None, json!({}));
    r.comes("c1", "d9", json!({"deviceName": "Pi\nxel\u{7}"}));
    let question = r.core("ask").unwrap();
    assert_eq!(question["name"], "Pixel");
    r.commands("c1", "play", None);
    assert_eq!(no(&r.last("c1")), ("error", "unauthorized"));
    r.offers("c1", "r1", "p1", json!({}));
    assert!(r.got("c1").is_empty());
    r.tell(json!({"do": "answer", "id": "c1", "n": question["n"], "word": "allow"}));
    let got = r.got("c1");
    assert_eq!((got[0]["type"].as_str(), got[1]["handoffReady"]["reused"].as_bool()), (Some("state"), Some(true)));
    assert!(r.saves.len() == 1 && Allowed::read(Some(&r.saves[0])).has("d9"));
    assert_eq!(r.core("notice").unwrap()["words"], "Pixel connected");
    // Forgotten in Settings: gone at once, and asked about anew.
    r.forget("d9");
    assert_eq!(r.last("c1")["reason"], "unauthorized");
    assert_eq!(r.t.allowed(), "[]");
    r.comes("c2", "d9", json!({}));
    assert!(r.core("ask").unwrap()["id"] == "c2");
}
#[test]
fn allowing_a_new_phone_on_a_locked_profile_needs_its_own_pin_answer() {
    let mut r = Room::new(None, json!({"locked":true}));
    r.comes("c1", "d9", json!({}));
    let question = r.core("ask").unwrap();
    r.offers("c1", "r1", "p1", json!({}));
    let allow = json!({"do":"answer","id":"c1","n":question["n"],"word":"allow"});
    r.tell(allow.clone());
    assert_eq!(r.t.allowed(), "[]", "Allow alone must never persist a new phone");
    let prompt = r.core("ask").expect("ask a grown-up before accepting the saved device");
    assert_eq!(prompt["pin"], true);
    assert_ne!(question["n"], prompt["n"]);
    r.tell(allow);
    r.tell(json!({"do":"answer","id":"c1","n":prompt["n"],"word":"allow"}));
    r.tell(json!({"do":"pairPin","id":"c2","n":prompt["n"],"ok":true}));
    r.tell(json!({"do":"pairPin","id":"c1","n":question["n"],"ok":true}));
    assert!(r.got("c1").is_empty());
    assert!(r.saves.is_empty());
    assert_eq!(r.t.allowed(), "[]");
    r.commands("c1", "play", None);
    assert_eq!(no(&r.last("c1")), ("error", "unauthorized"));
    let ok = json!({"do":"pairPin","id":"c1","n":prompt["n"],"ok":true});
    r.tell(ok.clone());
    r.tell(ok);
    let got = r.got("c1");
    assert_eq!((got[0]["type"].as_str(), got[1]["handoffReady"]["reused"].as_bool()), (Some("state"), Some(true)));
    assert_eq!(r.saves.len(), 1);
    assert!(r.t.allowed.has("d9"));
    r.comes("c2", "d9", json!({}));
    assert_eq!(r.last("c2")["type"], "state");
    assert!(r.core("ask").is_none_or(|a| a["id"].is_null()));
}

#[test]
fn a_pairing_pin_cannot_outlive_the_request_or_the_child_profile() {
    for case in ["cancel", "closed", "profile", "unlocked", "off", "expiry", "replaced"] {
        let mut r = Room::new(None, json!({"locked":true}));
        r.comes("c1", "d9", json!({}));
        let question = r.core("ask").unwrap();
        r.tell(json!({"do":"answer","id":"c1","n":question["n"],"word":"allow"}));
        let n = r.core("ask").expect("no PIN question")["n"].clone();
        match case {
            "cancel" => r.tell(json!({"do":"pairPin","id":"c1","n":n,"ok":false})),
            "closed" => { r.t.heard(json!({"type":"closed","id":"c1"}), r.now); r.take() }
            "profile" => r.tell(json!({"do":"profile","profile":{"id":"other"},"locked":true})),
            "unlocked" => r.tell(json!({"do":"profile","profile":{"id":"p1"},"locked":false})),
            "off" => r.tell(json!({"do":"off"})),
            "expiry" => r.later(121.0),
            "replaced" => r.comes("c2", "d9", json!({})),
            _ => unreachable!(),
        }
        if case != "cancel" {
            let question = r.core("ask").expect("withdraw the PIN");
            assert!(question["id"].is_null() || question["id"] == "c2");
        }
        r.tell(json!({"do":"pairPin","id":"c1","n":n,"ok":true}));
        assert_eq!(r.t.allowed(), "[]", "{case}");
        assert!(r.saves.is_empty(), "{case}");
        assert!(r.t.phones.values().all(|p| !p.authorized), "{case}");
    }
}

#[test]
fn a_phone_prompt_started_before_the_lock_cannot_be_used_after_it() {
    let mut r = Room::new(None, json!({}));
    r.comes("c1", "d9", json!({}));
    let n = r.core("ask").unwrap()["n"].clone();
    r.tell(json!({"do":"profile","profile":{"id":"p1","name":"Alex"},"locked":true}));
    r.tell(json!({"do":"answer","id":"c1","n":n,"word":"allow"}));
    assert_eq!(r.t.allowed(), "[]");
    assert_eq!(r.last("c1")["reason"], "unauthorized");
    r.tell(json!({"do":"profile","profile":null}));
    r.comes("c2", "d2", json!({}));
    assert_eq!(r.last("c2")["reason"], "unauthorized");
}

#[test]
fn a_refused_phone_is_not_asked_about_for_a_while_and_a_silent_one_not_at_all() {
    let mut r = Room::new(None, json!({}));
    r.comes("c1", "d9", json!({}));
    let question = r.core("ask").unwrap();
    r.tell(json!({"do": "answer", "id": "c1", "n": question["n"], "word": "refuse"}));
    assert_eq!(r.last("c1")["reason"], "unauthorized");
    r.core("ask");
    r.comes("c2", "d9", json!({}));
    assert!(r.core("ask").is_none() && r.last("c2")["do"] == "close");
    r.later(601.0);
    r.comes("c3", "d9", json!({"passive": true}));
    assert!(r.core("ask").is_none());
    r.says("c3", json!({"type": "presence", "presence": {"passive": false}}));
    assert_eq!(r.core("ask").unwrap()["id"], "c3");
    // Nobody answers.
    r.later(121.0);
    assert_eq!(r.core("ask").unwrap()["id"], Value::Null);
    assert_eq!(no(&r.got("c3")[0]), ("error", "unauthorized"));
}
#[test]
fn only_a_phone_of_this_server_and_version_comes_in() {
    let mut r = Room::plain();
    r.comes("c1", "d1", json!({"serverId": wire::server_id("https://elsewhere")}));
    r.offers("c1", "r1", "p1", json!({}));
    r.launches("c1", "m1");
    let got = r.got("c1");
    assert_eq!((no(&got[0]), no(&got[1])), (("handoff_cancel", "handoff_failed"), ("error", "unauthorized")));
    r.comes("c2", "d1", json!({"serverId": wire::server_id("https://elsewhere"), "serverIdentity": "srv"}));
    assert_eq!(r.last("c1")["reason"], "replaced");
    assert_eq!(r.last("c2")["type"], "state");
    r.comes("c3", "d1", json!({"supportedVersions": [1]}));
    assert_eq!(no(&r.got("c3")[0]), ("error", "version_unsupported"));
    r.says("c2", json!({"type": "control", "control": {}}));
    assert_eq!(r.last("c2")["do"], "close");
}
#[test]
fn the_televisions_own_profile_starts_a_title() {
    let mut r = Room::plain();
    r.comes("c1", "d1", json!({}));
    r.launches("c1", "m1");
    assert_eq!(no(&r.last("c1")), ("error", "handoff_required"));
    r.offers("c1", "r1", "p1", json!({}));
    assert_eq!(r.last("c1")["handoffReady"]["requestId"], "r1");
    r.launches("c1", "m1");
    let start = r.core("start").unwrap();
    assert_eq!(start["libraryId"], 3);
    assert_eq!((&start["contentId"], &start["from"], &start["choices"], &start["lent"]), (&json!("m1"), &Value::Null, &json!({"fileId": 7, "pinsVersion": true, "subtitleOff": true}), &Value::Null));
    assert_eq!(r.last("c1")["state"]["title"], "Loading");
    // One at a time.
    r.launches("c1", "m2");
    assert_eq!(no(&r.last("c1")), ("error", "launch_pending"));
    r.offers("c1", "r2", "p1", json!({}));
    assert_eq!(no(&r.last("c1")), ("handoff_cancel", "launch_pending"));
    r.tell(json!({"do": "failed", "n": start["n"], "message": "Not here."}));
    let got = r.got("c1");
    assert_eq!((&got[0]["error"]["message"], &got[1]["state"]["title"]), (&json!("Not here."), &json!("Ready")));
    r.launches("c1", "m2");
    r.plays(1, "m2", None);
    r.launches("c1", "m3");
    assert_eq!(r.core("start").unwrap()["contentId"], "m3");
    // The one before it is too late to say anything.
    r.got("c1");
    r.tell(json!({"do": "failed", "n": start["n"], "message": "Late."}));
    assert!(r.got("c1").is_empty());
    // Another profile on the television: it has to offer again.
    r.later(21.0);
    r.tell(json!({"do": "profile", "profile": {"id": "p3", "name": "Kim"}}));
    r.launches("c1", "m4");
    assert_eq!(no(&r.last("c1")), ("error", "handoff_required"));
    r.tell(json!({"do": "profile", "profile": null}));
    r.offers("c1", "r3", "p3", json!({}));
    assert_eq!(no(&r.last("c1")), ("handoff_cancel", "handoff_failed"));
}
#[test]
fn default_says_nothing_about_whose_it_is() {
    let own = json!({"profile": {"id": "default", "name": "Alex"}});
    for (user, theirs, mine) in [("u1", json!("u1"), true), ("u1", json!("u2"), false), ("u1", Value::Null, false), ("", json!("u1"), false)] {
        let mut tv = own.clone();
        tv["userId"] = user.into();
        let mut r = Room::new(Some(r#"[{"deviceId":"d1","name":"Pixel","allowedAt":1}]"#), tv);
        r.comes("c1", "d1", json!({}));
        r.offers("c1", "r1", "default", json!({"userId": theirs}));
        assert_eq!(r.core("permit").is_none(), mine, "{user} {theirs}");
    }
}
#[test]
fn the_state_goes_out_twice_a_second_while_a_title_plays_and_once_otherwise() {
    let mut r = Room::plain();
    r.comes("c1", "d1", json!({}));
    r.comes("c2", "d2", json!({"passive": true}));
    r.comes("c3", "d1b", json!({"features": []}));
    // Its own arrival and the others' each tell it once; then it is quiet.
    assert!(r.got("c1").iter().all(|m| m["state"]["title"] == "Ready" || m["type"] == "hello"));
    r.later(30.0);
    assert!(r.got("c1").is_empty() && r.t.next().is_some());
    r.plays(1, "m1", None);
    r.out.clear();
    r.later(2.1);
    assert_eq!(r.out.iter().filter(|o| matches!(o, Out::Core(v) if v["do"] == "look")).count(), 4);
    r.out.clear();
    for at in [4.0, 4.5] { r.tell(json!({"do": "film", "n": 1, "film": {"contentId": "m1", "title": "Sintel", "sessionId": "s", "currentTime": at, "isPlaying": true}})) }
    let got = r.got("c1");
    assert!(got[1]["state"]["revision"].as_u64() > got[0]["state"]["revision"].as_u64() && got[1]["state"]["currentTime"] == 4.5);
    assert!(r.got("c2").is_empty(), "nobody allowed it");
    r.tell(json!({"do": "film", "n": 9, "film": {}}));
    assert!(r.got("c1").is_empty());
    r.tell(json!({"do": "closed", "n": 1}));
    assert_eq!(r.last("c1")["state"]["title"], "Ready");
    // The network hears that it plays, too.
    let playing: Vec<bool> = r.out.iter().filter_map(|o| match o { Out::Remote(v) if v["do"] == "update" => Some(v["txt"].to_string().contains("playing=1")), _ => None }).collect();
    assert_eq!(playing, [false]);
}
#[test]
fn the_phone_must_negotiate_a_live_button_before_it_can_press_it() {
    for supported in [false, true] {
        let mut r = Room::plain();
        let mut features = vec!["command_receipt_v1"];
        if supported { features.push(wire::CONTEXT) }
        r.comes("a", "d1", json!({"features": features}));
        r.plays(1, "m", None);
        r.got("a");
        let actions = json!([{"id":"s","name":"skip_intro"}]);
        r.tell(json!({"do":"film","n":1,"film":{"contentId":"m","sessionId":"s1","contextActions":actions}}));
        let state = r.last("a");
        assert_eq!(state["state"].get("contextActions"), supported.then_some(&actions));
        r.says("a", json!({"type":"control","control":{"name":"context_action","value":"s","commandId":"press","sessionId":"s1"}}));
        if supported {
            let cmd = r.core("command").unwrap();
            assert_eq!(cmd["command"]["value"], "s");
            assert_eq!(cmd["command"]["sessionId"], "s1");
        } else {
            assert!(r.core("command").is_none());
            assert_eq!(r.last("a")["commandReceipt"]["accepted"], false);
        }
    }
}

#[test]
fn a_command_is_answered_once_done_and_never_done_twice() {
    let mut r = Room::plain();
    r.comes("c1", "d1", json!({}));
    r.commands("c1", "pause", Some("a"));
    assert_eq!(r.last("c1")["commandReceipt"], json!({"commandId": "a", "accepted": false, "code": "player_not_ready"}));
    r.plays(1, "m1", None);
    r.commands("c1", "pause", Some("b"));
    let c = r.core("command").unwrap();
    assert_eq!(c["command"]["name"], "pause");
    r.got("c1");
    r.tell(json!({"do": "did", "n": c["n"]}));
    assert_eq!(r.last("c1")["commandReceipt"], json!({"commandId": "b", "accepted": true}));
    r.commands("c1", "pause", Some("b"));
    assert!(r.core("command").is_none() && r.last("c1")["commandReceipt"]["accepted"] == true);
    // A name this television doesn't know: said to one that asked for an answer, else passed over.
    r.commands("c1", "context_action", Some("c"));
    assert_eq!(r.last("c1")["commandReceipt"]["code"], "command_failed");
    r.commands("c1", "context_action", None);
    assert!(r.got("c1").is_empty());
    r.commands("c1", "pause", Some(&"x".repeat(65)));
    assert_eq!(no(&r.last("c1")), ("error", "command_failed"));
    // An older phone hears of a refusal only.
    r.comes("c2", "d1", json!({"features": []}));
    r.commands("c2", "seek", Some("d"));
    let n = r.core("command").unwrap()["n"].clone();
    r.got("c2");
    r.tell(json!({"do": "did", "n": n, "code": "command_failed", "message": "No position given."}));
    assert_eq!(r.last("c2")["error"]["message"], "No position given.");
}
#[test]
fn a_flood_of_commands_is_held_to_twenty_a_second() {
    let mut r = Room::plain();
    r.comes("c1", "d1", json!({}));
    r.plays(1, "m1", None);
    r.out.clear();
    let through = |r: &mut Room| { let n = r.out.iter().filter(|o| matches!(o, Out::Core(v) if v["do"] == "command")).count(); r.out.retain(|o| matches!(o, Out::Remote(_))); n };
    for _ in 0..100 { r.commands("c1", "play", None) }
    assert_eq!((through(&mut r), r.got("c1").len()), (40, 1));
    r.now += Duration::from_secs(1);
    for n in 0..100 { r.commands("c1", "play", Some(&format!("t{n}"))) }
    let got = r.got("c1");
    assert_eq!((through(&mut r), got.len(), &got[0]["commandReceipt"]["code"]), (20, 1, &json!("rate_limited")));
}

#[test]
fn another_profile_is_lent_once_its_phone_approves() {
    let mut r = Room::plain();
    r.comes("c1", "d1", json!({}));
    r.challenged("c1", "r2");
    // Its word brings the question forward; a second one before the answer asks once more at once.
    assert!(!r.asks());
    r.says("c1", json!({"type": "handoff_approved", "handoffApproved": {"requestId": "other"}}));
    assert!(!r.asks());
    for _ in 0..2 { r.says("c1", json!({"type": "handoff_approved", "handoffApproved": {"requestId": "r2"}})); r.later(0.0) }
    let (ask, url, body, _) = r.asked();
    assert!(url.ends_with("/auth/device/poll") && body.contains("code"));
    r.server(ask, json!({"status": "pending", "poll_after": 5}));
    r.later(0.0);
    let (ask, ..) = r.asked();
    r.server(ask, json!({"status": "pending", "poll_after": 5}));
    r.later(4.0);
    assert!(!r.asks());
    r.later(1.1);
    // One failure is ridden out.
    let (ask, ..) = r.asked();
    r.broken(ask);
    r.later(5.1);
    let (ask, ..) = r.asked();
    r.server(ask, Room::approved());
    let ready = r.last("c1")["handoffReady"].clone();
    assert_eq!((&ready["sessionExpiresAt"], &ready["reused"]), (&json!("2099-01-01T00:00:00Z"), &json!(false)));
    let lend = r.core("lend").unwrap();
    assert_eq!(lend["serverUrl"], SERVER);
    assert_eq!((&lend["accessToken"], &lend["profileToken"], &lend["username"]), (&json!("a"), &json!("t"), &json!("Sam")));
    r.launches("c1", "m1");
    assert_eq!(r.core("start").unwrap()["lent"], lend["lent"]);
    let key = lend["lent"].as_u64();
    r.plays(1, "m1", key);
    assert_eq!(r.core("notice").unwrap()["words"], "Playing as Sam · From Pixel");
    // The next episode's player keeps it, five seconds without one don't.
    r.later(70.0);
    r.tell(json!({"do": "closed", "n": 1, "lent": key}));
    r.later(4.0);
    r.plays(2, "m2", key);
    r.later(60.0);
    assert!(r.core("end").is_none());
    r.tell(json!({"do": "closed", "n": 2, "lent": key}));
    r.later(5.1);
    assert_eq!(r.core("end").unwrap(), json!({"do": "end", "lent": key, "stop": false}));
    r.got("c1");
    r.launches("c1", "m3");
    assert_eq!(no(&r.last("c1")), ("error", "handoff_required"));
}
#[test]
fn a_lent_profile_ends_unused_expired_or_refused_and_comes_back_by_its_proof() {
    let mut r = Room::plain();
    r.comes("c1", "d1", json!({}));
    let (key, proof) = r.lends("c1");
    r.comes("c2", "d1", json!({}));
    r.offers("c2", "r3", "p2", json!({"resumeToken": proof}));
    let again = r.last("c2")["handoffReady"].clone();
    assert_eq!((&again["reused"], &again["resumeToken"]), (&json!(true), &json!(proof)));
    // Without the proof, or as another account, from the start.
    r.comes("c3", "d1", json!({}));
    r.offers("c3", "r4", "p2", json!({"resumeToken": "guess"}));
    assert!(r.core("permit").is_some());
    r.offers("c3", "r5", "p2", json!({"resumeToken": proof, "userId": "u2"}));
    assert!(r.core("permit").is_some());
    r.later(61.0);
    assert_eq!(r.core("end").unwrap()["lent"], key);

    let (key, _) = r.lends("c3");
    r.launches("c3", "m1");
    r.plays(1, "m1", Some(key));
    r.got("c3");
    r.tell(json!({"do": "refused", "n": key}));
    assert_eq!(no(&r.got("c3")[0]), ("error", "temporary_session_expired"));
    assert_eq!(r.core("end").unwrap(), json!({"do": "end", "lent": key, "stop": true}));
}
#[test]
fn cancelling_a_held_offer_during_pairing_leaves_no_permission_to_launch_it() {
    for profile in ["p1", "p2"] {
        let mut r = Room::new(None, json!({"locked":true}));
        r.comes("c1", "d1", json!({}));
        let question = r.core("ask").unwrap();
        r.offers("c1", "first", profile, json!({}));
        r.tell(json!({"do":"answer","id":"c1","n":question["n"],"word":"allow"}));
        let pin = r.core("ask").unwrap();
        assert!(pin["pin"] == true);
        r.says("c1", json!({"type":"handoff_cancel","handoffCancel":{"requestId":"first"}}));
        r.tell(json!({"do":"pairPin","id":"c1","n":pin["n"],"ok":true}));
        assert!(r.t.phones["c1"].authorized && r.t.allowed.has("d1"));
        assert!(r.got("c1").iter().all(|m| m["type"] != "handoff_ready"));
        assert!(r.core("permit").is_none() && r.t.pending.is_none() && !r.asks());
        r.launches("c1", "m1");
        assert_eq!(no(&r.last("c1")), ("error", "handoff_required"));
        assert!(r.core("start").is_none());
    }
}

#[test]
fn a_different_phone_or_a_late_cancel_cannot_withdraw_a_new_held_offer() {
    let mut r = Room::plain();
    r.comes("known", "d1", json!({}));
    r.comes("new", "d2", json!({}));
    let question = r.core("ask").unwrap();
    r.offers("new", "old", "p1", json!({}));
    r.offers("new", "current", "p1", json!({}));
    r.says("known", json!({"type":"handoff_cancel","handoffCancel":{"requestId":"current"}}));
    r.says("new", json!({"type":"handoff_cancel","handoffCancel":{"requestId":"old"}}));
    r.tell(json!({"do":"answer","id":"new","n":question["n"],"word":"allow"}));
    assert!(r.last("new")["handoffReady"]["requestId"] == "current");
}

#[test]
fn cancelling_a_ready_handoff_stops_only_its_unopened_launch() {
    for borrowed in [false, true] {
        let mut r = Room::plain();
        r.comes("c1", "d1", json!({}));
        let loan = if borrowed { Some(r.lends("c1").0) } else {
            r.offers("c1", "r2", "p1", json!({}));
            assert_eq!(r.last("c1")["type"], "handoff_ready");
            None
        };
        r.launches("c1", "m1");
        let n = r.core("start").unwrap()["n"].as_u64().unwrap();
        r.says("c1", json!({"type":"handoff_cancel","handoffCancel":{"requestId":"old"}}));
        assert!(r.t.may_launch(n, r.now));
        r.says("c1", json!({"type":"handoff_cancel","handoffCancel":{"requestId":"r2"}}));
        assert!(!r.t.may_launch(n, r.now) && r.t.starting.is_none());
        r.launches("c1", "m2");
        assert_eq!(no(&r.last("c1")), ("error", "handoff_required"));
        if let Some(key) = loan {
            r.later(61.0);
            assert!(r.core("end").is_some_and(|message| message["lent"] == key));
        }
    }
}

#[test]
fn an_offer_that_is_over_leaves_nothing_on_the_server() {
    let mut r = Room::plain();
    r.comes("c1", "d1", json!({}));
    r.challenged("c1", "r2");
    r.later(2.1);
    let (ask, ..) = r.asked();
    r.says("c1", json!({"type": "handoff_cancel", "handoffCancel": {"requestId": "r2", "reason": "cancelled"}}));
    let (_, url, body, _) = r.asked();
    assert!(url.ends_with("/auth/device/cancel") && body.contains("code"));
    // Its approval was on the way already.
    r.server(ask, Room::approved());
    let (_, url, _, token) = r.asked();
    assert!(url.ends_with("/auth/logout") && token == "a" && r.core("lend").is_none());
    // Three failures in a row, another profile than asked for, and no.
    r.challenged("c1", "r3");
    for _ in 0..3 { r.later(5.1); let (ask, ..) = r.asked(); r.broken(ask) }
    assert!(r.asked().1.ends_with("/cancel"));
    assert_eq!(no(&r.last("c1")), ("handoff_cancel", "handoff_failed"));
    for (says, url) in [(json!({"status": "denied"}), ""), ({ let mut a = Room::approved(); a["profile_id"] = "p9".into(); a }, "/auth/logout"), ({ let mut a = Room::approved(); a["temporary"] = false.into(); a }, "/auth/logout")] {
        r.challenged("c1", "r4");
        r.later(2.1);
        let (ask, ..) = r.asked();
        r.server(ask, says);
        assert_eq!(no(&r.last("c1")), ("handoff_cancel", "handoff_failed"));
        assert!(if url.is_empty() { !r.asks() } else { r.asked().1.ends_with(url) });
    }
    // It never approves.
    r.challenged("c1", "r5");
    while { r.later(5.1); r.last("c1").is_null() } { let (ask, ..) = r.asked(); r.server(ask, json!({"status": "pending"})) }
    assert!(r.asked().1.ends_with("/cancel"));
}
#[test]
fn the_newest_offer_counts_and_the_pin_comes_before_the_server() {
    let mut r = Room::new(Some(r#"[{"deviceId":"d1","name":"a","allowedAt":1},{"deviceId":"d2","name":"b","allowedAt":1}]"#), json!({}));
    r.comes("c1", "d1", json!({}));
    r.comes("c2", "d2", json!({"deviceName": "iPhone"}));
    r.offers("c1", "r1", "p2", json!({}));
    let n = r.core("permit").unwrap()["n"].clone();
    assert!(!r.asks());
    r.offers("c2", "r2", "p2", json!({}));
    let m = r.last("c1");
    assert_eq!((no(&m), &m["handoffCancel"]["message"]), (("handoff_cancel", "superseded"), &json!("iPhone started playing on this TV.")));
    assert!(r.core("unpermit").is_some());
    r.tell(json!({"do": "permitted", "n": n, "ok": true}));
    assert!(!r.asks());
    let n = r.core("permit").unwrap()["n"].clone();
    r.tell(json!({"do": "permitted", "n": n, "ok": false}));
    assert!(!r.asks() && no(&r.last("c2")) == ("handoff_cancel", "handoff_failed"));
    // What was lent before a locked child's profile opened starts nothing on it.
    let (key, _) = r.lends("c1");
    r.tell(json!({"do": "profile", "profile": {"id": "p5", "name": "Kid"}, "locked": true}));
    assert_eq!(r.core("end").unwrap()["lent"], key);
}
#[test]
fn a_title_that_plays_as_someone_else_is_asked_about() {
    let mut r = Room::plain();
    r.comes("c1", "d1", json!({}));
    r.plays(1, "m1", None);
    r.got("c1");
    r.offers("c1", "r1", "p2", json!({"userId": "u1"}));
    let m = r.last("c1");
    assert_eq!((no(&m).1, &m["handoffCancel"]["message"]), ("replace_confirmation_required", &json!("Alex is watching Sintel on this TV.")));
    assert_eq!(m["handoffCancel"]["nowPlaying"]["contentId"], "m1");
    // Agreed to another title than the one that is on now.
    r.offers("c1", "r2", "p2", json!({"replaceConfirmed": true, "replacingContentId": "m0"}));
    assert_eq!(no(&r.last("c1")).1, "replace_confirmation_required");
    r.offers("c1", "r3", "p2", json!({"replaceConfirmed": true, "replacingContentId": "m1"}));
    assert!(r.core("permit").is_some());
    // As the profile that is watching, or by a phone that can't ask: no question.
    r.offers("c1", "r4", "p1", json!({}));
    assert_eq!(r.last("c1")["type"], "handoff_ready");
    r.comes("c2", "d1", json!({"features": []}));
    r.offers("c2", "r5", "p2", json!({}));
    assert!(r.core("permit").is_some());
}
#[test]
fn signed_out_nothing_is_left() {
    let mut r = Room::plain();
    r.comes("c1", "d1", json!({}));
    let (key, _) = r.lends("c1");
    r.comes("c2", "d7", json!({}));
    r.core("ask");
    r.out.clear();
    r.tell(json!({"do": "off"}));
    assert_eq!(r.core("end").unwrap()["lent"], key);
    assert_eq!(r.core("ask").unwrap()["id"], Value::Null);
    assert!(r.out.iter().any(|o| matches!(o, Out::Remote(v) if v["do"] == "stop")));
    r.out.clear();
    r.launches("c1", "m1");
    r.t.heard(json!({"type": "connected", "id": "c9","generation":r.t.generation}), r.now);
    r.take();
    assert!(r.out.is_empty() && r.t.next().is_none());
}

#[test]
fn the_previous_viewers_permission_cannot_cross_the_child_pin() {
    let child = json!({"do":"profile","profile":{"id":"kid","name":"Child"},"locked":true});
    // A yes still in the core queue must go nowhere.
    let mut r = Room::plain();
    r.comes("c1", "d1", json!({}));
    r.offers("c1", "r1", "p2", json!({"userId":"u1"}));
    let permit = r.core("permit").unwrap();
    r.tell(child.clone());
    assert!(r.core("unpermit").is_some());
    r.tell(json!({"do":"permitted","n":permit["n"],"ok":true}));
    assert!(!r.asks() && r.t.pending.is_none());
    r.launches("c1", "m1");
    assert_eq!(no(&r.last("c1")), ("error", "handoff_required"));

    // A server-side approval is signed out, even when it beats cancellation.
    for new_viewer in [child, json!({"do":"profile","profile":{"id":"p1","name":"Alex"},"locked":true})] {
        let mut r = Room::plain();
        r.comes("c1", "d1", json!({}));
        r.challenged("c1", "r2");
        r.later(2.1);
        let (poll, ..) = r.asked();
        r.tell(new_viewer);
        assert!(r.asked().1.ends_with("/auth/device/cancel"));
        r.server(poll, Room::approved());
        assert!(r.asked().1.ends_with("/auth/logout"));
        assert!(r.t.lent.is_empty() && r.t.ready.is_none());
        r.launches("c1", "m1");
        assert_eq!(no(&r.last("c1")), ("error", "handoff_required"));
        r.offers("c1", "r3", "p2", json!({}));
        assert!(r.core("permit").is_some());
    }
}

#[test]
fn the_approving_account_scope_and_expiry_must_all_match() {
    for case in ["account", "absent", "invalid", "expired", "profile-token", "bad-access"] {
        let mut r = Room::plain();
        r.comes("c1", "d1", json!({}));
        r.challenged("c1", "r1");
        r.later(2.1);
        let (poll, ..) = r.asked();
        let mut approval = Room::approved();
        match case {
            "account" => approval["tokens"]["user"]["id"] = json!("other"),
            "absent" => approval["session_expires_at"] = Value::Null,
            "invalid" => approval["session_expires_at"] = json!("2099-99-99T10:00:00Z"),
            "expired" => approval["session_expires_at"] = json!("2020-01-01T10:00:00Z"),
            "profile-token" => approval["profile_token"] = json!(""),
            _ => approval["tokens"]["access_token"] = json!("invalid\nvalue"),
        }
        r.server(poll, approval);
        assert_eq!(no(&r.last("c1")), ("handoff_cancel", "handoff_failed"));
        assert!(r.core("lend").is_none() && r.t.lent.is_empty());
        if case == "bad-access" { assert!(!r.asks()); }
        else { assert!(r.asked().1.ends_with("/auth/logout")); }
    }
}

#[test]
fn a_late_start_or_poll_is_cleaned_up_only_on_the_original_server() {
    for approve in [false, true] {
        let mut r = Room::plain();
        r.comes("c1", "d1", json!({}));
        if approve {
            r.challenged("c1", "r1");
            r.later(2.1);
        } else {
            r.offers("c1", "r1", "p2", json!({"userId":"u1"}));
            let permit = r.core("permit").unwrap();
            r.tell(json!({"do":"permitted","n":permit["n"],"ok":true}));
            let (can, ..) = r.asked();
            r.server(can, json!({"state":"available","remote_playback_handoff":true,"protocol_versions":[2]}));
        }
        let (ask, ..) = r.asked();
        r.tell(json!({"do":"off"}));
        r.tell(json!({"do":"on","server":"https://other.test","userId":"u2","profile":{"id":"p2"}}));
        r.server(ask, if approve { Room::approved() } else { json!({"device_code":"unwanted"}) });
        assert!(r.core("lend").is_none() && r.t.lent.is_empty());
        let (_, url, body, token) = r.asked();
        if approve {
            assert_eq!(url, format!("{SERVER}/api/v2/auth/logout"));
            assert!(token == "a");
        } else {
            assert_eq!(url, format!("{SERVER}/api/v2/auth/device/cancel"));
            assert!(token.is_empty() && body.contains("unwanted"));
        }
    }
}

#[test]
fn expired_or_forgotten_launches_never_replace_a_newer_film() {
    for reason in ["timeout", "forget", "sign-out", "profile"] {
        let mut r = Room::plain();
        r.comes("c1", "d1", json!({}));
        let (key, _) = r.lends("c1");
        r.launches("c1", "m1");
        let n = r.core("start").unwrap()["n"].as_u64().unwrap();
        assert!(r.t.may_launch(n, r.now));
        assert!(!r.t.may_launch(n, r.now + STARTS));
        match reason {
            "timeout" => r.later(21.0),
            "forget" => r.forget("d1"),
            "sign-out" => r.tell(json!({"do":"off"})),
            _ => r.tell(json!({"do":"profile","profile":{"id":"child","name":"Child"},"locked":true})),
        }
        assert!(!r.t.may_launch(n, r.now));
        r.tell(json!({"do":"failed","n":n,"message":"Too late."}));
        r.later(61.0);
        assert_eq!(r.core("end").unwrap()["lent"], key);
    }
    let mut r = Room::plain();
    r.comes("c1", "d1", json!({}));
    r.offers("c1", "r1", "p1", json!({}));
    r.launches("c1", "m1");
    let old = r.core("start").unwrap()["n"].as_u64().unwrap();
    r.later(21.0);
    r.launches("c1", "m2");
    let next = r.core("start").unwrap()["n"].as_u64().unwrap();
    r.tell(json!({"do":"failed","n":old,"message":"Too late."}));
    assert!(r.t.may_launch(next, r.now) && !r.t.may_launch(old, r.now));
}

#[test]
fn another_offer_after_stopping_gets_the_whole_start_window() {
    let mut r = Room::plain();
    r.comes("c1", "d1", json!({}));
    let (key, _) = r.lends("c1");
    r.launches("c1", "m1");
    r.plays(1, "m1", Some(key));
    r.tell(json!({"do":"closed","n":1,"lent":key}));
    r.later(3.0);
    r.offers("c1", "r3", "p2", json!({"userId":"u1"}));
    assert_eq!(r.last("c1")["handoffReady"]["reused"], true);
    r.later(6.0);
    assert!(r.core("end").is_none());
    r.later(55.0);
    assert_eq!(r.core("end").unwrap()["lent"], key);
}


#[test]
fn closing_the_previous_player_keeps_an_in_flight_launch_alive() {
    let mut r = Room::plain();
    r.comes("c1", "d1", json!({}));
    let (key, _) = r.lends("c1");
    r.launches("c1", "m1");
    r.core("start").unwrap();
    r.plays(1, "m1", Some(key));
    r.launches("c1", "m2");
    let n = r.core("start").unwrap()["n"].as_u64().unwrap();
    r.tell(json!({"do":"closed","n":1,"lent":key}));
    r.later(6.0);
    assert!(r.core("end").is_none() && r.t.may_launch(n, r.now));
    r.later(15.0);
    assert!(!r.t.may_launch(n, r.now));
    r.later(61.0);
    assert_eq!(r.core("end").unwrap()["lent"], key);
}

#[test]
fn a_phone_without_an_identity_never_reaches_the_approval_prompt() {
    for device in ["", " ", "\t\n"] {
        let mut r = Room::plain();
        r.comes("c", device, json!({}));
        assert!(r.core("ask").is_none());
        assert!(!r.t.phones.contains_key("c"));
        assert!(r.last("c")["do"] == "close");
    }
}

#[test]
fn replacing_the_oldest_approval_also_closes_its_connection_and_loan() {
    let mut r = Room::plain();
    for n in 2..=50 { r.t.allowed.add(&format!("d{n}"), "Phone", n as f64); }
    r.comes("c1", "d1", json!({}));
    let (loan, _) = r.lends("c1");
    r.comes("c2", "d2", json!({}));
    r.comes("c3", "d51", json!({}));
    let asked = r.core("ask").unwrap();
    r.tell(json!({"do":"answer","id":"c3","n":asked["n"],"word":"allow"}));
    assert!(r.t.allowed.has("d51") && r.t.allowed.has("d2") && !r.t.allowed.has("d1"));
    assert!(r.t.phones["c2"].authorized && r.t.phones["c3"].authorized);
    assert!(!r.t.phones.contains_key("c1"));
    assert!(r.last("c1")["reason"] == "unauthorized");
    assert!(r.core("end").is_some_and(|message| message["lent"] == loan));
    r.comes("c4", "d1", json!({}));
    assert!(r.core("ask").is_some_and(|message| message["id"] == "c4"));
    assert!(!r.t.phones["c4"].authorized);
}

#[test]
fn a_failed_approval_write_denies_control_and_requires_another_pin_on_retry() {
    use crate::store::Store;
    let dir = std::env::temp_dir().join(format!("luge-grant-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let file = dir.join("prefs");
    let blocked = dir.join("prefs.new");
    let mut store = Store::open(vec![file.clone()]);
    let mut r = Room::new(None, json!({"locked":true}));
    let mut approve = |r: &mut Room, id: &str| {
        r.comes(id, "d1", json!({}));
        let question = r.core("ask").unwrap();
        r.offers(id, "r1", "p1", json!({}));
        r.tell(json!({"do":"answer","id":id,"n":question["n"],"word":"allow"}));
        let prompt = r.core("ask").unwrap();
        assert!(prompt["pin"] == true);
        let answer = json!({"do":"pairPin","id":id,"n":prompt["n"],"ok":true});
        r.tell_and_save(answer, &mut store);
    };
    let restart = || Phones::from_store(&Store::open(vec![file.clone()]), Instant::now());
    std::fs::create_dir(&blocked).unwrap();
    approve(&mut r, "c1");
    assert!(!r.t.allowed.has("d1") && !restart().allowed.has("d1"));
    assert!(!r.t.phones.contains_key("c1") && r.t.ready.is_none());
    assert!(r.core("notice").is_some_and(|m| m["words"].as_str().unwrap().contains("denied")));
    let response = r.got("c1");
    assert!(response.iter().any(|m| m["type"] == "handoff_cancel"));
    assert!(response.iter().all(|m| m["type"] != "state" && m["type"] != "handoff_ready"));
    std::fs::remove_dir(&blocked).unwrap();
    approve(&mut r, "c2");
    assert!(restart().allowed.has("d1") && r.t.phones["c2"].authorized);
    assert!(r.got("c2").iter().any(|m| m["type"] == "handoff_ready"));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn rotating_pairing_withdraws_the_pending_challenge_at_its_issuing_server() {
    use crate::store::Store;
    let path = std::env::temp_dir().join(format!("luge-rotate-{}.json", std::process::id()));
    let mut store = Store::open(vec![path.clone()]);
    let mut r = Room::plain();
    r.tell(json!({"do":"profile","profile":{"id":"p1","name":"Alex","adult":true}}));
    assert!(r.t.configure(&mut store, "enable"));
    r.take();
    r.comes("c1", "d1", json!({}));
    let asked = r.core("ask").unwrap();
    r.tell(json!({"do":"answer","id":"c1","n":asked["n"],"word":"allow"}));
    assert!(r.t.allowed.has("d1") && !r.t.forget_phone(&mut store, "d1"));
    r.challenged("c1", "r1");
    assert!(r.t.pending.is_some());
    r.out.clear();
    assert!(r.t.configure(&mut store, "rotate"));
    r.take();
    std::fs::remove_file(path).unwrap();
    assert!(r.t.pending.is_none() && r.t.phones.is_empty());
    let listeners = r.out.iter().filter_map(|o| match o {
        Out::Remote(v) => v["do"].as_str(), _ => None,
    }).collect::<Vec<_>>();
    assert_eq!(listeners, ["stop", "start"]);
    assert_eq!(r.out.iter().filter(|o| matches!(o, Out::Ask { .. })).count(), 1);
    let (_, url, body, token) = r.asked();
    assert!(url == format!("{SERVER}/api/v2/auth/device/cancel") && token.is_empty());
    assert!(serde_json::from_str::<Value>(&body).unwrap()["device_code"] == "code");
}

#[test]
fn forgetting_a_phone_survives_restart_only_after_a_successful_save() {
    use crate::store::Store;
    let dir = std::env::temp_dir().join(format!("luge-forget-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let file = dir.join("prefs");
    let blocked = dir.join("prefs.new");
    let mut store = Store::open(vec![file.clone()]);
    let mut r = Room::plain();
    assert!(!r.t.forget_phone(&mut store, "d1") && !file.exists());
    r.tell(json!({"do":"profile","profile":{"id":"p1","name":"Alex","adult":true}}));
    r.t.allowed.add("d2", "Other phone", 1.0);
    r.comes("c1", "d1", json!({}));
    r.comes("c2", "d2", json!({}));
    store.set(KEY.into(), r.t.allowed());
    store.save();
    let restart = || Phones::from_store(&Store::open(vec![file.clone()]), Instant::now());
    assert!(restart().allowed.has("d1"));
    std::fs::create_dir(&blocked).unwrap();
    assert!(!r.t.forget_phone(&mut store, "d1"));
    assert!(r.t.allowed.has("d1") && restart().allowed.has("d1"));
    assert!(r.t.phones["c1"].authorized && r.t.phones["c2"].authorized);
    std::fs::remove_dir(&blocked).unwrap();
    assert!(r.t.forget_phone(&mut store, "d1"));
    r.take();
    assert!(r.saves.is_empty());
    assert!(!r.t.phones.contains_key("c1") && r.t.phones["c2"].authorized && !r.t.allowed.has("d1"));
    let fresh = restart();
    assert!(!fresh.allowed.has("d1") && fresh.allowed.has("d2"));
    let mut reopened = Room::new(Some(&fresh.allowed()), json!({}));
    reopened.comes("c3", "d1", json!({}));
    assert!(reopened.core("ask").is_some() && !reopened.t.phones["c3"].authorized);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn enable_and_rotate_replace_the_key_and_revoke_every_previous_permission_together() {
    use crate::store::Store;
    let path = std::env::temp_dir().join(format!("luge-pairing-{}.json",std::process::id()));
    let mut store = Store::open(vec![path.clone()]);
    let mut r = Room::plain();
    r.tell(json!({"do":"profile","profile":{"id":"p1","name":"Alex","adult":true}}));
    r.comes("c1","d1",json!({}));
    r.lends("c1");
    assert!(!r.t.lent.is_empty());
    let last = r.t.generation;
    store.set(KEY.into(),r.t.allowed());
    assert!(r.t.configure(&mut store, "enable"));
    assert_eq!(r.t.security(),"sealed");
    assert!(r.t.lent.is_empty() && r.t.phones.is_empty() && r.t.ready.is_none());
    assert_eq!(r.t.allowed(),"[]");
    assert!(store.get(KEY).is_none());
    let key_id = r.t.pairing().unwrap().id();
    assert!(r.t.txt().contains(&format!("kid={key_id}")) && r.t.txt().contains(&"sec=sealed".into()));
    assert!(r.t.txt().iter().all(|t| !t.contains(store.get(SECRET).unwrap().as_str())));
    let fresh = Store::open(vec![path.clone()]);
    let next = Phones::from_store(&fresh,r.now);
    assert!(next.pairing().unwrap().id() == key_id);
    assert!(r.t.code().is_none());
    r.t.heard(json!({"type":"listening","port":52817,"generation":last}),r.now);
    r.t.heard(json!({"type":"connected","id":"old","generation":last}),r.now);
    assert!(r.t.code().is_none() && r.t.phones.is_empty());
    r.t.heard(json!({"type":"listening","port":52817,"generation":r.t.generation}),r.now);
    assert!(r.t.code().is_some_and(|qr| qr.len()>21));
    r.comes("c2","d1",json!({}));
    let asked = r.core("ask").unwrap();
    assert_eq!(asked["id"],"c2");
    let first = store.get(SECRET);
    assert!(r.t.configure(&mut store,"rotate"));
    assert!(store.get(SECRET) != first);
    r.tell(json!({"do":"answer","id":"c2","n":asked["n"],"word":"allow"}));
    assert_eq!(r.t.allowed(),"[]");
    assert!(r.t.configure(&mut store,"disable"));
    assert!(Store::open(vec![path.clone()]).get(SECRET).is_none());
    assert_eq!(r.t.security(),"plain");
    let _ = std::fs::remove_file(path);
}

#[test]
fn phone_security_stays_private_on_a_child_profile_or_if_access_is_uncertain() {
    use crate::store::Store;
    let mut r = Room::plain();
    let mut store = Store::default();
    let first = r.t.generation;
    assert_eq!(r.t.security(), "hidden");
    r.tell(json!({"do":"profile","profile":{"id":"p1","adult":true}}));
    assert!(!r.t.configure(&mut store,"enable"),"no writable storage");
    assert_eq!(r.t.security(),"plain");
    assert_eq!(r.t.generation,first);
    assert!(r.t.allowed.has("d1"));
    r.t.access = Access::Encrypted(crate::remote::Pairing::generate().unwrap());
    r.t.port = Some(52817);
    for o in [json!({"profile":{"id":"p2","adult":false}}),json!({"profile":null}),
              json!({"profile":{"id":"p1","adult":true},"locked":true})] {
        r.t.profile(&o);
        assert_eq!(r.t.security(),"hidden");
        assert!(r.t.code().is_none() && !r.t.configure(&mut store,"rotate") && !r.t.configure(&mut store,"disable"));
        assert!(r.t.pairing().is_some());
    }
}

#[test]
fn corrupt_pairing_data_disables_the_listener_instead_of_switching_to_plain() {
    let mut store = crate::store::Store::default();
    store.set(SECRET.into(),"broken".into());
    let now = Instant::now();
    let mut p = Phones::from_store(&store,now);
    p.told(&json!({"do":"on","server":SERVER,"origin":SERVER,"deviceId":"tv","profile":{"id":"p1","adult":true}}),now, |_| panic!("unexpected approval"));
    p.open("server".into());
    assert_eq!(p.security(),"damaged");
    assert!(p.txt().is_empty() && p.code().is_none());
    assert!(!p.orders().iter().any(|o| matches!(o,Out::Remote(v) if v["do"]=="start")));
    assert!(!p.configure(&mut store,"disable"));
}

#[test]
fn an_explicit_zero_from_the_phone_is_different_from_omitting_progress() {
    for (resume, from) in [(json!(0.0), Some(0.0)), (json!(15.0), Some(15.0)), (Value::Null, None), (json!(-1), None)] {
        let message = json!({"type":"launch","launch":{"serverId":"here","playback":{
            "contentId":"m1", "fileId":7, "startFromBeginning":false, "resumePosition":resume
        }}});
        let Said::Launch(launch) = wire::read(message) else { panic!("expected a launch") };
        assert_eq!(launch.playback.from(), from);
    }
}

#[test]
fn replacing_households_disconnects_approved_phones_and_ignores_old_connections() {
    let mut r = Room::plain();
    r.comes("c1","d1",json!({}));
    assert!(r.t.phones["c1"].authorized);
    let generation = r.t.generation;
    let mut store = crate::store::Store::default();
    store.set(KEY.into(),r.t.allowed());
    assert!(retire_access(&mut store));
    r.t.retire_households(&store);
    assert!(!r.t.allowed.has("d1") && r.t.phones.is_empty() && r.t.calls.is_empty());
    assert!(matches!(r.t.orders().as_slice(),[Out::Remote(v)] if v["do"]=="stop"));
    r.t.heard(json!({"type":"connected","id":"c1","generation":generation}),r.now);
    assert!(r.t.phones.is_empty());
}
