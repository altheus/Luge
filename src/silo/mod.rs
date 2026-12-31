//! Silo's v2 JSON requests. They share the HTTP workers and their connections with
//! pictures and the remaining web APIs. No address, headers or response text in logs.
//! Starting and following a film, in Silo's playback protocol 3 (the server's docs/playback-api.md). Nothing here waits or
//! asks by itself: `play.rs` is told what happened and what time it is, and says what to do. `core.rs` does it.
//! What the server sends is read as it is (`Value`): a field that is missing or new is no fault.
mod rooms;
pub(crate) use desk::name as room_uuid;
mod control;
mod live;
mod desk;
mod devices;
mod order;
pub(crate) use order::catalog_caption_supported;
mod parts;
mod phone;
mod pick;
pub(crate) use pick::{fallback_sound, file_rate, needs_audio_preference, saved_sound, valid_signature};
mod plan;
mod transcode;
mod play;
#[cfg(test)]
mod tests;
pub use desk::{Out, LEFT};
pub use play::{Films, Kept};
#[cfg(feature = "player")]
pub(crate) use play::picture::version as automatic_version;
mod catalog;
mod household;
mod library;
mod manage;
mod allowances;
mod people;
mod personal;
mod signin;
mod signout;
mod title;

use crate::http;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

type Result<T> = std::result::Result<T, Failure>;

// These fields become HTTP headers in both this client and the remaining web APIs.
pub(crate) fn token(s: &str) -> bool { !s.is_empty() && s.bytes().all(|b| b.is_ascii_graphic()) }

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Failure {
    path: &'static str,
    status: u16,
    network: bool,
    code: Option<String>,
    message: Option<&'static str>,
    retry_after_seconds: Option<u32>,
}

impl Failure {
    fn invalid(path: &'static str) -> Self {
        Self { path, status: 0, network: false, code: None, message: None, retry_after_seconds: None }
    }

    fn refused(path: &'static str, answer: &http::Answer) -> Self {
        let status = answer.status;
        let problem: Value = serde_json::from_slice(&answer.body).unwrap_or_default();
        let code = problem["type"].as_str().filter(|s| *s != "about:blank").and_then(|s| s.rsplit(['/', '#']).next())
            .or_else(|| problem["code"].as_str()).or_else(|| problem["error"]["code"].as_str());
        let retry = answer.heads.iter().find(|(k, _)| k.eq_ignore_ascii_case("retry-after")).and_then(|(_, v)| v.parse().ok());
        Self {
            status,
            code: code.map(str::to_owned),
            retry_after_seconds: retry,
            ..Self::invalid(path)
        }
    }
}

type SendRequest<'a> = &'a dyn Fn(&str, &str, &str, &str) -> Option<http::Answer>;
struct Client<'a> {
    server: &'a str,
    send: SendRequest<'a>,
}

fn valid_id(id: &str) -> bool {
    !id.trim().is_empty() && !matches!(id, "." | "..") && !id.chars().any(char::is_control)
}

fn segment(path: &'static str, id: &str) -> Result<String> {
    if !valid_id(id) { return Err(Failure::invalid(path)) }
    Ok(encoded(id))
}

pub(crate) fn encoded(id: &str) -> String {
    use std::fmt::Write;
    let mut part = String::new();
    for b in id.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { part.push(b as char) }
        else { write!(part, "%{b:02X}").unwrap() }
    }
    part
}

enum Request {
    Get,
    Watch(String),
    Post(Value),
    Create(Value),
    Patch(Value),
    Delete,
    Put,
    PutJson(Value),
    PostEmpty,
}

#[derive(Deserialize)]
struct Profile {
    id: String,
    token: Option<String>,
}

#[derive(Clone, Copy)]
enum Access<'a> {
    Public,
    Account(&'a str),
    Viewer(&'a str, &'a Profile),
}

