use super::*;

impl Browse {
    pub(in crate::runtime::browse) fn history_target(&self, p: &Page, id: &str) -> Option<String> {
        if !self.current(p) || !self.ui.at("grid","history") || childs_app(p.who.fields()) || id.is_empty() {
            return None
        }
        let state = self.state.borrow();
        if state.removing_history { return None }
        let grid = state.grids.get("history")?.borrow();
        let card = grid.items.iter().find(|item| item["Id"] == id)?;
        // Silo shows an episode under its series poster. Sending the poster ID
        // would remove the history of the entire show, even with scope=item.
        match text(&card["Type"]) {
            "Series" => card["HistoryItemId"].as_str().filter(|v| !v.trim().is_empty() && *v != id).map(str::to_owned),
            "Movie" | "Episode" => Some(id.to_owned()),
            _ => None,
        }
    }

    pub(in crate::runtime::browse) fn confirm_history(&self, p: &Page, id: &str, target: &str) {
        if self.history_target(p,id).as_deref()!=Some(target) { return }
        let detail = if id == target {
            "Hide this title’s watches from your history. Your playback position will stay the same."
        } else {
            "Hide the latest episode’s watches from your history. Other episodes and your playback position will stay the same."
        };
        let (this,p,id,target) = (self.clone(),p.clone(),id.to_owned(),target.to_owned());
        self.ui.ask("Remove from History?", detail, "Remove", move || {
            if this.history_target(&p,&id).as_deref()!=Some(&target) { return }
            let Ok(api) = this.ui.library(&p.who) else { return };
            let (this,p,target) = (this.clone(),p.clone(),target.clone());
            this.state.borrow_mut().removing_history = true;
            this.ui.clone().spawn(async move {
                if !this.live(&p) { return }
                let result = api.remove_history_item(&target).await;
                if !this.live(&p) { return }
                this.state.borrow_mut().removing_history = false;
                if let Err(error) = result {
                    if this.current(&p) { this.ui.notice(&error.text("Couldn’t remove this from History.")); }
                    return
                }
                // Refetch the first page. A different watch of the same
                // series may now be its most recent episode.
                let handle = this.state.borrow_mut().grids.remove("history");
                if let Some(handle) = handle { handle.borrow_mut().interrupt(); }
                if this.ui.at("grid","history") {
                    if let Ok(page) = this.page() { let _ = this.grid_page(&page,"history").await; }
                }
            });
        }, "Cancel", true);
    }
}
