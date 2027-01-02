use super::{episodes::*, list, playback, series::{season_name, Show}, text, Page, Result, Session, Ui, Value};
use crate::runtime::{
    account::profile::{child_facts, child_trailers, childs_app},
    catalog::{browse::show_missing_episodes, dates::*, metadata::*},
    library::cards::{backdrop_url, image_url, item_heading, media_logo_url},
    prefs::labels::join,
    titles::cards::{left, minutes, rated, two, Cards},
};
use serde_json::json;
use time::{format_description::well_known::Rfc3339, Date, OffsetDateTime};

pub(crate) fn trailers_of(who: &Session, extras: Option<&Value>) -> Vec<Value> {
    let rows = extras.map(|v| list(&v["trailers"])).unwrap_or_default();
    if childs_app(who.fields()) { child_trailers(rows) } else { rows.to_vec() }
}

fn parts(facts: Value) -> Vec<Value> {
    let words = |v: &Value| json!({"text":v});
    list(&facts["facts"]).iter().map(words)
        .chain(list(&facts["ratings"]).iter().map(rated))
        .chain(list(&facts["sources"]).iter().map(words)).collect()
}

fn directed(extras: &Value) -> String {
    let names = list(&extras["crew"]).iter()
        .filter(|person| text(&person["role"]).trim().eq_ignore_ascii_case("director"))
        .map(|person| text(&person["name"])).filter(|name| !name.is_empty()).take(2)
        .collect::<Vec<_>>().join(", ");
    if names.is_empty() { names } else { format!("Directed by {names}") }
}

impl Page {
    pub(super) fn toggle_gap(&self, key: &str) {
        if !self.current() || !self.payload().is_ok_and(|data| {
            list(&data["series"]["seasons"]).iter().any(|season| {
                list(&season["episodes"]).iter().any(|episode| episode["gap_run"] == key)
            })
        }) { return }
        {
            let mut title = self.title.borrow_mut();
            let Some(show) = &mut title.show else { return };
            if !show.expanded_gaps.remove(key) { show.expanded_gaps.insert(key.into()); }
        }
        self.draw();
    }

    pub(super) fn draw(&self) {
        if !self.current() { return }
        let fractions = self.title.borrow().show.as_ref().is_some_and(|show|
            show.seasons.iter().any(|s| s["Availability"].is_string()));
        if let Ok(cards) = self.ui().cards(&self.who) {
            let mut cards = cards.borrow_mut();
            cards.begin_badge_page(self.visit);
            if fractions { cards.want_season_badges(self.visit); }
        }
        if let Ok(data) = self.payload() { self.ui().page(self.kind, &self.id, data); }
        // The payload can also have related or franchise posters without seasons.
        {
            let page = self.clone();
            self.ui().read_card_badges(&self.who, false, move |enabled| {
                if enabled && page.current() { page.draw(); }
            });
        }
    }

