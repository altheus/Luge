use super::*;
use crate::{localize::Key as K, runtime::{catalog::layout::Scope, layout::Layout}};

#[derive(Clone, Copy)]
pub(super) enum Pin { Ready(bool), Failed }

enum Placement { ToggleHome(bool), Libraries, Sharing, Retry, Close }

impl Browse {
    fn collection_for_placement(&self, page: &Page, handle: &Handle) -> Option<Value> {
        if page.who.temporary() || childs_app(page.who.fields()) { return None }
        let grid = handle.borrow();
        let source = match text(&grid.scope["source"]) {
            "user_collection" => "user",
            "library_collection" => "library",
            _ => return None,
        };
        let id = grid.scope["collectionId"].as_str().filter(|id| !id.is_empty())?;
        Some(json!({"source":source,"id":id,"title":grid.title}))
    }

    pub(super) fn discover_placement(&self, p: &Page, handle: &Handle) {
        let Some(collection) = self.collection_for_placement(p,handle) else { return };
        let (this,p,handle) = (self.clone(),p.clone(),handle.clone());
        handle.borrow_mut().home_pin = None;
        self.ui.spawn(async move {
            let current = || this.current(&p);
            let result = Layout::collection_pin(this.ui.clone(),this.clone(),p.who.clone(),
                Scope::Home,&collection,None,&current).await;
            if !current() { return }
            handle.borrow_mut().home_pin = match result {
                Ok(on) => Some(Pin::Ready(on)),
                Err(error) if matches!(error.status(),Some(403 | 404)) || error == Error::Changed => None,
                Err(_) => Some(Pin::Failed),
            };
            if handle.borrow().home_pin.is_some() { this.draw_grid(&p,&handle); }
        });
    }

    pub(super) fn collection_placement_menu(&self, p: &Page, handle: &Handle) {
        if !self.current(p) { return }
        let Some(collection) = self.collection_for_placement(p,handle) else { return };
        let grid = handle.borrow();
        let sharing = grid.sharing.as_ref().filter(|_| !grid.sharing_write);
        if grid.home_pin.is_none() {
            let can_share = sharing.is_some();
            drop(grid);
            if can_share { self.collection_share_menu(p,handle); }
            return;
        }
        let lang = self.ui.language();
        let mut lines = vec![];
        let mut actions = vec![];
        let mut add = |line,action| { lines.push(line); actions.push(action); };
        match grid.home_pin {
            Some(Pin::Ready(on)) => {
                let key = if on { K::LugeBrowseOnHome } else { K::LugeBrowsePinHome };
                add(json!({"label":lang.word(key),"on":on}),Placement::ToggleHome(!on));
                if collection["source"] == "user" || grid.library["id"].as_i64().is_some_and(|id| id > 0) {
                    add(json!({"label":lang.word(K::LugeBrowseLibraryPlacement),"more":true}),Placement::Libraries);
                }
            }
            Some(Pin::Failed) => add(json!({"label":lang.caption(K::CommonRetry,"Retry")}),Placement::Retry),
            None => {}
        }
        if let Some(share) = sharing {
            let key = if share.shared { K::LugeBrowseVisibleHousehold } else { K::LugeBrowseOnlyThisProfile };
            add(json!({"label":lang.word(key),"more":true}),Placement::Sharing);
        }
        add(json!({"label":lang.caption(K::CommonCancel,"Cancel")}),Placement::Close);
        drop(grid);
        let (this,p,handle) = (self.clone(),p.clone(),handle.clone());
        self.ui.panel(json!({"title":lang.word(K::LugeBrowseWhereItShows),"lines":lines}), move |i| {
            if !this.current(&p) { return }
            match actions.get(i) {
                Some(Placement::ToggleHome(on)) => {
                    this.pin_home(&p,&handle,collection.clone(),*on);
                }
                Some(Placement::Libraries) => this.choose_pin_library(&p,&handle,collection.clone(),None),
                Some(Placement::Sharing) => this.collection_share_menu(&p,&handle),
                Some(Placement::Retry) => {
                    this.ui.close();
                    this.discover_placement(&p,&handle);
                }
                _ => this.ui.close(),
            }
        },None);
    }

    fn pin_home(&self, p: &Page, handle: &Handle, collection: Value, on: bool) {
        self.ui.close();
        handle.borrow_mut().home_pin = None;
        self.draw_grid(p,handle);
        let (this,p,handle) = (self.clone(),p.clone(),handle.clone());
        self.ui.spawn(async move {
            let current = || this.current(&p);
            let result = Layout::collection_pin(this.ui.clone(),this.clone(),p.who.clone(),Scope::Home,
                &collection,Some(on),&current).await;
            if !current() { return }
            handle.borrow_mut().home_pin = match result {
                Ok(actual) => Some(Pin::Ready(actual)),
                Err(_) => Some(Pin::Failed),
            };
            this.draw_grid(&p,&handle);
            if this.ui.current_panel() == 0 { this.collection_placement_menu(&p,&handle); }
        });
    }

