use super::{episodes, playback, render::trailers_of, series::season_name, text, titles, Details, Error, Page, Shared, Title, Value};
use serde_json::json;
use crate::localize::Key as K;
use std::rc::Rc;

impl Details {
    fn open_parent(&self, who: &super::Session, item: &Value, focus_season: bool) {
        let season_card = item["Type"] == "Season";
        let parent = if season_card { item["SeriesId"].as_str() } else { titles::parent_show(item) };
        let Some(parent) = parent.filter(|id| !id.trim().is_empty()) else { return };
        let id = text(&item["Id"]);
        if id.is_empty() || id == parent { return }
        let episode = if season_card { "" } else { id };
        let number = if season_card { "IndexNumber" } else { "ParentIndexNumber" };
        let season = item[number].as_i64().filter(|n| *n >= 0);
        self.ui.go_title(who, "series", parent, item["LibraryId"].as_str(), &item["SeriesName"],
            focus_season.then(|| (episode.into(), season)));
    }

    pub(crate) fn action(&self, name: &str, args: &[Value]) -> bool {
        if name == "openEpisode" {
            let Ok(who) = self.ui.session() else { return true };
            let Ok(cards) = self.ui.cards(&who) else { return true };
            let Some(id) = args.first().and_then(Value::as_str) else { return true };
            let library = args.get(1).and_then(Value::as_str);
            if let Ok(Some(item)) = cards.borrow().item(id, library) {
                self.open_parent(&who, item, true);
            }
            return true
        }
        let (kind, id) = self.ui.open();
        let wanted = match name {
            "options" | "watchlist" | "more" | "play" => "film",
            "episodeMenu" | "seasonMenu" | "seriesOptions" | "seriesList" | "seriesMore" | "seriesOn" | "playEpisode" | "seasonRequest" | "seriesRetry" | "toggleGap" => "series",
            "inlineRating" if matches!(kind.as_str(), "film" | "series") =>
                if kind == "series" { "series" } else { "film" },
            "trailer" if kind == "series" => "series",
            "trailer" => "film",
            _ => return false,
        };
        let Some(arg) = args.first().and_then(Value::as_str) else { return true };
        if wanted != kind || (!matches!(name, "seriesOn" | "playEpisode") && arg != id) { return true }
        let Some(title) = self.record(wanted, &id) else { return true };
        let Ok(who) = self.ui.session() else { return true };
        let page = Page { owner: self.clone(), kind: wanted, id, who, visit: self.ui.visit(), title };
        let flag = args.get(1).and_then(Value::as_bool);
        match name {
            "inlineRating" => {
                if let Some(n) = args.get(1).and_then(Value::as_u64).filter(|n| *n <= 10) {
                    if page.title.borrow().show.is_some() || page.title.borrow().film.detail["Type"] == "Movie" {
                        page.save_rating(n as usize);
                    }
                }
            }
            "seriesOn" => page.series_on(arg),
            "seriesRetry" => page.retry_seasons(),
            "toggleGap" => {
                if let Some(key) = args.get(1).and_then(Value::as_str) { page.toggle_gap(key); }
            }
            "episodeMenu" | "seasonMenu" => {
                if let Some(id) = args.get(1).and_then(Value::as_str) {
                    page.rail_menu(id, name == "seasonMenu");
                }
            }
            "seasonRequest" => {
                if let Some(id) = args.get(1).and_then(Value::as_str) { page.season_request(id); }
            }
            "playEpisode" | "play" => page.play(arg, flag == Some(true)),
            "trailer" => {
                if let Some(n) = args.get(1).and_then(Value::as_u64).and_then(|n| n.try_into().ok()) {
                    page.trailer(n);
                }
            }
            "options" | "seriesOptions" => page.options(),
            "watchlist" | "seriesList" => {
                if let Some(on) = flag { page.change_list(false, on); }
            }
            "more" | "seriesMore" => page.more(),
            _ => unreachable!(),
        }
        true
    }
}

impl Title {
    pub(super) fn revision(&self, favorite: bool) -> u64 {
        if favorite { self.like_revision } else { self.list_revision }
    }

