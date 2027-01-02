//! Explicit picks are optimistic and serialized per viewer and series.
//! The dispatcher owns session identity, transport and the readiness timer.
//! No session credentials or response futures live here.
use super::{language::server_language_tag, project, settings, tracks, word};
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};

const LANGUAGE: &str = "playback.subtitle_language";
pub(crate) const FALLBACK: &str = "playback.subtitle_fallback_language";
const MODE: &str = "playback.subtitle_mode";
const FORCED: &str = "playback.show_forced_subtitles";
pub(crate) const KEYS: [&str; 3] = [LANGUAGE, MODE, FORCED];
pub(crate) const READY_TIMEOUT_MS: u32 = 1000;

pub(crate) fn is_preference_key(key: &str) -> bool { KEYS.contains(&key) }

fn pick(index: i64, signature: Option<Value>) -> Value {
    let Some(signature) = signature else {
        return json!({"subtitle_track_index":-1, "subtitle_language":"", "subtitle_mode":"off"});
    };
    let tag = server_language_tag(signature["language"].as_str().unwrap_or_default());
    json!({"subtitle_track_index":index.max(0), "subtitle_mode":"always",
        "subtitle_language":tag, "track_signature":signature})
}

pub(crate) fn catalog_choice(track: Option<&Value>, index: i64) -> Value {
    let Some(track) = track else { return pick(-1, None) };
    let source = track["source"].as_str().filter(|s| !s.is_empty())
        .unwrap_or(if track["external"] == true { "external" } else { "embedded" });
    let mut signature = json!({
        "source":source, "forced":track["forced"] == true,
        "hearing_impaired":track["hearing_impaired"] == true
    });
    if let Some(label) = word(&track["title"]).or_else(|| word(&track["embedded_title"])) {
        signature["label"] = label.into();
    }
    for key in ["codec", "language"] {
        if let Some(value) = word(&track[key]) { signature[key] = value.into(); }
    }
    pick(index, Some(signature))
}

pub(crate) fn inventory_choice(track: Option<&Value>) -> Value {
    let Some(track) = track else { return pick(-1, None) };
    let signature = project(track, &["source", "label", "codec", "language", "forced", "hearing_impaired"]);
    pick(track["combined_index"].as_i64().unwrap_or_default(), Some(signature))
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) struct Viewer(u64);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Read {
    viewer: Viewer,
    revision: u64,
}

#[derive(PartialEq, Eq, Debug)]
pub(crate) enum Ready {
    Cached,
    Wait(Read),
    Load(Read),
}

#[derive(Clone, Debug)]
pub(crate) struct Write {
    viewer: Viewer,
    id: String,
    revision: u64,
    pub(crate) request: Value,
}

#[derive(Default)]
struct Series {
    // None in the queue means Auto (DELETE). A saved Auto is distinct from
    // no history until a watch read starts strictly after the confirmation.
    pending: VecDeque<(u64, Option<Value>)>,
    confirmed: Option<(f64, Option<Value>)>,
}

impl Series {
    fn next(&self, viewer: Viewer, id: &str) -> Option<Write> {
        let (revision, pick) = self.pending.front()?;
        let path = format!("/subtitle-prefs/{}", settings::encode(id, false));
        let request = match pick {
            Some(pick) => json!({"path":path,"method":"PUT","body":pick.to_string()}),
            None => json!({"path":path,"method":"DELETE"}),
        };
        Some(Write { viewer, id: id.into(), revision: *revision, request })
    }

    fn recent(&self, read_at: Option<f64>) -> Option<&Option<Value>> {
        if let Some((_, latest)) = self.pending.back() { return Some(latest) }
        let (saved, value) = self.confirmed.as_ref()?;
        if read_at.is_some_and(|start| start > *saved) { None } else { Some(value) }
    }
}

#[derive(Default)]
struct Preferences {
    temporary: bool,
    defaults: Option<Value>,
    revision: u64,
    applied: u64,
    loading: Option<Read>,
    series: HashMap<String, Series>,
}

impl Preferences {
    fn start(&mut self, viewer: Viewer) -> Read {
        self.revision += 1;
        let read = Read { viewer, revision: self.revision };
        self.loading = Some(read);
        read
    }

    fn context(&self, detail: &Value) -> Option<Value> {
        let id = detail["series_id"].as_str().filter(|s| !s.is_empty()).or_else(|| detail["content_id"].as_str());
        let recent = id.and_then(|id| self.series.get(id)).and_then(|s| s.recent(detail["readAt"].as_f64()));
        let pick = match recent {
            Some(None) => return self.defaults.clone(),
            Some(Some(value)) => Some(value),
            None => None,
        };
        let language = detail["effective_subtitle_language"].as_str();
        let mode = detail["effective_subtitle_mode"].as_str();
        let forced = detail["effective_show_forced_subtitles"].as_bool();
        let signature = detail.get("effective_subtitle_track_signature");
        if self.defaults.is_none() && pick.is_none() && language.is_none()
            && mode.is_none_or(str::is_empty) && forced != Some(true)
            && signature.is_none_or(Value::is_null) {
            return None;
        }
        let defaults = self.defaults.as_ref().unwrap_or(&Value::Null);
        // A blank language on /watch is explicit. Blank settings mean unset.
        let wanted = pick.and_then(|p| word(&p["subtitle_language"]))
            .or_else(|| language.map(str::trim)).or_else(|| defaults["preferredLanguage"].as_str());
        let mode = pick.and_then(|p| word(&p["subtitle_mode"]))
            .or_else(|| word(&detail["effective_subtitle_mode"])).or_else(|| defaults["mode"].as_str());
        let forced = forced.or_else(|| defaults["showForced"].as_bool()).unwrap_or(true);
        let mut context = json!({"preferredLanguage":wanted, "mode":mode, "showForced":forced});
        let signature = match pick { Some(p) => p.get("track_signature"), None => signature };
        if let Some(value) = signature { context["signature"] = value.clone(); }
        if let Some(fallback) = word(&detail["effective_subtitle_fallback_language"]) {
            context["fallbackLanguage"] = fallback.into();
        }
        Some(context)
    }
}

