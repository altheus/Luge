//! The public sign-in endpoints. A device approval can be collected once. Keep the
//! pending code separate from the user code and bind it on servers that offer it.
mod network;
use super::{Client, Failure, Request, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use time::{format_description::well_known::Rfc3339, OffsetDateTime};

const START: &str = "/auth/device/start";
const POLL: &str = "/auth/device/poll";
const LOGIN: &str = "/auth/login";
const SETUP: &str = "/auth/setup";
const SIGNUP: &str = "/auth/signup";

// Only operations opening a sign-in carry the installation id. It never
// enters the body, saved account or the device approval record.
#[derive(Deserialize)]
pub(super) struct Command {
    client_device: Option<String>,
    #[serde(flatten)]
    operation: Operation,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub(super) enum Operation {
    Providers,
    NetworkLogin { selected: Value },
    CheckAddress,
    NeedsSetup,
    Invites,
    Renew { refresh: String },
    SignOut { access: String, refresh: Option<String>, profiles: bool },
    Password { username: String, password: String },
    Setup { username: String, email: String, password: String },
    Signup { username: String, email: String, password: String, invite: String },
    Pair { saved: Option<String> },
    Poll { saved: String },
}

// Only the app's private store needs this. The page sees the fields from view().
#[derive(Serialize, Deserialize)]
struct Pending {
    server: String,
    device_code: String,
    secret: Option<String>,
    user_code: String,
    verification_uri: String,
    verification_uri_complete: String,
    until: i64,
    interval: u32,
}

fn expiry(answer: &Value) -> Option<i64> {
    OffsetDateTime::parse(answer["expires_at"].as_str()?, &Rfc3339).ok().map(|t| t.unix_timestamp())
}

fn word<'a>(data: &'a Value, key: &str) -> Option<&'a str> {
    data[key].as_str().filter(|s| !s.trim().is_empty())
}

fn seconds(value: &Value, fallback: u32) -> u32 {
    value.as_u64().and_then(|n| u32::try_from(n).ok()).filter(|n| *n > 0).unwrap_or(fallback)
}

fn https(server: &str) -> bool {
    server.get(..8).is_some_and(|s| s.eq_ignore_ascii_case("https://"))
}

impl Pending {
    fn from_start(data: &Value, server: &str, secret: Option<String>, until: i64) -> Result<Self> {
        if data["temporary"] == true || data["client_purpose"] == "remote_playback" {
            return Err(Failure::invalid(START))
        }
        let required = |key| word(data, key).map(str::to_owned).ok_or_else(|| Failure::invalid(START));
        Ok(Pending {
            server: server.into(), device_code: required("device_code")?, secret,
            user_code: required("user_code").or_else(|_| required("match_code"))?,
            verification_uri: required("verification_uri")?, verification_uri_complete: required("verification_uri_complete")?,
            until, interval: seconds(&data["interval"], 5),
        })
    }

    fn read(saved: &str, server: &str, now: i64) -> Option<Self> {
        let p: Pending = match serde_json::from_str(saved) {
            Ok(p) => p,
            Err(_) => {
                // Earlier builds saved the start response under this server's key.
                // Only an absolute expiry is safe to carry over after a restart.
                let old: Value = serde_json::from_str(saved).ok()?;
                if old.get("server").is_some() || old.get("secret").is_some() { return None }
                Self::from_start(&old, server, None, expiry(&old)?).ok()?
            }
        };
        (p.server == server && p.until > now && p.interval > 0 && !p.device_code.is_empty() && !p.user_code.is_empty()
            && !p.verification_uri.is_empty() && !p.verification_uri_complete.is_empty()
            && (p.secret.is_none() || https(server))).then_some(p)
    }

    fn view(&self, now: i64) -> Value {
        json!({
            "status": "pending", "saved": serde_json::to_string(self).expect("pairing"),
            "code": self.user_code, "url": self.verification_uri, "qr": self.verification_uri_complete,
            "wait": i64::from(self.interval).min(self.until.saturating_sub(now).max(0)),
        })
    }

    fn poll(&self) -> Value {
        let mut body = json!({ "device_code": self.device_code });
        if let Some(secret) = &self.secret { body["binding_secret"] = json!(secret); }
        body
    }
}

fn binding(random: &[u8; 32]) -> (String, String) {
    (URL_SAFE_NO_PAD.encode(Sha256::digest(random)), URL_SAFE_NO_PAD.encode(random))
}

