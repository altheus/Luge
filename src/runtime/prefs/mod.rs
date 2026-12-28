//! Luge preferences. The caller owns Store, the active session, network
//! requests, the monotonic clock and the native title selector.
pub(crate) mod labels;
pub(crate) mod language;
pub(crate) mod local;
pub(crate) mod settings;
pub(crate) mod style;
pub(crate) mod subtitles;
pub(crate) mod tracks;

#[cfg(test)]
mod tests;

use serde_json::Value;

fn list(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn word(value: &Value) -> Option<&str> {
    value.as_str().map(str::trim).filter(|s| !s.is_empty())
}

fn colour(raw: &str) -> Option<String> {
    let digits = raw.strip_prefix('#')?;
    (digits.len() == 6 && digits.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| raw.to_ascii_lowercase())
}

fn project(value: &Value, fields: &[&str]) -> Value {
    Value::Object(fields.iter().filter_map(|&key| {
        Some((key.to_owned(), value.get(key)?.clone()))
    }).collect())
}
