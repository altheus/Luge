//! Store upgrades legacy keys on open. The host owns flush and retry, just
//! as it does for storage events from the pages. Never cache a player record.
pub(crate) use crate::core::SETTINGS as LOCAL_SETTINGS_STORAGE;
use crate::store::Store;
use serde_json::{json, Map, Value};

const DIRECT: &str = "player.direct_play";
const AUDIO: &str = "player.force_audio_passthrough";
// Not player.force_dv_profile7: that retired key may still hold an old choice.
const PROFILE7: &str = "player.dolby_vision_profile7";
const REPLAY: &str = "player.subtitles_after_skip_back";
const MOTION: &str = "luge-reduce-motion-v1";

fn record(store: &Store, key: &str) -> Map<String, Value> {
    store.get(key).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

pub(crate) fn local_values(store: &Store) -> Value {
    Value::Object(record(store, LOCAL_SETTINGS_STORAGE))
}

pub(crate) fn read_local_setting(store: &Store, key: &str) -> Option<Value> {
    record(store, LOCAL_SETTINGS_STORAGE).remove(key)
}

/// None is JS undefined. Explicit null and undefined both clear, except
/// that a matching existing value is a no-op (including stored null).
pub(crate) fn update_local<'a>(store: &mut Store, changes: impl IntoIterator<Item = (&'a str, Option<Value>)>) {
    let mut values = record(store, LOCAL_SETTINGS_STORAGE);
    let mut changed = false;
    for (key, value) in changes {
        if values.get(key) == value.as_ref() { continue }
        match value {
            Some(v) if !v.is_null() => { values.insert(key.into(), v); }
            _ => { values.remove(key); }
        }
        changed = true;
    }
    if changed {
        store.set(LOCAL_SETTINGS_STORAGE.into(), Value::Object(values).to_string());
    }
}

pub(crate) fn local_direct_play(store: &Store) -> &'static str {
    let values = local_values(store);
    match values[DIRECT].as_str() {
        Some("only") => "only",
        Some("prefer") => "prefer",
        Some("auto") => "auto",
        _ if values["player.direct_play_only"] == true => "only",
        _ => "auto",
    }
}

pub(crate) fn local_force_audio_passthrough(store: &Store) -> &'static str {
    match read_local_setting(store, AUDIO).as_ref().and_then(Value::as_str) {
        Some("dts") => "dts",
        Some("dts_truehd") => "dts_truehd",
        None | Some("" | "auto") => "auto",
        _ => "off",
    }
}

pub(crate) fn profile7_always(store: &Store) -> bool {
    read_local_setting(store, PROFILE7) == Some(json!("always"))
}

pub(crate) fn set_profile7_always(store: &mut Store, on: bool) {
    update_local(store, [(PROFILE7, on.then(|| json!("always")))]);
}

pub(crate) fn local_subtitles_after_skip_back(store: &Store) -> bool {
    read_local_setting(store, REPLAY) != Some(Value::Bool(false))
}

#[cfg(test)]
pub(crate) fn set_local_direct_play(store: &mut Store, mode: &str) {
    if matches!(mode, "auto" | "only" | "prefer") {
        update_local(store, [(DIRECT, Some(json!(mode)))]);
    }
}

pub(crate) fn set_local_force_audio_passthrough(store: &mut Store, mode: &str) {
    if matches!(mode, "auto" | "off" | "dts" | "dts_truehd") {
        update_local(store, [(AUDIO, Some(json!(mode)))]);
    }
}

pub(crate) fn set_local_subtitles_after_skip_back(store: &mut Store, on: bool) {
    update_local(store, [(REPLAY, Some(json!(on)))]);
}

pub(crate) fn motion_reduced(store: &Store) -> bool {
    store.get(MOTION).as_deref() == Some("1")
}

pub(crate) fn set_reduce_motion(store: &mut Store, on: bool) {
    if on { store.set(MOTION.into(), "1".into()) } else { store.remove(MOTION) }
}

pub(crate) fn audio_guidance_on() -> bool { false }

// Compatibility fixtures for hidden controls. Account cleanup owns the
// profile accent and caption records. The screensaver delay stays local.
#[cfg(test)]
use super::colour;
#[cfg(test)]
const DELAY: &str = "luge-screensaver-v1";
#[cfg(test)]
const ACCENTS: &str = "luge-profile-accent-v1";
#[cfg(test)]
pub(crate) const SCREENSAVER_DELAYS: [u32; 6] = [0, 2, 5, 10, 15, 30];

