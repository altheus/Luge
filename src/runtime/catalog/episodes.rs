//! Selection follows the rail for continuation and episode coordinates for
//! navigation. A spanning file remains the anchor for all its episode IDs.
use super::{dates::day_shape, home::is_progress_row, list, text};
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashSet};

pub(crate) fn range_end(item: &Value) -> Option<i64> {
    let start = item["IndexNumber"].as_i64()?;
    item["IndexNumberEnd"].as_i64().filter(|&end| end > start)
}

pub(crate) fn range_suffix(item: &Value, digits: usize) -> String {
    range_end(item).map(|end| format!("–E{end:0digits$}")).unwrap_or_default()
}

pub(crate) fn anchor_of<'a>(rows: &'a [Value], id: &str) -> Option<&'a Value> {
    rows.iter().find(|row| list(&row["SpannedEpisodes"]).iter().any(|part| part["Id"] == id))
}

pub(crate) fn next_episode_after(rows: &[Value], season: i64, number: i64) -> Option<&Value> {
    rows.iter().filter_map(|row| {
        let coords = (row["ParentIndexNumber"].as_i64()?, row["IndexNumber"].as_i64()?);
        (coords > (season, number)).then_some((coords, row))
    }).min_by_key(|(coords, _)| *coords).map(|(_, row)| row)
}

fn edge(rows: &[Value], first: bool, before: Option<i64>) -> Option<&Value> {
    rows.iter().filter_map(|row| {
        let n = row["IndexNumber"].as_i64()?;
        before.is_none_or(|limit| n < limit).then_some((n, row))
    }).min_by(|(a, _), (b, _)| if first { a.cmp(b) } else { b.cmp(a) })
        .map(|(_, row)| row)
}

pub(crate) fn first_episode_of_season(rows: &[Value]) -> Option<&Value> { edge(rows, true, None) }
pub(crate) fn last_episode_of_season(rows: &[Value]) -> Option<&Value> { edge(rows, false, None) }
pub(crate) fn previous_episode_before(rows: &[Value], before: i64) -> Option<&Value> {
    edge(rows, false, Some(before))
}

pub(crate) fn is_resumable(seconds: f64, total: f64) -> bool {
    seconds > 30.0 && total - seconds > 5.0
}

pub(crate) fn remaining_label(language: crate::localize::Language, seconds: f64) -> String {
    use crate::localize::Key;
    let whole = seconds.round().max(0.0) as u64;
    let minutes = whole / 60;
    let time = match minutes {
        0 => language.word(Key::CatalogRuntimeSeconds).replacen("{seconds}", &whole.to_string(), 1),
        1..=59 => language.word(Key::CatalogRuntimeMinutesShort).replacen("{minutes}", &minutes.to_string(), 1),
        _ => language.word(Key::CatalogRuntimeHoursMinutes)
            .replacen("{hours}", &(minutes / 60).to_string(), 1)
            .replacen("{minutes}", &(minutes % 60).to_string(), 1),
    };
    language.word(Key::HomeTimeLeft).replacen("{time}", &time, 1)
}

pub(crate) fn resume_position(item: &Value) -> f64 {
    let at = item["UserData"]["PlaybackPositionTicks"].as_f64().unwrap_or_default() / 1e7;
    let total = item["RunTimeTicks"].as_f64().unwrap_or_default() / 1e7;
    if is_resumable(at, total) { at } else { 0.0 }
}

pub(crate) fn is_watched(item: &Value) -> bool { item["UserData"]["Played"] == true }

pub(crate) fn is_in_progress(item: &Value) -> bool {
    resume_position(item) > 0.0 || (!is_watched(item)
        && item["UserData"]["PlayedPercentage"].as_f64().is_some_and(|p| p > 0.0))
}

pub(crate) fn series_started(rows: &[Value]) -> bool {
    rows.iter().any(|row| is_watched(row) || is_in_progress(row))
}

pub(crate) fn season_number(row: &Value) -> i64 {
    row["IndexNumber"].as_i64().or_else(|| row["ParentIndexNumber"].as_i64()).unwrap_or(0)
}