impl Client<'_> {
    fn begin(&self, now: i64) -> Result<Value> {
        let mut body = json!({ "device_name": format!("{} on LG TV", crate::APP.trim()), "device_platform": "webOS" });
        let bind = https(self.server)
            && self.request("/auth/device/capability", Request::Get).is_ok_and(|v| v["session_binding"] == true);
        let secret = if bind {
            let mut random = [0; 32];
            getrandom::fill(&mut random).map_err(|_| Failure::invalid(START))?;
            let (public, secret) = binding(&random);
            body["binding"] = json!(public);
            Some(secret)
        } else { None };
        let data = self.request(START, Request::Post(body))?;
        let until = expiry(&data).or_else(|| now.checked_add(data["expires_in"].as_i64()?))
            .filter(|t| *t > now).ok_or_else(|| Failure::invalid(START))?;
        Ok(Pending::from_start(&data, self.server, secret, until)?.view(now))
    }

    fn poll(&self, saved: &str, now: i64) -> Result<Value> {
        let Some(mut pending) = Pending::read(saved, self.server, now) else { return Ok(json!({ "status": "expired" })) };
        let data = match self.request(POLL, Request::Post(pending.poll())) {
            // A missing request or a binding that this device cannot prove needs a new
            // code. Never attempt the same poll without its secret.
            Err(error) if error.status == 404 || (error.status == 403 && error.code.as_deref() == Some("device_binding_mismatch")) =>
                return Ok(json!({ "status": "expired" })),
            other => other?,
        };
        match word(&data, "status") {
            Some("pending") => {
                if let Some(until) = expiry(&data) { pending.until = until }
                if pending.until <= now { return Ok(json!({ "status": "expired" })) }
                pending.interval = seconds(&data["poll_after"], pending.interval);
                Ok(pending.view(now))
            }
            Some("approved") if data["temporary"] != true =>
                Ok(json!({ "status": "approved", "session": self.session(POLL, &data, "Silo user")? })),
            Some("denied") => Ok(json!({ "status": "denied" })),
            Some("expired" | "consumed" | "canceled") => Ok(json!({ "status": "expired" })),
            _ => Err(Failure::invalid(POLL)),
        }
    }

    fn session(&self, path: &'static str, answer: &Value, fallback: &str) -> Result<Value> {
        // Device poll wraps the login answer. Earlier servers used the same flat shape for both.
        let tokens = answer.get("tokens").filter(|t| t.is_object()).unwrap_or(answer);
        let access = word(tokens, "access_token").filter(|s| super::token(s)).ok_or_else(|| Failure::invalid(path))?;
        if word(answer, "profile_token").is_some_and(|s| !super::token(s))
            || word(answer, "profile_id").is_some_and(|s| s.chars().any(char::is_control)) {
            return Err(Failure::invalid(path))
        }
        let user = tokens.get("user").filter(|u| u.is_object()).unwrap_or(&answer["user"]);
        let id = match &user["id"] {
            Value::Number(n) => n.to_string(),
            _ => word(user, "id").or_else(|| word(user, "Id")).or_else(|| word(answer, "profile_id")).unwrap_or("").into(),
        };
        let name = word(user, "username").or_else(|| word(user, "name")).or_else(|| word(user, "Name")).unwrap_or(fallback);
        let mut out = json!({ "serverUrl": self.server, "accessToken": access, "userId": id, "username": name });
        for (src, key, field) in [(tokens, "refresh_token", "refreshToken"), (answer, "profile_id", "profileId"), (answer, "profile_token", "profileToken")] {
            if let Some(value) = word(src, key) { out[field] = json!(value); }
        }
        Ok(out)
    }

    pub(super) fn identify(&self, command: Command, now: i64) -> Result<Value> {
        let Command { operation, client_device } = command;
        let Some(device) = client_device else { return self.sign_in(operation, now) };
        if !matches!(operation, Operation::NetworkLogin { .. } | Operation::Password { .. } | Operation::Setup { .. } | Operation::Signup { .. } | Operation::Poll { .. })
            || device.is_empty() || device.len() > 128 || !device.bytes().all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b)) {
            return Err(Failure::invalid("/auth"))
        }
        let send = |method: &str, url: &str, heads: &str, body: &str| {
            let heads = format!("{heads}\nX-Silo-Device-Id: {device}\nX-Silo-Device-Name: LG webOS TV\nX-Silo-Device-Platform: webOS\nX-Silo-Client-Family: tv");
            (self.send)(method, url, &heads, body)
        };
        Client { server: self.server, send: &send }.sign_in(operation, now)
    }

    // auth-api.md. A rotation carries no profile or account fields. A malformed
    // pair must never overwrite a usable login, including during detached logout.
    pub(super) fn renew(&self, refresh: &str, detached: bool) -> Result<Value> {
        const PATH: &str = "/auth/refresh";
        if !super::token(refresh) { return Err(Failure::invalid(PATH)) }
        let pair = self.request(PATH, Request::Post(json!({ "refresh_token": refresh })))?;
        let read = |key: &str| pair[key].as_str().filter(|s| super::token(s)).ok_or_else(|| Failure::invalid(PATH));
        if detached { return Ok(json!({ "accessToken": read("access_token")? })) }
        Ok(json!({ "accessToken": read("access_token")?, "refreshToken": read("refresh_token")? }))
    }

    pub(super) fn sign_in(&self, op: Operation, now: i64) -> Result<Value> {
        use Operation::*;
        let (path, body, name) = match op {
            Providers => return self.providers(),
            NetworkLogin { selected } => return self.network_login(selected),
            CheckAddress => {
                let wrong = self.request("/system/info", Request::Get).is_err_and(|e|
                    e.status == 404 && e.code.as_deref() == Some("jellyfin_compat_endpoint"));
                return Ok(json!(wrong));
            }
            Renew { refresh } => return self.renew(&refresh, false),
            SignOut { access, refresh, profiles } => return Ok(self.sign_out(access, refresh, profiles)),
            NeedsSetup => return Ok(json!(self.request("/system/setup", Request::Get)?["needs_setup"] == true)),
            Invites => return Ok(json!(self.request(SIGNUP, Request::Get)?["enabled"] == true)),
            Pair { saved } => return match saved.as_deref().and_then(|s| Pending::read(s, self.server, now)) {
                Some(p) => Ok(p.view(now)), None => self.begin(now),
            },
            Poll { saved } => return self.poll(&saved, now),
            Password { username, password } => (LOGIN, json!({ "username": username, "password": password }), username),
            Setup { username, email, password } => (SETUP, json!({ "username": username, "email": email, "password": password, "create_default_profile": true }), username),
            Signup { username, email, password, invite } => (SIGNUP, json!({ "username": username, "email": email, "password": password, "invite_code": invite, "create_default_profile": true }), username),
        };
        let request = if path == LOGIN { Request::Post(body) } else { Request::Create(body) };
        let result = self.request(path, request).map_err(|mut error| {
            error.message = match (path, error.status) {
                (LOGIN, 401) => Some("Wrong username or password."),
                (LOGIN, 403) => Some("This account isn't allowed to sign in here."),
                (SIGNUP, 409) => Some("Username or email already in use"),
                (SIGNUP, 403) => Some("Invalid invite code"),
                _ => None,
            };
            error
        })?;
        self.session(path, &result, &name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::http::Answer;
    use std::cell::{Cell, RefCell};

    fn reply(status: u16, value: Value) -> Option<Answer> {
        Some(Answer { status, heads: vec![], body: value.to_string().into_bytes() })
    }

    fn code() -> Value {
        json!({
            "device_code": "device", "user_code": "display", "interval": 2, "expires_in": 10,
            "verification_uri": "https://silo.test/link", "verification_uri_complete": "https://silo.test/link?code=display",
        })
    }

    fn pair(client: &Client, saved: Option<String>, now: i64) -> String {
        let reply = client.sign_in(Operation::Pair { saved }, now).ok().expect("code");
        assert_eq!(reply["code"], "display");
        reply["saved"].as_str().unwrap().into()
    }

    #[test]
    fn only_a_specific_compatibility_listener_reply_rejects_an_address() {
        for (status, response, wrong) in [
            (404, json!({"code": "jellyfin_compat_endpoint"}), true),
            (404, json!({"type": "/problems/jellyfin_compat_endpoint"}), true),
            (404, json!({"code": "not_found"}), false),
            (503, json!({"code": "jellyfin_compat_endpoint"}), false),
        ] {
            let client = Client { server: "https://silo.test", send: &|method, url, heads, body| {
                assert_eq!((method, url, body), ("GET", "https://silo.test/api/v2/system/info", ""));
                assert!(!heads.contains("Authorization"));
                reply(status, response.clone())
            }};
            assert_eq!(client.sign_in(Operation::CheckAddress, 0).ok(), Some(json!(wrong)));
        }
    }

    #[test]
    fn passwords_and_new_accounts_use_the_right_contract_once() {
        let count = Cell::new(0);
        let send = |method: &str, url: &str, headers: &str, data: &str| {
            assert_eq!(method, "POST");
            assert!(headers.contains("Content-Type: application/json"));
            assert!(!headers.contains("Authorization"));
            let body: Value = serde_json::from_str(data).unwrap();
            let n = count.get();
            let path = [LOGIN, SETUP, SIGNUP][n];
            assert_eq!(url, format!("https://silo.test/prefix/api/v2{path}"));
            assert_eq!(body["username"], "viewer");
            assert!(body["password"].is_string());
            assert_eq!(body["invite_code"].is_string(), path == SIGNUP);
            assert_eq!(body["email"].is_string(), path != LOGIN);
            if path == LOGIN { assert!(body.get("create_default_profile").is_none()); }
            else { assert!(body["create_default_profile"] == true); }
            count.set(n + 1);
            reply(if path == LOGIN { 200 } else { 201 }, json!({ "access_token":"a", "refresh_token":"r", "user":{"id":17, "name":"Name"} }))
        };
        let client = Client { server: "https://silo.test/prefix", send: &send };
        for op in ["password", "setup", "signup"] {
            let input = json!({ "op":op, "username":"viewer", "email":"test@example.test", "password":"p", "invite":"i" });
            let result = client.sign_in(serde_json::from_value(input).unwrap(), 0).ok().unwrap();
            assert_eq!(result["userId"], "17");
            assert_eq!(result["username"], "Name");
            assert!(result.get("profileId").is_none());
        }
        assert_eq!(count.get(), 3);
    }

    #[test]
    fn refused_registration_never_repeats_the_post_without_the_first_profile() {
        for (op, path) in [("setup", SETUP), ("signup", SIGNUP)] {
            let count = Cell::new(0);
            let send = |method: &str, url: &str, _: &str, data: &str| {
                count.set(count.get() + 1);
                assert!(method == "POST" && url.ends_with(path));
                let body: Value = serde_json::from_str(data).unwrap();
                assert!(body["create_default_profile"] == true);
                reply(422, json!({}))
            };
            let client = Client { server:"https://silo.test", send:&send };
            let input = json!({"op":op,"username":"viewer","email":"test@example.test","password":"synthetic","invite":"i"});
            assert!(client.sign_in(serde_json::from_value(input).unwrap(), 0).is_err());
            assert_eq!(count.get(), 1);
        }
    }

    #[test]
    fn a_refusal_is_safe_to_show_and_never_retried() {
        let count = Cell::new(0);
        let send = |_: &str, _: &str, _: &str, _: &str| {
            count.set(count.get() + 1);
            reply(401, json!({ "type":"/problems/wrong_password", "detail":"must stay private" }))
        };
        let client = Client { server:"https://silo.test", send:&send };
        let failure = client.sign_in(Operation::Password { username:"u".into(), password:"p".into() }, 0).err().unwrap();
        assert_eq!(failure.status, 401);
        assert_eq!(failure.code.as_deref(), Some("wrong_password"));
        assert_eq!(failure.message, Some("Wrong username or password."));
        assert!(!serde_json::to_string(&failure).unwrap().contains("private"));
        assert_eq!(count.get(), 1);
    }

    #[test]
    fn https_binds_the_start_and_sends_the_secret_only_on_polls() {
        let public = RefCell::new(None);
        let calls = Cell::new(0);
        let send = |method: &str, url: &str, _: &str, data: &str| {
            calls.set(calls.get() + 1);
            if url.ends_with("/capability") {
                assert_eq!(method, "GET");
                return reply(200, json!({ "session_binding":true }))
            }
            let body: Value = serde_json::from_str(data).unwrap();
            if url.ends_with(START) {
                assert!(body["binding_secret"].is_null());
                assert_eq!(body["device_platform"], "webOS");
                public.replace(Some(body["binding"].as_str().unwrap().to_string()));
                return reply(200, code())
            }
            assert!(url.ends_with(POLL) && body["binding"].is_null());
            assert_eq!(body["device_code"], "device");
            let secret = URL_SAFE_NO_PAD.decode(body["binding_secret"].as_str().unwrap()).unwrap();
            assert_eq!(secret.len(), 32);
            assert!(public.borrow().as_ref() == Some(&URL_SAFE_NO_PAD.encode(Sha256::digest(secret))));
            reply(200, json!({ "status":"approved", "tokens":{"user":{"id":"u","username":"viewer"}, "access_token":"a","refresh_token":"r"} }))
        };
        let client = Client { server:"https://silo.test", send:&send };
        let saved = pair(&client, None, 10);
        let cached = pair(&client, Some(saved), 13);
        assert_eq!(calls.get(), 2);
        let answer = client.poll(&cached, 15).ok().unwrap();
        assert_eq!(answer["status"], "approved");
        assert_eq!(answer["session"]["userId"], "u");
        assert!(answer.get("saved").is_none());
        assert_eq!(calls.get(), 3);
    }

    #[test]
    fn a_restart_can_recover_an_older_code_without_extending_its_life() {
        let server = "http://silo.test";
        let mut old = code();
        assert!(Pending::read(&old.to_string(), server, 1).is_none());
        old["expires_at"] = json!("1970-01-01T00:00:10Z");
        let p = Pending::read(&old.to_string(), server, 9).expect("one second left");
        assert_eq!(p.view(9)["wait"], 1);
        assert!(Pending::read(&old.to_string(), server, 10).is_none());
        old["server"] = json!("https://other.test");
        assert!(Pending::read(&old.to_string(), server, 1).is_none());
    }

    #[test]
    fn public_status_reads_and_a_refused_invite_do_not_send_or_save_a_session() {
        let send = |method: &str, url: &str, headers: &str, body: &str| {
            assert!(!headers.contains("Authorization"));
            if method == "GET" {
                assert!(body.is_empty());
                return reply(200, if url.ends_with("/system/setup") { json!({"needs_setup":true}) } else { json!({"enabled":true}) })
            }
            assert_eq!(method, "POST");
            reply(403, json!({"detail":"server details must not reach the viewer"}))
        };
        let client = Client { server:"http://silo.test", send:&send };
        for op in [Operation::NeedsSetup, Operation::Invites] {
            assert_eq!(client.sign_in(op, 0).ok(), Some(json!(true)));
        }
        let signup = Operation::Signup { username:"v".into(), email:"v@example.test".into(), password:"p".into(), invite:"i".into() };
        let refusal = client.sign_in(signup, 0).err().unwrap();
        assert_eq!(refusal.message, Some("Invalid invite code"));
    }

    #[test]
    fn polling_never_restarts_a_pairing_or_retries_a_network_failure() {
        let polls = Cell::new(0);
        let send = |_: &str, url: &str, _: &str, _: &str| {
            assert!(url.ends_with(POLL));
            polls.set(polls.get() + 1);
            None
        };
        let client = Client { server:"http://silo.test", send:&send };
        let p = Pending::from_start(&code(), client.server, None, 10).ok().unwrap();
        let saved = serde_json::to_string(&p).unwrap();
        let failure = client.poll(&saved, 1).err().unwrap();
        assert!(failure.network);
        assert_eq!(failure.status, 0);
        assert_eq!(client.poll(&saved, 10).ok().unwrap()["status"], "expired");
        assert_eq!(polls.get(), 1);
    }

    #[test]
    fn a_lost_binding_is_terminal_and_a_rate_limit_preserves_the_retry_delay() {
        let count = Cell::new(0);
        let send = |_: &str, url: &str, _: &str, body: &str| {
            assert!(url.ends_with(POLL));
            assert!(body.contains("binding_secret"));
            count.set(count.get() + 1);
            match count.get() {
                1 => Some(Answer { status: 429, heads: vec![("Retry-After".into(), "17".into())], body: vec![] }),
                2 => reply(403, json!({"code":"device_binding_mismatch"})),
                _ => panic!("a failed poll may not be repeated unbound"),
            }
        };
        let client = Client { server:"HTTPS://silo.test", send:&send };
        let p = Pending::from_start(&code(), client.server, Some("secret".into()), 100).ok().unwrap();
        let saved = serde_json::to_string(&p).unwrap();
        assert_eq!(client.poll(&saved, 1).err().unwrap().retry_after_seconds, Some(17));
        assert_eq!(client.poll(&saved, 18).ok().unwrap()["status"], "expired");
        assert_eq!(count.get(), 2);
    }

    #[test]
    fn an_opened_code_follows_the_servers_new_expiry_and_interval() {
        let calls = Cell::new(0);
        let send = |_: &str, url: &str, _: &str, body: &str| {
            calls.set(calls.get() + 1);
            assert!(!body.contains("binding"));
            if url.ends_with(START) { return reply(200, code()) }
            assert!(url.ends_with(POLL));
            reply(200, json!({ "status":"pending", "poll_after":4, "expires_at":"1970-01-01T00:00:30.000Z" }))
        };
        let client = Client { server:"http://silo.test", send:&send };
        let saved = pair(&client, None, 1);
        let changed = client.poll(&saved, 3).ok().unwrap();
        assert_eq!(changed["wait"], 4);
        let renewed = changed["saved"].as_str().unwrap();
        assert!(Pending::read(renewed, client.server, 20).is_some());
        assert_eq!(client.poll(renewed, 30).ok().unwrap()["status"], "expired");
        let other = Client { server:"http://other.test", send:&send };
        assert_eq!(other.poll(renewed, 4).ok().unwrap()["status"], "expired");
        assert_eq!(calls.get(), 2, "neither an expired code nor another server is polled");
    }

    #[test]
    fn a_denial_or_consumed_code_is_final_and_unapproved_tokens_never_sign_in() {
        for (status, expected) in [("denied", "denied"), ("canceled", "expired"), ("consumed", "expired"), ("expired", "expired")] {
            let send = |_: &str, url: &str, _: &str, _: &str| {
                reply(200, if url.ends_with(START) { code() } else { json!({ "status":status, "access_token":"ignored" }) })
            };
            let client = Client { server:"http://silo.test", send:&send };
            let saved = pair(&client, None, 0);
            let result = client.poll(&saved, 2).ok().unwrap();
            assert_eq!(result, json!({ "status":expected }));
        }
    }

    #[test]
    fn renewal_is_a_public_post_and_only_a_complete_pair_can_replace_a_login() {
        for complete in [true, false] {
            let send = |method: &str, url: &str, heads: &str, body: &str| {
                assert_eq!((method, url), ("POST", "https://silo.test:8443/path/api/v2/auth/refresh"));
                assert!(heads.contains("Content-Type: application/json") && !heads.contains("Authorization") && !heads.contains("X-"));
                assert!(serde_json::from_str::<Value>(body).ok() == Some(json!({"refresh_token": "fixture"})));
                reply(200, json!({"access_token": "next", "refresh_token": if complete { "replacement" } else { "" }}))
            };
            let client = Client { server: "https://silo.test:8443/path", send: &send };
            let result = client.renew("fixture", false);
            assert_eq!(result.is_ok(), complete);
            if let Ok(v) = result { assert!(v["accessToken"] == "next" && v["refreshToken"] == "replacement") }
        }
    }

    #[test]
    fn identify_only_on_the_login_request_and_reject_invalid_device_headers() {
        let send = |_: &str, _: &str, heads: &str, body: &str| {
            assert!(heads.contains("X-Silo-Device-Id: installed") && heads.contains("X-Silo-Client-Family: tv"));
            assert!(!body.contains("installed"));
            reply(200, json!({"access_token": "fixture", "user": {"id": 9}}))
        };
        let client = Client { server: "https://silo.test", send: &send };
        for device in ["installed", "bad\nheader"] {
            let data = json!({"op":"password", "username":"viewer", "password":"fixture", "client_device": device});
            let super::super::Operation::SignIn(command) = serde_json::from_value(data).unwrap() else { panic!("wrong operation") };
            assert_eq!(client.identify(command, 0).is_ok(), device == "installed");
        }
    }

    #[test]
    fn never_save_a_malformed_header_in_a_sign_in() {
        let client = Client { server: "https://silo.test", send: &|_, _, _, _| panic!("unexpected request") };
        for field in ["access_token", "profile_token", "profile_id"] {
            let mut answer = json!({"access_token":"a", "user":{"id":"1"}});
            answer[field] = json!("one\ntwo");
            assert!(client.session(LOGIN, &answer, "viewer").is_err());
        }
    }

    #[test]
    fn an_incomplete_or_borrowed_approval_cannot_be_kept_as_the_viewers_account() {
        for answer in [json!({"status":"approved"}), json!({"status":"approved", "temporary":true, "access_token":"a"}), json!({"status":"unknown"})] {
            let send = |_: &str, url: &str, _: &str, _: &str| reply(200, if url.ends_with(START) { code() } else { answer.clone() });
            let client = Client { server:"http://silo.test", send:&send };
            let saved = pair(&client, None, 0);
            assert!(client.poll(&saved, 2).is_err());
        }
    }
}
