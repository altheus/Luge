use super::*;
use crate::runtime::details::shuffle::GridQueue;
use crate::runtime::catalog::{browse::*, metadata};
mod filters;
mod history;
mod read;
mod placement;
mod share;
mod render;

pub(super) type Handle = Rc<RefCell<Grid>>;

#[derive(Default)]
pub(super) struct Search {
    serial: u64,
    pause: Option<String>,
}

#[derive(Clone)]
enum Source {
    Catalog(Option<i64>),
    Collections(u64),
    Section(Value),
    BoxSet(String, String),
    Personal(bool),
    NotInterested,
    History,
    Person(String),
    Search,
    Requests,
}

#[derive(Default)]
struct SearchParts {
    ticket: Option<u64>,
    boxes: Vec<Value>,
    requests: Vec<Value>,
    grant: Option<u64>,
    waiting_requests: bool,
    showing_requests: bool,
    pending: usize,
    failed: Vec<&'static str>,
}

pub(super) struct Grid {
    #[cfg(test)]
    pub(super) projection: std::cell::Cell<(usize, std::time::Duration)>,
    id: String,
    source: Source,
    look: &'static str,
    eyebrow: &'static str,
    title: String,
    items: Vec<Value>,
    // Only the active library visit can retain a projected prefix.
    prefix: Vec<Value>,
    cursor: Option<String>,
    paged: bool,
    here: bool,
    busy: bool,
    ticket: u64,
    error: String,
    empty: [&'static str; 2],
    sort: String,
    order: String,
    saved_sort: Option<(String, String)>,
    filters: Value,
    all: bool,
    letter: String,
    query: String,
    search_type: Option<&'static str>,
    words: Vec<String>,
    person: Option<Value>,
    view: Value,
    shown: Value,
    rest: Option<String>,
    counts: Option<Value>,
    people: Vec<Value>,
    parts: SearchParts,
    showing_people: bool,
    library: Value,
    kind: Option<&'static str>,
    options: Option<Value>,
    loading_options: Option<Shared<()>>,
    ratings: Value,
    scope: Value,
    keep: Option<String>,
    search_params: Option<crate::runtime::library::Params>,
    pending_search: bool,
    saving_sort: bool,
    restoring_recommendation: bool,
    home_pin: Option<placement::Pin>,
    sharing: Option<crate::runtime::library::Sharing>,
    sharing_read: bool,
    sharing_write: bool,
    shuffle: Option<GridQueue>,
    shuffle_allowed: bool,
}

impl Grid {
    fn box_target(&self) -> Option<(&Value, bool)> {
        let Source::BoxSet(library, _) = &self.source else { return None };
        if self.busy || self.cursor.is_some() || !self.error.is_empty() { return None }
        let movies = || self.items.iter().filter(|row| row["Type"] == "Movie"
            && row["LibraryId"] == library.as_str() && !text(&row["Id"]).is_empty());
        let played = |row: &Value| row["UserData"]["Played"] == true;
        let unfinished = movies().find(|row| !played(row));
        let started = unfinished.is_some() && movies().any(played);
        unfinished.or_else(|| movies().next()).map(|row| (row, started))
    }

    pub(super) fn mark(&mut self, change: &WatchMark) {
        self.prefix.clear();
        for item in &mut self.items { change.apply(item); }
    }

    pub(super) fn interrupt(&mut self) {
        self.prefix = Vec::new();
        self.ticket += 1;
        if self.busy && self.person.is_some() {
            self.view = self.shown.clone();
            self.cursor = self.rest.clone();
        }
        self.busy = false;
    }

    fn new(id: &str) -> Self {
        Self {
            #[cfg(test)]
            projection: Default::default(),
            id:id.into(), source:Source::Search, look:"collection", eyebrow:"", title:String::new(),
            items:vec![], prefix:vec![], cursor:None, paged:false, here:false, busy:false, ticket:0, error:String::new(),
            empty:["Nothing here yet","Titles show here once the server has some."],
            sort:String::new(), order:"asc".into(), saved_sort:None, filters:json!({}), all:true, letter:String::new(),
            query:String::new(), search_type:None, words:vec![], person:None, view:json!({"sort":"newest"}),
            shown:json!({"sort":"newest"}), rest:None, counts:None, people:vec![], parts:SearchParts::default(), showing_people:false,
            library:Value::Null, kind:None, options:None, loading_options:None, ratings:Value::Null, scope:Value::Null, keep:None,
            search_params:None, pending_search:false, saving_sort:false, restoring_recommendation:false,
            home_pin:None, sharing:None, sharing_read:false, sharing_write:false, shuffle:None, shuffle_allowed:false,
        }
    }