    pub(super) fn set_member(&mut self, favorite: bool, on: bool) {
        if favorite { self.liked = Some(on); }
        else { self.film.listed = on; }
    }
}

enum Action {
    GoToParent { item: Value, focus_season: bool },
    Translate,
    Shuffle(super::shuffle::Step),
    Together(String),
    Mark(String, bool),
    Rate,
    Favorite,
    NotInterested(bool),
    Collections,
}

fn stars(n: i64) -> String {
    format!("{} {}", n as f64 / 2.0, if n == 2 { "star" } else { "stars" })
}

impl Page {
    pub(super) fn target(&self, id: &str) -> Option<(Value, Value)> {
        let title = self.title.borrow();
        let item = if let Some(show) = &title.show {
            if show.on.as_deref() != Some(id) { return None }
            show.episode(id)?
        } else {
            if title.film.detail["Id"] != id { return None }
            &title.film.detail
        };
        Some((item.clone(), title.film.choices.clone()))
    }

    fn unavailable(&self, watch: &Value, choices: &Value) -> bool {
        let pinned = choices["pinsVersion"] == true;
        if !pinned && super::list(&watch["versions"]).is_empty() { return false }
        if playback::select_playback_version(watch, choices, self.ui().resolution()).is_some() { return false }
        self.ui().notice(if pinned { "The selected version is no longer available." }
            else { "This part of the title isn't available." });
        true
    }

    fn play_target(&self, ticket: u64, id: &str, item: &Value, choices: &Value) -> Option<Value> {
        if !self.current() || self.owner.play_revision.get() != ticket || self.ui().current_panel() != 0 { return None }
        let (latest, now) = self.target(id)?;
        let same = choices == &now || self.title.borrow().retired_while_waiting(choices);
        (item.get("LibraryId") == latest.get("LibraryId") && same
            && latest["Type"] == item["Type"]).then_some(latest)
    }

    fn play(&self, id: &str, from_start: bool) {
        let Some((item, choices)) = self.target(id) else { return };
        if item["Type"] != "Movie" && item["Type"] != "Episode" {
            self.ui().notice(&format!("{} plays films and episodes.", crate::APP.trim()));
            return;
        }
        let ticket = self.owner.cancel_start();
        if self.ui().current_panel() != 0 { return }
        self.ui().set_theme_music(None);
        if choices["storedSubtitle"].is_object() {
            // A prior run no longer owns this choice while a new Play waits.
            self.title.borrow_mut().stored = super::stored::Status::None;
        }
        let page = self.clone();
        let id = id.to_owned();
        // A press after Mark must use the settled position whichever response
        // arrives first. Unrelated episodes and newer visits are independent.
        let writes: Vec<_> = self.title.borrow().marks.iter()
            .filter(|(mark, _)| mark.includes(&id, item["SeriesId"].as_str()))
            .map(|(_, done)| done.clone()).collect();
        let audio = self.ui().watches().audio_status(&self.who, playback::audio::key(&item));
        let read = (writes.is_empty() && audio.is_none()).then(|| self.watch_for(&item));
        self.ui().spawn(async move {
            let read = if let Some(read) = read { read } else {
                for done in writes { done.wait().await; }
                if let Some(playback::audio::Status::Saving(done)) = audio {
                    // A retired write can settle as Changed. Only this
                    // press and the current viewer's lane decide the start.
                    match done.wait().await {
                        Ok(()) | Err(Error::Changed) => {}
                        Err(_) => return, // The live save already reports its refusal.
                    }
                }
                let Some(latest) = page.play_target(ticket, &id, &item, &choices) else { return };
                if page.ui().watches().audio_blocked(page.ui(), &page.who, &latest) { return }
                page.watch_for(&latest)
            };
            let answer = match &read {
                Ok(pending) => pending.wait().await,
                Err(error) => Err(error.clone()),
            };
            let Some(latest) = page.play_target(ticket, &id, &item, &choices) else { return };
            let watch = match answer {
                Ok(watch) => watch,
                Err(Error::Changed) => return,
                Err(error) => {
                    page.ui().notice(&error.text("Couldn't start playback."));
                    return;
                }
            };
            let Ok(pending) = read else { return };
            let cache = page.ui().watches();
            if !cache.current(&id, &pending) { return }
            if let Err(error) = cache.check_start_audio(&page.who, &latest, &pending) {
                page.ui().notice(&error.text("Couldn't start playback."));
                return;
            }
            if page.title.borrow().film.watch.as_ref() != Some(&watch) {
                // Immediate Play can reach Watch before the preview timer.
                page.preview(watch.clone());
            } else if page.check_stored(&watch) {
                // A new resolution cap can change Auto even on a cached Watch.
                page.draw();
            }
            let cap = page.ui().resolution();
            let selected = page.title.borrow().choices_for(Some(&watch), cap);
            if page.unavailable(&watch, &selected) { return }
            let start = if from_start { json!(0) } else {
                playback::title_start(&latest, Some(&watch), &selected, cap)["startPosition"].clone()
            };
            if selected["storedSubtitle"].is_object() {
                page.title.borrow_mut().stored = super::stored::Status::Started(page.visit);
            }
            page.ui().play_ready(&page.who, latest, start, selected, watch);
        });
    }

