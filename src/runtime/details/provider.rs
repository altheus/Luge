//! Silo owns provider access. Only the download action sends a selected result back.
use crate::runtime::{
    client::{self, Client, Error, Request, Session},
    prefs::language::{language_name, server_language_tag},
};
use serde::Deserialize;
use serde_json::{json, Number};

pub(super) mod alignment;
pub(super) mod stored;
#[cfg(test)]
mod tests;

#[derive(Deserialize)]
struct Status {
    revision: String,
    schema_version: u32,
    state: String,
    allowed: bool,
    enabled: bool,
    providers: Vec<String>,
}

fn valid_provider(name: &str) -> bool {
    !name.trim().is_empty() && name.chars().count() <= 128 && !name.chars().any(char::is_control)
}

pub(super) async fn available(client: &Client, who: &Session) -> client::Result<bool> {
    let data = client.get(who, "/subtitles/providers/status").await?;
    let status: Status = serde_json::from_value(data).map_err(|_| Error::invalid())?;
    if status.schema_version != 1 || status.revision.trim().is_empty()
        || !status.providers.iter().all(|name| valid_provider(name))
    {
        return Err(Error::invalid());
    }
    match status.state.as_str() {
        "available" if status.enabled && !status.providers.is_empty() => Ok(status.allowed),
        "disabled" | "not_configured" | "unsupported" if !status.enabled && !status.allowed => Ok(false),
        _ => Err(Error::invalid()),
    }
}

#[derive(Deserialize)]
struct SearchReply {
    results: Vec<Row>,
    warnings: Vec<String>,
}

#[derive(Clone, Deserialize)]
struct Row {
    id: String,
    provider: String,
    language: String,
    release_name: String,
    format: String,
    score: Number,
    hearing_impaired: bool,
}

pub(super) struct Results {
    pub(super) items: Vec<Hit>,
    pub(super) warnings: bool,
}

// Keep the opaque provider ID and original metadata out of UI text and Debug.
#[derive(Clone)]
pub(super) struct Hit {
    who: Session,
    file: String,
    row: Row,
}

fn display(value: &str, limit: usize, fallback: &str) -> String {
    // Whitespace can conceal a separator and invisible characters can
    // split a sensitive word. Inspect the complete normalized text first.
    let clean: String = value.chars().filter(|c| (c.is_whitespace() || !c.is_control())
        && !matches!(*c, '\u{00ad}' | '\u{061c}' | '\u{200b}'..='\u{200f}' |
            '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')).collect();
    let text = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.is_empty() || text.contains(['/', '\\', '?', '=', '@', ':', '#'])
        || text.to_ascii_lowercase().contains("bearer ") {
        return fallback.into();
    }
    text.chars().take(limit).collect()
}

impl Hit {
    pub(super) fn label(&self) -> String {
        display(&self.row.release_name, 80, "Subtitle")
    }

    pub(super) fn detail(&self) -> String {
        let row = &self.row;
        let mut parts = vec![language_name(&row.language), display(&row.provider, 32, "Provider")];
        if row.hearing_impaired { parts.push("SDH".into()) }
        if !row.format.is_empty() {
            parts.push(display(&row.format, 12, "Subtitle").to_ascii_uppercase());
        }
        parts.join(" · ")
    }
}

fn positive(id: &str) -> bool {
    id.parse::<i64>().is_ok_and(|n| n > 0 && n.to_string() == id)
}

fn language(tag: &str) -> bool {
    tag.len() <= 64 && tag == tag.trim() && !server_language_tag(tag).is_empty()
}

pub(super) async fn search(
    client: &Client, who: &Session, file_id: &str, languages: &[String],
) -> client::Result<Results> {
    if !positive(file_id) || languages.len() > 100 || !languages.iter().all(|tag| language(tag)) {
        return Err(Error::invalid());
    }
    let body = json!({"media_file_id": file_id, "languages": languages});
    let data = client.request(who, Request::write("POST", "/subtitles/search", Some(&body))).await?;
    let reply: SearchReply = serde_json::from_value(data).map_err(|_| Error::invalid())?;
    let mut items = Vec::with_capacity(reply.results.len());
    for row in reply.results {
        if row.id.trim().is_empty() || row.id.chars().any(char::is_control)
            || !valid_provider(&row.provider) || !language(&row.language)
            || row.release_name.chars().count() > 4096
        {
            return Err(Error::invalid());
        }
        items.push(Hit { who: who.clone(), file: file_id.into(), row });
    }
    Ok(Results { items, warnings: !reply.warnings.is_empty() })
}

pub(super) async fn download(
    client: &Client, who: &Session, file_id: &str, item: &Hit,
) -> client::Result<String> {
    if item.file != file_id || !who.same_page_scope(&item.who) {
        return Err(Error::Changed);
    }
    let row = &item.row;
    let body = json!({
        "media_file_id": file_id, "subtitle_id": row.id, "provider": row.provider,
        "language": row.language, "release_name": row.release_name,
        "score": row.score, "hearing_impaired": row.hearing_impaired,
    });
    let request = Request::write("POST", "/subtitles/download", Some(&body)).without_replay();
    let data = client.request(who, request).await?;
    let stored = &data["subtitle"];
    if stored["media_file_id"] != file_id { return Err(Error::invalid()) }
    stored["id"].as_str().filter(|id| positive(id)).map(String::from).ok_or_else(Error::invalid)
}
