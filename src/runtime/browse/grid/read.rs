use super::*;
use crate::runtime::library::Library;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Mode { First, More, Tab }

// Capture the request, never the existing (potentially many-page) poster wall.
struct Read {
    source: Source,
    view: Value,
    cursor: Option<String>,
    options: Value,
    params: Option<crate::runtime::library::Params>,
    query: String,
    search_type: Option<&'static str>,
    ticket: u64,
    mode: Mode,
}

struct Reply {
    page: Value,
    params: Option<crate::runtime::library::Params>,
}

fn collection_card(row: &Value, library: u64) -> Value {
    let source = if row["kind"] == "user_collection" { "user" } else { "library" };
    let mut item = json!({"Id":key(&row["id"]),"Name":row["name"],"Group":row["group"],"GroupIndex":row["groupIndex"],
        "CollectionCard":{"source":source,"libraryId":library,"itemCount":row["itemCount"].as_u64().unwrap_or(0)}});
    for (from,to) in [("posterUrl","PosterUrl"),("posterThumbhash","PosterThumbhash")] {
        if let Some(value) = row.get(from) { item[to] = value.clone(); }
    }
    item
}

impl Read {
    async fn get(&self, app: &Browse, p: &Page, handle: &Handle) -> Result<Reply> {
        let api = app.ui.library(&p.who)?;
        let (client,who,cursor) = (app.ui.client(),&p.who,self.cursor.as_deref());
        let logo_width = api.knows_logo_width();
        let mut page = match &self.source {
            Source::Catalog(n) => api.get_library_items_page(*n,&self.options).await?,
            Source::Collections(n) => {
                let rows = titles::get_library_collections(client,who,*n).await?;
                let items: Vec<_> = list(&rows).iter().map(|one| collection_card(one,*n)).collect();
                json!({"items":items})
            }
            Source::Section(data) => api.get_section_browse_page(data,cursor).await?,
            Source::BoxSet(library,id) => api.get_box_set(id,library).await?,
            Source::NotInterested => {
                if !titles::not_interested_available(client,who).await? {
                    return Err(Error::Plain(app.ui.language().word(crate::localize::Key::LugeBrowseNotInterestedFailed)))
                }
                if !self.accepts(app,p,handle) { return Err(Error::Changed) }
                let items = titles::get_not_interested(client,who,logo_width).await?;
                json!({"items":items})
            }
            Source::Personal(true) => json!({"items":titles::get_favorites(client,who,logo_width).await?}),
            Source::Personal(false) => {
                // The first titles read moves newly available entries onto the library list.
                let mut status = Value::Null;
                let mut missing = vec![];
                let mut partial = false;
                let epoch = app.request_epoch();
                let current = || self.accepts(app,p,handle) && app.request_epoch() == epoch;
                if !childs_app(who.fields()) {
                    let reply = api.requests_while(&current).get_requests_feature_status().await;
                    if requests::denied(&reply) { app.revoke_requests(p,epoch); }
                    match reply {
                        Ok(data) if current() && requests::may(&data) => status = data,
                        Ok(_) => {}
                        Err(Error::Changed) => return Err(Error::Changed),
                        Err(e) => partial = !matches!(e.status(),Some(403 | 404 | 409)),
                    }
                    if status["watchlist_titles_supported"] == true {
                        match api.requests_while(&current).watchlist_titles().await {
                            Ok(rows) => missing = rows,
                            Err(Error::Changed) if self.accepts(app,p,handle) => status = Value::Null,
                            Err(Error::Changed) => return Err(Error::Changed),
                            Err(e) => {
                                if e.status() == Some(403) { app.revoke_requests(p,epoch); }
                                partial = !matches!(e.status(),Some(403 | 409));
                                status = Value::Null;
                            }
                        }
                    }
                }
                if !self.accepts(app,p,handle) { return Err(Error::Changed) }
                let items = titles::get_watchlist(client,who,logo_width).await?;
                // A later refusal retires the external titles only. Library
                // membership still belongs to this watchlist visit.
                if !current() {
                    status = Value::Null;
                    missing.clear();
                }
                json!({"items":items,"missing":missing,"status":status,"partial":partial})
            }
            Source::History => api.get_history_page(cursor).await?,
            Source::Person(id) => titles::get_person_filmography_page(client,who,id,&self.view,cursor,logo_width).await?,
            Source::Requests | Source::Search if self.query.is_empty() => json!({"items":[]}),
            Source::Requests => {
                if childs_app(who.fields()) || app.requests_denied() { return Err(Error::Plain("Requests are unavailable for this profile.")) }
                let epoch = app.request_epoch();
                let current = || self.accepts(app,p,handle) && app.request_epoch() == epoch && !app.requests_denied();
                let reply = api.requests_while(&current).search_requests(&self.query).await;
                if reply.as_ref().is_err_and(|e| e.status() == Some(403)) {
                    app.revoke_requests(p,epoch);
                }
                let results = reply?;
                json!({"items":results})
            }
            Source::Search => return self.search(app,p,handle,api).await,
        };
        if matches!(self.source, Source::Personal(_)) {
            self.arrange_saved(app,p,handle,&api,&mut page).await?;
        }
        Ok(Reply { page, params:None })
    }

