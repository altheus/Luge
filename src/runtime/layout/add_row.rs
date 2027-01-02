use super::*;
use crate::{localize::Key as K, runtime::account::profile::childs_app};

impl Layout {
    pub(super) fn add_row_menu(&self) {
        if self.ui.open().0 != "arrange" { return }
        let state = self.state.borrow();
        let Some(scope) = state.arrange.editable_scope() else { return };
        let Some(owner) = state.owner.clone().filter(|v| !v.who.temporary() && !childs_app(v.who.fields())) else { return };
        drop(state);
        if self.check(&owner).is_err() { return }
        let visit = self.ui.visit();
        let lang = self.ui.language();
        let this = self.clone();
        let title = lang.word(K::LugeBrowseAddRow);
        self.ui.panel(json!({"title":title,"lines":[
            {"label":lang.word(K::LugeBrowseYourCollections),"more":true},
            {"label":lang.word(K::LugeBrowseServerCollections),"more":true},
            {"label":lang.caption(K::CommonCancel,"Cancel")}
        ]}),move |n| {
            if !this.add_row_current(&owner,visit,scope) { return }
            if n < 2 { this.read_add_rows(owner.clone(),visit,scope,n == 0); }
            else { this.ui.close(); }
        },None);
    }

    fn add_row_current(&self, owner: &Rc<Viewer>, visit: u64, scope: Option<i64>) -> bool {
        self.ui.visit() == visit && self.ui.open().0 == "arrange" && self.check(owner).is_ok()
            && self.state.borrow().arrange.editable_scope() == Some(scope)
    }

    fn read_add_rows(&self, owner: Rc<Viewer>, visit: u64, scope: Option<i64>, personal: bool) {
        let this = self.clone();
        let back = self.clone();
        let lang = self.ui.language();
        let title = if personal { lang.word(K::LugeBrowseYourCollections) } else { lang.word(K::LugeBrowseServerCollections) };
        let revision = self.ui.panel(json!({"title":title,"lines":[
            {"label":lang.caption(K::CommonCancel,"Cancel")}
        ]}),move |_| back.add_row_menu(),None);
        self.ui.spawn(async move {
            let current = || this.add_row_current(&owner,visit,scope) && this.ui.current_panel() == revision;
            if !current() { return }
            let who = &owner.who;
            let client = this.ui.client();
            let result = async {
                if personal {
                    let caps = client.get(who,"/collections/capabilities").await?;
                    if !current() { return Err(Error::Changed) }
                    if caps["state"] != "available" || caps["allowed"] != true { return Ok(vec![]) }
                    let data = client.get(who,"/collections").await?;
                    if data["page"]["has_more"] == true { return Err(Error::invalid()) }
                    let rows = data["items"].as_array().ok_or_else(Error::invalid)?;
                    Ok(rows.iter().filter_map(|row| {
                        let id = row["id"].as_str().filter(|s| !s.is_empty())?;
                        let title = row["name"].as_str().filter(|s| !s.trim().is_empty())?;
                        Some(json!({"id":id,"title":title,"source":"user"}))
                    }).collect())
                } else {
                    let libraries = titles::get_libraries(client,who).await?;
                    let libraries = libraries.as_array().into_iter().flatten().filter(|row| !matches!(row["type"].as_str(),Some("audio_books" | "audiobooks" | "music"))).filter_map(|row| row["id"].as_u64()
                        .filter(|id| scope.is_none_or(|scope| u64::try_from(scope).ok() == Some(*id))));
                    let mut collections = vec![];
                    for library in libraries {
                        if !current() { return Err(Error::Changed) }
                        let rows = titles::get_library_collections(client,who,library).await?;
                        collections.extend(rows.as_array().into_iter().flatten().filter(|row| row["kind"] == "regular")
                            .filter_map(|row| {
                                let id = row["id"].as_str().filter(|s| !s.is_empty())?;
                                let title = row["name"].as_str().filter(|s| !s.trim().is_empty())?;
                                Some(json!({"id":id,"title":title,"source":"library"}))
                            }));
                    }
                    Ok(collections)
                }
            }.await;
            if !current() { return }
            let app = this.clone();
            let back = Rc::new(move || app.add_row_menu());
            let (mut lines, choices): (Vec<_>,Vec<_>) = match result {
                Ok(choices) => (choices.iter().map(|row| json!({"label":row["title"]})).collect(),choices),
                Err(_) => (vec![json!({"label":lang.caption(K::CommonRetry,"Retry")})],vec![]),
            };
            let retry = choices.is_empty() && !lines.is_empty();
            if choices.is_empty() && !retry {
                lines.push(json!({"label":lang.word(K::LugeBrowseCollectionsEmpty),"heading":true}));
            }
            lines.push(json!({"label":lang.caption(K::CommonCancel,"Cancel")}));
            let app = this.clone();
            this.ui.panel(json!({"title":title,"lines":lines}),move |n| {
                if !app.add_row_current(&owner,visit,scope) { return }
                if retry && n == 0 { app.read_add_rows(owner.clone(),visit,scope,personal); }
                else if let Some(pick) = choices.get(n) {
                    app.ui.close();
                    app.dispatch(Page::Arrange,&owner,json!({"op":"arrangeAdd","pick":pick}));
                } else { app.add_row_menu(); }
            },Some(back));
        });
    }
}
