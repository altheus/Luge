//! Both Details and in-play jobs use the same Watch ordinals, capability
//! checks and receipt matching. Keep IDs as exact decimal strings.
use super::{client::{Error, Result}, prefs::{labels, language, tracks}};
use serde::Deserialize;
use serde_json::Value;

fn list(v: &Value) -> &[Value] { v.as_array().map(Vec::as_slice).unwrap_or_default() }
fn text(v: &Value) -> &str { v.as_str().unwrap_or_default() }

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

    pub fn key(self) -> &'static str {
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
    pub media_file_id: String,
    pub kind: Kind,
    pub source_index: i64,
    pub target_language: String,
    pub status: Status,
    progress: f64,
    pub result_subtitle_id: Option<String>,
}

fn positive(id: &str) -> bool {
    id.parse::<i64>().is_ok_and(|n| n > 0 && n.to_string() == id)
}

impl Job {
    pub fn parse(value: &Value, file: &str) -> Result<Self> {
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

impl Source {
    pub fn description(&self) -> String {
        let number = format!("Track {}", self.index + 1);
        // Unnamed tracks already carry the fallback number in their label.
        if self.label.split(" · ").next() == Some(number.as_str()) { return self.label.clone() }
        labels::join(&[&number, &self.label])
    }
}

pub(super) fn sources(file: &Value, kind: Kind) -> Vec<Source> {
    if kind != Kind::Translate {
        return list(&file["audio_tracks"]).iter().enumerate().filter(|(_, row)| row.is_object())
            .map(|(index, row)| Source { kind, index: index as i64,
                label: labels::audio_choice_label(row, index), target: String::new() }).collect()
    }
    // Processing takes external-first Watch numbers. A stored ID and
    // a negotiated session ordinal are both unsafe substitutes.
    let rows = list(&file["subtitle_tracks"]);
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

pub(super) fn targets() -> Vec<String> {
    let contract: Value = serde_json::from_str(include_str!("../../settings-contract.json")).unwrap_or_default();
    list(&contract["option_sets"]["playback_subtitle_languages"]["options"]).iter()
        .map(|row| language::server_language_tag(text(&row["value"])))
        // The translation service folds other regional prompts to
        // their base language. Only offer variants it preserves.
        .filter(|tag| !tag.is_empty() && (!tag.contains('-')
            || matches!(tag.as_str(), "pt-br" | "pt-pt" | "zh-hans" | "zh-hant" | "es-419"))).collect()
}

pub(super) fn capability(data: Value) -> Result<Option<Capability>> {
    let cap: Capability = serde_json::from_value(data).map_err(|_| Error::invalid())?;
    if cap.revision.trim().is_empty() { return Err(Error::invalid()) }
    Ok((cap.permits(Kind::Translate) || cap.permits(Kind::Transcribe)).then_some(cap))
}

pub(super) fn allowance(data: &Value) -> Result<Option<u64>> {
    let limited = data["limited"].as_bool().ok_or_else(Error::invalid)?;
    if !limited { return Ok(None) }
    let limit = data["limit"].as_u64().ok_or_else(Error::invalid)?;
    let used = data["used"].as_u64().ok_or_else(Error::invalid)?;
    let remaining = data["remaining"].as_u64().ok_or_else(Error::invalid)?;
    if remaining != limit.saturating_sub(used) { return Err(Error::invalid()) }
    Ok(Some(remaining))
}

pub(super) fn inspected(data: &Value, prior: &Job) -> Result<Job> {
    let mut next = Job::parse(&data["job"], &prior.media_file_id)?;
    if next.id != prior.id || next.kind != prior.kind || next.target_language != prior.target_language
        || (next.kind != Kind::Translate && next.source_index != prior.source_index)
    { return Err(Error::invalid()) }
    // A reused translation echoes the requested ordinal on POST, but
    // GET returns the original ordinal. Keep the confirmed display
    // number. Only a fresh Watch selection can authorize a new POST.
    next.source_index = prior.source_index;
    Ok(next)
}

pub(super) fn created(data: &Value, file: &str, source: &Source) -> Result<(Job, bool)> {
    let job = Job::parse(&data["job"], file)?;
    let attached = data["live_delivery_attached"].as_bool().ok_or_else(Error::invalid)?;
    if job.kind != source.kind || job.source_index != source.index
        || !job.target_language.eq_ignore_ascii_case(&source.target) { return Err(Error::invalid()) }
    Ok((job, attached))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn caption_receipts_require_attachment_state_and_exact_source() {
        let source = Source { kind: Kind::Translate, index: 2, label: String::new(), target: "fr".into() };
        let mut data = json!({"job":{"id":"9007199254740995","media_file_id":"112","kind":"translate",
            "source_index":2,"target_language":"fr","progress":0.0,"status":"pending"}});
        assert!(created(&data, "112", &source).is_err());
        data["live_delivery_attached"] = true.into();
        let (prior, attached) = created(&data, "112", &source).unwrap();
        assert!(attached);
        assert!(created(&data, "113", &source).is_err());
        data["live_delivery_attached"] = false.into();
        assert!(!created(&data, "112", &source).unwrap().1);
        data["job"]["source_index"] = 1.into();
        assert!(created(&data, "112", &source).is_err());
        assert_eq!(inspected(&data, &prior).unwrap().source_index, 2);
        data["job"]["id"] = "9007199254740996".into();
        assert!(inspected(&data, &prior).is_err());
    }
}
