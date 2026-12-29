//! In-memory Home snapshot, dismissal requests and late rail replies.
use super::{dates::timestamp_ms, home_rails_key, layout, list, temporary, text};
use crate::store::Store;
use serde_json::{json, Value};
use std::{collections::HashMap, rc::{Rc, Weak}};

// One reply may cover a series and its episodes. Keep their identities even
// when a layout edit hides the row while a write is in flight.
struct PendingMark {
    targets: Vec<(String, Option<String>)>,
    ticket: Rc<()>,
}

struct Snapshot {
    owner: String,
    rows: Vec<Value>,
    read_ms: Option<i64>,
    partial: bool,
    pending_marks: Vec<PendingMark>,
    marked_during: Option<u64>,
}

impl Snapshot {
    fn retire_conflicts(&mut self, change: &super::episodes::WatchMark) {
        self.pending_marks.retain(|pending| {
            Rc::weak_count(&pending.ticket) != 0 && !pending.targets.iter()
                .any(|(id, series)| change.includes(id, series.as_deref()))
        });
    }
}

#[derive(Default)]
pub(crate) struct HomeCache(Option<Snapshot>);

impl HomeCache {
    fn owns(&self, who: &Value) -> bool {
        !temporary(who) && self.0.as_ref().is_some_and(|s| s.owner == home_rails_key(who))
    }

    pub(crate) fn cached(&self, who: &Value) -> Option<&[Value]> {
        self.0.as_ref().filter(|_| self.owns(who)).map(|s| s.rows.as_slice())
    }

    pub(crate) fn recent(&self, who: &Value, now_ms: i64) -> Option<&[Value]> {
        if self.0.as_ref()?.partial { return None }
        self.recoverable(who, now_ms)
    }

    pub(crate) fn recoverable(&self, who: &Value, now_ms: i64) -> Option<&[Value]> {
        let read = self.0.as_ref()?.read_ms?;
        if now_ms.saturating_sub(read) >= 600_000 { return None }
        self.cached(who)
    }

    // A newer press supersedes only overlapping writes in this snapshot.
    pub(crate) fn prepare_mark(&mut self, who: &Value, change: &super::episodes::WatchMark) -> Option<Weak<()>> {
        if !self.owns(who) { return None }
        let s = self.0.as_mut()?;
        s.retire_conflicts(change);
        let mut targets = Vec::new();
        for item in s.rows.iter().flat_map(|row| list(&row["items"])) {
            let id = text(&item["Id"]);
            let series = item["SeriesId"].as_str();
            if change.includes(id, series) {
                targets.push((id.to_owned(), series.map(str::to_owned)));
            }
        }
        if targets.is_empty() { return None }
        let ticket = Rc::new(());
        let reply = Rc::downgrade(&ticket);
        s.pending_marks.push(PendingMark { targets, ticket });
        Some(reply)
    }

    fn edit(&mut self, who: &Value) -> Option<&mut Snapshot> {
        if !self.owns(who) { return None }
        let snapshot = self.0.as_mut()?;
        snapshot.pending_marks.clear();
        snapshot.marked_during = None;
        Some(snapshot)
    }

    pub(crate) fn outdate(&mut self, who: &Value) {
        if let Some(s) = self.edit(who) { s.read_ms = None; }
    }

    pub(crate) fn mark(&mut self, who: &Value, change: &super::episodes::WatchMark, read: Option<u64>) {
        if !self.owns(who) { return }
        if let Some(s) = &mut self.0 {
            s.retire_conflicts(change);
            change.apply_rails(&mut s.rows);
            // A current-page confirmation has no ticket of its own. It
            // cannot retire protection for another change in this read.
            s.marked_during = read.or(s.marked_during);
        }
    }