pub(crate) fn resume_season(seasons: &[Value]) -> Option<&Value> {
    let skip_empty = seasons.iter().any(|row| row["EpisodeCount"] != 0);
    seasons.iter().filter(|row| !skip_empty || row["EpisodeCount"] != 0).min_by_key(|row| {
        let progress = &row["SeasonProgress"];
        let watched = progress["watched"].as_u64().unwrap_or(0);
        let priority = if progress["inProgress"].as_u64().unwrap_or(0) > 0 {
            0
        } else if watched > 0 && row["EpisodeCount"].as_u64().unwrap_or(0) > watched {
            1
        } else if is_watched(row) {
            3
        } else {
            2
        };
        let special = row["IsSpecials"] == true || row["IndexNumber"] == 0;
        (priority, special, row["IndexNumber"].as_i64().unwrap_or(0))
    })
}

pub(crate) fn home_card<'a>(rails: &'a [Value], series: &str) -> Option<&'a Value> {
    let mut suggested = None;
    for item in rails.iter().filter(|r| is_progress_row(r)).flat_map(|r| list(&r["items"])) {
        if item["SeriesId"] != series || item["Type"] != "Episode" { continue }
        if !text(&item["ProgressUpdatedAt"]).is_empty() { return Some(item) }
        suggested.get_or_insert(item);
    }
    suggested
}

fn locate<'a>(rows: &'a [Value], id: &str) -> Option<&'a Value> {
    if id.is_empty() { return None }
    rows.iter().find(|row| row["Id"] == id).or_else(|| anchor_of(rows, id))
}

fn continue_from<'a>(rows: &'a [Value], id: &str, require_progress: bool) -> Option<&'a Value> {
    let item = locate(rows, id)?;
    if is_watched(item) && resume_position(item) == 0.0 {
        return rows.iter().skip_while(|r| !std::ptr::eq(*r, item)).skip(1).find(|r| !is_watched(r));
    }
    (!require_progress || is_in_progress(item)).then_some(item)
}

pub(crate) fn episode_of_card<'a>(rows: &'a [Value], card: &Value) -> Option<&'a Value> {
    continue_from(rows, text(&card["Id"]), !text(&card["ProgressUpdatedAt"]).is_empty())
}

pub(crate) fn episode_of_target<'a>(rows: &'a [Value], target: &Value) -> Option<&'a Value> {
    locate(rows, text(&target["id"])).filter(|item| !is_watched(item) || is_in_progress(item))
}

pub(crate) fn offered_episode<'a>(
    rows: &'a [Value], season: Option<&Value>, last: Option<&str>,
) -> Option<&'a Value> {
    last.and_then(|id| continue_from(rows, id, false))
        .or_else(|| season.and_then(|s| episode_of_target(rows, &s["PlayTarget"])))
        .or_else(|| rows.iter().find(|r| is_in_progress(r)))
        .or_else(|| rows.iter().find(|r| !is_watched(r)))
        .or_else(|| rows.first())
}

/// A missing field leaves the card unchanged. Null and zero are explicit.
pub(crate) fn with_title_read(card: &Value, detail: &Value) -> Value {
    let mut title = card.clone();
    if let Some(fields) = detail.as_object() {
        for (field, value) in fields { title[field] = value.clone(); }
    }
    let mut data = card["UserData"].as_object().cloned().unwrap_or_default();
    if let Some(fields) = detail["UserData"].as_object() { data.extend(fields.clone()); }
    title["UserData"] = Value::Object(data);
    title
}

pub(crate) fn apply_watched_state(item: &Value, watched: bool) -> Value {
    // Both manual writes clear resume. Watch can omit zero on the next read.
    with_title_read(item, &json!({"UserData":{
        "Played":watched, "PlayedPercentage":u8::from(watched) * 100, "PlaybackPositionTicks":0
    }}))
}

/// Apply one confirmed server write to the copies already in memory. A new
/// server read can replace them, including with a later rewatch position.
#[derive(Clone)]
pub(crate) struct WatchMark {
    // Membership orders overlapping presses. It does not expand the write.
    member_of: Option<String>,
    pub ids: BTreeSet<String>,
    series: Option<String>,
    parent: bool,
    watched: bool,
}

impl WatchMark {
    pub fn new(source: &Value, id: &str, watched: bool) -> Self {
        let series = (source["Type"] == "Series" && source["Id"] == id).then(|| id.to_owned());
        Self {
            member_of: if source["Type"] == "Series" {
                source["Id"].as_str()
            } else {
                source["SeriesId"].as_str()
            }.map(str::to_owned),
            ids: BTreeSet::from([id.to_owned()]),
            parent: series.is_some(), series, watched,
        }
    }

