//! Both slots require distinct text tracks bound to this original file.
//! A linked address never grants access to an embedded stream.
use spool_handoff::EmbeddedPrimary;
use super::{caption_resource, external_pin, stored, subtitle_id, BTreeSet, Caption, CaptionKey, Value};

// Validate the full binding before looking at dual playback support. A
// manual single-track choice needs the same proof across a replacement.
pub(super) fn bound(
    plan: &Value, file: &Value, caption: &Caption<'_>, downloads: &BTreeSet<u64>,
    tracks: &BTreeSet<&str>, sync: &BTreeSet<&str>,
) -> bool {
    let row = caption.track;
    let Some(file_id) = stored::number(&file["file_id"]) else { return false };
    if stored::number(&plan["effective_media_file_id"]) != Some(file_id) || caption.ordinal.is_some()
        || row.get("delivery").is_some_and(|v| v != "sidecar")
        || row.get("unplayable").is_some_and(|v| v != false)
        || row.get("stream_index").is_some() || row.get("container_track_id").is_some()
        || ["file_id", "media_file_id"].iter().any(|key| row.get(*key).is_some_and(|v| stored::number(v) != Some(file_id)))
    { return false }
    let Some(session) = plan["session_id"].as_str() else { return false };
    let Some(url) = row["url"].as_str() else { return false };
    let Some((path, _)) = caption_resource(url) else { return false };
    let index = caption.index;
    let name = format!("file:{file_id}:subtitle:{index}");
    if row.get("track_id").is_some_and(|v| v != &name || !tracks.contains(name.as_str()))
        || row["combined_index"].as_str().is_some_and(|n| n != index.to_string())
    { return false }
    match row["source"].as_str() {
        Some("downloaded") => {
            let Some(id) = stored::number(&row["stored_subtitle_id"]) else { return false };
            let key = format!("stored-{id}");
            downloads.contains(&id)
                && row.get("sync_key").is_none_or(|v| v == &key && sync.contains(key.as_str()))
                && stored::Stored::link(file_id, id, session, index, url).is_some()
        }
        // caption_keys also verifies the pin, file, session and uniqueness
        // over the full inventory, including unsupported or hidden rows.
        Some("external") => row.get("stored_subtitle_id").is_none() && external_pin(row).is_some()
            && path.strip_prefix("/api/v2").unwrap_or(path).rsplit_once('.').is_some_and(|(stem, _)|
                stem == format!("/stream/{session}/subtitles/{index}")),
        _ => false,
    }
}

// A combined index identifies a menu row. The embedded ordinal addresses
// the decoder, and the absolute stream index must agree with the demuxer.
// Do not use the optional sidecar URL to identify an in-file stream.
#[derive(Clone, PartialEq)]
pub(super) struct Embedded {
    file: u64,
    ordinal: u32,
    stream: u32,
    container_id: Option<String>,
}

pub(super) fn embedded(
    plan: &Value, file: &Value, c: &Caption<'_>, tracks: &BTreeSet<&str>, streams: &BTreeSet<u64>,
) -> Option<Embedded> {
    let ordinal = c.ordinal?;
    let row = c.track;
    let file = stored::number(&file["file_id"])?;
    let stream = row["stream_index"].as_u64()?;
    let track = row["track_id"].as_str()?;
    if c.format != "subrip" || row["source"] != "embedded" || plan["delivery"] != "original_http"
        || stored::number(&plan["effective_media_file_id"]) != Some(file)
        || plan["session_id"].as_str()?.trim().is_empty()
        || !streams.contains(&stream) || stream > i32::MAX as u64
        || !tracks.contains(track) || track != format!("file:{file}:subtitle:{}", c.index)
        || row["combined_index"].as_i64() != Some(c.index)
        || row.get("stored_subtitle_id").is_some() || row.get("sync_key").is_some()
        || row.get("delivery").is_some_and(|v| v != "sidecar")
        || row.get("unplayable").is_some_and(|v| v != false)
        || ["file_id", "media_file_id"].iter().any(|key| row.get(*key).is_some_and(|v| stored::number(v) != Some(file)))
    { return None }
    let container_id = match row.get("container_track_id") {
        None => None,
        Some(id) => Some(id.as_str().filter(|s| !s.trim().is_empty())?.to_owned()),
    };
    Some(Embedded { file, ordinal, stream: stream as u32, container_id })
}

pub(in crate::silo) fn candidates(keys: &[CaptionKey]) -> (Vec<String>, Vec<EmbeddedPrimary>) {
    let links: Vec<_> = keys.iter().filter(|k| k.pair_link).map(|k| subtitle_id(k.index())).collect();
    let embedded: Vec<_> = keys.iter().filter_map(|k| Some(EmbeddedPrimary {
        id: subtitle_id(k.index()), stream_index: k.pair_stream.as_ref()?.stream,
    })).collect();
    if links.len() + embedded.len() < 2 { return Default::default() }
    (links, embedded)
}

