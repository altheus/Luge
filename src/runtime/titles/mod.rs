//! Profile-scoped title and personal-list commands. The native Silo client
//! owns the server routes, media selection, and signed image addresses.
pub(crate) mod cards;
mod capabilities;
#[cfg(test)]
mod tests;

pub(crate) use capabilities::Capabilities;

use crate::runtime::{
    client::{Client, Error, Result, Session},
    library::cards::{catalog_card, in_library, server_image_url},
};
use serde_json::{json, Value};
use std::{collections::HashSet, future::{poll_fn, Future}, task::Poll};

async fn catalog(client: &Client, who: &Session, op: &'static str, mut args: Value) -> Result<Value> {
    args["profile"] = who.profile();
    client.call(who, op, args).await
}

pub(crate) fn parent_show(item: &Value) -> Option<&str> {
    if item["Type"] != "Episode" { return None }
    item["SeriesId"].as_str().map(str::trim).filter(|id| !id.is_empty())
}

fn scoped(id: &str, library: Option<&str>) -> Value {
    let mut args = json!({"id":id});
    if let Some(library) = library { args["library"] = library.into(); }
    args
}

pub(crate) async fn get_libraries(client: &Client, who: &Session) -> Result<Value> {
    catalog(client, who, "libraries", json!({})).await
}

pub(crate) async fn get_library_collections(client: &Client, who: &Session, library: u64) -> Result<Value> {
    catalog(client, who, "collections", json!({"library":library})).await
}

fn photo(who: &Session, person: &mut Value) -> Result<()> {
    let fields = person.as_object_mut().ok_or_else(Error::invalid)?;
    if let Some(raw) = fields.remove("photoUrl") {
        let url = server_image_url(who, raw.as_str().unwrap_or_default());
        if !url.is_empty() { fields.insert("photoUrl".into(), url.into()); }
    }
    Ok(())
}

pub(crate) async fn search_people(client: &Client, who: &Session, query: &str, scope: Option<&str>) -> Result<Value> {
    let mut people = catalog(client, who, "searchPeople", json!({"query":query,"scope":scope})).await?;
    for person in people.as_array_mut().ok_or_else(Error::invalid)? { photo(who, person)?; }
    Ok(people)
}

pub(crate) async fn get_person(client: &Client, who: &Session, id: &str) -> Result<Value> {
    let mut person = catalog(client, who, "person", json!({"id":id})).await?;
    photo(who, &mut person)?;
    Ok(person)
}

fn catalog_items(rows: &Value) -> Result<Vec<Value>> {
    Ok(rows.as_array().ok_or_else(Error::invalid)?.iter().map(catalog_card)
        .filter(|item| item["Id"].as_str().is_some_and(|id| !id.is_empty())).collect())
}

fn title_card(row: &Value, library: Option<&str>) -> Result<Value> {
    if !row.is_object() { return Err(Error::invalid()) }
    let mut item = catalog_card(row);
    if item["Type"] == "Series" {
        if let Some(id) = row["play_content_id"].as_str().filter(|s| !s.is_empty()) {
            item["PlayTarget"] = json!({"id":id});
            if row["play_season_number"].is_number() {
                item["PlayTarget"]["season"] = row["play_season_number"].clone();
            }
        }
    }
    in_library(Value::Array(vec![item]), library).as_array_mut()
        .and_then(Vec::pop).ok_or_else(Error::invalid)
}

pub(crate) async fn get_catalog_item(client: &Client, who: &Session, id: &str, library: Option<&str>) -> Result<Value> {
    get_catalog_item_with_logo_width(client, who, id, library, false).await
}

pub(crate) async fn get_catalog_item_with_logo_width(
    client: &Client, who: &Session, id: &str, library: Option<&str>, logo_width: bool,
) -> Result<Value> {
    let mut args = scoped(id, library);
    if logo_width { args["logoWidth"] = true.into(); }
    let row = catalog(client, who, "catalogItem", args).await?;
    title_card(&row, library)
}

#[derive(Clone, Copy)]
pub(crate) enum Place {
    Page { logo_width: bool },
    Player { logo_width: bool },
}