    async fn arrange_saved(&self, app: &Browse, p: &Page, handle: &Handle, api: &Library, page: &mut Value) -> Result<()> {
        let filtered = !list(&self.options["groups"]).is_empty();
        let sorted = self.options["sort"] != "collection";
        if !filtered && !sorted { return Ok(()) }
        let mut options = self.options.clone();
        let mut ids = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for _ in 0..100 {
            if !self.accepts(app,p,handle) { return Err(Error::Changed) }
            let answer = api.get_library_items_page(None, &options).await?;
            if !self.accepts(app,p,handle) { return Err(Error::Changed) }
            ids.extend(list(&answer["items"]).iter().map(|row| key(&row["Id"])));
            let Some(cursor) = answer["nextCursor"].as_str() else {
                let raw = page["items"].as_array_mut().ok_or_else(Error::invalid)?;
                let by_id: HashMap<_,_> = raw.iter().map(|row| (text(&row["Id"]),row)).collect();
                let mut unique = std::collections::HashSet::new();
                let arranged = if sorted {
                    let mut ordered: Vec<_> = ids.iter().filter_map(|id| {
                        unique.insert(id.as_str()).then(|| by_id.get(id.as_str()).copied()).flatten().cloned()
                    }).collect();
                    if !filtered { ordered.extend(raw.iter().filter(|row| !unique.contains(text(&row["Id"]))).cloned()); }
                    ordered
                } else {
                    let matches: std::collections::HashSet<_> = ids.iter().map(String::as_str).collect();
                    raw.iter().filter(|row| matches.contains(text(&row["Id"]))).cloned().collect()
                };
                *raw = arranged;
                if filtered { page["missing"] = json!([]); }
                return Ok(())
            };
            if !seen.insert(cursor.to_owned()) { break }
            options["cursor"] = cursor.into();
        }
        Err(Error::Plain("This list has changed. Open it again."))
    }

