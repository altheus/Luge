//! Load only visible progress rows, in the same profile order as Home.
//! The caller owns the visit, including cancellation during a section read.
use super::{coordinate, list, text, Error, Play, ShelfKind, Value};
use crate::runtime::{catalog::layout, client::Session, library::{browse::rail_root, cards::catalog_card, segment}};

fn key(value: &Value) -> Option<String> {
    if let Some(n) = value.as_u64() { return Some(n.to_string()) }
    let id = value.as_str()?;
    (!id.trim().is_empty() && !matches!(id, "." | "..") && !id.chars().any(char::is_control))
        .then(|| id.to_owned())
}

fn card(raw: &Value, scope: Option<&str>, current: &Value) -> Option<Value> {
    if raw["hidden"] == true || raw["unreadable"] == true || raw["available"] == false { return None }
    let id = key(if raw["content_id"].is_null() { &raw["id"] } else { &raw["content_id"] })?;
    if current["Id"] == id || current["SeriesId"] == id { return None }
    let mut item = catalog_card(raw);
    match text(&item["Type"]) {
        "Movie" if raw["series_id"].is_null() || raw["series_id"] == "" => {}
        "Episode" if coordinate(&item).is_some() && key(&raw["series_id"]).is_some()
            && item["SeriesId"] != current["SeriesId"] => {}
        _ => return None,
    }
    let library = if raw["library_id"].is_null() { scope.map(str::to_owned) } else {
        let own = key(&raw["library_id"])?;
        if scope.is_some_and(|id| id != own) { return None }
        Some(own)
    };
    if let Some(id) = library { item["LibraryId"] = id.into(); }
    Some(item)
}

impl Play {
    pub(in crate::runtime::play) async fn load_deck(
        &self, who: &Session, current: &Value, valid: impl Fn() -> bool,
    ) -> Result<Vec<Value>, Error> {
        let client = self.ui.client();
        let check = || {
            if who.temporary() || !valid() { return Err(Error::Changed) }
            client.check(who)
        };
        check()?;
        let root = rail_root(None);
        let home = client.get(who, format!("{root}/layout")).await?;
        check()?;
        let local = layout::read_local(&self.ui.saved().store.borrow(), who.fields());
        let mut sections = Vec::new();
        for row in home["sections"].as_array().ok_or_else(Error::invalid)? {
            if !matches!(text(&row["section_type"]), "continue_watching" | "in_progress" | "next_up")
                || row["hidden"] == true || row["visible"] == false { continue }
            let id = key(&row["id"]).ok_or_else(Error::invalid)?;
            if list(&local["hidden"]).iter().any(|v| v == &id) { continue }
            let rank = list(&local["order"]).iter().position(|v| v == &id).unwrap_or(usize::MAX);
            sections.push((rank, id, row));
        }
        sections.sort_by_key(|s| s.0);
        let mut targets: Vec<Value> = vec![];
        for (_, id, row) in sections {
            check()?;
            let page = client.get(who, format!("{root}/sections/{}/items", segment(&id))).await?;
            check()?;
            if !page["id"].is_null() && key(&page["id"]).as_ref() != Some(&id) { return Err(Error::Changed) }
            let mut scope = None;
            for raw in [&row["library_id"], &page["library_id"]] {
                if raw.is_null() { continue }
                let library = key(raw).ok_or_else(Error::invalid)?;
                if scope.as_ref().is_some_and(|id| id != &library) { return Err(Error::Changed) }
                scope = Some(library);
            }
            for raw in page["items"].as_array().ok_or_else(Error::invalid)? {
                let Some(item) = card(raw, scope.as_deref(), current) else { continue };
                if targets.iter().any(|v| v["Id"] == item["Id"]) { continue }
                targets.push(item);
                if targets.len() == ShelfKind::OnDeck.limit() { return Ok(targets) }
            }
        }
        Ok(targets)
    }
}
