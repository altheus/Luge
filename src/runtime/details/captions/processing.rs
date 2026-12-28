//! File-scoped, pre-play processing. Jobs outlive the menu, so reopening
//! reads Silo's list. A saved result is offered, never silently selected.
use crate::runtime::{
    client::{Error, Request, Result},
    details::{list, text, search::Search, Page},
    prefs::{labels, language, tracks}, titles,
};
use serde_json::{json, Value};
use std::rc::Rc;
mod jobs;
use jobs::{Capability, Job, Kind, Source, Status};

#[derive(Clone)]
struct Tools {
    menu: Search,
    stamp: f64,
    file: Rc<Value>,
    item: Rc<Value>,
}

enum Action { Browse, Start(Source), Refresh(Job), Cancel(Job) }

impl Source {
    fn description(&self) -> String {
        let number = format!("Track {}", self.index + 1);
        // Unnamed tracks already carry the fallback number in their label.
        if self.label.split(" · ").next() == Some(number.as_str()) { return self.label.clone() }
        labels::join(&[&number, &self.label])
    }
}

impl Page {
    pub(in crate::runtime::details) fn subtitle_tools(&self, watch: &Value, id: &str) {
        let mut page = self.clone();
        page.visit = self.ui().visit();
        let Some(menu) = Search::new(page, watch, id) else { self.ui().close(); return };
        let Some(stamp) = watch["readAt"].as_f64() else { self.ui().close(); return };
        let Some(file) = tracks::selected_version(watch, &Value::from(id)) else { self.ui().close(); return };
        let Some((item, _)) = self.target(text(&watch["content_id"])) else { self.ui().close(); return };
        Tools { menu, stamp, file: Rc::new(file.clone()), item: Rc::new(item) }.home();
    }
}

impl Tools {
    fn current(&self, revision: u64) -> bool {
        if !self.menu.pending(revision) { return false }
        if self.menu.same_read(self.stamp) { return true }
        self.menu.page.ui().close();
        false
    }

    fn panel(&self, doc: Value, act: impl Fn(&Self, Option<usize>) + 'static) {
        let tools = self.clone();
        self.menu.panel(doc, move |menu, row| {
            if menu.same_read(tools.stamp) { act(&tools, row); }
            else { menu.page.ui().close(); }
        });
    }

    fn home(&self) {
        let skipped = list(&self.file["subtitle_tracks"]).iter().any(tracks::catalog_subtitle_unplayable);
        let words = if skipped { "Some formats can’t play here. Try a text subtitle." }
            else { "Choose one subtitle at a time. Dual subtitles aren’t available on this player." };
        self.panel(json!({"eyebrow":"Subtitle tools","text":words,"lines":[
            {"label":"Translate or transcribe","under":"Check availability and existing jobs","more":true},
            {"label":"Timing and formats","more":true}]}), |tools, row| match row {
                Some(0) => tools.run(Action::Browse),
                Some(1) => tools.timing(),
                _ => tools.menu.options(),
            });
    }

    fn timing(&self) {
        let page = &self.menu.page;
        let pick = page.title.borrow().film.choices["storedSubtitle"].clone();
        let mut lines = vec![json!({"label":"Stored subtitles","under":"Choose a saved track for this version.","more":true})];
        if pick.is_object() {
            lines.insert(0, json!({"label":"Stored subtitle timing","under":"Check sync and reset options.","more":true}));
        }
        self.panel(json!({"eyebrow":"Timing and formats",
            "text":"Adjust delay in the player. Linked text can also be advanced. Dual subtitles and external bitmaps aren’t supported.",
            "lines":lines}), move |tools, row| {
            let page = &tools.menu.page;
            match row {
                None => tools.home(),
                Some(0) if pick.is_object() => {
                    let watch = page.title.borrow().film.watch.clone();
                    if let Some(watch) = watch { page.timing(&watch, &tools.menu.file, &pick); }
                }
                Some(_) => tools.menu.stored(None),
            }
        });
    }

