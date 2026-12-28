//! A split film or episode has one saved place but each original file starts at zero.
//! The server knows the actual library and last file. The lengths here are only for
//! the displayed clock, explicit seeks and servers without whole-item resume.
use super::{id, list, num, text};
use serde_json::Value;

pub const FEATURE: &str = "multipart_item_timeline_v1";
pub const MISSING: &str = "This part of the title isn't available.";

struct Part<'a> {
    index: u32,
    duration: f64,
    files: Vec<&'a Value>,
}
pub struct Parts<'a> {
    pub index: u32,
    total: u32,
    rows: Vec<Part<'a>>,
}

/// The same Play or Resume decision on the title page and on the way into the player.
pub fn title_start(with: &Value) -> Value {
    let watch = &with["watch"];
    let file = super::pick::version(watch, &with["choices"], num(&with["cap"]).unwrap_or(2160.0) as u32);
    let at = num(&watch["user_data"]["position_seconds"]).or_else(|| num(&with["position"])).unwrap_or_default();
    let parts = file.and_then(|f| Parts::of(watch, f));
    let length = parts.as_ref().and_then(|p| p.clock(0.0)).map(|(_, length)| length)
        .or_else(|| num(&with["duration"]).filter(|n| *n > 0.0))
        .or_else(|| list(&watch["versions"]).iter().map(duration).find(|n| *n > 0.0)).unwrap_or_default();
    let can = at > 30.0 && at < length - 5.0;
    serde_json::json!({ "position": at, "duration": length, "canResume": can, "startPosition": if can { at } else { 0.0 } })
}

fn number(value: &Value) -> Option<u32> {
    num(value).filter(|n| n.fract() == 0.0 && *n >= 1.0 && *n < u32::MAX as f64).map(|n| n as u32)
}
// Normalize each numbering source independently. A server may number
// variant rows from zero but keep the originals one-based, or vice versa.
fn part_number(value: &Value, from_zero: bool) -> Option<u32> {
    if !from_zero { return number(value) }
    if num(value) == Some(0.0) { Some(1) } else { number(value)?.checked_add(1) }
}
fn zero_based(files: &[Value], file: &Value) -> bool {
    files.iter().any(|f| num(&f["presentation_part_index"]) == Some(0.0) && same_cut(f, file))
}
pub(super) fn initial_original(files: &[Value], file: &Value) -> bool {
    let n = &file["presentation_part_index"];
    n.is_null() || part_number(n, zero_based(files, file)) == Some(1)
}
fn duration(file: &Value) -> f64 {
    num(&file["duration_seconds"]).or_else(|| num(&file["duration"])).unwrap_or(0.0).max(0.0)
}
fn same_cut(a: &Value, b: &Value) -> bool {
    ["presentation_kind", "presentation_group_key", "edition_key"].iter().all(|k| text(&a[*k]) == text(&b[*k]))
        && number(&a["presentation_part_total"]) == number(&b["presentation_part_total"])
}
// Silo parttimeline.ContinuesVersion also checks the source library. Watch
// does not normally expose it. Only a fixed-file server resume can attest
// to the library when neither file supplies one.
fn same_version(a: &Value, b: &Value, fixed_resume: bool) -> bool {
    let library = match (number(&a["library_id"]), number(&b["library_id"])) {
        (Some(left), Some(right)) => left == right,
        _ => fixed_resume && a["library_id"].is_null() && b["library_id"].is_null(),
    };
    library && same_cut(a, b) && a["hdr"].is_boolean() && a["hdr"] == b["hdr"]
        && ["resolution", "codec_video"].iter().all(|k| !text(&a[*k]).is_empty() && a[*k] == b[*k])
}
fn contains(part: &Value, file: &str) -> bool {
    list(&part["versions"]).iter().any(|v| id(&v["file_id"]) == file)
}

