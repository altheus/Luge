//! Home, grid and title card projections. Keep the source card available
//! for navigation. Only the displayed copy is filtered for spoilers.
use super::{server_image_url, Client, Result, Session};
use crate::runtime::catalog::{
    dates::episode_label,
    episodes::{is_resumable, range_suffix, remaining_label, WatchMark},
    metadata::{home_rating, is_tmdb, DisplayPrefs},
};
use serde_json::{json, Value};
use std::{cell::Cell, collections::HashMap, rc::Rc};
use crate::localize::{Key, Language};
use crate::runtime::library::cards::{heading_text, item_heading};

fn text(value: &Value) -> &str { value.as_str().unwrap_or_default() }

fn string(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Number(n) if n.is_f64() => n.as_f64().unwrap().to_string(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

fn joined(first: &str, second: &str, fallback: &str) -> String {
    match (first.is_empty(), second.is_empty()) {
        (true, true) => fallback.into(),
        (false, true) => first.into(),
        (true, false) => second.into(),
        (false, false) => format!("{first} · {second}"),
    }
}

pub(crate) fn two(n: i64) -> String { format!("{n:02}") }

fn quantity(count: &Value, noun: &str) -> String {
    let plural = if count.as_f64() == Some(1.0) { "" } else { "s" };
    format!("{} {noun}{plural}", string(count))
}

fn coordinates(item: &Value, hero: bool) -> String {
    let tag = |prefix: &str, value: &Value| {
        if value.is_null() { return String::new() }
        format!("{prefix}{:0>2}", string(value))
    };
    let season = tag("S", &item["ParentIndexNumber"]);
    let number = tag("E", &item["IndexNumber"]);
    let fallback = if hero {
        format!("{season} · {number}")
    } else {
        let (start, end) = (&item["IndexNumber"], &item["IndexNumberEnd"]);
        let suffix = if start.is_f64() || end.is_f64() {
            // JSON 3.0 has the same episode label as 3.
            match (start.as_f64(), end.as_f64()) {
                (Some(a), Some(b)) if a < b => tag("–E", end),
                _ => String::new(),
            }
        } else { range_suffix(item, 2) };
        format!("{season}{number}{suffix}")
    };
    episode_label(text(&item["EpisodeLabels"]), text(&item["AirDate"]), &fallback)
}

fn year(item: &Value) -> String {
    let value = &item["ProductionYear"];
    if value.as_f64() == Some(0.0) { String::new() } else { string(value) }
}

pub(crate) fn meta(language: Language, item: &Value, narrow: bool) -> String {
    let caption = text(&item["CardCaption"]);
    if !caption.is_empty() { return caption.into() }
    if item["CollectionCard"].is_object() {
        return quantity(&item["CollectionCard"]["itemCount"], "title");
    }
    if item["BoxSet"].is_object() {
        return format!("Box Set · {}", quantity(&item["BoxSet"]["movieCount"], "film"));
    }
    let kind = text(&item["Type"]);
    // Only the protocol type is ours. Preserve every supplied caption and title.
    let kind = match kind {
        "Movie" => language.word(Key::DetailTypeMovie),
        "Series" => language.word(Key::DetailTypeSeries),
        "Season" => language.word(Key::DetailTypeSeason),
        "Episode" => {
            let label = coordinates(item, false);
            let series = heading_text(&item["SeriesName"]).unwrap_or_default();
            let series = if series.trim() == text(&item["Name"]).trim() { "" } else { series };
            let fallback = language.word(Key::DetailTypeEpisode);
            return if narrow { joined(&label, series, fallback) } else { joined(series, &label, fallback) }
        }
        other => other,
    };
    joined(kind, &year(item), "Media")
}

pub(crate) fn rated(rating: &Value) -> Value {
    if is_tmdb(rating) { json!({"text":rating["display"],"tmdb":true}) }
    else { json!({"text":rating["display"],"mark":rating["name"]}) }
}

pub(crate) fn left(language: Language, position: f64, duration: f64, played: bool) -> Value {
    if played || !is_resumable(position, duration) { return Value::Null }
    json!({"part":(position / duration).min(1.0), "text":remaining_label(language, duration - position)})
}

pub(crate) fn leads(item: &Value) -> Value {
    let id = text(&item["Id"]);
    let name = text(&item["Name"]);
    if id.starts_with("request:") { return json!(["request", id]) }
    let collection = &item["CollectionCard"];
    if collection.is_object() {
        let kind = if collection["source"] == "library" { "library_collection" } else { "user_collection" };
        return json!(["grid", format!("collection:{kind}:{}:{id}:{name}", string(&collection["libraryId"]))]);
    }
    let set = &item["BoxSet"];
    if set.is_object() {
        return json!(["grid", format!("boxset:{}:{}:{name}", string(&set["libraryId"]), string(&set["id"]))]);
    }
    let page = if item["Type"] == "Series" { "series" } else { "film" };
    json!([page, id])
}

/// JS slices UTF-16 code units. A split surrogate cannot appear in a
/// Rust string, so use the Unicode replacement character at that boundary.
pub(crate) fn cut(text: &str, count: isize) -> String {
    let units: Vec<_> = text.encode_utf16().collect();
    let end = if count < 0 { units.len().saturating_sub(count.unsigned_abs()) }
        else { units.len().min(count as usize) };
    String::from_utf16_lossy(&units[..end])
}

pub(crate) fn minutes(seconds: Option<f64>) -> String {
    let Some(seconds) = seconds.filter(|s| *s > 0.0 && s.is_finite()) else { return String::new() };
    let all = (seconds / 60.0).round() as u64;
    if all >= 60 { format!("{}h {}m", all / 60, all % 60) } else { format!("{}m", all.max(1)) }
}

// Only the catalog's overlay summary reaches this projection. Never infer
// quality from the title, playback preferences or the size of the artwork.
fn resolution_badge(value: &Value) -> Option<&'static str> {
    let value = value.as_str()?.trim();
    if value.eq_ignore_ascii_case("2160p") || value.eq_ignore_ascii_case("UHD") { return Some("4K") }
    if value.eq_ignore_ascii_case("4320p") { return Some("8K") }
    ["8K", "4K", "1440p", "1080p", "1080i", "720p", "576p", "480p", "SD", "HD"]
        .into_iter().find(|label| value.eq_ignore_ascii_case(label))
}

mod badges;
mod overlays;
#[cfg(test)]
mod badge_tests;

pub(crate) const EPISODE_SPOILERS: [&str; 2] = [
    "catalog.hide_unwatched_episode_images",
    "catalog.hide_unwatched_episode_overviews",
];

pub(crate) fn spoiler_values(values: &Value) -> Option<(bool, bool)> {
    let [images, descriptions] = EPISODE_SPOILERS;
    Some((values[images]["value"].as_bool()?, values[descriptions]["value"].as_bool()?))
}

pub(crate) struct Cards {
    client: Client,
    who: Session,
    // The preference may arrive after the card cache. Keep only the language, not the UI.
    language: Rc<Cell<Option<Language>>>,
    items: HashMap<(String, Option<String>), Value>,
    latest: HashMap<String, Option<String>>,
    pub(crate) display: DisplayPrefs,
    pub(crate) poster_size: crate::view::PosterSize,
    badges: badges::Badges,
    hide_images: bool,
    hide_descriptions: bool,
    spoiler_revision: u64,
    spoilers_resolved: bool,
    spoilers_reading: bool,
}

impl Cards {
    /// Construct anew on each viewer change, including the start of a loan.
    #[cfg(test)]
    pub(crate) fn new(client: &Client, who: &Session) -> Self {
        Self::for_viewer(client, who, Rc::default())
    }

    pub(crate) fn for_viewer(client: &Client, who: &Session, language: Rc<Cell<Option<Language>>>) -> Self {
        Self {
            client: client.clone(), who: who.clone(), language,
            items: HashMap::new(), latest: HashMap::new(), display: DisplayPrefs::default(),
            poster_size: if who.fields()["profileIsChild"] == true { crate::view::PosterSize::Large } else { Default::default() },
            badges: badges::Badges::default(),
            hide_images: true, hide_descriptions: true,
            spoiler_revision: 0, spoilers_resolved: false, spoilers_reading: false,
        }
    }

    pub(crate) fn protect_episodes(&mut self, images: bool, descriptions: bool) -> bool {
        self.spoiler_revision += 1;
        self.spoilers_resolved = true;
        self.spoilers_reading = false;
        let changed = self.hide_images != images || self.hide_descriptions != descriptions;
        self.hide_images = images;
        self.hide_descriptions = descriptions;
        changed
    }

    pub(crate) fn spoiler_revision(&self) -> u64 { self.spoiler_revision }

    pub(crate) fn spoilers_unresolved(&self) -> bool { !self.spoilers_resolved }

    pub(crate) fn begin_spoiler_retry(&mut self) -> Option<u64> {
        if self.spoilers_resolved || self.spoilers_reading { return None }
        self.spoilers_reading = true;
        self.spoiler_revision += 1;
        Some(self.spoiler_revision)
    }

    pub(crate) fn finish_spoiler_retry(&mut self, revision: u64, values: Option<(bool, bool)>) -> bool {
        if self.spoiler_revision != revision { return false }
        self.spoilers_reading = false;
        values.is_some_and(|(images, descriptions)| self.protect_episodes(images, descriptions))
    }

    pub(crate) fn mark(&mut self, mark: &WatchMark) {
        for item in self.items.values_mut() { mark.apply(item); }
    }

    /// Scoped lookup keeps an unscoped Search card distinct from a library copy.
    pub(crate) fn item(&self, id: &str, library: Option<&str>) -> Result<Option<&Value>> {
        self.client.check(&self.who)?;
        Ok(self.items.get(&(id.into(), library.map(str::to_owned))))
    }

    /// Compatibility with item-only navigation from the just-rendered page.
    pub(crate) fn latest(&self, id: &str) -> Result<Option<&Value>> {
        self.item(id, self.latest.get(id).and_then(Option::as_deref))
    }

    pub(crate) fn for_display(&self, item: &Value) -> Value {
        if item["Type"] != "Episode" || item["UserData"]["Played"] == true ||
            item["UserData"]["PlaybackPositionTicks"].as_f64().is_some_and(|s| s > 0.0) {
            return item.clone();
        }
        let mut shown = item.clone();
        let fields = shown.as_object_mut().unwrap();
        if self.hide_descriptions {
            fields.remove("Overview");
            if let Some(parts) = fields.get_mut("SpannedEpisodes").and_then(Value::as_array_mut) {
                for part in parts {
                    if let Some(part) = part.as_object_mut() { part.remove("Overview"); }
                }
            }
        }
        if self.hide_images && item["PosterIsEpisodeStill"] != false {
            fields.remove("PosterUrl");
            fields.remove("PosterThumbhash");
        }
        if self.hide_images && item["BackdropIsEpisodeStill"] != false {
            fields.remove("BackdropUrl");
            fields.remove("BackdropThumbhash");
        }
        // A wide preview can be an episode still even when the hero uses
        // series art. Older cards without this flag fall back to safe art.
        if self.hide_images && item["CardBackdropIsEpisodeStill"] != false {
            fields.remove("CardBackdropUrl");
        }
        shown
    }

    fn image(&self, item: &Value, names: &[&str]) -> String {
        let path = names.iter().map(|&name| text(&item[name])).find(|s| !s.is_empty()).unwrap_or_default();
        server_image_url(&self.who, path)
    }

    fn language(&self) -> Language {
        self.language.get().unwrap_or_else(crate::localize::device)
    }

    fn visible_hero(&self, item: &Value) -> Value {
        let episode = text(&item["Type"]).eq_ignore_ascii_case("episode");
        let name = item_heading(item);
        let mut parts = Vec::new();
        let title = if episode {
            if !item["ParentIndexNumber"].is_null() && !item["IndexNumber"].is_null() {
                parts.push(json!({"text":coordinates(item, true)}));
            }
            let title = heading_text(&item["SeriesName"]).unwrap_or(name);
            if name.trim() != title.trim() { parts.push(json!({"text":name})); }
            title
        } else {
            let year = year(item);
            if !year.is_empty() { parts.push(json!({"text":year})); }
            if let Some(n) = item["RuntimeMinutes"].as_f64().filter(|n| *n > 0.0) {
                parts.push(json!({"text":format!("{}h {}m", (n / 60.0).floor(), n % 60.0)}));
            }
            if let Some(rating) = home_rating(item) { parts.push(rated(&rating)); }
            if let Some(genre) = item["Genres"].as_array().into_iter().flatten()
                .filter_map(Value::as_str).find(|s| !s.trim().is_empty()) {
                parts.push(json!({"text":genre}));
            }
            name
        };
        let logo = if self.display.title_art { self.image(item, &["LogoUrl"]) } else { String::new() };
        let data = &item["UserData"];
        let seconds = |value: &Value| value.as_f64().unwrap_or_default() / 10_000_000.0;
        json!({
            "title":title, "logo":logo, "chip":text(&item["ContentRating"]).to_uppercase(),
            "parts":parts, "overview":text(&item["Overview"]), "backdrop":self.image(item, &["BackdropUrl"]),
            "left":left(self.language(), seconds(&data["PlaybackPositionTicks"]), seconds(&item["RunTimeTicks"]), data["Played"] == true)
        })
    }

    pub(crate) fn hero(&self, item: &Value) -> Result<Value> {
        self.client.check(&self.who)?;
        Ok(self.visible_hero(&self.for_display(item)))
    }

    fn project(&mut self, item: &Value, wide: bool, with_hero: bool) -> Value {
        // Use the same label in the card, its destination and the Home backdrop.
        let id = text(&item["Id"]);
        let library = item["LibraryId"].as_str().map(str::to_owned);
        self.latest.insert(id.into(), library.clone());
        let key = (id.into(), library);
        let mut stored = item.clone();
        if let Some(prior) = self.items.get(&key) {
            crate::runtime::library::cards::preserve_names(&mut stored, prior);
        }
        if stored.is_object() && heading_text(&stored["Name"]).is_none() {
            stored["Name"] = item_heading(item).into();
            stored["NameMissing"] = true.into();
        }
        let item = &stored;
        let title = matches!(text(&item["Type"]), "Movie" | "Series" | "Episode")
            && !item["CollectionCard"].is_object() && !item["BoxSet"].is_object() && !id.starts_with("request:");
        let visible = self.for_display(item);
        let image = if wide { self.image(&visible, &["CardBackdropUrl", "BackdropUrl", "PosterUrl"]) }
            else if item["Type"] == "Episode" && !text(&item["EpisodePosterUrl"]).is_empty() {
                self.image(item, &["EpisodePosterUrl"])
            } else { self.image(&visible, &["PosterUrl"]) };
        let progress = item["UserData"]["PlayedPercentage"].as_f64().unwrap_or_default() / 100.0;
        let hold = title.then(|| json!({"name":"titleMenu","args":[id]}));
        let hero = with_hero.then(|| self.visible_hero(&visible));
        let mut card = json!({
            "id":id, "open":leads(item), "hold":hold, "title":item["Name"], "meta":meta(self.language(), item, !wide),
            "image":image, "progress":progress, "watched":item["UserData"]["Played"] == true, "hero":hero
        });
        if title || item["Type"] == "Season" {
            if let Some(library) = item["LibraryId"].as_str() { card["library"] = library.into(); }
        }
        if title {
            if super::parent_show(item).is_some() {
                card["episode"] = true.into();
            } else if !with_hero && self.display.title_art {
                let logo = self.image(&visible, &["LogoUrl"]);
                if !logo.is_empty() { card["logo"] = logo.into(); }
            }
        }
        if title || item["Type"] == "Season" || id.starts_with("request:") {
            let language = self.language();
            if let Some(badges) = self.badges.project(item, wide, language) { card["mediaBadge"] = badges; }
        }
        self.items.insert(key, stored);
        card
    }

    pub(crate) fn card(&mut self, item: &Value, wide: bool, with_hero: bool) -> Result<Value> {
        self.client.check(&self.who)?;
        Ok(self.project(item, wide, with_hero))
    }

    pub(crate) fn row(&mut self, rail: &Value, with_hero: bool) -> Result<Value> {
        self.client.check(&self.who)?;
        let title = text(&rail["title"]);
        let watching = title.to_lowercase().contains("continue watching");
        let featured = rail["featured"] == true;
        let wide = featured || watching;
        let items = rail["items"].as_array().ok_or_else(super::Error::invalid)?;
        let sets = items.iter().any(|item| item["CollectionCard"].is_object());
        let section = text(&rail["sectionId"]);
        let explore = if with_hero && !section.is_empty() && !featured && !items.is_empty() && !sets {
            json!(["grid",format!("section:{}:{section}:{}:{title}", string(&rail["libraryId"]), string(&rail["cardLibraryId"]))])
        } else { Value::Null };
        let limit = if with_hero && !sets { 20 } else { items.len() };
        let cards: Vec<_> = items.iter().filter(|item| !watching || item["UserData"]["Played"] != true)
            .take(limit).map(|item| self.project(item, wide, with_hero)).collect();
        Ok(json!({"id":rail["id"], "title":title, "wide":wide, "explore":explore, "cards":cards}))
    }
}
