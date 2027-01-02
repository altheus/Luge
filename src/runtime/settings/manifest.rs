//! The server owns allowed values, device scope and revision gates.
use super::*;
use std::collections::BTreeSet;

pub(super) use crate::runtime::catalog::{browse::SHOW_AUDIOBOOKS_KEY as BOOKS, metadata::ADVISORY_AGE_KEY as AGE};
pub(super) const IMAGES: &str = "catalog.hide_unwatched_episode_images";
pub(super) const DESCRIPTIONS: &str = "catalog.hide_unwatched_episode_overviews";
pub(super) const ART: &str = "ui.title_art";
pub(super) const AUDIO: &str = "playback.audio_language";
pub(super) const QUALITY: &str = "playback.preferred_quality";
pub(super) const RATE: &str = "playback.max_bitrate_kbps";
pub(super) const BUFFER: &str = "playback.buffering_quality_mode";
pub(super) const NEXT: [&str; 2] = ["playback.next_up_enabled", "playback.auto_play_next"];
pub(super) const PROMPT: &str = "playback.next_up_prompt_seconds";
pub(super) const INTRO: &str = "playback.intro_skip_mode";
pub(super) const RECAP: &str = "playback.auto_skip_recap";
pub(super) const CREDITS: &str = "playback.auto_skip_credits";
pub(super) const REWIND: &str = "player.resume_rewind_seconds";
pub(super) const PASSOUT: &str = "player.passout_threshold";
pub(super) const LOOK: &str = "playback.subtitle_appearance";
pub(super) const LANGUAGE: &str = "playback.subtitle_language";
pub(super) const MODE: &str = "playback.subtitle_mode";
pub(super) use crate::runtime::prefs::subtitles::FALLBACK;
pub(super) const FORCED: &str = "playback.show_forced_subtitles";
pub(super) const EXCEPTIONS: &str = "catalog.metadata_language_overrides";
pub(super) const META: &str = "catalog.metadata_language";
pub(super) const PLAYBACK: &[&str] = &[AUDIO, QUALITY, RATE, BUFFER, NEXT[0], NEXT[1], PROMPT,
    INTRO, RECAP, CREDITS];
pub(super) const RETIRED_INTRO: &str = "playback.auto_skip_intro";
pub(super) const HDR: &str = "player.hdr_enabled";
pub(super) const VISION: &str = "player.dolby_vision_enabled";
pub(super) const THEME: [&str; 2] = ["ui.theme_music_enabled","ui.theme_music_loop"];
pub(super) const HOME_ROWS: [&str;3] = ["ui.next_up_mode", "ui.next_up_new_releases_first", "home.hide_watched_items"];
pub(super) use crate::localize::APP_LANGUAGE;
pub(super) use crate::runtime::account::profile::CARD_PRESENTATION;
pub(super) const NEWER: &[&str] = &[NEXT[0], AGE, HOME_ROWS[0], HOME_ROWS[1], HOME_ROWS[2], EXCEPTIONS, APP_LANGUAGE, FALLBACK];
// Checked and retried together.
pub(super) const VIDEO_SKIPS: [&str; 2] = ["player.video_skip_back_seconds", "player.video_skip_forward_seconds"];
pub(super) const ALL: &[&str] = &[
    BOOKS, META, IMAGES, DESCRIPTIONS, CARD_PRESENTATION, ART, AUDIO, QUALITY, RATE, BUFFER,
    NEXT[1], PROMPT, INTRO, RECAP, CREDITS, "ui.text_scale", "ui.text_weight", "ui.high_contrast",
    MODE, LANGUAGE, FORCED, LOOK,
    HDR, VISION, REWIND,
    PASSOUT, "player.video_skip_back_seconds", "player.video_skip_forward_seconds",
    "player.audiobook_skip_back_seconds", "player.audiobook_skip_forward_seconds",
];

pub(super) fn permits_device(field: &Value) -> bool {
    list(&field["allowed_scopes"]).iter().any(|scope| scope == "profile_device")
}

pub(super) fn device_default(key: &str) -> Value {
    api::DEVICE_DEFAULTS.iter().find(|(k, _)| *k == key).map(|(_, v)| Value::Bool(*v)).unwrap_or_default()
}

pub(super) fn bitrate(value: &Value) -> String {
    let Some(n) = value.as_f64().filter(|n| *n > 0.0) else { return "No limit".into() };
    if n % 100.0 != 0.0 { return format!("{n} kbps") }
    let mbps = if n >= 10_000.0 { (n / 1000.0).round() } else { n / 1000.0 };
    format!("{mbps} Mbps")
}

pub(super) fn resolution(v: &Value) -> String {
    match v.as_str().unwrap_or("auto").to_lowercase().as_str() {
        "auto" | "original" => "Auto".into(),
        "4k" | "2160p" => "4K".into(),
        other => other.into(),
    }
}

