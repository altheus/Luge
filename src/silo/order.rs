//! Silo's plan as the player's order.
//!
//! Track numbers: Silo's number of a sound is its place in the file. Its subtitles count those beside the file first, then
//! those in it, then downloaded ones, so one in the file is found by its rank among its kind; one that can't be shown keeps
//! its place in that count and is left out.
use super::{index, list, low, num, pick, plan::Active, sound, text, yes};
use serde_json::Value;
use spool_handoff::*;
mod signal;
use std::collections::{BTreeMap, BTreeSet};

mod paired;
pub(super) use paired::{Pair, candidates, upper_settings};
mod stored;
pub(super) use stored::Stored;

fn whole(v: &Value) -> u32 { num(v).map_or(0, |n| n.round().max(0.0) as u32) }
fn ms(seconds: &Value) -> u64 { num(seconds).map_or(0, |n| (n * 1000.0).round().max(0.0) as u64) }
fn either<'a>(a: &'a Value, b: &'a Value) -> &'a Value { if a.is_null() || a == "" { b } else { a } }
pub fn sound_id(at: i64) -> String { format!("a{at}") }
pub fn subtitle_id(at: i64) -> String { format!("s{at}") }
/// The number in an id made by one of these.
pub fn number(id: &str) -> Option<i64> { id.get(1..)?.parse().ok() }

/// The signed-in server and the sign-in as a request carries it.
#[derive(Clone, Debug, Default)]
pub struct Way { pub server: String, pub heads: BTreeMap<String, Secret> }
impl Way {
    /// A path is the server's own.
    fn whole(&self, url: &str) -> String {
        if url.contains("://") { return url.into() }
        format!("{}/{}", self.server.trim_end_matches('/'), url.trim_start_matches('/'))
    }
    /// The sign-in goes to the signed-in server and nowhere else.
    pub fn link(&self, url: &str) -> Link {
        let url = self.whole(url);
        let headers = if read_ahead::same_origin(&self.server, &url) { self.heads.clone() } else { BTreeMap::new() };
        Link { url: Secret(url), headers, monitor_node: false }
    }
    /// A film's or a subtitle's address: a path is one of the API's.
    fn stream(&self, url: &str) -> Link {
        if url.contains("://") || url.starts_with("/api/") { self.link(url) } else { self.link(&format!("/api/v2/{}", url.trim_start_matches('/'))) }
    }
    fn maybe(&self, url: &Value) -> Option<Link> { (!text(url).is_empty()).then(|| self.link(text(url))) }
}
fn headers(of: &Value) -> BTreeMap<String, Secret> { of.as_object().into_iter().flatten().filter_map(|(k, v)| Some((k.clone(), Secret(v.as_str()?.into())))).collect() }

/// Where the film is read. The address for several connections is used as given, and a signed one needs no sign-in either;
/// `sign_in` adds it for a server that turned the signed one down.
pub fn media(way: &Way, plan: &Value, sign_in: bool) -> Link {
    let stream = &plan["stream"];
    let primary = text(&stream["url"]);
    if super::transcode::hls(plan) {
        // Silo signs the playlist and its children. No account headers on this route.
        let mut link = way.stream(primary);
        link.headers.clear();
        return link
    }
    let parallel = text(&stream["parallel_range_url"]);
    let ranged = !parallel.is_empty() && !sign_in;
    let mut link = way.stream(if ranged { parallel } else { primary });
    let local = read_ahead::same_origin(&way.server, &link.url.0);
    // A separate parallel URL can be the API's media origin. A node
    // supplies its own absolute direct-play URL in both fields (§4.2).
    link.monitor_node = !local && read_ahead::same_origin(primary, &link.url.0);
    if ranged || !sign_in && (link.url.0.contains("?st=") || link.url.0.contains("&st=")) { link.headers.clear() }
    if !ranged {
        link.headers.extend(headers(&stream["headers"]).into_iter().filter(|(key, _)| {
            local || !matches!(key.trim().to_ascii_lowercase().as_str(),
                "authorization" | "cookie" | "proxy-authorization" | "x-profile-token" | "x-profile-id")
                && !way.heads.keys().any(|h| h.eq_ignore_ascii_case(key.trim()))
        }));
    }
    link
}

/// A server may offer a separate web media origin for parallel reads (§4.2).
/// After a refusal, keep the signed primary on the API for every later reopen.
pub(super) fn select_origin(way: &Way, plan: &mut Value) -> bool {
    let primary = text(&plan["stream"]["url"]);
    if primary.is_empty() || !read_ahead::same_origin(&way.server, &way.stream(primary).url.0) { return false }
    let parallel = text(&plan["stream"]["parallel_range_url"]);
    if parallel.is_empty() || read_ahead::same_origin(&way.server, &way.stream(parallel).url.0) { return true }
    let signed = primary.split('#').next().and_then(|path| path.split_once('?'))
        .is_some_and(|(_, query)| query.split('&').any(|p| p.strip_prefix("st=").is_some_and(|s| !s.is_empty())));
    if !signed { return false }
    plan["stream"]["parallel_range_url"] = Value::Null;
    true
}

/// FFmpeg's name for a format Silo may call something else.
fn codec(name: &str) -> String {
    match name { "srt" => "subrip", "vtt" => "webvtt", "ssa" => "ass", "tx3g" => "mov_text", "pgs" | "pgssub" | "sup" => "hdmv_pgs_subtitle", "dvdsub" | "vobsub" => "dvd_subtitle", "dvbsub" => "dvb_subtitle", other => other }.into()
}
fn within(track: &Value) -> bool { low(&track["source"]) == "embedded" }
/// Nothing can show it: the server says so, or its probe didn't know the format.
pub fn unplayable(track: &Value) -> bool { yes(&track["unplayable"]) || within(track) && text(&track["codec"]).is_empty() }
// An inventory number selects a row on the server. An embedded ordinal selects a
// stream in the original file. Even rejected embedded rows consume an ordinal.
fn at(track: &Value) -> i64 {
    let v = &track["combined_index"];
    v.as_i64().or_else(|| text(v).parse().ok()).filter(|n| (0..=i32::MAX as i64).contains(n)).unwrap_or(-1)
}
fn container(plan: &Value, file: &Value) -> String { low(either(&plan["source"]["container"], either(&file["container"], &plan["stream"]["container"]))) }

struct Caption<'a> {
    track: &'a Value,
    index: i64,
    ordinal: Option<u32>,
    format: String,
}

impl Caption<'_> {
    /// Only the fields used for display and preference matching leave the player.
    fn page(&self) -> Value {
        let mut row = serde_json::json!({ "combined_index": self.index });
        for key in ["source", "label", "codec", "language"] {
            if let Some(value) = self.track[key].as_str() { row[key] = value.into() }
        }
        for key in ["forced", "hearing_impaired", "default"] {
            if let Some(value) = self.track[key].as_bool() { row[key] = value.into() }
        }
        row
    }
}

// As in Plyn's embedded_subtitle_renderable, after normalising codec aliases.
fn embedded_format(format: &str) -> bool {
    matches!(format, "subrip" | "ass" | "mov_text" | "movtext" | "webvtt" | "text" |
        "hdmv_pgs_subtitle" | "dvd" | "dvd_subtitle" | "dvb_subtitle" |
        "vplayer" | "pjs" | "jacosub" | "microdvd" | "sami" | "realtext" |
        "subviewer" | "subviewer1" | "stl" | "mpl2")
}

// Watch has no negotiated URL. Keep unknown external formats eligible
// for server text conversion, but never offer a raw bitmap sidecar. The
// final inventory still checks the actual link, format and stream ordinal.
pub(crate) fn catalog_caption_supported(track: &Value) -> bool {
    if yes(&track["unplayable"]) || track["delivery"] == "burn_in_only" { return false }
    let format = codec(&low(&track["codec"]));
    if yes(&track["external"]) || track["source"] == "downloaded" {
        !matches!(format.as_str(), "hdmv_pgs_subtitle" | "dvd_subtitle" | "dvd" | "dvb_subtitle" | "dvb_teletext")
    } else {
        embedded_format(&format)
    }
}

