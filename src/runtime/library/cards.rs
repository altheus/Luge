//! Silo CatalogItem, WatchRollup and Episode projections. Typed fields with
//! missing, null or wrong-typed wire values are normally absent on the resulting card.
use super::{key, list, nonempty, Library, Params};
use crate::runtime::{client::{root, Result, Session}, tasks::Shared};
use serde_json::{json, Value};

pub(crate) fn server_image_url(who: &Session, path: &str) -> String {
    if path.is_empty() || path.starts_with("//") || path.bytes().any(|b| b <= b' ' || b == b'\\') {
        return String::new();
    }
    if let Some((scheme, rest)) = path.split_once(':') {
        if rest.starts_with("//") && (scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http")) {
            return path.to_owned();
        }
        if scheme.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
            && scheme.bytes().all(|b| b.is_ascii_alphanumeric() || b"+.-".contains(&b))
        {
            return String::new();
        }
    }
    let Ok(base) = root(who.server()) else { return String::new() };
    format!("{base}/{}", path.strip_prefix('/').unwrap_or(path))
}

pub(crate) fn image_url(who: &Session, item: &Value) -> String {
    server_image_url(who, item.as_str().or_else(|| item["PosterUrl"].as_str()).unwrap_or_default())
}

pub(crate) fn backdrop_url(who: &Session, item: &Value) -> String {
    server_image_url(who, item.as_str().or_else(|| item["BackdropUrl"].as_str()).unwrap_or_default())
}

pub(crate) fn media_logo_url(who: &Session, item: &Value, title_art: bool) -> String {
    if !title_art { return String::new() }
    server_image_url(who, item["LogoUrl"].as_str().unwrap_or_default())
}

fn advertises_width(caps: &Value, slot: &str) -> bool {
    caps["state"] == "available" && !caps["slot_width_params"][slot].is_null()
}

impl Library {
    /// Opening a page can use the current viewer's completed discovery
    /// immediately. An in-flight or absent result leaves the request unchanged.
    pub(crate) fn knows_logo_width(&self) -> bool {
        self.capabilities.borrow().as_ref().and_then(Shared::ready)
            .is_some_and(|result| result.is_ok_and(|caps| advertises_width(&caps, "logo")))
    }

    pub(crate) fn add_known_logo_width(&self, params: &mut Params) {
        if self.knows_logo_width() { params.add("logo_width", crate::TITLE_LOGO_WIDTH); }
    }

    pub(crate) async fn artwork_width_params(&self, sizes: &[(&str, u32)]) -> Result<Params> {
        self.client.check(&self.who)?;
        let cached = self.capabilities.borrow().clone();
        let read = cached.unwrap_or_else(|| {
            let read = Shared::default();
            self.capabilities.replace(Some(read.clone()));
            // The first caller can leave while another page awaits the same read.
            let (service, done) = (self.clone(), read.clone());
            self.spawner.spawn(async move {
                let result = service.get("/images/capabilities").await;
                if result.is_err() { service.capabilities.replace(None); }
                done.finish(result);
            });
            read
        });
        let result = read.wait().await;
        self.client.check(&self.who)?;
        let mut params = Params::default();
        if let Ok(caps) = result {
            for &(slot, width) in sizes {
                if advertises_width(&caps, slot) {
                    params.add(&format!("{slot}_width"), width);
                }
            }
        }
        Ok(params)
    }
}

fn number(value: f64) -> Value {
    if value.fract() == 0.0 && value.abs() < i64::MAX as f64 {
        json!(value as i64)
    } else {
        json!(value)
    }
}

fn rounded(value: f64) -> Value {
    let floor = value.floor();
    number(if value - floor < 0.5 { floor } else { floor + 1.0 })
}

fn compact(mut object: Value) -> Value {
    if let Some(fields) = object.as_object_mut() { fields.retain(|_, v| !v.is_null()); }
    object
}

pub(crate) fn heading_text(value: &Value) -> Option<&str> {
    // Whitespace, controls, default-ignorable characters and blank glyphs
    // cannot supply a heading on their own. Keep them inside actual names.
    value.as_str().filter(|s| s.chars().any(|c| {
        !c.is_whitespace() && !c.is_control() && !matches!(c as u32,
            0x00ad | 0x034f | 0x061c | 0x115f..=0x1160 | 0x17b4..=0x17b5
            | 0x180b..=0x180f | 0x200b..=0x200f | 0x202a..=0x202e | 0x2060..=0x206f
            | 0x2800 | 0x3164 | 0xfe00..=0xfe0f | 0xfeff | 0xffa0 | 0xfff0..=0xfffb
            | 0x1bca0..=0x1bca3 | 0x1d173..=0x1d17a | 0xe0000..=0xe0fff)
    }))
}