    async fn search(&self, app: &Browse, p: &Page, handle: &Handle, api: Library) -> Result<Reply> {
        if let Some(cursor) = &self.cursor {
            let params = self.params.clone().ok_or_else(Error::invalid)?;
            let page = api.search_page(params,Some(cursor)).await?;
            return Ok(Reply { page, params:None })
        }
        let caps = api.search_capabilities().await.unwrap_or_default();
        if !self.accepts(app,p,handle) { return Err(Error::Changed) }
        let episodes = caps["video_with_episodes_scope"] == true;
        let scope = if self.search_type.is_some() && caps["people_media_scope"] == true { self.search_type }
            else if episodes { Some("video_with_episodes") }
            else if caps["people_media_scope"] == true { Some("video") } else { None };
        let people = self.search_type.is_none() || caps["people_media_scope"] == true;
        let boxes = self.search_type != Some("series");
        {
            let mut grid = handle.borrow_mut();
            if caps.is_null() && self.search_type.is_none() { grid.parts.failed.push("Episodes"); }
            grid.parts.ticket = Some(self.ticket);
            grid.parts.pending = usize::from(people) + usize::from(boxes);
        }
        if people {
            let (ui,who,query) = (app.ui.clone(),p.who.clone(),self.query.clone());
            app.search_part(p,handle,self.ticket,"People",async move {
                titles::search_people(ui.client(),&who,&query,scope).await
            });
        }
        if boxes {
            let (library,query) = (api.clone(),self.query.clone());
            app.search_part(p,handle,self.ticket,"Box sets",async move { library.search_box_sets(&query).await });
        }
        if let Some(grant) = app.request_grant(p).filter(|_| self.query.chars().count() >= 2) {
            {
                let mut grid = handle.borrow_mut();
                grid.parts.grant = Some(grant);
                grid.parts.waiting_requests = true;
                grid.parts.pending += 1;
            }
            let (library,query,owner,page) = (api.clone(),self.query.clone(),app.clone(),p.clone());
            let (origin,ticket) = (handle.clone(),self.ticket);
            app.search_part(p,handle,ticket,"Requests",async move {
                let current = || owner.current(&page) && owner.request_grant(&page) == Some(grant)
                    && origin.borrow().parts.ticket == Some(ticket);
                let result = library.requests_while(&current).search_requests(&query).await;
                // The refusal applies to the issuing grant even if typing has
                // already replaced the query. Never use a newer ticket's epoch.
                if result.as_ref().is_err_and(|e| e.status() == Some(403)) {
                    owner.revoke_requests(&page,grant);
                }
                result
            });
        }
        let kind = self.search_type.unwrap_or(if episodes { "video_with_episodes" } else { "video" });
        let params = api.search_params(&self.query,kind).await?;
        if !self.accepts(app,p,handle) { return Err(Error::Changed) }
        let page = api.search_page(params.clone(),None).await?;
        Ok(Reply { page, params:Some(params) })
    }

    fn accepts(&self, app: &Browse, p: &Page, handle: &Handle) -> bool {
        app.current(p) && handle.borrow().ticket == self.ticket
    }
}

impl Browse {
    pub(super) fn read_grid(&self, p: &Page, handle: &Handle, mode: Mode) {
        self.read_page(p,handle,mode,true);
    }