    fn payload(&self) -> Result<Value> {
        let cards = self.ui().cards(&self.who)?;
        let title = self.title.borrow();
        let film = &title.film;
        let item = cards.borrow().for_display(&film.detail);
        let movie = item["Type"] == "Movie";
        let series = title.show.is_some();
        let extras = film.extras.as_ref().unwrap_or(&Value::Null);
        let cast = list(&extras["cast"]);
        let people: Vec<_> = cast.iter().map(|p| json!({
            "id":text(&p["personId"]), "name":text(&p["name"]), "role":text(&p["role"]), "photo":text(&p["photoUrl"])
        })).collect();
        let trailers: Vec<_> = trailers_of(&self.who, film.extras.as_ref()).iter().map(|t| json!({
            "title":text(&t["title"]), "image":text(&t["thumbnail"]), "length":minutes(t["durationSeconds"].as_f64())
        })).collect();
        let mut similar = Value::Null;
        if !film.similar.is_empty() {
            let name = if series { "Recommended Series" } else if movie { "Related Movies" } else { "Related" };
            similar = cards.borrow_mut().row(&json!({"id":"similar","title":name,"items":film.similar}), false)?;
        }
        let franchise = if let Some(set) = &title.franchise {
            set.row(&mut cards.borrow_mut(), &self.id)?
        } else { Value::Null };
        let selected = title.choices_for(film.watch.as_ref(), self.ui().resolution());
        let mut choices = Vec::new();
        if series || movie || item["Type"] == "Episode" {
            let said = film.watch.as_ref().map(|watch| {
                let mut summary = self.owner.choice_summary(&self.who, watch, &selected);
                let key = playback::audio::key(&film.detail);
                if let Some(label) = self.ui().watches().audio_label(&self.who, key) {
                    summary["audio"] = label.into();
                }
                summary
            }).unwrap_or_default();
            for key in ["version", "audio", "subtitles"] {
                choices.push(json!([key.to_uppercase(), text(&said[key])]));
            }
        }
        let child = series && childs_app(self.who.fields());
        let facts: Vec<_> = facts_for(film.extras.as_ref(), vec![]).iter()
            .filter(|f| !child && !text(&f["value"]).is_empty())
            .map(|f| json!([text(&f["label"]).to_uppercase(), f["value"]])).collect();
        let rating = if movie || series { item["UserRating"].as_f64().unwrap_or_default() } else { -1.0 };
        let mut data = json!({
            "id":self.id, "title":item_heading(&item), "chip":text(&item["ContentRating"]).trim(),
            "logo":media_logo_url(&self.who, &item, cards.borrow().display.title_art),
            "backdrop":backdrop_url(&self.who, &item), "overview":text(&item["Overview"]),
            "rating":rating, "choices":choices, "listed":film.listed, "options":film.watch.is_some(),
            "franchise":franchise, "box_pending":title.box_pending,
            "cast":people, "trailers":trailers, "similar":similar, "facts":facts,
            "tagline":"", "resume":false, "left":null
        });
        if let Some(show) = &title.show {
            let count = item["SeasonCount"].as_i64().unwrap_or_else(||
                show.seasons.iter().filter(|s| season_number(s) > 0).count() as i64);
            let cards = cards.borrow();
            let ui = self.ui();
            let today = local_date(ui, (ui.now() / 1000) as i64).map(|d| d.to_string()).unwrap_or_default();
            let lines = Seasons {
                ui, who: &self.who, cards: &cards, show, child, count, today: &today, detail: &item,
                missing: show_missing_episodes(&ui.saved().store.borrow()),
                start: film.watch.as_ref().and_then(|watch| {
                    let focused = show.episode(show.on.as_deref()?)?;
                    Some(playback::title_start(focused, Some(watch), &selected, ui.resolution()))
                }),
            };
            let all = show.all();
            data["parts"] = lines.parts(&item, true);
            data["credit"] = join(&[&lines.next(&all), &series_credit(child, cast)]).into();
            data["series"] = json!({
                "started":series_started(&all), "focus_episode":show.focus_episode, "seasons_failed":show.seasons_failed,
                "season":show.seasons.iter().position(|s| Some(season_number(s)) == show.season).unwrap_or_default(),
                "seasons":show.seasons.iter().map(|s| lines.season(s)).collect::<Vec<_>>()
            });
        } else {
            let start = playback::title_start(&item, film.watch.as_ref(), &selected, self.ui().resolution());
            data["parts"] = parts(title_facts(&item, None, false)).into();
            data["credit"] = directed(extras).into();
            data["tagline"] = text(&extras["tagline"]).into();
            if start["canResume"] == true {
                data["resume"] = true.into();
                data["left"] = left(self.ui().language(), start["position"].as_f64().unwrap_or_default(),
                    start["duration"].as_f64().unwrap_or_default(), false);
            }
        }
        Ok(data)
    }
}

fn local_date(ui: &Ui, seconds: i64) -> Option<Date> {
    let minutes = ui.zone_offset(None, seconds).unwrap_or_default();
    OffsetDateTime::from_unix_timestamp(seconds + i64::from(minutes) * 60).ok().map(|t| t.date())
}