// Only borrow names from the same viewer's scoped copy. A real title
// called "Untitled" has no NameMissing marker.
pub(crate) fn preserve_names(item: &mut Value, prior: &Value) {
    if item["Id"] != prior["Id"] || item["LibraryId"] != prior["LibraryId"]
        || item["Type"] != prior["Type"] || !matches!(item["Type"].as_str(), Some("Movie" | "Series" | "Episode" | "Season")) { return }
    if (item["NameMissing"] == true || heading_text(&item["Name"]).is_none())
        && prior["NameMissing"] != true && heading_text(&prior["Name"]).is_some() {
        item["Name"] = prior["Name"].clone();
        item.as_object_mut().unwrap().remove("NameMissing");
    }
    if heading_text(&item["SeriesName"]).is_none() && heading_text(&prior["SeriesName"]).is_some()
        && heading_text(&item["SeriesId"]).is_some() && item["SeriesId"] == prior["SeriesId"] {
        item["SeriesName"] = prior["SeriesName"].clone();
    }
}

pub(crate) fn item_heading(item: &Value) -> &str {
    heading_text(&item["Name"])
        .unwrap_or(if item["CollectionCard"].is_object() { "Collection" } else { "Untitled" })
}

pub(crate) fn catalog_card(row: &Value) -> Value {
    let kind = row["type"].as_str().unwrap_or_default().to_lowercase();
    let mut letters = kind.chars();
    let name = letters.next().map(|first| first.to_uppercase().collect::<String>() + letters.as_str())
        .unwrap_or_default();
    let episode = kind == "episode";
    let state = &row["user_state"];
    let progress = &row["user_data"];
    let runtime = row["runtime"].as_f64();
    let seconds = progress["duration_seconds"].as_f64().or_else(|| row["duration_seconds"].as_f64())
        .or_else(|| runtime.map(|m| m * 60.0));
    let position = progress["position_seconds"].as_f64().or_else(|| row["position_seconds"].as_f64());
    let percent = progress["progress_percent"].as_f64().or_else(|| {
        let at = position?;
        if at == 0.0 { return Some(0.0) }
        Some((at * 100.0 / seconds.filter(|&s| s > 0.0)?).min(100.0))
    });
    let data = compact(json!({
        "Played":progress["played"].as_bool().or_else(|| state["played"].as_bool()),
        "IsFavorite":state["is_favorite"].as_bool(), "InWatchlist":state["in_watchlist"].as_bool(),
        "PlaybackPositionTicks":position.map(|at| rounded(at * 1e7)),
        "PlayedPercentage":percent.map(number)
    }));
    let id = if row["content_id"].is_null() { key(&row["id"]) } else { key(&row["content_id"]) };
    let title = heading_text(&row["title"]);
    let mut card = json!({
        "Id":id, "Name":title.unwrap_or("Untitled"), "Type":name, "UserData":data,
        "HistoryItemId":nonempty(&row["watch"]["media_item_id"]),
        "Genres":list(&row["genres"]).iter().filter_map(Value::as_str).collect::<Vec<_>>(),
        "NotInterested":state["not_interested"].as_bool(),
        "Resolution":row["overlay_summary"]["resolution"].as_str(),
        "OverlaySummary":row["overlay_summary"].as_object(),
        "CustomOverlays":row["custom_overlays"].as_array(),
        "ProductionYear":row["year"].as_f64().filter(|&n| n != 0.0)
            .or_else(|| row["release_year"].as_f64()).map(number),
        "ReleaseDate":nonempty(&row["release_date"]).or_else(|| row["first_air_date"].as_str()),
        "RuntimeMinutes":runtime.map(number).or_else(|| seconds.map(|s| rounded(s / 60.0))),
        "RunTimeTicks":seconds.map(|s| rounded(s * 1e7))
    });
    // Other consumers (including playback) expect a displayable Name.
    // Keep its provenance so a placeholder never becomes a title-page name.
    if title.is_none() { card["NameMissing"] = true.into(); }
    for (from, to) in [
        ("series_title", "SeriesName"), ("episode_labels", "EpisodeLabels"),
        ("added_at", "DateAdded"), ("air_date", "AirDate"), ("air_time", "AirTime"),
        ("air_timezone", "AirTimezone"), ("overview", "Overview"), ("content_rating", "ContentRating"),
        ("advisory_source", "AdvisorySource"), ("progress_updated_at", "ProgressUpdatedAt"),
        ("logo_url", "LogoUrl"),
    ] {
        if let Some(s) = row[from].as_str() { card[to] = s.into(); }
    }
    if kind == "series" || (kind == "season" && row["is_specials"] != true
        && row["season_number"].as_u64().is_some_and(|n| n > 0)) {
        let fraction = &row["availability"];
        if let (Some(have), Some(total)) = (fraction["have"].as_u64(), fraction["total"].as_u64()) {
            if total > 0 && have <= total { card["Availability"] = format!("{have}/{total}").into(); }
        }
    }
    if matches!(kind.as_str(), "series" | "season") && state["played"] != true
        && state["watched_count"].as_u64().unwrap_or(0) > 0 {
        if let Some(n) = state["unplayed_count"].as_u64().filter(|n| *n > 0) {
            card["RemainingEpisodes"] = n.into();
        }
    }
    for (from, to) in [("studios", "BadgeStudio"), ("networks", "BadgeNetwork")] {
        if let Some(name) = list(&row[from]).iter().find_map(nonempty) { card[to] = name.into(); }
    }
    for (from, to) in [("original_language", "BadgeLanguage"), ("show_status", "ShowStatus")] {
        if let Some(value) = nonempty(&row[from]) { card[to] = value.into(); }
    }
    for (from, to) in [("rating_rt_critic", "RtCritic"), ("rating_rt_audience", "RtAudience")] {
        if let Some(n) = row[from].as_f64().filter(|n| (0.0..=100.0).contains(n)) { card[to] = number(n); }
    }
    let index = if kind == "season" { "season_number" } else { "episode_number" };
    for (from, to) in [
        (index, "IndexNumber"), ("episode_number_end", "IndexNumberEnd"), ("season_count", "SeasonCount"),
        ("episode_count", "EpisodeCount"), ("advisory_age", "AdvisoryAge"), ("rating_imdb", "ImdbRating"),
        ("rating_tmdb", "TmdbRating"), ("user_rating", "UserRating"),
    ] {
        if let Some(n) = row[from].as_f64() { card[to] = number(n); }
    }
    let series = key(&row["series_id"]);
    if !series.is_empty() { card["SeriesId"] = series.into(); }
    if episode {
        card["ParentIndexNumber"] = row["season_number"].as_f64().map_or(Value::Null, number);
        // A grouped Recently Added episode can carry its series poster in
        // poster_url alongside an episode still. Keep portrait and wide art apart.
        card["EpisodePosterUrl"] = json!(nonempty(&row["series_poster_url"])
            .or_else(|| nonempty(&row["season_poster_url"]))
            .or_else(|| nonempty(&row["poster_url"]).filter(|_| row["poster_is_episode_still"] == false)));
    }
    card["SpannedEpisodes"] = Value::Array(list(&row["spanned_episodes"]).iter().map(|part| {
        compact(json!({"Id":key(&part["content_id"]), "Name":part["title"].as_str().unwrap_or_default(),
            "IndexNumber":number(part["episode_number"].as_f64().unwrap_or_default()),
            "Overview":part["overview"].as_str()}))
    }).collect());
    let event = &row["upcoming_event"];
    if let Some(date) = event["air_date"].as_str() {
        card["UpcomingEvent"] = compact(json!({"AirDate":date,"AirTime":event["air_time"].as_str()}));
    }
    card["Ratings"] = Value::Array(list(&row["ratings"]).iter().filter_map(|rating| {
        let source = rating["source"].as_str()?;
        let name = rating["name"].as_str()?;
        let display = rating["display"].as_str()?;
        Some(json!({"source":source, "name":name, "display":display}))
    }).collect());

    let still = row["still_url"].as_str();
    let has_still = nonempty(&row["still_url"]);
    let still_flag = row["still_is_episode_still"].as_bool();
    let backdrop = nonempty(&row["backdrop_url"]);
    let backdrop_flag = row["backdrop_is_episode_still"].as_bool();
    let series_art = nonempty(&row["series_backdrop_url"]);
    card["PosterUrl"] = json!(has_still.or_else(|| row["poster_url"].as_str()));
    let hash = if has_still.is_some() { "still_thumbhash" } else { "poster_thumbhash" };
    card["PosterThumbhash"] = json!(row[hash].as_str());
    card["PosterIsEpisodeStill"] = json!(if has_still.is_some() { still_flag }
        else { row["poster_is_episode_still"].as_bool() });
    card["BackdropUrl"] = json!(backdrop.or(series_art).or(still));
    card["BackdropThumbhash"] = json!(nonempty(&row["backdrop_thumbhash"])
        .or_else(|| row["series_backdrop_thumbhash"].as_str()));
    card["BackdropIsEpisodeStill"] = json!(if backdrop.is_some() { backdrop_flag }
        else if series_art.is_some() { Some(false) } else { still_flag });
    let mut card = compact(card);
    if let Some(url) = backdrop.or(still) {
        let flag = if backdrop.is_some() { backdrop_flag } else { still_flag };
        set_card_backdrop(&mut card, url, flag);
    }
    card
}

// A new URL with unknown provenance must clear any previous safe flag on merge.
pub(super) fn set_card_backdrop(card: &mut Value, url: &str, is_still: Option<bool>) {
    card["CardBackdropUrl"] = url.into();
    card["CardBackdropIsEpisodeStill"] = json!(is_still);
}

pub(crate) fn in_library(mut items: Value, library: Option<&str>) -> Value {
    if let (Some(rows), Some(id)) = (items.as_array_mut(), library.filter(|s| !s.is_empty())) {
        for row in rows { row["LibraryId"] = id.into(); }
    }
    items
}
