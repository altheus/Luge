//! V2 request projections. The dispatcher supplies the session separately.
//! Body is the JSON string for requestV2, omitted entirely for reads/deletes.
use super::{list, style};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::fmt::Write;

pub(crate) const CONTRACT: &str = "/settings/contract";
pub(crate) const ACCOUNT: &str = "/account/me";
pub(crate) const METADATA_AI: &str = "/capabilities/metadata-ai";
pub(crate) const OVERLAY_CONFIG: &str = "/settings/overlay-config";
pub(crate) const OVERLAYS: &str = "ui.card_overlays";
pub(crate) const CUSTOM: &str = "ui.custom_card_overlays";
pub(crate) const OVERLAY_KEY: &str = "ui.card_overlays_enabled";
const DEVICE_STYLE: &str = "/settings/device/subtitle-appearance";
const PROFILE_STYLE: &str = "playback.subtitle_appearance";

pub(crate) fn account_role(reply: &Value) -> &str {
    reply["role"].as_str().filter(|s| !s.is_empty())
        .or_else(|| reply["user"]["role"].as_str()).unwrap_or_default()
}

pub(crate) fn metadata_ai_available(info: &Value) -> bool {
    info["state"] == "available" && info["allowed"] != false
        && matches!(info["on_view"].as_str(), Some("button" | "auto"))
}

pub(crate) fn card_overlay_settings(rows: &Value, config: &Value) -> Value {
    let row = &rows[OVERLAY_KEY];
    let enabled = if row["source"] == "profile" && row["value"].is_boolean() {
        row["value"] == true
    } else { config["enabled"] != false };
    json!({"enabled": enabled})
}

// encodeURIComponent for a path component, URLSearchParams for a query.
pub(super) fn encode(value: &str, form: bool) -> String {
    let mut result = String::new();
    for b in value.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.*".contains(&b) || (!form && b"!'()~".contains(&b)) {
            result.push(b as char);
        } else if b == b' ' && form {
            result.push('+');
        } else {
            write!(result, "%{b:02X}").unwrap();
        }
    }
    result
}

fn tv(device: &str) -> Value {
    json!({"X-Silo-Client-Family":"tv", "X-Silo-Device-Id":device})
}

pub(crate) fn effective_request(device: &str, keys: &[&str]) -> Value {
    let mut seen = HashSet::new();
    let parts: Vec<_> = keys.iter().copied().filter(|key| seen.insert(*key))
        .map(|key| format!("keys={}", encode(key, true))).collect();
    json!({"path": format!("/settings/values/effective?{}", parts.join("&")), "headers":tv(device)})
}

/// Missing or null items are a successful empty read. Reject malformed
/// replies as a whole so a refresh cannot clear the last good settings.
/// Preserve complete rows, with later answers replacing earlier ones.
pub(crate) fn effective_rows(reply: &Value) -> Option<Value> {
    let mut rows = json!({});
    let items = match reply.as_object()?.get("items") {
        None | Some(Value::Null) => return Some(rows),
        Some(items) => items.as_array()?,
    };
    for row in items {
        let key = row["key"].as_str()?;
        rows[key] = row.clone();
    }
    Some(rows)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Scope { Profile, Device, Client }

impl Scope {
    fn name(self) -> &'static str {
        match self {
            Self::Profile => "profile",
            Self::Device => "profile_device",
            Self::Client => "profile_client",
        }
    }
}

fn allows(field: &Value, scope: &str) -> bool {
    list(&field["allowed_scopes"]).iter().any(|entry| entry == scope)
}

pub(crate) fn is_client_local(field: &Value) -> bool {
    field["persistence"] == "client_local" || allows(field, "client_local")
}

fn change(device: &str, path: &str, value: Option<&Value>) -> Value {
    let mut request = json!({"path":path, "headers":tv(device), "method":"DELETE"});
    if let Some(v) = value {
        request["method"] = json!("PUT");
        request["body"] = json!({"value":v}).to_string().into();
    }
    request
}

/// Settings DELETE is idempotent. Do not apply this to series track writes.
pub(crate) fn change_succeeded(request: &Value, status: u16) -> bool {
    (200..300).contains(&status) || (status == 404 && request["method"] == "DELETE"
        && request["path"].as_str().is_some_and(|s| s.starts_with("/settings/")))
}

/// None clears a scope. Some(Null) writes an explicit null override.
pub(crate) fn scoped_change(who: &Value, device: &str, key: &str, scope: Scope, value: Option<&Value>) -> Value {
    let mut path = format!("/settings/values/{}?scope={}", encode(key, false), scope.name());
    if let Some(id) = who["profileId"].as_str().filter(|s| !s.is_empty()) {
        path.push_str("&profile_id=");
        path.push_str(&encode(id, true));
    }
    if scope == Scope::Device {
        path.push_str("&device_id=");
        path.push_str(&encode(device, true));
    }
    change(device, &path, value)
}