#[cfg(test)]
pub(crate) fn screensaver_minutes(store: &Store) -> u32 {
    let Some(value) = store.get(DELAY) else { return 5 };
    let value = value.trim();
    if value.is_empty() { return 0 }
    let minutes = match value.get(..2) {
        Some("0x" | "0X") => u32::from_str_radix(&value[2..], 16).ok().map(f64::from),
        Some("0b" | "0B") => u32::from_str_radix(&value[2..], 2).ok().map(f64::from),
        Some("0o" | "0O") => u32::from_str_radix(&value[2..], 8).ok().map(f64::from),
        _ => value.parse::<f64>().ok(),
    };
    SCREENSAVER_DELAYS.into_iter().find(|&n| Some(f64::from(n)) == minutes).unwrap_or(5)
}

#[cfg(test)]
pub(crate) fn set_screensaver_minutes(store: &mut Store, minutes: u32) {
    if SCREENSAVER_DELAYS.contains(&minutes) { store.set(DELAY.into(), minutes.to_string()) }
}

#[cfg(test)]
pub(crate) fn screensaver_label(minutes: u32) -> String {
    if minutes == 0 { "Off".into() } else { format!("{minutes} minutes") }
}

#[cfg(test)]
pub(crate) fn cached_accent(store: &Store, url: &str) -> Option<String> {
    colour(record(store, "luge-accent-v1").get(url)?.as_str()?)
}

#[cfg(test)]
pub(crate) fn profile_accent_choice(store: &Store, url: &str, id: Option<&str>) -> String {
    let palette = record(store, ACCENTS);
    let saved = id.filter(|s| !s.is_empty()).and_then(|s| palette.get(&format!("{url}|{s}")));
    match saved.and_then(Value::as_str) {
        Some("none") => "none".into(),
        value => value.and_then(colour).unwrap_or_else(|| "server".into()),
    }
}

#[cfg(test)]
pub(crate) fn set_profile_accent_choice(store: &mut Store, url: &str, id: &str, choice: &str) {
    let mut palette = record(store, ACCENTS);
    let key = format!("{url}|{id}");
    let saved = if choice == "none" { Some(choice.to_owned()) } else { colour(choice) };
    if let Some(value) = saved { palette.insert(key, value.into()); }
    else if palette.remove(&key).is_none() { return }
    store.set(ACCENTS.into(), Value::Object(palette).to_string());
}

#[cfg(test)]
fn caption_key(profile: Option<&str>) -> String {
    format!("silo.subtitleMatchesDevice.{}", profile.unwrap_or_default())
}

#[cfg(test)]
pub(crate) fn subtitle_matches_device(store: &Store, profile: Option<&str>, available: bool) -> bool {
    available && store.get(&caption_key(profile)).as_deref() == Some("1")
}

#[cfg(test)]
pub(crate) fn set_subtitle_matches_device(store: &mut Store, profile: Option<&str>, on: bool) {
    store.set(caption_key(profile), u8::from(on).to_string());
}

// Account and profile IDs can repeat across server mounts. A borrowed
// profile cannot read or change the device preference of its owner.
pub(crate) const DEVICE_CAPTION_STYLE: &str = "luge-device-caption-style-v1|";

fn device_caption_key(who: &crate::runtime::client::Session) -> Option<String> {
    if who.temporary() { return None }
    let user = who.fields()["userId"].as_str()?;
    let profile = who.fields()["profileId"].as_str().unwrap_or_default();
    Some(format!("{DEVICE_CAPTION_STYLE}{}", json!([who.server(), user, profile])))
}

pub(crate) fn device_caption_choice(store: &Store, who: &crate::runtime::client::Session) -> bool {
    device_caption_key(who).and_then(|key| store.get(&key)).as_deref() == Some("1")
}

pub(crate) fn write_device_caption_choice(store: &mut Store, who: &crate::runtime::client::Session, enabled: bool) {
    if let Some(key) = device_caption_key(who) {
        if enabled { store.set(key, "1".into()); }
        else { store.remove(&key); }
    }
}