    // Only the read already running at confirmation can echo the old
    // progress. Keep its new artwork, metadata and unrelated rows intact.
    pub(crate) fn reconcile_mark(&self, who: &Value, read: u64, before: &[Value], incoming: &mut [Value]) {
        let Some(s) = self.0.as_ref() else { return };
        if s.marked_during != Some(read) || !self.owns(who) { return }
        fn key(item: &Value) -> (&str, Option<&str>) {
            (text(&item["Id"]), item["LibraryId"].as_str())
        }
        for row in before {
            let Some(current) = s.rows.iter().find(|r| r["id"] == row["id"]) else { continue };
            let Some(next) = incoming.iter_mut().find(|r| r["id"] == row["id"]) else { continue };
            let Some(items) = next.get_mut("items").and_then(Value::as_array_mut) else { continue };
            let mut old: HashMap<_, _> = list(&row["items"]).iter()
                .map(|item| (key(item), (item, None))).collect();
            for item in list(&current["items"]) {
                let Some((prior, change)) = old.get_mut(&key(item)) else { continue };
                if prior["UserData"] != item["UserData"] {
                    *change = Some(super::episodes::is_watched(item));
                }
            }
            for item in items {
                let Some(&(prior, Some(watched))) = old.get(&key(item)) else { continue };
                if prior.get("ProgressUpdatedAt") == item.get("ProgressUpdatedAt")
                    && ["Played", "PlaybackPositionTicks", "PlayedPercentage"].iter()
                        .all(|&field| prior["UserData"].get(field) == item["UserData"].get(field)) {
                    *item = super::episodes::apply_watched_state(item, watched);
                }
            }
        }
    }

    pub(crate) fn update(&mut self, who: &Value, apply: impl FnOnce(&[Value]) -> Vec<Value>) {
        if let Some(s) = self.edit(who) { s.rows = apply(&s.rows); }
    }

    pub(crate) fn update_synced(&mut self, who: &Value, rows: &[Value]) {
        if !self.owns(who) { return }
        // A layout confirmation does not supersede a watch confirmation.
        if let Some(s) = &mut self.0 { s.rows = layout::project(&s.rows, rows); }
    }

    // A layout edit only filters and reorders existing rows. Keep pending
    // watch confirmations and the original read time. A re-enabled row
    // missing from this snapshot returns on the next successful Home read.
    pub(crate) fn update_local(&mut self, who: &Value, local: &Value) {
        if !self.owns(who) { return }
        if let Some(s) = &mut self.0 {
            s.rows = layout::arrange_home_rails(&s.rows, local, false);
        }
    }

    pub(crate) fn store(
        &mut self, store: &Store, who: &Value, incoming: Vec<Value>, now_ms: i64,
    ) -> Vec<Value> {
        self.store_refresh(store, who, incoming, now_ms, false)
    }

    pub(crate) fn store_refresh(
        &mut self, store: &Store, who: &Value, incoming: Vec<Value>, now_ms: i64, partial: bool,
    ) -> Vec<Value> {
        if temporary(who) { return incoming }
        let rows = layout::arrange_home_rails(&incoming, &layout::read_local(store, who), false);
        // A retry never extends the lifetime of progress used for playback.
        let read_ms = if !partial { Some(now_ms) } else if self.owns(who) {
            self.0.as_ref().and_then(|s| s.read_ms)
        } else { None };
        self.0 = Some(Snapshot {
            owner: home_rails_key(who), rows: rows.clone(), read_ms, partial,
            pending_marks: Vec::new(), marked_during: None,
        });
        rows
    }

    pub(crate) fn clear(&mut self) { self.0 = None; }
}

pub(crate) fn home_dismissal(item: &Value) -> Option<Value> {
    let stamp = text(&item["ProgressUpdatedAt"]);
    let series = text(&item["SeriesId"]);
    if !stamp.trim().is_empty() {
        Some(json!({"surface":"continue_watching", "anchor":stamp}))
    } else if !series.trim().is_empty() {
        Some(json!({"surface":"next_up", "anchor":series}))
    } else {
        None
    }
}

