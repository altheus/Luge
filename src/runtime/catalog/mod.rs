//! Catalog decisions for one runtime. Callers own viewer validation, request
//! ordering, clocks, and Store commits. No session or credential is retained.
use serde_json::{json, Value};

pub(crate) mod browse;
pub(crate) mod dates;
pub(crate) mod episodes;
pub(crate) mod home;
pub(crate) mod layout;
pub(crate) mod metadata;
pub(crate) mod pick;

fn list(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

fn strings(value: &Value) -> impl Iterator<Item = &str> {
    list(value).iter().filter_map(Value::as_str)
}

fn temporary(who: &Value) -> bool {
    !who["temporary"].is_null() && who["temporary"] != false
}

pub(crate) fn home_rails_key(who: &Value) -> String {
    json!([who["serverUrl"], who["userId"], text(&who["profileId"])]).to_string()
}

#[cfg(test)]
mod tests;
