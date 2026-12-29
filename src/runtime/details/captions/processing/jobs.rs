use super::{Tools, Error, Result, Request, Value, json, list};
use crate::runtime::caption_jobs::{self, Capability, Job, Kind, Source};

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
        caption_jobs::capability(data)
    }

    // Silo exposes a transcription allowance. Translation has a separate
    // server-enforced limit and cannot be advertised as unlimited.
    pub(super) async fn allowance(&self, revision: u64) -> Result<Option<u64>> {
        let data = self.send(revision, Request::get("/subtitles/ai/quota"), 200).await?;
        caption_jobs::allowance(&data)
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
        caption_jobs::inspected(&data, prior)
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
        let (job, attached) = caption_jobs::created(&data, &self.menu.file, source)?;
        if attached { return Err(Error::invalid()) }
        Ok(job)
    }
}
