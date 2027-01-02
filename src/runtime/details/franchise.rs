//! Movie box sets belong to one library and the current viewer's title visit.
use super::{list, text, Page, Result, Value};
use crate::runtime::{
    library::{browse::catalog_page, segment, Params},
    titles::cards::Cards,
};
use serde_json::json;
use std::collections::BTreeSet;

pub(super) struct BoxSet {
    title: String,
    library: String,
    id: String,
    pub(super) movies: Vec<Value>,
}

fn valid(id: &str) -> bool {
    !id.trim().is_empty() && !matches!(id, "." | "..")
        && !id.starts_with("request:") && !id.chars().any(char::is_control)
}

fn enabled(rows: &Value, scope: Option<&str>) -> BTreeSet<String> {
    list(rows).iter().filter(|row| row["boxSetsEnabled"] == true)
        .filter_map(|row| row["id"].as_u64().filter(|id| *id != 0).map(|id| id.to_string()))
        .filter(|id| scope.is_none_or(|library| library == id)).collect()
}

fn path(id: &str, scope: Option<&str>, logo_width: bool) -> String {
    let mut params = Params::default();
    if let Some(library) = scope { params.add("library_id", library); }
    if logo_width { params.add("logo_width", crate::TITLE_LOGO_WIDTH); }
    params.path(&format!("/catalog/items/{}/box-set", segment(id)))
}

impl BoxSet {
    fn parse(reply: &Value, id: &str, allowed: &BTreeSet<String>) -> Option<Self> {
        let set = &reply["box_set"];
        let library = set["library_id"].as_str()?;
        let title = set["title"].as_str()?.trim();
        let items = set["items"].as_array()?;
        if !allowed.contains(library) || title.is_empty() || items.len() < 2
            || set["movie_count"].as_u64()? != items.len() as u64
            || set["id"].as_str()?.parse::<i64>().ok()? <= 0 { return None }
        // Validate the entire answer before any display or card-cache mutation.
        let mut ids = BTreeSet::new();
        for row in items {
            let key = row["content_id"].as_str()?;
            if row["type"] != "movie" || !valid(key) || !ids.insert(key)
                || text(&row["title"]).trim().is_empty() { return None }
        }
        if !ids.contains(id) { return None }
        let mut page = catalog_page(set, Some(library), None).ok()?;
        let movies = std::mem::take(page["items"].as_array_mut()?);
        Some(Self { title: title.into(), library: library.into(), id: text(&set["id"]).into(), movies })
    }

    pub(super) fn row(&self, cards: &mut Cards, current: &str) -> Result<Value> {
        // Project each poster directly. A collection title must never trigger
        // Home's Continue Watching filtering or its card limit.
        let mut posters = Vec::with_capacity(self.movies.len());
        for movie in &self.movies {
            let mut card = cards.card(movie, false, false)?;
            if movie["Id"] == current { card["meta"] = "This film".into(); }
            posters.push(card);
        }
        let route = format!("boxset:{}:{}:{}", self.library, self.id, self.title);
        Ok(json!({"title":self.title, "wide":false, "cards":posters, "explore":["grid",route]}))
    }
}

impl Page {
    pub(super) fn read_franchise(&self, scope: Option<String>) {
        let page = self.clone();
        self.ui().spawn(async move {
            let found = page.franchise(scope.as_deref()).await;
            if !page.current() { return }
            {
                let mut title = page.title.borrow_mut();
                title.box_pending = false;
                title.franchise = found.map(|mut set| {
                    for mark in &title.confirmed {
                        for movie in &mut set.movies { mark.apply(movie); }
                    }
                    set
                });
            }
            page.draw();
        });
    }

    async fn franchise(&self, scope: Option<&str>) -> Option<BoxSet> {
        if !self.current() || !valid(&self.id) { return None }
        let api = self.ui().library(&self.who).ok()?;
        let read = api.viewer_libraries()?;
        let allowed = enabled(&read.wait().await.ok()?, scope);
        let current = || self.current() && api.viewer_libraries().is_some_and(|now| now.same(&read));
        if allowed.is_empty() || !current() { return None }
        let reply = self.ui().client().get(&self.who, path(&self.id, scope, api.knows_logo_width())).await.ok()?;
        if !current() { return None }
        BoxSet::parse(&reply, &self.id, &allowed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn franchise_uses_only_enabled_viewer_libraries_and_encodes_one_segment() {
        let rows = json!([{"id":7,"boxSetsEnabled":true},{"id":8},{"id":9,"boxSetsEnabled":false}]);
        assert_eq!(enabled(&rows, None), BTreeSet::from(["7".to_owned()]));
        assert!(enabled(&rows, Some("8")).is_empty());
        assert_eq!(path("a/b +", Some("7"), false), "/catalog/items/a%2Fb%20%2B/box-set?library_id=7");
        assert_eq!(path("m", None, false), "/catalog/items/m/box-set");
    }

    #[test]
    fn franchise_preserves_server_order_and_rejects_mixed_or_ambiguous_results() {
        let allowed = BTreeSet::from(["7".to_owned()]);
        let reply = json!({"box_set":{"id":"99","library_id":"7","title":"Saga","movie_count":2,
            "items":[{"content_id":"z","title":"Same","type":"movie"},
                     {"content_id":"a","title":"Same","type":"movie"}]}});
        let parse = |v: &Value| BoxSet::parse(v, "a", &allowed);
        let set = parse(&reply).unwrap();
        assert_eq!(set.movies[0]["Id"], "z");
        assert_eq!(set.movies[1]["LibraryId"], "7");
        assert!(parse(&json!({})).is_none());
        for (field, value) in [("/library_id", json!("8")), ("/movie_count", json!(3)),
            ("/items/0/type", json!("episode")), ("/items/0/content_id", json!("a")),
            ("/items/1/content_id", json!("other")), ("/items/0/content_id", json!("request:x"))] {
            let mut bad = reply.clone();
            *bad["box_set"].pointer_mut(field).unwrap() = value;
            assert!(parse(&bad).is_none());
        }
    }
}
