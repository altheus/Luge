//! Immediate, manager-only edits over a saved limited profile. Neither
//! the manager identity nor the search term is installed as viewer state.
use super::*;

const KINDS: [(&str, &str); 3] = [
    ("titles", "Allowed titles"),
    ("personal", "Personal collections"),
    ("server", "Server collections"),
];

fn unique<'a>(people: &'a [Value], id: &str) -> Option<&'a Value> {
    let mut found = people.iter().filter(|p| p["id"] == id);
    found.next().filter(|_| found.next().is_none())
}

impl Form {
    pub(super) fn allowance_target(&self, primary: &str) -> Option<&Value> {
        let id = self.id.as_deref()?;
        let target = unique(&self.profiles, id)?;
        let owner = profile::household_primary(&self.profiles)?;
        if id == primary || id.trim().is_empty() || owner["id"] != primary
            || unique(&self.profiles, primary).is_none() || target["isPrimary"] != false
            || (text(target,"maxContentRating").trim().is_empty()
                && !matches!(target["maxAdvisoryAge"].as_u64(), Some(1..=21))) {
            return None;
        }
        Some(target)
    }
}

#[derive(Clone, Default)]
struct Page {
    kind: usize,
    search: Option<String>,
    cursors: Vec<String>,
    offset: usize,
}

impl Page {
    fn next(&self, cursor: String) -> Result<Self> {
        if cursor.trim().is_empty() || self.cursors.contains(&cursor) || self.cursors.len() >= 512 {
            return Err(Error::invalid());
        }
        let mut next = self.clone();
        next.cursors.push(cursor);
        Ok(next)
    }
}

#[derive(Clone, PartialEq)]
struct Item {
    id: String,
    label: String,
    detail: String,
}

fn name<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
    v[key].as_str().filter(|s| !s.trim().is_empty() && !s.chars().any(char::is_control))
        .ok_or_else(Error::invalid)
}

fn array<'a>(v: &'a Value, key: &str) -> Result<&'a [Value]> {
    v[key].as_array().map(Vec::as_slice).ok_or_else(Error::invalid)
}

fn cursor(data: &Value) -> Result<Option<String>> {
    let page = &data["page"];
    match page["has_more"].as_bool() {
        Some(true) => Ok(Some(name(page,"next_cursor")?.to_owned())),
        Some(false) if page["next_cursor"].is_null() => Ok(None),
        _ => Err(Error::invalid()),
    }
}

fn items(data: &Value, page: &Page, owner: &str) -> Result<Vec<Item>> {
    let mut result = Vec::new();
    let mut seen = BTreeSet::new();
    let search = page.search.as_ref().map(|s| s.to_lowercase());
    let mut push = |id: &str, label: &str, detail: String| -> Result<()> {
        if !seen.insert(id.to_owned()) { return Err(Error::invalid()); }
        if page.kind == 0 || search.as_ref().is_none_or(|q| label.to_lowercase().contains(q.as_str())) {
            result.push(Item { id:id.into(), label:label.into(), detail });
        }
        Ok(())
    };
    if page.kind == 2 && search.is_some() {
        // A server set can be visible through more than one library.
        let mut sets = std::collections::BTreeMap::new();
        for lib in array(data,"libraries")? {
            for card in array(lib,"collections")? {
                if !text(card,"creator_profile_id").is_empty() { continue; }
                let id = name(card,"id")?;
                let title = name(card,"title")?;
                if let Some(old) = sets.insert(id,title) {
                    if old != title { return Err(Error::invalid()); }
                    continue;
                }
                push(id,title,format!("{} · {}",name(lib,"library_name")?,id))?;
            }
        }
        return Ok(result);
    }
    if page.kind != 0 && !data["page"].is_null() && cursor(data)?.is_some() {
        return Err(Error::invalid());
    }
    for row in array(data,"items")? {
        if page.kind == 0 {
            let kind = match text(row,"type") {
                "movie" => "Movie", "series" => "Series", _ => return Err(Error::invalid()),
            };
            let year = row["year"].as_u64().map(|n| format!(" · {n}")).unwrap_or_default();
            let id = name(row,"content_id")?;
            push(id,name(row,"title")?,format!("{kind}{year} · {id}"))?;
        } else if search.is_some() {
            if row["collection_type"] != "manual" || row["creator_profile_id"] != owner { continue; }
            let id = name(row,"id")?;
            push(id,name(row,"name")?,format!("Manual · {id}"))?;
        } else {
            let id = name(row,"collection_id")?;
            let status = if row["live"].as_bool().ok_or_else(Error::invalid)? { "Live" } else { "Inactive" };
            push(id,name(row,"name")?,format!("{status} · {id}"))?;
        }
    }
    Ok(result)
}

