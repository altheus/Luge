//! Membership and editing are different grants. Only listCollections marks
//! the acting creator's manual sets. Catalog membership alone never grants a write.
use super::{text, Error, Page, Result};
use crate::runtime::{client::Request, library::{segment, Params}};
use serde_json::{json, Value};
use std::rc::Rc;

#[derive(Clone, PartialEq, Debug)]
struct Edit {
    id: String,
    name: String,
    add: bool,
}

fn editable(rows: &Value, profile: &str) -> Result<Vec<Edit>> {
    let mut edits = Vec::new();
    if profile.is_empty() { return Err(Error::Changed) }
    for row in rows["items"].as_array().ok_or_else(Error::invalid)? {
        if row["creator_profile_id"] != profile || row["collection_type"] != "manual" { continue }
        let Some(has) = row["contains"].as_bool() else { continue };
        let id = text(&row["id"]);
        let name = text(&row["name"]);
        if id.trim().is_empty() || name.trim().is_empty() || edits.iter().any(|e: &Edit| e.id == id) {
            return Err(Error::invalid())
        }
        edits.push(Edit { id:id.into(), name:name.into(), add:!has });
    }
    Ok(edits)
}

fn destination(row: &Value) -> Result<String> {
    let id = text(&row["id"]);
    let name = text(&row["title"]);
    if id.is_empty() || id.contains(':') || name.is_empty() { return Err(Error::invalid()) }
    let source = match text(&row["source"]) {
        "library" => "library_collection",
        "user" => "user_collection",
        _ => return Err(Error::invalid()),
    };
    let library = text(&row["library_id"]);
    if !library.is_empty() && library.parse::<u64>().is_err() { return Err(Error::invalid()) }
    Ok(format!("collection:{source}:{library}:{id}:{name}"))
}

impl Page {
    fn collections_active(&self, revision: u64) -> bool {
        self.current() && self.ui().current_panel() == revision
    }

    async fn collection_edits(&self, revision: u64) -> Result<Vec<Edit>> {
        let client = self.ui().client();
        let caps = client.get(&self.who, "/collections/capabilities").await?;
        if !self.collections_active(revision) { return Err(Error::Changed) }
        if caps["allowed"] != true || caps["contains_item"] != true || caps["items_batch"] == false { return Ok(vec![]) }
        let mut query = Params::default();
        query.add("contains_item", &self.id);
        let rows = client.get(&self.who, query.path("/collections")).await?;
        editable(&rows, text(&self.who.fields()["profileId"]))
    }

    fn collection_wait(&self, words: &str) -> u64 {
        let back = self.clone();
        let cancel = back.clone();
        self.ui().panel(json!({"title":"Collections","text":words,"lines":[{"label":"Back"}]}),
            move |_| { if back.current() { back.more() } },
            Some(Rc::new(move || { if cancel.current() { cancel.more() } })))
    }

    pub(super) fn collections(&self) {
        let revision = self.collection_wait("Loading collections…");
        let page = self.clone();
        self.ui().spawn(async move {
            let mut query = Params::default();
            if let Some(library) = page.title.borrow().film.detail["LibraryId"].as_str().filter(|id| !id.is_empty()) {
                query.add("library_id",library);
            }
            let path = query.path(&format!("/catalog/items/{}/collections", segment(&page.id)));
            let result = page.ui().client().get(&page.who, path).await;
            if !page.collections_active(revision) { return }
            let rows = match result.and_then(|data| {
                data["items"].as_array().ok_or_else(Error::invalid)?.iter()
                    .map(|r| Ok((r.clone(), destination(r)?))).collect::<Result<Vec<_>>>()
            }) {
                Ok(rows) => rows,
                Err(error) => {
                    let retry = page.clone();
                    let back = page.clone();
                    page.ui().panel(json!({"title":"Collections","text":error.refusal("Couldn't load collections."),
                        "lines":[{"label":"Retry"}]}), move |_| { if retry.current() { retry.collections() } },
                        Some(Rc::new(move || { if back.current() { back.more() } })));
                    return
                }
            };
            let edits = page.collection_edits(revision).await;
            if !page.collections_active(revision) { return }
            let mut lines = vec![];
            let mut opens = vec![];
            for (source, label) in [("library","Library"),("user","Personal and shared")] {
                let mut heading = true;
                for (row, route) in &rows {
                    if row["source"] != source { continue }
                    if heading { lines.push(json!({"heading":true,"label":label})); heading = false; }
                    opens.push((lines.len(),route.clone()));
                    let detail = row["item_count"].as_u64().map(|n| format!("{n} titles")).unwrap_or_default();
                    lines.push(json!({"label":row["title"],"more":true,"under":detail}));
                }
            }
            let mut message = if rows.is_empty() { "This title isn’t in any collections.".to_owned() } else { String::new() };
            if let Err(e) = &edits { message.push_str(&format!(" {}",e.refusal("Couldn't load editing options."))); }
            let edits = edits.unwrap_or_default();
            if !edits.is_empty() { lines.push(json!({"heading":true,"label":"Edit my collections"})); }
            let start = lines.len();
            for edit in &edits {
                let duplicate = edits.iter().any(|other| other.name == edit.name && other.id != edit.id);
                let detail = if duplicate { edit.id.as_str() } else { "" };
                lines.push(json!({"label":edit.name,"under":detail,"value":if edit.add { "Add" } else { "Remove" },"more":true}));
            }
            let refresh = lines.len();
            lines.push(json!({"label":"Refresh"}));
            let back = page.clone();
            let act = page.clone();
            page.ui().panel(json!({"title":"Collections","text":message,"lines":lines,"resetFocus":true}), move |i| {
                if !act.current() { return }
                if i == refresh { act.collections() }
                else if let Some((_, route)) = opens.iter().find(|(n,_)| *n == i) {
                    act.ui().close();
                    act.ui().page("go", "", json!(["grid", route]));
                } else if let Some(edit) = i.checked_sub(start).and_then(|n| edits.get(n)) {
                    act.confirm_collection(edit.clone());
                }
            }, Some(Rc::new(move || { if back.current() { back.more() } })));
        });
    }