impl<'a> Parts<'a> {
    pub fn of(watch: &'a Value, file: &Value) -> Option<Self> {
        let playing = id(&file["file_id"]);
        if playing.is_empty() { return None }
        let variant = list(&watch["playback_variants"]).iter().find(|v| list(&v["parts"]).iter().any(|p| contains(p, &playing)));
        let parts = variant.map_or(&[][..], |v| list(&v["parts"]));
        let kind = match text(&file["presentation_kind"]) { "" => variant.map_or("", |v| text(&v["presentation_kind"])), k => k };
        if !matches!(kind, "multipart_movie" | "split_episode" | "") { return None }
        let mut total = number(&file["presentation_part_total"]).unwrap_or(1)
            .max(variant.and_then(|v| number(&v["part_count"])).unwrap_or(1)).max(parts.len() as u32);
        for f in parts.iter().flat_map(|p| list(&p["versions"])) {
            total = total.max(number(&f["presentation_part_total"]).unwrap_or(1));
        }
        if total <= 1 { return None }
        let versions = list(&watch["versions"]);
        let from_zero = parts.iter().any(|p| num(&p["part_index"]) == Some(0.0));
        let files_from_zero = zero_based(versions, file);
        let index = parts.iter().find(|p| contains(p, &playing))
            .and_then(|p| part_number(&p["part_index"], from_zero))
            .or_else(|| part_number(&file["presentation_part_index"], files_from_zero)).unwrap_or(0);
        let mut rows = Vec::<Part>::new();
        if variant.is_some() {
            for part in parts {
                let Some(i) = part_number(&part["part_index"], from_zero) else { continue };
                let files: Vec<_> = list(&part["versions"]).iter().filter_map(|v| {
                    let name = id(&v["file_id"]);
                    versions.iter().find(|f| !name.is_empty() && id(&f["file_id"]) == name)
                }).collect();
                for f in &files { total = total.max(number(&f["presentation_part_total"]).unwrap_or(1)) }
                let length = num(&part["total_duration_seconds"]).or_else(|| num(&part["total_duration"])).filter(|n| *n > 0.0)
                    .unwrap_or_else(|| files.iter().map(|f| duration(f)).fold(0.0, f64::max));
                rows.push(Part { index: i, duration: length, files });
            }
        } else {
            // Older reads have the same part numbers only on the files themselves.
            for f in versions.iter().filter(|f| same_cut(f, file)) {
                let Some(i) = part_number(&f["presentation_part_index"], files_from_zero) else { continue };
                if let Some(p) = rows.iter_mut().find(|p| p.index == i) {
                    p.duration = p.duration.max(duration(f));
                    p.files.push(f);
                } else {
                    rows.push(Part { index: i, duration: duration(f), files: vec![f] });
                }
            }
        }
        rows.sort_by_key(|r| r.index);
        Some(Self { index, total, rows })
    }

    pub fn last(&self) -> bool { self.index == self.total }
    pub fn files(&self, index: u32) -> Vec<&'a Value> { self.rows.iter().find(|p| p.index == index).map_or(Vec::new(), |p| p.files.clone()) }
    pub fn includes(&self, file: &str, any_part: bool) -> bool {
        self.rows.iter().any(|p| (p.index == self.index || any_part) && p.files.iter().any(|f| id(&f["file_id"]) == file))
    }
    pub fn resumes_version(&self, file: &Value, effective: &str, fixed: bool) -> bool {
        !self.includes(effective, false) && self.rows.iter().any(|part| part.index != self.index
            && part.files.iter().any(|other| id(&other["file_id"]) == effective && same_version(file, other, fixed)))
    }
    /// Only automatic selection can take a different copy when the next disc is missing.
    pub fn copy(&self, index: u32, file: &Value, at: f64, pinned: bool) -> Option<&'a Value> {
        let files = self.files(index);
        let fits = |other: &&Value| at == 0.0 || duration(other) == 0.0 || at <= duration(other);
        if pinned {
            return files.into_iter().filter(fits).find(|other| {
                if index == self.index { id(&other["file_id"]) == id(&file["file_id"]) }
                else { same_version(file, other, false) }
            });
        }
        files.into_iter().filter(fits).min_by_key(|f| {
            if id(&file["file_id"]) == id(&f["file_id"]) { 0 }
            else if ["resolution", "hdr", "codec_video"].iter().all(|k| f[*k] == file[*k]) { 1 }
            else { 2 }
        })
    }
    fn complete(&self) -> bool {
        self.index > 0 && self.index <= self.total && self.rows.len() == self.total as usize
            && self.rows.iter().enumerate().all(|(i, p)| p.index as usize == i + 1 && p.duration > 0.0 && !p.files.is_empty())
    }
    /// The position and duration on the whole title. A missing part makes the offset unknown.
    pub fn clock(&self, local: f64) -> Option<(f64, f64)> {
        if !self.complete() { return None }
        let i = self.index as usize - 1;
        let before: f64 = self.rows[..i].iter().map(|p| p.duration).sum();
        Some((before + local.clamp(0.0, self.rows[i].duration), self.rows.iter().map(|p| p.duration).sum()))
    }
    pub fn locate(&self, mut position: f64) -> Option<(u32, f64)> {
        if !self.complete() { return None }
        for p in &self.rows {
            if position < p.duration || p.index == self.total { return Some((p.index, position.clamp(0.0, p.duration))) }
            position -= p.duration;
        }
        None
    }
}