struct Visit {
    app: Entry,
    step: Step,
    restriction: u64,
    who: Session,
    login: Weak<()>,
    proof: Value,
    target: Value,
}

impl Visit {
    fn current(&self) -> bool {
        self.step == self.app.step() && self.app.state.borrow().restriction == self.restriction
            && !self.app.locked() && self.app.ui.client().snapshot(&self.who).is_ok()
            && self.app.account_lifetime().is_some_and(|live| live.ptr_eq(&self.login))
            && self.app.manager().is_some_and(|(_,proof)| proof == self.proof)
    }

    async fn call(&self, query: Value) -> Result<Value> {
        let args = json!({"manager":self.proof,"target":self.target["id"],"request":query});
        self.app.ui.client().guarded(&self.who,"profileAllowance",args,&|| self.current()).await
    }

    async fn validate(&self) -> Result<()> {
        let data = self.app.ui.client().guarded(&self.who,"editableProfiles",json!({}),&|| self.current()).await?;
        let people = array(&data,"profiles")?;
        observe_profiles(&self.app.ui,&self.who,&self.login,people).ok_or(Error::Changed)?;
        let manager = profile::household_primary(people).ok_or(Error::Changed)?;
        let owner = text(&self.proof,"id");
        let viewer = text(self.who.fields(),"profileId");
        if !viewer.is_empty() {
            let state = self.app.state.borrow();
            let original = unique(&state.people,viewer).ok_or(Error::Changed)?;
            let live = unique(people,viewer).ok_or(Error::Changed)?;
            if ["isChild","hasPin","isPrimary"].iter().any(|key| original[*key] != live[*key]) {
                return Err(Error::Changed);
            }
        }
        if !self.current() || manager["id"] != owner || manager["isPrimary"] != true || unique(people,owner).is_none()
            || manager["hasPin"] != self.proof["token"].is_string()
            || !unique(people,text(&self.target,"id")).is_some_and(|live| {
                // A presigned avatar URL can rotate during this visit.
                ["name","isChild","isPrimary","hasPin","maxContentRating","maxAdvisoryAge",
                 "libraryRestrictionsEnabled","allowedLibraryIds"].iter()
                    .all(|key| live[*key] == self.target[*key])
            }) {
            return Err(Error::Changed);
        }
        Ok(())
    }

    async fn list(&self, page: &Page) -> Result<(Vec<Item>,Option<String>)> {
        let query = json!({"action":if page.search.is_some() {"search"} else {"list"},
            "kind":KINDS[page.kind].0,"cursor":page.cursors.last(),"term":page.search.as_deref().unwrap_or("")});
        let mut data = self.call(query).await?;
        if page.kind == 2 && page.search.is_some() {
            // The aggregate contains at most 20 cards per library. Only
            // expand truncated buckets, using the curated array, never
            // the tab's mixed personal and server display groups.
            let libraries = data["libraries"].as_array_mut().ok_or_else(Error::invalid)?;
            for lib in libraries {
                let total = lib["total_count"].as_u64().ok_or_else(Error::invalid)?;
                if total <= array(lib,"collections")?.len() as u64 { continue; }
                let id = name(lib,"library_id")?;
                let mut tab = self.call(json!({"action":"library","id":id})).await?;
                if tab["library_id"] != id || !tab["collections"].is_array() {
                    return Err(Error::Changed);
                }
                lib["collections"] = tab["collections"].take();
            }
        }
        let next = if page.kind == 0 { cursor(&data)? } else { None };
        Ok((items(&data,page,text(&self.proof,"id"))?,next))
    }