pub(super) fn resolution_words(value: &Value) -> String {
    match resolution(value).as_str() {
        "Auto" => "Choose an original file up to 4K. The server may recommend a particular version.".into(),
        label => format!("Prefer an original file up to {label}. If all versions are larger, play the smallest available."),
    }
}

pub(super) fn next_label(value: &Value) -> String {
    let n = value.as_f64().unwrap_or(30.0);
    if n <= 0.0 { "At the end".into() }
    else if n % 60.0 != 0.0 { format!("{n} seconds before the end") }
    else if n == 60.0 { "1 minute before the end".into() }
    else { format!("{} minutes before the end", n / 60.0) }
}

pub(super) fn local_label(key: &str, value: &Value) -> String {
    let n = value.as_f64().unwrap_or(if key == REWIND { 7.0 } else { 3.0 });
    if n <= 0.0 { "Off".into() } else if key == REWIND { format!("{n}s") } else { n.to_string() }
}

fn label<'a>(key: &str, option: &'a Value) -> &'a str {
    match (key, text(&option["value"])) {
        (MODE, "auto") => "Auto", (MODE, "always") | (BUFFER, "always") => "Always",
        (MODE, "off") => "Off", (INTRO, "ask") => "Offer skip", (INTRO, "always") => "Skip",
        (INTRO, "never") => "Play", (BUFFER, "ask") => "Ask", (BUFFER, "never") => "Never",
        _ => text(&option["label"]),
    }
}

fn unset(field: &Value) -> &str {
    field["unset_label"].as_str().filter(|s| !s.is_empty()).unwrap_or(match text(&field["key"]) {
        AUDIO => "No preference", LANGUAGE => "None", META => "Library default", _ => "Unset",
    })
}

fn integer(v: &Value) -> Option<i64> {
    v.as_f64().filter(|n| n.fract() == 0.0 && n.abs() <= 9_007_199_254_740_991.0).map(|n| n as i64)
}

fn numeric(key: &str, field: &Value, current: &Value) -> Vec<Choice> {
    let schema = &field["value_schema"];
    if matches!(key, REWIND | PASSOUT) {
        let stops: &[i64] = if key == REWIND { &[0,3,5,7,10,15,20,30] } else { &[0,2,3,4,5] };
        let min = schema["minimum"].as_f64().unwrap_or_default();
        let max = schema["maximum"].as_f64().unwrap_or(f64::INFINITY);
        let allowed: BTreeSet<_> = stops.iter().copied().chain(integer(current))
            .filter(|&n| min <= n as f64 && n as f64 <= max).collect();
        return allowed.into_iter().map(|n| Choice::new(local_label(key, &n.into()), n)).collect()
    }
    if key.starts_with("player.video_skip_") || key.starts_with("player.audiobook_skip_") {
        return [5,10,15,30,45,60,90].into_iter().map(|n| Choice::new(format!("{n} seconds"), n)).collect()
    }
    let low = if schema["minimum"].is_null() { Some(0) } else { integer(&schema["minimum"]) };
    let high = if schema["maximum"].is_null() { low } else { integer(&schema["maximum"]) };
    let (Some(low), Some(high)) = (low, high) else { return vec![] };
    if high < low { return vec![] }
    let saved = integer(current).filter(|n| (low..=high).contains(n));
    if field["unit"] == "kbps" {
        let rates: BTreeSet<_> = [200000,100000,60000,40000,20000,15000,10000,6000,4000,2000,1500]
            .into_iter().chain(saved).filter(|n| *n > 0 && (low..=high).contains(n)).collect();
        return std::iter::once(Choice::new("No limit", Value::Null)).chain(
            rates.into_iter().rev().map(|n| Choice::new(bitrate(&n.into()), n))).collect()
    }
    let width = high - low;
    let interval = if width < 32 { 1 } else if width < 61 { 5 } else { ((width + 99) / 100).max(10) };
    let mut stops = BTreeSet::from([high]);
    stops.extend(saved);
    let mut n = low;
    while n < high { stops.insert(n); n += interval; }
    let suffix = if field["unit"] == "seconds" { " seconds" } else { "" };
    stops.into_iter().map(|n| Choice::new(if n == 0 { "Off".into() } else { format!("{n}{suffix}") }, n)).collect()
}