    fn trailer(&self, index: usize) {
        let trailers = trailers_of(&self.who, self.title.borrow().film.extras.as_ref());
        let Some(trailer) = trailers.get(index) else { return };
        self.owner.cancel_start();
        let id = text(&trailer["contentId"]);
        let key = text(&trailer["youtubeKey"]);
        if !id.is_empty() {
            let item = json!({"Id":id, "Name":trailer["title"], "Type":"Extra"});
            self.ui().play(&self.who, item, json!(0), json!({}));
        } else if !key.is_empty() {
            self.ui().youtube(key);
        }
    }

    fn change_list(&self, favorite: bool, on: bool) {
        let revision = {
            let mut title = self.title.borrow_mut();
            if favorite { title.like_revision += 1; } else { title.list_revision += 1; }
            title.set_member(favorite, on);
            title.revision(favorite)
        };
        let page = self.clone();
        self.ui().spawn(async move {
            let client = page.ui().client();
            let result = if favorite {
                titles::set_favorite(client, &page.who, &page.id, on).await
            } else {
                titles::set_watchlist(client, &page.who, &page.id, on).await
            };
            let Err(error) = result else { return };
            if error == Error::Changed || !page.current() || page.title.borrow().revision(favorite) != revision { return }
            page.title.borrow_mut().set_member(favorite, !on);
            let words = if favorite { "Couldn't change your favorites." } else { "Couldn't change your watchlist." };
            page.ui().notice(&error.refusal(words));
            if !favorite { page.draw(); }
        });
    }

    fn rail_menu(&self, id: &str, season: bool) {
        let title = self.title.borrow();
        let Some(show) = &title.show else { return };
        let Some(item) = show.episode(id) else { return };
        let lang = self.ui().language();
        if season {
            let Some(number) = item["ParentIndexNumber"].as_i64() else { return };
            let Some(row) = show.seasons.iter().find(|row| episodes::season_number(row) == number) else { return };
            let id = text(&row["Id"]).to_owned();
            let rows = show.rows(number);
            if id.is_empty() || rows.is_empty() { return }
            if rows.iter().any(|e| !e["UserData"]["Played"].is_boolean()) { return }
            let seen = rows.iter().all(episodes::is_watched);
            let page = self.clone();
            let label = if number == 0 { lang.caption(K::DetailSpecials, "Specials").to_owned() }
                else { lang.season(number as u64) };
            self.ui().panel(json!({"title":label,"lines":[{"label":lang.watched_action(seen)}]}), move |i| {
                if i != 0 || !page.current() { return }
                page.ui().close();
                page.mark(id.clone(), !seen);
            }, None);
            return
        }
        let item = item.clone();
        drop(title);
        let retry = self.ui().cards(&self.who).is_ok_and(|cards| cards.borrow().spoilers_unresolved());
        let revision = self.episode_actions(&item, None, retry);
        let Ok(caps) = self.ui().caps(&self.who) else { return };
        let page = self.clone();
        self.ui().spawn(async move {
            let client = page.ui().client();
            let id = text(&item["Id"]);
            let Ok(Value::Bool(listed)) = titles::is_in_watchlist(client, &page.who, &caps, id).await else { return };
            if !page.current() || page.ui().current_panel() != revision { return }
            let Ok(Value::Bool(liked)) = titles::is_favorite(client, &page.who, &caps, id).await else { return };
            if page.current() && page.ui().current_panel() == revision {
                page.episode_actions(&item, Some((listed, liked)), retry);
            }
        });
    }

