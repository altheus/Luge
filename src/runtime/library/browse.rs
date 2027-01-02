//! Catalog, collection, history and Home rows. The browse scope and the
//! library carried by an individual card can differ on the same Home row.
use super::{array, cards::{catalog_card, in_library, set_card_backdrop}, key, list, nonempty, ordered, project,
            segment, together, Library, Params};
use crate::{runtime::client::{Error, Request, Result}, TITLE_LOGO_WIDTH};
use serde_json::{json, Value};
use std::collections::HashMap;

const HOME_HERO: &[(&str, u32)] = &[("poster", 188), ("backdrop", 1280), ("logo", TITLE_LOGO_WIDTH)];
const HERO: &[(&str, u32)] = &[("poster", 188), ("backdrop", 1920), ("logo", TITLE_LOGO_WIDTH)];

pub(crate) fn catalog_page(data: &Value, library: Option<&str>, cursor: Option<&str>) -> Result<Value> {
    let page = &data["page"];
    let next = nonempty(&page["next_cursor"]);
    if !page.is_null() && (page["has_more"] != next.is_some() || (next.is_some() && next == cursor)) {
        return Err(Error::Plain("This list has changed. Open it again."));
    }
    let items = array(&data["items"])?.iter().map(catalog_card)
        .filter(|item| nonempty(&item["Id"]).is_some()).collect();
    let mut result = json!({});
    result["items"] = in_library(Value::Array(items), library);
    if let Some(sort) = data.get("effective_sort") { result["effectiveSort"] = sort.clone(); }
    if let Some(next) = next { result["nextCursor"] = next.into(); }
    Ok(result)
}

fn scope_params(library: Option<i64>, scope: &Value) -> Params {
    let mut params = Params::default();
    params.add("source", scope["source"].as_str().unwrap_or("query"));
    params.optional("collection_id", scope["collectionId"].as_str());
    if let Some(id) = library { params.add("library_id", id); }
    params
}

// These grids consume items and the continuation token, never the exact count.
// Ask only catalog endpoints to skip it. History has its own keyset endpoint.
// Options use the page's camelCase scope and the wire groups from query_groups.
fn library_request(library: Option<i64>, options: &Value, art: &Params) -> Request {
    let scope = &options["scope"];
    let kind = options["type"].as_str().map(str::to_lowercase);
    let limit = options["limit"].as_u64().unwrap_or(100);
    let sort = options["sort"].as_str().unwrap_or("title");
    let order = options["order"].as_str().unwrap_or("asc");
    let cursor = options["cursor"].as_str();
    let letter = options["letter"].as_str();
    if !list(&options["groups"]).is_empty() {
        let mut body = json!({"source":scope["source"].as_str().unwrap_or("query"),
            "limit":limit, "skip_total":true, "groups":options["groups"],
            "match":options["match"].as_str().unwrap_or("all")});
        if let Some(id) = library { body["library_id"] = id.to_string().into(); }
        if let Some(id) = scope.get("collectionId") { body["collection_id"] = id.clone(); }
        if let Some(kind) = kind { body["type"] = kind.into(); }
        if let Some(cursor) = cursor { body["cursor"] = cursor.into(); }
        if let Some(letter) = letter { body["name_prefix"] = letter.into(); }
        if sort != "collection" {
            body["sort"] = sort.into();
            if !sort.is_empty() { body["order"] = order.into(); }
        }
        Request::write("POST", art.path("/catalog/query"), Some(&body))
    } else {
        let mut params = scope_params(library, scope);
        params.optional("type", kind.as_deref());
        params.add("limit", limit);
        params.add("skip_total", true);
        params.optional("cursor", cursor);
        params.optional("name_prefix", letter);
        if sort != "collection" {
            let prefix = if order == "desc" && !sort.is_empty() { "-" } else { "" };
            params.add("sort", format!("{prefix}{sort}"));
        }
        params.append(art);
        Request::get(params.path("/catalog"))
    }
}

fn box_set(row: &Value) -> Value {
    let mut result = project(row, &[
        ("title","title"), ("movie_count","movieCount"), ("played_count","playedCount"),
        ("overview","overview"), ("first_year","firstYear"), ("last_year","lastYear"),
        ("poster_url","posterUrl"), ("backdrop_url","backdropUrl"), ("poster_thumbhash","posterThumbhash"),
    ]);
    result["id"] = key(&row["id"]).into();
    result["libraryId"] = key(&row["library_id"]).into();
    result
}

