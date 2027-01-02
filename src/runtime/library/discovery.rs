//! Calendar and request projections retain the server's ordering. Missing
//! request actions never grant the viewer permission to submit or follow.
use super::{array, key, list, nonempty, project, segment, Library, Params};
use crate::runtime::client::{Error, Request, Result};
use serde_json::{json, Value};
use std::collections::HashSet;

fn release(day: &Value, row: &Value) -> Value {
    let mut item = project(row, &[
        ("content_id","contentId"), ("type","type"), ("title","title"),
        ("episode_title","episodeTitle"), ("series_id","seriesId"),
        ("season_number","seasonNumber"), ("episode_number","episodeNumber"),
        ("air_date","airDate"), ("air_time","airTime"), ("poster_url","posterUrl"),
        ("poster_thumbhash","posterThumbhash"), ("logo_url","logoUrl"),
    ]);
    if let Some(date) = nonempty(&row["local_air_date"]) {
        item["localAirDate"] = date.into();
    } else if let Some(date) = day.get("date") {
        item["localAirDate"] = date.clone();
    }
    item["watched"] = json!(row["watched"] == true);
    item["badges"] = json!(list(&row["badges"]));
    item
}

pub(crate) fn suggestion(media: &Value) -> Value {
    let mut result = project(media, &[
        ("title","title"), ("year","year"), ("backdrop_path","backdropPath"),
        ("poster_path","posterPath"), ("media_type","mediaType"), ("tmdb_id","tmdbId"),
        ("library_content_id","libraryContentId"), ("in_watchlist","inWatchlist"), ("seasons","seasons"),
    ]);
    result["overview"] = media["overview"].as_str().unwrap_or_default().into();
    result["availability"] = media["availability"].as_str().unwrap_or("missing").into();
    if let Some(score) = media["vote_average"].as_f64().filter(|v| (0.0..=10.0).contains(v)) {
        result["voteAverage"] = score.into();
    }
    if let Some(rating) = media["content_rating"].as_str().map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 256 && !s.chars().any(char::is_control)) {
        result["contentRating"] = rating.into();
    }
    let action = &media["request"];
    if let Some(id) = action.get("request_id") { result["requestId"] = id.clone(); }
    result["requestedByViewer"] = action["requested_by_viewer"].clone();
    result["following"] = json!(action["following"] == true);
    result["reason"] = action["reason"].as_str().unwrap_or_default().into();
    result["requestable"] = json!(action["requestable"] == true);
    result
}

pub(crate) fn submitted(row: &Value) -> Value {
    let mut result = project(row, &[
        ("media_type","mediaType"), ("tmdb_id","tmdbId"), ("title","title"),
        ("year","year"), ("status","status"), ("outcome","outcome"), ("state","state"),
        ("created_at","createdAt"), ("seasons","seasons"), ("season_progress","seasonProgress"),
    ]);
    result["id"] = key(&row["id"]).into();
    let completed = list(&row["targets"]).iter().any(|target| target["status"] == "completed");
    result["removable"] = json!(row["outcome"] == "failed" && !completed);
    result
}

fn route(item: &Value) -> String {
    format!("{}/{}", segment(&key(&item["mediaType"])), segment(&key(&item["tmdbId"])))
}

pub(crate) fn request_artwork_url(path: &str) -> String {
    let file = path.strip_prefix('/').unwrap_or(path);
    if file.is_empty() || !file.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b)) {
        return String::new();
    }
    format!("https://image.tmdb.org/t/p/w780/{file}")
}

impl Library {
    pub(crate) async fn get_calendar(
        &self, start: &str, end: &str, filter: &str, timezone: &str,
    ) -> Result<Value> {
        let mut params = Params::default();
        for (field, value) in [("start",start), ("end",end), ("filter",filter), ("timezone",timezone)] {
            params.add(field, value);
        }
        self.add_known_logo_width(&mut params);
        let calendar = self.get(params.path("/calendar")).await?;
        let mut days = vec![];
        for day in array(&calendar["events"])? {
            let mut result = project(day, &[("date","date")]);
            result["items"] = Value::Array(array(&day["items"])?.iter().map(|row| release(day, row)).collect());
            days.push(result);
        }
        Ok(Value::Array(days))
    }