    fn retry_spoilers(&self) {
        use crate::runtime::titles::cards::{EPISODE_SPOILERS, spoiler_values};
        let Ok(cards) = self.ui().cards(&self.who) else { return };
        let Some(revision) = cards.borrow_mut().begin_spoiler_retry() else { return };
        let page = self.clone();
        self.ui().spawn(async move {
            let reply = page.ui().effective(&page.who, &EPISODE_SPOILERS).await;
            if page.ui().client().check(&page.who).is_err() { return }
            let values = match reply {
                Ok(data) => spoiler_values(&data),
                Err(error) if error.answered(422) => Some((false, false)),
                Err(_) => None,
            };
            let redrawn = cards.borrow_mut().finish_spoiler_retry(revision, values);
            if redrawn && page.current() { page.draw(); }
        });
    }

    fn episode_actions(&self, item: &Value, membership: Option<(bool, bool)>, retry: bool) -> u64 {
        let lang = self.ui().language();
        let seen = item["UserData"]["Played"].as_bool();
        // A late membership reply may append choices but cannot turn Cancel
        // into a write while the viewer is pressing OK.
        let first = seen.map(|on| lang.watched_action(on)).unwrap_or_else(|| lang.caption(K::CommonCancel, "Cancel"));
        let mut lines = vec![json!({"label":first})];
        if retry {
            lines.push(json!({"label":lang.word(K::LugeBrowseRetrySpoilers)}));
        }
        if let Some((listed, liked)) = membership {
            lines.push(json!({"label":lang.watchlist_action(listed)}));
            lines.push(json!({"label":lang.favorite_action(liked)}));
        }
        let page = self.clone();
        let id = text(&item["Id"]).to_owned();
        self.ui().panel(json!({"action_menu":true,"title":item["Name"],"lines":lines}), move |i| {
            if !page.current() || page.title.borrow().show.as_ref().and_then(|s| s.episode(&id)).is_none() { return }
            page.ui().close();
            if i == 0 {
                if let Some(old) = seen { page.mark(id.clone(), !old); }
                return
            }
            if retry && i == 1 { page.retry_spoilers(); return }
            let i = i - usize::from(retry);
            let Some((listed, liked)) = membership else { return };
            let (page, id) = (page.clone(), id.clone());
            page.ui().clone().spawn(async move {
                if !page.current() { return }
                let client = page.ui().client();
                let result = match i {
                    1 => titles::set_watchlist(client, &page.who, &id, !listed).await,
                    2 => titles::set_favorite(client, &page.who, &id, !liked).await,
                    _ => return,
                };
                if let Err(error) = result {
                    if page.current() && error != Error::Changed { page.ui().notice(&error.refusal("Couldn't change this.")); }
                }
            });
        }, None)
    }

    pub(super) fn more(&self) {
        self.owner.cancel_pending();
        self.more_with(&Value::Null);
        self.discover_shuffle(self.ui().current_panel());
        let title = self.title.borrow();
        let item = &title.film.detail;
        if !matches!(text(&item["Type"]), "Movie" | "Series") || !item["NotInterested"].is_boolean()
            || title.not_interested_available { return }
        drop(title);
        let page = self.clone();
        self.ui().spawn(async move {
            if !page.current() { return }
            if titles::not_interested_available(page.ui().client(), &page.who).await != Ok(true) || !page.current() { return }
            page.title.borrow_mut().not_interested_available = true;
            let panel = page.title.borrow().more_panel.clone();
            if let Some(super::MorePanel { revision, cap, .. }) = panel.filter(|m| m.revision == page.ui().current_panel()) {
                page.more_with(&cap);
                if cap.is_null() && revision != page.ui().current_panel() {
                    page.discover_shuffle(page.ui().current_panel());
                }
            }
        });
    }

