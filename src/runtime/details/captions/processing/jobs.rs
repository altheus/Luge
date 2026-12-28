//! Only a server-issued job ID may address a job. Keep it as a decimal
//! string throughout, including when it exceeds JavaScript's safe range.
use super::{Tools, Error, Result, Request, Value, json, language, list};
use serde::Deserialize;

#[derive(Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Kind { Translate, Transcribe, TranscribeTranslate }

impl Kind {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Translate => "Translate subtitles",
            Self::Transcribe => "Transcribe audio",
            Self::TranscribeTranslate => "Transcribe and translate",
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Translate => "translate",
            Self::Transcribe => "transcribe",
            Self::TranscribeTranslate => "transcribe_translate",
        }
    }
}

#[derive(Clone)]
pub(super) struct Source {
    pub kind: Kind,
    pub index: i64,
    pub label: String,
    pub target: String,
}

#[derive(Deserialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(super) enum Status { Pending, Running, Completed, Cancelled, Failed }

#[derive(Deserialize, Clone)]
pub(super) struct Job {
    pub id: String,
    media_file_id: String,
    pub kind: Kind,
    source_index: i64,
    target_language: String,
    pub status: Status,
    progress: f64,
    pub result_subtitle_id: Option<String>,
}

fn positive(id: &str) -> bool {
    id.parse::<i64>().is_ok_and(|n| n > 0 && n.to_string() == id)
}

impl Job {
    fn parse(value: &Value, file: &str) -> Result<Self> {
        let job: Self = serde_json::from_value(value.clone()).map_err(|_| Error::invalid())?;
        let tag = &job.target_language;
        if job.media_file_id != file || !positive(&job.id)
            || !(0.0..=1.0).contains(&job.progress)
            || job.source_index > i32::MAX as i64
            || job.source_index < if job.kind == Kind::Translate { 0 } else { -1 }
            || job.result_subtitle_id.as_deref().is_some_and(|id| !positive(id))
            || (job.kind != Kind::Transcribe && tag.is_empty())
            || (!tag.is_empty() && (tag.len() > 64 || tag.trim() != tag || language::server_language_tag(tag).is_empty()))
        { return Err(Error::invalid()) }
        Ok(job)
    }

    pub fn active(&self) -> bool { matches!(self.status, Status::Pending | Status::Running) }

    pub fn label(&self) -> String {
        let source = if self.source_index < 0 { "Default audio".to_owned() }
            else { format!("Track {}", self.source_index + 1) };
        let mut label = format!("{} · {source}", self.kind.name());
        if !self.target_language.is_empty() {
            label.push_str(&format!(" → {}", language::language_name(&self.target_language)));
        }
        label
    }

    pub fn detail(&self) -> String {
        match self.status {
            Status::Pending => "Queued".into(),
            Status::Running => format!("In progress · {}%", (self.progress * 100.0).floor() as u32),
            Status::Completed => "Completed".into(),
            Status::Cancelled => "Cancelled".into(),
            Status::Failed => "Processing failed".into(),
        }
    }
}

#[derive(Deserialize)]
pub(super) struct Capability {
    state: String,
    revision: String,
    allowed: bool,
    pub enabled: bool,
    pub transcribe_enabled: bool,
}

impl Capability {
    pub fn permits(&self, kind: Kind) -> bool {
        self.allowed && self.state == "available" && match kind {
            Kind::Translate => self.enabled,
            Kind::Transcribe => self.transcribe_enabled,
            Kind::TranscribeTranslate => self.enabled && self.transcribe_enabled,
        }
    }
}

impl Tools {
    async fn send(&self, revision: u64, req: Request, status: u16) -> Result<Value> {
        let page = &self.menu.page;
        let response = page.ui().client().response(&page.who, &req, &|| !self.current(revision)).await?;
        let data = req.json(&response)?;
        if response.status != status { return Err(Error::invalid()) }
        Ok(data)
    }

    pub(super) async fn capability(&self, revision: u64) -> Result<Option<Capability>> {
        let data = self.send(revision, Request::get("/subtitles/ai/status"), 200).await?;
        let cap: Capability = serde_json::from_value(data).map_err(|_| Error::invalid())?;
        if cap.revision.trim().is_empty() { return Err(Error::invalid()) }
        Ok((cap.permits(Kind::Translate) || cap.permits(Kind::Transcribe)).then_some(cap))
    }

