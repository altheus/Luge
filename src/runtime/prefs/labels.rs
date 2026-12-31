//! Track labels are display-only. Saved signatures always use the source fields.
use super::language::{language_base, language_display_name};
use super::word;
use serde_json::{json, Value};

pub(crate) fn join(parts: &[&str]) -> String {
    parts.iter().copied().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ")
}

fn flag(on: bool, label: &str) -> &str { if on { label } else { "" } }

fn word_byte(b: u8) -> bool { b.is_ascii_alphanumeric() || b == b'_' }

fn ends_word(text: &str, at: usize) -> bool {
    text.as_bytes().get(at).is_none_or(|&b| !word_byte(b))
}

pub(crate) fn audio_codec(raw: &str, profile: &str) -> String {
    let codec = raw.to_ascii_lowercase().replace(['-', '_', ' '], "");
    if codec.starts_with("dts") || codec.starts_with("dca") {
        let profile = profile.to_ascii_lowercase();
        if ["dts:x", "dts x", "dts-x", "dtsx"].iter().any(|&s| profile.contains(s)) {
            return "DTS:X".into();
        }
        let hd = |s: &str| s.contains("hd") || s.match_indices("ma").any(|(i, _)| ends_word(s, i + 2));
        return if hd(&profile) || hd(&codec) { "DTS-HD" } else { "DTS" }.into();
    }
    if codec.contains("truehd") { return "TrueHD".into() }
    if codec == "ec3" || codec.contains("eac3") { return "EAC3".into() }
    if codec.contains("ac3") { return "AC3".into() }
    raw.trim().to_uppercase()
}

fn channel_pattern(bytes: &[u8]) -> bool {
    bytes.len() >= 3 && bytes[0].is_ascii_digit() && bytes[1] == b'.' && bytes[2].is_ascii_digit()
}

fn layout(track: &Value) -> String {
    if let Some(text) = word(&track["layout"]) {
        if text.eq_ignore_ascii_case("mono") { return "Mono".into() }
        if text.eq_ignore_ascii_case("stereo") { return "Stereo".into() }
        if let Some(i) = text.as_bytes().windows(3).position(channel_pattern) {
            return text[i..i+3].to_owned();
        }
        return text.to_owned();
    }
    match track["channels"].as_i64().unwrap_or_default() {
        0 => String::new(),
        1 => "Mono".into(), 2 => "Stereo".into(), 6 => "5.1".into(),
        7 => "6.1".into(), 8 => "7.1".into(),
        count => format!("{count} ch"),
    }
}

pub(crate) fn subtitle_format(raw: &str) -> String {
    let codec = raw.to_ascii_lowercase();
    let label = if codec.contains("pgs") || codec.contains("hdmv") || codec == "sup" { "PGS" }
        else if codec.contains("subrip") || codec == "srt" { "SRT" }
        else if codec.contains("dvd") || codec.contains("vobsub") { "VobSub" }
        else if codec.contains("dvb") { "DVB" }
        else if codec.contains("vtt") { "WebVTT" }
        else if codec.contains("mov_text") || codec.contains("tx3g") { "TX3G" }
        else { return raw.to_uppercase() };
    label.to_owned()
}

fn release_name(raw: &str) -> bool {
    if raw.contains(['/', '\\']) { return true }
    let lower = raw.to_ascii_lowercase();
    for token in ["bluray", "blu-ray", "webdl", "web-dl", "web.dl", "web dl", "x264", "x265"] {
        if lower.match_indices(token).any(|(i, _)| ends_word(&lower, i + token.len())) { return true }
    }
    lower.match_indices('p').any(|(i, _)| {
        i >= 3 && lower.as_bytes()[i-3..i].iter().all(u8::is_ascii_digit) && ends_word(&lower, i + 1)
    })
}

fn qualifier(raw: &str, code: &str) -> String {
    if raw.is_empty() || release_name(raw) { return String::new() }
    let base = language_base(code);
    let primary = language_display_name(base.as_deref().unwrap_or_default()).to_lowercase();
    let specific = language_display_name(code).to_lowercase();
    let split = |c: char| c.is_whitespace() || "()[]|·,".contains(c);
    let words: Vec<_> = raw.split(split).filter(|token| {
        let lower = token.to_lowercase();
        if token.is_empty() || lower == primary || lower == specific { return false }
        let iso = (2..=3).contains(&token.len()) && token.bytes().all(|b| b.is_ascii_uppercase());
        !iso || base.is_none() || language_base(token) != base
    }).collect();
    words.join(" ").trim_matches(|c: char| c.is_whitespace() || ":._–—+-".contains(c)).to_owned()
}

// Match ASCII word boundaries as the page expressions do. Search an ASCII
// case-folded copy so offsets still refer to the original Unicode title.
fn replace_words(raw: &str, phrases: &[&str], audio_patterns: bool, replacement: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    let mut result = String::new();
    let mut consumed = 0;
    for (i, _) in lower.char_indices() {
        if i < consumed || (i > 0 && word_byte(lower.as_bytes()[i - 1])) { continue }
        let rest = &lower[i..];
        let mut len = phrases.iter().find(|&&phrase| {
            rest.starts_with(phrase) && ends_word(rest, phrase.len())
        }).map_or(0, |s| s.len());
        if audio_patterns && len == 0 {
            if let Some(number) = rest.strip_prefix("track ") {
                let digits = number.bytes().take_while(u8::is_ascii_digit).count();
                if digits != 0 && ends_word(number, digits) { len = 6 + digits; }
            } else if channel_pattern(rest.as_bytes()) {
                if channel_pattern(&rest.as_bytes()[2..]) && ends_word(rest, 5) { len = 5; }
                else if ends_word(rest, 3) { len = 3; }
            }
        }
        if len != 0 {
            result.push_str(&raw[consumed..i]);
            result.push_str(replacement);
            consumed = i + len;
        }
    }
    result.push_str(&raw[consumed..]);
    result
}