    pub(crate) fn overlaps(&self, other: &Self) -> bool {
        !self.ids.is_disjoint(&other.ids)
            || self.series.as_ref().is_some_and(|id| other.member_of.as_ref() == Some(id))
            || other.series.as_ref().is_some_and(|id| self.member_of.as_ref() == Some(id))
    }

    pub fn include_season(&mut self, id: &str) {
        self.parent = true;
        self.ids.insert(id.to_owned());
    }

    // Silo stores progress by profile and content ID. Apply just that
    // change to each library copy, keeping its own artwork and media.
    pub fn includes(&self, id: &str, series: Option<&str>) -> bool {
        self.ids.contains(id) || (series.is_some() && self.series.as_deref() == series)
    }

    fn applies(&self, item: &Value) -> bool {
        let affected = self.includes(text(&item["Id"]), item["SeriesId"].as_str());
        // A season or series mark preserves a completed episode's rewatch.
        affected && !(self.parent && self.watched && item["Type"] == "Episode" && is_watched(item))
    }

    pub fn apply(&self, item: &mut Value) -> bool {
        if !self.applies(item) { return false }
        *item = apply_watched_state(item, self.watched);
        true
    }

    pub fn apply_rails(&self, rows: &mut [Value]) {
        for row in rows {
            if let Some(items) = row.get_mut("items").and_then(Value::as_array_mut) {
                for item in items { self.apply(item); }
            }
        }
    }
}

pub(crate) fn apply_resume_state(item: &Value, seconds: f64) -> Value {
    let ticks = seconds * 1e7;
    let percent = item["RunTimeTicks"].as_f64().filter(|&n| n > 0.0)
        .map_or(0.0, |total| (ticks * 100.0 / total).clamp(0.0, 100.0));
    let percentage = if percent.fract() == 0.0 { json!(percent as u8) } else { json!(percent) };
    with_title_read(item, &json!({"UserData":{"PlaybackPositionTicks":(ticks + 0.5).floor() as i64,
        "PlayedPercentage":percentage, "Played":false}}))
}

fn single(gap: &Value) -> Value {
    json!({"type":"gap", "key":gap["episode"]["Id"], "gap":gap})
}

fn flush(run: &mut Vec<Value>, open: &HashSet<String>, result: &mut Vec<Value>) {
    if run.len() <= 3 {
        result.extend(run.iter().map(single));
    } else {
        let key = format!("gap-run:{}", text(&run[0]["episode"]["Id"]));
        if open.contains(&key) {
            result.push(json!({"type":"fold", "key":key, "run":run, "atEnd":false}));
            result.extend(run.iter().map(single));
            result.push(json!({"type":"fold", "key":format!("{key}:end"), "run":run, "atEnd":true}));
        } else {
            result.push(json!({"type":"stack", "key":key, "run":run}));
        }
    }
    run.clear();
}

pub(crate) fn season_rail(
    rows: &[Value], absent: &[Value], today: &str, open: &HashSet<String>, show_missing: bool,
) -> Vec<Value> {
    let mut known: HashSet<_> = rows.iter().map(|r| text(&r["Id"])).collect();
    let mut pending = vec![];
    for episode in absent {
        if !known.insert(text(&episode["Id"])) { continue }
        let Some(date) = text(&episode["AirDate"]).get(..10).filter(|s| day_shape(s)) else { continue };
        let kind = if date >= today { "upcoming" } else if show_missing { "missing" } else { continue };
        let n = episode["IndexNumber"].as_i64().unwrap_or(0);
        pending.push((n, json!({"episode":episode, "kind":kind})));
    }
    pending.sort_by_key(|(n, _)| *n);
    let mut pending = pending.into_iter().peekable();
    let mut result = vec![];
    let mut insert_before = |limit: Option<i64>, result: &mut Vec<Value>| {
        let mut run = vec![];
        while let Some((_, gap)) = pending.next_if(|(n, _)| limit.is_none_or(|end| *n < end)) {
            if gap["kind"] == "missing" {
                run.push(gap);
            } else {
                flush(&mut run, open, result);
                result.push(single(&gap));
            }
        }
        flush(&mut run, open, result);
    };
    for episode in rows {
        insert_before(Some(episode["IndexNumber"].as_i64().unwrap_or(0)), &mut result);
        result.push(json!({"type":"episode", "key":episode["Id"], "episode":episode}));
        if let Some(end) = episode["IndexNumberEnd"].as_i64() { insert_before(Some(end), &mut result); }
    }
    insert_before(None, &mut result);
    result
}
