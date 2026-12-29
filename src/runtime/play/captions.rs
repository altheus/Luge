//! In-play processing is an explicit choice on this file. Details jobs
//! remain detached. Nothing here changes the viewer's saved track.
use super::{childs_app, json, text, Play, Rc, Run, Value};
use crate::runtime::{
    caption_jobs::{self as jobs, Job, Kind, Source, Status},
    client::{Error, Request, Result},
    prefs::{language, tracks},
    titles,
};
use serde::Deserialize;
use spool_handoff::{CaptionMenu, CaptionRow};

#[derive(Clone, Deserialize, Eq, PartialEq)]
struct Owner {
    order: String,
    epoch: u64,
    file: String,
    session: String,
}

#[derive(Clone)]
enum Action {
    Browse,
    Source(Source),
    Confirm(Source),
    Start(Source),
    Status,
    Refresh,
    Stop,
    AskCancel,
    Cancel,
    Use(Value),
}

#[derive(Clone)]
struct Progress {
    job: Job,
    instance: u64,
    live: bool,
    completed: Option<String>,
}

#[derive(Default)]
pub(super) struct Screen {
    owner: Option<Owner>,
    revision: u64,
    rows: Vec<Action>,
    progress: Option<Progress>,
    serial: u64,
}

struct Row(CaptionRow, Action);

fn row(label: impl Into<String>, detail: impl Into<String>, action: Action) -> Row {
    Row(CaptionRow { label: label.into(), detail: detail.into(), enabled: true }, action)
}

struct Visit {
    play: Rc<Play>,
    run: Rc<Run>,
    owner: Owner,
    revision: u64,
    serial: u64,
    file: Value,
    at_ms: u64,
}

impl Play {
    pub(super) fn caption_eligible(&self, run: &Run) -> bool {
        !run.who.temporary() && !childs_app(run.who.fields()) && !run.id().is_empty()
            && matches!(text(&run.item["Type"]), "Movie" | "Episode")
    }

    pub(super) fn caption_event(self: &Rc<Self>, run: &Rc<Run>, message: &Value) {
        let Ok(owner) = serde_json::from_value::<Owner>(message.clone()) else { return };
        let mut screen = run.captions.borrow_mut();
        let kind = text(&message["is"]);
        if kind == "captionGone" {
            if screen.owner.as_ref() == Some(&owner) { *screen = Screen::default(); }
            return
        }
        if !self.current(run) || !self.caption_eligible(run) { return }
        let Some(revision) = message["revision"].as_u64() else { return };
        let action = if kind == "captionTerminal" {
            if screen.owner.as_ref() != Some(&owner) { return }
            let Some(progress) = screen.progress.as_mut() else { return };
            if !progress.live || message["instance"] != progress.instance || message["job"] != progress.job.id {
                return
            }
            progress.live = false;
            progress.completed = message["result"].as_str().map(str::to_owned);
            Action::Refresh
        } else {
            let Some(index) = message["row"].as_u64().and_then(|i| usize::try_from(i).ok()) else { return };
            if message["initial"] == true && index == 0 {
                if screen.owner.as_ref() == Some(&owner) { return }
                *screen = Screen { revision, owner: Some(owner.clone()), ..Screen::default() };
                Action::Browse
            } else {
                if screen.owner.as_ref() != Some(&owner) || revision != screen.revision { return }
                let Some(action) = screen.rows.get(index).cloned() else { return };
                action
            }
        };
        screen.serial += 1;
        screen.rows.clear();
        let visit = Visit {
            play: self.clone(), run: run.clone(), owner, serial: screen.serial, revision: screen.revision,
            file: message["source"].clone(), at_ms: message["at"].as_u64().unwrap_or_default(),
        };
        drop(screen);
        self.during(run, async move { visit.act(action).await });
    }
}

impl Visit {
    fn current(&self) -> bool {
        if !self.play.current(&self.run) || !self.play.caption_eligible(&self.run) { return false }
        let screen = self.run.captions.borrow();
        screen.owner.as_ref() == Some(&self.owner) && screen.revision == self.revision && screen.serial == self.serial
    }