    fn confirm_collection(&self, edit: Edit) {
        let verb = if edit.add { "Add" } else { "Remove" };
        let prep = if edit.add { "to" } else { "from" };
        let title = self.title.borrow();
        let name = crate::runtime::library::cards::item_heading(&title.film.detail);
        let prompt = format!("{verb} “{name}” {prep} “{}”?", edit.name);
        drop(title);
        let page = self.clone();
        let back = page.clone();
        self.ui().panel(json!({"title":"Collections","text":prompt,"resetFocus":true,"at":0,
            "lines":[{"label":"Cancel"},{"label":verb,"danger":!edit.add}]}), move |i| {
            if !page.current() { return }
            if i != 1 { return page.collections() }
            let revision = page.collection_wait("Updating collection…");
            let (page, edit) = (page.clone(), edit.clone());
            let ui = page.ui().clone();
            ui.spawn(async move {
                let check = page.collection_edits(revision).await;
                if !page.collections_active(revision) { return }
                let result = match check {
                    Ok(rows) if rows.contains(&edit) => {
                        let path = format!("/collections/{}/items/{}", segment(&edit.id), segment(&page.id));
                        let request = if edit.add {
                            Request::write("PUT", path, Some(&json!({"position":0})))
                        } else {
                            Request::write("DELETE", path, None)
                        };
                        page.ui().client().request(&page.who, request).await
                    }
                    Ok(_) => Err(Error::Plain("The collection or your access changed.")),
                    Err(error) => Err(error),
                };
                if !page.collections_active(revision) { return }
                if let Err(e) = result { page.ui().notice(&e.refusal("Couldn't update the collection.")); }
                page.collections();
            });
        }, Some(Rc::new(move || { if back.current() { back.collections() } })));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_explicit_creator_manual_membership_permits_an_edit() {
        let rows = json!({"items":[
            {"id":"a","name":"Same","creator_profile_id":"me","collection_type":"manual","contains":false},
            {"id":"b","name":"Same","creator_profile_id":"me","collection_type":"manual","contains":true},
            {"id":"c","name":"Same","creator_profile_id":"other","collection_type":"manual","contains":true},
            {"id":"d","name":"Same","creator_profile_id":"me","collection_type":"smart","contains":true},
            {"id":"e","name":"Same","creator_profile_id":"me","collection_type":"manual"}]});
        let edits = editable(&rows,"me").unwrap();
        assert_eq!(edits.len(),2);
        assert!(edits[0].add && !edits[1].add);
        assert!(editable(&rows,"").is_err());
        assert!(editable(&json!({"items":[]}),"me").unwrap().is_empty());
    }

    #[test]
    fn equal_names_and_ids_keep_distinct_destinations() {
        let mut row = json!({"id":"c","source":"library","title":"Same: Title","library_id":"7"});
        assert_eq!(destination(&row).unwrap(),"collection:library_collection:7:c:Same: Title");
        row["source"] = "user".into();
        row["library_id"] = Value::Null;
        assert_eq!(destination(&row).unwrap(),"collection:user_collection::c:Same: Title");
    }
}
