//! Title, person and credit projections. Viewer preferences are per runtime.
use super::{dates::{calendar_day, format_air_date}, episodes::range_end, list, strings, text};
use serde_json::{json, Value};
use time::Date;

pub(crate) const ADVISORY_AGE_KEY: &str = "catalog.show_advisory_age";

pub(crate) struct DisplayPrefs {
    pub(crate) advisory_age: bool,
    pub(crate) title_art: bool,
}

impl Default for DisplayPrefs {
    fn default() -> Self { Self { advisory_age: false, title_art: true } }
}

pub(crate) fn may_use_backdrop(item: &Value) -> bool {
    item["Type"] != "Episode" || item["BackdropIsEpisodeStill"] == false
}

// None lets the native player request art. An empty string explicitly suppresses it.
pub(crate) fn order_picture<'a>(item: &Value, preview: &'a Value) -> Option<&'a str> {
    let backdrop = text(&preview["backdrop"]);
    if !backdrop.is_empty() { Some(backdrop) } else if !may_use_backdrop(item) { Some("") } else { None }
}

pub(crate) fn facts_for(detail: Option<&Value>, mut extra: Vec<Value>) -> Vec<Value> {
    let Some(detail) = detail.filter(|d| !d.is_null()) else { return extra };
    let mut directors = vec![];
    let mut writers = vec![];
    for person in list(&detail["crew"]) {
        let name = text(&person["name"]);
        match text(&person["role"]).trim().to_ascii_lowercase().as_str() {
            "director" if directors.len() < 4 => directors.push(name),
            "writer" | "creator" | "screenplay" if writers.len() < 4 && !writers.contains(&name) => {
                writers.push(name);
            }
            _ => {}
        }
    }
    let names = |key: &str| strings(&detail[key]).take(4).collect::<Vec<_>>().join(", ");
    for (label, value) in [
        ("Status", text(&detail["showStatus"]).to_owned()),
        ("Director", directors.join(", ")),
        ("Writers", writers.join(", ")),
        ("Studios", names("studios")),
        ("Networks", names("networks")),
        ("Countries", names("countries")),
        ("Original language", text(&detail["originalLanguage"]).to_owned()),
    ] {
        extra.push(json!({"label":label, "value":value}));
    }
    extra
}

fn scores(item: &Value) -> Vec<Value> {
    [("IMDb", "ImdbRating"), ("TMDB", "TmdbRating")].into_iter().filter_map(|(name, key)| {
        let score = item[key].as_f64().filter(|&n| n > 0.0 && n <= 10.0)?;
        let display = format!("{:.1}", (score * 10.0).round() / 10.0);
        Some(json!({"name":name, "source":name.to_ascii_lowercase(), "display":display}))
    }).collect()
}

fn ratings(item: &Value) -> Value {
    if item["Ratings"].is_null() { Value::Array(scores(item)) } else { item["Ratings"].clone() }
}

pub(crate) fn home_rating(item: &Value) -> Option<Value> { scores(item).pop() }

pub(crate) fn is_tmdb(rating: &Value) -> bool {
    text(&rating["source"]).eq_ignore_ascii_case("tmdb")
}

pub(crate) fn runtime_text(minutes: Option<f64>) -> String {
    match minutes {
        Some(n) if n >= 60.0 => format!("{}h {}m", (n / 60.0).floor(), n % 60.0),
        Some(n) if n > 0.0 => format!("{n} min"),
        _ => String::new(),
    }
}

fn episode_date(item: &Value) -> String {
    let raw = item["AirDate"].as_str().unwrap_or_else(|| text(&item["ReleaseDate"])).trim();
    calendar_day(raw).map(format_air_date).unwrap_or_else(|| raw.to_owned())
}

fn coordinates(item: &Value, span: bool) -> Vec<String> {
    let mut parts = vec![];
    if let Some(n) = item["ParentIndexNumber"].as_i64() {
        parts.push(if n == 0 { "Specials".to_owned() } else { format!("Season {n}") });
    }
    if item["EpisodeLabels"] == "air_date" && calendar_day(text(&item["AirDate"])).is_some() {
        return parts;
    }
    let n = item["IndexNumber"].as_i64().unwrap_or(0);
    if let Some(last) = range_end(item).filter(|_| span) {
        parts.push(format!("Episodes {n}–{last}"));
    } else if n > 0 {
        parts.push(format!("Episode {n}"));
    }
    parts
}

