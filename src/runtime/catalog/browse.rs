//! Installed search and Browse records. Store alone maps the logical history
//! prefix to its on-disk spelling and purges removed accounts atomically.
use super::{list, text};
use crate::store::Store;
use serde_json::{json, Value};
use std::collections::HashSet;

pub(crate) const SEARCH_SETTLED_MS: u64 = 5000;
const CAPACITY: usize = 8;
const MISSING: &str = "luge-show-missing-episodes-v1";
pub(crate) const SHOW_AUDIOBOOKS_KEY: &str = "nav.show_audiobooks";

fn read(store: &Store, key: &str) -> Option<Value> {
    serde_json::from_str(&store.get(key)?).ok()
}

fn prefix(server: &str, user: &str) -> String {
    format!("luge-recent-searches-v1|{server}|{user}|")
}

fn history_key(who: &Value) -> Option<String> {
    let profile = who["profileId"].as_str().filter(|s| !s.is_empty())?;
    Some(prefix(who["serverUrl"].as_str()?, who["userId"].as_str()?) + profile)
}

pub(crate) fn recent_searches(store: &Store, who: &Value) -> Vec<String> {
    let Some(value) = history_key(who).and_then(|key| read(store, &key)) else {
        return vec![];
    };
    super::strings(&value).filter(|s| !s.trim().is_empty())
        .take(CAPACITY).map(str::to_owned).collect()
}

pub(crate) fn remember_search(
    store: &mut Store, who: &Value, query: &str, previous: Option<&str>,
) -> Vec<String> {
    let mut entries = recent_searches(store, who);
    let input = query.trim();
    let Some(key) = history_key(who).filter(|_| !input.is_empty()) else { return entries };
    let folded = input.to_lowercase();
    let omit = previous.map(str::to_lowercase).filter(|s| folded.starts_with(s.as_str()));
    entries.retain(|entry| {
        let lower = entry.to_lowercase();
        lower != folded && Some(&lower) != omit.as_ref()
    });
    entries.insert(0, input.to_owned());
    entries.truncate(CAPACITY);
    store.set(key, json!(entries).to_string());
    entries
}

pub(crate) fn forget_recent_searches(
    store: &mut Store, server: &str, user: &str, profile: Option<&str>,
) {
    let root = server.trim().trim_end_matches('/');
    if root.is_empty() || user.is_empty() { return }
    // Compare the owner without changing the installed spelling of any key.
    // Unknown layouts must survive even a whole-account deletion.
    for key in store.keys() {
        let Some(suffix) = key.strip_prefix("luge-recent-searches-v1|") else { continue };
        let mut fields = suffix.split('|');
        let (Some(host), Some(owner), Some(id), None) =
            (fields.next(), fields.next(), fields.next(), fields.next()) else { continue };
        if host.trim().trim_end_matches('/') == root && owner == user && !id.is_empty()
            && profile.is_none_or(|wanted| wanted.is_empty() || wanted == id) {
            store.remove(&key);
        }
    }
}

pub(crate) fn browse_prefs_key(who: &Value, library: &str, kind: Option<&str>) -> Option<String> {
    let profile = who["profileId"].as_str().filter(|id| !id.is_empty())?;
    let server = who["serverUrl"].as_str()?;
    let library = if library.is_empty() { "all" } else { library };
    let mut key = format!("silo.browsePrefs.{server}.{profile}.{library}");
    if let Some(kind) = kind.filter(|s| !s.is_empty()) {
        key.push_str(&format!(".type-{}", kind.to_lowercase()));
    }
    Some(key)
}

pub(crate) fn read_preserve(store: &Store, key: Option<&str>) -> bool {
    key.and_then(|k| store.get(&format!("{k}.preserve"))).as_deref() != Some("false")
}

pub(crate) fn write_preserve(store: &mut Store, key: Option<&str>, on: bool) {
    if let Some(key) = key {
        store.set(format!("{key}.preserve"), on.to_string());
        if !on { store.remove(&format!("{key}.state")); }
    }
}