    pub(crate) fn requests_while<'a>(&'a self, current: &'a dyn Fn() -> bool) -> RequestAccess<'a> {
        RequestAccess { api: self, current }
    }
}

/// A temporary view of the library, tied to the visit or grant that owns
/// these operations. Every page and retry crosses the same dispatch check.
pub(crate) struct RequestAccess<'a> {
    api: &'a Library,
    current: &'a dyn Fn() -> bool,
}

impl RequestAccess<'_> {
    async fn send(&self, request: Request) -> Result<Value> {
        self.api.client.request_when(&self.api.who, request, self.current).await
    }

    async fn get(&self, path: impl Into<String>) -> Result<Value> {
        self.send(Request::get(path)).await
    }

    pub(crate) async fn get_requests_feature_status(&self) -> Result<Value> {
        self.get("/requests/status").await
    }

    pub(crate) async fn get_requests_discover(&self) -> Result<Value> {
        let page = self.get("/requests/discover").await?;
        let mut groups = vec![];
        for row in array(&page["items"])? {
            let mut group = project(row, &[("key","key"), ("title","title")]);
            group["items"] = Value::Array(array(&row["results"])?.iter().map(suggestion).collect());
            groups.push(group);
        }
        Ok(Value::Array(groups))
    }

    pub(crate) async fn search_requests(&self, query: &str) -> Result<Value> {
        let mut params = Params::default();
        params.add("q", query);
        params.add("page", 1);
        params.add("media_type", "all");
        let page = self.get(params.path("/requests/search")).await?;
        Ok(Value::Array(array(&page["results"])?.iter().map(suggestion).collect()))
    }

    pub(crate) async fn get_request_detail(&self, item: &Value) -> Result<Value> {
        let data = self.get(format!("/requests/detail/{}", route(item))).await?;
        let mut detail = suggestion(&data);
        let related: Vec<_> = list(&data["recommendations"]).iter().filter(|row| {
            matches!(row["media_type"].as_str(), Some("movie" | "series"))
                && row["tmdb_id"].as_u64().unwrap_or_default() > 0
                && nonempty(&row["title"]).is_some()
                && (row["media_type"] != data["media_type"] || row["tmdb_id"] != data["tmdb_id"])
        }).take(20).map(suggestion).collect();
        if !related.is_empty() { detail["related"] = Value::Array(related); }
        Ok(detail)
    }

    pub(crate) async fn get_my_requests(&self) -> Result<Value> {
        let mut items = vec![];
        let mut seen = HashSet::new();
        let mut cursor = None;
        while seen.len() < 100 {
            let mut params = Params::default();
            params.add("limit", 50);
            params.optional("cursor", cursor.as_deref());
            let data = self.get(params.path("/requests/mine")).await?;
            items.extend(array(&data["items"])?.iter().map(submitted));
            if data["page"]["has_more"] == false { return Ok(Value::Array(items)) }
            let Some(next) = nonempty(&data["page"]["next_cursor"]) else { break };
            if !seen.insert(next.to_owned()) { break }
            cursor = Some(next.to_owned());
        }
        Err(Error::Plain("Couldn't load the complete request list."))
    }

    async fn request_record(&self, request: Request) -> Result<Value> {
        let row = self.send(request).await?;
        if !row.is_object() { return Err(Error::invalid()) }
        Ok(submitted(&row))
    }

    pub(crate) async fn create_media_request(&self, item: &Value) -> Result<Value> {
        let mut body = project(item, &[
            ("mediaType","media_type"), ("tmdbId","tmdb_id"), ("title","title"), ("year","year"),
            ("overview","overview"), ("posterPath","poster_path"), ("backdropPath","backdrop_path"),
        ]);
        if let Some(number) = item.get("selectedSeason") {
            if item["mediaType"] != "series" || number.as_u64().unwrap_or(0) == 0 { return Err(Error::invalid()) }
            body["seasons"] = json!([number]);
        }
        self.submit_request(&body).await
    }

    pub(crate) async fn submit_request(&self, body: &Value) -> Result<Value> {
        self.request_record(Request::write("POST", "/requests", Some(body)).without_replay()).await
    }

    pub(crate) async fn set_request_follow(&self, item: &Value, on: bool) -> Result<()> {
        let method = if on { "PUT" } else { "DELETE" };
        let request = Request::write(method, format!("/requests/follows/{}", route(item)), None);
        self.send(request).await?;
        Ok(())
    }

    pub(crate) async fn cancel_media_request(&self, id: &str) -> Result<Value> {
        let request = Request::write("POST", format!("/requests/{}/cancel", segment(id)), Some(&json!({})));
        self.request_record(request).await
    }

    pub(crate) async fn remove_failed_request(&self, id: &str) -> Result<&'static str> {
        let request = Request::write("DELETE", format!("/requests/{}", segment(id)), None);
        match self.send(request).await {
            Ok(_) => Ok("removed"),
            Err(error) if error.answered(409) || error.answered(404) => Ok("changed"),
            Err(error) => Err(error),
        }
    }
}