pub(crate) fn title_facts(item: &Value, seasons: Option<i64>, name_type: bool) -> Value {
    let episode = item["Type"] == "Episode";
    let series = item["Type"] == "Series";
    let mut facts = vec![];
    if episode {
        facts.push(episode_date(item));
    } else if let Some(year) = item["ProductionYear"].as_i64().filter(|&n| n > 0) {
        facts.push(year.to_string());
    }
    if series {
        if let Some(n) = seasons.or_else(|| item["SeasonCount"].as_i64()).filter(|&n| n > 0) {
            facts.push(if n == 1 { "1 Season".into() } else { format!("{n} Seasons") });
        }
    } else {
        facts.push(runtime_text(item["RuntimeMinutes"].as_f64()));
    }
    facts.retain(|s| !s.is_empty());
    let mut sources = vec![];
    if episode {
        sources.push(coordinates(item, false).join(" · "));
    } else if name_type && (series || item["Type"] == "Movie") {
        sources.push(if series { "TV Show".into() } else { "Movie".into() });
    }
    sources.push(strings(&item["Genres"]).filter(|s| !s.trim().is_empty())
        .take(if episode { 1 } else { 2 }).collect::<Vec<_>>().join(", "));
    sources.retain(|s| !s.is_empty());
    json!({"facts":facts, "ratings":ratings(item), "sources":sources})
}

pub(crate) fn series_episode_facts(item: &Value) -> Value {
    let mut facts = vec![episode_date(item), runtime_text(item["RuntimeMinutes"].as_f64())];
    facts.retain(|s| !s.is_empty());
    let count = list(&item["SpannedEpisodes"]).len();
    if range_end(item).is_some() && count > 0 { facts.push(format!("{} episodes", count + 1)); }
    json!({"facts":facts, "ratings":ratings(item), "sources":coordinates(item, true), "keepSources":true})
}

pub(crate) fn series_credit(child: bool, cast: &[Value]) -> String {
    if child || cast.is_empty() { return String::new() }
    let names: Vec<_> = cast.iter().take(3).map(|p| text(&p["name"])).collect();
    format!("Starring {}", names.join(", "))
}

pub(crate) fn person_facts(person: &Value, today: Date) -> Vec<String> {
    let birth = text(&person["birthDate"]).trim();
    let death = text(&person["deathDate"]).trim();
    let born = calendar_day(birth);
    let died = calendar_day(death);
    let end = if death.is_empty() { Some(today) } else { died };
    let age = born.zip(end).map(|(start, end)| {
        let before = (end.month() as u8, end.day()) < (start.month() as u8, start.day());
        end.year() - start.year() - i32::from(before)
    }).filter(|&n| n >= 0);
    let mut facts = vec![];
    if !birth.is_empty() {
        let label = born.map(format_air_date).unwrap_or_else(|| birth.to_owned());
        facts.push(format!("Born {label}"));
    }
    if !death.is_empty() {
        let label = died.map(format_air_date).unwrap_or_else(|| death.to_owned());
        let suffix = age.map(|n| format!(" (age {n})")).unwrap_or_default();
        facts.push(format!("Died {label}{suffix}"));
    } else if let Some(n) = age {
        facts.push(if n == 1 { "1 year old".into() } else { format!("{n} years old") });
    }
    let place = text(&person["birthplace"]).trim();
    if !place.is_empty() { facts.push(place.to_owned()); }
    facts
}

pub(crate) fn count_filmography(items: &[Value]) -> Value {
    let count = |kind: &str| items.iter().filter(|v| v["Type"] == kind).count();
    json!({"movie":count("Movie"), "series":count("Series"), "all":items.len()})
}

pub(crate) fn filmography_controls(counts: &Value) -> Value {
    let all = counts["all"].as_u64().unwrap_or(0);
    let types: Vec<_> = ["movie", "series"].into_iter().filter(|&kind| {
        all > 6 && counts[kind].as_u64().is_some_and(|n| n > 0 && n < all)
    }).collect();
    json!({"sort":all > 6, "types":types})
}
