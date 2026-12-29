//! Silo owns the order. The page retains only a handle, never a playable
//! queue. Leaving this title or restoring another viewer cannot transfer it.
use super::{episodes, list, playback, series::Show, text, Details, Error, Page, Result, Session, Ui};
use crate::runtime::{client::Request, library::cards::catalog_card};
use serde_json::{json, Value};

const BUSY: &str = "Loading shuffle";

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Scope {
    series: String,
    season: Option<(i64, String)>,
}

impl Scope {
    fn kind(&self) -> &'static str { if self.season.is_some() { "season" } else { "series" } }
    fn id(&self) -> &str { self.season.as_ref().map_or(&self.series, |(_, id)| id) }
    fn label(&self) -> String {
        match &self.season {
            None => "Shuffle Series".into(),
            Some((0, _)) => "Shuffle Specials".into(),
            Some((n, _)) => format!("Shuffle Season {n}"),
        }
    }

    fn accepts(&self, row: &Value) -> bool {
        row["type"] == "episode" && row["series_id"] == self.series
            && !text(&row["content_id"]).trim().is_empty()
            && self.season.as_ref().is_none_or(|(n, _)| row["season_number"].as_i64() == Some(*n))
    }
}

fn supported(cap: &Value, kind: &str) -> bool {
    cap["state"] == "available" && cap.get("allowed").is_none_or(|v| v == true)
        && list(&cap["scope_kinds"]).iter().any(|k| k == kind)
}

fn enough<'a>(rows: impl Iterator<Item = &'a Value>) -> bool {
    let mut ids = rows.filter(|row| row["Type"] == "Episode" && row["HasEpisodeFile"] == true)
        .map(|row| text(&row["Id"])).filter(|id| !id.is_empty());
    let Some(first) = ids.next() else { return false };
    ids.any(|other| other != first)
}

impl Show {
    fn can_shuffle_series(&self) -> bool {
        enough(self.episodes.iter().flat_map(|(_, rows)| rows))
    }