pub(crate) fn setting_change(who: &Value, device: &str, field: &Value, value: Option<&Value>) -> Result<Value, &'static str> {
    let scope = [Scope::Profile, Scope::Device, Scope::Client].into_iter()
        .find(|s| allows(field, s.name())).ok_or("No writable settings scope")?;
    let key = field["key"].as_str().ok_or("Missing setting key")?;
    Ok(scoped_change(who, device, key, scope, value))
}

pub(crate) fn supports_text_opacity(revision: Option<u32>) -> bool {
    revision.is_none_or(|rev| rev >= 14)
}

pub(crate) fn appearance_change(who: &Value, device: &str, look: Option<&Value>, revision: Option<u32>, device_only: bool) -> Value {
    let mut wire = look.cloned();
    if !supports_text_opacity(revision) {
        if let Some(Value::Object(fields)) = &mut wire { fields.remove("textOpacity"); }
    }
    if device_only {
        let encoded = wire.map(|value| Value::String(value.to_string()));
        change(device, DEVICE_STYLE, encoded.as_ref())
    } else {
        scoped_change(who, device, PROFILE_STYLE, Scope::Profile, wire.as_ref())
    }
}

pub(crate) fn brightness_change(who: &Value, device: &str, value: Option<&Value>, device_only: bool) -> Value {
    let scope = if device_only { Scope::Device } else { Scope::Profile };
    scoped_change(who, device, style::BRIGHTNESS_KEY, scope, value)
}

/// A failed read is None. A returned row with a null value is known.
pub(crate) fn subtitle_brightness(rows: Option<&Value>) -> Value {
    let row = rows.and_then(|rows| rows.get(style::BRIGHTNESS_KEY)).filter(|r| r.is_object());
    let source = row.and_then(|row| row["source"].as_str());
    json!({
        "known": row.is_some(),
        "deviceOnly": matches!(source, Some("device" | "profile_device")),
        "value": style::parse_brightness(row.map(|r| &r["value"]).unwrap_or(&Value::Null)),
    })
}

pub(crate) const DEVICE_DEFAULTS: [(&str, bool); 7] = [
    ("player.hdr_enabled", true), ("player.dolby_vision_enabled", true),
    ("player.dv_profile7_hdr10_fallback", false), ("player.force_hdr_passthrough", false),
    ("player.force_dv_profile7", false), ("player.true_black_bars", false),
    ("player.native_player", false),
];

/// Takes a map of plain values after the editor has applied its stale-read
/// checks. An unrequested remote field stays untouched even if absent.
pub(crate) fn add_device_values(values: &mut Value, definitions: &[Value], stored: &Value, requested: &[&str]) {
    let manifest: HashMap<_, _> = definitions.iter()
        .filter_map(|field| Some((field["key"].as_str()?, field))).collect();
    let mut seen = HashSet::new();
    for key in requested.iter().copied().chain(DEVICE_DEFAULTS.iter().map(|&(key, _)| key)) {
        if !seen.insert(key) { continue }
        let hardware = DEVICE_DEFAULTS.iter().find(|(k, _)| *k == key).map(|&(_, v)| Value::Bool(v));
        let field = manifest.get(key).copied();
        let fallback = field.and_then(|f| f.get("default_value")).filter(|v| !v.is_null()).cloned().or(hardware.clone());
        if field.is_some_and(is_client_local) || (field.is_none() && hardware.is_some()) {
            if let Some(value) = stored.get(key).filter(|v| !v.is_null()).cloned().or(fallback) {
                values[key] = value;
            } else if let Some(map) = values.as_object_mut() {
                map.remove(key);
            }
        } else if hardware.is_some() && requested.contains(&key) && values[key].is_null() {
            if let Some(value) = fallback { values[key] = value; }
        }
    }
}

pub(crate) fn next_episode_mode(enabled: bool, play: bool, can_disable: bool) -> &'static str {
    if can_disable && !enabled { "off" } else if play { "autoplay" } else { "ask" }
}

pub(crate) fn next_episode_writes(mode: &str, can_disable: bool) -> Vec<(&'static str, bool)> {
    let mut result = Vec::new();
    if can_disable { result.push(("playback.next_up_enabled", mode != "off")); }
    result.push(("playback.auto_play_next", mode == "autoplay"));
    result
}

