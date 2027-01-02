use super::*;
use crate::localize::Key as K;

type Pairs = &'static [(&'static str,&'static str)];
const SORT: Pairs = &[("added","Recently Saved"),("title","Title A–Z"),("movies","Movies"),("series","Series")];
const FILTER: Pairs = &[("all","All items"),("movies","Movies"),("series","Series"),("episodes","Episodes"),
    ("unwatched","Unwatched"),("in-progress","In progress"),("watched","Watched")];
const WATCH: Pairs = &[("unwatched","Unwatched"),("in_progress","In Progress"),("watched","Watched"),
    ("favorited","Favorited"),("watchlist","Watchlist")];
const SEARCH_TYPES: [(Option<&str>, K, &str); 3] = [
    (None, K::LugeBrowseSearchAll, "All"),
    (Some("movie"), K::LugeBrowseSearchMovies, "Movies"),
    (Some("series"), K::LugeBrowseSearchSeries, "Series"),
];

fn label<'a>(pairs: Pairs, id: &'a str) -> &'a str {
    pairs.iter().find(|pair| pair.0 == id).map_or(id, |p| p.1)
}

fn personal_order_label<'a>(lang: crate::localize::Language, id: &str, fallback: &'a str) -> &'a str {
    match id {
        "added" => lang.caption(K::LugeBrowseRecentlySaved, fallback),
        "title" => lang.caption(K::LugeBrowseTitleAscending, fallback),
        "movies" => lang.word(K::LugeBrowseMoviesFirst),
        "series" => lang.word(K::LugeBrowseSeriesFirst),
        _ => fallback,
    }
}

fn saved_sort_label(lang: crate::localize::Language, id: &str) -> &str {
    let (key, label) = match id {
        "title" => (K::LugeBrowseSortTitle, "Title"),
        "added_at" => (K::LugeBrowseSortAdded, "Date Added"),
        "release_date" => (K::LugeBrowseSortReleased, "Release Date"),
        "last_air_date" => (K::LugeBrowseSortLatestEpisodeAirDate, "Latest Episode Air Date"),
        "latest_episode_added" => (K::LugeBrowseSortLatestEpisodeAdded, "Latest Episode Added"),
        "year" => (K::LugeBrowseSortYear, "Year"),
        "content_rating" => (K::LugeBrowseSortContentRating, "Content Rating"),
        "runtime" => (K::LugeBrowseSortDuration, "Duration"),
        "rating_imdb" => (K::LugeBrowseSortImdbRating, "IMDb Rating"),
        "rating_tmdb" => (K::LugeBrowseSortTmdbRating, "TMDB Rating"),
        "rating_rt_critic" => (K::LugeBrowseSortRtCriticRating, "RT Critic Rating"),
        "rating_rt_audience" => (K::LugeBrowseSortRtAudienceRating, "RT Audience Rating"),
        "resolution" => (K::LugeBrowseSortResolution, "Resolution"),
        "bitrate" => (K::LugeBrowseSortBitrate, "Bitrate"),
        _ => return id,
    };
    lang.caption(key, label)
}

fn facet_label<'a>(lang: crate::localize::Language, id: &str, title: &'a str) -> &'a str {
    let key = match id {
        "genre" => K::LugeBrowseFacetGenre,
        "decade" => K::LugeBrowseFacetDecade,
        "watch_status" => K::LugeBrowseFacetWatchStatus,
        "content_rating" => K::LugeBrowseFacetContentRating,
        "resolution" => K::LugeBrowseFacetResolution,
        "dynamic_range" => K::LugeBrowseFacetDynamicRange,
        "studio" => K::LugeBrowseFacetStudio,
        "network" => K::LugeBrowseFacetNetwork,
        "country" => K::LugeBrowseFacetCountry,
        "audio_language" => K::LugeBrowseFacetAudioLanguage,
        "subtitle_language" => K::LugeBrowseFacetSubtitleLanguage,
        "original_language" => K::LugeBrowseFacetOriginalLanguage,
        _ => return title,
    };
    lang.caption(key, title)
}

impl Grid {
    fn has_filters(&self) -> bool {
        !self.letter.is_empty() || !query_groups(&self.filters).is_empty()
            || matches!(self.filters["is"][0].as_str(), Some(kind) if kind != "all")
    }

    fn fields(&self) -> Vec<Value> {
        let kind = sort_relevance(&[self.library["type"].as_str().unwrap_or("movies")], self.kind.unwrap_or_default());
        let mut fields = sort_options(kind,&json!({"includePersonalized":true,"shownRatingSources":self.ratings,"keep":self.sort}));
        if self.scope.is_object() {
            fields.insert(0,json!({"id":"collection","label":"Restore Default Order","order":"asc"}));
        }
        fields
    }