impl State {
    pub(super) fn server_revision(&self) -> Option<u32> {
        self.contract.as_ref()?["revision"].as_u64()?.try_into().ok()
    }
    pub(super) fn definitions(&self) -> &[Value] {
        self.contract.as_ref().map(|c| list(&c["definitions"])).unwrap_or_default()
    }
    pub(super) fn field(&self, key: &str) -> Option<&Value> {
        self.definitions().iter().find(|v| v["key"] == key)
    }
    pub(super) fn has(&self, key: &str) -> bool { self.field(key).is_some() }
    pub(super) fn value(&self, key: &str) -> Value {
        self.values.get(key).or_else(|| self.field(key)?.get("default_value").filter(|v| !v.is_null()))
            .cloned().unwrap_or_else(|| device_default(key))
    }
    pub(super) fn overridden(&self, key: &str) -> bool {
        matches!(self.sources.get(key).map(String::as_str), Some("profile_device" | "device"))
    }
    pub(super) fn layered(&self, key: &str) -> bool {
        (PLAYBACK.contains(&key) || ((subtitles::is_preference_key(key) || key == FALLBACK) && self.overridden(key)))
            && self.field(key).is_some_and(permits_device)
    }
    fn audio<'a>(&self, field: &'a Value, here: bool) -> language::AudioLanguage<'a> {
        language::AudioLanguage { revision: self.server_revision(), unset_label: field["unset_label"].as_str(), device_override: here }
    }
    fn languages(&self, key: &str, field: &Value, current: &Value, here: bool) -> Vec<Choice> {
        let mut choices = if key == AUDIO {
            self.audio(field, here).lead_choices().iter().map(Choice::from_row).collect()
        } else { vec![Choice::new(unset(field), Value::Null)] };
        let Some(contract) = &self.contract else { return choices };
        let default = format!("{}s", key.replacen('.', "_", 1));
        let set = field["suggested_options"].as_str().unwrap_or(&default);
        let mut tags = HashMap::new();
        let options = list(&contract["option_sets"][set]["options"]).iter().map(|v| &v["value"]);
        for v in options.chain(self.suggested.get(key).into_iter().flatten()).chain([current]) {
            let code = text(v).trim();
            if code.is_empty() || (key == AUDIO && language::is_original_language(v)) { continue }
            let id = code.replace('_', "-").to_lowercase();
            let index = *tags.entry(id).or_insert(choices.len());
            let choice = Choice::new(language::language_name(code), code);
            if index == choices.len() { choices.push(choice); }
            else if current == code { choices[index] = choice; }
        }
        choices
    }
    pub(super) fn choices(&self, key: &str, current: &Value, here: bool) -> Vec<Choice> {
        let field = self.field(key).unwrap_or(&Value::Null);
        if matches!(key, REWIND | PASSOUT) { return numeric(key, field, current) }
        let schema = &field["value_schema"];
        match text(&schema["type"]) {
            "boolean" => vec![Choice::new("On", true), Choice::new("Off", false)],
            "enum" => list(&schema["values"]).iter().filter(|v| v["deprecated"] != true)
                .map(|v| Choice::new(label(key,v), v["value"].clone())).collect(),
            "language_tag" => self.languages(key, field, current, here),
            "integer" => numeric(key, field, current),
            _ => vec![],
        }
    }
    pub(super) fn describe(&self, key: &str, value: &Value) -> String {
        let Some(field) = self.field(key) else { return String::new() };
        let lang = field["value_schema"]["type"] == "language_tag";
        if key == AUDIO {
            if let Some(label) = self.audio(field, false).special_label(value) { return label }
        }
        if value.is_null() || value == "" { return if lang { unset(field) } else { "Default" }.into() }
        self.choices(key, &Value::Null, false).into_iter().find(|c| c.matches(value))
            .map(|c| c.label).unwrap_or_else(|| if lang { language::language_name(text(value)) }
                else { value.as_str().map(String::from).unwrap_or_else(|| value.to_string()) })
    }
}

impl Editor {
    pub(super) fn choose(&self, key: &'static str, title: &str) {
        let (choices, current, here, inherit) = {
            let s = self.state.borrow();
            let here = s.layered(key);
            let current = if matches!(key, REWIND | PASSOUT) { s.value(key) } else { s.values[key].clone() };
            let choices = if key == QUALITY {
                ["auto","2160p","1080p","720p","480p"].into_iter().map(|v| {
                    let value = json!(v);
                    Choice::new(resolution(&value), v).detail(resolution_words(&value))
                }).collect()
            } else { s.choices(key, &current, here) };
            let stored = if key == AUDIO { s.audio(s.field(key).unwrap_or(&Value::Null), here).picker_value(&current) }
                else { current };
            (choices, stored, here, here && !s.overridden(key))
        };
        let mut rows = vec![];
        if here {
            rows.push((Choice::new("Use profile setting", Value::Null), inherit, Action::Inherit(vec![key])));
        }
        for mut choice in choices {
            if key == FALLBACK && choice.value.is_null() {
                choice.label = self.ui.language().word(crate::localize::Key::LugeSubtitleFallbackNone).into();
            }
            let selected = !inherit && choice.matches(&current);
            let save = Action::Save(key, choice.value.clone());
            rows.push((choice, selected, save));
        }
        self.pick(title, rows);
    }
}