pub(crate) fn read_browse_prefs(store: &Store, key: Option<&str>) -> Option<Value> {
    if !read_preserve(store, key) { return None }
    let state = read(store, &format!("{}.state", key?))?;
    let sort = state["sort"].as_str()?;
    let mut filters = json!({});
    if let Some(entries) = state["filters"].as_object() {
        for (field, values) in entries {
            if values.as_array().is_some_and(|v| v.iter().all(Value::is_string)) {
                filters[field] = values.clone();
            }
        }
    }
    let order = if state["order"] == "desc" { "desc" } else { "asc" };
    Some(json!({"sort":sort, "order":order, "matchAll":state["matchAll"] != false, "filters":filters}))
}

pub(crate) fn write_browse_prefs(store: &mut Store, key: Option<&str>, state: &Value) {
    if let Some(key) = key.filter(|_| read_preserve(store, key)) {
        store.set(format!("{key}.state"), state.to_string());
    }
}

pub(crate) fn show_missing_episodes(store: &Store) -> bool {
    store.get(MISSING).as_deref() == Some("1")
}

pub(crate) fn set_show_missing_episodes(store: &mut Store, on: bool) {
    store.set(MISSING.into(), u8::from(on).to_string());
}

pub(crate) fn audiobooks_shown(store: &Store) -> bool {
    read(store, "silo-webos-local-settings").is_none_or(|v| v[SHOW_AUDIOBOOKS_KEY] != false)
}

pub(crate) fn library_kind(value: &str) -> String {
    value.to_lowercase().chars().filter(|c| !c.is_whitespace() && !matches!(*c, '-' | '_')).collect()
}

pub(crate) fn is_tv_hidden_media_type(kind: &str) -> bool {
    matches!(kind.trim().to_ascii_lowercase().as_str(),
        "book" | "books" | "ebook" | "ebooks" | "comic" | "comics" | "manga" | "reading")
}

pub(crate) fn menu_libraries(libraries: &[Value], enabled: bool) -> Vec<Value> {
    libraries.iter().filter(|row| enabled ||
        !matches!(library_kind(text(&row["type"])).as_str(), "audiobook" | "audiobooks"))
        .cloned().collect()
}

fn scope(kind: &str) -> &'static str {
    match library_kind(kind).as_str() {
        "movie" | "movies" | "film" => "movie",
        "series" | "show" | "shows" | "tv" => "series",
        "audiobook" | "audiobooks" => "audiobook",
        _ => "video",
    }
}

pub(crate) fn sort_relevance(libraries: &[&str], side: &str) -> &'static str {
    let kinds: HashSet<_> = libraries.iter().map(|kind| scope(kind)).collect();
    if kinds.is_empty() { return "any" }
    if !kinds.contains("video") {
        if kinds.len() == 1 { return *kinds.iter().next().unwrap() }
        if kinds.contains("audiobook") { return "any" }
    }
    scope(side)
}

// Field order is the order in the sort menu.
pub(crate) const SORT_FIELDS: &[(&str, &str, &str, &str)] = &[
    ("title", "Title", "text", "any"),
    ("added_at", "Date Added", "date", "any"),
    ("release_date", "Release Date", "date", "any"),
    ("last_air_date", "Latest Episode Air Date", "date", "series"),
    ("latest_episode_added", "Latest Episode Added", "date", "series"),
    ("year", "Year", "date", "any"),
    ("content_rating", "Content Rating", "text", "video"),
    ("runtime", "Duration", "time", "any"),
    ("rating_imdb", "IMDb Rating", "number", "video"),
    ("rating_tmdb", "TMDB Rating", "number", "video"),
    ("rating_rt_critic", "RT Critic Rating", "number", "video"),
    ("rating_rt_audience", "RT Audience Rating", "number", "video"),
    ("resolution", "Resolution", "number", "video"),
    ("bitrate", "Bitrate", "number", "any"),
    ("progress", "Progress", "number", "any"),
    ("date_viewed", "Date Viewed", "date", "any"),
    ("plays", "Plays", "count", "any"),
    ("author", "Author", "text", "audiobook"),
    ("narrator", "Narrator", "text", "audiobook"),
    ("series", "Series", "text", "audiobook"),
];

