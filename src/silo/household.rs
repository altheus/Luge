//! Selecting a profile uses the account alone, including when leaving a PIN-locked profile.
use super::{Access, Client, Failure, Request, Result, segment};
use serde::Deserialize;
use serde_json::{json, Value};

pub(super) const LIST: &str = "/profiles";
const PIN: &str = "/profiles/:id/verify-pin";

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub(super) enum Operation {
    Profiles { access: String },
    VerifyPin { access: String, id: String, pin: String },
}

pub(super) fn profile(item: &Value) -> Result<Value> {
    let id = match &item["id"] {
        Value::String(s) if !s.trim().is_empty() && !s.chars().any(char::is_control) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => return Err(Failure::invalid(LIST)),
    };
    let flag = |name: &str| match &item[name] {
        // The v2 response requires both security flags. An incomplete
        // reply cannot turn an unknown profile into an unlocked adult.
        Value::Bool(v) => Ok(*v),
        _ => Err(Failure::invalid(LIST)),
    };
    let mut row = json!({
        "id": id, "name": item["name"].as_str().unwrap_or("Profile"),
        "hasPin": flag("has_pin")?, "isChild": flag("is_child")?,
    });
    // Old servers can omit the primary flag on a lone adult. An explicit
    // denial or a damaged flag must never trigger that compatibility rule.
    if let Some(primary) = item.get("is_primary") {
        row["isPrimary"] = json!(primary == true);
    }
    if let Some(avatar) = item["avatar"].as_str().or_else(|| item["avatar_emoji"].as_str()) {
        row["avatarEmoji"] = json!(avatar);
    }
    if let Some(url) = item["avatar_url"].as_str() { row["avatarUrl"] = json!(url) }
    Ok(row)
}