    fn choose_pin_library(&self, p: &Page, handle: &Handle, collection: Value, selected: Option<i64>) {
        let source_only = handle.borrow().library["id"].as_i64().filter(|id| *id > 0);
        if collection["source"] == "library" && source_only.is_none() {
            return self.collection_placement_menu(p,handle);
        }
        let (this,p,handle) = (self.clone(),p.clone(),handle.clone());
        let lang = self.ui.language();
        let close = self.ui.clone();
        let revision = self.ui.panel(json!({"title":lang.word(K::LugeBrowseLibraryPlacement),
            "lines":[{"label":lang.caption(K::CommonCancel,"Cancel")}]}),move |_| close.close(),None);
        self.ui.spawn(async move {
            let current = || this.current(&p) && this.ui.current_panel() == revision;
            if !current() { return }
            let libraries = titles::get_libraries(this.ui.client(),&p.who).await;
            if !current() { return }
            let (app,page,grid) = (this.clone(),p.clone(),handle.clone());
            let back = Rc::new(move || app.collection_placement_menu(&page,&grid));
            let (mut lines,choices): (Vec<_>,Vec<_>) = match libraries {
                Ok(rows) => list(&rows).iter().filter_map(|row| {
                    let id = row["id"].as_i64().filter(|n| *n > 0)?;
                    if collection["source"] == "library" && source_only != Some(id)
                        || matches!(text(&row["type"]),"audio_books" | "audiobooks" | "music") { return None }
                    let name = row["name"].as_str().filter(|name| !name.trim().is_empty())?.to_owned();
                    Some((json!({"label":name,"more":true}),(id,name)))
                }).unzip(),
                Err(_) => (vec![json!({"label":lang.caption(K::CommonRetry,"Retry")})],vec![]),
            };
            let at = selected.and_then(|id| choices.iter().position(|row| row.0 == id));
            let retry = choices.is_empty() && !lines.is_empty();
            if choices.is_empty() && !retry {
                lines.push(json!({"label":lang.word(K::LugeBrowsePlacementEmpty),"heading":true}));
            }
            lines.push(json!({"label":lang.caption(K::CommonCancel,"Cancel")}));
            let app = this.clone();
            this.ui.panel(json!({"title":lang.word(K::LugeBrowseLibraryPlacement),"lines":lines,"at":at,"resetFocus":at.is_some()}), move |i| {
                if !app.current(&p) { return }
                if retry && i == 0 { app.choose_pin_library(&p,&handle,collection.clone(),selected); }
                else if let Some((id,name)) = choices.get(i) {
                    app.library_pin(&p,&handle,collection.clone(),(*id,name.clone()),None);
                } else { app.collection_placement_menu(&p,&handle); }
            },Some(back));
        });
    }

    fn library_pin(&self, p: &Page, handle: &Handle, collection: Value, library: (i64,String), change: Option<bool>) {
        let (app,page,grid,pick) = (self.clone(),p.clone(),handle.clone(),collection.clone());
        let selected = Some(library.0);
        let back = Rc::new(move || app.choose_pin_library(&page,&grid,pick.clone(),selected));
        let lang = self.ui.language();
        let cancel = back.clone();
        let revision = self.ui.panel(json!({"title":library.1,"lines":[{"label":lang.caption(K::CommonCancel,"Cancel")}]}),
            move |_| cancel(), Some(back.clone()));
        let (this,p,handle) = (self.clone(),p.clone(),handle.clone());
        self.ui.spawn(async move {
            let current = || this.current(&p) && this.ui.current_panel() == revision;
            if !current() { return }
            let result = Layout::collection_pin(this.ui.clone(),this.clone(),p.who.clone(),
                Scope::Library(library.0),&collection,change,&current).await;
            if !current() { return }
            let line = match result {
                Ok(on) => json!({"label":lang.word(K::LugeBrowseOnLibrary),"on":on}),
                Err(_) => json!({"label":lang.caption(K::CommonRetry,"Retry")}),
            };
            let choose = back.clone();
            let app = this.clone();
            this.ui.panel(json!({"title":library.1,"lines":[line,{"label":lang.caption(K::CommonCancel,"Cancel")}]}),move |i| {
                if !app.current(&p) { return }
                if i == 0 {
                    app.library_pin(&p,&handle,collection.clone(),library.clone(),result.as_ref().ok().map(|on| !on));
                } else { choose(); }
            },Some(back));
        });
    }
}