    pub(super) fn more_with(&self, cap: &Value) {
        let lang = self.ui().language();
        let mut lines = vec![];
        let mut actions = vec![];
        let title = self.title.borrow();
        let item = &title.film.detail;
        let name;
        if let Some(show) = &title.show {
            name = "More Actions".to_owned();
            lines.push(json!({"label":"Rate","more":true}));
            actions.push(Action::Rate);

            let mut mark = |id: &str, words: &str, watched: bool| {
                let state = if watched { "Unwatched" } else { "Watched" };
                lines.push(json!({"label":format!("Mark {words} {state}")}));
                actions.push(Action::Mark(id.into(), !watched));
            };
            if let Some(target) = show.on.as_deref().and_then(|id| show.episode(id)) {
                mark(text(&target["Id"]), "Episode", episodes::is_watched(target));
            }
            let all = show.all();
            if !all.is_empty() { mark(&self.id, "Series", all.iter().all(episodes::is_watched)); }
            if let Some(season) = show.seasons.iter().find(|row|
                !show.blank && Some(episodes::season_number(row)) == show.season) {
                let rows = show.rows(episodes::season_number(season));
                if !rows.is_empty() {
                    mark(text(&season["Id"]), &season_name(season), rows.iter().all(episodes::is_watched));
                }
            }
        } else {
            name = crate::runtime::library::cards::item_heading(item).into();
            let seen = episodes::is_watched(item);
            let label = lang.watched_action(seen);
            lines.push(json!({"label":label}));
            actions.push(Action::Mark(self.id.clone(), !seen));
            if item["Type"] == "Movie" {
                let rating = item["UserRating"].as_i64().filter(|n| *n != 0).map(stars).unwrap_or_default();
                lines.push(json!({"label":"Rate","more":true,"value":rating}));
                actions.push(Action::Rate);
            }
        }
        if title.show.is_some() || item["Type"] == "Movie" {
            lines.push(json!({"label":lang.caption(K::CollectionsTitle, "Collections"),"more":true}));
            actions.push(Action::Collections);
        }
        let selected = title.show.as_ref().and_then(|show| show.on.clone())
            .or_else(|| (item["Type"] == "Movie").then(|| self.id.clone()));
        if let Some(id) = selected.filter(|_| crate::runtime::rooms::offered(self.ui(), &self.who)) {
            lines.push(json!({"label":lang.caption(K::WatchPartyPickerWatchTogether, "Watch Together"),"more":true}));
            actions.push(Action::Together(id));
        }
        if let Some(show) = &title.show {
            // Keep the focused action at the same index as discovery finishes.
            for (label, step) in self.shuffle_rows(show, cap) {
                lines.push(json!({"label":label}));
                actions.push(Action::Shuffle(step));
            }
        }
        // A membership refresh may append choices, but must keep the original
        // parent and season under the focused line.
        let parent_link = title.more_panel.as_ref().filter(|m| m.revision == self.ui().current_panel())
            .map(|m| m.parent_link.clone()).unwrap_or_else(|| {
                if item["Type"] != "Episode" && item["Type"] != "Season" { return Value::Null }
                json!({
                    "Type":item["Type"], "Id":item["Id"], "LibraryId":item["LibraryId"],
                    "SeriesId":item["SeriesId"], "SeriesName":item["SeriesName"],
                    "IndexNumber":item["IndexNumber"], "ParentIndexNumber":item["ParentIndexNumber"]
                })
            });
        let link = &parent_link;
        let parent = |focus_season| Action::GoToParent { focus_season, item: link.clone() };
        if titles::parent_show(link).is_some() {
            lines.push(json!({"label":lang.caption(K::DetailGoToSeries, "Go to Series"),"more":true}));
            actions.push(parent(false));
            if let Some(n) = link["ParentIndexNumber"].as_u64().filter(|n| *n > 0) {
                lines.push(json!({"label":lang.season(n),"more":true}));
                actions.push(parent(true));
            }
        }
        if link["Type"] == "Season" {
            if link["SeriesId"].as_str().is_some_and(|id| !id.trim().is_empty() && id != self.id) {
                lines.push(json!({"label":lang.caption(K::DetailGoToSeries, "Go to Series"),"more":true}));
                actions.push(parent(true));
            }
        }
        if let Some(tag) = &title.translation {
            let language = crate::runtime::prefs::language::language_name(tag);
            lines.push(json!({"label":format!("Translate description to {language}")}));
            actions.push(Action::Translate);
        }
        if let Some(liked) = title.liked {
            lines.push(json!({"label":lang.favorite_action(liked)}));
            actions.push(Action::Favorite);
        }
        if title.not_interested_available && !title.not_interested_pending && matches!(text(&item["Type"]), "Movie" | "Series") {
            if let Some(on) = item["NotInterested"].as_bool() {
                let key = if on { K::LugeBrowseShowInRecommendations } else { K::LugeBrowseNotInterested };
                lines.push(json!({"label":lang.word(key)}));
                actions.push(Action::NotInterested(!on));
            }
        }
        // A movie actually named “More Actions” keeps its own title.
        let caption = title.show.as_ref().map(|_| lang.caption(K::DetailMoreTitle, &name));
        drop(title);
        let page = self.clone();
        let revision = self.ui().panel(json!({"title":name,"caption":caption,"lines":lines}), move |i| {
            if !page.current() { return }
            match actions.get(i) {
                Some(Action::Translate) => {
                    page.ui().close();
                    page.translate();
                }
                Some(Action::Shuffle(step)) => page.shuffle(step.clone()),
                Some(Action::GoToParent { item, focus_season }) => {
                    page.ui().close();
                    let mut link = item.clone();
                    let title = page.title.borrow();
                    let live = &title.film.detail;
                    if ["Type", "Id", "LibraryId", "SeriesId"].iter().all(|&key| live[key] == link[key])
                        && super::heading_text(&live["SeriesName"]).is_some() {
                        link["SeriesName"] = live["SeriesName"].clone();
                    }
                    drop(title);
                    page.owner.open_parent(&page.who, &link, *focus_season);
                }
                Some(Action::Together(id)) => if let Some((item, choices)) = page.target(id) {
                    let mix = page.title.borrow().room_mix();
                    crate::runtime::rooms::menu_with_mix(page.ui(), item, choices, mix);
                },
                Some(Action::Rate) => page.rate(),
                Some(Action::Collections) => page.collections(),
                Some(Action::Mark(id, on)) => {
                    page.ui().close();
                    page.mark(id.clone(), *on);
                }
                Some(Action::NotInterested(on)) => {
                    {
                        let mut title = page.title.borrow_mut();
                        if title.not_interested_pending || !title.not_interested_available
                            || title.film.detail["NotInterested"].as_bool() != Some(!*on) { return }
                        title.not_interested_pending = true;
                    }
                    page.ui().close();
                    let (page,on) = (page.clone(),*on);
                    page.ui().clone().spawn(async move {
                        let current = || page.current();
                        let result = titles::set_not_interested(page.ui().client(), &page.who, &page.id, on, &current).await;
                        page.title.borrow_mut().not_interested_pending = false;
                        if !page.current() { return }
                        match result {
                            Ok(()) => {
                                page.title.borrow_mut().film.detail["NotInterested"] = on.into();
                                page.owner.browse.outdate_home_rails(&page.who);
                            }
                            Err(Error::Changed) => {}
                            Err(error) => {
                                // A lost response might have applied the write. Wait
                                // for the next authoritative detail read to re-offer it.
                                page.title.borrow_mut().film.detail["NotInterested"] = Value::Null;
                                page.ui().notice(error.reason());
                            }
                        }
                    });
                }
                Some(Action::Favorite) => {
                    page.ui().close();
                    let Some(liked) = page.title.borrow().liked else { return };
                    page.change_list(true, !liked);
                }
                None => {}
            }
        }, None);
        self.title.borrow_mut().more_panel = Some(super::MorePanel { revision, cap: cap.clone(), parent_link });
    }