impl Client<'_> {
    pub(super) fn household(&self, op: Operation) -> Result<Value> {
        match op {
            Operation::Profiles { access } => {
                let data = self.json(LIST, LIST, Request::Get, Access::Account(&access))?;
                let rows = match &data["items"] {
                    Value::Array(items) => items.iter().map(profile).collect::<Result<Vec<_>>>()?,
                    _ => return Err(Failure::invalid(LIST)),
                };
                Ok(Value::Array(rows))
            }
            Operation::VerifyPin { access, id, pin } => {
                let route = format!("/profiles/{}/verify-pin", segment(PIN, &id)?);
                let data = self.json(PIN, &route, Request::Post(json!({ "pin": pin })), Access::Account(&access))?;
                match data["profile_token"].as_str() {
                    Some(token) if data["valid"] == true && super::token(token) => Ok(json!(token)),
                    _ => Err(Failure { message: Some("The PIN was not accepted."), ..Failure::invalid(PIN) }),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::Answer;
    use Operation::*;

    fn answer(body: Value) -> Option<Answer> {
        Some(Answer { status: 200, heads: vec![("Content-Type".into(), "application/json; charset=utf-8".into())], body: body.to_string().into_bytes() })
    }

    fn verify() -> Operation { VerifyPin { access: "test".into(), id: "p 3/é".into(), pin: "0071".into() } }

    #[test]
    fn listing_and_pin_use_only_the_account_and_keep_profile_flags() {
        let client = Client { server: "https://silo.test", send: &|method, url, heads, body| {
            assert!(heads.lines().any(|h| h == "Authorization: Bearer test"));
            assert!(!heads.to_lowercase().contains("x-profile"));
            if method == "GET" {
                assert_eq!(url, "https://silo.test/api/v2/profiles");
                assert!(body.is_empty());
                return answer(json!({"items": [
                    {"id": 4, "name": "Viewer", "avatar": "farm-1", "avatar_emoji": "old", "is_primary": true, "is_child": false, "has_pin": false},
                    {"id": "p 3/é", "is_child": true, "has_pin": true, "avatar_url": "/images/3"},
                ]}))
            }
            assert_eq!(method, "POST");
            assert_eq!(url, "https://silo.test/api/v2/profiles/p%203%2F%C3%A9/verify-pin");
            assert_eq!(serde_json::from_str::<Value>(body).unwrap(), json!({"pin":"0071"}));
            answer(json!({"valid":true,"profile_token":"profile"}))
        }};
        assert_eq!(client.household(Profiles { access: "test".into() }).ok().unwrap(), json!([
            {"id":"4","name":"Viewer","avatarEmoji":"farm-1","hasPin":false,"isChild":false,"isPrimary":true},
            {"id":"p 3/é","name":"Profile","avatarUrl":"/images/3","hasPin":true,"isChild":true}
        ]));
        assert_eq!(client.household(verify()).ok().unwrap(), "profile");
    }

    #[test]
    fn only_an_explicit_empty_profiles_array_means_an_empty_household() {
        let read = |data: Value| {
            let send = |_: &str, _: &str, _: &str, _: &str| answer(data.clone());
            let client = Client { server: "https://silo.test", send: &send };
            client.household(Profiles { access: "test".into() })
        };
        assert_eq!(read(json!({"items":[]})).ok(), Some(json!([])));
        for data in [json!({}), json!({"items":null}), json!({"items":{}})] {
            let failure = read(data).err().expect("expected an invalid profile list");
            assert_eq!(failure.path, LIST);
            assert!(failure.status == 0 && !failure.network && failure.message.is_none());
        }
    }

    #[test]
    fn only_a_missing_legacy_primary_flag_may_use_a_single_profile_fallback() {
        let mut item = json!({"id":"p","is_child":false,"has_pin":false});
        assert!(profile(&item).ok().is_some_and(|row| row.get("isPrimary").is_none()));
        for value in [json!(false), Value::Null, json!(1), json!("yes")] {
            item["is_primary"] = value;
            if let Ok(row) = profile(&item) { assert_eq!(row.get("isPrimary"), Some(&Value::Bool(false))); }
        }
        item["is_primary"] = json!(true);
        assert!(profile(&item).ok().is_some_and(|row| row["isPrimary"] == true));
    }

    #[test]
    fn a_profile_needs_both_pin_approval_and_a_usable_token() {
        for data in [json!({"valid":false}), json!({"valid":false,"profile_token":"profile"}), json!({"valid":true}), json!({"valid":true,"profile_token":"x\ny"})] {
            let sends = std::cell::Cell::new(0);
            let send = |_: &str, _: &str, _: &str, _: &str| {
                sends.set(sends.get() + 1);
                answer(data.clone())
            };
            let client = Client { server: "https://silo.test", send: &send };
            let problem = client.household(verify()).err().unwrap();
            assert_eq!(sends.get(), 1);
            assert_eq!(problem.status, 0);
            assert_eq!(problem.message, Some("The PIN was not accepted."));
        }
    }

    #[test]
    fn malformed_fields_are_not_treated_as_an_unlocked_profile() {
        for item in [
            json!({"name":"A","has_pin":false,"is_child":false}),
            json!({"id":"p","has_pin":1,"is_child":false}),
            json!({"id":"p","has_pin":false,"is_child":"true"}),
            json!({"id":"p","has_pin":false}),
            json!({"id":"p","is_child":false}),
            json!({"id":"p\nq","has_pin":false,"is_child":false})
        ] {
            assert!(profile(&item).is_err());
        }
        let client = Client { server: "https://silo.test", send: &|_, _, _, _| panic!("malformed request") };
        assert!(client.household(Profiles { access: "a\nx: b".into() }).is_err());
        for id in ["", ".", ".."] { assert!(segment(PIN, id).is_err()) }
    }

    #[test]
    fn a_refusal_names_no_profile_or_pin_and_preserves_a_password_change() {
        let client = Client { server: "https://silo.test", send: &|_, _, _, _| Some(Answer {
            status: 403, heads: vec![], body: br#"{"type":"urn:test/password_change_required","detail":"0071"}"#.to_vec(),
        }) };
        let problem = client.household(verify()).err().unwrap();
        assert_eq!((problem.status, problem.code.as_deref()), (403, Some("password_change_required")));
        assert_eq!(problem.path, PIN);
        assert!(!serde_json::to_string(&problem).unwrap().contains("0071"));
    }
}