fn linked_format(url: &str, format: String) -> Option<String> {
    if url.is_empty() { return None }
    // A Silo .srt without original=1 still serves WebVTT. Never rebuild a signed URL.
    let link = url.split('#').next().unwrap_or("");
    let (path, query) = link.split_once('?').unwrap_or((link, ""));
    let served = match path.rsplit_once('.').map(|(_, end)| end.to_ascii_lowercase()).as_deref() {
        Some("srt") if !query.split('&').any(|p| p == "original=1") => "webvtt".into(),
        Some(ext @ ("vtt" | "srt" | "ass" | "ssa" | "sup")) => codec(ext),
        _ => format,
    };
    // Plyn draws bitmap tracks from the file. Its sidecar reader handles text.
    matches!(served.as_str(), "subrip" | "ass" | "webvtt").then_some(served)
}

fn captions<'a>(plan: &'a Value, file: &Value) -> Vec<Caption<'a>> {
    let mut all: Vec<_> = list(&plan["subtitle"]["inventory"]).iter().map(|t| (at(t), t)).collect();
    all.sort_by_key(|&(index, _)| index);
    let kind = container(plan, file);
    let matroska = ["mkv", "matroska", "webm"].iter().any(|k| kind.contains(k));
    let mut rank = 0;
    let mut ordinals_known = true;
    all.iter().enumerate().filter_map(|(i, &(index, track))| {
        let ordinal = rank;
        if within(track) {
            rank += 1;
            if index < 0 { ordinals_known = false }
        }
        if index < 0 || unplayable(track)
            || i > 0 && all[i - 1].0 == index || i + 1 < all.len() && all[i + 1].0 == index {
            return None;
        }
        let format = codec(&low(&track["codec"]));
        // Matroska WebVTT needs the server's own link.
        let ordinal = match low(&track["source"]).as_str() {
            "embedded" if format == "webvtt" && matroska => None,
            "embedded" if ordinals_known && embedded_format(&format) => Some(ordinal),
            "external" | "downloaded" => None,
            _ => return None,
        };
        let format = if ordinal.is_none() { linked_format(text(&track["url"]), format)? } else { format };
        Some(Caption { track, index, ordinal, format })
    }).collect()
}

// A refreshed URL can point at the same track. A reused number can point at
// a different one. Keep the mounted identities apart from signed addresses.
#[derive(Clone, PartialEq)]
pub(super) struct CaptionKey {
    row: Value,
    ordinal: Option<u32>,
    format: String,
    stored: Option<stored::Binding>,
    sync: Option<String>,
    stream: Option<u64>,
    unique_sync: bool,
    embedded_ambiguous: bool,
    sidecar: Option<[u8; 32]>,
    // Part of fast-renewal equality. A changed binding invalidates the open menu.
    pair_link: bool,
    pair_stream: Option<paired::Embedded>,
}

impl CaptionKey {
    pub fn index(&self) -> i64 { at(&self.row) }

    fn same_dialogue(&self, other: &Value, title: &Value) -> bool {
        let row = &self.row;
        pick::language(&row["language"]) == pick::language(&other["language"])
            && yes(&row["forced"]) == yes(&other["forced"])
            && yes(&row["hearing_impaired"]) == yes(&other["hearing_impaired"])
            && pick::commentary(&row["label"]) == pick::commentary(title)
    }

    /// Stay with the chosen track when a server reorders a session. Across
    /// originals the stream numbers and stored row IDs can be unrelated.
    pub fn follow(&self, next: &[Self], same_file: bool) -> Option<i64> {
        let was = &self.row;
        // Identical labels can trade menu slots when alignment requires a reopen.
        if same_file && low(&was["source"]) == "external" {
            let key = self.sidecar?;
            let c = next.iter().find(|c| c.sidecar == Some(key))?;
            return (c.same_dialogue(was, &was["label"])
                && c.format == self.format && c.row["label"] == was["label"]).then(|| c.index())
        }
        if same_file && low(&was["source"]) == "downloaded" {
            let binding = self.stored?;
            let c = next.iter().find(|c| c.stored == Some(binding))?;
            return c.same_dialogue(was, &was["label"]).then(|| c.index())
        }
        if same_file && self.embedded_ambiguous { return None }
        if same_file && next.contains(self) { return Some(self.index()) }
        if !same_file && pick::language(&was["language"]).is_none() { return None }
        next.iter().filter(|c| {
            if !c.same_dialogue(was, &was["label"]) { return false }
            if !same_file { return true }
            if c.row["source"] != was["source"] || c.embedded_ambiguous { return false }
            // A server can add or omit a stream number on refresh. Only a
            // unique key on both sides can bridge that gap. Two different
            // known streams are always different tracks in the same file.
            if self.stream != c.stream {
                return (self.stream.is_none() || c.stream.is_none())
                    && self.unique_sync && c.unique_sync && self.sync == c.sync
            }
            if self.sync.is_some() { return self.sync == c.sync }
            if self.stream.is_some() { return true }
            self.ordinal == c.ordinal && self.format == c.format && c.row["label"] == was["label"]
        }).min_by_key(|c| (
            pick::variant(&c.row["language"]) != pick::variant(&was["language"]),
            c.row["label"] != was["label"], c.row["source"] != was["source"], c.format != self.format,
        )).map(Self::index)
    }
}

// Count the whole inventory, including tracks omitted from the menu. A
// duplicate on either side of a reopen makes that identifier ambiguous.
fn external_pin(row: &Value) -> Option<&str> {
    let (_, query) = row["url"].as_str()?.split_once('?')?;
    query.split('&').find_map(|f| f.strip_prefix("external_subtitle_key="))
}

fn unique<T: Ord>(values: impl Iterator<Item = T>) -> BTreeSet<T> {
    let mut seen = BTreeMap::new();
    for value in values { seen.entry(value).and_modify(|only| *only = false).or_insert(true); }
    seen.into_iter().filter_map(|(v, only)| only.then_some(v)).collect()
}

// The server resolves an external path pin before the menu ordinal. Verify
// its file and route locally. Never keep a signed address in the choice.
fn sidecar_key(plan: &Value, row: &Value) -> Option<[u8; 32]> {
    use sha2::{Digest, Sha256};
    let (path, fields) = caption_resource(row["url"].as_str()?)?;
    let file = super::id(&plan["effective_media_file_id"]);
    let track = row["track_id"].as_str();
    let sync = row["sync_key"].as_str();
    let stream = row["stream_index"].as_u64();
    if row.get("stored_subtitle_id").is_some()
        || fields.iter().any(|f| f.starts_with("embedded_stream_index=") || f.starts_with("downloaded_subtitle_id="))
        || fields.iter().any(|f| f.starts_with("file_id=") && f.strip_prefix("file_id=") != Some(&file)) {
        return None
    }
    let identity = if let Some(pin) = external_pin(row) {
        let session = plan["session_id"].as_str()?;
        let path = path.strip_prefix("/api/v2").unwrap_or(path);
        let (stem, ext) = path.rsplit_once('.')?;
        let index = stem.strip_prefix(&format!("/stream/{session}/subtitles/"))?;
        if session.is_empty() || !session.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b,b'-'|b'_'))
            || !matches!(ext,"vtt"|"srt"|"ass"|"ssa") || index.parse::<u64>().ok()?.to_string() != index
            || file.parse::<u64>().ok()? == 0 || !fields.iter().any(|f| f.starts_with("file_id="))
            || pin.len() != 64 || !pin.bytes().all(|b| b.is_ascii_digit() || matches!(b,b'a'..=b'f'))
            || track.is_some_and(|id| id != format!("file:{file}:subtitle:{index}"))
            || sync.is_some_and(|id| id != format!("external-{pin}")) { return None }
        serde_json::to_vec(&("pin", file, pin, stream))
    } else if track.is_none() && sync.is_some() {
        // Legacy sidecars with an opaque sync key may change ordinal URLs.
        serde_json::to_vec(&("sync", &plan["session_id"], sync, stream))
    } else {
        serde_json::to_vec(&("route", track, path, fields, sync, stream))
    };
    Some(Sha256::digest(identity.ok()?).into())
}