    fn call(&self, op: &str, mut fields: Value) -> Value {
        if !self.current() { return Value::Null }
        fields["do"] = "captions".into();
        fields["op"] = op.into();
        fields["n"] = self.run.n.into();
        fields["order"] = self.owner.order.clone().into();
        fields["epoch"] = self.owner.epoch.into();
        fields["session"] = self.owner.session.clone().into();
        fields["file"] = self.owner.file.clone().into();
        fields["revision"] = self.revision.into();
        self.play.host.film(fields)
    }

    fn page(&self, rows: Vec<Row>) {
        let (rows, actions) = rows.into_iter().map(|Row(r, a)| (r, a)).unzip();
        let menu = CaptionMenu { revision: 0, title: "Translate or transcribe".into(), rows };
        let Some(next) = self.call("page", json!({"menu":menu})).as_u64() else { return };
        let mut screen = self.run.captions.borrow_mut();
        screen.revision = next;
        screen.rows = actions;
    }

    fn unavailable(&self, why: &str) {
        self.page(vec![row("Check availability", why, Action::Browse)]);
    }

    fn progress(&self) -> Option<Progress> { self.run.captions.borrow().progress.clone() }

    async fn request(&self, req: Request, status: u16) -> Result<Value> {
        if !self.current() { return Err(Error::Changed) }
        let reply = self.play.ui.client().response(&self.run.who, &req, &|| !self.current()).await?;
        if !self.current() { return Err(Error::Changed) }
        let data = req.json(&reply)?;
        if reply.status != status { return Err(Error::invalid()) }
        Ok(data)
    }

    async fn capability(&self) -> Result<jobs::Capability> {
        let data = self.request(Request::get("/subtitles/ai/status"), 200).await?;
        jobs::capability(data)?.ok_or(Error::Changed)
    }

    async fn allowance(&self) -> Result<Option<u64>> {
        jobs::allowance(&self.request(Request::get("/subtitles/ai/quota"), 200).await?)
    }

    async fn browse(&self) -> Result<()> {
        let cap = self.capability().await?;
        let mut rows = vec![];
        if cap.permits(Kind::Translate) {
            for source in jobs::sources(&self.file, Kind::Translate) {
                rows.push(row("Translate subtitles", source.description(), Action::Source(source)));
            }
        }
        if cap.permits(Kind::Transcribe) {
            match self.allowance().await {
                Ok(Some(0)) => rows.push(row("Check allowance", "No transcriptions left", Action::Browse)),
                Ok(left) => for source in jobs::sources(&self.file, Kind::Transcribe) {
                    let note = left.map(|n| format!(" · {n} left")).unwrap_or_default();
                    rows.push(row("Transcribe audio", source.description() + &note, Action::Confirm(source)));
                },
                Err(_) => rows.push(row("Check allowance", "Couldn’t check transcription allowance", Action::Browse)),
            }
        }
        if rows.is_empty() { self.unavailable("No supported tracks on this file"); }
        else { self.page(rows); }
        Ok(())
    }

    fn target(&self, source: Source) {
        let mut rows = vec![row("Back", "Choose another source", Action::Browse)];
        for tag in jobs::targets() {
            rows.push(row(language::language_name(&tag), "Translate into",
                Action::Confirm(Source { target: tag, ..source.clone() })));
        }
        self.page(rows);
    }

    fn confirm(&self, source: Source) {
        let (data, verb) = if source.kind == Kind::Transcribe {
            ("audio", format!("Transcribe track {}", source.index + 1))
        } else {
            ("text", format!("Track {} → {}", source.index + 1, language::language_name(&source.target)))
        };
        self.page(vec![
            row("Cancel", format!("Silo may send {data} to an AI provider"), Action::Browse),
            row(format!("Start · {verb}"), "May use quota. Results are shared.", Action::Start(source)),
        ]);
    }