    // Silo exposes a transcription allowance. Translation has a separate
    // server-enforced limit and cannot be advertised as unlimited.
    pub(super) async fn allowance(&self, revision: u64) -> Result<Option<u64>> {
        let data = self.send(revision, Request::get("/subtitles/ai/quota"), 200).await?;
        let limited = data["limited"].as_bool().ok_or_else(Error::invalid)?;
        if !limited { return Ok(None) }
        let limit = data["limit"].as_u64().ok_or_else(Error::invalid)?;
        let used = data["used"].as_u64().ok_or_else(Error::invalid)?;
        let remaining = data["remaining"].as_u64().ok_or_else(Error::invalid)?;
        if remaining != limit.saturating_sub(used) { return Err(Error::invalid()) }
        Ok(Some(remaining))
    }

    pub(super) async fn jobs(&self, revision: u64) -> Result<Vec<Job>> {
        let path = format!("/subtitles/ai/jobs?media_file_id={}", self.menu.file);
        let data = self.send(revision, Request::get(path), 200).await?;
        if !data["jobs"].is_array() { return Err(Error::invalid()) }
        // A failed legacy translation can have no valid source index.
        // Skip unusable history, including both sides of any ID collision.
        let mut ids = std::collections::HashSet::new();
        let mut duplicate = std::collections::HashSet::new();
        let mut jobs = Vec::new();
        let mut wrong_file = false;
        for value in list(&data["jobs"]) {
            let Some(id) = value["id"].as_str() else { continue };
            if !ids.insert(id) { duplicate.insert(id); }
            if value["media_file_id"] != self.menu.file { wrong_file = true; continue }
            if let Ok(job) = Job::parse(value, &self.menu.file) { jobs.push(job); }
        }
        jobs.retain(|job| !duplicate.contains(job.id.as_str()));
        if jobs.is_empty() && wrong_file { return Err(Error::invalid()) }
        Ok(jobs)
    }

    pub(super) async fn inspect(&self, revision: u64, prior: &Job) -> Result<Job> {
        let path = format!("/subtitles/ai/jobs/{}", prior.id);
        let data = self.send(revision, Request::get(path), 200).await?;
        let mut next = Job::parse(&data["job"], &self.menu.file)?;
        if next.id != prior.id || next.kind != prior.kind || next.target_language != prior.target_language
            || (next.kind != Kind::Translate && next.source_index != prior.source_index)
        { return Err(Error::invalid()) }
        // A reused translation echoes the requested ordinal on POST, but
        // GET returns the original ordinal. Keep the confirmed display
        // number. Only a fresh Watch selection can authorize a new POST.
        next.source_index = prior.source_index;
        Ok(next)
    }

    pub(super) async fn cancel(&self, revision: u64, prior: &Job) -> Result<Job> {
        if self.capability(revision).await?.is_none() { return Err(Error::Changed) }
        let current = self.inspect(revision, prior).await?;
        if !current.active() { return Ok(current) }
        let path = format!("/subtitles/ai/jobs/{}/cancel", current.id);
        self.send(revision, Request::write("POST", path, None).without_replay(), 204).await?;
        // Completion can win a cancellation. A 204 alone does not say which won.
        self.inspect(revision, &current).await
    }

    pub(super) async fn start(&self, revision: u64, source: &Source) -> Result<Job> {
        if !self.capability(revision).await?.is_some_and(|cap| cap.permits(source.kind))
            || (source.kind != Kind::Translate && self.allowance(revision).await? == Some(0))
        { return Err(Error::Changed) }
        self.verify_source(revision, source.kind).await?;
        let body = json!({"media_file_id":self.menu.file,"kind":source.kind.key(),
            "source_index":source.index,"source_language":"","target_language":source.target,"start_position":0});
        let req = Request::write("POST", "/subtitles/ai/translate", Some(&body)).without_replay();
        let data = self.send(revision, req, 202).await?;
        let job = Job::parse(&data["job"], &self.menu.file)?;
        if data["live_delivery_attached"] != false || job.kind != source.kind || job.source_index != source.index
            || !job.target_language.eq_ignore_ascii_case(&source.target) { return Err(Error::invalid()) }
        Ok(job)
    }
}