fn collections(rows: &Value) -> Vec<Value> {
    list(rows).iter().filter_map(|row| {
        let id = key(&row["id"]);
        if id.is_empty() { return None }
        let mut card = project(row, &[("source","source"), ("item_count","itemCount")]);
        match row["source"].as_str()? {
            "user" => {}
            "library" => {
                let library = key(&row["library_id"]).trim().parse::<i64>().ok()?;
                if library <= 0 { return None }
                card["libraryId"] = library.into();
            }
            _ => return None,
        }
        let mut item = project(row, &[("title","Name"), ("poster_url","PosterUrl"),
            ("poster_thumbhash","PosterThumbhash"), ("backdrop_url","BackdropUrl"),
            ("backdrop_thumbhash","BackdropThumbhash")]);
        item["Id"] = id.into();
        item["CollectionCard"] = card;
        Some(item)
    }).collect()
}

pub(in crate::runtime) fn rail_root(library: Option<i64>) -> String {
    library.map_or_else(|| "/home".to_owned(), |id| format!("/library/{id}"))
}

fn rail(section: &Value, library: Option<i64>, page: &Value, small: Option<&Value>) -> Result<Value> {
    let section_id = key(&section["id"]);
    if !page["id"].is_null() && key(&page["id"]) != section_id {
        return Err(Error::Plain("The row changed."));
    }
    let assigned = library.map(|id| id.to_string()).or_else(|| {
        [&page["library_id"], &section["library_id"]].into_iter()
            .find(|v| !v.is_null()).map(key)
    });
    let mut items = if section["section_type"] == "collection_posters" {
        Value::Array(collections(&page["collections"]))
    } else {
        catalog_page(page, assigned.as_deref(), None)?["items"].take()
    };
    if let Some(small) = small.filter(|v| !v.is_null()) {
        let mut art = HashMap::new();
        for row in array(&small["items"])? {
            let card = catalog_card(row);
            let flag = card["BackdropIsEpisodeStill"].as_bool();
            art.insert(key(&card["Id"]), (card["BackdropUrl"].clone(), flag));
        }
        for item in items.as_array_mut().ok_or_else(Error::invalid)? {
            if let Some((url, flag)) = art.get(&key(&item["Id"])) {
                if let Some(url) = nonempty(url) { set_card_backdrop(item, url, *flag); }
            }
        }
    }
    let mut result = project(section, &[("title","title"), ("featured","featured"), ("section_type","sectionType")]);
    let id = library.map_or_else(|| section_id.clone(), |n| format!("{n}-{section_id}"));
    result["id"] = id.into();
    result["sectionId"] = section_id.into();
    result["libraryId"] = json!(library);
    if let Some(assigned) = assigned { result["cardLibraryId"] = assigned.into(); }
    result["items"] = items;
    Ok(result)
}

// Wait for the active viewer check before consulting the current snapshot.
// Only an unavailable progress section may borrow cards from its previous read.
pub(crate) struct SectionRead(Vec<(Value, Result<Value>)>);

impl SectionRead {
    pub(crate) fn finish(self, prior: Option<&[Value]>) -> Result<(Vec<Value>, bool)> {
        let mut filled = vec![];
        let mut first_error = None;
        for (section, reply) in self.0 {
            match reply {
                Ok(row) if !list(&row["items"]).is_empty() => filled.push(row),
                Ok(_) => {}
                Err(error) => {
                    if matches!(error, Error::Network) || matches!(error.status(), Some(408 | 429 | 500..=599)) {
                        let id = key(&section["id"]);
                        let library = &section["library_id"];
                        if let Some(row) = prior.unwrap_or_default().iter().find(|row|
                            !id.is_empty() && row["id"] == id && row["sectionType"] == section["section_type"]
                            && crate::runtime::catalog::home::is_progress_row(row)
                            && (library.is_null() || row["cardLibraryId"] == key(library))) {
                            filled.push(row.clone());
                        }
                    }
                    first_error.get_or_insert(error);
                }
            }
        }
        if filled.is_empty() && prior.is_none() {
            if let Some(error) = first_error { return Err(error) }
        }
        Ok((filled, first_error.is_some()))
    }
}

impl Library {
    pub(crate) async fn get_library_items_page(&self, library: Option<i64>, options: &Value) -> Result<Value> {
        let art = self.artwork_width_params(&[("poster", 256), ("logo", TITLE_LOGO_WIDTH)]).await?;
        let request = library_request(library, options, &art);
        let data = self.client.request(&self.who, request).await?;
        catalog_page(&data, library.map(|n| n.to_string()).as_deref(), options["cursor"].as_str())
    }

    async fn listing(&self, path: &str, mut params: Params, cursor: Option<&str>, library: Option<&str>) -> Result<Value> {
        params.add("limit", 100);
        if path == "/catalog" {
            params.add("skip_total", true);
        }
        params.optional("cursor", cursor);
        params.append(&self.artwork_width_params(&[("poster", 272), ("logo", TITLE_LOGO_WIDTH)]).await?);
        let data = self.get(params.path(path)).await?;
        catalog_page(&data, library, cursor)
    }