    // Capture the scope at the time of the pick. Focus and even the season
    // list can change while the server confirms the write.
    fn watch_mark(&self, id: &str, watched: bool) -> episodes::WatchMark {
        let title = self.title.borrow();
        let mut change = episodes::WatchMark::new(&title.film.detail, id, watched);
        if let Some(show) = &title.show {
            for season in &show.seasons {
                let whole = id == self.id || season["Id"] == id;
                if whole { change.include_season(text(&season["Id"])); }
                for episode in show.rows(episodes::season_number(season)) {
                    if !whole && episode["Id"] != id { continue }
                    change.ids.insert(text(&episode["Id"]).to_owned());
                    for part in super::list(&episode["SpannedEpisodes"]) {
                        change.ids.insert(text(&part["Id"]).to_owned());
                    }
                }
            }
        }
        // An empty ID means "invalidate everything" to Watches.
        change.ids.remove("");
        change
    }

    fn mark(&self, id: String, on: bool) {
        let change = Rc::new(self.watch_mark(&id, on));
        let press = self.ui().watch_press(&self.who, &change);
        let home = self.ui().prepare_home_mark(&self.who, &change);
        let done = Shared::default();
        self.title.borrow_mut().marks.push((change.clone(), done.clone()));
        let before = self.owner.play_revision.get();
        let page = self.clone();
        self.ui().spawn(async move {
            let client = page.ui().client();
            let answer = titles::set_watched(client, &page.who, &id, on).await;
            page.title.borrow_mut().marks.retain(|(_, pending)| !pending.same(&done));
            // Waking queues the waiter for the next turn of the core loop.
            done.finish(());
            if press.upgrade().is_none() || client.check(&page.who).is_err() { return }
            if let Err(error) = answer {
                if error != Error::Changed && page.current() {
                    let words = if page.kind == "film" { "Couldn't change this." }
                        else { "Couldn't change what's marked watched." };
                    page.ui().notice(&error.refusal(words));
                }
                return
            }
            // The cache belongs to the viewer even after leaving this page.
            page.ui().watches().invalidate_mark(&page.who, page.visit, &change);
            if !page.current() {
                // A popped level may return immediately. Only its original
                // Home snapshot can also accept this late confirmation.
                if page.title.borrow().visit != page.visit { return }
                page.title.borrow_mut().mark(&change);
                if let Some(apply) = home { apply(page.ui(), &change); }
                return
            }
            if page.ui().confirmed_watched(&page.who, &change).is_err() { return }
            // Re-entering the page cancels newer presses. Repaint in place
            // when the viewer has moved on while this write was in flight.
            if page.owner.play_revision.get() != before || !page.title.borrow().marks.is_empty() {
                page.title.borrow_mut().confirmed.push(change);
                page.draw();
            } else {
                page.ui().again();
            }
        });
    }