    // Only the explicit list establishes membership. A title can still
    // be playable through another collection after its own grant is gone.
    async fn contains(&self, kind: usize, item: &Item) -> Result<bool> {
        let mut page = Page { kind, ..Default::default() };
        loop {
            let (rows,next) = self.list(&page).await?;
            if let Some(found) = rows.iter().find(|r| r.id == item.id) {
                if found.label != item.label { return Err(Error::Changed); }
                return Ok(true);
            }
            let Some(token) = next else { return Ok(false) };
            page = page.next(token)?;
        }
    }

    async fn standing(&self, item: &Item) -> Result<String> {
        let states = self.call(json!({"action":"standing","item":item.id})).await?;
        let mut matches = array(&states,"items")?.iter().filter(|p| p["profile_id"] == self.target["id"]);
        let state = matches.next().filter(|_| matches.next().is_none()).ok_or(Error::Changed)?;
        Ok(name(state,"state")?.to_owned())
    }

    async fn load(&self, page: &Page, change: Option<Item>) -> Result<(Vec<Item>,Option<String>,String)> {
        self.validate().await?;
        let cap = self.call(json!({"action":"capability"})).await?;
        if cap["state"] != "available" || cap.get("allowed").is_some_and(|v| v != true)
            || (page.kind == 2 && cap["server_collections"] != true) {
            return Err(Error::Changed);
        }
        let mut message = String::new();
        let add = page.search.is_some();
        if add {
            // Search itself isn't manager-only. Check the target-scoped
            // endpoint before requesting any manager catalog data.
            self.list(&Page {kind:page.kind,..Default::default()}).await?;
        }
        if let Some(item) = change {
            if add && !self.list(page).await?.0.contains(&item) { return Err(Error::Changed); }
            if add && page.kind == 0 {
                message = match self.standing(&item).await?.as_str() {
                    "above_limit" => "",
                    "allowed" => "Already allowed.",
                    "allowed_by_collection" => "Already allowed through a collection.",
                    "within_limits" => "Already within this profile’s limits.",
                    "no_library_access" => "This profile can’t access that library.",
                    "hidden_by_tag" => "This profile excludes a tag on this title.",
                    _ => return Err(Error::Changed),
                }.into();
            }
            if message.is_empty() {
                if self.contains(page.kind,&item).await? == add {
                    message = if add {"Already allowed."} else {"Already removed."}.into();
                } else {
                    self.validate().await?;
                    self.call(json!({"action":"change","kind":KINDS[page.kind].0,"item":item.id,"add":add})).await?;
                    self.validate().await?;
                    if self.contains(page.kind,&item).await? != add { return Err(Error::Changed); }
                    // The title list also omits cards the manager can no
                    // longer see. Disappearance alone cannot prove removal.
                    if !add && page.kind == 0 {
                        match self.standing(&item).await?.as_str() {
                            "above_limit" | "within_limits" | "allowed_by_collection"
                                | "no_library_access" | "hidden_by_tag" => {}
                            _ => return Err(Error::Changed),
                        }
                    }
                    message = if add {"Allowance added."} else {"Allowance removed. Other access may still apply."}.into();
                }
            }
        }
        let (rows,next) = self.list(page).await?;
        if let Some(token) = &next { page.next(token.clone())?; }
        self.validate().await?;
        Ok((rows,next,message))
    }
}

impl Entry {
    fn allowance_scope(&self) -> Option<(Session,Value,Value)> {
        let (who,proof) = self.manager()?;
        if who.temporary() || self.locked() { return None; }
        let target = self.form(|f| f.allowance_target(text(&proof,"id")).cloned())??;
        Some((who,proof,target))
    }

    fn allowance_denied(&self, message: &str) {
        self.ui.close();
        self.choose(message);
    }