pub(super) fn caption_keys(plan: &Value, file: &Value) -> Vec<CaptionKey> {
    let rows = list(&plan["subtitle"]["inventory"]);
    let tracks = unique(rows.iter().filter_map(|r| r["track_id"].as_str()));
    let sync = unique(rows.iter().filter_map(|r| r["sync_key"].as_str()));
    let streams = unique(rows.iter().filter_map(|r| r["stream_index"].as_u64()));
    let pins = unique(rows.iter().filter_map(external_pin));
    let downloads = unique(rows.iter().filter_map(|r| stored::number(&r["stored_subtitle_id"])));
    let sidecar = |r: &Value| {
        if low(&r["source"]) != "external"
            || r.get("track_id").is_some_and(|v| v.as_str().is_none_or(|s| s.trim().is_empty() || !tracks.contains(s)))
            || r.get("sync_key").is_some_and(|v| v.as_str().is_none_or(|s| s.trim().is_empty() || !sync.contains(s)))
            || r.get("stream_index").is_some_and(|v| v.as_u64().is_none_or(|i| !streams.contains(&i)))
            || external_pin(r).is_some_and(|pin| !pins.contains(pin)) { return None }
        sidecar_key(plan, r)
    };
    let mut keys: Vec<_> = captions(plan, file).into_iter().map(|c| {
        let bound = paired::bound(plan, file, &c, &downloads, &tracks, &sync);
        // Check the whole inventory, including tracks omitted from the menu.
        // A unique stream is sufficient even if its sync key is shared.
        let sync_key = c.track["sync_key"].as_str().filter(|s| !s.trim().is_empty());
        let unique_sync = sync_key.is_some_and(|k| sync.contains(k));
        let embedded_ambiguous = within(c.track) && {
            if !c.track["stream_index"].is_null() {
                c.track["stream_index"].as_u64().is_none_or(|i| !streams.contains(&i))
            } else {
                !c.track["sync_key"].is_null() && !unique_sync
            }
        };
        CaptionKey {
            unique_sync, embedded_ambiguous,
            pair_link: bound && plan["delivery"] == "original_http" && matches!(c.format.as_str(), "subrip" | "webvtt"),
            pair_stream: paired::embedded(plan, file, &c, &tracks, &streams),
            sidecar: sidecar(c.track),
            row: c.page(), ordinal: c.ordinal, format: c.format,
            stored: stored::Binding::checked(c.track, bound, &downloads),
            sync: sync_key.map(str::to_owned),
            stream: c.track["stream_index"].as_u64(),
        }
    }).collect();
    let identities = unique(keys.iter().filter_map(|c| c.sidecar));
    for c in &mut keys {
        c.sidecar = c.sidecar.filter(|k| identities.contains(k));
        if c.sidecar.is_none() && c.stored.is_none() { c.pair_link = false }
    }
    keys
}