    fn rate(&self) {
        let now = self.title.borrow().film.detail["UserRating"].as_i64()
            .filter(|n| (1..=10).contains(n)).unwrap_or_default();
        let mut lines: Vec<_> = (1..=10).rev().map(|n|
            json!({"label":stars(n),"on":now == n,"round":true})).collect();
        if now != 0 { lines.push(json!({"label":"Remove my rating"})); }
        let count = lines.len();
        let at = if now == 0 { 2 } else { 10 - now };
        let (page, back) = (self.clone(), self.clone());
        self.ui().panel(json!({"title":"Rate this title","at":at,"lines":lines}), move |i| {
            if !page.current() || i >= count { return }
            page.ui().close();
            page.save_rating(10 - i);
        }, Some(Rc::new(move || { if back.current() { back.more(); } })));
    }

    fn save_rating(&self, rating: usize) {
        if std::mem::replace(&mut self.title.borrow_mut().rating_pending, true) { return }
        let page = self.clone();
        let ui = page.ui().clone();
        ui.spawn(async move {
            if !page.current() { return }
            let result = titles::set_user_rating(page.ui().client(), &page.who, &page.id, rating as f64).await;
            if !page.current() { return }
            page.title.borrow_mut().rating_pending = false;
            match result {
                Ok(_) => {
                    if let Some(fields) = page.title.borrow_mut().film.detail.as_object_mut() {
                        if rating == 0 { fields.remove("UserRating"); }
                        else { fields.insert("UserRating".into(), rating.into()); }
                    }
                    page.title.borrow_mut().rated = true;
                    page.draw();
                }
                Err(Error::Changed) => {}
                Err(error) => page.ui().notice(&error.refusal("Couldn't save your rating.")),
            }
        });
    }
}
