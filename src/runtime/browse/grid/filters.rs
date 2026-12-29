use super::*;

type Pairs = &'static [(&'static str,&'static str)];
const SORT: Pairs = &[("added","Date Added"),("title","Title A–Z"),("movies","Movies First"),("series","Series First")];
const FILTER: Pairs = &[("all","All items"),("movies","Movies"),("series","Series"),("episodes","Episodes"),
    ("unwatched","Unwatched"),("in-progress","In progress"),("watched","Watched")];
const WATCH: Pairs = &[("unwatched","Unwatched"),("in_progress","In Progress"),("watched","Watched"),
    ("favorited","Favorited"),("watchlist","Watchlist")];

fn label<'a>(pairs: Pairs, id: &'a str) -> &'a str {
    pairs.iter().find(|pair| pair.0 == id).map_or(id, |p| p.1)
}

impl Grid {
    fn fields(&self) -> Vec<Value> {
        let kind = sort_relevance(&[self.library["type"].as_str().unwrap_or("movies")], self.kind.unwrap_or_default());
        let mut fields = sort_options(kind,&json!({"includePersonalized":true,"shownRatingSources":self.ratings,"keep":self.sort}));
        if self.scope.is_object() {
            fields.insert(0,json!({"id":"collection","label":"Restore Default Order","order":"asc"}));
        }
        fields
    }

    pub(super) fn pills(&self) -> Value {
        if self.look == "personal" && !self.sort.is_empty() {
            let filter = self.filters["is"][0].as_str().unwrap_or("all");
            return json!([
                {"what":"sort","icon":"sort","label":format!("Sort · {}",label(SORT,&self.sort)),"dim":""},
                {"what":"filter","icon":"filter","label":format!("Filter · {}",label(FILTER,filter)),"dim":""}
            ])
        }
        if matches!(self.source, Source::Collections(_)) && !self.items.is_empty() {
            return json!([{"what":"groups","label":"Browse by group","icon":"filter","dim":""}])
        }
        if !matches!(self.source, Source::Catalog(_)) { return json!([]) }
        let count = self.filters.as_object().into_iter().flat_map(|m| m.values()).filter(|v| !list(v).is_empty()).count();
        let fields = self.fields();
        let sort = fields.iter().find(|row| row["id"] == self.sort).map_or(self.sort.as_str(), |row| text(&row["label"]));
        let sort = if self.sort == "collection" { "Collection Order" } else { sort };
        let mut pills = json!([
            {"what":"sort","icon":"sort","label":format!("Sort · {sort}"),"dim":sort_direction_label(&self.sort,&self.order)},
            {"what":"filter","icon":"filter","label":if count > 0 { format!("Filter · {count}") } else { "Filter".into() },"dim":""}
        ]);
        if self.shuffle_allowed {
            let label = if self.scope.is_object() { "Shuffle Collection" } else { "Shuffle Library" };
            pills.as_array_mut().unwrap().push(json!({"what":"shuffle","icon":"switch","label":label,"dim":""}));
        }
        pills
    }
}

struct Facet {
    id: &'static str,
    title: &'static str,
    options: Vec<(String,String)>,
}

fn facets(from: &Value) -> Vec<Facet> {
    let fields = [
        ("genre","Genre","genres"),("decade","Decade",""),("watch_status","Watch Status",""),
        ("content_rating","Content Rating","contentRatings"),("resolution","Resolution","resolutions"),
        ("dynamic_range","Dynamic Range",""),("studio","Studio","studios"),("network","Network","networks"),
        ("country","Country","countries"),("audio_language","Audio Language","audioLanguages"),
        ("subtitle_language","Subtitle Language","subtitleLanguages"),("original_language","Original Language","originalLanguages"),
    ];
    fields.into_iter().filter_map(|(id,title,field)| {
        let options: Vec<(String,String)> = match id {
            "decade" => [2020,2010,2000,1990,1980,1970,1960].into_iter().map(|n| (n.to_string(),format!("{n}s"))).collect(),
            "watch_status" => WATCH.iter().map(|&(v,l)| (v.into(),l.into())).collect(),
            "dynamic_range" => vec![("hdr".into(),"HDR".into()),("dolby_vision".into(),"Dolby Vision".into())],
            _ => {
                let mut values: Vec<_> = list(&from[field]).iter().filter_map(Value::as_str).collect();
                values.sort_unstable();
                values.dedup();
                values.sort_by_cached_key(|s| s.to_lowercase());
                values.into_iter().map(|v| (v.into(),v.into())).collect()
            }
        };
        (!options.is_empty()).then_some(Facet { id,title,options })
    }).collect()
}

#[derive(Clone)]
struct Draft {
    page: Page,
    handle: Handle,
    facets: Rc<Vec<Facet>>,
    keep: Option<String>,
    filters: Value,
    all: bool,
}

