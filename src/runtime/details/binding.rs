//! A manual choice follows its original row across reads, even when Back
//! has cleared the Watch preview. Keep the identity out of player choices.
use super::{list, options::file_id, playback, Title, Value};
use crate::runtime::prefs::tracks;

pub(super) struct Binding {
    pub(super) file: String,
    read_at: Option<f64>,
    audio: Option<Value>,
    subtitle: Option<Value>,
}

// Count the indexes as the player resolves them, including the fallback
// ordinal of a row without an explicit index. Never offer an ambiguous ID.
pub(super) fn selectable_audio(file: &Value) -> impl Iterator<Item = (usize, i64, &Value)> {
    let rows = list(&file["audio_tracks"]);
    let mut counts = std::collections::HashMap::new();
    for (i, row) in rows.iter().enumerate() {
        *counts.entry(crate::silo::index(row, i)).or_insert(0usize) += 1;
    }
    rows.iter().enumerate().filter_map(move |(i, row)| {
        let id = if row["index"].is_null() { i as i64 } else { tracks::audio_id(&row["index"])? };
        (counts.get(&id) == Some(&1)).then_some((i, id, row))
    })
}

fn audio_rows(file: &Value) -> impl Iterator<Item = (i64, &Value)> {
    selectable_audio(file).map(|(_, id, track)| (id, track))
}

fn subtitle_rows(file: &Value) -> impl Iterator<Item = (i64, &Value)> {
    let rows = list(&file["subtitle_tracks"]);
    tracks::combined_subtitle_indexes(rows).into_iter().zip(rows)
}

fn unique<'a>(rows: impl Iterator<Item = (i64, &'a Value)>, wanted: Option<&Value>) -> Option<i64> {
    let wanted = wanted?;
    let mut matched = rows.filter(|(_, row)| *row == wanted);
    let id = matched.next()?.0;
    matched.next().is_none().then_some(id)
}

// This identity is local to the host. A room shares the file, never
// a viewer's track number, preference or catalogue metadata.
pub(crate) struct RoomMix {
    file: String,
    audio: Value,
}

impl RoomMix {
    pub(crate) fn resolve(&self, file: &Value) -> Option<i64> {
        if file_id(file).as_ref() != Some(&self.file) { return None }
        unique(audio_rows(file), Some(&self.audio))
    }
}

impl Title {
    pub(super) fn room_mix(&self) -> Option<RoomMix> {
        let binding = self.track_file.as_ref()?;
        Some(RoomMix { file: binding.file.clone(), audio: binding.audio.clone()? })
    }
}

impl Binding {
    pub(super) fn from_menu(watch: &Value, id: Option<&str>, choices: &Value) -> Option<Self> {
        if choices["audioIndex"].is_null() && choices["subtitleIndex"].is_null() { return None }
        let id = id?;
        let file = tracks::selected_version(watch, &Value::from(id))?;
        let audio = audio_rows(file).find(|(i, _)| choices["audioIndex"] == *i).map(|(_, t)| t.clone());
        let subtitle = subtitle_rows(file).find(|(i, _)| choices["subtitleIndex"] == *i).map(|(_, t)| t.clone());
        Some(Self { file: id.into(), read_at: watch["readAt"].as_f64(), audio, subtitle })
    }

    pub(super) fn apply(&self, watch: &Value, file: &Value, choices: &mut Value) {
        // The menu ordinal still identifies an exact row on its own read.
        // A later read has to establish a unique match, even on the same file.
        if self.read_at.is_some() && self.read_at == watch["readAt"].as_f64() { return }
        if !choices["audioIndex"].is_null() {
            let found = unique(audio_rows(file), self.audio.as_ref());
            if let Some(id) = found {
                choices["audioIndex"] = id.into();
            } else {
                choices.as_object_mut().unwrap().remove("audioIndex");
            }
        }
        if !choices["subtitleIndex"].is_null() {
            if let Some(id) = unique(subtitle_rows(file), self.subtitle.as_ref()) {
                choices["subtitleIndex"] = id.into();
            } else {
                choices.as_object_mut().unwrap().remove("subtitleIndex");
                choices["subtitleOff"] = true.into();
            }
        }
    }
}

impl Title {
    pub(super) fn track_notice(&self, watch: &Value, cap: u32) -> Option<&'static str> {
        let binding = self.track_file.as_ref()?;
        let file = playback::select_playback_version(watch, &self.film.choices, cap)?;
        if file_id(file).as_ref() != Some(&binding.file) { return None }
        let mut next = self.film.choices.clone();
        binding.apply(watch, file, &mut next);
        let lost = |key: &str| !self.film.choices[key].is_null() && next[key].is_null();
        match (lost("audioIndex"), lost("subtitleIndex")) {
            (true, true) => Some("Tracks changed. Audio is on Auto and captions are off."),
            (true, false) => Some("The audio track changed. Audio is on Auto."),
            (false, true) => Some("The subtitle track changed. Captions are off."),
            _ => None,
        }
    }
}

#[test]
fn room_audio_requires_one_match_on_the_host_file() {
    use serde_json::json;
    let mix = RoomMix { file:"7".into(), audio:json!({"language":"en","title":"Commentary"}) };
    let other = json!({"language":"en","title":"Original"});
    let file = |id:i32, rows:Value| json!({"file_id":id,"audio_tracks":rows});
    assert_eq!(mix.resolve(&file(7,json!([other,mix.audio]))),Some(1));
    assert_eq!(mix.resolve(&file(7,json!([mix.audio,other]))),Some(0));
    assert_eq!(mix.resolve(&file(8,json!([other,mix.audio]))),None);
    assert_eq!(mix.resolve(&file(7,json!([other]))),None);
    assert_eq!(mix.resolve(&file(7,json!([mix.audio,mix.audio]))),None);
}