// A node can return the same tracks in another menu order. Keep the mounted
// numbering in the local plan so that the player, phone, stored picks and
// later track reports all use the same IDs. Never rewrite a signed URL.
pub(super) fn align_inventory(active: &Active, next: &mut Value, file: &Value) -> bool {
    let old = &active.plan["subtitle"]["inventory"];
    let new = &next["subtitle"]["inventory"];
    // Unchanged legacy inventories do not need a mapping.
    if old == new { return true }
    let (Some(old), Some(new)) = (old.as_array(), new.as_array()) else { return false };
    if old.len() != new.len() || captions(next, file).len() != new.len() { return false }
    let mut before: Vec<_> = old.iter().collect();
    let mut after: Vec<_> = new.iter().collect();
    before.sort_by_key(|r| at(r));
    after.sort_by_key(|r| at(r));
    // Embedded rank, not menu position, selects a demux stream.
    if !before.iter().filter(|r| within(r)).map(|r| &r["track_id"])
        .eq(after.iter().filter(|r| within(r)).map(|r| &r["track_id"])) { return false }
    let mut by_id = BTreeMap::new();
    let (mut downloads, mut sync, mut streams) = (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
    for (i, row) in after.into_iter().enumerate() {
        let Some(id) = row["track_id"].as_str() else { return false };
        if row["combined_index"] != i || by_id.insert(id, row).is_some()
            || row.get("stored_subtitle_id").is_some_and(|v| stored::number(v).is_none_or(|n| !downloads.insert(n)))
            || row.get("sync_key").is_some_and(|v| v.as_str().is_none_or(|s| s.trim().is_empty() || !sync.insert(s)))
            || row.get("stream_index").is_some_and(|v| v.as_u64().is_none_or(|n| !streams.insert(n))) {
            return false
        }
    }
    let file_id = active.file();
    let mut mounted = Vec::with_capacity(old.len());
    for (i, row) in before.into_iter().enumerate() {
        let id = format!("file:{file_id}:subtitle:{i}");
        if row["combined_index"] != i || row["track_id"] != id { return false }
        let Some(fresh) = by_id.remove(id.as_str()) else { return false };
        let mut aligned = fresh.clone();
        aligned["combined_index"] = i.into();
        let mut expected = row.clone();
        if let (Some(was), Some(now)) = (row["url"].as_str(), fresh["url"].as_str()) {
            let Some(resource) = caption_resource(was) else { return false };
            if caption_resource(now) != Some(resource) { return false }
            expected["url"] = fresh["url"].clone();
        }
        if aligned != expected { return false }
        mounted.push(aligned);
    }
    next["subtitle"]["inventory"] = Value::Array(mounted);
    true
}

// Only the session signature may rotate. Keep the path, byte selection and
// every pinned identity field. Reject ambiguous queries and foreign routes.
fn caption_resource(url: &str) -> Option<(&str, Vec<&str>)> {
    if !url.starts_with('/') || url.starts_with("//") || url.contains(['#', ';', '\\'])
        || !url.bytes().all(|b| b.is_ascii_graphic()) { return None }
    let (path, query) = url.split_once('?').unwrap_or((url, ""));
    let mut fields = BTreeSet::new();
    let mut resource = Vec::new();
    if !query.is_empty() {
        for field in query.split('&') {
            let (key, value) = field.split_once('=')?;
            if key.is_empty() || key.contains('%') || value.is_empty() || !fields.insert(key) { return None }
            resource.push(if key == "st" { "st" } else { field });
        }
    }
    Some((path, resource))
}

/// Watch numbers are external-first, but that list can change before Start.
/// Prefer the probed stream identity when the server sends it on both sides.
pub(super) fn preview_caption(file: &Value, wanted: i64, next: &[CaptionKey]) -> Option<i64> {
    let tracks = pick::numbered(file);
    if tracks.is_empty() { return Some(wanted) }
    let (_, was) = tracks.iter().find(|(i, _)| *i == wanted)?;
    let source = if was["source"] == "downloaded" { "downloaded" }
        else if yes(&was["external"]) { "external" } else { "embedded" };
    let title = either(&was["title"], &was["embedded_title"]);
    let ordinal = wanted - tracks.iter().filter(|(_, t)| yes(&t["external"])).count() as i64;
    let format = codec(&low(&was["codec"]));
    let mut candidates = next.iter().filter(|c| {
        if c.row["source"] != source || !c.same_dialogue(was, title) { return false }
        if !format.is_empty() && codec(&low(&c.row["codec"])) != format { return false }
        if source == "embedded" {
            if let (Some(a), Some(b)) = (was["index"].as_u64(), c.stream) { return a == b }
            return c.ordinal.map_or(c.index() == wanted, |i| i64::from(i) == ordinal)
        }
        text(title).is_empty() || yes(&was["title_is_fallback"]) || low(title) == low(&c.row["label"])
    });
    // With hidden filenames Watch leaves the first sidecar untitled. The
    // session uses the plain language label for it and numbers the others.
    if source == "external" && (text(title).is_empty() || yes(&was["title_is_fallback"])) {
        let mut plain = candidates.clone().filter(|c| {
            let language = text(&c.row["language"]);
            !language.is_empty() && language.eq_ignore_ascii_case(text(&c.row["label"]))
        });
        if let Some(first) = plain.next() {
            return plain.next().is_none().then(|| first.index())
        }
    }
    let selected = candidates.next()?;
    candidates.next().is_none().then(|| selected.index())
}

pub fn page_inventory(plan: &Value, file: &Value) -> Vec<Value> {
    captions(plan, file).iter().map(Caption::page).collect()
}

pub fn page_caption(plan: &Value, file: &Value, index: i64) -> Option<Value> {
    captions(plan, file).iter().find(|c| c.index == index).map(Caption::page)
}

/// The menu, automatic selection and player all use the same usable rows.
fn subtitles(way: &Way, available: &[Caption<'_>], words: &Value) -> Vec<Subtitle> {
    available.iter().map(|c| {
        let t = c.track;
        let source = match c.ordinal {
            Some(ordinal) => SubtitleSource::File { ordinal },
            None => SubtitleSource::Link { link: way.stream(text(&t["url"])) },
        };
        let said = &words[c.index.to_string()];
        Subtitle {
            id: subtitle_id(c.index), source, codec: c.format.clone(), language: text(&t["language"]).into(), title: text(&t["label"]).into(), forced: yes(&t["forced"]), default: yes(&t["default"]), hearing_impaired: yes(&t["hearing_impaired"]),
            name: text(&said["name"]).into(), second: text(&said["second"]).into(), detail: text(&said["detail"]).into(),
        }
    }).collect()
}
/// Fresh addresses of the subtitles with a file of their own: their sign-in can expire during a film.
pub fn subtitle_links(way: &Way, plan: &Value, file: &Value) -> BTreeMap<String, Link> {
    subtitles(way, &captions(plan, file), &Value::Null).into_iter().filter_map(|s| match s.source { SubtitleSource::Link { link } => Some((s.id, link)), _ => None }).collect()
}

/// `Dolby 5.1`, `DTS 7.1`, `Stereo`: a sound that goes out untouched.
fn sound_words(track: &Value, atmos: bool) -> String {
    if atmos { return "Dolby Atmos".into() }
    let codec: String = low(&track["codec"]).chars().filter(char::is_ascii_alphanumeric).collect();
    let layout = text(&track["layout"]);
    let layout = if layout.len() >= 3 && layout.as_bytes()[0].is_ascii_digit() && layout.as_bytes()[1] == b'.' && layout.as_bytes()[2].is_ascii_digit() { &layout[..3] } else { "" };
    let channels = match whole(&track["channels"]) { 1 => "1.0", 2 => "2.0", 6 => "5.1", 7 => "6.1", 8 => "7.1", _ => layout };
    let family = match codec.as_str() { "truehd" => "Dolby TrueHD", "ac3" | "eac3" | "ec3" => "Dolby", c if c.starts_with("dts") || c.starts_with("dca") => "DTS", _ => "" };
    match (family, channels) { ("", "2.0") => "Stereo".into(), ("", "1.0") => "Mono".into(), ("", c) => c.into(), (f, "") => f.into(), (f, c) => format!("{f} {c}") }
}
fn sounds(file: &Value, rows: &Value) -> Vec<Audio> {
    list(&file["audio_tracks"]).iter().enumerate().map(|(n, t)| {
        let atmos = low(&t["profile"]).contains("atmos");
        Audio {
            id: sound_id(index(t, n)), ordinal: n as u32, codec: low(&t["codec"]), profile: text(&t["profile"]).into(), channels: whole(&t["channels"]), sample_rate: whole(&t["sample_rate"]), bitrate_kbps: whole(&t["bitrate"]),
            atmos, language: text(&t["language"]).into(), title: text(either(&t["title"], &t["embedded_title"])).into(), default: yes(&t["default"]), words: sound_words(t, atmos), row: text(&rows[n]).into(),
        }
    }).collect()
}

pub(super) fn rate(said: &Value) -> f64 {
    let (over, under) = text(said).split_once('/').unwrap_or((text(said), "1"));
    num(said).or_else(|| Some(over.parse::<f64>().ok()? / under.parse::<f64>().ok()?)).filter(|r| r.is_finite() && *r > 0.0).unwrap_or(0.0)
}
pub(super) fn video(plan: &Value, file: &Value) -> Video {
    let (track, source) = (&file["video_tracks"][0], &plan["source"]);
    let profile = whole(either(&track["dv_profile"], &source["dolby_vision_profile"])) as u8;
    let layer = match low(either(&track["dv_enhancement_layer"], &source["dv_enhancement_layer"])).as_str() { "fel" => Some(Layer::Fel), "mel" => Some(Layer::Mel), _ => None };
    let range = low(&source["dynamic_range"]);
    let high = whole(either(&track["height"], &source["height"]));
    Video {
        codec: low(either(&track["codec"], either(&source["video_codec"], &file["codec_video"]))), width: whole(either(&track["width"], &source["width"])),
        height: if high > 0 { high } else { pick::lines(&file["resolution"]) }, fps: match rate(&source["frame_rate"]) { 0.0 => rate(&track["frame_rate"]), r => r },
        hdr: profile > 0 || if range.is_empty() { hdr(file) } else { range != "sdr" },
        dolby_vision: (profile > 0).then(|| DolbyVision {
            profile, level: whole(either(&track["dv_level"], &source["dolby_vision_level"])) as u8, bl_compat_id: whole(either(&track["dv_bl_compat_id"], &source["dv_bl_compat_id"])) as u8,
            enhancement_layer: track["dv_el_present"].as_bool().or_else(|| source["dv_el_present"].as_bool()).unwrap_or(layer.is_some()), layer,
        }),
    }
}

/// By width too: a wide 4K film is 3840 by 1600.
fn size(w: u32, h: u32) -> String {
    for (width, height, name) in [(3200, 1800, "4K"), (2200, 1300, "1440p"), (1700, 900, "1080p"), (1100, 620, "720p"), (u32::MAX, 540, "576p"), (700, 440, "480p")] { if w >= width || h >= height { return name.into() } }
    if h > 0 { format!("{h}p") } else { String::new() }
}
fn joined(parts: &[String]) -> String { parts.iter().filter(|p| !p.is_empty()).cloned().collect::<Vec<_>>().join(" · ") }
/// The picture as it plays here: with Dolby Vision off, the one under it.
fn words(active: &Active, file: &Value, video: &Video, dolby_vision: bool, node: bool) -> Words {
    let plan = &active.plan;
    let range = match video.dolby_vision {
        Some(_) if dolby_vision => "dolby_vision".into(),
        Some(d) => match d.bl_compat_id { 2 => "sdr", 4 => "hlg", _ => "hdr10" }.into(),
        None => low(&plan["source"]["dynamic_range"]),
    };
    let range = match range.as_str() { "dolby_vision" => "Dolby Vision", "hdr10_plus" => "HDR10+", "hdr10" => "HDR10", "hlg" => "HLG", r if r.starts_with("hdr") => "HDR", _ => "" };
    let bytes = num(&file["file_size"]).unwrap_or(0.0);
    let kbps = num(either(&plan["source"]["bitrate_kbps"], &file["bitrate"])).unwrap_or(0.0);
    Words {
        picture: joined(&[size(video.width, video.height), range.into()]),
        signal: Some(signal::source(plan, file)),
        route: format!("Direct play, file untouched · {}", if node { "delivery node" } else { "main server" }),
        file: joined(&[text(either(&file["container"], &plan["stream"]["container"])).to_uppercase(),
            if bytes >= 1e9 { format!("{:.1} GB", bytes / 1e9) } else if bytes > 0.0 { format!("{:.0} MB", bytes / 1e6) } else { String::new() },
            if kbps >= 1000.0 { format!("{:.1} Mbps average", kbps / 1000.0) } else if kbps > 0.0 { format!("{kbps:.0} kbps average") } else { String::new() }]),
    }
}

/// The marked parts, in order. The file's list where the server sends one, even an empty one; else one of each kind.
fn markers(from: &Value, file: &Value, skips: &Value) -> Vec<Marker> {
    let from = if file["marker_segments"].is_array() { file } else { from };
    let kinds = ["intro", "recap", "credits"];
    let mut all: Vec<(&str, &Value)> = match from["marker_segments"].as_array() {
        Some(all) => all.iter().map(|m| (text(&m["kind"]), m)).collect(),
        None => kinds.iter().map(|k| (*k, &from[*k])).collect(),
    };
    all.retain(|(_, m)| num(&m["start_seconds"]).zip(num(&m["end_seconds"])).is_some_and(|(a, b)| a >= 0.0 && b > a));
    let mut all: Vec<Marker> = all.into_iter().filter_map(|(kind, m)| {
        let (kind, auto_skip) = match kind {
            "intro" if skips["intro"] == "never" => return None,
            "intro" => (MarkerKind::Intro, skips["intro"] == "always"),
            "recap" => (MarkerKind::Recap, yes(&skips["recap"])),
            "credits" => (MarkerKind::Credits, yes(&skips["credits"])),
            _ => return None,
        };
        Some(Marker { kind, start_ms: ms(&m["start_seconds"]), end_ms: ms(&m["end_seconds"]), auto_skip })
    }).collect();
    all.sort_by_key(|m| (m.start_ms, m.end_ms));
    all
}

/// A title as the pages tell it, with addresses for its pictures.
pub fn title(way: &Way, of: &Value) -> Title {
    let word = |key: &str| text(&of[key]).to_string();
    Title { main: word("main"), sub: word("sub"), overview: word("overview"), episode: word("episode"), code: word("code"), poster: way.maybe(&of["poster"]), logo: way.maybe(&of["logo"]), backdrop: way.maybe(&of["backdrop"]) }
}
fn neighbour(way: &Way, of: &Value) -> Option<Neighbour> { of.is_object().then(|| Neighbour { title: title(way, of) }) }
pub fn cast(way: &Way, people: &Value) -> Vec<Person> {
    list(people).iter().map(|p| Person { name: text(&p["name"]).into(), role: text(&p["role"]).into(), photo: way.maybe(&p["photo"]) }).collect()
}

// ---- The viewer's settings

// Keep profile choices with the opening request through retries and part
// changes. Older TV-wide values have no owner. This player supports P7 FEL.
fn dolby_vision(opening: &Value) -> bool {
    let video = &opening["video"];
    if video["detected"] == true { return video["hdr"] == true && video["dolbyVision"] == true }
    opening["temporary"] == true || video["dolbyVision"] != false
}
fn profile(file: &Value) -> u32 { whole(&file["video_tracks"][0]["dv_profile"]) }
fn hdr(file: &Value) -> bool {
    yes(&file["hdr"]) || profile(file) > 0
        || matches!(text(&file["dynamic_range"]), "hlg" | "hdr10" | "hdr10_plus" | "hdr10+")
}
/// Settings that need another picture than the file's: HDR off, and Dolby Vision off for Profile 5, which has wrong colours without it.
pub fn needs_another(opening: &Value, file: &Value) -> bool {
    unsupported(opening, hdr(file), profile(file), whole(&file["video_tracks"][0]["dv_bl_compat_id"]),
        &low(&file["dynamic_range"]))
}

/// A plan can be the first place the server identifies the picture.
pub fn needs_another_source(opening: &Value, file: &Value, source: &Value) -> bool {
    let mut dv = whole(&source["dolby_vision_profile"]);
    let range = low(&source["dynamic_range"]);
    if opening["video"]["detected"] == true && dv == 0 && range == "dolby_vision" {
        dv = profile(file);
        if dv == 0 { return true }
    }
    let base = if dv == profile(file) && source["dv_bl_compat_id"].is_null() {
        whole(&file["video_tracks"][0]["dv_bl_compat_id"])
    } else { whole(&source["dv_bl_compat_id"]) };
    unsupported(opening, dv > 0 || !range.is_empty() && range != "sdr", dv, base, &range)
}

fn unsupported(opening: &Value, high_range: bool, profile: u32, base: u32, range: &str) -> bool {
    let video = &opening["video"];
    if video["detected"] == true {
        // A temporary profile may ignore another viewer's preferences, never
        // the panel's limits. A receiver or a decoder alone proves no range.
        let hdr10 = video["hdr"] == true && video["hdr10"] == true;
        if profile == 0 {
            return match range {
                "hlg" => video["hdr"] != true || video["hlg"] != true,
                "dolby_vision" => true,
                "" | "sdr" => high_range && !hdr10,
                "hdr" | "hdr10" | "hdr10_plus" | "hdr10+" => !hdr10,
                _ => true,
            }
        }
        if !matches!(profile, 5 | 7 | 8) { return true }
        if dolby_vision(opening) { return false }
        if (profile,base) == (8,4) { return video["hdr"] != true || video["hlg"] != true }
        // Don't infer a compatible base from resolution, HDR or DV alone.
        return !matches!((profile, base), (8, 2))
            && !(hdr10 && matches!((profile, base), (7, 1 | 6) | (8, 1)))
    }
    (high_range && opening["temporary"] != true && opening["video"]["hdr"] == false)
        || (profile == 5 && !dolby_vision(opening))
}

fn paint(hex: &Value, bright: f64, opacity: f64) -> Paint {
    let colour = text(hex);
    let digits = colour.strip_prefix('#').unwrap_or(colour);
    let rgb = if digits.len() == 6 && digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        u32::from_str_radix(digits, 16).unwrap_or(0)
    } else { 0 };
    // Keep the order of operations in dimmedRgba, including rounding at half a channel.
    let scale = bright.clamp(10.0, 100.0) / 100.0;
    let part = |shift: u32| (((rgb >> shift) & 255) as f64 * scale).round() as u8;
    let alpha = opacity.clamp(0.0, 100.0) / 100.0;
    Paint { rgb: [part(16), part(8), part(0)], alpha: (alpha * 255.0).round() as u8 }
}
/// The web app's sizes and places on a page of 1920x1080.
fn look(by: &Value, bright: f64) -> SubtitleLook {
    let opacity = |key: &str| num(&by[key]).unwrap_or(100.0);
    let behind = text(&by["backgroundStyle"]);
    SubtitleLook {
        family: match text(&by["fontFamily"]) {
            "sans-serif" => Some(SubtitleFamily::SansSerif),
            "serif" => Some(SubtitleFamily::Serif),
            "monospace" => Some(SubtitleFamily::Monospace),
            _ => None,
        },
        size_px: match text(&by["fontSize"]) { "small" => 35, "medium" => 43, "xlarge" => 69, "xxlarge" => 86, _ => 54 },
        gap_px: if by["position"] == "lower-third" { 250 } else { 90 },
        top: by["position"] == "top",
        text: paint(&by["fontColor"], bright, opacity("textOpacity")),
        outline: if yes(&by["textOutline"]) { Some(paint(&by["textOutlineColor"], bright, 100.0)) } else { (behind == "outline").then(|| Paint { rgb: [0; 3], alpha: 255 }) },
        shadow: behind == "shadow",
        boxed: (behind == "box" && opacity("backgroundOpacity") > 0.0).then(|| paint(&by["backgroundColor"], bright, opacity("backgroundOpacity"))),
    }
}
/// A step of the skip buttons, one of those Settings offers.
fn skip(said: &Value, own: u32) -> u32 { let s = whole(said); 1000 * if [5, 10, 15, 30, 45, 60, 90].contains(&s) { s } else { own } }

/// Everything an order is made of.
pub struct Parts<'a> {
    pub id: &'a str,
    pub way: &'a Way,
    pub active: &'a Active,
    /// The file the plan plays.
    pub file: &'a Value,
    /// The title, its rows and the viewer's language, as the pages say them.
    pub dress: &'a Value,
    /// Settings, neighbours and markers, as far as they are known.
    pub extras: &'a Value,
    pub kept: &'a Value,
    pub opening: &'a Value,
    pub at_ms: u64,
    pub sound: Option<i64>,
    pub subtitle: Option<i64>,
    pub sign_in: bool,
    /// Whether the next episode follows by itself. None: not known yet.
    pub auto_next: Option<bool>,
}
fn brightness(video: &Video, dolby_vision: bool) -> &'static str {
    match video.dolby_vision {
        Some(_) if dolby_vision => "dolbyVision",
        Some(d) if d.bl_compat_id == 2 => "sdr",
        Some(_) => "hdr",
        None if video.hdr => "hdr",
        None => "sdr",
    }
}

