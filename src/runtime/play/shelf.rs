//! One lazy, immutable list per visit. Only Play sees the targets and Watch.
use super::{json, list, playback, text, Launch, Play, Rc, Run, Value};
use crate::runtime::{catalog::episodes, client::Error, titles};
use plxnative_modules::host::{ShelfId, ShelfKind, ShelfPermit, ShelfPick, ShelfReply, ShelfRequest, ShelfRow};
use std::sync::mpsc::SyncSender;

mod deck;

enum Phase {
    Loading,
    Ready,
    Reading(ShelfPick),
    Prepared(ShelfPick, playback::ShelfWatch),
}

#[derive(Clone)]
pub(super) struct Origin {
    key: u64,
    source: ShelfKind,
    room: u64,
    page: u64,
    item: Value,
    label: std::sync::Arc<str>,
    file: String,
    edition: String,
    at: f64,
}

pub(super) struct Visit {
    order: String,
    run: u64,
    page: u64,
    room: u64,
    returning: Option<u64>,
    adjacent: Option<Value>,
    kind: ShelfKind,
    id: ShelfId,
    targets: Vec<Value>,
    permit: ShelfPermit,
    reply: SyncSender<ShelfReply>,
    phase: Phase,
}

impl Drop for Visit {
    fn drop(&mut self) { self.permit.revoke(); }
}

impl Visit {
    // Keys are one-based local slots in this exact immutable snapshot.
    fn target(&self, pick: ShelfPick) -> Option<&Value> {
        if pick.id != self.id || pick.revision != self.id.visit { return None }
        self.targets.get(usize::try_from(pick.key.checked_sub(1)?).ok()?)
    }
}

fn coordinate(item: &Value) -> Option<(u32, u32)> {
    Some((item["ParentIndexNumber"].as_u64()?.try_into().ok()?, item["IndexNumber"].as_u64()?.try_into().ok()?))
}

// Advance past the full file even when the playing id names a folded episode.
fn upcoming(run: &Run, rows: &Value, mut after: (u32, u32), targets: &mut Vec<Value>) {
    if let Some(end) = episodes::range_end(&run.item).and_then(|n| u32::try_from(n).ok()) {
        after.1 = end;
    }
    let mut sorted: Vec<_> = list(rows).iter().filter_map(|row| Some((coordinate(row)?, row))).collect();
    sorted.sort_by_key(|(at, _)| *at);
    for &(at, row) in &sorted {
        if at.0 != after.0 { continue }
        let end = episodes::range_end(row).and_then(|n| n.try_into().ok()).unwrap_or(at.1);
        if (at.1..=end).contains(&after.1) || list(&row["SpannedEpisodes"]).iter().any(|e| e["Id"] == run.id()) {
            after.1 = after.1.max(end);
        }
    }
    for (at, row) in sorted {
        if targets.len() == ShelfKind::Episodes.limit() { break }
        if at <= after || row["Id"] == run.id() || row["SeriesId"] != run.item["SeriesId"]
            || row["LibraryId"] != run.item["LibraryId"] || targets.iter().any(|t| t["Id"] == row["Id"]) { continue }
        targets.push(row.clone());
    }
}

fn adjacent(run: &Run, item: &Value) -> bool {
    item["Type"] == "Episode" && !text(&item["Id"]).is_empty() && item["Id"] != run.item["Id"]
        && !text(&run.item["SeriesId"]).is_empty() && item["SeriesId"] == run.item["SeriesId"]
        && item["LibraryId"] == run.item["LibraryId"]
}

impl Play {
    pub(in crate::runtime) fn shelf_available(&self, order: &str) -> Option<ShelfKind> {
        let run = self.on()?;
        if run.id().trim().is_empty() || !self.eligible(&run, order) { return None }
        match text(&run.item["Type"]) {
            "Movie" if text(&run.item["SeriesId"]).is_empty() => Some(ShelfKind::OnDeck),
            // Missing extras can mean pending or failed. Discover on Open either way.
            "Episode" if titles::parent_show(&run.item).is_some() && coordinate(&run.item).is_some()
                && run.next.borrow().as_ref().is_none_or(|item| adjacent(&run, item)) => Some(ShelfKind::Episodes),
            _ => None,
        }
    }