    async fn preflight(&self, source: &Source) -> Result<()> {
        if !self.capability().await?.permits(source.kind)
            || (source.kind != Kind::Translate && self.allowance().await? == Some(0))
        { return Err(Error::Changed) }
        let client = self.play.ui.client();
        let watch = titles::read_watch(client, &self.run.who, self.run.id(), self.run.library(), &client.device_id()?).await?;
        if !self.current() || !same_source(&watch, self.run.id(), &self.owner.file, &self.file, source) {
            return Err(Error::Changed)
        }
        Ok(())
    }

    fn detach(&self, instance: u64) {
        self.call("detach", json!({"instance":instance}));
    }

    async fn start(&self, source: Source) -> Result<()> {
        self.preflight(&source).await?;
        let instance = self.revision;
        if self.call("prepare", json!({"instance":instance})) != true {
            self.unavailable("Live subtitles need this film’s active connection");
            return Ok(())
        }
        let body = json!({"media_file_id":self.owner.file, "session_id":self.owner.session,
            "kind":source.kind.key(), "source_index":source.index, "source_language":"",
            "target_language":source.target, "start_position":self.at_ms as f64 / 1000.0});
        let req = Request::write("POST", "/subtitles/ai/translate", Some(&body)).without_replay();
        let receipt = self.request(req, 202).await
            .and_then(|data| jobs::created(&data, &self.owner.file, &source));
        let Ok((job, attached)) = receipt else {
            self.detach(instance);
            self.unavailable("Couldn’t confirm the job. Check jobs in Details.");
            return Ok(())
        };
        let live = attached && job.active()
            && self.call("attach", json!({"instance":instance, "job":job.id})) == true;
        if !live { self.detach(instance); }
        let mut progress = Progress { job, live, instance, completed: None };
        // A reused job can be complete in the creation reply. Reconcile
        // through the viewer's own job read before looking up a saved row,
        // exactly as for a completion on the control connection.
        if progress.job.status == Status::Completed {
            progress.completed = progress.job.result_subtitle_id.clone();
            progress.job = self.inspect(&progress.job).await?;
        }
        self.status(progress, None).await
    }

    async fn inspect(&self, prior: &Job) -> Result<Job> {
        let path = format!("/subtitles/ai/jobs/{}", prior.id);
        let data = self.request(Request::get(path), 200).await?;
        jobs::inspected(&data, prior)
    }

    async fn cancel(&self, progress: &mut Progress) -> Result<()> {
        self.detach(progress.instance);
        progress.live = false;
        self.run.captions.borrow_mut().progress = Some(progress.clone());
        self.capability().await?;
        progress.job = self.inspect(&progress.job).await?;
        if progress.job.active() {
            let path = format!("/subtitles/ai/jobs/{}/cancel", progress.job.id);
            self.request(Request::write("POST", path, None).without_replay(), 204).await?;
            // Completion can win a cancellation. A 204 alone settles neither.
            progress.job = self.inspect(&progress.job).await?;
        }
        Ok(())
    }

    async fn status(&self, mut progress: Progress, note: Option<&str>) -> Result<()> {
        if !self.current() { return Err(Error::Changed) }
        if !progress.job.active() {
            self.detach(progress.instance);
            progress.live = false;
        }
        self.run.captions.borrow_mut().progress = Some(progress.clone());
        let job = &progress.job;
        let mut rows = vec![];
        if job.active() {
            let state = if progress.live { "Live preview" } else { "Background job" };
            let detail = note.map(str::to_owned).unwrap_or_else(|| format!("{state} · {}", job.detail()));
            rows.push(row("Refresh", detail, Action::Refresh));
            if progress.live { rows.push(row("Stop preview", "Keep processing", Action::Stop)); }
            rows.push(row("Cancel job", job.label(), Action::AskCancel));
        } else if job.status == Status::Completed {
            let pick = match job.result_subtitle_id.as_deref() {
                Some(id) if progress.completed.as_deref().is_none_or(|saved| id == saved) =>
                    self.play.host.details().caption_result(&self.run.who, &self.owner.file, id).await.ok(),
                _ => None,
            };
            if let Some(pick) = pick {
                rows.push(row("Keep current subtitles", "Saved track ready", Action::Browse));
                rows.push(row("Use saved subtitles", job.label(), Action::Use(pick)));
            } else {
                rows.push(row("Refresh", "Saved track unavailable for this file", Action::Refresh));
                rows.push(row("Other options", "Keep current subtitles", Action::Browse));
            }
        } else {
            rows.push(row("Check availability", job.detail(), Action::Browse));
        }
        self.page(rows);
        Ok(())
    }

