//! Server-side correction of a stored text subtitle for everyone playing
//! this file. This is separate from the viewer's local subtitle delay.
use super::{client, positive, stored::Inventory, Client, Error, Request, Session};
use crate::runtime::account::profile::childs_app;
use serde::Deserialize;
use serde_json::Value;

#[cfg(test)]
mod tests;

#[derive(Deserialize)]
struct Capability {
    state: String,
    revision: String,
    allowed: bool,
}

#[derive(Deserialize, PartialEq, Eq, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub(in crate::runtime::details) enum Status {
    Pending, Running, Synced, AlreadySynced, NoMatch, Failed,
}

#[derive(Deserialize, PartialEq, Eq, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub(in crate::runtime::details) enum Failure {
    SubtitleChanged, NoAudio, Unavailable, Error,
}

#[derive(Deserialize)]
struct Job {
    id: String,
    status: Status,
    trigger: String,
    failure: Option<Failure>,
}

#[derive(Deserialize)]
struct Timing {
    offset_ms: i32,
    scale: f64,
}

#[derive(Deserialize)]
struct Row {
    key: String,
    media_file_id: String,
    source: String,
    stored_subtitle_id: String,
    language: String,
    format: String,
    timing: Timing,
    sync: Option<Job>,
}

impl Row {
    fn parse(value: Value, file: &str, id: &str, language: &str) -> client::Result<Self> {
        let row: Self = serde_json::from_value(value).map_err(|_| Error::invalid())?;
        // Never build a path from a row number, provider ID or sidecar key.
        if row.source != "downloaded" || row.media_file_id != file || row.stored_subtitle_id != id
            || row.key.strip_prefix("stored-") != Some(id) || row.language != language
            || !matches!(row.format.trim().to_ascii_lowercase().as_str(), "srt" | "vtt" | "ass" | "ssa")
            || !(-600_000..=600_000).contains(&row.timing.offset_ms)
            || !(0.9..=1.1).contains(&row.timing.scale)
        { return Err(Error::invalid()) }
        if let Some(job) = &row.sync {
            if !positive(&job.id) || !matches!(job.trigger.as_str(), "manual" | "auto")
                || (job.status == Status::Failed) != job.failure.is_some()
            { return Err(Error::invalid()) }
        }
        Ok(row)
    }
}

// One use per confirmation. The UI supplies the live file and stored ID,
// and retires the operation on Back, replacement or a different selection.
pub(in crate::runtime::details) struct State {
    owner: Session,
    row: Row,
    validator: Option<String>,
}

// Only a single strong validator from the exact per-track GET can authorize
// a reset. A list, capability document or POST never grants one.
fn validator(answer: &crate::http::Answer) -> Option<&str> {
    let mut tags = answer.heads.iter().filter(|(key, _)| key.eq_ignore_ascii_case("etag"));
    let tag = tags.next()?.1.as_str();
    let opaque = tag.strip_prefix('"')?.strip_suffix('"')?;
    if tags.next().is_some() || opaque.is_empty()
        || !opaque.bytes().all(|b| b.is_ascii_graphic() && b != b'"') { return None }
    Some(tag)
}

async fn send(client: &Client, who: &Session, request: Request, status: u16, retired: &dyn Fn() -> bool)
    -> client::Result<(Value, std::rc::Rc<crate::http::Answer>)> {
    let answer = client.response(who, &request, retired).await?;
    let data = request.json(&answer)?;
    if answer.status != status { return Err(Error::invalid()) }
    Ok((data, answer))
}

// Read only. The sync list supplies the key and omits unsupported formats.
// No provider subscription, automatic job or preference write is required.
pub(in crate::runtime::details) async fn inspect(client: &Client, who: &Session, file: &str,
    inventory: &Inventory, id: &str, retired: &dyn Fn() -> bool) -> client::Result<Option<State>> {
    if who.temporary() || childs_app(who.fields()) { return Ok(None) }
    if !positive(file) || !positive(id) { return Err(Error::invalid()) }
    let track = inventory.rows(client, who, file)?.iter().find(|t| t.id == id).ok_or(Error::Changed)?;
    let (data, _) = send(client, who, Request::get("/subtitles/sync/status"), 200, retired).await?;
    let cap: Capability = serde_json::from_value(data).map_err(|_| Error::invalid())?;
    if cap.revision.trim().is_empty() { return Err(Error::invalid()) }
    if cap.state != "available" || !cap.allowed { return Ok(None) }

    let (data, _) = send(client, who, Request::get(format!("/subtitles/{file}/sync")), 200, retired).await?;
    let rows = data["subtitles"].as_array().ok_or_else(Error::invalid)?;
    let mut found = None;
    for value in rows {
        if value["media_file_id"] != file { return Err(Error::invalid()) }
        if value["stored_subtitle_id"] == id
            || value["key"].as_str().and_then(|k| k.strip_prefix("stored-")) == Some(id) {
            if found.is_some() { return Err(Error::invalid()) }
            let row = Row::parse(value.clone(), file, id, &track.language)?;
            found = Some(State { owner: who.clone(), row, validator: None });
        }
    }
    Ok(found)
}

