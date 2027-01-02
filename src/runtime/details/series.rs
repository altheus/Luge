use super::{episodes::*, list, text, titles, Error, Page, Result, Shared, Ui, Value};
use crate::runtime::library::cards::heading_text;
use serde_json::json;
use std::{collections::{HashMap, HashSet}, future::{poll_fn, Future}, task::Poll};

#[derive(Default)]
pub(super) struct Show {
    pub seasons: Vec<Value>,
    pub seasons_failed: bool,
    reading_seasons: Option<u64>,
    pub episodes: Vec<(i64, Vec<Value>)>,
    pub away: HashMap<i64, Vec<Value>>,
    pub expanded_gaps: HashSet<String>,
    pub season: Option<i64>,
    pub last: Option<String>,
    pub on: Option<String>,
    // Consumed by the first complete, authorized episode list for this visit.
    pub requested: Option<String>,
    pub focus_episode: bool,
    // A gap or empty season was explicitly selected. A background refresh
    // must not turn it back into the first playable episode.
    pub blank: bool,
    pub shuffle: Option<super::shuffle::Handle>,
    watch_visit: Option<u64>,
}

impl Show {
    pub(super) fn all(&self) -> Vec<Value> {
        self.episodes.iter().flat_map(|(_, rows)| rows.iter().cloned()).collect()
    }

    pub(super) fn rows(&self, n: i64) -> &[Value] {
        self.episodes.iter().find(|(number, _)| *number == n)
            .map(|(_, rows)| rows.as_slice()).unwrap_or_default()
    }

    pub(super) fn episode(&self, id: &str) -> Option<&Value> {
        self.episodes.iter().flat_map(|(_, rows)| rows).find(|row| row["Id"] == id)
    }

    pub(super) fn episode_mut(&mut self, item: &Value) -> Option<&mut Value> {
        let n = item["ParentIndexNumber"].as_i64()?;
        self.episodes.iter_mut().find(|(number, _)| *number == n)?.1.iter_mut()
            .find(|row| row["Id"] == item["Id"])
    }

    fn settle(&mut self, id: &str, home: &[Value], target: &Value) {
        if self.season.is_some() { return }
        let all = self.all();
        let last = home_card(home, id).and_then(|card| episode_of_card(&all, card))
            .or_else(|| episode_of_target(&all, target));
        self.last = last.and_then(|row| row["Id"].as_str()).map(String::from);
        self.season = Some(last.and_then(|row| row["ParentIndexNumber"].as_i64())
            .or_else(|| resume_season(&self.seasons).map(season_number)).unwrap_or_default());
    }

    pub(super) fn offered_in(&self, season: &Value) -> Option<&Value> {
        let rows = self.rows(season_number(season));
        self.on.as_deref().and_then(|id| rows.iter().find(|row| row["Id"] == id))
            .or_else(|| offered_episode(rows, Some(season), self.last.as_deref()))
    }

    fn offered(&self) -> Option<String> {
        if self.blank { return None }
        let season = self.seasons.iter().find(|s| Some(season_number(s)) == self.season)?;
        self.offered_in(season)?["Id"].as_str().map(String::from)
    }
}

pub(super) fn season_name(season: &Value) -> String {
    let n = season_number(season);
    if n == 0 { return "Specials".into() }
    match heading_text(&season["Name"]) {
        None | Some("Untitled") => format!("Season {n}"),
        Some(name) => name.into(),
    }
}

/// Keep season order even when the last season answers first. A required
/// episode failure ends the read. Unavailable-episode failures are optional.
async fn together<T>(reads: impl Iterator<Item = impl Future<Output = Result<T>>>) -> Result<Vec<T>> {
    let mut jobs: Vec<_> = reads.map(|read| (Box::pin(read), None)).collect();
    poll_fn(|cx| {
        let mut pending = false;
        for (job, slot) in &mut jobs {
            if slot.is_some() { continue }
            match job.as_mut().poll(cx) {
                Poll::Pending => pending = true,
                Poll::Ready(Ok(reply)) => *slot = Some(reply),
                Poll::Ready(Err(error)) => return Poll::Ready(Err(error)),
            }
        }
        if pending { Poll::Pending }
        else { Poll::Ready(Ok(jobs.iter_mut().map(|(_, slot)| slot.take().unwrap()).collect())) }
    }).await
}