    fn read_page(&self, p: &Page, handle: &Handle, mode: Mode, skip_duplicate: bool) {
        let read = {
            let mut grid = handle.borrow_mut();
            if mode == Mode::More && (grid.busy || grid.cursor.is_none()) { return }
            grid.ticket += 1;
            grid.busy = true;
            grid.error.clear();
            if grid.look == "search" && mode == Mode::First { grid.pending_search = true; }
            if mode == Mode::First && grid.id == "search" {
                grid.parts.grant = None;
                grid.parts.waiting_requests = false;
                grid.parts.requests.clear();
                grid.parts.showing_requests = false;
                grid.parts.ticket = None;
                grid.parts.failed.clear();
                grid.parts.pending = 0;
                grid.cursor = None;
            }
            let cursor = if mode == Mode::More { grid.cursor.clone() } else { None };
            Read { params:grid.search_params.clone(), source:grid.source.clone(), view:grid.view.clone(), options:grid.catalog_options(cursor.as_deref()),
                query:grid.query.trim().to_owned(), search_type:grid.search_type, ticket:grid.ticket, cursor, mode }
        };
        if mode != Mode::More { self.draw_grid(p,handle); }
        let (this,p,handle) = (self.clone(),p.clone(),handle.clone());
        let serial = self.state.borrow().search.serial;
        self.ui.spawn(async move {
            if !read.accepts(&this,&p,&handle) { return }
            let result = read.get(&this,&p,&handle).await;
            if !read.accepts(&this,&p,&handle) { return }
            let success = result.is_ok();
            let mut advance = false;
            match result {
                Ok(reply) => {
                    let mut items = list(&reply.page["items"]).to_vec();
                    if let Some(kind) = read.search_type {
                        let expected = if kind == "movie" { "Movie" } else { "Series" };
                        items.retain(|row| row["Type"] == expected);
                    }
                    if matches!(read.source, Source::Requests) { items = this.request_items(&items); }
                    if matches!(read.source, Source::Personal(false)) {
                        if requests::may(&reply.page["status"]) {
                            this.requests_allowed(reply.page["status"].clone());
                            items.extend(this.request_items(list(&reply.page["missing"])));
                        }
                        if reply.page["partial"] == true { this.ui.notice("Couldn’t load titles outside your library."); }
                    }
                    let mut grid = handle.borrow_mut();
                    if let Source::Person(id) = &read.source {
                        if grid.counts.is_none() && read.cursor.is_none() {
                            if reply.page["nextCursor"].is_null() && read.view["type"].is_null() {
                                grid.counts = Some(metadata::count_filmography(&items));
                            } else {
                                drop(grid);
                                this.later_counts(&p,&handle,id);
                                grid = handle.borrow_mut();
                            }
                        }
                    }
                    if matches!(read.source, Source::BoxSet(..)) && !text(&reply.page["title"]).is_empty() {
                        grid.title = key(&reply.page["title"]);
                    }
                    if read.mode != Mode::More {
                        grid.prefix.clear();
                        grid.items.clear();
                        grid.search_params = reply.params;
                    }
                    if grid.scope.is_object() && read.mode == Mode::First {
                        let effective = &reply.page["effectiveSort"];
                        grid.sort = effective["field"].as_str().filter(|s| !s.is_empty()).unwrap_or("collection").into();
                        grid.order = effective["order"].as_str().unwrap_or("asc").into();
                    }
                    let before = grid.items.len();
                    if read.mode == Mode::Tab || matches!(read.source, Source::Collections(_) | Source::NotInterested) { grid.items = items; }
                    else { append_distinct(&mut grid.items,items); }
                    grid.cursor = reply.page["nextCursor"].as_str().map(str::to_owned);
                    grid.paged = matches!(read.source, Source::Catalog(_)) && (read.mode == Mode::More || grid.cursor.is_some());
                    // Bound automatic work even if a server cycles opaque cursors.
                    advance = skip_duplicate && read.mode == Mode::More && grid.cursor.is_some() && grid.items.len() == before;
                    grid.rest = grid.cursor.clone();
                    grid.shown = read.view.clone();
                    grid.here = true;
                    grid.error.clear();
                }
                Err(Error::Changed) => return,
                Err(error) if read.mode == Mode::More && (error.code() == Some("invalid_cursor")
                    || error.status() == Some(410) || matches!(error, Error::Plain("This list has changed. Open it again."))) => {
                    handle.borrow_mut().people.clear();
                    handle.borrow_mut().parts = SearchParts::default();
                    this.anew(&p,&handle);
                    return
                }
                Err(error) => {
                    let mut grid = handle.borrow_mut();
                    if matches!(read.source, Source::NotInterested) {
                        grid.items.clear();
                        grid.error = this.ui.language().word(crate::localize::Key::LugeBrowseNotInterestedFailed).into();
                    } else if read.mode == Mode::First && grid.id == "search" {
                        grid.parts.failed.push("Titles");
                    } else if read.mode == Mode::Tab {
                        grid.view = grid.shown.clone();
                        grid.cursor = grid.rest.clone();
                        drop(grid);
                        this.ui.notice(&error.text("Couldn't load these titles."));
                    } else if read.mode == Mode::More || !grid.items.is_empty() {
                        drop(grid);
                        this.ui.notice(&error.text("Couldn't load more titles. Press Down to retry."));
                    } else { grid.error = error.text("This page couldn't be loaded."); }
                }
            }
            {
                let mut grid = handle.borrow_mut();
                grid.busy = false;
                grid.pending_search = false;
            }
            if advance {
                this.read_page(&p,&handle,Mode::More,false);
                return
            }
            this.draw_grid(&p,&handle);
            if read.mode == Mode::First { this.grid_options(&p,&handle); }
            if read.mode == Mode::First && success && matches!(read.source, Source::Search) {
                this.remember_hits(&p,&handle,read.ticket,serial);
            }
        });
    }

