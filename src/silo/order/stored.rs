//! An explicit Details choice belongs to one file and one stored row.
//! Only the negotiated combined index leaves this resolver.
use super::{captions, pick, Value};

#[cfg(test)]
mod tests;

pub(in crate::silo) struct Stored {
    file: u64,
    id: u64,
    language: String,
    impaired: bool,
}

// V2 uses decimal strings. The playback plan can contain JSON integers.
// Do not use the floating-point helper used for times and display values.
fn decimal(s: &str) -> Option<u64> {
    let n = s.parse::<u64>().ok()?;
    (n > 0 && n.to_string() == s).then_some(n)
}

pub(super) fn number(value: &Value) -> Option<u64> {
    match value {
        Value::String(s) => decimal(s),
        _ => value.as_u64().filter(|n| *n > 0),
    }
}

// V2 projects a canonical language while v3 can retain an ISO alias.
// Keep every suffix, including region and script, and distinguish an
// unspecified language from an explicit metadata tag such as und or mul.
fn language(value: &Value) -> Option<String> {
    let raw = value.as_str()?;
    if raw.is_empty() { return Some(String::new()) }
    let tag = raw.to_ascii_lowercase().replace('_', "-");
    let (base, suffix) = tag.split_at(tag.find('-').unwrap_or(tag.len()));
    if tag.len() > 64 || !base.bytes().all(|c| c.is_ascii_alphabetic())
        || !((2..=3).contains(&base.len()) || (matches!(base, "i" | "x") && !suffix.is_empty()))
        || tag.split('-').skip(1).any(|s| !(1..=8).contains(&s.len()) || !s.bytes().all(|c| c.is_ascii_alphanumeric()))
    { return None }
    let primary = pick::language(value).unwrap_or_else(|| base.to_owned());
    Some(format!("{primary}{suffix}"))
}

/// Old inventories can name a single local file without a session route.
/// Keep their number in a different namespace. A verified download can
/// never downgrade to a legacy row or follow a contradictory signed link.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Binding {
    Verified(u64),
    Legacy(u64),
}

impl Binding {
    pub(super) fn checked(row: &Value, bound: bool, unique: &std::collections::BTreeSet<u64>) -> Option<Self> {
        if row["source"] != "downloaded" { return None }
        let id = number(&row["stored_subtitle_id"])?;
        if !unique.contains(&id) { return None }
        if bound { return Some(Self::Verified(id)) }
        let name = row["url"].as_str()?.strip_prefix('/')?;
        (!name.is_empty() && !name.contains(['/', '?', '#', '%', '\\'])
            && ["file_id", "media_file_id", "track_id", "sync_key", "stream_index", "container_track_id"]
                .iter().all(|field| row.get(*field).is_none()))
            .then_some(Self::Legacy(id))
    }
}

impl Stored {
    pub(in crate::silo) fn parse(pick: &Value) -> Option<Self> {
        if pick.as_object()?.len() != 4 { return None }
        Some(Self {
            file: decimal(pick["fileId"].as_str()?)?,
            id: decimal(pick["id"].as_str()?)?,
            language: language(&pick["language"])?,
            impaired: pick["hearingImpaired"].as_bool()?,
        })
    }

    pub(in crate::silo) fn resolve(&self, plan: &Value, file: &Value) -> Option<i64> {
        if number(&plan["effective_media_file_id"])? != self.file || number(&file["file_id"])? != self.file {
            return None;
        }
        // Check before filtering. A duplicate with no URL or an unsupported
        // format must not make the remaining row look unique.
        let mut found = None;
        let key = format!("stored-{}", self.id);
        let raw = plan["subtitle"]["inventory"].as_array()?;
        for row in raw {
            let identity = match row.get("stored_subtitle_id") {
                Some(id) => Some(number(id)?),
                None => None,
            };
            if identity == Some(self.id) {
                if found.replace(row).is_some() { return None }
            } else if row["sync_key"] == key { return None }
        }
        let row = found?;
        if row["source"] != "downloaded" || row["hearing_impaired"].as_bool()? != self.impaired
            || row.get("sync_key").is_some_and(|v| v.as_str() != Some(key.as_str()))
            || row.get("delivery").is_some_and(|v| v.as_str() != Some("sidecar"))
            || row.get("unplayable").is_some_and(|v| v.as_bool() != Some(false))
            || row.get("stream_index").is_some() || row.get("container_track_id").is_some()
        { return None }
        for field in ["file_id", "media_file_id"] {
            if row.get(field).is_some_and(|id| number(id) != Some(self.file)) { return None }
        }
        // V2 trims provider language codes before projection. Only the raw
        // v3 inventory can carry padding. Keep private choices strict and
        // never turn a blank token into a missing language.
        let lang = match row.get("language") {
            Some(Value::String(raw)) if raw.trim() != raw => {
                let code = raw.trim();
                if code.is_empty() { return None }
                language(&Value::from(code))?
            }
            Some(tag) => language(tag)?,
            None => String::new(),
        };
        if lang != self.language {
            // V2 canonicalizes the provider code. V3 keeps the raw value
            // without a provider field. Only accept the exact V2 projection
            // for these legacy SubDL tokens on the already identified row.
            let expected = match row["language"].as_str()?.trim().to_ascii_uppercase().as_str() {
                "BR_PT" => "pt-br",
                "ZH_BG" => "zh-hant",
                _ => return None,
            };
            if self.language != expected { return None }
        }

        // Use precisely the same rows as the actual order. This also rejects
        // duplicate combined indexes and links the player cannot render.
        let caption = captions(plan, file).into_iter().find(|c| std::ptr::eq(c.track, row))?;
        let index = caption.index;
        if row["combined_index"].as_str().is_some_and(|s| s != index.to_string()) { return None }
        let track = format!("file:{}:subtitle:{index}", self.file);
        if row.get("track_id").is_some_and(|v| v.as_str() != Some(track.as_str()))
            || raw.iter().any(|other| !std::ptr::eq(other, row) && other["track_id"] == track)
        { return None }
        Self::link(self.file, self.id, plan["session_id"].as_str()?, index, row["url"].as_str()?)?;
        Some(index)
    }

    // Silo freezes downloaded links with both IDs. A bare ordinal URL
    // could resolve to another download after the inventory is reordered.
    // Validate the published route without rebuilding or exposing the URL.
    pub(super) fn link(expected_file: u64, expected_id: u64, session: &str, index: i64, url: &str) -> Option<()> {
        if session.is_empty() || !session.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            || url.contains(['#', ';', '\\']) || !url.bytes().all(|b| b.is_ascii_graphic()) { return None }
        let (path, query) = url.split_once('?')?;
        let path = path.strip_prefix("/api/v2").unwrap_or(path);
        let (stem, extension) = path.rsplit_once('.')?;
        if stem != format!("/stream/{session}/subtitles/{index}")
            || !matches!(extension, "vtt" | "srt" | "ass" | "ssa") { return None }
        let (mut file, mut id) = (None, None);
        for field in query.split('&') {
            let (name, value) = field.split_once('=')?;
            match name {
                "file_id" if file.is_none() => file = Some(decimal(value)?),
                "downloaded_subtitle_id" if id.is_none() => id = Some(decimal(value)?),
                "file_id" | "downloaded_subtitle_id" | "external_subtitle_key" | "embedded_stream_index" => return None,
                // Disallow encoded names that could hide a second identity.
                _ if name.is_empty() || name.contains('%') => return None,
                _ => {}
            }
        }
        (file == Some(expected_file) && id == Some(expected_id)).then_some(())
    }
}