pub(crate) async fn get_title_details(
    client: &Client, who: &Session, caps: &Capabilities, id: &str, library: Option<&str>, place: Place,
) -> Result<Value> {
    let mut args = scoped(id, library);
    match caps.photo_widths(client, who).await {
        Ok(true) => args["photo"] = match place { Place::Page { .. } => "page", Place::Player { .. } => "player" }.into(),
        Err(Error::Changed) => return Err(Error::Changed),
        // Optional capability. Retry a failed discovery on the next visit.
        Ok(false) | Err(_) => {}
    }
    if matches!(place, Place::Page { logo_width: true } | Place::Player { logo_width: true }) { args["logoWidth"] = true.into(); }
    let mut reply = catalog(client, who, "titleDetails", args).await?;
    let item = title_card(&reply["item"], library)?;
    let mut details = json!({"item":item});
    if let Some(tag) = reply["item"]["pending_translation_language"].as_str() {
        details["pendingTranslationLanguage"] = tag.into();
    }
    if let Some(extras) = reply.get_mut("extras") { details["extras"] = extras.take(); }
    Ok(details)
}

pub(crate) async fn read_watch(
    client: &Client, who: &Session, id: &str, library: Option<&str>, device: &str,
) -> Result<Value> {
    let mut args = scoped(id, library);
    args["device"] = device.into();
    catalog(client, who, "watch", args).await
}

pub(crate) async fn get_markers(client: &Client, who: &Session, id: &str) -> Result<Value> {
    catalog(client, who, "markers", json!({"id":id})).await
}

pub(crate) async fn get_similar_items(client: &Client, who: &Session, id: &str, logo_width: bool) -> Result<Value> {
    let mut args = json!({"id":id});
    if logo_width { args["logoWidth"] = true.into(); }
    let rows = catalog(client, who, "similar", args).await?;
    Ok(Value::Array(catalog_items(&rows)?))
}

pub(crate) async fn set_user_rating(client: &Client, who: &Session, id: &str, rating: f64) -> Result<Value> {
    if !rating.is_finite() { return Err(Error::invalid()) }
    catalog(client, who, "rateTitle", json!({"id":id,"rating":rating})).await
}

pub(crate) async fn clear_series_audio(client: &Client, who: &Session, id: &str) -> Result<Value> {
    catalog(client, who, "clearSeriesAudio", json!({"id":id})).await
}

/// The caller supplies the catalog ordinal or the live selection's index.
/// The native operation builds a signature from the original probe fields.
pub(crate) async fn save_series_audio(
    client: &Client, who: &Session, id: &str, track: &Value, index: i64,
) -> Result<Value> {
    if !(-1..=9_007_199_254_740_991).contains(&index) { return Err(Error::invalid()) }
    catalog(client, who, "seriesAudio", json!({"id":id,"track":track,"index":index})).await
}

fn season_card(row: &mut Value) -> Result<Value> {
    if !row.is_object() { return Err(Error::invalid()) }
    row["type"] = "season".into();
    let mut item = catalog_card(row);
    item["IsSpecials"] = (row["is_specials"] == true || row["season_number"].as_f64() == Some(0.0)).into();
    if let Some(id) = row["play_content_id"].as_str().filter(|s| !s.is_empty()) {
        item["PlayTarget"] = json!({"id":id});
        if let Some(number) = row.get("season_number") { item["PlayTarget"]["season"] = number.clone(); }
    }
    let count = |key: &str| row["user_data"].get(key).filter(|v| !v.is_null()).cloned().unwrap_or(json!(0));
    item["SeasonProgress"] = json!({"watched":count("watched_count"),"inProgress":count("in_progress_count")});
    Ok(item)
}

pub(crate) async fn get_seasons(client: &Client, who: &Session, id: &str, library: Option<&str>) -> Result<Value> {
    let mut rows = catalog(client, who, "seasons", scoped(id, library)).await?;
    let items = rows.as_array_mut().ok_or_else(Error::invalid)?.iter_mut().map(season_card).collect::<Result<Vec<_>>>()?;
    Ok(in_library(Value::Array(items), library))
}

fn episode_cards(mut rows: Value, series: &str) -> Result<Value> {
    for row in rows.as_array_mut().ok_or_else(Error::invalid)? {
        if !row.is_object() { return Err(Error::invalid()) }
        row["type"] = "episode".into();
        row["series_id"] = series.into();
        let playable = row["files"].as_array().is_some_and(|files|
            files.iter().any(|file| file.is_object() && file["unreadable"] != true));
        *row = catalog_card(row);
        if playable { row["HasEpisodeFile"] = true.into(); }
    }
    Ok(rows)
}

