//! Profile management. Reading the form uses the account. Only a change uses
//! the manager's identity, without changing who is watching on the TV.
use super::{Access, Client, Failure, Profile, Request, Result};
use super::household::{LIST, profile};
use super::segment;
use serde::Deserialize;
use serde_json::{json, Map, Value};

const ONE: &str = "/profiles/:id";
const CATALOG: &str = "/profiles/avatar-catalog";
type Fields = Map<String, Value>;

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub(super) enum Operation {
    EditableProfiles { access: String },
    AvatarCatalog { access: String },
    CreateProfile { access: String, manager: Profile, fields: Fields },
    UpdateProfile { access: String, manager: Profile, id: String, fields: Fields },
    DeleteProfile { access: String, manager: Profile, id: String },
}

fn editable(item: &Value) -> Result<Value> {
    let mut row = profile(item)?;
    if let Some(age @ 1..=21) = item["max_advisory_age"].as_u64() {
        row["maxAdvisoryAge"] = age.into();
    }
    // Preserve absence separately from an explicit unlimited (null) value.
    for key in ["max_advisory_age", "require_advisory_age", "max_playback_quality", "is_primary"] {
        if let Some(value) = item.get(key) { row[key] = value.clone(); }
    }
    for (field, key) in [
        ("max_content_rating", "maxContentRating"), ("quality_preference", "qualityPreference"),
        ("subtitle_mode", "subtitleMode")
    ] {
        row[key] = json!(item[field].as_str().filter(|s| !s.is_empty()));
    }
    for (field, key, fallback) in [
        ("requests_allowed", "requestsAllowed", true),
        ("library_restrictions_enabled", "libraryRestrictionsEnabled", false)
    ] {
        row[key] = match &item[field] {
            Value::Null => json!(fallback),
            Value::Bool(v) => json!(v),
            _ => return Err(Failure::invalid(LIST)),
        };
    }
    let ids = match &item["allowed_library_ids"] {
        Value::Array(values) => values.iter().map(|value| {
            value.as_u64().or_else(|| value.as_str()?.parse().ok())
                .filter(|id| *id > 0).ok_or_else(|| Failure::invalid(LIST))
        }).collect::<Result<Vec<_>>>()?,
        Value::Null => vec![],
        _ => return Err(Failure::invalid(LIST)),
    };
    row["allowedLibraryIds"] = json!(ids);
    if let Some(tags) = item["excluded_tags"].as_array() {
        if tags.len() <= 50 && tags.iter().all(|v| v.as_str().is_some_and(|s| !s.trim().is_empty() && s.chars().count()<=64)) {
            row["excludedTags"] = Value::Array(tags.clone());
        }
    }
    Ok(row)
}