impl RequestAccess<'_> {
    pub(crate) async fn watchlist_titles(&self) -> Result<Vec<Value>> {
        let mut titles = vec![];
        let mut seen = HashSet::new();
        let mut cursor = None;
        while seen.len() < 100 {
            let mut query = Params::default();
            query.add("limit",50);
            query.optional("cursor",cursor.as_deref());
            let data = self.get(query.path("/watchlist/titles")).await?;
            for row in array(&data["items"])? {
                if !matches!(row["media_type"].as_str(),Some("movie" | "series")) || row["tmdb_id"].as_u64().unwrap_or(0) == 0 {
                    return Err(Error::invalid())
                }
                let mut title = suggestion(row);
                title["inWatchlist"] = true.into();
                title["watchlistStatus"] = row["status"].clone();
                titles.push(title);
            }
            if data["page"]["has_more"] == false { return Ok(titles) }
            let Some(next) = nonempty(&data["page"]["next_cursor"]) else { break };
            if !seen.insert(next.to_owned()) { break }
            cursor = Some(next.to_owned());
        }
        Err(Error::invalid())
    }

    pub(crate) async fn change_watchlist_title(&self, item: &Value, on: bool) -> Result<()> {
        if !matches!(item["mediaType"].as_str(),Some("movie" | "series")) || item["tmdbId"].as_u64().unwrap_or(0) == 0 {
            return Err(Error::invalid())
        }
        let path = format!("/watchlist/titles/{}",route(item));
        self.send(Request::write(if on { "PUT" } else { "DELETE" },path,None).without_replay()).await?;
        Ok(())
    }

    pub(crate) async fn season_offer(&self, id: &str, library: Option<&str>) -> Result<Value> {
        let mut params = Params::default();
        params.optional("library_id",library);
        self.get(params.path(&format!("/catalog/items/{}/request-state",segment(id)))).await
    }

    pub(crate) async fn follow_season(&self, id: &str, tmdb: u64, on: bool) -> Result<()> {
        let mut query = Params::default();
        query.add("catalog_season_id",id);
        let path = query.path(&format!("/requests/follows/series/{tmdb}"));
        self.send(Request::write(if on { "PUT" } else { "DELETE" },path,None).without_replay()).await?;
        Ok(())
    }
}

#[cfg(test)]
mod poster_metadata_tests {
    use super::*;

    #[test]
    fn request_suggestions_keep_only_valid_badge_metadata() {
        let film = suggestion(&json!({"vote_average":7.8,"content_rating":" PG-13 "}));
        assert_eq!(film["voteAverage"],7.8);
        assert_eq!(film["contentRating"],"PG-13");
        for bad in [json!({}),json!({"vote_average":"7.2","content_rating":13}),
            json!({"vote_average":-1,"content_rating":"  "}),
            json!({"vote_average":11,"content_rating":"PG\n13"}),
            json!({"vote_average":null,"content_rating":"a".repeat(257)})] {
            let item = suggestion(&bad);
            assert!(item.get("voteAverage").is_none());
            assert!(item.get("contentRating").is_none());
            assert_eq!(item["requestable"],false);
        }
    }
}
