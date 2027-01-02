use super::*;
use crate::{localize::Key as K, runtime::library::Sharing};

impl Browse {
    pub(super) fn discover_sharing(&self, p: &Page, handle: &Handle) {
        let id = {
            let mut grid = handle.borrow_mut();
            if grid.scope["source"] != "user_collection" || grid.sharing_read || grid.sharing_write { return }
            grid.sharing_read = true;
            grid.sharing = None;
            text(&grid.scope["collectionId"]).to_owned()
        };
        let (this,p,handle) = (self.clone(),p.clone(),handle.clone());
        self.ui.spawn(async move {
            let answer = match this.ui.library(&p.who) {
                Ok(api) => api.collection_sharing(&id,&|| this.current(&p)).await.ok().flatten(),
                Err(_) => None,
            };
            let mut grid = handle.borrow_mut();
            grid.sharing_read = false;
            if !this.current(&p) { return }
            let shown = answer.is_some();
            grid.sharing = answer;
            drop(grid);
            if shown { this.draw_grid(&p,&handle); }
        });
    }

    pub(super) fn collection_share_menu(&self, p: &Page, handle: &Handle) {
        if !self.current(p) { return }
        let grid = handle.borrow();
        let Some(share) = grid.sharing.as_ref().filter(|_| !grid.sharing_write) else { return };
        let next = !share.shared;
        let name = share.title().to_owned();
        let lang = self.ui.language();
        let label = if next { lang.word(K::LugeBrowseShareHousehold) } else { lang.word(K::LugeBrowseOnlyThisProfile) };
        let visible = if share.shared { lang.word(K::LugeBrowseVisibleHousehold) } else { lang.word(K::LugeBrowseOnlyThisProfile) };
        drop(grid);
        let (this,p,handle) = (self.clone(),p.clone(),handle.clone());
        let (app,page,grid) = (this.clone(),p.clone(),handle.clone());
        let back = Rc::new(move || {
            if !app.current(&page) { return }
            if grid.borrow().home_pin.is_some() { app.collection_placement_menu(&page,&grid); }
            else { app.ui.close(); }
        });
        let cancel = back.clone();
        self.ui.panel(json!({"title":lang.word(K::LugeBrowseWhereItShows),"text":visible,
            "lines":[{"label":label},{"label":lang.caption(K::CommonCancel,"Cancel")}]}), move |i| {
            if !this.current(&p) { return }
            if i != 0 { cancel(); return }
            let (this,p,handle) = (this.clone(),p.clone(),handle.clone());
            let scope = if next { lang.word(K::LugeBrowseVisibleHousehold) } else { lang.word(K::LugeBrowseOnlyThisProfile) };
            let summary = format!("{} · {scope}",name);
            this.ui.clone().ask(label,&summary,label,move || {
                if !this.current(&p) { return }
                let version = handle.borrow_mut().sharing.take().filter(|version| version.shared != next);
                if let Some(version) = version { this.change_collection_sharing(&p,&handle,version,next); }
            },lang.caption(K::CommonCancel,"Cancel"),!next);
        },Some(back));
    }

    fn change_collection_sharing(&self, p: &Page, handle: &Handle, version: Sharing, shared: bool) {
        let Ok(api) = self.ui.library(&p.who) else { return };
        let id = text(&handle.borrow().scope["collectionId"]).to_owned();
        handle.borrow_mut().sharing_write = true;
        self.draw_grid(p,handle);
        let (this,p,handle) = (self.clone(),p.clone(),handle.clone());
        self.ui.spawn(async move {
            let current = || this.current(&p);
            let latest = api.collection_sharing(&id,&current).await;
            if !current() { handle.borrow_mut().sharing_write = false; return }
            let (result, fresh) = match latest {
                Ok(Some(fresh)) if fresh.shared == version.shared && fresh.title() == version.title() => {
                    let result = api.share_collection(&fresh,shared,&current).await;
                    if !current() { handle.borrow_mut().sharing_write = false; return }
                    let fresh = api.collection_sharing(&id,&current).await.ok().flatten();
                    (result,fresh)
                }
                Ok(fresh) => (Err(Error::invalid()),fresh),
                Err(error) => (Err(error),None),
            };
            if !current() { handle.borrow_mut().sharing_write = false; return }
            let confirmed = fresh.as_ref().is_some_and(|version| version.shared == shared);
            {
                let mut grid = handle.borrow_mut();
                grid.sharing_write = false;
                if !current() { return }
                grid.sharing = fresh;
            }
            this.draw_grid(&p,&handle);
            let conflicted = result.as_ref().is_err_and(|e| e.status() == Some(412));
            if conflicted || !confirmed {
                if this.ui.current_panel() == 0 { this.collection_share_menu(&p,&handle); }
                let lang = this.ui.language();
                let key = if conflicted {
                    K::LugeBrowseShareChanged
                } else { K::LugeBrowseShareUnconfirmed };
                this.ui.notice(lang.word(key));
            }
        });
    }
}