pub(crate) async fn get_episodes(
    client: &Client, who: &Session, id: &str, season: u32, library: Option<&str>,
) -> Result<Value> {
    let mut args = scoped(id, library);
    args["season"] = season.into();
    let rows = catalog(client, who, "episodes", args).await?;
    Ok(in_library(episode_cards(rows, id)?, library))
}

// The ordinary episode projection supplies its own series and library. A selectable
// snapshot must reject a contradictory answer before those fields are replaced.
#[cfg(feature = "player")]
pub(super) async fn shelf_episodes(
    client: &Client, who: &Session, series: &str, season: u32, library: Option<&str>,
) -> Result<Value> {
    let mut args = scoped(series, library);
    args["season"] = season.into();
    let mut rows = catalog(client, who, "episodes", args).await?;
    let agrees = |raw: &Value, expected: Option<&str>| raw.is_null()
        || expected.is_some_and(|id| raw == id || raw.as_u64().is_some_and(|n| n.to_string() == id));
    rows.as_array_mut().ok_or_else(Error::invalid)?.retain(|row| {
        let id = if row["content_id"].is_null() { &row["id"] } else { &row["content_id"] };
        (id.as_u64().is_some() || id.as_str().is_some_and(|s| !s.trim().is_empty()
            && !matches!(s, "." | "..") && !s.chars().any(char::is_control)))
            && (row["type"].is_null() || row["type"] == "episode")
            && agrees(&row["series_id"], Some(series)) && agrees(&row["library_id"], library)
            && row["season_number"] == season && row["episode_number"].as_u64().is_some()
            && (row["episode_number_end"].is_null() || row["episode_number_end"].as_u64()
                .zip(row["episode_number"].as_u64()).is_some_and(|(end, start)| end >= start))
            && (row["files"].is_null() || row["files"].as_array().is_some_and(|files|
                files.iter().any(|file| file.is_object() && agrees(&file["library_id"], library)
                    && (file["unreadable"].is_null() || file["unreadable"] == false))))
    });
    Ok(in_library(episode_cards(rows, series)?, library))
}

pub(crate) async fn get_unavailable_episodes_capability(client: &Client, who: &Session) -> Result<Value> {
    catalog(client, who, "unavailableEpisodesCapability", json!({})).await
}

pub(crate) async fn get_unavailable_episodes(
    client: &Client, who: &Session, id: &str, series: &str, library: Option<&str>,
) -> Result<Value> {
    let rows = catalog(client, who, "unavailableEpisodes", scoped(id, library)).await?;
    // The lookup is scoped. A missing episode itself has no playable copy.
    episode_cards(rows, series)
}

pub(crate) async fn get_person_filmography_page(
    client: &Client, who: &Session, id: &str, view: &Value, cursor: Option<&str>, logo_width: bool,
) -> Result<Value> {
    let mut args = json!({"id":id,"view":view});
    if let Some(cursor) = cursor { args["cursor"] = cursor.into(); }
    if logo_width { args["logoWidth"] = true.into(); }
    let page = catalog(client, who, "filmography", args).await?;
    let mut result = json!({"items":catalog_items(&page["items"])?});
    if let Some(cursor) = page.get("nextCursor") { result["nextCursor"] = cursor.clone(); }
    Ok(result)
}

/// Silo counts all titles separately, including types outside either filter.
/// Poll the three independent reads together. Dropping this request cancels
/// each outstanding read without a separate task or mutable borrow.
pub(crate) async fn get_person_filmography_counts(client: &Client, who: &Session, id: &str) -> Result<Value> {
    let kinds = ["all", "movie", "series"];
    let mut reads = kinds.map(|kind| {
        let mut args = json!({"id":id});
        if kind != "all" { args["kind"] = kind.into(); }
        Box::pin(catalog(client, who, "filmographyCount", args))
    });
    let mut totals = json!({});
    poll_fn(|cx| {
        let mut waiting = false;
        for (kind, read) in kinds.iter().copied().zip(reads.iter_mut()) {
            if totals.get(kind).is_some() { continue }
            match read.as_mut().poll(cx) {
                Poll::Pending => waiting = true,
                Poll::Ready(Err(error)) => return Poll::Ready(Err(error)),
                Poll::Ready(Ok(count)) => totals[kind] = count,
            }
        }
        if waiting { Poll::Pending } else { Poll::Ready(Ok(totals.take())) }
    }).await
}