    pub(in crate::runtime::browse) fn clear_request_hits(&self, denied: bool) {
        let grids: Vec<_> = self.state.borrow().grids.values().cloned().collect();
        for handle in grids {
            let mut grid = handle.borrow_mut();
            match grid.source {
                Source::Search if grid.parts.grant.is_some() => {
                    grid.parts.grant = None;
                    if std::mem::take(&mut grid.parts.waiting_requests) { grid.parts.pending -= 1; }
                    grid.parts.requests.clear();
                    grid.parts.showing_requests = false;
                    grid.parts.failed.retain(|name| *name != "Requests");
                }
                Source::Requests if denied => {
                    grid.interrupt();
                    grid.items.clear();
                    grid.pending_search = false;
                }
                Source::Personal(false) if denied => {
                    grid.items.retain(|item| !text(&item["Id"]).starts_with("request:"));
                }
                _ => continue,
            }
            drop(grid);
            self.repaint_cached_grid(&handle);
        }
    }

    fn eligible_hits(&self, p: &Page, handle: &Handle, ticket: u64, serial: u64) -> bool {
        let grid = handle.borrow();
        self.live(p) && self.state.borrow().search.serial == serial && grid.parts.ticket == Some(ticket)
            && (!grid.items.is_empty() || !grid.people.is_empty() || !grid.parts.boxes.is_empty()
                || !grid.parts.requests.is_empty() && grid.parts.grant.is_some() && grid.parts.grant == self.request_grant(p))
    }

    fn remember_hits(&self, p: &Page, handle: &Handle, ticket: u64, serial: u64) {
        if !self.eligible_hits(p,handle,ticket,serial) { return }
        let query = handle.borrow().query.trim().to_owned();
        let (this,p,handle) = (self.clone(),p.clone(),handle.clone());
        self.ui.spawn(async move {
            this.ui.delay(SEARCH_SETTLED_MS).await;
            if !this.eligible_hits(&p,&handle,ticket,serial) { return }
            let pause = this.state.borrow().search.pause.clone();
            let words = remember_search(&mut this.ui.saved().store.borrow_mut(),p.who.fields(),&query,pause.as_deref());
            handle.borrow_mut().words = words;
            this.state.borrow_mut().search.pause = Some(query);
        });
    }

    // People and counts belong to the cached result set. A visit can end
    // while those optional reads are in flight. Paint only its current visit.
    fn repaint_cached_grid(&self, handle: &Handle) {
        let id = handle.borrow().id.clone();
        if !self.ui.at("grid",&id) { return }
        let Ok(current) = self.page() else { return };
        if self.state.borrow().grids.get(&id).is_some_and(|grid| Rc::ptr_eq(grid,handle)) {
            self.draw_grid(&current,handle);
        }
    }

