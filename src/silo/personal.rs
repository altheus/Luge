//! Personal-list membership and the three actions on a title. New servers
//! distinguish a missing entry (200, false) from a title the viewer cannot see.
use super::{Access, Client, Failure, Profile, Request, Result, segment};
use serde::Deserialize;
use serde_json::{json, Value};

const CAPABILITY: &str = "/capabilities/personal-lists";
const NOT_INTERESTED: &str = "/capabilities/not-interested";
const WATCHED: &str = "/watched/:id";

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "kebab-case")]
pub(super) enum List { Favorites, Watchlist, NotInterested }

impl List {
    fn path(self) -> &'static str {
        match self {
            List::Favorites => "/favorites/:id",
            List::Watchlist => "/watchlist/:id",
            List::NotInterested => "/not-interested/:id",
        }
    }
    fn route(self, id: &str) -> Result<String> {
        Ok(self.path().replace(":id", &segment(self.path(), id)?))
    }
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub(super) enum Operation {
    PersonalLists { access: String, profile: Profile },
    NotInterestedCapability { access: String, profile: Profile },
    Membership { access: String, profile: Profile, list: List, id: String, modern: bool },
    SetMembership { access: String, profile: Profile, list: List, id: String, enabled: bool },
    SetWatched { access: String, profile: Profile, id: String, enabled: bool },
}

impl Client<'_> {
    pub(super) fn personal(&self, op: Operation) -> Result<Value> {
        use Operation::*;
        match op {
            PersonalLists { access, profile } => {
                match self.json(CAPABILITY, CAPABILITY, Request::Get, Access::Viewer(&access, &profile)) {
                    Ok(data) => Ok(json!(data["membership_supported"] == true)),
                    Err(err) if err.status == 404 => Ok(json!(false)),
                    Err(err) => Err(err),
                }
            }
            NotInterestedCapability { access, profile } => {
                match self.json(NOT_INTERESTED, NOT_INTERESTED, Request::Get, Access::Viewer(&access, &profile)) {
                    Ok(data) => Ok(json!(data["state"] == "available"
                        && matches!(data["allowed"], Value::Null | Value::Bool(true)))),
                    Err(err) if matches!(err.status, 403 | 404) => Ok(json!(false)),
                    Err(err) => Err(err),
                }
            }
            Membership { access, profile, list, id, modern } => {
                if matches!(list, List::NotInterested) { return Err(Failure::invalid(list.path())) }
                let mut route = list.route(&id)?;
                if modern { route.push_str("/membership"); }
                match self.json(list.path(), &route, Request::Get, Access::Viewer(&access, &profile)) {
                    Ok(data) if modern => {
                        if data["item_id"].as_str() != Some(id.as_str()) { return Err(Failure::invalid(list.path())) }
                        data["is_member"].as_bool().map(Value::Bool).ok_or_else(|| Failure::invalid(list.path()))
                    }
                    Ok(_) => Ok(json!(true)),
                    Err(err) if !modern && err.status == 404 => Ok(json!(false)),
                    Err(err) => Err(err),
                }
            }
            SetMembership { access, profile, list, id, enabled } => {
                if matches!(list, List::NotInterested) { return Err(Failure::invalid(list.path())) }
                let method = if enabled { Request::Put } else { Request::Delete };
                self.json(list.path(), &list.route(&id)?, method, Access::Viewer(&access, &profile))
            }
            SetWatched { access, profile, id, enabled } => {
                let route = format!("/watched/{}", segment(WATCHED, &id)?);
                let method = if enabled { Request::PostEmpty } else { Request::Delete };
                self.json(WATCHED, &route, method, Access::Viewer(&access, &profile))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::Answer;

    fn run(status: u16, reply: Value, op: &str, list: &str, enabled: bool, modern: bool, method: &str, path: &str) -> Result<Value> {
        let client = Client { server: "https://silo.test/prefix", send: &|how, url, headers, body| {
            assert_eq!(url, format!("https://silo.test/prefix/api/v2{path}"));
            assert_eq!((how, body), (method, ""));
            for expected in ["Authorization: Bearer account", "X-Profile-Id: p3", "X-Profile-Token: verified"] {
                assert!(headers.lines().any(|header| header == expected));
            }
            let heads = vec![("Content-Type".into(), "application/json".into())];
            let body = if status == 204 { vec![] } else { reply.to_string().into_bytes() };
            Some(Answer { status, heads, body })
        }};
        let input = json!({"op":op,"access":"account","profile":{"id":"p3","token":"verified"},
                           "list":list,"enabled":enabled,"modern":modern,"id":"movie:a/b+c"});
        let super::super::Operation::Personal(action) = serde_json::from_value(input).unwrap() else { panic!("wrong client") };
        client.personal(action)
    }

    #[test]
    fn old_servers_use_entry_reads_but_authentication_errors_are_never_absence() {
        let can = |status, data| run(status, data, "personalLists", "", false, false, "GET", CAPABILITY);
        assert_eq!(can(200, json!({"membership_supported":true})).ok(), Some(json!(true)));
        assert_eq!(can(200, json!({})).ok(), Some(json!(false)));
        assert_eq!(can(404, json!({})).ok(), Some(json!(false)));
        assert_eq!(can(401, json!({})).err().unwrap().status, 401);
        let entry = |status| run(status, json!({}), "membership", "watchlist", false, false, "GET", "/watchlist/movie%3Aa%2Fb%2Bc");
        assert_eq!(entry(200).ok(), Some(json!(true)));
        assert_eq!(entry(404).ok(), Some(json!(false)));
        assert_eq!(entry(403).err().unwrap().status, 403);
    }

    #[test]
    fn a_modern_read_needs_the_requested_item_and_an_explicit_answer() {
        let get = |status, data| run(status, data, "membership", "favorites", false, true, "GET", "/favorites/movie%3Aa%2Fb%2Bc/membership");
        for member in [false, true] {
            assert_eq!(get(200, json!({"item_id":"movie:a/b+c","is_member":member})).ok(), Some(json!(member)));
        }
        assert!(get(200, json!({"item_id":"another","is_member":true})).is_err());
        assert!(get(200, json!({"item_id":"movie:a/b+c"})).is_err());
        assert_eq!(get(404, json!({})).err().unwrap().status, 404);
    }

    #[test]
    fn only_watched_uses_post_and_all_six_changes_accept_no_content() {
        for list in ["watchlist", "favorites", "watched"] {
            let path = format!("/{list}/movie%3Aa%2Fb%2Bc");
            let (op, add) = if list == "watched" { ("setWatched", "POST") } else { ("setMembership", "PUT") };
            for (enabled, method) in [(true, add), (false, "DELETE")] {
                assert_eq!(run(204, Value::Null, op, list, enabled, false, method, &path).ok(), Some(Value::Null));
                assert_eq!(run(403, json!({}), op, list, enabled, false, method, &path).err().unwrap().status, 403);
            }
        }
    }
}