async fn personal_page_list(client: &Client, who: &Session, list: &'static str, logo_width: bool) -> Result<Value> {
    let mut items = Vec::new();
    let mut seen = HashSet::new();
    let mut args = json!({"list":list});
    loop {
        if list == "not-interested" && seen.len() >= 100 { return Err(Error::invalid()) }
        if logo_width { args["logoWidth"] = true.into(); }
        let page = catalog(client, who, "personalPage", args).await?;
        items.extend(catalog_items(&page["items"])?);
        match &page["nextCursor"] {
            Value::Null => return Ok(Value::Array(items)),
            Value::String(cursor) if cursor.is_empty() => return Ok(Value::Array(items)),
            Value::String(cursor) => {
                if !seen.insert(cursor.clone()) { return Err(Error::Plain("Silo repeated a page of this list.")) }
                args = json!({"list":list,"cursor":cursor});
            }
            _ => return Err(Error::invalid()),
        }
    }
}

pub(crate) async fn get_favorites(client: &Client, who: &Session, logo_width: bool) -> Result<Value> {
    personal_page_list(client, who, "favorites", logo_width).await
}

pub(crate) async fn get_watchlist(client: &Client, who: &Session, logo_width: bool) -> Result<Value> {
    personal_page_list(client, who, "watchlist", logo_width).await
}

pub(crate) async fn not_interested_available(client: &Client, who: &Session) -> Result<bool> {
    if who.temporary() || who.fields()["profileId"].as_str().is_none_or(str::is_empty)
        || crate::runtime::account::profile::childs_app(who.fields()) { return Ok(false) }
    catalog(client, who, "notInterestedCapability", json!({})).await?.as_bool().ok_or_else(Error::invalid)
}

pub(crate) async fn get_not_interested(client: &Client, who: &Session, logo_width: bool) -> Result<Value> {
    personal_page_list(client, who, "not-interested", logo_width).await
}

pub(crate) async fn set_not_interested(client: &Client, who: &Session, id: &str, enabled: bool,
    current: &dyn Fn() -> bool) -> Result<()> {
    use crate::runtime::{client::Request, library::segment};
    if who.temporary() || id.trim().is_empty() || crate::runtime::account::profile::childs_app(who.fields()) {
        return Err(Error::Changed)
    }
    let method = if enabled { "PUT" } else { "DELETE" };
    let request = Request::write(method, format!("/not-interested/{}",segment(id)), None).without_replay();
    let reply = client.response(who, &request, &|| !current()).await?;
    if reply.status == 204 { Ok(()) } else { Err(Error::http(&reply)) }
}

async fn member(client: &Client, who: &Session, caps: &Capabilities, list: &'static str, id: &str) -> Result<Value> {
    let modern = caps.personal_lists(client, who).await?;
    catalog(client, who, "membership", json!({"list":list, "id":id, "modern":modern})).await
}

pub(crate) async fn is_favorite(client: &Client, who: &Session, caps: &Capabilities, id: &str) -> Result<Value> {
    member(client, who, caps, "favorites", id).await
}

pub(crate) async fn is_in_watchlist(client: &Client, who: &Session, caps: &Capabilities, id: &str) -> Result<Value> {
    member(client, who, caps, "watchlist", id).await
}

pub(crate) async fn set_favorite(client: &Client, who: &Session, id: &str, enabled: bool) -> Result<Value> {
    catalog(client, who, "setMembership", json!({"list":"favorites","id":id,"enabled":enabled})).await
}

pub(crate) async fn set_watchlist(client: &Client, who: &Session, id: &str, enabled: bool) -> Result<Value> {
    catalog(client, who, "setMembership", json!({"list":"watchlist","id":id,"enabled":enabled})).await
}

pub(crate) async fn set_watched(client: &Client, who: &Session, id: &str, enabled: bool) -> Result<Value> {
    catalog(client, who, "setWatched", json!({"id":id,"enabled":enabled})).await
}
