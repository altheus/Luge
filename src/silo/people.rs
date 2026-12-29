//! People belong to the viewer's visible video libraries. Use the same profile
//! and PIN token as a title read, even when search is started by voice.
use super::{Access, Client, Failure, Profile, Request, Result, encoded, segment};
use serde::Deserialize;
use serde_json::{json, Value};

const PEOPLE: &str = "/catalog/people";
const PERSON: &str = "/catalog/people/:id";

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub(super) enum Operation {
    SearchPeople { access: String, profile: Profile, query: String, scope: Option<String> },
    Person { access: String, profile: Profile, id: String },
}

fn person(item: &Value, full: bool) -> Option<Value> {
    let id = match &item["id"] {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => return None,
    };
    if !super::valid_id(&id) { return None }
    let name = item["name"].as_str()?.trim();
    if name.is_empty() { return None }
    let mut result = json!({"id": id, "name": name});
    if let Some(photo) = item["photo_url"].as_str().filter(|s| !s.is_empty()) {
        result["photoUrl"] = json!(photo);
    }
    if full {
        for (api, key) in [("bio", "bio"), ("birth_date", "birthDate"), ("death_date", "deathDate"), ("birthplace", "birthplace")] {
            if let Some(s) = item[api].as_str() { result[key] = json!(s); }
        }
    }
    Some(result)
}

impl Client<'_> {
    pub(super) fn people(&self, op: Operation) -> Result<Value> {
        match op {
            Operation::SearchPeople { access, profile, query, scope } => {
                let query = query.trim();
                if query.is_empty() { return Ok(json!([])) }
                let suffix = match scope.as_deref() {
                    Some("video_with_episodes") => "&media_scope=video_with_episodes",
                    Some("video") => "&media_scope=video",
                    _ => "",
                };
                let url = format!("{PEOPLE}?q={}&limit=20{suffix}", encoded(query));
                let data = self.json(PEOPLE, &url, Request::Get, Access::Viewer(&access, &profile))?;
                let hits = data["items"].as_array().ok_or_else(|| Failure::invalid(PEOPLE))?;
                let mut seen = std::collections::HashSet::new();
                Ok(Value::Array(hits.iter().filter_map(|hit| person(hit, false))
                    .filter(|hit| seen.insert(hit["id"].as_str().unwrap_or_default().to_owned())).take(20).collect()))
            }
            Operation::Person { access, profile, id } => {
                let url = format!("{PEOPLE}/{}", segment(PERSON, &id)?);
                let data = self.json(PERSON, &url, Request::Get, Access::Viewer(&access, &profile))?;
                person(&data, true).ok_or_else(|| Failure::invalid(PERSON))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::Answer;

    fn read(command: Value, path: &str, status: u16, reply: Value) -> Result<Value> {
        let client = Client { server: "https://silo.test/root", send: &|method, url, headers, body| {
            assert_eq!(url, format!("https://silo.test/root/api/v2{path}"));
            assert_eq!((method, body), ("GET", ""));
            for expected in ["Authorization: Bearer account", "X-Profile-Id: p3", "X-Profile-Token: verified"] {
                assert!(headers.lines().any(|header| header == expected));
            }
            Some(Answer { status, heads: vec![("Content-Type".into(), "application/json".into())], body: reply.to_string().into_bytes() })
        }};
        let mut input = json!({"access":"account","profile":{"id":"p3","token":"verified"}});
        input.as_object_mut().unwrap().extend(command.as_object().unwrap().clone());
        let super::super::Operation::People(op) = serde_json::from_value(input).unwrap() else { panic!("wrong client") };
        client.people(op)
    }

    #[test]
    fn search_keeps_rank_and_signed_photos_but_only_sends_usable_cards() {
        for (scope,suffix) in [(Value::Null,""),(json!("video"),"&media_scope=video")] {
            let path = format!("/catalog/people?q=a&limit=20{suffix}");
            assert_eq!(read(json!({"op":"searchPeople","query":"a","scope":scope}),&path,200,json!({"items":[]})).ok(),Some(json!([])));
        }
        let op = json!({"op":"searchPeople","query":" Léa + A&B ","scope":"video_with_episodes"});
        let path = "/catalog/people?q=L%C3%A9a%20%2B%20A%26B&limit=20&media_scope=video_with_episodes";
        let result = read(op.clone(), path, 200, json!({"items":[
            {"id":7, "name":"Léa", "photo_url":"/image?test=1", "bio":"Detail only"},
            {"id":"7","name":"Repeated"}, {"id":"", "name":"No link"}, {"id":8}, {"id":"p:9", "name":"Another"}
        ]})).ok();
        assert_eq!(result, Some(json!([{"id":"7","name":"Léa","photoUrl":"/image?test=1"}, {"id":"p:9","name":"Another"}])));
        assert_eq!(read(op, path, 403, json!({})).err().unwrap().status, 403);
        assert_eq!(read(json!({"op":"searchPeople","query":"  "}), "must not send", 200, json!({})).ok(), Some(json!([])));
    }

    #[test]
    fn a_persons_page_uses_one_path_segment_and_keeps_their_details() {
        let op = json!({"op":"person","id":"p:9/a"});
        let path = "/catalog/people/p%3A9%2Fa";
        let got = read(op.clone(), path, 200, json!({"id":"p:9/a","name":"Pat","bio":"Bio","birth_date":"1980-04-04","death_date":null})).ok();
        assert_eq!(got, Some(json!({"id":"p:9/a","name":"Pat","bio":"Bio","birthDate":"1980-04-04"})));
        assert_eq!(read(op, path, 401, json!({})).err().unwrap().status, 401);
        assert!(read(json!({"op":"person","id":".."}), "must not send", 200, json!({})).is_err());
    }
}
