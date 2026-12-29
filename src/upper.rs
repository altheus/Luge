//! Local defaults only. Silo owns pair validation and the file/track digest.
//! Never forward the digest map to the player or restore a selection here.
use serde::Serialize;
use serde_json::Value;
use spool_handoff::SecondaryStyle;
use std::collections::BTreeMap;

const LIMIT: usize = 128;

fn digest(key: &str) -> bool {
    key.len() == 64 && key.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

fn delay(value: &Value) -> Option<i32> {
    value.as_i64().filter(|v| (-60_000..=60_000).contains(v)).map(|v| v as i32)
}

fn style(value: &Value) -> Option<SecondaryStyle> {
    // Serde also accepts positional structs. Require the named wire object.
    value.as_object()?;
    let parsed = serde_json::from_value::<SecondaryStyle>(value.clone()).ok()?;
    (serde_json::to_value(parsed).ok()? == *value).then_some(parsed)
}

#[derive(Default, Serialize)]
pub(crate) struct Preferences {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) style: Option<SecondaryStyle>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) offsets_ms: BTreeMap<String, i32>,
}

impl Preferences {
    pub(crate) fn read(raw: Option<String>) -> Self {
        // The largest compact v1 record is under 10 KiB. Bound corrupt input
        // before parsing and never copy unknown fields back into an open.
        let Some(value) = raw.filter(|s| s.len() <= 16_384)
            .and_then(|s| serde_json::from_str::<Value>(&s).ok()) else { return Self::default() };
        Self::from_seed(&value)
    }

    pub(crate) fn from_seed(value: &Value) -> Self {
        let mut prefs = Self { style: style(&value["style"]), ..Self::default() };
        if let Some(map) = value["offsets_ms"].as_object().filter(|m| m.len() <= LIMIT) {
            for (key, value) in map {
                if !digest(key) { continue }
                if let Some(ms) = delay(value).filter(|ms| *ms != 0) {
                    prefs.offsets_ms.insert(key.clone(), ms);
                }
            }
        }
        prefs
    }

    pub(crate) fn edit(&mut self, message: &Value) -> Option<()> {
        let key = message["key"].as_str().filter(|s| digest(s))?;
        // Validate both requested changes before applying either. Missing
        // means unchanged, whereas a present null is invalid.
        let appearance = match message.get("style") {
            Some(value) => Some(style(value)?),
            None => None,
        };
        let ms = match message.get("delay_ms") {
            Some(value) => Some(delay(value)?),
            None => None,
        };
        if appearance.is_none() && ms.is_none() { return None }
        if let Some(new) = appearance { self.style = Some(new); }
        match ms {
            None => {}
            Some(0) => { self.offsets_ms.remove(key); }
            Some(v) => {
                // Stable across restarts without a separate usage history.
                // Keep the new edit even if its key sorts first.
                if self.offsets_ms.len() == LIMIT && !self.offsets_ms.contains_key(key) {
                    self.offsets_ms.pop_first();
                }
                self.offsets_ms.insert(key.to_owned(), v);
            }
        }
        Some(())
    }
}