    fn catalog_options(&self, cursor: Option<&str>) -> Value {
        let letter = (!self.letter.is_empty()).then_some(&self.letter);
        if let Source::Personal(favorites) = self.source {
            let (sort, order) = self.saved_sort.as_ref().map(|(sort,order)| (sort.as_str(),order.as_str()))
                .unwrap_or(("collection", "desc"));
            return json!({"sort":sort,"order":order,"limit":100,"groups":query_groups(&self.filters),
                "match":if self.all {"all"} else {"any"}, "scope":{"source":if favorites {"favorites"} else {"watchlist"}}})
        }
        json!({"type":self.kind,"sort":if self.scope.is_object() { "collection" } else { self.sort.as_str() },"order":self.order,"limit":100,
            "groups":query_groups(&self.filters),"match":if self.all { "all" } else { "any" },
            "scope":self.scope,"cursor":cursor,"letter":letter})
    }
}

fn today(ms: u64) -> time::Date {
    let second = (ms / 1000) as libc::time_t;
    let mut local = std::mem::MaybeUninit::<libc::tm>::uninit();
    // SAFETY: localtime_r writes one tm on success. Both addresses are valid
    // through the call and no pointer to the local result escapes.
    unsafe {
        if !libc::localtime_r(&second, local.as_mut_ptr()).is_null() {
            let time = local.assume_init();
            if let Ok(date) = time::Date::from_ordinal_date(time.tm_year + 1900, (time.tm_yday + 1) as u16) {
                return date
            }
        }
    }
    time::OffsetDateTime::from_unix_timestamp(second as i64).unwrap_or(time::OffsetDateTime::UNIX_EPOCH).date()
}

impl Browse {
    async fn make_grid(&self, p: &Page, id: &str) -> Result<Grid> {
        let mut parts = id.splitn(4, ':');
        let kind = parts.next().unwrap_or_default();
        let a = parts.next().unwrap_or_default();
        let b = parts.next().unwrap_or_default();
        let name = parts.next().unwrap_or_default();
        let (first,rest) = name.split_once(':').unwrap_or((name,""));
        let mut grid = Grid::new(id);
        grid.source = match kind {
            "browse" | "collections" => {
                let library = self.selected_library(p,a,b).await?.ok_or_else(Error::invalid)?;
                if !self.current(p) { return Err(Error::Changed) }
                let number = library["id"].as_i64().ok_or_else(Error::invalid)?;
                grid.library = library;
                if kind == "collections" {
                    grid.look = "collections";
                    grid.title = "Collections".into();
                    grid.empty = ["No collections yet","Collections of this library show here."];
                    Source::Collections(number.try_into().map_err(|_| Error::invalid())?)
                } else {
                    grid.look = "browse";
                    grid.kind = match a { "movies" => Some("Movie"), "series" => Some("Series"), _ => None };
                    grid.sort = "title".into();
                    grid.empty = ["No matching titles","Try another letter or fewer filters."];
                    grid.keep = browse_prefs_key(p.who.fields(), &number.to_string(), grid.kind);
                    let kept = read_browse_prefs(&self.ui.saved().store.borrow(), grid.keep.as_deref());
                    if let Some(state) = kept.filter(|s| SORT_FIELDS.iter().any(|field| s["sort"] == field.0)) {
                        grid.sort = key(&state["sort"]);
                        grid.order = key(&state["order"]);
                        grid.filters = state["filters"].clone();
                        grid.all = state["matchAll"] == true;
                    }
                    Source::Catalog(Some(number))
                }
            }
            "collection" => {
                grid.title = rest.into();
                grid.sort = "collection".into();
                grid.scope = json!({"source":a,"collectionId":first});
                if first.is_empty() || !matches!(a,"user_collection" | "library_collection") { return Err(Error::invalid()) }
                let library = if b.is_empty() {
                    if a != "user_collection" { return Err(Error::invalid()) }
                    None
                } else {
                    let libraries = self.libraries(p).await?;
                    grid.library = list(&libraries).iter().find(|row| key(&row["id"]) == b)
                        .cloned().ok_or_else(Error::invalid)?;
                    Some(grid.library["id"].as_i64().ok_or_else(Error::invalid)?)
                };
                Source::Catalog(library)
            }
            "section" => {
                grid.title = rest.into();
                Source::Section(json!({"libraryId":a.parse::<i64>().ok(),"sectionId":b,"cardLibraryId":first}))
            }
            "boxset" => { grid.title = name.into(); Source::BoxSet(a.into(),b.into()) }
            "favorites" | "watchlist" => {
                let favorites = kind == "favorites";
                grid.look = "personal";
                grid.eyebrow = "Your Silo";
                grid.title = if favorites { "Favorites" } else { "Watchlist" }.into();
                grid.sort = "added".into();
                grid.empty = [if favorites { "No favorites yet" } else { "No watchlist yet" },
                    "Save titles from their page and they’ll be ready for you here."];
                Source::Personal(favorites)
            }
            "not-interested" => {
                let lang = self.ui.language();
                grid.look = "personal";
                grid.title = lang.word(crate::localize::Key::LugeBrowseNotInterestedTitle).into();
                grid.empty = [lang.word(crate::localize::Key::LugeBrowseNotInterestedEmpty), ""];
                Source::NotInterested
            }
            "history" => {
                grid.look = "personal";
                grid.eyebrow = "Your Silo";
                grid.title = "History".into();
                grid.empty = ["Nothing watched yet","What you watch shows here."];
                Source::History
            }
            "person" => {
                let person_id = id.strip_prefix("person:").unwrap_or_default();
                let person = titles::get_person(self.ui.client(),&p.who,person_id).await?;
                grid.look = "person";
                grid.title = text(&person["name"]).into();
                grid.empty = ["No titles found.",""];
                grid.person = Some(json!({"photo":text(&person["photoUrl"]),
                    "initial":titles::cards::cut(&grid.title,1).to_uppercase(),
                    "facts":metadata::person_facts(&person,today(self.ui.now())).join(" · "),
                    "bio":text(&person["bio"]).trim()}));
                Source::Person(person_id.into())
            }
            "requestsearch" => {
                if childs_app(p.who.fields()) { return Err(Error::Plain("This profile can’t make requests here.")) }
                grid.look = "search";
                grid.title = "Search to request".into();
                grid.empty = ["No matches","Try a different title."];
                Source::Requests
            }
            _ => {
                grid.look = "search";
                grid.title = "Search".into();
                grid.empty = ["No matches","Try another title or name."];
                Source::Search
            }
        };
        Ok(grid)
    }