    pub(super) fn allowance_menu(&self) {
        let Some((_,_,target)) = self.allowance_scope() else {
            return self.allowance_denied("Check the primary profile and try again.");
        };
        self.state.borrow_mut().managing.allowances = true;
        let lines: Vec<_> = KINDS.iter().map(|(_,label)| json!({"label":label,"more":true})).collect();
        self.panel(json!({"title":target["name"],"text":"Changes save immediately and use the saved limits.",
            "resetFocus":true,"lines":lines}), |app,kind| {
                app.allowance_load(Page {kind,..Default::default()},None);
            }, |app| {
                app.state.borrow_mut().managing.allowances = false;
                app.editor(true);
            });
    }

    fn allowance_load(&self, page: Page, change: Option<Item>) {
        let Some((who,proof,target)) = self.allowance_scope() else {
            return self.allowance_denied("Check the primary profile and try again.");
        };
        let Some(login) = self.account_lifetime() else { return self.allowance_denied("") };
        self.ui.close();
        let step = self.advance();
        self.state.borrow_mut().managing.mode = Mode::Loading;
        let visit = Visit { app:self.clone(),step,restriction:self.state.borrow().restriction,who,login,proof,target };
        self.wait(if change.is_some() {"Checking allowance"} else {"Loading allowances"});
        self.ui.spawn(async move {
            let result = visit.load(&page,change).await;
            let app = &visit.app;
            if step != app.step() { return; }
            if !visit.current() { return app.allowance_denied("Profile access changed."); }
            match result {
                Ok((rows,next,message)) => {
                    app.show_editor(true);
                    app.allowance_rows(page,rows,next,&message);
                }
                Err(e) => app.allowance_denied(match e.status() {
                    Some(401 | 403) => "Access denied. Verify the primary profile again.",
                    Some(422) => "Check the profile’s limits and library access.",
                    _ => "Couldn’t confirm allowances. Reopen Manage to check.",
                }),
            }
        });
    }

    fn allowance_rows(&self, page: Page, rows: Vec<Item>, next: Option<String>, message: &str) {
        let Some((_,_,target)) = self.allowance_scope() else { return self.allowance_denied("") };
        let search = page.search.is_some();
        let mut lines = vec![json!({"label":if search {"Search again"} else {"Find to allow"},"more":true})];
        let offset = page.offset.min(rows.len().saturating_sub(1)/50*50);
        let shown = rows.iter().skip(offset).take(50).cloned().collect::<Vec<_>>();
        let mut pages = Vec::new();
        if offset > 0 || !page.cursors.is_empty() {
            let mut prev = page.clone();
            if offset > 0 { prev.offset -= 50; } else { prev.cursors.pop(); }
            pages.push(prev);
            lines.push(json!({"label":"Previous page"}));
        }
        let start = lines.len();
        for row in &shown {
            lines.push(json!({"label":row.label,"under":row.detail,"value":if search {"Allow"} else {"Remove"}}));
        }
        let more = if offset+50 < rows.len() {
            Some(Page {offset:offset+50,..page.clone()})
        } else { next.and_then(|token| page.next(token).ok()) };
        if let Some(more) = more {
            pages.push(more);
            lines.push(json!({"label":"Next page"}));
        }
        let kind = page.kind;
        let note = if !message.is_empty() { message } else if shown.is_empty() {
            if search {"No matches on this page."} else {"No allowances on this page."}
        } else if search {"Choose an item to allow."} else {"Choose an allowance to remove."};
        self.panel(json!({"eyebrow":target["name"],"title":KINDS[kind].1,"text":note,"resetFocus":true,"lines":lines}),
            move |app,n| {
                if n == 0 { return app.allowance_search(page.clone()); }
                if let Some(row) = n.checked_sub(start).and_then(|i| shown.get(i)) {
                    return app.allowance_confirm(page.clone(),row.clone());
                }
                let index = if n < start {0} else {start-1};
                if let Some(p) = pages.get(index) { app.allowance_load(p.clone(),None); }
            }, move |app| {
                if search { app.allowance_load(Page {kind,..Default::default()},None); }
                else { app.allowance_menu(); }
            });
    }