fn aired(ui: &Ui, episode: &Value) -> String {
    let raw = episode["AirDate"].as_str().unwrap_or_else(|| text(&episode["ReleaseDate"]));
    let day = if let Ok(time) = OffsetDateTime::parse(raw, &Rfc3339) {
        local_date(ui, time.unix_timestamp())
    } else {
        calendar_day(raw)
    };
    day.map(format_air_date).unwrap_or_default()
}

fn caption(item: &Value, play: bool) -> String {
    let season = item["ParentIndexNumber"].as_i64().unwrap_or_default();
    let number = item["IndexNumber"].as_i64().unwrap_or_default();
    let tag = if play { format!("S{season}:E{number}{}", range_suffix(item, 0)) }
        else { format!("S{}E{}{}", two(season), two(number), range_suffix(item, 2)) };
    if !play {
        let name = item_heading(item);
        if item["EpisodeLabels"] != "air_date" { return format!("{tag} · {name}") }
        let name = name.trim();
        if !name.is_empty() && name != "Untitled" { return name.into() }
    }
    episode_label(text(&item["EpisodeLabels"]), text(&item["AirDate"]), &tag)
}

fn length(minutes: &Value) -> String {
    match minutes.as_f64() {
        Some(n) if n >= 60.0 && n % 60.0 == 0.0 => format!("{}h", n / 60.0),
        other => runtime_text(other),
    }
}

struct Seasons<'a> {
    ui: &'a Ui,
    who: &'a Session,
    cards: &'a Cards,
    show: &'a Show,
    detail: &'a Value,
    child: bool,
    count: i64,
    today: &'a str,
    missing: bool,
    start: Option<Value>,
}