    fn run(&self, action: Action) {
        let page = &self.menu.page;
        let writing = matches!(action, Action::Start(_) | Action::Cancel(_));
        if page.owner.captions.processing.get() {
            self.menu.message("Subtitle tools", "A request is still in progress. Check again shortly.", Search::options);
            return
        }
        let revision = self.menu.message("Subtitle tools", if writing {
            "Back closes this panel. A sent request can still finish."
        } else { "Checking subtitle jobs…" }, Search::options);
        let tools = self.clone();
        page.ui().spawn(async move {
            if !tools.current(revision) { return }
            let busy = &tools.menu.page.owner.captions.processing;
            if writing && busy.replace(true) { return }
            let answer = match action {
                Action::Browse => tools.browse(revision).await,
                Action::Start(source) => tools.start(revision, &source).await.map(Some),
                Action::Refresh(job) => tools.inspect(revision, &job).await.map(Some),
                Action::Cancel(job) => tools.cancel(revision, &job).await.map(Some),
            };
            if writing { busy.set(false); }
            if !tools.current(revision) { return }
            match answer {
                Ok(Some(job)) => tools.status(job),
                Ok(None) => {}
                Err(error) => {
                    let words = match error.status() {
                        Some(403) => "This viewer can’t use subtitle processing.",
                        Some(429) => "Silo’s processing limit has been reached. Check existing jobs later.",
                        Some(503) => "Subtitle processing is unavailable on this server.",
                        _ if writing => "Request unconfirmed. Check existing jobs before trying again.",
                        _ => "Couldn’t check subtitle jobs for this version.",
                    };
                    tools.menu.message("Subtitle tools", words, Search::options);
                }
            }
        });
    }

    async fn browse(&self, revision: u64) -> Result<Option<Job>> {
        let Some(cap) = self.capability(revision).await? else {
            if self.current(revision) {
                self.menu.message("Subtitle tools", "Translation and transcription aren’t available for this viewer.", Search::options);
            }
            return Ok(None)
        };
        let allowance = if cap.transcribe_enabled { self.allowance(revision).await } else { Ok(None) };
        let jobs = self.jobs(revision).await?;
        if self.current(revision) { self.choices(cap, allowance, jobs); }
        Ok(None)
    }

    fn choices(&self, cap: Capability, allowance: Result<Option<u64>>, jobs: Vec<Job>) {
        let mut kinds = Vec::new();
        let mut lines = Vec::new();
        let quota = match allowance {
            Ok(Some(0)) => "Transcription quota reached.".into(),
            Ok(Some(n)) => format!("Transcriptions remaining: {n}"),
            Err(_) => "Couldn’t verify the transcription quota.".into(),
            Ok(None) if !cap.transcribe_enabled => "Transcription isn’t available.".into(),
            Ok(None) => String::new(),
        };
        let mut notes = Vec::new();
        if !quota.is_empty() { notes.push(quota); }
        if !cap.enabled { notes.push("Translation isn’t available.".into()); }
        for kind in [Kind::Translate, Kind::Transcribe, Kind::TranscribeTranslate] {
            if !cap.permits(kind) || (kind != Kind::Translate && matches!(allowance, Err(_) | Ok(Some(0)))) { continue }
            if self.sources(kind).is_empty() {
                if kind == Kind::Translate { notes.push("No supported text subtitles.".into()); }
                if kind == Kind::Transcribe { notes.push("No audio tracks available.".into()); }
                continue
            }
            kinds.push(kind);
            lines.push(json!({"label":kind.name(),"more":true}));
        }
        for job in &jobs { lines.push(json!({"label":job.label(),"under":job.detail(),"more":true})); }
        lines.push(json!({"label":"Refresh"}));
        self.panel(json!({"eyebrow":"Subtitle jobs","text":notes.join(" "),"lines":lines}), move |tools, row| {
            let Some(i) = row else { tools.home(); return };
            if let Some(kind) = kinds.get(i) { tools.choose_source(*kind); }
            else if let Some(job) = jobs.get(i - kinds.len()) { tools.run(Action::Refresh(job.clone())); }
            else { tools.run(Action::Browse); }
        });
    }

    fn sources(&self, kind: Kind) -> Vec<Source> {
        if kind != Kind::Translate {
            return list(&self.file["audio_tracks"]).iter().enumerate().filter(|(_, row)| row.is_object())
                .map(|(index, row)| Source { kind, index: index as i64,
                    label: labels::audio_choice_label(row, index), target: String::new() }).collect()
        }
        // Processing takes external-first Watch numbers. A stored ID and
        // a negotiated session ordinal are both unsafe substitutes.
        let rows = list(&self.file["subtitle_tracks"]);
        rows.iter().zip(tracks::combined_subtitle_indexes(rows)).filter_map(|(row, index)| {
            if tracks::catalog_subtitle_unplayable(row) || row["source"] == "downloaded" { return None }
            let codec = text(&row["codec"]).trim().to_ascii_lowercase();
            if row["external"] == true {
                if !matches!(codec.as_str(), "srt" | "subrip" | "webvtt" | "vtt") { return None }
            } else if matches!(codec.as_str(), "pgs" | "pgssub" | "sup" | "hdmv_pgs_subtitle" |
                "dvdsub" | "dvd" | "dvd_subtitle" | "vobsub" | "dvbsub" | "dvb_subtitle") { return None }
            let label = labels::subtitle_labels(row, usize::try_from(index).ok()?);
            Some(Source { kind, index, label: labels::join(&[text(&label["name"]), &labels::subtitle_row_detail(row)]),
                target: String::new() })
        }).collect()
    }

