//! The viewer's libraries and their collection walls. Silo can group a library's
//! own collections and personal ones together. The TV displays them in one grid.
use super::{Access, Client, Failure, Profile, Request, Result};
use serde::Deserialize;
use serde_json::{json, Value};

const LIST: &str = "/user/libraries";
const DISPLAY: &str = "/settings/values/effective";
const DISPLAY_QUERY: &str = "/settings/values/effective?keys=ui.disabled_library_ids&keys=ui.library_order";
const COLLECTIONS: &str = "/library/:id/collections";

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub(super) enum Operation {
    Libraries { access: String, profile: Profile },
    AssignableLibraries { access: String },
    Collections { access: String, profile: Profile, library: u64 },
}

fn library(item: &Value) -> Option<Value> {
    let id = item["id"].as_u64().or_else(|| item["id"].as_str()?.parse().ok())?;
    if id == 0 { return None }
    let kind = item["type"].as_str().or_else(|| item["library_type"].as_str()).unwrap_or_default();
    Some(json!({ "id": id, "type": kind.to_lowercase(), "name": item["name"].as_str().unwrap_or("Library") }))
}

fn collection(item: &Value, personal: bool) -> Option<Value> {
    let id = match &item["id"] {
        Value::String(s) if !s.is_empty() => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => return None,
    };
    let mut card = json!({
        "id": id, "name": item["title"].as_str().unwrap_or("Collection"),
        "kind": if personal { "user_collection" } else { "regular" },
    });
    if let Some(n) = item["item_count"].as_u64() { card["itemCount"] = json!(n); }
    for (field, key) in [("poster_url", "posterUrl"), ("poster_thumbhash", "posterThumbhash")] {
        if let Some(text) = item[field].as_str().filter(|s| !s.is_empty()) { card[key] = json!(text); }
    }
    Some(card)
}

fn collections(tab: &Value) -> Result<Value> {
    if !tab.is_object() { return Err(Failure::invalid(COLLECTIONS)) }
    let mut sections: Vec<_> = tab["groups"].as_array().into_iter().flatten().collect();
    if tab["ungrouped"].is_object() { sections.push(&tab["ungrouped"]); }
    if sections.is_empty() { sections.push(tab); } // Older servers only sent a flat list.
    sections.sort_by_key(|s| s["sort_order"].as_i64().unwrap_or_default());
    let mut cards = Vec::new();
    for (index, section) in sections.into_iter().enumerate() {
        let personal = section["kind"] == "user_collections";
        if let Some(items) = section["collections"].as_array() {
            let name = section["name"].as_str().filter(|s| !s.trim().is_empty())
                .unwrap_or(if personal { "Personal" } else { "Library" });
            for mut card in items.iter().filter_map(|item| collection(item, personal)) {
                if section != tab {
                    card["group"] = json!(name);
                    card["groupIndex"] = json!(index);
                }
                cards.push(card);
            }
        }
    }
    Ok(Value::Array(cards))
}

// Earlier servers stored the array as JSON text. First occurrence wins.
fn library_positions(value: &Value) -> Result<std::collections::HashMap<u64,usize>> {
    let decoded;
    let value = match value {
        Value::Null => return Ok(Default::default()),
        Value::String(raw) => {
            decoded = serde_json::from_str::<Value>(raw).map_err(|_| Failure::invalid(DISPLAY))?;
            &decoded
        }
        value => value,
    };
    let mut ids = std::collections::HashMap::new();
    for (index,id) in value.as_array().ok_or_else(|| Failure::invalid(DISPLAY))?.iter().enumerate() {
        let id = id.as_u64().or_else(|| id.as_str()?.parse().ok())
            .filter(|n| *n > 0).ok_or_else(|| Failure::invalid(DISPLAY))?;
        ids.entry(id).or_insert(index);
    }
    Ok(ids)
}

