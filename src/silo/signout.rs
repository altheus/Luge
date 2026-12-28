//! A removed sign-in is no longer in the registry. Never save a replacement
//! token or share it with whoever is now watching.
use super::{Access, Client, Failure, Request};
use serde_json::{json, Value};

const LIST: &str = "/profiles";
const END: &str = "/auth/logout";

impl Client<'_> {
    pub(super) fn sign_out(&self, mut access: String, mut refresh: Option<String>, profiles: bool) -> Value {
        // The access token can have expired during a film. Spend at most one
        // refresh across listing the local data to clear and revoking the login.
        let mut call = |path| {
            let send = |token: &str| self.json(path, path, if path == END { Request::PostEmpty } else { Request::Get }, Access::Account(token));
            // An account that hasn't been opened this launch has only a refresh token.
            if !access.is_empty() {
                let first = send(&access);
                if refresh.is_none() || !first.as_ref().is_err_and(|error| error.status == 401) { return first }
            }
            let token = refresh.take().ok_or_else(|| Failure::invalid(path))?;
            let renewed = self.renew(&token, true)?;
            access = renewed["accessToken"].as_str().filter(|s| !s.is_empty()).ok_or_else(|| Failure::invalid(path))?.to_owned();
            send(&access)
        };
        let mut ids = Vec::new();
        if profiles {
            if let Ok(data) = call(LIST) {
                if let Some(rows) = data["items"].as_array() {
                    ids.extend(rows.iter().filter_map(|row| match &row["id"] {
                        Value::String(s) if !s.is_empty() => Some(s.clone()),
                        Value::Number(n) => Some(n.to_string()),
                        _ => None,
                    }));
                }
            }
        }
        // Try the logout even when the profile list failed. Keep its IDs even
        // if the server is then unreachable, so local cleanup doesn't depend on it.
        let ended = match call(END) { Ok(_) => true, Err(e) => e.status == 401 };
        json!({ "profiles": ids, "ended": ended })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::Answer;
    use std::cell::Cell;

    fn reply(status: u16, body: &str) -> Option<Answer> {
        Some(Answer { status, heads: vec![("Content-Type".into(), "application/json".into())], body: body.as_bytes().to_vec() })
    }

    #[test]
    fn expired_access_renews_once_for_both_calls_and_returns_no_tokens() {
        let calls = Cell::new(0);
        let client = Client { server: "https://silo.test", send: &|method, url, heads, body| {
            assert!(!heads.contains("X-Profile"));
            let n = calls.replace(calls.get() + 1);
            match n {
                0 => { assert!(url.ends_with(LIST)); reply(401, "") }
                1 => {
                    assert!(url.ends_with("/auth/refresh") && !heads.contains("Authorization"));
                    assert_eq!(method, "POST");
                    assert_eq!(body, r#"{"refresh_token":"once"}"#);
                    reply(200, r#"{"access_token":"new","refresh_token":"other"}"#)
                }
                2 => {
                    assert!(url.ends_with(LIST) && heads.contains("Bearer new"));
                    reply(200, r#"{"items":[{"id":"a"},{"id":3},{}]}"#)
                }
                3 => {
                    assert!(url.ends_with(END) && heads.contains("Bearer new"));
                    assert_eq!((method, body), ("POST", ""));
                    reply(204, "")
                }
                _ => panic!("unexpected retry"),
            }
        }};
        assert_eq!(client.sign_out("old".into(), Some("once".into()), true), json!({"profiles":["a","3"],"ended":true}));
        assert_eq!(calls.get(), 4);
    }

    #[test]
    fn an_unavailable_list_does_not_prevent_revocation_and_an_offline_logout_keeps_cleanup_ids() {
        for offline in [LIST, END] {
            let calls = Cell::new(0);
            let client = Client { server: "https://silo.test", send: &|_, url, _, _| {
                calls.set(calls.get() + 1);
                if url.ends_with(offline) { None }
                else if url.ends_with(END) { reply(401, "") }
                else { reply(200, r#"{"items":[{"id":"a"}]}"#) }
            }};
            let output = client.sign_out("old".into(), None, true);
            assert_eq!(calls.get(), 2);
            assert_eq!(output["ended"], offline == LIST);
            assert_eq!(output["profiles"], if offline == LIST { json!([]) } else { json!(["a"]) });
        }
    }

    #[test]
    fn a_saved_but_unopened_account_uses_its_refresh_before_sending_a_bearer() {
        let calls = Cell::new(0);
        let client = Client { server: "https://silo.test", send: &|_, url, heads, _| {
            if calls.replace(calls.get() + 1) == 0 {
                assert!(url.ends_with("/auth/refresh") && !heads.contains("Authorization"));
                reply(200, r#"{"access_token":"new"}"#)
            } else {
                assert!(url.ends_with(END) && heads.contains("Bearer new"));
                reply(204, "")
            }
        }};
        assert_eq!(client.sign_out(String::new(), Some("once".into()), false)["ended"], true);
        assert_eq!(calls.get(), 2);
    }

    #[test]
    fn a_rejected_login_only_revokes_its_own_session() {
        let client = Client { server: "https://silo.test", send: &|method, url, _, _| {
            assert!(url.ends_with(END));
            assert_eq!(method, "POST");
            reply(204, "")
        }};
        assert_eq!(client.sign_out("wrong".into(), None, false), json!({"profiles":[],"ended":true}));
    }
}
