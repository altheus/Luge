//! Read a single catalog page per request. A continuation belongs to the same
//! viewer, sort and filter. The pages can cancel between reads or renew once.
use super::{Access, Client, Failure, Profile, Request, Result, encoded, personal::List, segment};
use serde::Deserialize;
use serde_json::{json, Value};

const TITLE: &str = "/catalog/items/:id";
const CATALOG: &str = "/catalog";
const SEASONS: &str = "/catalog/series/:id/seasons";
const EPISODES: &str = "/catalog/series/:id/seasons/:season/episodes";
const MISSING: &str = "/catalog/items/:id/unavailable-episodes";
const MISSING_CAP: &str = "/capabilities/unavailable-episodes";

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub(super) enum Operation {
    CatalogItem { access: String, profile: Profile, id: String, library: Option<String>, #[serde(default, rename = "logoWidth")] logo_width: bool },
    Seasons { access: String, profile: Profile, id: String, library: Option<String> },
    Episodes { access: String, profile: Profile, id: String, season: u32, library: Option<String> },
    UnavailableEpisodes { access: String, profile: Profile, id: String, library: Option<String> },
    UnavailableEpisodesCapability { access: String, profile: Profile },
    PersonalPage { access: String, profile: Profile, list: List, cursor: Option<String>, #[serde(default, rename = "logoWidth")] logo_width: bool },
    Filmography { access: String, profile: Profile, id: String, view: View, cursor: Option<String>, #[serde(default, rename = "logoWidth")] logo_width: bool },
    FilmographyCount { access: String, profile: Profile, id: String, kind: Option<Kind> },
}

#[derive(Deserialize)]
pub(super) struct View { sort: Sort, #[serde(rename = "type")] kind: Option<Kind> }
#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Sort { Newest, Title }
#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Kind { Movie, Series }

pub(super) fn scoped(mut url: String, library: Option<String>) -> String {
    if let Some(library) = library.filter(|s| !s.is_empty()) {
        url.push_str("?library_id=");
        url.push_str(&encoded(&library));
    }
    url
}

fn films(id: &str, sort: Option<Sort>, kind: Option<Kind>) -> Result<String> {
    let person = segment(CATALOG, id)?;
    let selection = match sort {
        Some(Sort::Newest) => "sort=-release_date&limit=60",
        Some(Sort::Title) => "sort=title&limit=60",
        None => "limit=1",
    };
    let filter = match kind { Some(Kind::Movie) => "&type=movie", Some(Kind::Series) => "&type=series", None => "" };
    Ok(format!("{CATALOG}?source=person&person_id={person}&{selection}{filter}"))
}

fn add_logo_width(url: &mut String, logo_width: bool) {
    if logo_width { url.push_str(&format!("&logo_width={}", crate::TITLE_LOGO_WIDTH)); }
}

impl Client<'_> {
    pub(super) fn catalog(&self, op: Operation) -> Result<Value> {
        use Operation::*;
        match op {
            CatalogItem { access, profile, id, library, logo_width } => self.item(Access::Viewer(&access, &profile), &id, library, None, logo_width),
            Seasons { access, profile, id, library } => {
                let url = format!("/catalog/series/{}/seasons", segment(SEASONS, &id)?);
                self.episodes_or_seasons(SEASONS, scoped(url, library), Access::Viewer(&access, &profile))
            }
            Episodes { access, profile, id, season, library } => {
                let url = format!("/catalog/series/{}/seasons/{season}/episodes", segment(EPISODES, &id)?);
                self.episodes_or_seasons(EPISODES, scoped(url, library), Access::Viewer(&access, &profile))
            }
            UnavailableEpisodes { access, profile, id, library } => {
                let url = format!("/catalog/items/{}/unavailable-episodes", segment(MISSING, &id)?);
                self.episodes_or_seasons(MISSING, scoped(url, library), Access::Viewer(&access, &profile))
            }
            UnavailableEpisodesCapability { access, profile } => {
                match self.json(MISSING_CAP, MISSING_CAP, Request::Get, Access::Viewer(&access, &profile)) {
                    Ok(reply) => Ok(json!(reply["state"] == "available" && reply["allowed"] != false)),
                    Err(err) if err.status == 404 => Ok(Value::Bool(false)),
                    Err(err) => Err(err),
                }
            }
            PersonalPage { access, profile, list, cursor, logo_width } => {
                let path = match list {
                    List::Watchlist => "/watchlist",
                    List::Favorites => "/favorites",
                    List::NotInterested => "/not-interested",
                };
                let mut url = format!("{path}?limit=200");
                add_logo_width(&mut url, logo_width);
                self.catalog_page(path, url, cursor, Access::Viewer(&access, &profile))
            }
            Filmography { access, profile, id, view, cursor, logo_width } => {
                let mut url = films(&id, Some(view.sort), view.kind)?;
                add_logo_width(&mut url, logo_width);
                self.catalog_page(CATALOG, url, cursor, Access::Viewer(&access, &profile))
            }
            FilmographyCount { access, profile, id, kind } => {
                let url = films(&id, None, kind)?;
                let data = self.json(CATALOG, &url, Request::Get, Access::Viewer(&access, &profile))?;
                Ok(json!(data["total"].as_u64().unwrap_or_default()))
            }
        }
    }

    // Both endpoints are full collections. The wire records carry progress,
    // spans and edition details that the common card mapper also needs.
    pub(super) fn item(&self, viewer: Access<'_>, id: &str, library: Option<String>, photo: Option<u16>, logo: bool) -> Result<Value> {
        let mut url = scoped(format!("/catalog/items/{}", segment(TITLE, id)?), library);
        if let Some(width) = photo {
            url.push(if url.contains('?') { '&' } else { '?' });
            url.push_str(&format!("photo_width={width}"));
        }
        if logo {
            url.push(if url.contains('?') { '&' } else { '?' });
            url.push_str(&format!("logo_width={}", crate::TITLE_LOGO_WIDTH));
        }
        let item = self.json(TITLE, &url, Request::Get, viewer)?;
        let key = if item["content_id"].is_null() { &item["id"] } else { &item["content_id"] };
        if !super::valid_id(&super::id(key)) { return Err(Failure::invalid(TITLE)) }
        Ok(item)
    }

    fn episodes_or_seasons(&self, path: &'static str, url: String, viewer: Access<'_>) -> Result<Value> {
        let mut reply = self.json(path, &url, Request::Get, viewer)?;
        match reply.get_mut("items") {
            Some(Value::Array(items)) if items.iter().all(Value::is_object) => Ok(Value::Array(std::mem::take(items))),
            _ => Err(Failure::invalid(path)),
        }
    }

    fn catalog_page(&self, path: &'static str, mut url: String, cursor: Option<String>, viewer: Access<'_>) -> Result<Value> {
        if let Some(cursor) = &cursor {
            url.push_str("&cursor=");
            url.push_str(&encoded(cursor));
        }
        let mut got = self.json(path, &url, Request::Get, viewer)?;
        // An older server may return the whole list as an array.
        let items = if got.is_array() { got.take() } else if got["items"].is_array() { got["items"].take() }
            else { return Err(Failure::invalid(path)) };
        let mut page = json!({});
        page["items"] = items;
        if let Some(paging) = got.get("page").filter(|p| !p.is_null()) {
            let more = paging["has_more"].as_bool().ok_or_else(|| Failure::invalid(path))?;
            if more {
                let next = paging["next_cursor"].as_str().filter(|s| !s.is_empty() && Some(*s) != cursor.as_deref())
                    .ok_or_else(|| Failure::invalid(path))?;
                page["nextCursor"] = json!(next);
            }
        }
        Ok(page)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::Answer;

    fn read(command: Value, route: &str, status: u16, reply: Value) -> Result<Value> {
        let client = Client { server: "https://silo.test/root", send: &|method, url, headers, body| {
            assert_eq!(url, format!("https://silo.test/root/api/v2{route}"));
            assert_eq!((method, body), ("GET", ""));
            for expected in ["Authorization: Bearer account", "X-Profile-Id: p3", "X-Profile-Token: verified"] {
                assert!(headers.lines().any(|header| header == expected));
            }
            Some(Answer { status, heads: vec![("Content-Type".into(), "application/json".into())], body: reply.to_string().into_bytes() })
        }};
        let mut input = json!({"access": "account", "profile":{"id":"p3", "token":"verified"}});
        input.as_object_mut().unwrap().extend(command.as_object().unwrap().clone());
        let super::super::Operation::Catalog(op) = serde_json::from_value(input).unwrap() else { panic!("wrong client") };
        client.catalog(op)
    }

    #[test]
    fn episode_collections_keep_the_viewer_library_specials_and_multi_episode_files() {
        let series = "series:7/bonus";
        let list = json!({"op":"seasons","id":series,"library":"4&5"});
        let path = "/catalog/series/series%3A7%2Fbonus/seasons?library_id=4%265";
        let seasons = json!([{"season_number":0,"is_specials":true,"play_content_id":"e1","user_data":{"watched_count":1}}]);
        assert_eq!(read(list, path, 200, json!({"items":seasons})).ok(), Some(seasons));
        let episodes = json!({"op":"episodes","id":series,"season":0,"library":"4&5"});
        let path = "/catalog/series/series%3A7%2Fbonus/seasons/0/episodes?library_id=4%265";
        let rows = json!([{"content_id":"e1","episode_number":1,"episode_number_end":3,"spanned_episodes":[{"content_id":"e2"}]}]);
        assert_eq!(read(episodes.clone(), path, 200, json!({"items":rows})).ok(), Some(rows));
        assert_eq!(read(episodes.clone(), path, 401, json!({})).unwrap_err().status, 401);
        for invalid in [json!({"items":[null]}), json!({"items":{}}), json!({})] {
            assert!(read(episodes.clone(), path, 200, invalid).is_err());
        }
        for id in ["", ".", ".."] {
            assert!(read(json!({"op":"episodes","id":id,"season":1}), "must not send", 200, json!({})).is_err());
        }
    }

    #[test]
    fn unavailable_episodes_use_the_season_id_and_only_a_missing_capability_is_legacy() {
        let cap = json!({"op":"unavailableEpisodesCapability"});
        for (reply, available) in [(json!({"state":"available"}),true), (json!({"state":"available","allowed":false}),false), (json!({"state":"disabled"}),false)] {
            assert_eq!(read(cap.clone(), MISSING_CAP, 200, reply).ok(), Some(json!(available)));
        }
        assert_eq!(read(cap.clone(), MISSING_CAP, 404, json!({})).ok(), Some(json!(false)));
        for status in [401, 403, 503] {
            assert_eq!(read(cap.clone(), MISSING_CAP, status, json!({})).unwrap_err().status, status);
        }
        let op = json!({"op":"unavailableEpisodes","id":"s/1","library":"a+"});
        let path = "/catalog/items/s%2F1/unavailable-episodes?library_id=a%2B";
        assert_eq!(read(op.clone(), path, 200, json!({"items":[]})).ok(), Some(json!([])));
        assert_eq!(read(op, path, 404, json!({})).unwrap_err().status, 404);
    }

    #[test]
    fn list_reads_keep_order_and_round_trip_opaque_cursors() {
        for list in ["watchlist", "favorites"] {
            let mut query = json!({"op":"personalPage", "list":list});
            let path = format!("/{list}?limit=200");
            let cursor = "a/+b=&";
            let page = json!({"items":[{"content_id":"b"},{"content_id":"a"}],"page":{"has_more":true,"next_cursor":cursor}});
            let first = read(query.clone(), &path, 200, page.clone()).ok().expect("a catalog response");
            assert_eq!(first, json!({"items":page["items"],"nextCursor":cursor}));
            query["cursor"] = first["nextCursor"].clone();
            let next = format!("{path}&cursor=a%2F%2Bb%3D%26");
            assert!(read(query.clone(), &next, 200, page).is_err());
            assert_eq!(read(query.clone(), &next, 403, json!({})).unwrap_err().status, 403);
            let final_page = read(query, &next, 200, json!({"items":[],"page":{"has_more":false}})).ok().expect("a catalog response");
            assert_eq!(final_page, json!({"items":[]}));
        }
    }

    #[test]
    fn a_legacy_array_is_whole_but_a_missing_continuation_is_an_error() {
        let query = json!({"op":"personalPage", "list":"watchlist"});
        let get = |data| read(query.clone(), "/watchlist?limit=200", 200, data);
        assert_eq!(get(json!([{"id":"a"}])).ok().expect("a catalog response"), json!({"items":[{"id":"a"}]}));
        for data in [json!({"page":{"has_more":false}}), json!({"items":[],"page":{"has_more":true}}),
            json!({"items":[],"page":{"has_more":true,"next_cursor":""}}), json!({"items":[],"page":{"has_more":"false"}})] {
            assert!(get(data).is_err());
        }
    }

    #[test]
    fn a_persons_filmography_is_sorted_filtered_and_counted_on_the_server() {
        let rows = json!({"items":[{"id":"film"}]});
        let path = "/catalog?source=person&person_id=p%3A7";
        let all = json!({"op":"filmography","id":"p:7","view":{"sort":"newest"}});
        assert_eq!(read(all, &format!("{path}&sort=-release_date&limit=60"), 200, rows.clone()).ok().expect("a catalog response"), rows);
        let more = json!({"op":"filmography","id":"p:7","view":{"sort":"title","type":"series"},"cursor":"a+b"});
        assert_eq!(read(more, &format!("{path}&sort=title&limit=60&type=series&cursor=a%2Bb"), 200, rows.clone()).ok().expect("a catalog response"), rows);
        let count = json!({"op":"filmographyCount","id":"p:7","kind":"movie"});
        assert_eq!(read(count, &format!("{path}&limit=1&type=movie"), 200, json!({"total":57})).ok().expect("a catalog response"), 57);
    }

    #[test]
    fn logo_width_is_used_for_catalog_item_metadata() {
        let logo = "/fixture/logo/880%2B.webp?opaque=a%2Bb%2F";
        let result = read(json!({"op":"catalogItem","id":"fixture","logoWidth":true}),
            "/catalog/items/fixture?logo_width=880", 200,
            json!({"id":"fixture","logo_url":logo})).ok().expect("a catalog response");
        assert_eq!(result["logo_url"], logo);
    }

    #[test]
    fn logo_width_stays_on_paged_personal_and_filmography_reads() {
        for (operation, path) in [
            (json!({"op":"personalPage","list":"favorites","cursor":"a/+","logoWidth":true}),
                "/favorites?limit=200&logo_width=880&cursor=a%2F%2B"),
            (json!({"op":"filmography","id":"7","view":{"sort":"title"},"logoWidth":true}),
                "/catalog?source=person&person_id=7&sort=title&limit=60&logo_width=880"),
        ] {
            let result = read(operation, path, 200,
                json!({"items":[{"logo_url":"/fixture/logo/880"}]})).ok().expect("a catalog response");
            assert_eq!(result["items"][0]["logo_url"], "/fixture/logo/880");
        }
    }

    #[test]
    fn a_title_keeps_its_library_episodes_and_play_target() {
        let title = json!({"op":"catalogItem", "id":"a/b", "library":"12&x"});
        let path = "/catalog/items/a%2Fb?library_id=12%26x";
        let data = json!({"content_id":"a/b","play_content_id":"e1","play_season_number":0,"episode_labels":{"special":true}});
        assert_eq!(read(title.clone(), path, 200, data.clone()).ok().expect("a catalog response"), data);
        assert!(read(title.clone(), path, 200, json!({})).is_err());
        assert_eq!(read(title, path, 401, json!({})).unwrap_err().status, 401);
        for id in ["", ".", "..", "  "] {
            assert!(read(json!({"op":"catalogItem","id":id}), "must not send", 200, json!({})).is_err());
        }
    }
}