    // Optional hits belong to the query, even across a page turn or a visit to Details.
    fn search_part(&self, p: &Page, handle: &Handle, ticket: u64, part: &'static str,
        read: impl Future<Output = Result<Value>> + 'static) {
        let (this,p,handle) = (self.clone(),p.clone(),handle.clone());
        let serial = self.state.borrow().search.serial;
        self.ui.spawn(async move {
            let result = read.await;
            if !this.live(&p) || handle.borrow().parts.ticket != Some(ticket) { return }
            if part == "Requests" {
                if handle.borrow().parts.grant.is_none() { return }
                handle.borrow_mut().parts.waiting_requests = false;
            }
            let mut grid = handle.borrow_mut();
            let first_hit = !grid.busy && grid.here && grid.items.is_empty() && grid.people.is_empty() && grid.parts.boxes.is_empty() && grid.parts.requests.is_empty();
            grid.parts.pending -= 1;
            match result {
                _ if part == "Requests" && grid.parts.grant != this.request_grant(&p) => {}
                Ok(rows) if part == "Requests" => {
                    let mut seen = std::collections::HashSet::new();
                    let suggestions: Vec<_> = list(&rows).iter().filter(|row| {
                        let kind = text(&row["mediaType"]);
                        let id = row["tmdbId"].as_u64().unwrap_or_default();
                        row["availability"] != "available" && matches!(kind, "movie" | "series")
                            && grid.search_type.is_none_or(|selected| selected == kind)
                            && id > 0 && seen.insert((kind.to_owned(),id))
                    }).cloned().collect();
                    grid.parts.requests = this.request_items(&suggestions);
                }
                Ok(rows) if part == "People" => grid.people = list(&rows).to_vec(),
                Ok(rows) => {
                    grid.parts.boxes.clear();
                    append_distinct(&mut grid.parts.boxes,list(&rows).to_vec());
                }
                Err(_) => grid.parts.failed.push(part),
            }
            drop(grid);
            this.repaint_cached_grid(&handle);
            if first_hit { this.remember_hits(&p,&handle,ticket,serial); }
        });
    }

    fn later_counts(&self, p: &Page, handle: &Handle, id: &str) {
        let (this,p,handle,id) = (self.clone(),p.clone(),handle.clone(),id.to_owned());
        self.ui.spawn(async move {
            let Ok(counts) = titles::get_person_filmography_counts(this.ui.client(),&p.who,&id).await else { return };
            if this.live(&p) && handle.borrow().counts.is_none() {
                handle.borrow_mut().counts = Some(counts);
                this.repaint_cached_grid(&handle);
            }
        });
    }

    pub(super) fn grid_options(&self, p: &Page, handle: &Handle) {
        let (n,scope,ready) = {
            let mut grid = handle.borrow_mut();
            let (n,scope) = match grid.source {
                Source::Catalog(n) => (n,grid.scope.clone()),
                Source::Personal(favorites) => (None,json!({"source":if favorites {"favorites"} else {"watchlist"}})),
                _ => return,
            };
            if grid.options.is_some() || grid.loading_options.is_some() { return }
            let ready = Shared::default();
            grid.loading_options = Some(ready.clone());
            (n,scope,ready)
        };
        let Ok(api) = self.ui.library(&p.who) else {
            handle.borrow_mut().loading_options = None;
            ready.finish(());
            return
        };
        let (this,page,target,ratings) = (self.clone(),p.clone(),handle.clone(),api.clone());
        self.ui.spawn(async move {
            if let Ok(data) = ratings.get_ratings_capability().await {
                if this.live(&page) { target.borrow_mut().ratings = data["sources"].clone(); }
            }
        });
        let (this,p,handle) = (self.clone(),p.clone(),handle.clone());
        self.ui.spawn(async move {
            let options = api.get_catalog_filter_options(n,&scope).await.ok();
            if this.live(&p) {
                let mut grid = handle.borrow_mut();
                grid.options = options;
                grid.loading_options = None;
            }
            ready.finish(());
        });
    }

    pub(super) fn typing(&self, p: &Page, handle: &Handle, query: &str) {
        {
            let mut grid = handle.borrow_mut();
            grid.ticket += 1;
            grid.query = query.into();
            grid.search_params = None;
            grid.items.clear();
            grid.cursor = None;
            grid.rest = None;
            grid.error.clear();
            grid.here = false;
            grid.busy = false;
            grid.people.clear();
            grid.parts = SearchParts::default();
            grid.showing_people = false;
            grid.pending_search = true;
        }
        let serial = {
            let mut state = self.state.borrow_mut();
            state.search.serial += 1;
            state.search.serial
        };
        self.draw_grid(p,handle);
        let (this,p,handle) = (self.clone(),p.clone(),handle.clone());
        self.ui.spawn(async move {
            this.ui.delay(350).await;
            if this.current(&p) && this.state.borrow().search.serial == serial {
                this.read_grid(&p,&handle,Mode::First);
            }
        });
    }
}