    pub(super) fn pills(&self, lang: crate::localize::Language) -> Value {
        if self.id == "search" {
            let (_, key, label) = SEARCH_TYPES.iter().find(|row| row.0 == self.search_type).unwrap();
            return json!([{"what":"search-type","icon":"filter","label":lang.caption(*key,label),"dim":""}])
        }
        if let Some((movie,started)) = self.box_target() {
            let label = if started { lang.caption(K::LugeBrowseBoxContinue,"Continue") }
                else { lang.caption(K::CommonPlay,"Play") };
            return json!([{"what":"box-play","icon":"play","label":label,"dim":movie["Name"]}])
        }
        if self.look == "personal" && !self.sort.is_empty() {
            let filter = self.filters["is"][0].as_str().unwrap_or("all");
            let sort = self.saved_sort.as_ref().map(|(id,_)| saved_sort_label(lang,id)).unwrap_or_else(|| personal_order_label(lang,&self.sort,label(SORT,&self.sort)));
            let mut pills = json!([
                {"what":"sort","icon":"sort","label":format!("{} · {sort}",lang.caption(K::LibrarySort,"Sort")),"dim":""},
                {"what":"filter","icon":"filter","label":format!("{} · {}",lang.caption(K::FiltersTitle,"Filter"),label(FILTER,filter)),"dim":""}
            ]);
            if self.here && !self.busy && self.error.is_empty() && self.shown().is_empty() && self.has_filters() {
                pills.as_array_mut().unwrap().push(json!({
                    "what":"clear-filters","icon":"filter","label":lang.caption(K::LugeBrowseClearFilters,"Clear filters"),"dim":""
                }));
            }
            return pills
        }
        if matches!(self.source, Source::Collections(_)) && !self.items.is_empty() {
            return json!([{"what":"groups","label":"Browse by group","icon":"filter","dim":""}])
        }
        if !matches!(self.source, Source::Catalog(_)) { return json!([]) }
        let count = self.filters.as_object().into_iter().flat_map(|m| m.values()).filter(|v| !list(v).is_empty()).count();
        let fields = self.fields();
        let sort = fields.iter().find(|row| row["id"] == self.sort).map_or(self.sort.as_str(), |row| text(&row["label"]));
        let sort = if self.sort == "collection" { "Collection Order" } else { sort };
        let filter = lang.caption(K::FiltersTitle,"Filter");
        let sort_label = lang.caption(K::LibrarySort,"Sort");
        let mut pills = json!([
            {"what":"sort","icon":"sort","label":format!("{sort_label} · {sort}"),"dim":sort_direction_label(&self.sort,&self.order)},
            {"what":"filter","icon":"filter","label":if count > 0 { format!("{filter} · {count}") } else { filter.into() },"dim":""}
        ]);
        let sharing = self.sharing.as_ref().filter(|_| !self.sharing_write);
        if self.home_pin.is_some() || sharing.is_some() {
            let state = sharing.map(|share| lang.word(if share.shared { K::LugeBrowseVisibleHousehold }
                else { K::LugeBrowseOnlyThisProfile }));
            pills.as_array_mut().unwrap().push(json!({
                "what":"collection-placement","icon":"settings","label":lang.word(K::LugeBrowseWhereItShows),
                "dim":state.unwrap_or_default()
            }));
        }
        if self.here && !self.busy && self.error.is_empty() && self.items.is_empty()
            && self.cursor.is_none() && self.has_filters() {
            pills.as_array_mut().unwrap().push(json!({
                "what":"clear-filters","icon":"filter","label":lang.caption(K::LugeBrowseClearFilters,"Clear filters"),"dim":""
            }));
        }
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
        if what == "collection-placement" {
            self.collection_placement_menu(p,handle);
            return
        }
        if what == "box-play" {
            let movie = handle.borrow().box_target().map(|(row,_)| row.clone());
            if let Some(movie) = movie.filter(|_| self.current(p)) { self.play_card(p, movie); }
            return
        }
        if what == "search-type" {
            if handle.borrow().id != "search" { return }
            let now = handle.borrow().search_type;
            let lang = self.ui.language();
            let rows: Vec<_> = SEARCH_TYPES.iter().map(|&(kind,key,label)| {
                json!({"label":lang.caption(key,label),"selected":kind == now})
            }).collect();
            let (this, p, handle) = (self.clone(), p.clone(), handle.clone());
            self.ui.panel(json!({"title":lang.caption(K::LugeBrowseSearchType,"Media Type"),"lines":rows}), move |i| {
                if !this.current(&p) { return }
                let Some(&(kind,_,_)) = SEARCH_TYPES.get(i) else { return };
                this.ui.close();
                if kind == handle.borrow().search_type { return }
                handle.borrow_mut().search_type = kind;
                let query = handle.borrow().query.clone();
                this.typing(&p, &handle, &query);
            }, None);
            return
        }
        if what == "clear-filters" {
            {
                let mut grid = handle.borrow_mut();
                if !matches!(grid.source, Source::Catalog(_) | Source::Personal(_)) || grid.busy || !grid.shown().is_empty()
                    || grid.cursor.is_some() || !grid.has_filters() { return }
                grid.filters = json!({});
                grid.letter.clear();
                grid.all = true;
            }
            self.anew(p,handle);
            return
        }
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
            if !matches!(grid.source, Source::Personal(_)) || !matches!(what, "sort" | "filter") { return }
            let sort = what == "sort";
            let pairs = if sort { SORT } else { FILTER };
            let now = if sort { grid.sort.as_str() } else { grid.filters["is"][0].as_str().unwrap_or("all") };
            let lang = self.ui.language();
            let advanced = grid.options.is_some();
            let fields = if sort && advanced {
                sort_options("any",&json!({"shownRatingSources":grid.ratings})).into_iter().filter(|v| {
                    let id = text(&v["id"]);
                    !matches!(id, "author" | "narrator" | "series")
                        && id.strip_prefix("rating_").is_none_or(|source| list(&grid.ratings).iter().any(|rating| rating == source))
                }).collect::<Vec<_>>()
            } else { vec![] };
            let mut at = pairs.iter().position(|pair| pair.0 == now).map_or(-1, |n| n as i32);
            let mut lines: Vec<_> = pairs.iter().map(|&(id,words)| json!({"label":if sort { personal_order_label(lang,id,words) } else { words },
                "selected":id == now && (!sort || grid.saved_sort.is_none())})).collect();
            if sort {
                for field in &fields {
                    let id = text(&field["id"]);
                    let selected = grid.saved_sort.as_ref().filter(|(saved,_)| saved == id);
                    if selected.is_some() { at = lines.len() as i32; }
                    lines.push(json!({"label":saved_sort_label(lang,id),"selected":selected.is_some(),
                        "value":selected.map(|(_,order)| sort_direction_label(id,order))}));
                }
            } else if advanced {
                lines.push(json!({"label":lang.caption(K::LugeBrowseAdvancedFilters,"Library Filters"),"more":true}));
            }
            drop(grid);
            self.ui.panel(json!({"eyebrow":lang.word(if sort { K::LugeBrowseSortBy } else { K::LugeBrowseFilterBy }).to_uppercase(),
                "title":if sort { lang.caption(K::LibrarySort,"Sort") } else { lang.caption(K::FiltersTitle,"Filter") },"at":at,"lines":lines}), move |n| {
                if !this.current(&p) { return }
                if !sort && advanced && n == pairs.len() {
                    let draft = {
                        let grid = handle.borrow();
                        Draft { page:p.clone(), handle:handle.clone(), facets:Rc::new(facets(grid.options.as_ref().unwrap())),
                            keep:None, filters:grid.filters.clone(), all:grid.all }
                    };
                    this.filters(draft,0);
                    return
                }
                let mut reload = false;
                if let Some(&(id,_)) = pairs.get(n) {
                    let mut grid = handle.borrow_mut();
                    if sort {
                        grid.sort = id.into();
                        reload = grid.saved_sort.take().is_some();
                    } else { grid.filters["is"] = json!([id]); }
                } else if let Some(field) = n.checked_sub(pairs.len()).and_then(|i| fields.get(i)) {
                    let mut grid = handle.borrow_mut();
                    let id = key(&field["id"]);
                    let order = grid.saved_sort.as_ref().filter(|(saved,_)| saved == &id).map_or_else(
                        || key(&field["order"]), |(_,order)| if order == "asc" { "desc".into() } else { "asc".into() });
                    grid.saved_sort = Some((id,order));
                    reload = true;
                } else { return }
                this.ui.close();
                if reload { this.anew(&p,&handle); }
                else { this.draw_grid(&p,&handle); }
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
                json!({"label":field["label"],"selected":on,"value":value})
            }).collect();
            drop(grid);
            let lang = self.ui.language();
            self.ui.panel(json!({"eyebrow":lang.word(K::LugeBrowseSortBy).to_uppercase(),
                "title":lang.caption(K::LibrarySort,"Sort"),"at":at,"lines":lines}),move |n| {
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
            json!({"label":facet_label(self.ui.language(),facet.id,facet.title),"more":true,"value":value})
        }).collect();
        let n = lines.len();
        let lang = self.ui.language();
        lines.push(json!({"label":lang.word(K::LugeBrowseFilterMatch).to_uppercase(),"heading":true}));
        lines.push(json!({"label":lang.word(K::LugeBrowseFilterMatchAll),"selected":draft.all}));
        lines.push(json!({"label":lang.word(K::LugeBrowseFilterMatchAny),"selected":!draft.all}));
        if let Some(key) = &draft.keep {
            let preserve = read_preserve(&self.ui.saved().store.borrow(),Some(key));
            lines.push(json!({"label":lang.word(K::LugeBrowseFilterOptions).to_uppercase(),"heading":true}));
            lines.push(json!({"label":lang.word(K::LugeBrowsePreserveFilters),"on":preserve}));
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
        self.facet_panel(draft,n,String::new(),0);
    }

    fn facet_panel(&self, draft: Draft, n: usize, prefix: String, at: usize) {
        let facet = &draft.facets[n];
        let single = facet.id == "watch_status";
        let search = facet.options.len() > 12;
        let clear = !list(&draft.filters[facet.id]).is_empty();
        let needle = prefix.to_lowercase();
        let options: Vec<_> = facet.options.iter().filter(|(_,label)| label.to_lowercase().starts_with(&needle)).cloned().collect();
        let mut lines: Vec<_> = options.iter().map(|(value,label)| {
            let on = list(&draft.filters[facet.id]).iter().any(|v| v == value);
            if single { json!({"label":label,"selected":on}) } else { json!({"label":label,"on":on}) }
        }).collect();
        if clear {
            lines.insert(0, json!({"label":self.ui.language().caption(K::FiltersClear,"Clear")}));
        }
        let search_at = usize::from(clear);
        if search {
            lines.insert(search_at, json!({"label":self.ui.language().caption(K::NavSearch,"Search"),"value":prefix,"more":true}));
        }
        if !prefix.is_empty() {
            lines.insert(search_at + 1, json!({"label":self.ui.language().caption(K::ShellFieldClear,"Clear")}));
        }
        let (app,outer) = (self.clone(),draft.clone());
        let back = Rc::new(move || { if app.current(&outer.page) { app.filters(outer.clone(),n); } });
        let this = self.clone();
        let lang = self.ui.language();
        let title = facet_label(lang,facet.id,facet.title);
        let instructions = lang.caption(K::LugeBrowseFacetPrefix,"Search by the start of the name.");
        let empty = lang.caption(K::SearchEmpty,"No results");
        self.ui.panel(json!({"eyebrow":"FILTER","title":title,"at":at,"lines":lines,
            "text":if !prefix.is_empty() && options.is_empty() { empty } else { "" }}),move |i| {
            if !this.current(&draft.page) { return }
            let facet = &draft.facets[n];
            if clear && i == 0 {
                let mut next = draft.clone();
                next.filters.as_object_mut().unwrap().remove(facet.id);
                return this.facet_panel(next,n,prefix.clone(),0)
            }
            if search && i == search_at {
                let (app,draft) = (this.clone(),draft.clone());
                let (back, prior, original) = (app.clone(), draft.clone(), prefix.clone());
                let title = facet_label(lang,facet.id,facet.title);
                this.ui.panel_text(title,instructions,&prefix,lang.caption(K::NavSearch,"Search"),
                    move |entered| {
                        if app.current(&draft.page) { app.facet_panel(draft.clone(),n,entered.trim().into(),search_at); }
                    }, Rc::new(move || {
                        if back.current(&prior.page) { back.facet_panel(prior.clone(),n,original.clone(),search_at); }
                    }));
                return
            }
            if !prefix.is_empty() && i == search_at + 1 {
                return this.facet_panel(draft.clone(),n,String::new(),search_at)
            }
            let reserved = usize::from(clear) + usize::from(search) + usize::from(!prefix.is_empty());
            let Some((value,_)) = i.checked_sub(reserved).and_then(|n| options.get(n)) else { return };
            let mut chosen = list(&draft.filters[facet.id]).to_vec();
            if chosen.iter().any(|v| v == value) { chosen.retain(|v| v != value); }
            else {
                if single { chosen.clear(); }
                chosen.push(json!(value));
            }
            let mut next = draft.clone();
            next.filters[facet.id] = Value::Array(chosen);
            let at = i - usize::from(clear) + usize::from(!list(&next.filters[facet.id]).is_empty());
            this.facet_panel(next,n,prefix.clone(),at);
        },Some(back));
    }
}
