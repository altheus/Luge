//! Native playback and the Settings preview share the app style and ranges.
use super::{colour, word};
use serde_json::{json, Value};
use std::borrow::Cow;

pub(crate) const BRIGHTNESS_KEY: &str = "playback.subtitle_brightness";
pub(crate) const RANGES: [(&str, &str); 3] = [
    ("sdr", "SDR"), ("hdr", "HDR"), ("dolbyVision", "Dolby Vision"),
];

fn decoded(input: &Value) -> Cow<'_, Value> {
    match input.as_str() {
        Some(text) => Cow::Owned(serde_json::from_str(text).unwrap_or_default()),
        None => Cow::Borrowed(input),
    }
}

fn percent(number: f64, min: u8) -> u8 {
    if !number.is_finite() { return 100 }
    number.round().clamp(f64::from(min), 100.0) as u8
}

pub(crate) fn parse_brightness(input: &Value) -> Value {
    let source = decoded(input);
    let mut ranges = json!({});
    for (name, _) in RANGES {
        ranges[name] = percent(source[name].as_f64().unwrap_or(100.0), 10).into();
    }
    ranges
}

pub(crate) fn is_default_brightness(levels: &Value) -> bool {
    RANGES.iter().all(|&(key, _)| levels[key].as_f64() == Some(100.0))
}

pub(crate) fn brightness_choices(current: f64) -> Vec<u8> {
    let mut steps: Vec<u8> = (1..=10).map(|i| 10 * i).collect();
    let value = percent(current, 10);
    if let Err(at) = steps.binary_search(&value) { steps.insert(at, value); }
    steps.reverse();
    steps
}

pub(crate) fn dimmed_rgba(hex: &str, brightness: f64, opacity: f64) -> String {
    let rgb = u32::from_str_radix(hex.strip_prefix('#').unwrap_or(hex), 16).unwrap_or_default();
    let scale = f64::from(percent(brightness, 10)) / 100.0;
    let channel = |shift: u32| (f64::from((rgb >> shift) & 255) * scale).round() as u8;
    let alpha = f64::from(percent(opacity, 0)) / 100.0;
    format!("rgba({},{},{},{alpha})", channel(16), channel(8), channel(0))
}

pub(crate) fn default_appearance() -> Value {
    json!({
        "position":"bottom", "backgroundStyle":"shadow", "backgroundColor":"#000000",
        "backgroundOpacity":75, "fontFamily":"sans-serif", "fontSize":"large",
        "fontColor":"#ffffff", "textOpacity":100, "textOutlineColor":"#000000", "textOutline":false
    })
}

pub(crate) const CAPTION_COLORS: &[(&str, &str)] = &[
    ("White", "#ffffff"), ("Yellow", "#facc15"), ("Green", "#22c55e"), ("Cyan", "#06b6d4"),
    ("Magenta", "#d946ef"), ("Red", "#ef4444"), ("Blue", "#3b82f6"), ("Gray", "#9ca3af"),
    ("Black", "#000000"),
];

fn named(key: &str) -> &'static [(&'static str, &'static str)] {
    match key {
        "position" => &[("Bottom", "bottom"), ("Lower Third", "lower-third"), ("Top", "top")],
        "backgroundStyle" => &[("Box", "box"), ("Shadow", "shadow"), ("Outline", "outline"), ("None", "none")],
        "fontSize" => &[("Small", "small"), ("Medium", "medium"), ("Large", "large"), ("XL", "xlarge"), ("2XL", "xxlarge")],
        "fontFamily" => &[("Sans serif", "sans-serif"), ("Serif", "serif"), ("Monospace", "monospace")],
        "fontColor" => CAPTION_COLORS,
        "backgroundColor" | "textOutlineColor" => &[
            ("Black", "#000000"), ("Dark Gray", "#374151"), ("Navy", "#1e3a5f"),
            ("Dark Red", "#7f1d1d"), ("Dark Green", "#14532d"),
        ],
        _ => &[],
    }
}