    pub(in crate::runtime) fn return_offer(&self, order: &str) -> Option<(u64, std::sync::Arc<str>)> {
        let run = self.on()?;
        let origin = run.return_origin.as_ref()?;
        if origin.room != self.ui.room_epoch() || origin.page != self.ui.visit()
            || !self.eligible(&run, order) { return None }
        Some((origin.key, origin.label.clone()))
    }

    fn capture(&self, run: &Run, v: &Visit, position: Option<u64>, retain: Option<u64>) -> Option<Origin> {
        if let Some(old) = run.return_origin.as_ref().filter(|o| Some(o.key) == retain
            && o.room == v.room && o.page == v.page) {
            return Some(Origin { key: v.id.visit, source: v.kind, ..old.clone() })
        }
        let (file, edition, at) = self.host.shelf_origin(run.n, &v.order, position?)?;
        let display = self.ui.cards(&run.who).ok()?.borrow().for_display(&run.item);
        let title = self.title(&run.who, &display, &Value::Null)?;
        let label = text(&title["main"]).trim();
        if label.is_empty() { return None }
        Some(Origin { key:v.id.visit, source:v.kind, room:v.room, page:v.page, item:run.item.clone(), label:label.into(), file, edition, at })
    }

    pub(super) fn eligible(&self, run: &Run, order: &str) -> bool {
        !run.who.temporary() && run.room.is_none() && run.shuffle.is_none()
            && self.current(run) && self.ui.current_panel() == 0
            && self.ui.session().is_ok_and(|who| who.same_page_scope(&run.who))
            && self.host.shelf_current(run.n, order)
    }

    fn valid(&self, visit: &Visit, run: &Run) -> bool {
        visit.permit.live() && visit.run == run.n && visit.page == self.ui.visit()
            && visit.room == self.ui.room_epoch() && self.eligible(run, &visit.order)
            && visit.returning.is_none_or(|key| run.return_origin.as_ref().is_some_and(|o|
                o.key == key && o.page == visit.page && o.room == visit.room))
            && *run.next.borrow() == visit.adjacent
    }

    fn check_visit(&self, run: &Run, id: ShelfId) -> Result<(), Error> {
        self.shelf.borrow().as_ref().filter(|v| v.id == id && self.valid(v, run))
            .map(|_| ()).ok_or(Error::Changed)
    }

    async fn load_shelf(&self, run: &Run, id: ShelfId, kind: ShelfKind) -> Result<Vec<Value>, Error> {
        if kind == ShelfKind::Episodes {
            let targets = self.load_episodes(run, id).await?;
            if !targets.is_empty() { return Ok(targets) }
            self.check_visit(run, id)?;
            // Only a completed, successful search can change the displayed source.
            self.shelf.borrow_mut().as_mut().unwrap().kind = ShelfKind::OnDeck;
        }
        self.load_deck(&run.who, &run.item, || self.check_visit(run, id).is_ok()).await
    }

    async fn load_episodes(&self, run: &Run, id: ShelfId) -> Result<Vec<Value>, Error> {
        let check = || self.check_visit(run, id);
        check()?;
        let series = titles::parent_show(&run.item).ok_or_else(Error::invalid)?;
        let at = coordinate(&run.item).ok_or_else(Error::invalid)?;
        let client = self.ui.client();
        let mut targets = Vec::new();
        let current = titles::shelf_episodes(client, &run.who, series, at.0, run.library()).await?;
        check()?;
        upcoming(run, &current, at, &mut targets);
        if targets.len() == ShelfKind::Episodes.limit() { return Ok(targets) }

        // A missing rollover must not skip the current season. Never fall back
        // to an older snapshot after an access refusal.
        let seasons = titles::get_seasons(client, &run.who, series, run.library()).await;
        check()?;
        let seasons = match seasons {
            Ok(rows) => rows,
            Err(Error::Network | Error::Api { status: 500..=599, .. }) if !targets.is_empty() => return Ok(targets),
            Err(error) => return Err(error),
        };
        let next = list(&seasons).iter().filter(|s| s["IsSpecials"] != true)
            .filter_map(|s| u32::try_from(s["IndexNumber"].as_u64()?).ok()).filter(|n| *n > at.0).min();
        if let Some(n) = next {
            let more = titles::shelf_episodes(client, &run.who, series, n, run.library()).await;
            check()?;
            match more {
                Ok(rows) => upcoming(run, &rows, at, &mut targets),
                Err(Error::Network | Error::Api { status: 500..=599, .. }) if !targets.is_empty() => {}
                Err(error) => return Err(error),
            }
        }
        Ok(targets)
    }