    async fn step(&self, action: Action) -> Result<()> {
        match action {
            Action::Browse => {
                self.run.captions.borrow_mut().progress = None;
                return self.browse().await
            }
            Action::Source(source) => self.target(source),
            Action::Confirm(source) => self.confirm(source),
            Action::Start(source) => return self.start(source).await,
            Action::AskCancel => self.page(vec![
                row("Keep processing", "Cancelling may stop this job for others", Action::Status),
                row("Cancel job", "Saved tracks are kept", Action::Cancel),
            ]),
            Action::Use(pick) => {
                let progress = self.progress().ok_or(Error::Changed)?;
                if progress.job.status != Status::Completed
                    || pick["fileId"] != self.owner.file
                    || pick["id"].as_str() != progress.job.result_subtitle_id.as_deref()
                    || self.call("use", json!({"pick":pick})) != true { return Err(Error::Changed) }
                self.page(vec![row("Refresh", "Checking the saved track…", Action::Refresh)]);
            }
            Action::Refresh | Action::Stop | Action::Cancel | Action::Status => {
                let mut progress = self.progress().ok_or(Error::Changed)?;
                match action {
                    Action::Refresh => progress.job = self.inspect(&progress.job).await?,
                    Action::Stop => { self.detach(progress.instance); progress.live = false; }
                    Action::Cancel => self.cancel(&mut progress).await?,
                    _ => {}
                }
                return self.status(progress, None).await
            }
        }
        Ok(())
    }

    async fn act(&self, action: Action) {
        if !self.current() { return }
        if self.step(action).await.is_err() && self.current() {
            if let Some(progress) = self.progress().filter(|p| p.job.active()) {
                let _ = self.status(progress, Some("Couldn’t confirm. Refresh to check.")).await;
            } else {
                self.unavailable("Unavailable for this file or viewer");
            }
        }
    }
}

fn same_source(watch: &Value, item: &str, file: &str, prior: &Value, source: &Source) -> bool {
    let content = &watch["content_id"];
    if !(content == item || content.as_u64().is_some_and(|n| n.to_string() == item)) { return false }
    let Some(found) = tracks::selected_version(watch, &Value::from(file)) else { return false };
    let field = if source.kind == Kind::Translate { "subtitle_tracks" } else { "audio_tracks" };
    found[field] == prior[field] && jobs::sources(found, source.kind).iter().any(|r| r.index == source.index)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caption_creation_requires_the_same_file_and_source_order() {
        let file = json!({"file_id":112,"audio_tracks":[{"language":"en"},{"language":"de"}]});
        let mut watch = json!({"content_id":"99", "versions":[file]});
        let mut audio = Source { kind: Kind::Transcribe, index: 1, label: String::new(), target: String::new() };
        assert!(same_source(&watch, "99", "112", &file, &audio));
        assert!(!same_source(&watch, "99", "113", &file, &audio));
        assert!(!same_source(&watch, "100", "112", &file, &audio));
        audio.index = 2;
        assert!(!same_source(&watch, "99", "112", &file, &audio));
        audio.index = 1;
        watch["versions"][0]["audio_tracks"].as_array_mut().unwrap().reverse();
        assert!(!same_source(&watch, "99", "112", &file, &audio));
    }
}