impl State {
    pub(in crate::runtime::details) fn timing(&self) -> (i32, f64) {
        (self.row.timing.offset_ms, self.row.timing.scale)
    }

    pub(in crate::runtime::details) fn job(&self) -> Option<(&str, Status, Option<Failure>)> {
        self.row.sync.as_ref().map(|job| (job.id.as_str(), job.status, job.failure))
    }

    pub(in crate::runtime::details) fn active(&self) -> bool {
        matches!(self.job(), Some((_, Status::Pending | Status::Running, _)))
    }

    fn path(&self, who: &Session, file: &str, id: &str) -> client::Result<String> {
        if !self.owner.same_page_scope(who) || self.row.media_file_id != file || self.row.stored_subtitle_id != id
            || who.temporary() || childs_app(who.fields()) { return Err(Error::Changed) }
        Ok(format!("/subtitles/{file}/sync/{}", self.row.key))
    }

    fn update(&mut self, mut data: Value) -> client::Result<()> {
        let value = data.get_mut("subtitle").ok_or_else(Error::invalid)?.take();
        let row = Row::parse(value, &self.row.media_file_id,
            &self.row.stored_subtitle_id, &self.row.language)?;
        if row.key != self.row.key || row.format != self.row.format { return Err(Error::Changed) }
        if self.active() && self.job().map(|j| j.0) != row.sync.as_ref().map(|j| j.id.as_str()) {
            return Err(Error::Changed);
        }
        self.row = row;
        self.validator = None;
        Ok(())
    }

    // One read per call. A different job cannot complete a prior request.
    pub(in crate::runtime::details) async fn read(mut self, client: &Client, who: &Session,
        file: &str, id: &str, retired: &dyn Fn() -> bool) -> client::Result<Self> {
        let path = self.path(who, file, id)?;
        let (data, answer) = send(client, who, Request::get(path), 200, retired).await?;
        self.update(data)?;
        self.validator = validator(&answer).map(str::to_owned);
        Ok(self)
    }

    pub(in crate::runtime::details) fn can_reset(&self) -> bool {
        self.validator.is_some() && !self.active() && self.timing() != (0, 1.0)
    }

    // Confirm against the timing shown by read(). Never re-read and apply
    // someone else's revision automatically on 412, 428 or an uncertain PUT.
    pub(in crate::runtime::details) async fn reset(mut self, client: &Client, who: &Session,
        file: &str, id: &str, retired: &dyn Fn() -> bool) -> client::Result<Self> {
        let path = self.path(who, file, id)?;
        if !self.can_reset() { return Err(Error::Changed) }
        let tag = self.validator.take().ok_or(Error::Changed)?;
        let body = serde_json::json!({"offset_ms":0,"scale":1});
        let request = Request::write("PUT", format!("{path}/timing"), Some(&body))
            .if_match(&tag).without_replay();
        let (data, answer) = send(client, who, request, 200, retired).await?;
        self.update(data)?;
        if self.timing() != (0, 1.0) || validator(&answer).is_none_or(|next| next == tag) {
            return Err(Error::invalid());
        }
        Ok(self)
    }

    // A repeat after completion would start a second job. A 202 can also
    // represent an already-active job started elsewhere, including auto sync.
    pub(in crate::runtime::details) async fn start(mut self, client: &Client, who: &Session,
        file: &str, id: &str, retired: &dyn Fn() -> bool) -> client::Result<Self> {
        let path = self.path(who, file, id)?;
        if self.active() { return Err(Error::Changed) }
        let request = Request::write("POST", path, None).without_replay();
        let (data, _) = send(client, who, request, 202, retired).await?;
        let previous = self.job().map(|j| j.0.to_owned());
        self.update(data)?;
        if self.job().map(|j| j.0).is_none_or(|job| Some(job) == previous.as_deref()) {
            return Err(Error::invalid());
        }
        Ok(self)
    }
}