    fn publish_shelf(&self, run: &Run, id: ShelfId, result: Result<Vec<Value>, Error>) {
        let mut state = self.shelf.borrow_mut();
        let Some(v) = state.as_mut().filter(|v| v.id == id && matches!(v.phase, Phase::Loading)) else { return };
        if !self.valid(v, run) { state.take(); return }
        let answer = match result {
            Err(_) => ShelfReply::Refused(id, v.kind),
            Ok(targets) => {
                let mut rows = Vec::new();
                let Ok(cards) = self.ui.cards(&run.who) else { state.take(); return };
                for item in targets {
                    let shown = cards.borrow().for_display(&item);
                    let Some(title) = self.title(&run.who, &shown, &Value::Null) else { continue };
                    let main = text(&title["main"]).trim();
                    let sub = text(&title["sub"]).trim();
                    if main.is_empty() && sub.is_empty() { continue }
                    v.targets.push(item);
                    rows.push(ShelfRow { key: v.targets.len() as u64, main: main.into(), sub: sub.into() });
                }
                if !rows.is_empty() {
                    v.phase = Phase::Ready;
                    if v.reply.try_send(ShelfReply::Ready { id, kind: v.kind, revision: id.visit, rows }).is_ok() { return }
                    state.take();
                    return
                }
                ShelfReply::Empty(id, v.kind)
            }
        };
        let _ = v.reply.try_send(answer);
        state.take();
    }