pub(crate) fn dropped_series_id(item: &Value) -> Option<&str> {
    match text(&item["Type"]).trim().to_ascii_lowercase().as_str() {
        "series" => item["Id"].as_str(),
        "episode" => item["SeriesId"].as_str().filter(|s| !s.trim().is_empty()),
        _ => None,
    }
}

pub(crate) fn is_progress_row(row: &Value) -> bool {
    matches!(text(&row["sectionType"]).to_ascii_lowercase().as_str(),
        "continue_watching" | "in_progress" | "next_up" | "up_next")
}

fn matches(item: &Value, target: &Value) -> bool {
    if item["Id"] == target["Id"] {
        let current = timestamp_ms(text(&item["ProgressUpdatedAt"]));
        let old = timestamp_ms(text(&target["ProgressUpdatedAt"]));
        return !matches!((current, old), (Some(a), Some(b)) if a > b);
    }
    dropped_series_id(target).is_some_and(|id| {
        !id.is_empty() && (item["Id"] == id || item["SeriesId"] == id)
    })
}

pub(crate) fn without_removed(rows: &[Value], removed: &[&Value]) -> Vec<Value> {
    rows.iter().filter_map(|row| {
        if !is_progress_row(row) || removed.is_empty() { return Some(row.clone()) }
        let mut next = row.clone();
        let count = list(&row["items"]).len();
        if let Some(items) = next["items"].as_array_mut() {
            items.retain(|item| !removed.iter().any(|target| matches(item, target)));
            if count > 0 && items.is_empty() { return None }
        }
        Some(next)
    }).collect()
}

struct Removal {
    ticket: u64,
    item: Value,
    at: Option<f64>,
}

#[derive(Default)]
pub(crate) struct Dismissals {
    serial: u64,
    history: HashMap<(String, String), Removal>,
}

impl Dismissals {
    pub(crate) fn clear(&mut self) { self.history.clear(); }

    // The client supplies URL encoding and sends (surface, id, anchor).
    pub(crate) fn begin(&mut self, who: &Value, item: &Value) -> Option<Value> {
        let mut action = home_dismissal(item)?;
        let key = (home_rails_key(who), item["Id"].as_str()?.to_owned());
        if self.history.get(&key).is_some_and(|entry| entry.at.is_none()) { return None }
        self.serial += 1;
        self.history.insert(key, Removal { ticket: self.serial, item: item.clone(), at: None });
        action["ticket"] = json!(self.serial);
        action["id"] = item["Id"].clone();
        Some(action)
    }

    // Pass the monotonic completion time on success and None on failure.
    pub(crate) fn finish(
        &mut self, cache: &mut HomeCache, who: &Value, action: &Value, at: Option<f64>,
    ) {
        let key = (home_rails_key(who), text(&action["id"]).to_owned());
        let Some(entry) = self.history.get_mut(&key) else { return };
        if action["ticket"] != entry.ticket || entry.at.is_some() { return }
        if at.is_some() {
            entry.at = at;
            cache.update(who, |rows| without_removed(rows, &[&entry.item]));
        } else {
            self.history.remove(&key);
        }
    }

    pub(crate) fn can_undo(&self, who: &Value, action: &Value) -> bool {
        let key = (home_rails_key(who), text(&action["id"]).to_owned());
        self.history.get(&key).is_some_and(|entry| entry.at.is_some() && action["ticket"] == entry.ticket)
    }

    pub(crate) fn undo(&mut self, who: &Value, action: &Value) {
        if self.can_undo(who, action) {
            self.history.remove(&(home_rails_key(who), text(&action["id"]).to_owned()));
        }
    }

    pub(crate) fn without_removed_since(&self, who: &Value, rows: &[Value], since: f64) -> Vec<Value> {
        let owner = home_rails_key(who);
        let removed: Vec<_> = self.history.iter().filter_map(|((key, _), entry)| {
            (key == &owner && entry.at? >= since).then_some(&entry.item)
        }).collect();
        without_removed(rows, &removed)
    }
}