fn raw_title(track: &Value) -> &str {
    word(&track["title"]).or_else(|| track["embedded_title"].as_str()).unwrap_or_default()
}

pub(crate) fn audio_labels(track: &Value, row: usize) -> Value {
    let raw = raw_title(track);
    let cleaned = replace_words(raw, &[
        "dolby", "truehd", "true hd", "true-hd", "dts-hd ma", "dts hd ma", "dts ma",
        "dts-hd", "dts hd", "dts", "e-ac-3", "e-ac3", "eac-3", "eac3", "-ac-3", "-ac3",
        "ac-3", "ac3", "aac", "flac", "mp3", "stereo", "mono",
    ], true, " ");
    let joc = if raw.to_ascii_lowercase().contains("atmos") { "" } else { "Atmos" };
    let code = track["language"].as_str().unwrap_or_default();
    let extra = qualifier(&replace_words(&cleaned, &["joc"], false, joc), code);
    let name = track_name(code, &extra, row);
    let profile = track["profile"].as_str().unwrap_or_default();
    let format = audio_codec(track["codec"].as_str().unwrap_or_default(), profile);
    let spatial = profile.to_ascii_lowercase().contains("atmos") && !extra.to_ascii_lowercase().contains("atmos");
    let detail = join(&[flag(extra != name, &extra), &format, flag(spatial, "Atmos"),
        &layout(track), flag(track["default"] == true, "Default")]);
    json!({"name":name, "detail":detail})
}

fn track_name(code: &str, extra: &str, row: usize) -> String {
    let language = language_display_name(code);
    if !language.is_empty() { language }
    else if !extra.is_empty() { extra.into() }
    else { format!("Track {}", row + 1) }
}

pub(crate) fn playback_audio(track: &Value) -> String {
    let language = language_display_name(track["language"].as_str().unwrap_or_default());
    let codec = audio_codec(track["codec"].as_str().unwrap_or_default(), track["profile"].as_str().unwrap_or_default());
    [language, codec, layout(track)].join(" ").split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn audio_choice_label(track: &Value, row: usize) -> String {
    let label = audio_labels(track, row);
    join(&[label["name"].as_str().unwrap(), label["detail"].as_str().unwrap()])
}

pub(crate) fn subtitle_labels(track: &Value, row: usize) -> Value {
    let inventory = track.get("combined_index").is_some();
    let raw = if inventory { track["label"].as_str().unwrap_or_default() } else { raw_title(track) };
    let format = subtitle_format(track["codec"].as_str().unwrap_or_default());
    let code = track["language"].as_str().unwrap_or_default();
    let words = qualifier(raw, code);
    let cleaned = replace_words(&words, &[
        "sdh", "cc", "hearing-impaired", "hearing impaired", "closed captions", "closed caption",
    ], false, "");
    let hearing = track["hearing_impaired"] == true || words != cleaned;
    let forced = track["forced"] == true;
    let extra = if forced { replace_words(&cleaned, &["forced"], false, "") } else { cleaned };
    let extra = extra.trim();
    let redundant = extra.to_uppercase() == format.to_uppercase() || language_base(extra) == language_base(code);
    let title = flag(!redundant, extra);
    let name = track_name(code, title, row);
    let source = if track["source"] == "downloaded" { "Downloaded" }
        else if track["source"] == "external" || (!inventory && track["external"] == true) { "External" }
        else { "" };
    let flags = join(&[flag(forced, "Forced"), flag(hearing, "SDH")]);
    let detail = join(&[&format, &flags, flag(track["default"] == true, "Default"), source]);
    json!({"name":name, "second":flag(title != name, title), "flags":flags, "detail":detail})
}

pub(crate) fn inventory_labels(track: &Value) -> Value {
    let row = track["combined_index"].as_u64().unwrap_or_default() as usize;
    subtitle_labels(track, row)
}

pub(crate) fn subtitle_row_detail(track: &Value) -> String {
    let labels = subtitle_labels(track, 0);
    join(&[labels["second"].as_str().unwrap(), labels["detail"].as_str().unwrap()])
}

pub(crate) fn version_short_label(file: &Value) -> String {
    let picture = &file["video_tracks"][0];
    let video = file["codec_video"].as_str().filter(|s| !s.is_empty())
        .or_else(|| picture["codec"].as_str()).unwrap_or_default().to_uppercase();
    let format = match video.as_str() { "H265" => "HEVC", "AVC" => "H264", _ => &video };
    let resolution = file["resolution"].as_str().unwrap_or_default();
    let resolution = match resolution.to_ascii_lowercase().as_str() {
        "2160p" | "uhd" | "4k" => "4K",
        _ => resolution,
    };
    let transfer = picture["color_transfer"].as_str().unwrap_or_default().to_ascii_lowercase();
    let range = if picture["dv_profile"].as_f64().is_some_and(|p| p != 0.0) { "DV" }
        else if picture["hdr10_plus"] == true { "HDR10+" }
        else if file["hdr"] == true || file["hdr"].as_str().is_some_and(|s| !s.is_empty())
            || transfer.contains("smpte2084") || transfer.contains("arib-std-b67") { "HDR" }
        else { "" };
    let audio = audio_codec(file["codec_audio"].as_str().unwrap_or_default(), "");
    let label = join(&[resolution, format, range, &audio]);
    if !label.is_empty() { return label }
    let id = &file["file_id"];
    format!("File {}", id.as_str().map(str::to_owned).unwrap_or_else(|| id.to_string()))
}