impl Browse {
    pub(super) fn pill(&self, p: &Page, handle: &Handle, what: &str) {
        let grid = handle.borrow();
        let (this,p,handle) = (self.clone(),p.clone(),handle.clone());
        if what == "shuffle" {
            if grid.shuffle_allowed {
                if let Some(queue) = &grid.shuffle { queue.press(&self.ui,&p.who); }
            }
            return
        }
        if grid.saving_sort { self.ui.notice("Saving the collection order…"); return }
        if matches!(grid.source, Source::Collections(_)) {
            let mut lines = vec![];
            let mut routes = vec![];
            let mut previous = None;
            for item in &grid.items {
                let card = &item["CollectionCard"];
                let personal = card["source"] == "user";
                let group = (item["GroupIndex"].as_u64(),personal);
                if previous != Some(group) {
                    let name = item["Group"].as_str().unwrap_or("Library");
                    let label = if personal && name != "Personal" { format!("Personal · {name}") } else { name.into() };
                    lines.push(json!({"label":label,"heading":true}));
                    previous = Some(group);
                }
                let source = if personal { "user_collection" } else { "library_collection" };
                let route = format!("collection:{source}:{}:{}:{}",key(&card["libraryId"]),key(&item["Id"]),key(&item["Name"]));
                routes.push((lines.len(),route));
                lines.push(json!({"label":item["Name"],"more":true}));
            }
            drop(grid);
            self.ui.panel(json!({"title":"Collections","lines":lines}), move |i| {
                if !this.current(&p) { return }
                if let Some((_,route)) = routes.iter().find(|(n,_)| *n == i) {
                    this.ui.close();
                    this.ui.page("go", "", json!(["grid", route]));
                }
            },None);
        } else if grid.look == "personal" {
            let sort = what == "sort";
            let pairs = if sort { SORT } else { FILTER };
            let now = if sort { grid.sort.as_str() } else { grid.filters["is"][0].as_str().unwrap_or("all") };
            let at = pairs.iter().position(|pair| pair.0 == now).map_or(-1, |n| n as i32);
            let lines: Vec<_> = pairs.iter().map(|&(id,words)| json!({"label":words,"on":id == now,"round":true})).collect();
            drop(grid);
            self.ui.panel(json!({"eyebrow":if sort { "SORT BY" } else { "FILTER BY" },
                "title":if sort { "Sort" } else { "Filter" },"at":at,"lines":lines}), move |n| {
                if !this.current(&p) { return }
                let Some(&(id,_)) = pairs.get(n) else { return };
                if sort { handle.borrow_mut().sort = id.into(); }
                else { handle.borrow_mut().filters = json!({"is":[id]}); }
                this.ui.close();
                this.draw_grid(&p,&handle);
            },None);
        } else if what == "filter" {
            let draft = Draft { page:p, handle, facets:Rc::new(facets(grid.options.as_ref().unwrap_or(&Value::Null))),
                keep:grid.keep.clone(), filters:grid.filters.clone(), all:grid.all };
            drop(grid);
            self.filters(draft,0);
        } else {
            let fields = grid.fields();
            let at = fields.iter().position(|f| f["id"] == grid.sort).map_or(-1, |n| n as i32);
            let lines: Vec<_> = fields.iter().map(|field| {
                let on = field["id"] == grid.sort;
                let value = if !on { String::new() } else if grid.sort == "collection" { "Default".into() }
                    else { format!("{} {}",sort_direction_label(&grid.sort,&grid.order),if grid.order == "asc" { "↑" } else { "↓" }) };
                json!({"label":field["label"],"on":on,"value":value})
            }).collect();
            drop(grid);
            self.ui.panel(json!({"eyebrow":"SORT BY","title":"Sort","at":at,"lines":lines}),move |n| {
                if !this.current(&p) { return }
                let Some(field) = fields.get(n) else { return };
                let scope = handle.borrow().scope.clone();
                if scope.is_object() {
                    let sort = key(&field["id"]);
                    let order = {
                        let grid = handle.borrow();
                        if sort == grid.sort && sort != "collection" {
                            if grid.order == "asc" { "desc".to_owned() } else { "asc".to_owned() }
                        } else { key(&field["order"]) }
                    };
                    let (app,page,target) = (this.clone(),p.clone(),handle.clone());
                    let Ok(api) = this.ui.library(&p.who) else { return };
                    handle.borrow_mut().saving_sort = true;
                    let revision = this.ui.panel(json!({"title":"Saving order…","lines":[{"label":"Back"}]}),
                        { let ui = this.ui.clone(); move |_| ui.close() },None);
                    this.ui.spawn(async move {
                        let result = api.save_collection_sort(&scope,&sort,&order).await;
                        target.borrow_mut().saving_sort = false;
                        if !app.current(&page) { return }
                        if app.ui.current_panel() == revision { app.ui.close(); }
                        match result {
                            Ok(()) => app.anew(&page,&target),
                            Err(e) => app.ui.notice(&e.refusal("Couldn't save the order.")),
                        }
                    });
                    return
                }
                {
                    let mut grid = handle.borrow_mut();
                    grid.order = if field["id"] == grid.sort && grid.sort != "collection" {
                        if grid.order == "asc" { "desc".into() } else { "asc".into() }
                    } else { key(&field["order"]) };
                    grid.sort = key(&field["id"]);
                }
                this.ui.close();
                this.anew(&p,&handle);
            },None);
        }
    }