impl Client<'_> {
    // Both keys are profile-only. Keep the same viewer and PIN context as the
    // list and only narrow or reorder rows already authorised by the server.
    fn display_libraries(&self, rows: &mut Vec<Value>, access: Access<'_>) -> Result<()> {
        let data = match self.json(DISPLAY, DISPLAY_QUERY, Request::Get, access) {
            Err(error) if error.status == 404 => return Ok(()),
            other => other?,
        };
        // A successful yet incomplete answer must not become an unrestricted
        // navigation list. An explicit null is the server's default.
        let items = data["items"].as_array().ok_or_else(|| Failure::invalid(DISPLAY))?;
        let mut hidden = None;
        let mut order = None;
        for item in items {
            match item["key"].as_str() {
                Some("ui.disabled_library_ids") => {
                    if hidden.is_some() { return Err(Failure::invalid(DISPLAY)) }
                    hidden = Some(library_positions(item.get("value").ok_or_else(|| Failure::invalid(DISPLAY))?)?);
                }
                Some("ui.library_order") => order = Some(library_positions(&item["value"])?),
                Some(_) => (),
                None => return Err(Failure::invalid(DISPLAY)),
            }
        }
        let hidden = hidden.ok_or_else(|| Failure::invalid(DISPLAY))?;
        rows.retain(|row| row["id"].as_u64().is_some_and(|id| !hidden.contains_key(&id)));
        if let Some(order) = order {
            rows.sort_by_key(|row| row["id"].as_u64().and_then(|id| order.get(&id).copied()).unwrap_or(usize::MAX));
        }
        Ok(())
    }

    fn libraries(&self, access: Access<'_>) -> Result<Value> {
        let data = self.json(LIST, LIST, Request::Get, access)?;
        let items = match &data["items"] {
            Value::Array(items) => items,
            Value::Null if data.is_object() => return Ok(json!([])),
            _ => return Err(Failure::invalid(LIST)),
        };
        let assignable = matches!(access, Access::Account(_));
        let mut rows: Vec<_> = items.iter().filter_map(|item| {
            let mut row = library(item)?;
            // The navigation bar still needs a fallback for an unnamed library.
            // Playback Options must not present that fallback as the file's origin.
            if !assignable && !item["name"].is_string() { row["unnamed"] = true.into(); }
            if !assignable && item["box_sets_enabled"] == true { row["boxSetsEnabled"] = true.into(); }
            if assignable { row["sortOrder"] = json!(item["sort_order"].as_i64().unwrap_or_default()); }
            Some(row)
        }).collect();
        if assignable { rows.sort_by_key(|row| row["sortOrder"].as_i64()); }
        else if !rows.is_empty() { self.display_libraries(&mut rows,access)?; }
        Ok(Value::Array(rows))
    }

    pub(super) fn library(&self, op: Operation) -> Result<Value> {
        match op {
            Operation::Libraries { access, profile } => self.libraries(Access::Viewer(&access, &profile)),
            Operation::AssignableLibraries { access } => self.libraries(Access::Account(&access)),
            Operation::Collections { access, profile, library } => {
                if library == 0 { return Err(Failure::invalid(COLLECTIONS)) }
                let route = format!("/library/{library}/collections");
                collections(&self.json(COLLECTIONS, &route, Request::Get, Access::Viewer(&access, &profile))?)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::Answer;

    #[test]
    fn both_reads_belong_to_the_selected_profile_including_its_pin_token() {
        let client = Client { server: "https://silo.test/sub", send: &|method, url, heads, body| {
            assert_eq!((method, body), ("GET", ""));
            for h in ["Authorization: Bearer account", "X-Profile-Id: child", "X-Profile-Token: verified"] {
                assert!(heads.lines().any(|s| s == h));
            }
            let data = match url.strip_prefix("https://silo.test/sub/api/v2").unwrap() {
                LIST => json!({"items":[{"id":"7","name":"Film","library_type":"MOVIES","box_sets_enabled":true},{"id":9,"type":"series"},{"id":0},{"id":"bad"}]}),
                DISPLAY_QUERY => json!({"items":[{"key":"ui.disabled_library_ids","value":null}]}),
                "/library/7/collections" => json!({"collections":[{"id":42,"title":"Stories","poster_url":"","item_count":0}]}),
                _ => panic!("unexpected library route"),
            };
            Some(Answer { status: 200, heads: vec![("Content-Type".into(), "application/json".into())], body: data.to_string().into_bytes() })
        }};
        let get = |op| {
            let command = json!({"op":op,"access":"account","profile":{"id":"child","token":"verified"},"library":7});
            let super::super::Operation::Library(request) = serde_json::from_value(command).unwrap() else { panic!("wrong client") };
            client.library(request).ok().unwrap()
        };
        assert_eq!(get("libraries"), json!([{"id":7,"name":"Film","type":"movies","boxSetsEnabled":true},{"id":9,"name":"Library","type":"series","unnamed":true}]));
        assert_eq!(get("collections"), json!([{"id":"42","name":"Stories","kind":"regular","itemCount":0}]));
    }

    #[test]
    fn grouped_collections_keep_their_source_and_stable_order_with_the_loose_cards() {
        let wall = collections(&json!({
            "groups":[
                {"sort_order":4, "name":"Themes", "collections":[{"id":"late"}]},
                {"sort_order":1, "kind":"user_collections", "collections":[{"id":9,"poster_url":"/poster","poster_thumbhash":"hash"}]},
                {"sort_order":0, "collections":[]}
            ],
            "ungrouped":{"sort_order":1,"collections":[{"id":"loose"}]},
            "collections":[{"id":"duplicate"}]
        })).ok().unwrap();
        assert_eq!(wall, json!([
            {"group":"Personal","groupIndex":1,"id":"9","name":"Collection","posterUrl":"/poster","posterThumbhash":"hash","kind":"user_collection"},
            {"group":"Library","groupIndex":2,"id":"loose","name":"Collection","kind":"regular"},
            {"group":"Themes","groupIndex":3,"id":"late","name":"Collection","kind":"regular"}
        ]));
    }

    #[test]
    fn viewer_libraries_hide_before_ranking_without_changing_assignments() {
        let profile = Profile { id:"one".into(), token:Some("pin".into()) };
        for (hidden,order,expected) in [
            (json!([1]),json!([3,99,3,1]),vec![3,2]),
            (json!("[3]"),json!("[3,99]"),vec![1,2]),
            (json!([1,2,3]),Value::Null,vec![]),
            (Value::Null,json!([3,99]),vec![3,1,2]),
        ] {
            let client = Client { server:"https://silo.test", send:&|method,url,headers,_| {
                assert_eq!(method,"GET");
                let data = match url.strip_prefix("https://silo.test/api/v2").unwrap() {
                    LIST => json!({"items":[{"id":1},{"id":2},{"id":3}]}),
                    "/settings/values/effective?keys=ui.disabled_library_ids&keys=ui.library_order" => {
                        assert!(headers.lines().any(|h| h=="X-Profile-Id: one"));
                        assert!(headers.lines().any(|h| h=="X-Profile-Token: pin"));
                        json!({"items":[{"key":"ui.library_order","value":order},
                            {"key":"ui.disabled_library_ids","value":hidden}]})
                    }
                    _ => panic!("unexpected library read"),
                };
                Some(Answer { status:200, heads:vec![("Content-Type".into(),"application/json".into())],
                    body:data.to_string().into_bytes() })
            }};
            let ids = |scope| client.libraries(scope).ok().unwrap().as_array().unwrap().iter()
                .map(|r| r["id"].as_u64().unwrap()).collect::<Vec<_>>();
            assert_eq!(ids(Access::Viewer("account",&profile)),expected);
            assert_eq!(ids(Access::Account("account")),vec![1,2,3]);
        }
    }

    #[test]
    fn incomplete_display_settings_never_make_a_hidden_library_the_default() {
        let profile = Profile { id:"one".into(), token:None };
        for bad in [json!({}), json!({"items":null}), json!({"items":[]}),
            json!({"items":[{"key":"ui.disabled_library_ids","value":""}]}),
            json!({"items":[{"key":"ui.disabled_library_ids"}]}),
            json!({"items":[{"key":"ui.library_order","value":[1]}]}),
            json!({"items":[{"key":"ui.disabled_library_ids","value":[1]},
                {"key":"ui.disabled_library_ids","value":[]}]})] {
            let first = std::cell::Cell::new(true);
            let client = Client { server:"https://silo.test", send:&|_,url,_,_| {
                let data = if url.ends_with(LIST) { json!({"items":[{"id":1},{"id":2}]}) }
                    else if first.replace(false) { bad.clone() }
                    else { json!({"items":[{"key":"ui.disabled_library_ids","value":[1]}]}) };
                Some(Answer { status:200, heads:vec![("Content-Type".into(),"application/json".into())],
                    body:data.to_string().into_bytes() })
            }};
            assert!(client.libraries(Access::Viewer("account",&profile)).is_err());
            assert_eq!(client.libraries(Access::Viewer("account",&profile)).ok().unwrap()[0]["id"],2);
        }
    }

    #[test]
    fn viewer_preferences_retry_on_failure_and_allow_a_legacy_server_without_settings() {
        let profile = Profile { id:"one".into(), token:None };
        for status in [503,403,404] {
            let client = Client { server:"https://silo.test", send:&|_,url,_,_| {
                let list = url.ends_with(LIST);
                Some(Answer { status:if list { 200 } else { status },
                    heads:vec![("Content-Type".into(),"application/json".into())],
                    body:json!({"items":[{"id":2}]}).to_string().into_bytes() })
            }};
            let result = client.libraries(Access::Viewer("account",&profile));
            if status == 404 { assert_eq!(result.ok().unwrap()[0]["id"],2); }
            else { assert_eq!(result.err().unwrap().status,status); }
        }
    }

    #[test]
    fn a_missing_or_invalid_profile_never_falls_back_to_the_account() {
        let client = Client { server: "https://silo.test", send: &|_, _, _, _| panic!("unscoped read") };
        for (id, token) in [("", None), ("bad\nid", None), ("child", Some("x\ny"))] {
            let profile = Profile { id: id.into(), token: token.map(String::from) };
            assert!(client.library(Operation::Libraries { access: "account".into(), profile }).is_err());
        }
    }
}