impl Client<'_> {
    fn request(&self, path: &'static str, request: Request) -> Result<Value> {
        self.json(path, path, request, Access::Public)
    }

    // Keep dynamic route arguments out of diagnostics. Selecting a profile only
    // needs the account. Browsing its library also needs that viewer's identity.
    fn json(&self, path: &'static str, route: &str, request: Request, scope: Access<'_>) -> Result<Value> {
        let url = format!("{}/api/v2{route}", self.server);
        let created = matches!(request, Request::Create(_));
        let empty = matches!(request, Request::PostEmpty | Request::Put | Request::PutJson(_) | Request::Delete);
        let mut heads = String::from("Accept: application/json");
        let (method, body) = match request {
            Request::Post(data) | Request::Create(data) => {
                heads.push_str("\nContent-Type: application/json");
                ("POST", data.to_string())
            }
            Request::Get => ("GET", String::new()),
            Request::Watch(device) => {
                if !token(&device) { return Err(Failure::invalid(path)) }
                heads.push_str("\nX-Silo-Device-Id: ");
                heads.push_str(&device);
                ("GET", String::new())
            }
            Request::PutJson(data) => {
                heads.push_str("\nContent-Type: application/json");
                ("PUT", data.to_string())
            }
            Request::Patch(data) => {
                heads.push_str("\nContent-Type: application/json");
                ("PATCH", data.to_string())
            }
            Request::Delete => ("DELETE", String::new()),
            Request::Put => ("PUT", String::new()),
            Request::PostEmpty => ("POST", String::new()),
        };
        if let Access::Account(access) | Access::Viewer(access, _) = scope {
            if !token(access) { return Err(Failure::invalid(path)) }
            heads.push_str("\nAuthorization: Bearer ");
            heads.push_str(access);
        }
        if let Access::Viewer(_, profile) = scope {
            if profile.id.trim().is_empty() || profile.id.chars().any(char::is_control) { return Err(Failure::invalid(path)) }
            heads.push_str("\nX-Profile-Id: ");
            heads.push_str(&profile.id);
            if let Some(pin) = profile.token.as_deref() {
                if !token(pin) { return Err(Failure::invalid(path)) }
                heads.push_str("\nX-Profile-Token: ");
                heads.push_str(pin);
            }
        }
        let answer = (self.send)(method, &url, &heads, &body).ok_or_else(|| Failure { network: true, ..Failure::invalid(path) })?;
        // An accepted but unfinished audio change cannot release Play.
        if !(200..300).contains(&answer.status) || (created && answer.status != 201)
            || (path == title::AUDIO && answer.status != 204) {
            return Err(Failure::refused(path, &answer))
        }
        if empty { return Ok(Value::Null) }
        if !matches!(scope, Access::Public) && !answer.heads.iter().any(|(key, value)| {
            key.eq_ignore_ascii_case("content-type") && value.split(';').next().is_some_and(|s| s.trim().eq_ignore_ascii_case("application/json"))
        }) {
            return Err(Failure { code: Some("not_json".into()), ..Failure::invalid(path) })
        }
        serde_json::from_slice(&answer.body).map_err(|_| Failure::invalid(path))
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Operation {
    SignIn(signin::Command),
    Household(household::Operation),
    Library(library::Operation),
    Manage(manage::Operation),
    Allowance(allowances::Operation),
    Personal(personal::Operation),
    People(people::Operation),
    Catalog(catalog::Operation),
    Title(title::Operation),
    Device(devices::wire::Operation),
}

/// The small engine sends typed operations. Replies cross as data, never as executable code.
pub fn run(server: &str, command: &str) -> String {
    let client = Client { server: server.trim().trim_end_matches('/'), send: &http::ask };
    let result = serde_json::from_str(command).map_err(|_| Failure::invalid("/auth"))
        .and_then(|operation| match operation {
            Operation::SignIn(op) => client.identify(op, time::OffsetDateTime::now_utc().unix_timestamp()),
            Operation::Household(op) => client.household(op),
            Operation::Library(op) => client.library(op),
            Operation::Manage(op) => client.manage(op),
            Operation::Allowance(op) => client.profile_allowance(op),
            Operation::Personal(op) => client.personal(op),
            Operation::People(op) => client.people(op),
            Operation::Catalog(op) => client.catalog(op),
            Operation::Title(op) => client.title(op),
            Operation::Device(op) => client.device_call(op),
        });
    match result {
        Ok(value) => json!({ "ok": value }),
        Err(error) => json!({ "error": error }),
    }.to_string()
}

fn text(v: &Value) -> &str { v.as_str().unwrap_or("").trim() }
fn low(v: &Value) -> String { text(v).to_lowercase() }
/// A number, also one written as text.
fn num(v: &Value) -> Option<f64> { v.as_f64().or_else(|| text(v).parse().ok()).filter(|n| n.is_finite()) }
fn list(v: &Value) -> &[Value] { v.as_array().map_or(&[], Vec::as_slice) }
fn yes(v: &Value) -> bool { v == &Value::Bool(true) }
/// An id is text in version 2 of the server's API and was a number before. Empty: none.
fn id(v: &Value) -> String { if v.is_number() { v.to_string() } else { text(v).into() } }
/// Silo's own number of a track, else its place.
pub(crate) fn index(track: &Value, place: usize) -> i64 { num(&track["index"]).map_or(place as i64, |n| n as i64) }
/// The sound with Silo's number `at`.
fn sound(file: &Value, at: i64) -> Option<&Value> { list(&file["audio_tracks"]).iter().enumerate().find(|(n, t)| index(t, *n) == at).map(|(_, t)| t) }

/// Page queries about a title's files use the same answers as the player.
pub fn asked(what: &str, with: &str) -> String {
    let with: Value = serde_json::from_str(with).unwrap_or_default();
    let cap = num(&with["cap"]).map_or(2160, |n| n as u32);
    match what {
        "editions" => pick::editions(&with["watch"]).iter().map(|e| json!({
            "id": e.id, "label": e.label, "files": e.files.iter().map(|f| id(&f["file_id"])).collect::<Vec<_>>(), "all": e.all, "auto": e.auto(cap).map(|f| id(&f["file_id"])), "ordered": e.ordered,
        })).collect::<Value>(),
        "start" => parts::title_start(&with),
        "version" => pick::version(&with["watch"], &with["choices"], cap).map_or(Value::Null, |f| id(&f["file_id"]).into()),
        "subtitle" => pick::subtitle(list(&with["tracks"]), &with["for"]).map_or(Value::Null, Value::from),
        _ => Value::Null,
    }.to_string()
}