    fn selected_scope(&self, series: &str) -> Option<Scope> {
        let n = self.season?;
        if self.blank || n < 0 { return None }
        let season = self.seasons.iter().find(|row| episodes::season_number(row) == n)?;
        let id = text(&season["Id"]);
        let rows = self.rows(n);
        if id.is_empty() || rows.iter().any(|row| row["ParentIndexNumber"].as_i64() != Some(n))
            || !enough(rows.iter()) { return None }
        Some(Scope { series: series.into(), season: Some((n, id.into())) })
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Handle {
    scope: Scope,
    id: String,
}

#[derive(Clone)]
pub(crate) struct Shuffle {
    handle: Handle,
    pub(crate) current: Value,
    pub(crate) next: Option<Value>,
}

impl Shuffle {
    fn parse(scope: &Scope, expected: Option<&Handle>, data: &Value) -> Result<Self> {
        let id = text(&data["id"]);
        if id.is_empty() || id.len() > 128 || !id.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
            || expected.is_some_and(|h| h.id != id || h.scope != *scope)
            || data["scope"]["kind"] != scope.kind() || data["scope"]["id"] != scope.id()
            || !scope.accepts(&data["current"]) || !scope.accepts(&data["next"]) {
            return Err(Error::invalid())
        }
        let current = catalog_card(&data["current"]);
        let next = (data["next"]["content_id"] != current["Id"]).then(|| catalog_card(&data["next"]));
        Ok(Self { handle: Handle { scope: scope.clone(), id: id.into() }, current, next })
    }

    // Re-check the upcoming card. A previously advanced but unplayed
    // current is still the next pick. Never guess a sequential neighbour.
    pub(crate) async fn upcoming(&self, ui: &Ui, who: &Session) -> Option<Value> {
        match ui.client().get(who, self.handle.path()).await {
            Ok(data) => {
                let fresh = Self::parse(&self.handle.scope, Some(&self.handle), &data).ok()?;
                if fresh.current["Id"] == self.current["Id"] { fresh.next } else { Some(fresh.current) }
            }
            Err(e) if e == Error::Network || e.status().is_some_and(|s| s >= 500) => self.next.clone(),
            Err(_) => None,
        }
    }
}

impl Handle {
    fn path(&self) -> String { format!("/shuffles/{}", self.id) }
}

#[derive(Clone)]
pub(super) enum Step {
    Create(Scope),
    Manage(Handle),
    Resume(Handle),
    Advance(Handle, String, u64),
    Skip(Handle, String),
    Stop(Handle),
}

impl Step {
    fn handle(&self) -> Option<&Handle> {
        match self {
            Self::Create(_) => None,
            Self::Manage(h) | Self::Resume(h) | Self::Advance(h, ..) | Self::Skip(h, _) | Self::Stop(h) => Some(h),
        }
    }

    fn scope(&self) -> &Scope {
        match self { Self::Create(scope) => scope, _ => &self.handle().unwrap().scope }
    }

    fn request(&self) -> Request {
        match self {
            Self::Create(scope) => Request::write("POST", "/shuffles",
                Some(&json!({"scope":{"kind":scope.kind(),"id":scope.id()}}))),
            Self::Resume(h) | Self::Manage(h) => return Request::get(h.path()),
            Self::Advance(h, from, _) => Request::write("POST", format!("{}/advance", h.path()),
                Some(&json!({"from_content_id":from}))),
            Self::Skip(h, next) => Request::write("POST", format!("{}/skip", h.path()),
                Some(&json!({"next_content_id":next}))),
            Self::Stop(h) => Request::write("DELETE", h.path(), None),
        }.without_replay()
    }
}

impl Page {
    pub(super) fn shuffle_rows(&self, show: &Show, cap: &Value) -> Vec<(String, Step)> {
        let mut rows = vec![];
        if supported(cap, "series") && !self.id.is_empty() && show.can_shuffle_series() {
            let scope = Scope { series: self.id.clone(), season: None };
            rows.push((scope.label(), Step::Create(scope)));
        }
        if supported(cap, "season") {
            if let Some(scope) = show.selected_scope(&self.id) {
                rows.push((scope.label(), Step::Create(scope)));
            }
        }
        if let Some(h) = &show.shuffle {
            if supported(cap, h.scope.kind()) && h.scope.series == self.id {
                rows.push(("Manage Shuffle".into(), Step::Manage(h.clone())));
            }
        }
        rows
    }

    pub(super) fn discover_shuffle(&self, panel: u64) {
        if self.kind != "series" || self.who.temporary() { return }
        // While the list refreshes there may be no playable pair. A live
        // shuffle can still be managed even if its old files disappeared.
        if !self.title.borrow().show.as_ref().is_some_and(|show|
            show.shuffle.is_some() || show.can_shuffle_series()) { return }
        let page = self.clone();
        self.ui().spawn(async move {
            let live = || page.current() && page.ui().current_panel() == panel;
            if !live() { return }
            let Ok(cap) = page.ui().client().get(&page.who, "/shuffles/capabilities").await else { return };
            if live() && (supported(&cap, "series") || supported(&cap, "season")) {
                page.more_with(&cap);
            }
        });
    }

    fn valid_step(&self, step: &Step) -> bool {
        if self.who.temporary() || !self.current() || self.id != step.scope().series { return false }
        let title = self.title.borrow();
        let Some(show) = &title.show else { return false };
        match step {
            Step::Create(scope) if scope.season.is_none() => show.can_shuffle_series(),
            Step::Create(scope) => show.selected_scope(&self.id).as_ref() == Some(scope),
            _ => show.shuffle.as_ref() == step.handle(),
        }
    }

    fn retain_shuffle(&self, handle: Option<Handle>) {
        self.title.borrow_mut().show.as_mut().unwrap().shuffle = handle;
    }

    pub(super) fn shuffle(&self, step: Step) {
        if !self.valid_step(&step) { return }
        let ticket = self.owner.cancel_start();
        let ui = self.ui().clone();
        let panel = self.ui().panel(json!({"title":BUSY,"lines":[{"label":"Cancel"}]}),
            move |_| ui.close(), None);
        self.owner.shuffle_panel.set(panel);
        let page = self.clone();
        self.ui().spawn(async move {
            let ui = page.ui();
            let live = || page.current() && page.owner.play_revision.get() == ticket && ui.current_panel() == panel;
            if !live() { return }
            if !page.valid_step(&step) { ui.close(); return }
            let request = step.request();
            let result = ui.client().response(&page.who, &request, &|| !live()).await
                .and_then(|response| request.json(&response));
            if !live() { return }
            if !page.valid_step(&step) { ui.close(); return }
            let data = match result {
                Ok(data) => data,
                Err(error) => {
                    ui.close();
                    if step.handle().is_some() && (error.answered(404) || error.answered(409)) {
                        page.retain_shuffle(None);
                    }
                    if error.answered(409) { ui.notice("Nothing here can be shuffled."); }
                    else if error != Error::Changed { ui.notice(&error.text("Couldn't update the shuffle.")); }
                    return
                }
            };
            if matches!(step, Step::Stop(_)) {
                page.retain_shuffle(None);
                ui.close();
                ui.notice("Shuffle stopped.");
                return
            }
            let Ok(pick) = Shuffle::parse(step.scope(), step.handle(), &data) else {
                ui.close();
                ui.notice("Couldn't read the shuffle.");
                return
            };
            page.retain_shuffle(Some(pick.handle.clone()));
            if matches!(step, Step::Manage(_) | Step::Skip(..)) {
                page.manage(pick);
                return
            }
            let count = match &step {
                Step::Advance(_, from, count) => {
                    if pick.current["Id"] == *from {
                        ui.close();
                        ui.notice("No other episode is available.");
                        return
                    }
                    Some(*count)
                }
                _ => None,
            };
            let watch = playback::get_watch_detail(ui, &page.who, &pick.current, true).await;
            if !live() { return }
            ui.close();
            if !page.valid_step(&Step::Resume(pick.handle.clone())) || !page.valid_step(&step) { return }
            match watch {
                Ok(watch) if watch["content_id"] == pick.current["Id"] && watch["series_id"] == page.id
                    && playback::select_playback_version(&watch, &json!({}), ui.resolution()).is_some() => {
                    ui.shuffle_ready(page.who.clone(), pick, watch, count);
                }
                Err(Error::Changed) => {}
                Err(error) => ui.notice(&error.text("Couldn't play this episode.")),
                _ => ui.notice("This episode isn't available."),
            }
        });
    }

    fn manage(&self, pick: Shuffle) {
        let handle = pick.handle;
        let mut lines = vec![json!({"label":"Play Current"})];
        let mut steps = vec![Step::Resume(handle.clone())];
        if let Some(next) = pick.next {
            let code = match (next["ParentIndexNumber"].as_i64(), next["IndexNumber"].as_i64()) {
                (Some(s), Some(e)) => format!("S{s} E{e}"),
                _ => String::new(),
            };
            lines.push(json!({"label":"Play Next","value":code}));
            steps.push(Step::Advance(handle.clone(), text(&pick.current["Id"]).into(), 0));
            lines.push(json!({"label":"Pick Another"}));
            steps.push(Step::Skip(handle.clone(), text(&next["Id"]).into()));
        }
        lines.push(json!({"label":"Stop Shuffling"}));
        steps.push(Step::Stop(handle.clone()));
        let page = self.clone();
        self.ui().panel(json!({"title":handle.scope.label(),"lines":lines,"resetFocus":true}), move |i| {
            if let Some(step) = steps.get(i) { page.shuffle(step.clone()); }
        }, None);
    }
}

impl Details {
    pub(crate) fn advance_shuffle(&self, who: &Session, pick: &Shuffle, count: u64) {
        let id = pick.handle.scope.series.clone();
        let Some(title) = self.record("series", &id) else { return };
        if !title.borrow().owner.same_page_scope(who) || self.ui.current_panel() != 0 { return }
        let page = Page { owner: self.clone(), kind: "series", id, who: who.clone(), visit: self.ui.visit(), title };
        page.shuffle(Step::Advance(pick.handle.clone(), text(&pick.current["Id"]).into(), count));
    }

    pub(crate) fn cancel_shuffle(&self) {
        let panel = self.shuffle_panel.replace(0);
        if panel != 0 && self.ui.current_panel() == panel { self.ui.close(); }
    }

    // Explicit Stop retires this handle synchronously. An old DELETE must
    // never remove a replacement or dispatch with a different login.
    pub(crate) fn stop_shuffle(&self, who: &Session, pick: &Shuffle) {
        if who.temporary() || self.ui.client().check(who).is_err() { return }
        if let Some(record) = self.record("series", &pick.handle.scope.series) {
            let mut title = record.borrow_mut();
            if title.owner.same_page_scope(who) {
                if let Some(show) = &mut title.show {
                    if show.shuffle.as_ref() == Some(&pick.handle) { show.shuffle = None; }
                }
            }
        }
        let request = Step::Stop(pick.handle.clone()).request();
        let (ui, who) = (self.ui.clone(), who.clone());
        self.ui.spawn(async move {
            if let Err(e) = ui.client().request(&who, request).await {
                if e != Error::Changed && ui.client().check(&who).is_ok() {
                    ui.notice("Playback stopped. Couldn't clear the shuffle on Silo.");
                }
            }
        });
    }
}

#[cfg(test)]
pub(crate) fn fixture_pick(data: &Value) -> Shuffle {
    Shuffle::parse(&Scope { series: "s".into(), season: None }, None, data).unwrap()
}