    pub(crate) fn shelf(self: &Rc<Self>, request: ShelfRequest) {
        match request {
            ShelfRequest::Open { id, kind, order, permit, reply } => {
                if !permit.live() || self.shelf_available(&order) != Some(kind) { return }
                let Some(run) = self.on() else { return };
                self.shelf.take();
                let adjacent = run.next.borrow().clone();
                self.shelf.replace(Some(Visit { order, run: run.n, page: self.ui.visit(),
                    room: self.ui.room_epoch(), adjacent, returning: None, kind, id, targets: vec![], permit, reply, phase: Phase::Loading }));
                let play = self.clone();
                let owner = run.clone();
                self.during(&run, async move {
                    let result = play.load_shelf(&owner, id, kind).await;
                    play.publish_shelf(&owner, id, result);
                });
            }
            ShelfRequest::Return { id, key, order, permit, reply } => {
                if !permit.live() || self.return_offer(&order).map(|p| p.0) != Some(key) { return }
                let Some(run) = self.on() else { return };
                let Some(origin) = run.return_origin.as_ref() else { return };
                let kind = origin.source;
                self.shelf.replace(Some(Visit { order, run:run.n, page:origin.page, room:origin.room,
                    adjacent:run.next.borrow().clone(), returning:Some(key), kind, id,
                    targets:vec![origin.item.clone()], permit, reply, phase:Phase::Ready }));
                self.shelf(ShelfRequest::Select(ShelfPick { id, revision:id.visit, key:1 }));
            }
            ShelfRequest::Cancel(id) => self.cancel_visit(id),
            ShelfRequest::Select(pick) => {
                let Some(run) = self.on() else { return };
                let (item, returning) = {
                    let mut state = self.shelf.borrow_mut();
                    let Some(v) = state.as_mut().filter(|v| matches!(v.phase, Phase::Ready)) else { return };
                    let Some(item) = v.target(pick).cloned() else { return };
                    if !self.valid(v, &run) { state.take(); return }
                    v.phase = Phase::Reading(pick);
                    (item, v.returning)
                };
                let play = self.clone();
                let owner = run.clone();
                self.during(&run, async move {
                    let reading = |v: &Visit| matches!(v.phase, Phase::Reading(p) if p == pick);
                    if !play.shelf.borrow().as_ref().is_some_and(|v| reading(v) && play.valid(v, &owner)) {
                        play.cancel_visit(pick.id);
                        return
                    }
                    let pin = returning.and(owner.return_origin.as_ref()).map(|o| (o.file.as_str(), o.edition.as_str(), o.at));
                    let ready = if pin.is_some() {
                        playback::ShelfWatch::prepare_for(&play.ui, &owner.who, &item, pin).await
                    } else { playback::ShelfWatch::prepare(&play.ui, &owner.who, &item).await };
                    let mut state = play.shelf.borrow_mut();
                    let Some(v) = state.as_mut().filter(|v| reading(v)) else { return };
                    if let Some(watch) = ready.filter(|_| play.valid(v, &owner)) {
                        v.phase = Phase::Prepared(pick, watch);
                        if v.reply.try_send(ShelfReply::Prepared(pick)).is_ok() { return }
                    }
                    let _ = v.reply.try_send(ShelfReply::Refused(pick.id, v.kind));
                    state.take();
                });
            }
            ShelfRequest::Commit { pick, position_ms, retain } => {
                if !self.shelf.borrow().as_ref().is_some_and(|v| matches!(v.phase, Phase::Prepared(p, _) if p == pick)) { return }
                let mut v = self.shelf.take().unwrap();
                if v.returning.is_some() && v.returning != retain { return }
                let Some(run) = self.on().filter(|run| self.valid(&v, run)) else { return };
                let Phase::Prepared(_, receipt) = std::mem::replace(&mut v.phase, Phase::Ready) else { return };
                let Some(item) = v.target(pick) else { return };
                let ready = if v.returning.is_some() { receipt.finish_for(&self.ui, &run.who, item) }
                    else { receipt.finish(&self.ui, &run.who, item).map(|w| (w, json!({}))) };
                let Some((watch, choices)) = ready else { return };
                let Some(file) = playback::select_playback_version(&watch, &choices, self.ui.resolution_for(&run.who)) else { return };
                let in_library = |raw: &Value| raw.is_null() || item["LibraryId"].as_str().is_some_and(|id|
                    raw == id || raw.as_u64().is_some_and(|n| n.to_string() == id));
                if (v.returning.is_some() && (watch["available"] == false || file["available"] == false
                    || (!watch["unreadable"].is_null() && watch["unreadable"] != false)))
                    || (!file["unreadable"].is_null() && file["unreadable"] != false)
                    || (!watch["type"].is_null() && watch["type"] != if item["Type"] == "Movie" { "movie" } else { "episode" })
                    || (!watch["season_number"].is_null() && watch["season_number"] != item["ParentIndexNumber"])
                    || (!watch["episode_number"].is_null() && watch["episode_number"] != item["IndexNumber"])
                    || !in_library(&watch["library_id"]) || !in_library(&file["library_id"])
                    || !v.permit.claim() { return }
                // On Deck resumes the exact Watch read using the normal rewind policy.
                let (start, origin) = if v.returning.is_some() {
                    let Some(old) = run.return_origin.as_ref() else { return };
                    (json!({"seek":old.at}), None)
                } else {
                    let start = if v.kind == ShelfKind::OnDeck { Value::Null } else { json!(0) };
                    (start, self.capture(&run, &v, position_ms, retain))
                };
                self.open(run.who.clone(), item.clone(), start, choices,
                    Launch { returning: v.returning.is_some(), return_origin: origin, watch: Some(watch),
                        goes_on: true, ..Launch::default() });
            }
        }
    }

    fn cancel_visit(&self, id: ShelfId) {
        if self.shelf.borrow().as_ref().is_some_and(|v| v.id == id) { self.shelf.take(); }
    }
}