    fn discover_shuffle(&self, p: &Page, handle: &Handle) {
        if p.who.temporary() { return }
        let (kind,id,route,previous) = {
            let mut grid = handle.borrow_mut();
            let Source::Catalog(library) = grid.source else { return };
            let (kind,id) = match text(&grid.scope["source"]) {
                "library_collection" => ("library_collection",key(&grid.scope["collectionId"])),
                "user_collection" => ("user_collection",key(&grid.scope["collectionId"])),
                _ if grid.look == "browse" => {
                    let Some(n) = library else { return };
                    ("library",n.to_string())
                }
                _ => return,
            };
            // Hide the action during revalidation. A transient failure must
            // not erase the existing server handle before the next visit.
            grid.shuffle_allowed = false;
            (kind,id,grid.id.clone(),grid.shuffle.clone())
        };
        let (this,p,handle) = (self.clone(),p.clone(),handle.clone());
        self.ui.spawn(async move {
            let live = || this.current(&p) && this.ui.at("grid",&route)
                && this.state.borrow().grids.get(&route).is_some_and(|g| Rc::ptr_eq(g,&handle));
            if !live() { return }
            let Ok(cap) = this.ui.client().get(&p.who,"/shuffles/capabilities").await else { return };
            if !live() { return }
            if let Some(queue) = GridQueue::offered(&cap,kind,id,route.clone(),p.generation,previous.as_ref()) {
                let mut grid = handle.borrow_mut();
                grid.shuffle = Some(queue);
                grid.shuffle_allowed = true;
                drop(grid);
                this.draw_grid(&p,&handle);
            }
        });
    }