pub(crate) fn appearance_choices(key: &str, current: &Value) -> Vec<Value> {
    match key {
        "textOpacity" | "backgroundOpacity" => {
            let min = if key == "textOpacity" { 5 } else { 0 };
            let mut steps: Vec<Value> = (min..=100).step_by(5).map(Value::from).collect();
            if let Some(number) = current.as_f64() {
                let pos = steps.partition_point(|v| v.as_f64().unwrap() < number);
                if steps.get(pos).and_then(Value::as_f64) != Some(number) {
                    steps.insert(pos, current.clone());
                }
            }
            steps.into_iter().map(|value| {
                json!({"label": format!("{}%", value.as_f64().unwrap()), "value":value})
            }).collect()
        }
        "textOutline" => vec![json!({"label":"On","value":true}), json!({"label":"Off","value":false})],
        _ => named(key).iter().map(|(label, value)| json!({"label":label, "value":value})).collect(),
    }
}

pub(crate) fn choice_label(key: &str, value: &Value) -> String {
    if matches!(key, "textOpacity" | "backgroundOpacity") {
        if let Some(n) = value.as_f64() { return format!("{n}%") }
    }
    appearance_choices(key, value).into_iter().find(|row| row["value"] == *value)
        .and_then(|row| row["label"].as_str().map(str::to_owned))
        .unwrap_or_else(|| value.as_str().map(str::to_owned).unwrap_or_else(|| value.to_string()))
}

pub(crate) fn parse_appearance(input: &Value) -> Value {
    let source = decoded(input);
    let mut look = default_appearance();
    for (key, field) in look.as_object_mut().unwrap() {
        let value = &source[key.as_str()];
        let valid = match key.as_str() {
            "textOpacity" | "backgroundOpacity" => value.as_f64()
                .map(|n| Value::from(percent(n, u8::from(key == "textOpacity")))),
            "fontFamily" => word(value).map(Value::from),
            "fontColor" | "textOutlineColor" | "backgroundColor" => value.as_str().and_then(colour).map(Value::from),
            "textOutline" => value.as_bool().map(Value::from),
            _ => named(key).iter().any(|&(_, v)| value == v).then(|| value.clone()),
        };
        if let Some(valid) = valid { *field = valid; }
    }
    look
}

pub(crate) fn caption_style(reply: &Value) -> Option<Value> {
    if reply["returnValue"] != true
        || reply.get("category").is_some_and(|v| v != "caption")
        || reply.get("method").is_some_and(|v| v != "getSystemSettings")
        || reply.get("subscribed").is_some_and(|v| v != false)
    {
        return None;
    }
    let tv = &reply["settings"];
    if tv["captionStyle"] != "manual" {
        return None;
    }
    let size = match tv["captionSize"].as_str()? {
        "small" => "small",
        "standard" => "large",
        "large" => "xlarge",
        _ => return None,
    };
    let colour = |field: &str| {
        let name = tv[field].as_str()?;
        CAPTION_COLORS.iter().find(|(label, _)| label.eq_ignore_ascii_case(name))
            .map(|&(_, hex)| hex)
            .filter(|_| name.bytes().all(|c| c.is_ascii_lowercase()) && name != "gray")
    };
    let opacity = |field: &str| match tv[field].as_str()? {
        "transparent" => Some(0),
        "translucent" => Some(60),
        "solid" => Some(100),
        _ => None,
    };
    let background = opacity("captionBgOpacity")?;
    let text_opacity = opacity("captionTextOpacity")?;
    let edge_colour = colour("captionEdgeColor")?;
    let edge = match tv["captionEdgeType"].as_str()? {
        "none" => Some(false),
        "uniform" => Some(true),
        // Luge's plain-text renderer has no bevel or directional edge effect.
        "raised" | "depressed" | "left_drop_shadow" | "right_drop_shadow" => None,
        _ => return None,
    };
    let mut look = json!({
        "fontSize":size, "fontColor":colour("captionTextColor")?,
        "backgroundColor":colour("captionBgColor")?,
        "backgroundOpacity":background, "backgroundStyle":if background == 0 { "none" } else { "box" },
    });
    if text_opacity > 0 { look["textOpacity"] = text_opacity.into(); }
    if let Some(edge) = edge {
        look["textOutline"] = edge.into();
        look["textOutlineColor"] = edge_colour.into();
    }
    Some(look)
}