pub(super) async fn until(ui: &Ui, signal: Shared<()>, ms: u64) {
    let mut answer = std::pin::pin!(signal.wait());
    let mut timer = std::pin::pin!(ui.delay(ms));
    poll_fn(|cx| {
        if answer.as_mut().poll(cx).is_ready() { Poll::Ready(()) }
        else { timer.as_mut().poll(cx) }
    }).await
}

impl Page {
    pub(super) fn load_seasons(&self, library: Option<String>, detail: Shared<()>, retry: bool) {
        {
            let mut title = self.title.borrow_mut();
            let Some(show) = &mut title.show else { return };
            if show.reading_seasons == Some(self.visit) || (retry && !show.seasons_failed) { return }
            show.reading_seasons = Some(self.visit);
        }
        let page = self.clone();
        self.ui().spawn(async move {
            let result = page.read_seasons(library.as_deref(), detail).await;
            let current = page.current();
            let changed = {
                let mut title = page.title.borrow_mut();
                let show = title.show.as_mut().unwrap();
                if show.reading_seasons != Some(page.visit) { return }
                show.reading_seasons = None;
                let failed = result.as_ref().is_err_and(|e| *e != Error::Changed);
                current && std::mem::replace(&mut show.seasons_failed, failed) != failed
            };
            if current {
                if changed { page.draw(); }
                if let Err(error) = result {
                    if error != Error::Changed {
                        page.ui().failed("series", &page.id, &error.text("This page couldn't be loaded."));
                    }
                }
            }
        });
    }

    pub(super) fn retry_seasons(&self) {
        let library = self.title.borrow().film.detail["LibraryId"].as_str().map(String::from);
        let detail = Shared::default();
        detail.finish(());
        self.load_seasons(library, detail, true);
    }

    pub(super) async fn read_seasons(&self, library: Option<&str>, detail: Shared<()>) -> Result<()> {
        if !self.current() { return Ok(()) }
        let client = self.ui().client();
        let reply = titles::get_seasons(client, &self.who, &self.id, library).await?;
        if !self.current() { return Ok(()) }
        let seasons = list(&reply);
        let mut rows = together(seasons.iter().map(|season| async move {
            let number = season_number(season);
            let n = u32::try_from(number).map_err(|_| Error::invalid())?;
            let items = titles::get_episodes(client, &self.who, &self.id, n, library).await?;
            Ok((number, list(&items).to_vec()))
        })).await?;
        if !self.current() { return Ok(()) }
        // A late title response also draws the page. Publish the new rows
        // together with their settled target so its first tile cannot win
        // focus before the server target or the Home hint is known.
        let prior = self.title.borrow().show.as_ref().unwrap().season;
        if !seasons.iter().any(|season| Some(season_number(season)) == prior) {
            until(self.ui(), detail, 300).await;
            if !self.current() { return Ok(()) }
        }
        let home = self.ui().recent_home(&self.who);
        let (target, discover) = {
            let mut title = self.title.borrow_mut();
            for change in &title.confirmed {
                for (_, episodes) in &mut rows {
                    for item in episodes { change.apply(item); }
                }
            }
            let target = title.film.detail["PlayTarget"].clone();
            let show = title.show.as_mut().unwrap();
            show.seasons_failed = false;
            show.seasons = seasons.to_vec();
            show.episodes = rows;
            if let Some(id) = show.requested.take() {
                let found = show.episode(&id).or_else(||
                    show.episodes.iter().find_map(|(_, rows)| anchor_of(rows, &id)));
                show.on = found.and_then(|row| row["Id"].as_str()).map(str::to_owned);
                show.focus_episode = show.on.is_some();
            }
            let focused = show.on.as_deref().and_then(|id| show.episodes.iter()
                .find(|(_, rows)| rows.iter().any(|row| row["Id"] == id)).map(|(n, _)| *n));
            show.season = focused.or_else(|| show.season.filter(|n| seasons.iter().any(|s| season_number(s) == *n)));
            show.settle(&self.id, &home, &target);
            let next = show.offered();
            let discover = show.away.is_empty();
            (next, discover)
        };
        if let Some(target) = target { self.series_on(&target); }
        else { self.clear_episode(false); }
        if !discover || titles::get_unavailable_episodes_capability(client, &self.who).await.ok() != Some(json!(true))
            || !self.current() { return Ok(()) }
        let away = together(seasons.iter().map(|season| async move {
            let found = titles::get_unavailable_episodes(client, &self.who, text(&season["Id"]), &self.id, library).await;
            Ok(found.ok().map(|items| (season_number(season), list(&items).to_vec())))
        })).await?;
        if self.current() {
            self.title.borrow_mut().show.as_mut().unwrap().away.extend(away.into_iter().flatten());
            self.draw();
        }
        Ok(())
    }