impl Client<'_> {
    pub(super) fn manage(&self, op: Operation) -> Result<Value> {
        use Operation::*;
        match op {
            EditableProfiles { access } => {
                let data = self.json(LIST, LIST, Request::Get, Access::Account(&access))?;
                let rows = match &data["items"] {
                    Value::Array(items) => items.iter().map(editable).collect::<Result<Vec<_>>>()?,
                    Value::Null if data.is_object() => vec![],
                    _ => return Err(Failure::invalid(LIST)),
                };
                return Ok(json!({
                    "profiles": rows,
                    "ageSupported": data["max_advisory_age_supported"] == true,
                    "requireAgeSupported": data["require_advisory_age_supported"] == true,
                    "farmAvatarsSupported": data["farm_avatars_supported"] == true,
                    "requestsAllowedSupported": data["requests_allowed_supported"] == true,
                    "excludedTagsSupported": data["excluded_tags_supported"] == true,
                }))
            }
            AvatarCatalog { access } => return self.json(CATALOG, CATALOG, Request::Get, Access::Account(&access)),
            CreateProfile { access, manager, mut fields } => {
                // A missing value on creation means the server default.
                fields.retain(|_, v| !v.is_null());
                self.json(LIST, LIST, Request::Create(Value::Object(fields)), Access::Viewer(&access, &manager))?;
            }
            UpdateProfile { access, manager, id, fields } => {
                // A missing field on edit is unchanged. An explicit null clears it.
                let route = format!("/profiles/{}", segment(ONE, &id)?);
                self.json(ONE, &route, Request::Patch(Value::Object(fields)), Access::Viewer(&access, &manager))?;
            }
            DeleteProfile { access, manager, id } => {
                let route = format!("/profiles/{}", segment(ONE, &id)?);
                self.json(ONE, &route, Request::Delete, Access::Viewer(&access, &manager))?;
            }
        }
        Ok(Value::Null)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::Answer;

    fn reply(status: u16, body: Value) -> Option<Answer> {
        let heads = vec![("Content-Type".into(), "application/json".into())];
        let body = if status == 204 { vec![] } else { body.to_string().into_bytes() };
        Some(Answer { status, heads, body })
    }

    fn call(client: &Client<'_>, mut value: Value) -> Result<Value> {
        value["access"] = json!("account");
        match serde_json::from_value::<super::super::Operation>(value).unwrap() {
            super::super::Operation::Manage(op) => client.manage(op),
            super::super::Operation::Library(op) => client.library(op),
            _ => panic!("unexpected operation"),
        }
    }

    #[test]
    fn management_reads_all_libraries_and_profile_limits_without_the_current_viewers_pin() {
        let client = Client { server: "https://silo.test", send: &|method, url, headers, body| {
            assert_eq!((method, body), ("GET", ""));
            assert!(headers.contains("Authorization: Bearer account"));
            assert!(!headers.contains("X-Profile-"));
            let data = match url.strip_prefix("https://silo.test/api/v2").unwrap() {
                LIST => json!({"max_advisory_age_supported":true,"require_advisory_age_supported":true,"requests_allowed_supported":true,"farm_avatars_supported":true,"excluded_tags_supported":true,"items":[
                    {"id":"child","is_child":true,"has_pin":false,"is_primary":false,"requests_allowed":false,
                     "max_advisory_age":12,"require_advisory_age":true,"max_playback_quality":null,"max_content_rating":"PG",
                     "library_restrictions_enabled":true,"allowed_library_ids":["3",4],"excluded_tags":["violence"]},
                    {"id":"parent","is_primary":true,"has_pin":false,"is_child":false,"subtitle_mode":"auto","quality_preference":"high"}
                ]}),
                CATALOG => json!({"categories":[{"id":"farm"}]}),
                "/user/libraries" => json!({"items":[{"id":"3","sort_order":2},{"id":"4","sort_order":1},{"id":"invalid"}]}),
                _ => panic!("wrong management route"),
            };
            reply(200, data)
        }};
        let profiles = call(&client, json!({"op":"editableProfiles"})).ok().unwrap();
        assert_eq!(profiles["ageSupported"],true);
        assert_eq!(profiles["requireAgeSupported"],true);
        assert_eq!(profiles["profiles"][0]["max_advisory_age"],12);
        assert_eq!(profiles["profiles"][0]["require_advisory_age"],true);
        assert_eq!(profiles["profiles"][0].get("max_playback_quality"),Some(&Value::Null));
        assert!(profiles["profiles"][1].get("max_playback_quality").is_none());
        assert_eq!(profiles["farmAvatarsSupported"], true);
        assert_eq!(profiles["requestsAllowedSupported"], true);
        assert_eq!(profiles["excludedTagsSupported"], true);
        assert_eq!(profiles["profiles"][0]["excludedTags"],json!(["violence"]));
        let rows = &profiles["profiles"];
        assert_eq!(rows[0]["maxContentRating"], "PG");
        assert_eq!(rows[0]["requestsAllowed"], false);
        assert_eq!(rows[0]["libraryRestrictionsEnabled"], true);
        assert_eq!(rows[0]["allowedLibraryIds"], json!([3,4]));
        assert_eq!(rows[1]["requestsAllowed"], true);
        assert_eq!(rows[1]["qualityPreference"], "high");
        assert_eq!(rows[1]["subtitleMode"], "auto");
        assert_eq!(rows[1]["maxContentRating"], Value::Null);
        let catalog = call(&client, json!({"op":"avatarCatalog"})).ok().unwrap();
        assert_eq!(catalog["categories"][0]["id"], "farm");
        let libraries = call(&client, json!({"op":"assignableLibraries"})).ok().unwrap();
        assert_eq!(libraries.as_array().unwrap().len(), 2);
        assert_eq!((&libraries[0]["id"], &libraries[1]["id"]), (&json!(4), &json!(3)));
    }

    #[test]
    fn malformed_access_limits_do_not_silently_open_a_restricted_profile() {
        for fields in [json!({"id":"p","requests_allowed":1}),
                       json!({"id":"p","library_restrictions_enabled":"false"}),
                       json!({"id":"p","allowed_library_ids":["bad"]})] {
            assert!(editable(&fields).is_err());
        }
    }

    #[test]
    fn changes_use_only_the_manager_and_null_clears_a_pin_only_on_edit() {
        let client = Client { server: "https://silo.test", send: &|method, url, headers, body| {
            assert!(headers.contains("Authorization: Bearer account"));
            assert!(headers.contains("X-Profile-Id: parent"));
            assert!(headers.contains("X-Profile-Token: unlocked"));
            assert!(!headers.contains("child"));
            if method == "POST" {
                assert!(url.ends_with("/api/v2/profiles"));
                assert_eq!(serde_json::from_str::<Value>(body).unwrap(), json!({"name":"New","requests_allowed":false}));
                return reply(201, json!({"id":"child"}));
            }
            assert!(url.ends_with("/api/v2/profiles/child%2F%2B1"));
            if method == "PATCH" {
                assert!(headers.contains("Content-Type: application/json"));
                assert_eq!(serde_json::from_str::<Value>(body).unwrap(), json!({"pin":null,"avatar":null}));
                return reply(200, json!({"id":"child"}));
            }
            assert_eq!((method, body), ("DELETE", ""));
            reply(204, Value::Null)
        }};
        let manager = json!({"id":"parent","token":"unlocked"});
        for action in [
            json!({"op":"createProfile","manager":manager,"fields":{"name":"New","requests_allowed":false,"pin":null}}),
            json!({"op":"updateProfile","manager":manager,"id":"child/+1","fields":{"pin":null,"avatar":null}}),
            json!({"op":"deleteProfile","manager":manager,"id":"child/+1"})
        ] {
            assert_eq!(call(&client, action).ok(), Some(Value::Null));
        }
    }

    #[test]
    fn management_errors_keep_codes_without_echoing_server_text() {
        let client = Client { server: "https://silo.test", send: &|_, _, _, _| {
            reply(409, json!({"type":"/problems/conflict","detail":"Profile name taken."}))
        }};
        let op = json!({"op":"updateProfile","manager":{"id":"parent"},"id":"child","fields":{"name":"Taken"}});
        let err = call(&client, op).err().unwrap();
        assert_eq!((err.status, err.path, err.code.as_deref()), (409, ONE, Some("conflict")));
        assert!(!serde_json::to_string(&err).unwrap().contains("Profile name taken."));
        let offline = Client { server: "https://silo.test", send: &|_, _, _, _| panic!("invalid manager or id") };
        for (manager, id) in [("", "child"), ("parent", ".."), ("parent", ""), ("parent", "x\ny")] {
            assert!(call(&offline, json!({"op":"deleteProfile","manager":{"id":manager},"id":id})).is_err());
        }
    }
}
