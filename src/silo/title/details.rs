//! Supplemental title information. Keep only the rendered fields. Image
//! paths may be relative to a server mounted below an HTTP path prefix.
use super::{id, json, list, low, text, valid_id, Value};
use std::collections::HashSet;

fn image(server: &str, path: &Value) -> Option<String> {
    let path = text(path);
    if path.is_empty() || path.chars().any(char::is_control) { return None }
    if path.starts_with("https://") || path.starts_with("http://") { return Some(path.into()) }
    Some(format!("{server}/{}", path.trim_start_matches('/')))
}

fn people(server: &str, source: &Value, cast: bool) -> Vec<Value> {
    let mut members = list(source).iter().filter(|p| !text(&p["name"]).is_empty()).collect::<Vec<_>>();
    if cast { members.sort_by_key(|p| p["order"].as_i64().unwrap_or_default()); }
    let role = if cast { "character" } else { "job" };
    members.into_iter().map(|p| {
        let mut row = json!({"name":p["name"], "role":p[role]});
        let person = id(&p["person_id"]);
        if valid_id(&person) { row["personId"] = person.into(); }
        if let Some(photo) = image(server, &p["photo_url"]) { row["photoUrl"] = photo.into(); }
        row
    }).collect()
}

fn label(row: &Value, field: &str, fallback: &'static str) -> String {
    [field, "kind"].iter().map(|k| text(&row[*k])).find(|v| !v.is_empty()).unwrap_or(fallback).into()
}

fn trailers(server: &str, item: &Value) -> Vec<Value> {
    let mut videos = vec![];
    let mut seen = HashSet::new();
    for extra in list(&item["extras"]) {
        let content = id(&extra["content_id"]);
        let key = format!("local:{content}");
        if !valid_id(&content) || !seen.insert(key.clone()) { continue }
        let mut video = json!({"key":key, "kind":"local", "contentId":content,
            "title":label(extra, "title", "Extra"), "fileId":extra["file_id"], "durationSeconds":extra["duration_seconds"]});
        if let Some(photo) = image(server, &extra["still_url"]) { video["thumbnail"] = photo.into(); }
        videos.push(video);
    }
    for video in list(&item["videos"]) {
        let site = text(&video["site_key"]);
        if low(&video["site"]) != "youtube" || site.is_empty() ||
            !site.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-')) { continue }
        let key = format!("youtube:{site}");
        if !seen.insert(key.clone()) { continue }
        videos.push(json!({"key":key, "kind":"youtube", "youtubeKey":site, "title":label(video, "name", "Trailer"),
            "thumbnail":format!("https://i.ytimg.com/vi/{site}/hqdefault.jpg")}));
    }
    videos
}

fn strings(rows: &Value) -> Vec<&str> {
    list(rows).iter().map(text).filter(|s| !s.is_empty()).collect()
}

pub(super) fn page(server: &str, mut item: Value) -> Value {
    let mut extras = json!({
        "tagline":item["tagline"], "cast":people(server, &item["cast"], true), "crew":people(server, &item["crew"], false),
        "studios":strings(&item["studios"]), "networks":strings(&item["networks"]), "countries":strings(&item["countries"]),
        "showStatus":item["show_status"], "originalLanguage":item["original_language"],
        "trailers":trailers(server, &item), "themes":null
    });
    let owner = text(&item["themes"]["owner_id"]);
    let ordered = list(&item["themes"]["items"]);
    let themes = ordered.iter().filter_map(|t| {
        let target = text(&t["id"]);
        valid_id(target).then(|| json!({"id":target}))
    }).collect::<Vec<_>>();
    if valid_id(owner) && ordered.first().is_some_and(|t| valid_id(text(&t["id"]))) {
        extras["themes"] = json!({"ownerId":owner, "themes":themes});
    }
    let play = text(&item["play_content_id"]);
    if valid_id(play) {
        extras["playTarget"] = json!({"id":play, "season":item["play_season_number"]});
    }
    if let Some(card) = item.as_object_mut() {
        for field in ["cast", "crew", "themes", "extras", "videos"] { card.remove(field); }
    }
    Value::Object([("item".into(),item), ("extras".into(),extras)].into_iter().collect())
}