    fn clear_episode(&self, reported: bool) {
        {
            let mut title = self.title.borrow_mut();
            let show = title.show.as_mut().unwrap();
            if reported && show.blank { return }
            show.blank |= reported;
            show.on = None;
            show.watch_visit = None;
            title.track_file = None;
            title.stored = super::stored::Status::None;
            title.film.choices = json!({});
            title.film.watch = None;
        }
        self.owner.cancel_start();
        self.owner.focus.set(self.owner.focus.get() + 1);
        self.close_episode_menu();
        self.draw();
    }

    fn close_episode_menu(&self) {
        if self.ui().panel_is("Playback Options") || self.ui().panel_is("More Actions") {
            self.ui().close();
        }
    }

    pub(super) fn series_on(&self, id: &str) {
        if id.is_empty() { return self.clear_episode(true) }
        let (episode, changed) = {
            let mut title = self.title.borrow_mut();
            let show = title.show.as_mut().unwrap();
            let Some(found) = show.episode(id).cloned() else { return };
            let changed = show.on.as_deref() != Some(id);
            show.blank = false;
            show.on = Some(id.into());
            show.season = found["ParentIndexNumber"].as_i64().or(show.season);
            if changed {
                self.owner.cancel_start();
                show.watch_visit = None;
                title.track_file = None;
                title.stored = super::stored::Status::None;
                title.film.choices = json!({});
                title.film.watch = None;
            }
            (found, changed)
        };
        if changed { self.close_episode_menu(); }
        let ticket = self.owner.focus.get() + 1;
        self.owner.focus.set(ticket);
        self.draw();
        let page = self.clone();
        self.ui().spawn(async move {
            let current = || page.current() && page.owner.focus.get() == ticket;
            if !current() { return }
            page.ui().delay(250).await;
            if !current() { return }
            let Ok(read) = page.watch_for(&episode) else { return };
            if let Ok(watch) = read.wait().await {
                if current() && page.ui().watches().current(text(&episode["Id"]), &read) {
                    page.preview(watch);
                }
            }
        });
    }

    // Whichever comes first, focused preview or immediate Play, starts
    // this visit's episode read. The other joins it even before the timer.
    pub(super) fn watch_for(&self, item: &Value) -> Result<Shared<Result<Value>>> {
        let reload = self.title.borrow_mut().show.as_mut()
            .is_some_and(|show| show.watch_visit.replace(self.visit) != Some(self.visit));
        self.ui().watches().begin(self.ui(), &self.who, item, reload)
    }
}