    pub(super) async fn grid_page(&self, p: &Page, id: &str) -> Result<()> {
        let cached = self.state.borrow().grids.get(id).cloned();
        let handle = if let Some(grid) = cached { grid } else {
            let grid = self.make_grid(p,id).await?;
            if !self.current(p) { return Err(Error::Changed) }
            let handle = Rc::new(RefCell::new(grid));
            self.state.borrow_mut().grids.insert(id.into(),handle.clone());
            handle
        };
        self.discover_shuffle(p,&handle);
        self.discover_placement(p,&handle);
        self.discover_sharing(p,&handle);
        if handle.borrow().look == "search" {
            if id == "search" {
                let words = recent_searches(&self.ui.saved().store.borrow(),p.who.fields());
                handle.borrow_mut().words = words;
            }
            self.draw_grid(p,&handle);
            if handle.borrow().pending_search { self.read_grid(p,&handle,read::Mode::First); }
            return Ok(())
        }
        // Membership or the viewer's saved order can change while Details is open.
        // Never reuse a previous collection cursor or a card cached under another source.
        let redraw = self.ui.returning() && self.ui.before() == self.ui.open();
        if handle.borrow().here && (matches!(handle.borrow().source,Source::Personal(false)) || handle.borrow().scope.is_object() || handle.borrow().paged && !redraw
            || handle.borrow().saved_sort.is_some() || matches!(handle.borrow().source,Source::Personal(_)) && !query_groups(&handle.borrow().filters).is_empty()
            || matches!(handle.borrow().source, Source::Collections(_) | Source::NotInterested)) {
            self.anew(p,&handle);
            return Ok(())
        }
        if handle.borrow().here {
            let cards = self.ui.cards(&p.who)?;
            let cards = cards.borrow();
            for item in &mut handle.borrow_mut().items {
                if let Some(cached) = cards.item(text(&item["Id"]), item["LibraryId"].as_str())? {
                    if same_library(cached,item) { *item = cached.clone(); }
                }
            }
            drop(cards);
            self.draw_grid(p,&handle);
            let grid = handle.borrow();
            if grid.cursor.is_some() || grid.items.len() > 100 {
                drop(grid);
                self.grid_options(p,&handle);
                return Ok(())
            }
        }
        self.read_grid(p,&handle,read::Mode::First);
        Ok(())
    }

    pub(super) fn not_interested_menu(&self, p: &Page, id: &str) {
        use crate::localize::Key as K;
        let Some(grid) = self.state.borrow().grids.get("not-interested").cloned() else { return };
        if grid.borrow().restoring_recommendation { return }
        let row = grid.borrow().items.iter().find(|row| row["Id"] == id).cloned();
        let Some(row) = row.filter(|row| matches!(text(&row["Type"]),"Movie" | "Series")) else { return };
        let lang = self.ui.language();
        let (this,p,id) = (self.clone(),p.clone(),id.to_owned());
        self.ui.panel(json!({"title":row["Name"],"action_menu":true,"lines":[
            {"label":lang.word(K::LugeBrowseNotInterestedRestore)},
            {"label":lang.caption(K::CommonCancel,"Cancel")}
        ]}),move |n| {
            if !this.current(&p) { return }
            this.ui.close();
            if n != 0 || grid.borrow().restoring_recommendation { return }
            grid.borrow_mut().restoring_recommendation = true;
            let (this,p,id,grid) = (this.clone(),p.clone(),id.clone(),grid.clone());
            this.ui.clone().spawn(async move {
                let current = || this.current(&p) && grid.borrow().items.iter().any(|row| row["Id"] == id);
                let result = async {
                    if !current() || titles::not_interested_available(this.ui.client(),&p.who).await != Ok(true) {
                        return Err(Error::Changed)
                    }
                    titles::set_not_interested(this.ui.client(),&p.who,&id,false,&current).await
                }.await;
                grid.borrow_mut().restoring_recommendation = false;
                if !current() { return }
                match result {
                    Ok(()) => {
                        this.outdate_home_rails(&p.who);
                        grid.borrow_mut().items.retain(|row| row["Id"] != id);
                        this.draw_grid(&p,&grid);
                    }
                    Err(Error::Changed) => {}
                    Err(error) => {
                        this.ui.notice(error.reason());
                        this.anew(&p,&grid);
                    }
                }
            });
        },None);
    }

