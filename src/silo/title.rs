//! The title page, its files and the choices shared with other episodes.
//! The catalog item already contains the credits, trailers and facts. Keep
//! those together with the card through the viewer check in the core.
use super::{Access, Client, Failure, Profile, Request, Result, catalog, id, list, low, segment, text, valid_id};
use serde::Deserialize;
use serde_json::{json, Value};

mod details;
#[cfg(test)]
mod tests;

const IMAGES: &str = "/images/capabilities";
const WATCH: &str = "/watch/:id";
const MARKERS: &str = "/markers/items/:id";
const SIMILAR: &str = "/recommendations/similar/:id";
const RATING: &str = "/ratings/:id";
pub(super) const AUDIO: &str = "/audio-prefs/:id";

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub(super) enum Operation {
    TitleDetails { access: String, profile: Profile, id: String, library: Option<String>, photo: Option<Photo>, #[serde(default, rename = "logoWidth")] logo_width: bool },
    PhotoWidths { access: String, profile: Profile },
    Watch { access: String, profile: Profile, id: String, library: Option<String>, device: String },
    Markers { access: String, profile: Profile, id: String },
    Similar { access: String, profile: Profile, id: String, #[serde(default, rename = "logoWidth")] logo_width: bool },
    RateTitle { access: String, profile: Profile, id: String, rating: f64 },
    ClearSeriesAudio { access: String, profile: Profile, id: String },
    SeriesAudio { access: String, profile: Profile, id: String, index: i64, track: Value },
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Photo { Page, Player }

impl Client<'_> {
    pub(super) fn title(&self, op: Operation) -> Result<Value> {
        use Operation::*;
        match op {
            PhotoWidths { access, profile } => {
                match self.json(IMAGES, IMAGES, Request::Get, Access::Viewer(&access, &profile)) {
                    Ok(caps) => Ok(json!(caps["state"] == "available" && caps["slot_width_params"].get("photo").is_some())),
                    Err(e) if e.status == 404 => Ok(false.into()),
                    Err(e) => Err(e),
                }
            }
            TitleDetails { access, profile, id, library, photo, logo_width } => {
                // film.rs and Plyn's web_cast.rs draw different circles.
                let width = photo.map(|p| match p { Photo::Page => 200, Photo::Player => 124 });
                let item = self.item(Access::Viewer(&access, &profile), &id, library, width, logo_width)?;
                Ok(details::page(self.server, item))
            }
            Watch { access, profile, id, library, device } => {
                let url = catalog::scoped(format!("/watch/{}", segment(WATCH, &id)?), library);
                let mut watch = self.json(WATCH, &url, Request::Watch(device), Access::Viewer(&access, &profile))?;
                if !watch.is_object() { return Err(Failure::invalid(WATCH)) }
                if watch["versions"].is_null() { watch["versions"] = json!([]); }
                let files = watch["versions"].as_array_mut().ok_or_else(|| Failure::invalid(WATCH))?;
                for file in files {
                    if !file.is_object() { return Err(Failure::invalid(WATCH)) }
                    if !file["duration_seconds"].is_null() { file["duration"] = file["duration_seconds"].clone() }
                }
                Ok(watch)
            }
            Markers { access, profile, id } => {
                let url = format!("/markers/items/{}", segment(MARKERS, &id)?);
                match self.json(MARKERS, &url, Request::Get, Access::Viewer(&access, &profile)) {
                    Err(e) if e.status == 404 => Ok(Value::Null),
                    other => other,
                }
            }
            Similar { access, profile, id: source, logo_width } => {
                let mut url = format!("/recommendations/similar/{}?limit=12", segment(SIMILAR, &source)?);
                if logo_width { url.push_str(&format!("&logo_width={}", crate::TITLE_LOGO_WIDTH)); }
                let mut rows = self.json(SIMILAR, &url, Request::Get, Access::Viewer(&access, &profile))?;
                if !rows.is_array() { rows = rows.get_mut("items").ok_or_else(|| Failure::invalid(SIMILAR))?.take() }
                let items = rows.as_array_mut().ok_or_else(|| Failure::invalid(SIMILAR))?;
                items.retain(|row| {
                    let key = id(if row["content_id"].is_null() { &row["id"] } else { &row["content_id"] });
                    valid_id(&key) && key != source
                });
                Ok(rows)
            }
            RateTitle { access, profile, id, rating } => {
                let url = format!("/ratings/{}", segment(RATING, &id)?);
                let change = if rating <= 0.0 { Request::Delete } else {
                    Request::PutJson(json!({"rating":rating.round().clamp(1.0, 10.0) as u8}))
                };
                self.json(RATING, &url, change, Access::Viewer(&access, &profile))
            }
            ClearSeriesAudio { access, profile, id } => {
                let url = format!("/audio-prefs/{}", segment(AUDIO, &id)?);
                self.json(AUDIO, &url, Request::Delete, Access::Viewer(&access, &profile))
            }
            SeriesAudio { access, profile, id, index, track } => {
                let url = format!("/audio-prefs/{}", segment(AUDIO, &id)?);
                if index < -1 || !track.is_object() { return Err(Failure::invalid(AUDIO)) }
                self.json(AUDIO, &url, Request::PutJson(audio(index, &track)), Access::Viewer(&access, &profile))
            }
        }
    }
}

/// A signature describes the probed track even if it moves to another
/// position in a later episode. Its default flag is not a viewer preference.
fn audio(index: i64, track: &Value) -> Value {
    let language = low(&track["language"]).replace('_', "-");
    let mut parts = language.split('-');
    let first = parts.next().unwrap();
    let spoken = !matches!(first, "und" | "mul" | "mis" | "zxx")
        && ((matches!(first.len(), 2 | 3) && first.bytes().all(|b| b.is_ascii_alphabetic()))
            || (matches!(first, "i" | "x") && language.contains('-')))
        && parts.all(|s| (1..=8).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric()));
    let mut value = json!({"audio_track_index":index, "audio_language":if spoken { language.as_str() } else { "" }});
    let mut signature = serde_json::Map::new();
    for field in ["language", "title", "embedded_title", "codec", "layout"] {
        let v = text(&track[field]);
        if !v.is_empty() { signature.insert(field.into(), v.into()); }
    }
    if let Some(channels) = track["channels"].as_u64().filter(|n| *n > 0) {
        signature.insert("channels".into(), channels.into());
    }
    if !signature.is_empty() { value["track_signature"] = Value::Object(signature); }
    value
}

#[cfg(test)]
#[test]
fn a_reordered_series_mix_must_survive_the_real_preference_wire_format() {
    for (field, a, b) in [
        ("audio_description", json!(false), json!(true)),
        ("profile", json!("DTS-HD MA"), json!("DTS")),
        ("sample_rate", json!(48000), json!(96000)),
        ("commentary", json!(true), json!(false)),
    ] {
        let mut chosen = json!({"codec":"dts","title":"English","language":"en","channels":6});
        let mut other = chosen.clone();
        chosen[field] = a.clone();
        other[field] = b;
        let mut sent = audio(0, &chosen);
        let episode = json!({"audio_tracks":[other, chosen]});
        // The server's audio preference contract cannot store these fields.
        // Its reduced signature must not turn a reorder into a false match.
        assert!(sent["track_signature"].get(field).is_none());
        assert_eq!(super::pick::saved_sound(&episode, &sent), None, "{field}");
        sent["track_signature"][field] = a;
        assert_eq!(super::pick::saved_sound(&episode, &sent), Some(1), "{field}");
    }
}