    pub(crate) async fn get_history_page(&self, cursor: Option<&str>) -> Result<Value> {
        self.listing("/history", Params::default(), cursor, None).await
    }

    pub(crate) async fn remove_history_item(&self, id: &str) -> Result<()> {
        if id.trim().is_empty() { return Err(Error::invalid()) }
        let body = json!({"targets":[{"content_id":id,"scope":"item"}]});
        let request = Request::write("POST", "/history/remove", Some(&body)).without_replay();
        self.client.request(&self.who, request).await?;
        Ok(())
    }

    pub(crate) async fn save_collection_sort(&self, scope: &Value, field: &str, order: &str) -> Result<()> {
        let kind = match key(&scope["source"]).as_str() {
            "user_collection" => "user",
            "library_collection" => "library",
            _ => return Err(Error::invalid()),
        };
        let id = nonempty(&scope["collectionId"]).ok_or_else(Error::invalid)?;
        let caps = self.get("/collections/capabilities").await?;
        if caps["allowed"] != true || caps["collection_sort_preferences"] != true ||
            !list(&caps["sort_preference_kinds"]).iter().any(|entry| entry == kind) {
            return Err(Error::Plain("This profile can’t save a collection order."))
        }
        let path = "/collections/sort-preference";
        let request = if field == "collection" {
            let mut query = Params::default();
            query.add("collection_kind",kind);
            query.add("collection_id",id);
            Request::write("DELETE",query.path(path),None)
        } else {
            let body = json!({"collection_kind":kind,"collection_id":id,"field":field,"order":order});
            Request::write("PUT",path,Some(&body))
        };
        self.client.request(&self.who,request).await?;
        Ok(())
    }

    pub(crate) async fn get_section_browse_page(&self, row: &Value, cursor: Option<&str>) -> Result<Value> {
        let library = row["libraryId"].as_i64();
        let card_library = nonempty(&row["cardLibraryId"]).map(str::to_owned)
            .or_else(|| library.map(|id| id.to_string()));
        let mut params = Params::default();
        params.add("source", "section");
        params.optional("section_id", row["sectionId"].as_str());
        params.add("scope", if library.unwrap_or(0) == 0 { "home" } else { "library" });
        if let Some(id) = library { params.add("library_id", id); }
        self.listing("/catalog", params, cursor, card_library.as_deref()).await
    }

    pub(crate) async fn get_catalog_filter_options(&self, library: Option<i64>, scope: &Value) -> Result<Value> {
        let data = self.get(scope_params(library, scope).path("/catalog/filters")).await?;
        if !data.is_object() { return Err(Error::invalid()) }
        let mut result = json!({});
        for (from, to) in [
            ("genres","genres"), ("networks","networks"), ("countries","countries"), ("studios","studios"),
            ("content_ratings","contentRatings"), ("original_languages","originalLanguages"),
            ("authors","authors"), ("narrators","narrators"), ("series","series"),
        ] {
            result[to] = json!(list(&data[from]));
        }
        for (from, to) in [("resolutions","resolutions"), ("audio_languages","audioLanguages"),
                          ("subtitle_languages","subtitleLanguages")] {
            result[to] = json!(list(&data["technical"][from]));
        }
        Ok(result)
    }

    pub(crate) async fn get_ratings_capability(&self) -> Result<Value> {
        let data = self.get("/capabilities/ratings").await?;
        let sources: Vec<_> = array(&data["sources"])?.iter().map(|row| &row["source"]).collect();
        Ok(json!({"sources":sources}))
    }

    pub(crate) async fn search_capabilities(&self) -> Result<Value> {
        let caps = self.get("/catalog/search/capabilities").await?;
        if !caps.is_object() || ["video_with_episodes_scope","people_media_scope"].iter()
            .any(|k| caps.get(*k).is_some_and(|v| !v.is_boolean())) { return Err(Error::invalid()) }
        Ok(caps)
    }

    pub(crate) async fn search_params(&self, query: &str, media_type: &str) -> Result<Params> {
        let mut params = self.artwork_width_params(&[("poster", 282), ("logo", TITLE_LOGO_WIDTH)]).await?;
        params.add("type", media_type);
        params.add("source", "query");
        params.add("q", query);
        params.add("limit", 100);
        params.add("skip_total", true);
        Ok(params)
    }

    pub(crate) async fn search_page(&self, mut params: Params, cursor: Option<&str>) -> Result<Value> {
        params.optional("cursor",cursor);
        let data = self.get(params.path("/catalog")).await?;
        catalog_page(&data, None, cursor)
    }