    fn filters(&self, mut draft: Draft, at: usize) {
        let (pending,missing) = {
            let grid = draft.handle.borrow();
            if let Some(options) = &grid.options { draft.facets = Rc::new(facets(options)); }
            (grid.loading_options.clone(),grid.options.is_none())
        };
        let mut lines: Vec<_> = draft.facets.iter().map(|facet| {
            let value = match list(&draft.filters[facet.id]) {
                [] => "Any".into(),
                [one] => facet.options.iter().find(|pair| one == &pair.0).map(|p| p.1.clone()).unwrap_or_else(|| key(one)),
                selected => format!("{} selected",selected.len()),
            };
            json!({"label":facet.title,"more":true,"value":value})
        }).collect();
        let n = lines.len();
        lines.push(json!({"label":"MATCH","heading":true}));
        lines.push(json!({"label":"All selected filters","on":draft.all,"round":true}));
        lines.push(json!({"label":"Any selected filter","on":!draft.all,"round":true}));
        if let Some(key) = &draft.keep {
            let preserve = read_preserve(&self.ui.saved().store.borrow(),Some(key));
            lines.push(json!({"label":"OPTIONS","heading":true}));
            lines.push(json!({"label":"Preserve sort & filters","on":preserve}));
        }
        let reset = lines.len();
        let can_reset = draft.filters.as_object().is_some_and(|map| map.values().any(|v| !list(v).is_empty()));
        if can_reset { lines.push(json!({"label":"Reset filters"})); }
        let retry = lines.len();
        if missing {
            lines.push(if pending.is_some() { json!({"label":"Loading more filters…","heading":true}) }
                else { json!({"label":"More filters unavailable · Retry"}) });
        }
        let (app,done) = (self.clone(),draft.clone());
        let back = Rc::new(move || {
            if !app.current(&done.page) { return }
            app.ui.close();
            {
                let mut grid = done.handle.borrow_mut();
                if grid.filters == done.filters && grid.all == done.all { return }
                grid.filters = done.filters.clone();
                grid.all = done.all;
            }
            app.anew(&done.page,&done.handle);
        });
        let this = self.clone();
        let refresh = draft.clone();
        let revision = self.ui.panel(json!({"eyebrow":"FILTER BY","title":"Filters","at":at,"lines":lines}),move |i| {
            if !this.current(&draft.page) { return }
            let mut next = draft.clone();
            if missing && i == retry {
                this.grid_options(&draft.page,&draft.handle);
                return this.filters(next,0)
            }
            if i < n { return this.inside(next,i) }
            if i == n + 1 || i == n + 2 { next.all = i == n + 1; }
            else if can_reset && i == reset { next.filters = json!({}); }
            else if i == n + 4 && draft.keep.is_some() {
                let mut store = this.ui.saved().store.borrow_mut();
                let keep = draft.keep.as_deref();
                let on = read_preserve(&store,keep);
                write_preserve(&mut store,keep,!on);
            } else { return }
            this.filters(next,0);
        },Some(back));
        if let Some(ready) = pending {
            let app = self.clone();
            self.ui.spawn(async move {
                ready.wait().await;
                if app.current(&refresh.page) && app.ui.current_panel() == revision {
                    app.filters(refresh,at);
                }
            });
        }
    }

    fn inside(&self, draft: Draft, n: usize) {
        let facet = &draft.facets[n];
        let single = facet.id == "watch_status";
        let lines: Vec<_> = facet.options.iter().map(|(value,label)| {
            let on = list(&draft.filters[facet.id]).iter().any(|v| v == value);
            let mut line = json!({"label":label,"on":on});
            if single { line["round"] = true.into(); }
            line
        }).collect();
        let (app,outer) = (self.clone(),draft.clone());
        let back = Rc::new(move || { if app.current(&outer.page) { app.filters(outer.clone(),n); } });
        let this = self.clone();
        self.ui.panel(json!({"eyebrow":"FILTER","title":facet.title,"at":0,"lines":lines}),move |i| {
            if !this.current(&draft.page) { return }
            let facet = &draft.facets[n];
            let Some((value,_)) = facet.options.get(i) else { return };
            let mut chosen = list(&draft.filters[facet.id]).to_vec();
            if chosen.iter().any(|v| v == value) { chosen.retain(|v| v != value); }
            else {
                if single { chosen.clear(); }
                chosen.push(json!(value));
            }
            let mut next = draft.clone();
            next.filters[facet.id] = Value::Array(chosen);
            this.inside(next,n);
        },Some(back));
    }
}