    fn allowance_search(&self, page: Page) {
        if self.allowance_scope().is_none() { return self.allowance_denied(""); }
        self.ui.close();
        self.advance();
        self.type_line(json!({"title":KINDS[page.kind].1,"text":"Find to allow",
            "value":page.search.as_deref().unwrap_or(""),"label":"Search"}),move |app,answer| {
                let Some(term) = answer else { return app.allowance_load(page,None) };
                let term: String = term.trim().chars().take(120).collect();
                if term.is_empty() && page.kind == 0 { return app.allowance_load(page,None); }
                app.allowance_load(Page {kind:page.kind,search:Some(term),..Default::default()},None);
            });
    }

    fn allowance_confirm(&self, page: Page, row: Item) {
        let Some((_,_,target)) = self.allowance_scope() else { return self.allowance_denied("") };
        let add = page.search.is_some();
        let cancel = page.clone();
        let note = match (add,page.kind) {
            (false,_) => "Other allowances may still give access.",
            (true,0) => "Allow above the saved limits, including all episodes of a series.",
            _ => "Allow this collection, including future additions.",
        };
        self.panel(json!({"eyebrow":KINDS[page.kind].1,"title":row.label,"text":note,"at":0,
            "lines":[{"label":"Cancel"},{"label":if add {"Allow for"} else {"Remove for"},
                "value":target["name"],"under":row.detail,"danger":true}]}),move |app,n| {
                app.allowance_load(page.clone(),(n == 1).then(|| row.clone()));
            }, move |app| app.allowance_load(cancel.clone(),None));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_different_saved_limited_profile() {
        let mut f = Form { id:Some("t".into()),profiles:vec![
            json!({"id":"p","isChild":false,"hasPin":true,"isPrimary":true}),
            json!({"id":"t","isChild":true,"isPrimary":false,"maxAdvisoryAge":12})
        ],..Default::default() };
        assert!(f.allowance_target("p").is_some());
        assert!(f.allowance_target("t").is_none());
        f.profiles[1]["maxAdvisoryAge"] = Value::Null;
        assert!(f.allowance_target("p").is_none());
        f.profiles[1]["maxContentRating"] = "PG".into();
        assert!(f.allowance_target("p").is_some());
        f.profiles[0]["isChild"] = true.into();
        assert!(f.allowance_target("p").is_none());
        f.profiles[0]["isChild"] = false.into();
        f.profiles.push(f.profiles[1].clone());
        assert!(f.allowance_target("p").is_none());
    }

    #[test]
    fn filtered_pages_can_be_empty_but_cannot_loop_or_prove_absence_without_page_info() {
        let data = json!({"items":[],"page":{"has_more":true,"next_cursor":"opaque"}});
        let p = Page::default();
        assert!(items(&data,&p,"p").unwrap().is_empty());
        let next = p.next(cursor(&data).unwrap().unwrap()).unwrap();
        assert!(next.next("opaque".into()).is_err());
        assert!(cursor(&json!({"items":[]})).is_err());
        assert!(cursor(&json!({"page":{"has_more":true}})).is_err());
        assert!(cursor(&json!({"page":{"has_more":false}})).unwrap().is_none());
    }

    #[test]
    fn same_name_does_not_confer_collection_ownership() {
        let search = Page {kind:1,search:Some("FILM".into()),..Default::default()};
        let personal = json!({"items":[
            {"id":"a","name":"Films","creator_profile_id":"p","collection_type":"manual"},
            {"id":"b","name":"Films","creator_profile_id":"t","collection_type":"manual"},
            {"id":"c","name":"Films","creator_profile_id":"p","collection_type":"smart"}]});
        let found = items(&personal,&search,"p").unwrap();
        assert_eq!(found.len(),1);
        assert_eq!(found[0].id,"a");
        let server = json!({"libraries":[{"library_name":"A","collections":[
            {"id":"s","title":"Films"},{"id":"a","title":"Films","creator_profile_id":"p"}]}]});
        let result = items(&server,&Page {kind:2,..search},"p").unwrap();
        assert_eq!(result.len(),1);
        assert_eq!(result[0].id,"s");
    }
}