impl Seasons<'_> {
    fn next(&self, all: &[Value]) -> String {
        if self.child { return String::new() }
        let last = all.iter().filter_map(|row| row["ParentIndexNumber"].as_i64()).max().unwrap_or(0);
        let gaps: Vec<_> = airing_seasons(&self.show.seasons, last).iter()
            .filter_map(|s| self.show.away.get(&season_number(s))).flatten().cloned().collect();
        let day = next_airing_day(self.detail, &gaps, self.today, &|z, t| self.ui.zone_offset(z, t));
        next_episode_text(day.as_deref().unwrap_or_default(), self.today)
    }

    fn parts(&self, item: &Value, own: bool) -> Value {
        parts(if self.child { child_facts(item, self.count.try_into().ok()) }
            else if own { title_facts(item, Some(self.count), false) }
            else { series_episode_facts(item) }).into()
    }

    fn season(&self, season: &Value) -> Value {
        let number = season_number(season);
        let rows = self.show.rows(number);
        let offered = self.show.offered_in(season);
        let away: Vec<_> = self.show.away.get(&number).into_iter().flatten()
            .map(|row| on_viewers_day(row, self.detail, &|z, t| self.ui.zone_offset(z, t))).collect();
        let rail = season_rail(rows, &away, self.today, &self.show.expanded_gaps, self.missing);
        let at = rail.iter().position(|entry| entry["type"] == "episode"
            && offered.is_some_and(|item| item["Id"] == entry["episode"]["Id"])).unwrap_or_default();
        let episodes: Vec<_> = rail.iter().map(|entry| {
            if entry["type"] == "episode" { self.episode(season, &entry["episode"]) }
            else { self.gap(season, entry) }
        }).collect();
        let mut label = season_name(season);
        if let Some(fraction) = self.cards.season_fraction(season) {
            label.push_str(&format!(" · {fraction}"));
        }
        json!({"label":label, "at":at, "episodes":episodes})
    }

    fn image(&self, season: &Value, visible: &Value) -> String {
        [visible, season, self.detail].into_iter().map(|item| image_url(self.who, item))
            .find(|url| !url.is_empty()).unwrap_or_default()
    }

    fn gap(&self, season: &Value, entry: &Value) -> Value {
        let run = list(&entry["run"]);
        let first = run.first().unwrap_or(&entry["gap"]);
        let item = self.cards.for_display(&first["episode"]);
        let lang = self.ui.language();
        let missing = lang.word(crate::localize::Key::LugeBrowseMissingTag);
        let (title, meta, badge) = if let Some(last) = run.last() {
            let start = item["IndexNumber"].as_i64().unwrap_or_default();
            let end = last["episode"]["IndexNumber"].as_i64().unwrap_or_default();
            let label = if entry["type"] == "fold" {
                lang.caption(crate::localize::Key::LugeBrowseCollapseGap, "Collapse")
            } else {
                lang.caption(crate::localize::Key::LugeBrowseExpandGap, "Expand")
            };
            (lang.missing_episodes(run.len() as u64), format!("E{start}–E{end} · {label}"), missing)
        } else if first["kind"] == "upcoming" {
            let day = aired(self.ui, &item);
            use crate::localize::Key;
            let upcoming = lang.word(Key::DetailUpcomingTag);
            let line = if day.is_empty() { upcoming.into() }
                else { lang.word(Key::LugeBrowseAirsDate).replacen("{date}", &day, 1) };
            (caption(&item, false), line, upcoming)
        } else {
            (caption(&item, false), missing.into(), missing)
        };
        let request = ((!run.is_empty() || first["kind"] != "upcoming") && !self.child && season_number(season) > 0)
            .then(|| season["Id"].as_str()).flatten();
        let gap_run = (!run.is_empty()).then(|| format!("gap-run:{}", text(&first["episode"]["Id"])));
        json!({"id":"", "request_season":request, "gap_run":gap_run, "gap_tail":entry["atEnd"] == true,
            "title":title, "meta":meta, "image":self.image(season, &item), "progress":0,
            "watched":false, "badge":badge, "parts":[], "overview":"", "left":null, "play":"", "resume":false})
    }

    fn episode(&self, season: &Value, raw: &Value) -> Value {
        let episode = self.cards.for_display(raw);
        // Only the focused episode owns this Watch. Its duration may span
        // several files, and a fresh zero overrides old catalogue progress.
        let (at, duration) = match &self.start {
            Some(start) if self.show.on.as_deref() == raw["Id"].as_str() =>
                (start["startPosition"].as_f64().unwrap_or_default(), start["duration"].as_f64().unwrap_or_default()),
            _ => (resume_position(&episode), episode["RunTimeTicks"].as_f64().unwrap_or_default() / 1e7),
        };
        let play = if at > 0.0 { "Resume" } else { "Play" };
        let mut spans = Vec::new();
        if let (Some(first), Some(end)) = (episode["IndexNumber"].as_u64(),episode["IndexNumberEnd"].as_u64()) {
            if end > first && !text(&episode["Id"]).is_empty() {
                spans.push(json!({"id":episode["Id"],"number":first,
                    "overview":join(&[text(&episode["Name"]),text(&episode["Overview"])])}));
                for part in list(&episode["SpannedEpisodes"]) {
                    let Some(number) = part["IndexNumber"].as_u64().filter(|n| first < *n && *n <= end) else { continue };
                    let id = text(&part["Id"]);
                    if id.trim().is_empty() || spans.iter().any(|entry| entry["id"] == id || entry["number"] == number) { continue }
                    spans.push(json!({"id":id,"number":number,"overview":join(&[text(&part["Name"]),text(&part["Overview"])])}));
                    if spans.len() == 8 { break }
                }
            }
        }
        if spans.len() < 2 { spans.clear(); }
        spans.sort_by_key(|part| part["number"].as_u64().unwrap_or_default());
        json!({
            "id":episode["Id"], "title":caption(&episode, false),
            "meta":join(&[&aired(self.ui, &episode), &length(&episode["RuntimeMinutes"])]),
            "image":self.image(season, &episode),
            "progress":episode["UserData"]["PlayedPercentage"].as_f64().unwrap_or_default() / 100.0,
            "watched":is_watched(&episode), "badge":"", "parts":self.parts(&episode, false), "spans":spans,
            "overview":join(&[text(&episode["Name"]), text(&episode["Overview"])]),
            "left":left(self.ui.language(), at, duration, false),
            "play":format!("{play} {}", caption(&episode, true)), "resume":at > 0.0
        })
    }
}