    fn choose_source(&self, kind: Kind) {
        let sources = self.sources(kind);
        let lines: Vec<_> = sources.iter().map(|s| json!({"label":s.description(),"more":true})).collect();
        self.panel(json!({"eyebrow":kind.name(),"text":"Choose the source track.","lines":lines}), move |tools, row| {
            let Some(source) = row.and_then(|i| sources.get(i)) else { tools.run(Action::Browse); return };
            if kind == Kind::Transcribe { tools.confirm(source.clone()); }
            else { tools.target(source.clone()); }
        });
    }

    fn target(&self, source: Source) {
        let contract: Value = serde_json::from_str(include_str!("../../../../settings-contract.json")).unwrap_or_default();
        let tags: Vec<_> = list(&contract["option_sets"]["playback_subtitle_languages"]["options"]).iter()
            .map(|row| language::server_language_tag(text(&row["value"])))
            // The translation service folds other regional prompts to
            // their base language. Only offer variants it preserves.
            .filter(|tag| !tag.is_empty() && (!tag.contains('-')
                || matches!(tag.as_str(), "pt-br" | "pt-pt" | "zh-hans" | "zh-hant" | "es-419"))).collect();
        let lines: Vec<_> = tags.iter().map(|tag| json!({"label":language::language_name(tag),"more":true})).collect();
        self.panel(json!({"eyebrow":"Translate into","lines":lines}), move |tools, row| {
            let Some(tag) = row.and_then(|i| tags.get(i)) else { tools.choose_source(source.kind); return };
            tools.confirm(Source { target: tag.clone(), ..source.clone() });
        });
    }

    fn confirm(&self, source: Source) {
        let target = if source.target.is_empty() { String::new() }
            else { format!(" → {}", language::language_name(&source.target)) };
        self.panel(json!({"eyebrow":source.kind.name(),"at":0,
            "text":"Silo may send audio or text to an AI provider and use quota. Results are shared for this version.",
            "lines":[{"label":"Cancel"},{"label":"Start","under":format!("{}{} · {}",
                source.description(),target,labels::version_short_label(&self.file))}]}), move |tools, row| {
            if row == Some(1) { tools.run(Action::Start(source.clone())); }
            else { tools.choose_source(source.kind); }
        });
    }

    // A job is addressed by ordinal, not a stable source ID. Re-read the
    // exact catalog item before charging quota and reject inventory drift.
    async fn verify_source(&self, revision: u64, kind: Kind) -> Result<()> {
        if !self.current(revision) { return Err(Error::Changed) }
        let page = &self.menu.page;
        let client = page.ui().client();
        let id = text(&self.item["Id"]);
        let watch = titles::read_watch(client, &page.who, id, self.item["LibraryId"].as_str(), &client.device_id()?).await?;
        let content = &watch["content_id"];
        if !self.current(revision) || !(content == id || content.as_u64().is_some_and(|n| n.to_string() == id)) {
            return Err(Error::Changed)
        }
        let field = if kind == Kind::Translate { "subtitle_tracks" } else { "audio_tracks" };
        let choices = page.title.borrow().film.choices.clone();
        let file = super::playback::select_playback_version(&watch, &choices, page.ui().resolution())
            .ok_or(Error::Changed)?;
        if crate::runtime::details::options::file_id(file).as_ref() != Some(&self.menu.file)
            || file[field] != self.file[field] { return Err(Error::Changed) }
        Ok(())
    }

    fn status(&self, job: Job) {
        if job.status == Status::Completed {
            if let Some(id) = job.result_subtitle_id {
                self.menu.saved(id, "Processing finished. Choose the saved track to use it.");
            } else { self.menu.message("Subtitle jobs", "No saved track was reported.", Search::options); }
            return
        }
        let mut lines = vec![json!({"label":"Refresh"})];
        if job.active() { lines.push(json!({"label":"Cancel job","more":true})); }
        // The panel draws its eyebrow on one line. Keep the track and language in the wrapping body.
        let words = format!("{} · {}", job.detail(), job.label());
        self.panel(json!({"eyebrow":"Subtitle job","text":words,"lines":lines}), move |tools, row| match row {
            Some(0) => tools.run(Action::Refresh(job.clone())),
            Some(1) if job.active() => tools.confirm_cancel(job.clone()),
            _ => tools.run(Action::Browse),
        });
    }

    fn confirm_cancel(&self, job: Job) {
        self.panel(json!({"eyebrow":"Cancel this job?","at":0,
            "text":"This may stop processing for other viewers of this version. Saved tracks are kept.",
            "lines":[{"label":"Keep running"},{"label":"Cancel job","under":job.label()}]}), move |tools, row| {
            if row == Some(1) { tools.run(Action::Cancel(job.clone())); }
            else { tools.status(job.clone()); }
        });
    }
}