// Preserve the legacy manifest mapping for the hidden theme music rows.
#[cfg(test)]
pub(crate) fn theme_music_mode(enabled: bool, repeat: bool) -> &'static str {
    if !enabled { "off" } else if repeat { "loop" } else { "once" }
}

#[cfg(test)]
pub(crate) fn theme_music_writes(mode: &str, can_repeat: bool) -> Vec<(&'static str, bool)> {
    let mut result = vec![("ui.theme_music_enabled", mode != "off")];
    if can_repeat { result.push(("ui.theme_music_loop", mode == "loop")); }
    result
}

pub(crate) fn next_segment(index: usize, count: usize) -> usize {
    if count == 0 { 0 } else { (index + 1) % count }
}

pub(crate) const SLEEP_MINUTES: [u32; 5] = [15, 30, 45, 60, 90];

pub(crate) fn sleep_choice_label(choice: Option<&Value>) -> String {
    match choice {
        Some(v) if v == "end" => "When this episode ends".into(),
        Some(v) if v.as_f64().is_some_and(|n| n != 0.0) => format!("{v} min"),
        _ => "Off".into(),
    }
}

pub(crate) const TECHNICAL: &[(&str, &str, u64)] = &[
    ("resolution", "Resolution", 1), ("hdr", "HDR", 1),
    ("resolution_hdr", "Resolution and HDR", 1), ("resolution_hdr_audio", "Resolution, HDR and audio", 26),
    ("audio", "Audio format", 1), ("audio_channels", "Audio channels", 1),
    ("video_codec", "Video codec", 1), ("container", "Container", 1), ("aspect_ratio", "Aspect ratio", 1),
    ("release_type", "Release type", 1), ("edition", "Edition", 1),
    ("multi_audio", "Multiple languages", 1), ("multi_sub", "Subtitles", 1),
    ("rating_imdb", "IMDb", 1), ("rating_tmdb", "TMDB", 1),
    ("rating_rt", "Rotten Tomatoes critics", 1), ("rating_rt_audience", "Rotten Tomatoes audience", 1),
    ("content_rating", "Content rating", 1), ("advisory_age", "Advisory age", 13),
    ("year", "Year", 1), ("runtime", "Runtime", 1), ("original_language", "Original language", 1),
    ("studio", "Studio", 1), ("network", "Network", 1), ("show_status", "Series status", 1),
    ("request_status", "Request status", 15), ("availability", "Availability", 29),
];

/// Local poster layout, used only when neither profile nor server supplies one.
/// The list controls visibility, order and placement. Remove the rating row
/// for artwork-only lower corners, or change its ID to another rating source.
pub(crate) fn tv_badge_defaults() -> Value {
    const LAYOUT: &[(&str, &str)] = &[
        ("resolution_hdr_audio", "top-left"),
        ("audio_channels", "top-left"),
        ("rating_rt", "bottom-right"),
        ("request_status", "top-left"),
    ];
    let mut doc = json!({
        "version":2, "preset":"square",
        "style":{"size":0.75,"shape":"pill","fontWeight":"regular","uppercase":false,
            "background":"#00000000","borderWidth":0,"textColor":"#FFFFFF","shadow":true},
        "order":LAYOUT.iter().map(|&(id,_)| id).collect::<Vec<_>>(),
        "items":{}
    });
    // The Silo reader implicitly enables some missing keys. Make those
    // switches explicit so changing LAYOUT cannot resurrect an old badge.
    for &(id,_,_) in TECHNICAL {
        if badge_on(&Value::Null,id) {
            doc["items"][id] = json!({"enabled":false,"position":badge_position(id)});
        }
    }
    for &(id,position) in LAYOUT {
        doc["items"][id] = json!({"enabled":true,"position":position});
    }
    doc
}

pub(crate) fn badge_position(id: &str) -> &'static str {
    match id {
        "container" | "release_type" | "edition" | "year" | "runtime" | "original_language" => "bottom-left",
        "aspect_ratio" | "multi_audio" | "multi_sub" | "content_rating" | "advisory_age" | "studio" | "network" => "bottom-right",
        "show_status" => "right-edge",
        id if id.starts_with("rating_") => "left-edge",
        _ => "top-left",
    }
}

pub(crate) fn badge_item<'a>(doc: &'a Value, id: &str) -> &'a Value {
    if doc["items"].is_object() { &doc["items"][id] } else { &doc[id] }
}

pub(crate) fn badge_on(doc: &Value, id: &str) -> bool {
    badge_item(doc, id)["enabled"].as_bool().unwrap_or(matches!(id, "resolution" | "hdr" | "audio" | "release_type" | "request_status"))
}