type Profile = (String, String, Option<String>);

#[derive(Default)]
pub(crate) struct Viewers {
    next: u64,
    profiles: HashMap<Profile, Viewer>,
    lanes: HashMap<Viewer, Preferences>,
}

impl Viewers {
    /// Call once per temporary lane and retain the handle until end_loan.
    /// Two separately borrowed sessions may have identical JSON. Permanent
    /// sessions reuse their slot across refreshes within the same generation.
    pub(crate) fn viewer(&mut self, who: &Value) -> Option<Viewer> {
        let temporary = !who["temporary"].is_null();
        let profile = (who["serverUrl"].as_str()?.to_owned(), who["userId"].as_str()?.to_owned(),
            who["profileId"].as_str().map(str::to_owned));
        if !temporary {
            if let Some(viewer) = self.profiles.get(&profile) { return Some(*viewer) }
        }
        self.next += 1;
        let viewer = Viewer(self.next);
        if !temporary { self.profiles.insert(profile, viewer); }
        self.lanes.insert(viewer, Preferences { temporary, ..Preferences::default() });
        Some(viewer)
    }

    pub(crate) fn end_loan(&mut self, viewer: Viewer) {
        if self.lanes.get(&viewer).is_some_and(|p| p.temporary) { self.lanes.remove(&viewer); }
    }

    pub(crate) fn forget(&mut self) {
        self.profiles.clear();
        self.lanes.clear();
    }

    pub(crate) fn load(&mut self, viewer: Viewer) -> Option<Read> {
        Some(self.lanes.get_mut(&viewer)?.start(viewer))
    }

    /// Wait or Load uses READY_TIMEOUT_MS. Timing out does not cancel the
    /// pending read, which may still update defaults for the next play.
    pub(crate) fn ready(&mut self, viewer: Viewer) -> Option<Ready> {
        let state = self.lanes.get_mut(&viewer)?;
        if let Some(read) = state.loading { return Some(Ready::Wait(read)) }
        if state.defaults.is_some() && !state.temporary { return Some(Ready::Cached) }
        Some(Ready::Load(state.start(viewer)))
    }

    /// Pass effective_rows on success, None on failure.
    pub(crate) fn loaded(&mut self, read: Read, rows: Option<&Value>) {
        let Some(state) = self.lanes.get_mut(&read.viewer) else { return };
        if state.loading == Some(read) { state.loading = None; }
        let Some(rows) = rows else { return };
        if read.revision <= state.applied { return }
        state.defaults = Some(json!({
            "preferredLanguage":word(&rows[LANGUAGE]["value"]),
            "mode":word(&rows[MODE]["value"]),
            "showForced":rows[FORCED]["value"] != false
        }));
        state.applied = read.revision;
    }

    pub(crate) fn context(&self, viewer: Viewer, detail: &Value) -> Option<Value> {
        self.lanes.get(&viewer)?.context(detail)
    }

    pub(crate) fn profile_language(&self, viewer: Viewer, detail: &Value) -> Option<String> {
        word(&self.context(viewer, detail)?["preferredLanguage"]).map(str::to_owned)
    }

    pub(crate) fn auto_input(&self, viewer: Viewer, detail: &Value, file: &Value, audio_index: Option<i64>) -> Option<Value> {
        tracks::auto_subtitle_input(self.context(viewer, detail), file, audio_index)
    }

    /// Submit only explicit choices. None requests Auto. An already busy
    /// series dispatches the new request from completed, never in parallel.
    pub(crate) fn remember(&mut self, viewer: Viewer, id: &str, choice: Option<Value>) -> Option<Write> {
        let state = self.lanes.get_mut(&viewer)?;
        state.revision += 1;
        let entry = state.series.entry(id.into()).or_default();
        entry.pending.push_back((state.revision, choice));
        if entry.pending.len() == 1 { entry.next(viewer, id) } else { None }
    }

    /// Acknowledgement time is on the same monotonic clock as watch.readAt.
    /// On failure pass None. A late reply cannot touch a new viewer's queue.
    pub(crate) fn completed(&mut self, write: Write, saved: Option<f64>) -> Option<Write> {
        let state = self.lanes.get_mut(&write.viewer)?;
        let entry = state.series.get_mut(&write.id)?;
        if entry.pending.front()?.0 != write.revision { return None }
        let (_, pick) = entry.pending.pop_front()?;
        if let Some(at) = saved { entry.confirmed = Some((at, pick)); }
        entry.next(write.viewer, &write.id)
    }
}
