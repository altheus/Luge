//! Projections for the existing native selectors. Keep file metadata used
//! in a request separate from the original catalog record used for display.
use super::{labels, list, project, word};
use serde_json::{json, Value};

pub(crate) fn combined_subtitle_indexes(tracks: &[Value]) -> Vec<i64> {
    let mut external = 0;
    let mut embedded = tracks.iter().filter(|t| t["external"] == true).count() as i64;
    tracks.iter().map(|t| {
        let next = if t["external"] == true { &mut external } else { &mut embedded };
        let index = *next;
        *next += 1;
        index
    }).collect()
}

pub(crate) fn catalog_subtitle_unplayable(track: &Value) -> bool {
    !crate::silo::catalog_caption_supported(track)
}

pub(crate) fn catalog_auto_subtitle_candidates(tracks: &[Value]) -> Vec<Value> {
    tracks.iter().zip(combined_subtitle_indexes(tracks)).map(|(track, id)| {
        let mut row = project(track, &["language", "codec", "forced"]);
        if let Some(value) = track.get("hearing_impaired") { row["hearingImpaired"] = value.clone(); }
        let source = if track["source"] == "downloaded" { "downloaded" }
            else if track["external"] == true { "external" } else { "embedded" };
        row["source"] = source.into();
        if let Some(title) = word(&track["title"]).or_else(|| track["embedded_title"].as_str().map(str::trim)) {
            row["title"] = title.into();
        }
        row["unplayable"] = catalog_subtitle_unplayable(track).into();
        row["selectionIndex"] = id.into();
        row
    }).collect()
}

// JSON 6 and 6.0 name the same track. Reject values outside the range
// where the page and native side can represent the same integer exactly.
pub(crate) fn audio_id(value: &Value) -> Option<i64> {
    let n = value.as_f64()?;
    ((0.0..=9_007_199_254_740_991.0).contains(&n) && n.fract() == 0.0).then(|| n as i64)
}

fn audio_row(tracks: &[Value], id: i64) -> Option<usize> {
    tracks.iter().enumerate().position(|(i, track)| {
        // Only a missing or null index authorizes the legacy row ordinal.
        let index = &track["index"];
        if index.is_null() { i as i64 == id } else { audio_id(index) == Some(id) }
    })
}

/// Use the language of the actual selection for subtitle matching only.
/// A manual track without a language must not inherit another track's tag.
pub(crate) fn start_audio_language(file: &Value, audio_index: Option<i64>) -> Option<Value> {
    let tracks = list(&file["audio_tracks"]);
    if let Some(index) = audio_index.and_then(|id| audio_row(tracks, id)) {
        return tracks[index].get("language").cloned();
    }
    if let Some(tag) = word(&file["effective_audio_language"]) { return Some(tag.into()) }
    let track = audio_id(&file["effective_audio_track_index"])
        .and_then(|id| audio_row(tracks, id)).map(|i| &tracks[i])
        .or_else(|| tracks.iter().find(|t| t["default"] == true)).or_else(|| tracks.first())?;
    track.get("language").cloned()
}

/// The caller submits this to titles("subtitle", ...). None means no
/// preference context at all and must stay absent in a dress message.
pub(crate) fn auto_subtitle_input(context: Option<Value>, file: &Value, audio_index: Option<i64>) -> Option<Value> {
    let context = context?;
    let tracks = catalog_auto_subtitle_candidates(list(&file["subtitle_tracks"]));
    Some(auto_input(context, file, audio_index, tracks))
}

/// Watch only describes the preview. At start the server can add downloads,
/// change sidecars or withhold a format. Keep its actual player indices.
pub(crate) fn session_subtitle_input(context: Value, file: &Value, audio_index: Option<i64>, inventory: &[Value]) -> Value {
    let tracks = inventory.iter().filter_map(|track| {
        let id = track["combined_index"].as_i64().filter(|n| *n >= 0)?;
        if track["unplayable"] == true { return None }
        let mut row = project(track, &["language", "codec", "forced", "source"]);
        row["selectionIndex"] = id.into();
        if let Some(title) = track.get("label") { row["title"] = title.clone(); }
        if let Some(hearing) = track.get("hearing_impaired") { row["hearingImpaired"] = hearing.clone(); }
        Some(row)
    }).collect();
    auto_input(context, file, audio_index, tracks)
}

fn auto_input(mut context: Value, file: &Value, audio_index: Option<i64>, tracks: Vec<Value>) -> Value {
    if let Some(tag) = start_audio_language(file, audio_index) { context["audioLanguage"] = tag; }
    json!({"for":context, "tracks":tracks})
}

pub(crate) fn resolve_auto_subtitle<'a>(tracks: &'a [Value], selected: &Value) -> Option<&'a Value> {
    let id = selected.as_i64()?;
    tracks.iter().find(|t| t["selectionIndex"].as_i64() == Some(id) && t["unplayable"] != true)
}

/// None is an omitted index. A native null or unusable result means -1.
pub(crate) fn auto_subtitle_index(input: Option<&Value>, selected: &Value) -> Option<i64> {
    let rows = list(&input?["tracks"]);
    Some(resolve_auto_subtitle(rows, selected).and_then(|t| t["selectionIndex"].as_i64()).unwrap_or(-1))
}

/// Native seriesAudio expects the catalog ordinal from the panel, or the
/// supplied inventory index for a live pick. Never derive it from a label.
pub(crate) fn audio_preference(id: &str, track: &Value, ordinal: &Value) -> Value {
    let index = audio_id(ordinal).unwrap_or(-1);
    json!({"op":"seriesAudio","id":id,"track":track,"index":index})
}