    pub(super) fn grid_action(&self, name: &str, arg: &Value) {
        let (kind,id) = self.ui.open();
        if kind != "grid" { return }
        let Ok(p) = self.page() else { return };
        let Some(grid) = self.state.borrow().grids.get(&id).cloned() else {
            if name == "gridRetry" { self.ui.again(); }
            return
        };
        match name {
            "gridMore" => self.read_grid(&p,&grid,read::Mode::More),
            "gridRetry" => self.read_grid(&p,&grid,read::Mode::First),
            "gridLetter" => {
                let Some(n) = index(arg) else { return };
                let Some(letter) = render::LETTERS.get(n) else { return };
                grid.borrow_mut().letter = if n == 0 { String::new() } else { (*letter).into() };
                self.anew(&p,&grid);
            }
            "gridPill" => self.pill(&p,&grid,text(arg)),
            "gridTab" => self.tab(&p,&grid,text(arg)),
            "gridType" if grid.borrow().look == "search" => self.typing(&p,&grid,text(arg)),
            "gridClearWords" if id == "search" => {
                {
                    let mut state = self.state.borrow_mut();
                    state.search.serial += 1;
                    state.search.pause = None;
                }
                let who = p.who.fields();
                if let Some(profile) = who["profileId"].as_str().filter(|s| !s.is_empty()) {
                    forget_recent_searches(&mut self.ui.saved().store.borrow_mut(),p.who.server(),
                        text(&who["userId"]),Some(profile));
                }
                {
                    let mut grid = grid.borrow_mut();
                    grid.words.clear();
                    grid.pending_search = false;
                }
                self.draw_grid(&p,&grid);
            }
            _ => {}
        }
    }

    fn anew(&self, p: &Page, handle: &Handle) {
        {
            let mut grid = handle.borrow_mut();
            if let Some(key) = &grid.keep {
                let prefs = json!({"sort":grid.sort,"order":grid.order,"filters":grid.filters,"matchAll":grid.all});
                write_browse_prefs(&mut self.ui.saved().store.borrow_mut(),Some(key),&prefs);
            }
            grid.prefix.clear();
            grid.items.clear();
            grid.cursor = None;
            grid.here = false;
        }
        self.read_grid(p,handle,read::Mode::First);
    }

    fn tab(&self, p: &Page, handle: &Handle, what: &str) {
        let mut grid = handle.borrow_mut();
        if grid.id == "search" && what == "retry" && !grid.parts.failed.is_empty() && !grid.busy {
            drop(grid);
            return self.read_grid(p,handle,read::Mode::First)
        }
        if grid.id == "search" {
            match what {
                "titles" if !grid.items.is_empty() || !grid.parts.boxes.is_empty() => {}
                "people" if !grid.people.is_empty() => {}
                "requests" if !grid.parts.requests.is_empty() && grid.parts.grant == self.request_grant(p) => {}
                _ => return,
            }
            grid.parts.showing_requests = what == "requests";
            grid.showing_people = what == "people";
            drop(grid);
            return self.draw_grid(p,handle)
        }
        if grid.person.is_none() { return }
        let mut view = grid.view.clone();
        match what {
            "title" | "newest" => view["sort"] = what.into(),
            "all" => { view.as_object_mut().unwrap().remove("type"); }
            "movie" | "series" => view["type"] = what.into(),
            _ => return,
        }
        if view == grid.view { return }
        grid.view = view;
        grid.cursor = None;
        drop(grid);
        self.read_grid(p,handle,read::Mode::Tab);
    }
}