pub fn order(p: Parts) -> Order {
    let (plan, file, extras) = (&p.active.plan, p.file, p.extras);
    let available = captions(plan, file);
    let (video, audio, subtitles) = (video(plan, file), sounds(file, &p.dress["sounds"]), subtitles(p.way, &available, &p.dress["subtitles"]));
    let dolby_vision = dolby_vision(p.opening);
    let range = if super::transcode::hls(plan) { if matches!(text(&plan["effective_recipe"]["dynamic_range"]), "hdr10" | "hlg") { "hdr" } else { "sdr" } } else { brightness(&video, dolby_vision) };
    let known = |id: String| subtitles.iter().any(|s| s.id == id).then_some(id);
    let moment = (p.kept["player.subtitles_after_skip_back"] != false).then(|| {
        let spoken = p.sound.and_then(|n| sound(file, n)).map_or(&Value::Null, |t| &t["language"]);
        pick::moment(available.iter().map(|c| c.track), spoken, &p.dress["language"]).map(|t| subtitle_id(at(t)))
    }).flatten();
    let next = neighbour(p.way, &extras["next"]);
    let duration = ms(either(&plan["source"]["duration_seconds"], &file["duration"]));
    let media = media(p.way, plan, p.sign_in);
    let mut order = Order {
        timing: None,
        id: p.id.into(), local_p81: false, local_audio: false, stereo_only: false, keep_audio: false, auto_audio: Vec::new(), delivery: Delivery::File, container: container(plan, file), bitrate_kbps: whole(either(&plan["source"]["bitrate_kbps"], &file["bitrate"])),
        duration_ms: (duration > 0).then_some(duration), start_ms: p.at_ms, words: words(p.active, file, &video, dolby_vision, media.monitor_node), media, video,
        selected_audio: p.sound.map(sound_id).filter(|id| audio.iter().any(|a| a.id == *id)), audio,
        selected_subtitle: p.subtitle.map(subtitle_id).and_then(known),
        secondary_candidates: Vec::new(), embedded_primaries: Vec::new(), embedded_secondaries: Vec::new(),
        secondary_subtitle: None, secondary_settings: None, caption_tools: None, sleep: None,
        subtitle_notice: None, picture_notice: None, try_fel: p.opening["video"]["always7"] == true,
        chapters: list(&file["chapters"]).iter().enumerate().map(|(n, c)| Chapter {
            start_ms: ms(&c["start_seconds"]), title: if text(&c["title"]).is_empty() { format!("Chapter {}", n + 1) } else { text(&c["title"]).into() }, image: p.way.maybe(&c["thumbnail_url"]),
        }).collect(),
        markers: markers(&extras["markers"], file, extras),
        title: Title { backdrop: p.way.maybe(&p.opening["title"]["backdrop"]), ..title(p.way, &p.dress["title"]) },
        loading: list(&p.opening["loading"]).iter().map(|w| text(w).into()).collect(),
        previous: neighbour(p.way, &extras["previous"]),
        up_next: p.auto_next.filter(|_| next.is_some()).map(|auto| UpNext { auto, before_end_ms: num(&extras["prompt"]).filter(|s| *s >= 0.0).map_or(30_000, |s| (s * 1000.0) as u64) }),
        next,
        settings: Some(Settings {
            dolby_vision, skip_back_ms: skip(&extras["skip_back"], 10), skip_forward_ms: skip(&extras["skip_forward"], 30),
            subtitle_timing_ms: num(&p.kept["player.subtitle_sync_ms"]).map_or(0, |n| n.round().clamp(-60_000.0, 60_000.0) as i32),
            subtitle_look: extras["look"].is_object().then(|| look(&extras["look"], num(&extras["bright"][range]).unwrap_or(100.0))),
            skip_back_subtitle: moment, reduce_motion: yes(&p.opening["reduce_motion"]),
        }),
        subtitles,
    };
    if super::transcode::hls(plan) {
        let recipe = &plan["effective_recipe"];
        order.delivery = Delivery::Hls;
        order.container = "mpegts".into();
        order.video = Video {
            codec: low(&recipe["video_codec"]), width: whole(&recipe["width"]), height: whole(&recipe["height"]),
            fps: rate(&recipe["frame_rate"]), hdr: range == "hdr", dolby_vision: None,
        };
        order.bitrate_kbps = whole(&recipe["bitrate_kbps"]);
        order.words = Words {
            route: if plan["delivery"] == "server_remux_hls" { "Silo remux" } else { "Silo transcode" }.into(),
            picture: size(order.video.width, order.video.height), file: format!("HLS · {} · {}",order.video.codec.to_uppercase(),low(&recipe["audio_codec"]).to_uppercase()),
            signal: order.words.signal,
        };
        let index = p.active.sound().or(p.sound).unwrap_or(0);
        let id = sound_id(index);
        order.audio = vec![Audio {
            id: id.clone(), ordinal: 0, codec: low(&recipe["audio_codec"]), profile: String::new(),
            channels: match whole(&recipe["audio_channels"]) { 1 => 1, 6 => 6, _ => 2 }, sample_rate: 0, bitrate_kbps: 0,
            atmos: false, language: text(&sound(file,index).unwrap_or(&Value::Null)["language"]).into(),
            title: String::new(), default: true, words: low(&recipe["audio_codec"]).to_uppercase(), row: low(&recipe["audio_codec"]).to_uppercase(),
        }];
        order.selected_audio = Some(id);
        order.subtitles.retain(|s| matches!(s.source, SubtitleSource::Link { .. }));
        order.selected_subtitle = order.selected_subtitle.filter(|id| order.subtitles.iter().any(|s| &s.id == id));
        if let Some(settings) = &mut order.settings { settings.dolby_vision = false; settings.skip_back_subtitle = None; }
    }
    order
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn way() -> Way { Way { server: "https://silo.test".into(), heads: [("Authorization".to_string(), Secret("Bearer x".into()))].into() } }

    #[test]
    fn signal_raster_needs_both_reported_dimensions() {
        let active = active(json!({"frame_rate":24, "width":3840}));
        let read = |file: &Value| {
            let item = order(Parts { id: "o", way: &way(), active: &active, file,
                dress: &Value::Null, extras: &Value::Null, kept: &Value::Null, opening: &Value::Null, at_ms: 0,
                sound: None, subtitle: None, sign_in: false, auto_next: None });
            let s = item.words.signal.unwrap();
            (s.width, s.height)
        };
        assert_eq!(read(&json!({"resolution":"2160p"})), (0,0));
        assert_eq!(read(&json!({"video_tracks":[{"height":1600}]})), (0,0));
        assert_eq!(read(&json!({"video_tracks":[{"width":3840,"height":1600}]})), (3840,1600));
    }

    #[test]
    fn signal_original_rate_survives_the_delivery_recipe_without_inference() {
        for (rate, expected) in [("24000/1001",(24000,1001)),("24",(24,1)),("25",(25,1)),
            ("50",(50,1)),("30000/1001",(30000,1001)),("60000/1001",(60000,1001))] {
            for (method,label) in [("original_http","direct"), ("server_remux_hls","remux"),
                ("server_remux_progressive","remux"), ("server_transcode_hls","transcode"), ("other","unknown")] {
                let mut active = active(json!({"frame_rate":rate,"width":3840,"height":1600}));
                active.plan["delivery"] = json!(method);
                active.plan["effective_recipe"] = json!({"width":1920,"height":800,"frame_rate":"25/1"});
                let order = order(Parts { id: "o", way: &way(), active: &active, file: &Value::Null,
                    dress: &Value::Null, extras: &Value::Null, kept: &Value::Null, opening: &Value::Null, at_ms: 0,
                    sound: None, subtitle: None, sign_in: false, auto_next: None });
                let words = serde_json::to_value(&order.words).unwrap();
                let signal = &words["signal"];
                assert_eq!(signal["delivery"],label);
                assert_eq!(signal["source"]["ratio"],json!(expected));
                assert_eq!(signal["width"],3840);
                assert_eq!(signal["height"],1600);
                let delivered = if label=="direct" { expected } else { (25,1) };
                if label == "unknown" {
                    assert!(signal["stream"].is_null());
                } else {
                    assert_eq!(signal["stream"]["ratio"],json!(delivered));
                }
                assert_eq!(order.words,serde_json::from_value::<Words>(words).unwrap());
            }
        }
        let old: Words = serde_json::from_value(json!({"picture":"4K"})).unwrap();
        assert!(serde_json::to_value(old).unwrap().get("signal").is_none());
    }

    #[test]
    fn the_sign_in_goes_to_its_own_server_only() {
        let signed = |url: &str| !way().link(url).headers.is_empty();
        assert!(signed("/a") && signed("https://SILO.test/a") && signed("https://silo.test:443/a"));
        for other in ["https://node.test/a", "http://silo.test/a", "https://silo.test:8443/a", "https://silo.test@node.test/a", "https://silo.test.node/a", "file:///a"] { assert!(!signed(other), "{other}") }
        let stream = |s: Value| json!({ "stream": s });
        let film = |s: Value, sign_in| media(&way(), &stream(s), sign_in);
        assert!(film(json!({ "url": "/f?st=1" }), false).headers.is_empty());
        assert_eq!(film(json!({ "url": "/f?st=1" }), true).headers.len(), 1);
        assert_eq!(film(json!({ "url": "/f" }), false).headers.len(), 1);
        assert_eq!(film(json!({ "url": "/f", "parallel_range_url": "/p" }), false), Link { url: Secret("https://silo.test/api/v2/p".into()), headers: BTreeMap::new(), monitor_node: false });
        assert_eq!(film(json!({ "url": "https://node.test/f", "headers": { "X": "1" } }), false).headers.len(), 1);
    }
    #[test]
    fn fast_node_only_monitors_the_selected_film_and_never_sends_sign_in() {
        let w = way();
        let film = |url, parallel, signed| media(&w, &json!({"stream":{"url":url,"parallel_range_url":parallel,
            "headers":{"aUtHoRiZaTiOn":"x","X-Profile-Token":"y","Cookie":"z"}}}), signed);
        let node = "https://node.test/f";
        for link in [film(node,node,false), film(node,"/p",true)] {
            assert!(link.monitor_node && link.headers.is_empty());
        }
        assert!(!film("/f",node,false).monitor_node);
        assert!(!film(node,"/p",false).monitor_node);
        assert!(!film("https://silo.test:443/f","",false).monitor_node);
        assert!(!w.link(node).monitor_node);
    }
    fn active(source: Value) -> Active {
        Active::new(json!({ "session_id": "s", "effective_media_file_id": "7", "stream": { "url": "/f?st=1" }, "source": source, "subtitle": { "inventory": [
            { "combined_index": 2, "source": "embedded", "codec": "hdmv_pgs_subtitle", "language": "en" }, { "combined_index": 0, "source": "external", "codec": "srt", "url": "/s.vtt?x", "language": "de" },
            { "combined_index": 1, "source": "embedded", "language": "fr" }, { "combined_index": 3, "source": "embedded", "codec": "webvtt", "url": "/w.vtt", "language": "it", "forced": true },
        ] } }), "a".into(), "p".into(), &Value::Null)
    }
    fn made(file: Value, extras: Value, kept: Value) -> Order {
        made_for(file, extras, kept, json!({}))
    }
    fn made_for(file: Value, extras: Value, kept: Value, opening: Value) -> Order {
        let dress = json!({ "title": { "main": "A" }, "sounds": ["English"], "subtitles": { "2": { "name": "English" } }, "language": "de" });
        order(Parts { id: "o", way: &way(), active: &active(json!({ "container": "matroska", "duration_seconds": 60 })), file: &file, dress: &dress, extras: &extras, kept: &kept, opening: &opening, at_ms: 5, sound: Some(0), subtitle: Some(2), sign_in: false, auto_next: Some(true) })
    }
    #[test]
    fn the_sidecar_codec_describes_the_response_including_the_srt_original_switch() {
        for source in ["external", "downloaded"] {
            for (url, wanted) in [
                ("/s.srt?file_id=7&original=1&x=3", "subrip"),
                ("/s.SRT?original=1", "subrip"),
                ("/s.srt", "webvtt"),
                ("/s.srt?original=10", "webvtt"),
                ("/s.srt?other=original=1", "webvtt"),
                ("/s.vtt?original=1", "webvtt"),
            ] {
                let plan = json!({"subtitle":{"inventory":[{"combined_index":2,"codec":"subrip","source":source,"url":url}]}});
                let tracks = subtitles(&way(), &captions(&plan, &Value::Null), &Value::Null);
                assert_eq!(tracks[0].codec, wanted);
                let links = subtitle_links(&way(), &plan, &Value::Null);
                assert!(links["s2"].url.0.ends_with(url));
            }
        }
        let plan = json!({"subtitle":{"inventory":[{"combined_index":0,"codec":"srt","source":"embedded","url":"/s.srt"}]}});
        let tracks = subtitles(&way(), &captions(&plan, &Value::Null), &Value::Null);
        assert!(matches!(tracks[0].source, SubtitleSource::File { ordinal: 0 }));
        assert_eq!(tracks[0].codec, "subrip");
    }
    #[test]
    fn subtitles_in_the_file_are_counted_with_the_ones_nothing_shows() {
        let order = made(json!({ "audio_tracks": [{ "language": "it", "codec": "dts", "channels": 6 }] }), json!({}), json!({}));
        let all: Vec<_> = order.subtitles.iter().map(|s| (s.id.as_str(), s.codec.as_str(), matches!(s.source, SubtitleSource::File { ordinal: 1 }))).collect();
        assert_eq!(all, [("s0", "webvtt", false), ("s2", "hdmv_pgs_subtitle", true), ("s3", "webvtt", false)]);
        assert_eq!((order.selected_subtitle.as_deref(), order.selected_audio.as_deref(), order.audio[0].words.as_str(), order.audio[0].row.as_str()), (Some("s2"), Some("a0"), "DTS 5.1", "English"));
        // Off, a skip back shows the words said (only the forced Italian ones), but first the viewer's German.
        assert_eq!(order.settings.unwrap().skip_back_subtitle.as_deref(), Some("s0"));
        assert_eq!(subtitle_links(&way(), &active(json!({})).plan, &json!({ "container": "mkv" })).len(), 2);
    }
    #[test]
    fn both_layers_of_dolby_vision_7_are_kept_unless_the_viewer_turned_it_off() {
        let file = json!({ "video_tracks": [{ "codec": "hevc", "width": 3840, "height": 1600, "dv_profile": 7, "dv_bl_compat_id": 6, "dv_enhancement_layer": "FEL" }], "file_size": 61.2e9, "container": "mkv" });
        let order = made(file.clone(), json!({}), json!({}));
        let dv = order.video.dolby_vision.unwrap();
        assert!(dv.enhancement_layer && dv.layer == Some(Layer::Fel) && order.settings.unwrap().dolby_vision);
        assert_eq!((order.words.picture.as_str(), order.words.file.as_str()), ("4K · Dolby Vision", "MKV · 61.2 GB"));
        for old in [json!({ "player.dolby_vision_enabled": false }), json!({ "player.dv_profile7_hdr10_fallback": true })] {
            let order = made(file.clone(), json!({}), old);
            assert!(order.settings.unwrap().dolby_vision);
            assert_eq!(order.words.picture, "4K · Dolby Vision");
        }
        let off = json!({"video":{"dolbyVision":false}});
        let order = made_for(file.clone(), json!({}), json!({}), off.clone());
        assert!(!order.settings.unwrap().dolby_vision);
        assert_eq!(order.words.picture, "4K · HDR10");
        assert!(needs_another(&json!({"video":{"hdr":false}}), &file) && !needs_another(&off, &file));
        assert!(needs_another(&off, &json!({ "video_tracks": [{ "dv_profile": 5 }] })));
    }
    #[test]
    fn marked_parts_follow_the_settings() {
        let part = |kind: &str, a: f64, b: f64| json!({ "kind": kind, "start_seconds": a, "end_seconds": b });
        let file = json!({ "marker_segments": [part("credits", 50.0, 60.0), part("intro", 1.0, 2.0), part("preview", 3.0, 4.0), part("recap", 9.0, 8.0)] });
        let kinds = |extras: Value, file: &Value| made(file.clone(), extras, json!({})).markers.iter().map(|m| (m.kind, m.auto_skip)).collect::<Vec<_>>();
        assert_eq!(kinds(json!({ "intro": "always" }), &file), [(MarkerKind::Intro, true), (MarkerKind::Credits, false)]);
        assert_eq!(kinds(json!({ "intro": "never", "credits": true }), &file), [(MarkerKind::Credits, true)]);
        let old = json!({ "markers": { "intro": { "start_seconds": 1, "end_seconds": 2 }, "credits": null } });
        assert_eq!(kinds(old, &json!({})), [(MarkerKind::Intro, false)]);
    }
    #[test]
    fn subtitle_colours_match_the_preview_at_fractional_brightness() {
        // The blue channel in #5599aa is 170. Scaling by 0.35 before rounding
        // gives 59 in the preview, whereas multiplying by 35 first gives 60.
        assert_eq!(paint(&json!("#5599aa"), 35.0, 100.0), Paint { rgb: [30, 54, 59], alpha: 255 });
        assert_eq!(paint(&json!(" 5599AA "), 35.0, 50.0), Paint { rgb: [30, 54, 59], alpha: 128 });
        for invalid in ["#aab", "##abcdef", "+12345", "#abcdef00", "white"] {
            assert_eq!(paint(&json!(invalid), 100.0, 80.0), Paint { rgb: [0; 3], alpha: 204 });
        }
    }

    #[test]
    fn subtitles_look_as_chosen_and_dim_over_hdr() {
        let extras = json!({ "look": { "fontSize": "small", "fontColor": "#ffffff", "textOpacity": 50, "backgroundStyle": "outline", "position": "lower-third" }, "bright": { "sdr": 100, "hdr": 50 }, "skip_back": 7, "skip_forward": 60, "next": { "main": "B" }, "prompt": 0 });
        let order = made(json!({ "hdr": true }), extras, json!({ "player.subtitle_sync_ms": -250 }));
        let set = order.settings.unwrap();
        let look = set.subtitle_look.unwrap();
        assert_eq!((look.size_px, look.gap_px, look.text, look.boxed, look.outline.is_some()), (35, 250, Paint { rgb: [128; 3], alpha: 128 }, None, true));
        assert_eq!((set.skip_back_ms, set.skip_forward_ms, set.subtitle_timing_ms), (10_000, 60_000, -250));
        assert_eq!(order.up_next, Some(UpNext { auto: true, before_end_ms: 0 }));
    }
    #[test]
    fn caption_families_use_only_known_names_and_accept_older_orders() {
        for name in ["sans-serif", "serif", "monospace", "unrecognised"] {
            let appearance = look(&json!({"fontFamily":name}), 100.);
            let mut wire = serde_json::to_value(appearance).unwrap();
            if name == "unrecognised" {
                assert!(wire.get("family").is_none());
            } else {
                assert_eq!(wire["family"], name);
            }
            assert_eq!(serde_json::from_value::<SubtitleLook>(wire.clone()).unwrap(), appearance);
            wire.as_object_mut().unwrap().remove("family");
            assert_eq!(serde_json::from_value::<SubtitleLook>(wire).unwrap().family, None);
        }
    }

    #[test]
    fn caption_brightness_uses_the_resolved_range_including_a_late_plan() {
        let dv = video(&Value::Null, &json!({"video_tracks":[{"dv_profile":8,"dv_bl_compat_id":2}]}));
        assert_eq!(brightness(&dv, false), "sdr");
        assert_eq!(brightness(&dv, true), "dolbyVision");
        let hdr = video(&json!({"source":{"dynamic_range":"hdr10"}}), &Value::Null);
        assert_eq!(brightness(&hdr, false), "hdr");
        let sdr = video(&json!({"source":{"dynamic_range":"sdr"}}), &json!({"hdr":true}));
        assert_eq!(brightness(&sdr, true), "sdr");
    }

    #[test]
    fn brightness_is_applied_to_manual_tv_caption_style_in_all_ranges() {
        let reply = json!({"returnValue":true,"settings":{"captionStyle":"manual",
            "captionSize":"standard","captionTextColor":"white","captionTextOpacity":"transparent",
            "captionBgColor":"black","captionBgOpacity":"transparent",
            "captionEdgeType":"none","captionEdgeColor":"black"}});
        let mut own = crate::runtime::prefs::style::parse_appearance(&json!({"textOpacity":80}));
        let patch = crate::runtime::prefs::style::caption_style(&reply).unwrap();
        crate::runtime::play::device_captions::apply_style(&mut own, patch);
        let levels = json!({"sdr":90,"hdr":50,"dolbyVision":25});
        for (signal, expected) in [(json!({}), 230), (json!({"hdr":true}), 128),
            (json!({"video_tracks":[{"dv_profile":8,"dv_bl_compat_id":2}]}), 64)] {
            let order = made(signal, json!({"look":own,"bright":levels}), json!({}));
            assert_eq!(order.settings.unwrap().subtitle_look.unwrap().text,
                Paint { rgb: [expected; 3], alpha: 204 });
        }
    }

    #[test]
    fn sounds_in_words() {
        let said = |codec: &str, channels: u32| sound_words(&json!({ "codec": codec, "channels": channels }), false);
        assert_eq!([said("eac3", 6), said("truehd", 8), said("dts", 7), said("aac", 2), said("flac", 6), said("aac", 1)], ["Dolby 5.1", "Dolby TrueHD 7.1", "DTS 6.1", "Stereo", "5.1", "Mono"]);
        assert_eq!(rate(&json!("24000/1001")).round(), 24.0);
    }
}