pub(crate) fn change_version(choices: &Value, file_id: Option<&Value>) -> Value {
    let mut next = choices.clone();
    if let Some(fields) = next.as_object_mut() {
        for key in ["fileId", "audioIndex", "subtitleIndex", "storedSubtitle"] { fields.remove(key); }
    }
    if let Some(id) = file_id { next["fileId"] = id.clone(); }
    next
}

pub(crate) fn preferred_resolution(value: &Value) -> u32 {
    let text = value.as_str().unwrap_or_default().to_ascii_lowercase();
    for (i, _) in text.match_indices('p') {
        let digits = text.as_bytes()[..i].iter().rev().take(4).take_while(|b| b.is_ascii_digit()).count();
        if digits >= 3 {
            let lines = text[i-digits..i].parse::<u32>().unwrap_or_default();
            if lines > 0 { return lines.min(2160) }
            break;
        }
    }
    2160
}

// Start, edition and version selection must see the same part identity.
// Empty reads still carry useful progress for the start decision.
pub(crate) fn selection_watch(watch: &Value) -> Value {
    let mut slim = project(watch, &["playback_variants", "user_data"]);
    slim["versions"] = Value::Array(list(&watch["versions"]).iter().map(|file| {
        let mut row = project(file, &["file_id", "edition_key", "edition_raw", "resolution", "file_size", "bitrate", "hdr",
            "duration", "duration_seconds", "presentation_kind", "presentation_group_key",
            "presentation_part_index", "presentation_part_total"]);
        if let Some(video) = list(&file["video_tracks"]).first() {
            row["video_tracks"] = json!([project(video, &["width", "height", "bitrate"])]);
        }
        row
    }).collect());
    slim
}

pub(crate) fn version_input(watch: &Value, choices: &Value, cap: u32) -> Option<Value> {
    if list(&watch["versions"]).is_empty() { return None }
    Some(json!({"cap":cap,"choices":choices,"watch":selection_watch(watch)}))
}

pub(crate) fn selected_version<'a>(watch: &'a Value, selected: &Value) -> Option<&'a Value> {
    let id = selected.as_str()?;
    list(&watch["versions"]).iter().find(|file| match &file["file_id"] {
        Value::String(s) => s == id,
        Value::Number(n) => n.to_string() == id,
        _ => false,
    })
}

pub(crate) fn choice_summary(file: Option<&Value>, choices: &Value, auto_subtitle: Option<i64>) -> Value {
    let off = choices["subtitleOff"] == true;
    let Some(file) = file else {
        return json!({"version":"Auto","audio":"Auto","subtitles":if off { "Off" } else { "Auto" }});
    };
    let auto = |label: &str| labels::join(&["Auto", label]);
    let version = labels::version_short_label(file);
    let version = if choices["fileId"].is_null() { auto(&version) } else { version };
    let sound = list(&file["audio_tracks"]);
    let audio = audio_id(&choices["audioIndex"]).and_then(|id| audio_row(sound, id))
        .map(|row| labels::audio_choice_label(&sound[row], row)).unwrap_or_else(|| "Auto".into());
    let subtitles = if off { "Off".to_owned() } else {
        let explicit = choices["subtitleIndex"].as_i64();
        let index = explicit.or(auto_subtitle);
        let tracks = list(&file["subtitle_tracks"]);
        let row = combined_subtitle_indexes(tracks).iter().position(|&id| Some(id) == index);
        let label = if let Some(row) = row {
            let text = labels::subtitle_labels(&tracks[row], row);
            labels::join(&[text["name"].as_str().unwrap(), text["second"].as_str().unwrap(),
                text["flags"].as_str().unwrap()])
        } else if index == Some(-1) { "None".to_owned() } else { String::new() };
        if explicit.is_none() { auto(&label) } else if label.is_empty() { "Auto".into() } else { label }
    };
    json!({"version":version,"audio":audio,"subtitles":subtitles})
}

/// Keep the viewer generation next to the cap. A session refresh is not a
/// generation change. The same forget event that drops watches resets both.
#[derive(Default)]
pub(crate) struct Resolution {
    generation: u64,
    cap: Option<u32>,
    loading: bool,
    confirmed_during_load: bool,
}

impl Resolution {
    pub(crate) fn cap(&self) -> u32 { self.cap.unwrap_or(2160) }
    pub(crate) fn pending(&self) -> bool { self.loading }

    pub(crate) fn retire(&mut self) { self.generation += 1; }

    pub(crate) fn reload(&mut self) -> u64 {
        self.retire();
        self.loading = true;
        self.confirmed_during_load = false;
        self.generation
    }

    pub(crate) fn begin(&self) -> u64 { self.generation }

    pub(crate) fn accept(&mut self, value: &Value) {
        if matches!(value.as_str(), Some("auto" | "original" | "480p" | "720p" | "1080p" | "2160p")) {
            self.cap = Some(preferred_resolution(value));
            // Supersede just the quality row, not the accompanying video switches.
            self.confirmed_during_load = self.loading;
        }
    }

    pub(crate) fn loaded(&mut self, generation: u64, rows: Option<&Value>) {
        if generation != self.generation { return }
        self.loading = false;
        let Some(rows) = rows else { return };
        if !self.confirmed_during_load { self.accept(&rows["playback.preferred_quality"]["value"]); }
        // An empty successful read settles launch, but cannot lift a known limit.
        self.cap.get_or_insert(2160);
    }

    pub(crate) fn forget(&mut self) {
        self.retire();
        self.cap = None;
        self.loading = false;
        self.confirmed_during_load = false;
    }
}
