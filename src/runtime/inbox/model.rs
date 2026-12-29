use super::*;
use std::collections::HashSet;
use time::{format_description::well_known::Rfc3339, OffsetDateTime};

#[derive(Clone)]
pub(super) struct Row {
    pub id: String,
    pub unread: bool,
    pub target: Option<String>,
    label: &'static str,
    detail: String,
}

#[derive(Clone, Default)]
pub(super) struct Page {
    pub rows: Vec<Row>,
    pub through: String,
    pub next: Option<String>,
    // Only the visible page retains display text. A return to newer pages
    // fetches current read state, including changes made on another screen.
    pub cursors: Vec<String>,
}

fn identifier(value: &Value) -> Option<String> {
    let id = value.as_str()?;
    (!id.is_empty() && id.len() <= 256 && id.bytes().all(|b|
        b.is_ascii_alphanumeric() || b"-_".contains(&b))).then(|| id.to_owned())
}

fn opaque(value: &Value) -> Option<String> {
    value.as_str().filter(|s| !s.trim().is_empty() && s.len() <= 4096
        && !s.chars().any(char::is_control)).map(String::from)
}

fn title(value: &Value) -> Option<String> {
    let text = value.as_str()?.trim();
    if text.is_empty() || text.contains("://") || text.starts_with("//") { return None }
    Some(text.chars().filter(|c| !c.is_control() && !matches!(*c,
        '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')).take(96).collect())
}

fn instant(value: &Value) -> Option<OffsetDateTime> {
    OffsetDateTime::parse(value.as_str()?, &Rfc3339).ok()
}

impl Row {
    fn parse(item: &Value, profile: &str) -> Option<Self> {
        if item["profile_id"] != profile { return None }
        let id = identifier(&item["id"])?;
        let created = instant(&item["created_at"])?;
        let unread = match item.get("read_at")? {
            Value::Null => true,
            value => { instant(value)?; false }
        };
        let label = match item["type"].as_str()? {
            "episode.available" => "New episode",
            "watchlist.available" => "Now available",
            "request.approved" => "Request approved",
            "request.declined" => "Request declined",
            "request.fulfilled" => "Request available",
            "webhook.auto_disabled" => "Webhook disabled",
            _ => "Notification",
        };
        let mut parts = vec![created.date().to_string()];
        if let Some(name) = title(&item["series_title"]).or_else(|| title(&item["reason_flags"]["title"])) {
            parts.push(name);
        }
        if let (Some(s), Some(e)) = (item["season_number"].as_u64(), item["episode_number"].as_u64()) {
            parts.push(format!("S{s} E{e}"));
        }
        if let Some(name) = title(&item["episode_title"]) { parts.push(name); }
        // Android TV target order. Never interpret a push URL, action,
        // poster or reason flag as navigation.
        let target = identifier(&item["series_id"]).or_else(|| identifier(&item["episode_id"]))
            .or_else(|| identifier(&item["library_id"]));
        Some(Self { id, unread, target, label, detail: parts.join(" · ") })
    }

    pub fn line(&self) -> Value {
        json!({"label":self.label,"under":self.detail,"more":self.target.is_some(),
            "value":if self.unread { "Unread" } else { "Read" }})
    }
}

impl Page {
    pub fn parse(data: &Value, profile: &str, cursors: Vec<String>, prior: &str) -> Option<Self> {
        let cutoff = opaque(&data["read_cutoff"])?;
        // Signed values are opaque. Preserve the first page’s boundary even
        // if the same snapshot is encoded differently on a subsequent page.
        let through = if cursors.is_empty() { cutoff } else { prior.to_owned() };
        if through.is_empty() { return None }
        let page = &data["page"];
        let next = match page["has_more"].as_bool()? {
            true => Some(opaque(&page["next_cursor"])?),
            false if page["next_cursor"].is_null() || page["next_cursor"] == "" => None,
            false => return None,
        };
        let items = data["items"].as_array()?;
        if items.len() > LIMIT || next.as_ref().is_some_and(|s| items.is_empty() || cursors.contains(s)) {
            return None
        }
        let mut ids = HashSet::new();
        let mut rows = Vec::new();
        for item in items {
            let row = Row::parse(item, profile)?;
            if !ids.insert(row.id.clone()) { return None }
            rows.push(row);
        }
        Some(Self { rows, through, next, cursors })
    }
}