pub(crate) fn sort_options(kind: &str, options: &Value) -> Vec<Value> {
    let sources = list(&options["shownRatingSources"]);
    SORT_FIELDS.iter().filter_map(|&(id, label, by, media)| {
        if options["keep"] != id {
            if id.starts_with("rating_rt_") && !sources.iter().any(|s| s == &id[7..]) {
                return None;
            }
            if options["includePersonalized"] != true && matches!(id, "plays" | "date_viewed" | "progress") {
                return None;
            }
            if !(media == "any" || kind == "any" || kind == media || (media == "video" && kind != "audiobook")) {
                return None;
            }
        }
        let order = if by == "text" { "asc" } else { "desc" };
        Some(json!({"id":id, "label":label, "order":order, "by":by, "media":media}))
    }).collect()
}

pub(crate) fn sort_direction_label(id: &str, direction: &str) -> &'static str {
    if id == "collection" { return "Default" }
    let labels = match SORT_FIELDS.iter().find(|f| f.0 == id).map(|f| f.2) {
        Some("text") => ["A–Z", "Z–A"],
        Some("date") => ["Oldest", "Newest"],
        Some("time") => ["Shortest", "Longest"],
        Some("count") => ["Fewest", "Most"],
        _ => ["Lowest", "Highest"],
    };
    labels[usize::from(direction == "desc")]
}

// Preserve result order and separate copies with the same title but distinct IDs.
pub(crate) fn append_distinct(items: &mut Vec<Value>, incoming: Vec<Value>) {
    let mut have: HashSet<_> = items.iter().map(|item| text(&item["Id"]).to_owned()).collect();
    items.extend(incoming.into_iter().filter(|item| have.insert(text(&item["Id"]).to_owned())));
}

// Compare cards for the same content ID on re-entry. Global search has no
// LibraryId. Explicit null, an omitted field and a selected library are distinct.
pub(crate) fn same_library(cached: &Value, selected: &Value) -> bool {
    cached.get("LibraryId") == selected.get("LibraryId")
}

// Keep each Browse facet in its own group and preserve explicit JSON false.
pub(crate) fn query_groups(chosen: &Value) -> Vec<Value> {
    let mut groups = vec![];
    for field in ["genre", "studio", "network", "country", "content_rating", "resolution",
        "audio_language", "subtitle_language", "original_language", "decade", "dynamic_range"]
    {
        let rules: Vec<_> = super::strings(&chosen[field]).map(|value| match field {
            "decade" => {
                let start = if value.trim().is_empty() { 0.0 } else {
                    value.trim().parse::<f64>().unwrap_or(f64::NAN)
                };
                let end = (start + 9.0).to_string();
                json!({"field":"year", "op":"between", "value":[value, end]})
            }
            "dynamic_range" => {
                let key = if value == "hdr" { "hdr" } else { "dolby_vision" };
                json!({"field":key, "op":"is", "value":true})
            }
            _ => {
                let op = if field == "genre" { "contains" } else { "is" };
                json!({"field":field, "op":op, "value":value})
            }
        }).collect();
        if !rules.is_empty() { groups.push(json!({"match":"any", "rules":rules})); }
    }
    let status = text(&chosen["watch_status"][0]);
    if !status.is_empty() {
        let field = match status {
            "watchlist" => "in_watchlist",
            "unwatched" => "watched",
            other => other,
        };
        groups.push(json!({"match":"all","rules":[{"field":field,"op":"is","value":status != "unwatched"}]}));
    }
    groups
}
