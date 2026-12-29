//! Build requests from typed options. No caller-supplied header can replace
//! a server, installation, account, profile proof or device family.
use super::{error::header, Error, Result};
use crate::{http::Answer, runtime::transport::Work};
use serde_json::{json, Value};

pub(crate) fn root(input: &str) -> Result<String> {
    let bad = Error::Plain("Invalid server address.");
    let input = input.trim().trim_end_matches('/');
    if input.contains(['?', '#', '@', '\\']) || input.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(bad)
    }
    let Some((scheme, rest)) = input.split_once("://") else { return Err(bad) };
    let scheme = scheme.to_ascii_lowercase();
    if !matches!(scheme.as_str(), "http" | "https") { return Err(bad) }
    let host = rest.split('/').next().unwrap_or_default();
    let port = if let Some(ip) = host.strip_prefix('[') {
        let Some((address, tail)) = ip.split_once(']') else { return Err(bad) };
        if address.parse::<std::net::Ipv6Addr>().is_err() { return Err(bad) }
        if tail.is_empty() { None } else {
            let Some(port) = tail.strip_prefix(':') else { return Err(bad) };
            Some(port)
        }
    } else {
        let (name, port) = host.split_once(':').map_or((host, None), |(n, p)| (n, Some(p)));
        if name.is_empty() || name.contains(['[', ']', '%']) { return Err(bad) }
        port
    };
    if port.is_some_and(|p| !p.bytes().all(|b| b.is_ascii_digit()) || p.parse::<u16>().is_err()) {
        return Err(bad)
    }
    Ok(format!("{scheme}://{rest}"))
}

fn url(server: &str, path: &str) -> Result<String> {
    let route = path.split('?').next().unwrap_or_default();
    let traversal = route.split('/').any(|p| {
        if p.len() > 6 { return false }
        matches!(p.to_ascii_lowercase().replace("%2e", ".").as_str(), "." | "..")
    });
    if !route.starts_with('/') || route.starts_with("//") || route.len() <= 1 ||
        path.contains(['#', '\\']) || path.chars().any(|c| c.is_control() || c.is_whitespace()) || traversal {
        return Err(Error::Plain("Invalid Silo operation."))
    }
    Ok(format!("{}/api/v2{path}", root(server)?))
}

pub(crate) struct Request {
    pub method: &'static str,
    pub path: String,
    pub body: Option<String>,
    pub tv: bool,
    pub device: bool,
    pub replay_after_refresh: bool,
    pub room_token: Option<String>,
    pub if_match: Option<String>,
}

impl Request {
    pub fn get(path: impl Into<String>) -> Self {
        Self { method: "GET", path: path.into(), body: None, tv: false, device: false, replay_after_refresh: true, room_token: None, if_match: None }
    }

    pub fn write(method: &'static str, path: impl Into<String>, data: Option<&Value>) -> Self {
        Self { method, body: data.map(Value::to_string), ..Self::get(path) }
    }

    /// Use the exact strong validator observed for this version of the row.
    pub fn if_match(mut self, tag: &str) -> Self {
        self.if_match = Some(tag.to_owned());
        self
    }

    pub fn without_replay(mut self) -> Self {
        self.replay_after_refresh = false;
        self
    }

    pub fn television(mut self) -> Self {
        self.tv = true;
        self.device = true;
        self
    }

    pub fn needs_device(&self) -> bool { self.device || self.path.starts_with("/playback/") }

    pub(super) fn work(&self, session: &Value, bearer: &str, device_id: &str) -> Result<Work> {
        let url = url(session["serverUrl"].as_str().ok_or(Error::Changed)?, &self.path)?;
        let mut heads = String::from("accept: application/json");
        let mut append = |key: &str, value: &str| -> Result<()> {
            if value.chars().any(char::is_control) { return Err(Error::Changed) }
            heads.push('\n');
            heads.push_str(key);
            heads.push_str(": ");
            heads.push_str(value);
            Ok(())
        };
        if !bearer.is_empty() { append("authorization", &format!("Bearer {bearer}"))? }
        if let Some(id) = session["profileId"].as_str().filter(|id| !id.is_empty()) {
            append("x-profile-id", id)?;
            if let Some(proof) = session["profileToken"].as_str().filter(|s| !s.is_empty()) {
                append("x-profile-token", proof)?;
            }
        }
        if self.body.is_some() || self.path.starts_with("/playback/") {
            append("content-type", "application/json")?;
        }
        if let Some(proof) = &self.room_token {
            if !self.path.starts_with("/watch-together/rooms/") || bearer.is_empty() || self.replay_after_refresh
                || session["temporary"] == true || session["profileIsChild"] != false
                || !crate::silo::token(proof) || proof.len() > 4096
                || !session["profileId"].as_str().is_some_and(crate::silo::token) { return Err(Error::Changed) }
            append("x-room-token", proof)?;
        }
        if let Some(tag) = &self.if_match {
            // Only a single quoted, opaque ASCII tag. A wildcard would
            // discard the version check, and a list could match another read.
            let opaque = tag.strip_prefix('"').and_then(|s| s.strip_suffix('"'));
            if self.method != "PUT" || !opaque.is_some_and(|s| !s.is_empty()
                && s.bytes().all(|b| b.is_ascii_graphic() && b != b'"')) {
                return Err(Error::Plain("Invalid version tag."));
            }
            append("if-match", tag)?;
        }
        if self.tv { append("x-silo-client-family", "tv")? }
        if self.needs_device() {
            if device_id.is_empty() { return Err(Error::Changed) }
            append("x-silo-device-id", device_id)?;
        }
        let method = if self.path.starts_with("/playback/bandwidth-probe?") && self.method == "GET" {
            "COUNT"
        } else { self.method };
        Ok(Work::Fetch { method, url, heads, body: self.body.clone().unwrap_or_default() })
    }

    pub(crate) fn stop(&self) -> bool {
        self.method == "DELETE" &&
        self.path.strip_prefix("/playback/").is_some_and(|v| !v.is_empty() && !v.contains(['/', '?', '#'])) &&
        self.body.as_deref().and_then(|b| serde_json::from_str::<Value>(b).ok())
            .is_some_and(|v| v["stop_id"].as_str().is_some_and(|s| !s.is_empty()))
    }

    /// The new viewer can never receive the retired viewer's media path or response headers.
    pub(super) fn cleanup(&self, answer: &Answer) -> Option<Answer> {
        if self.method != "POST" || self.path != "/playback/start" || !(200..300).contains(&answer.status) {
            return None;
        }
        let data: Value = serde_json::from_slice(&answer.body).ok()?;
        let id = &data["playback_plan"]["session_id"];
        if data["outcome"] != "playable" || !(id.is_string() || id.is_number()) { return None }
        let body = json!({"outcome":"playable","playback_plan":{"session_id":id}});
        Some(Answer { status: answer.status, heads: vec![], body: body.to_string().into_bytes() })
    }

    pub fn json(&self, answer: &Answer) -> Result<Value> {
        if !(200..300).contains(&answer.status) { return Err(Error::http(answer)) }
        if answer.status == 204 || (answer.body.is_empty() && self.method != "GET") { return Ok(Value::Null) }
        if header(answer, "content-type").and_then(|s| s.split(';').next())
            .is_some_and(|s| s.trim().eq_ignore_ascii_case("application/json")) {
            return serde_json::from_slice(&answer.body).map_err(|_| Error::invalid());
        }
        Err(Error::invalid())
    }
}