/// The numbers in this value always address Play's mounted inventory.
/// No secondary choice is written to the profile or sent to the server.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::silo) struct Pair {
    primary: i64,
    second: i64,
}

impl Pair {
    pub(in crate::silo) fn reported(
        keys: &[CaptionKey], primary: Option<i64>, first: Option<&str>, other: Option<&str>,
    ) -> Option<Self> {
        let primary = primary?;
        let second = super::number(other?)?;
        if primary == second || subtitle_id(primary) != first? || subtitle_id(second) != other? { return None }
        let eligible = |index| keys.iter().any(|k| k.index() == index && (k.pair_link || k.pair_stream.is_some()));
        (eligible(primary) && eligible(second)).then_some(Self { primary, second })
    }

    pub(in crate::silo) fn id(self) -> String { subtitle_id(self.second) }

    /// The freshly resolved saved primary was selected explicitly. The
    /// upper selection still needs its own exact identity on this file.
    pub(in crate::silo) fn with_saved(self, old: &[CaptionKey], next: &[CaptionKey], primary: i64) -> Option<Self> {
        let second = resolve(self.second, old, next)?;
        Self::reported(next, Some(primary), Some(&subtitle_id(primary)), Some(&subtitle_id(second)))
    }

    /// The caller checks the file. Unlike the primary, neither half of a
    /// pair may fall back to a track with a similar language or title.
    pub(in crate::silo) fn follow(self, old: &[CaptionKey], next: &[CaptionKey], chosen: Option<i64>) -> Option<Self> {
        let primary = resolve(self.primary, old, next)?;
        let second = resolve(self.second, old, next)?;
        (Some(primary) == chosen && second != primary).then_some(Self { primary, second })
    }
}

fn resolve(index: i64, old: &[CaptionKey], next: &[CaptionKey]) -> Option<i64> {
    let was = old.iter().find(|k| k.index() == index)?;
    let mut matches = next.iter().filter(|k| match &was.pair_stream {
        Some(id) => k.pair_stream.as_ref() == Some(id),
        None => was.pair_link && k.pair_link && k.stored == was.stored && k.sidecar == was.sidecar,
    });
    let found = matches.next()?;
    (matches.next().is_none() && was.format == found.format
        && was.same_dialogue(&found.row, &found.row["label"])
        && was.row["language"] == found.row["language"]).then(|| found.index())
}

// Only the app sees stable identities. A new menu position, renewed link
// or signed query must never become a different film's preference key.
fn upper_key(file: &Value, key: &CaptionKey) -> Option<String> {
    use sha2::{Digest, Sha256};
    let file = stored::number(&file["file_id"])?;
    let mut digest = Sha256::new();
    digest.update(b"luge-upper-v1\0");
    digest.update(file.to_be_bytes());
    if let Some(track) = &key.pair_stream {
        if track.file != file { return None }
        digest.update(b"embedded\0");
        digest.update(track.ordinal.to_be_bytes());
        digest.update(track.stream.to_be_bytes());
        // Keep optional container identity and dialogue metadata separate
        // from the mutable menu number, display name and signed address.
        digest.update(serde_json::to_vec(&(&track.container_id, &key.row["language"],
            super::yes(&key.row["forced"]), super::yes(&key.row["hearing_impaired"]),
            super::pick::commentary(&key.row["label"]))).ok()?);
        return Some(data_encoding::HEXLOWER.encode(&digest.finalize()))
    }
    if !key.pair_link { return None }
    match (key.stored, key.sidecar) {
        (Some(stored::Binding::Verified(id)), None) => {
            digest.update(b"download\0");
            digest.update(id.to_be_bytes());
        }
        (None, Some(pin)) => {
            digest.update(b"external\0");
            digest.update(pin);
        }
        _ => return None,
    }
    Some(data_encoding::HEXLOWER.encode(&digest.finalize()))
}

impl Pair {
    pub(in crate::silo) fn upper_key(self, file: &Value, mounted: &[CaptionKey]) -> Option<String> {
        upper_key(file, mounted.iter().find(|k| k.index() == self.second)?)
    }
}

pub(in crate::silo) fn upper_settings(
    file: &Value, mounted: &[CaptionKey], prefs: &crate::upper::Preferences,
) -> Option<spool_handoff::SecondarySettings> {
    let mut settings = spool_handoff::SecondarySettings { style: prefs.style, ..Default::default() };
    for key in mounted {
        let Some(id) = upper_key(file, key) else { continue };
        if let Some(&delay) = prefs.offsets_ms.get(&id) {
            settings.offsets_ms.insert(subtitle_id(key.index()), delay);
        }
    }
    (settings.style.is_some() || !settings.offsets_ms.is_empty()).then_some(settings)
}