    pub(crate) async fn get_box_set(&self, id: &str, library: &str) -> Result<Value> {
        let mut params = Params::default();
        params.add("library_id", library);
        self.add_known_logo_width(&mut params);
        let data = self.get(params.path(&format!("/catalog/box-sets/{}", segment(id)))).await?;
        let mut result = box_set(&data);
        result["items"] = catalog_page(&data, Some(library), None)?["items"].take();
        Ok(result)
    }

    pub(crate) async fn search_box_sets(&self, query: &str) -> Result<Value> {
        let mut params = Params::default();
        params.add("q", query);
        params.add("limit", 10);
        let data = self.get(params.path("/catalog/box-sets")).await?;
        Ok(Value::Array(array(&data["items"])?.iter().map(|row| {
            let mut item = project(row, &[("title","Name"), ("poster_url","PosterUrl"),
                ("poster_thumbhash","PosterThumbhash"), ("backdrop_url","BackdropUrl")]);
            item["Id"] = format!("box:{}:{}", key(&row["library_id"]), key(&row["id"])).into();
            item["BoxSet"] = box_set(row);
            item
        }).collect()))
    }

    async fn section(&self, root: &str, library: Option<i64>, section: &Value, widths: &Params) -> Result<Value> {
        let id = segment(&key(&section["id"]));
        let path = format!("{root}/sections/{id}/items");
        let wide = section["featured"] == true || section["section_type"] == "continue_watching";
        let small = async {
            if wide && widths.has("backdrop_width") {
                Ok(self.get(format!("{path}?backdrop_width=368")).await.ok())
            } else { Ok(None) }
        };
        let (page, preview) = together(self.get(widths.path(&path)), small).await?;
        rail(section, library, &page, preview.as_ref())
    }

    async fn rails(&self, library: Option<i64>) -> Result<SectionRead> {
        let root = rail_root(library);
        let (layout, widths) = together(self.get(format!("{root}/layout")), self.artwork_width_params(if library.is_none() { HOME_HERO } else { HERO })).await?;
        // Only individual sections settle independently. Their errors are data
        // until we know whether the layout has any populated rows.
        let rows = ordered(array(&layout["sections"])?.iter().map(|s| {
            let read = self.section(&root, library, s, &widths);
            async move { Ok(read.await) }
        })).await?;
        self.client.check(&self.who)?;
        Ok(SectionRead(array(&layout["sections"])?.iter().cloned().zip(rows).collect()))
    }

    pub(crate) async fn home_sections(&self) -> Result<SectionRead> {
        self.rails(None).await
    }

    pub(crate) async fn get_home_rails(&self) -> Result<Value> {
        Ok(Value::Array(self.home_sections().await?.finish(None)?.0))
    }

    pub(crate) async fn get_libraries_rails(&self, libraries: &[Value]) -> Result<Value> {
        let ids = libraries.iter().map(|l| l["id"].as_i64().ok_or_else(Error::invalid))
            .collect::<Result<Vec<_>>>()?;
        let groups = ordered(ids.into_iter().map(|id| async move {
            Ok(self.rails(Some(id)).await?.finish(None)?.0)
        })).await?;
        self.client.check(&self.who)?;
        Ok(Value::Array(groups.into_iter().flatten().collect()))
    }

    pub(crate) async fn get_for_you_rails(&self) -> Result<Value> {
        let mut params = self.artwork_width_params(HERO).await?;
        params.add("limit", 20);
        let data = self.get(params.path("/recommendations/for-you/rows")).await?;
        let mut rows = vec![];
        for (index, row) in array(&data["items"])?.iter().enumerate() {
            let mut result = project(row, &[("title","title")]);
            result["id"] = format!("{}-{index}", key(&row["type"])).into();
            result["items"] = catalog_page(row, None, None)?["items"].take();
            rows.push(result);
        }
        Ok(Value::Array(rows))
    }

    pub(crate) async fn undo_home_dismissal(&self, surface: &str, id: &str) -> Result<()> {
        if id.is_empty() || !matches!(surface, "next_up" | "continue_watching") { return Err(Error::invalid()) }
        let path = format!("{}/dismissals/{surface}/{}", rail_root(None), segment(id));
        self.client.request(&self.who, Request::write("DELETE", path, None)).await?;
        Ok(())
    }

    pub(crate) async fn dismiss_home_item(&self, surface: &str, id: &str, anchor: &str) -> Result<()> {
        let body = match surface {
            "next_up" => json!({"series_id":anchor}),
            "continue_watching" => json!({"progress_updated_at":anchor}),
            _ => return Err(Error::invalid()),
        };
        let path = format!("{}/dismissals/{surface}/{}", rail_root(None), segment(id));
        self.client.request(&self.who, Request::write("PUT", path, Some(&body))).await?;
        Ok(())
    }
}
