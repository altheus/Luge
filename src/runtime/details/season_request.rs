//! A missing episode is a season lookup, never a playable title or a
//! discovery request. Only the server can map this catalogue copy to TMDB.
use super::{episodes::season_number, json, text, Page, Value};
use crate::runtime::{account::profile::childs_app, catalog::browse::show_missing_episodes};

#[derive(Clone)]
enum Offer {
    Request(Value),
    Follow(u64,bool),
}

impl Page {
    fn gap_season(&self, id: &str) -> Option<(i64,Option<String>)> {
        if id.is_empty() || !self.current() || childs_app(self.who.fields())
            || !show_missing_episodes(&self.ui().saved().store.borrow()) { return None }
        let title = self.title.borrow();
        let show = title.show.as_ref()?;
        let season = show.seasons.iter().find(|row| row["Id"] == id)?;
        let number = season_number(season);
        if number <= 0 || !show.blank || show.away.get(&number)?.is_empty() { return None }
        Some((number,season["LibraryId"].as_str().map(str::to_owned)))
    }

    pub(super) fn season_request(&self, id: &str) {
        let Some(scope) = self.gap_season(id) else { return };
        let Some(access) = self.owner.browse.season_access(&self.who) else {
            self.ui().notice("Requests are unavailable for this profile.");
            return
        };
        let Ok(api) = self.ui().library(&self.who) else { return };
        let (page,id) = (self.clone(),id.to_owned());
        let revision = self.ui().panel(json!({"title":"Checking season…","lines":[{"label":"Close"}]}),
            { let ui = self.ui().clone(); move |_| ui.close() },None);
        self.ui().spawn(async move {
            let current = || access.current() && page.ui().current_panel() == revision
                && page.gap_season(&id).as_ref() == Some(&scope);
            let reads = api.requests_while(&current);
            let result = reads.season_offer(&id,scope.1.as_deref()).await;
            if page.ui().current_panel() != revision || page.gap_season(&id).as_ref() != Some(&scope) { return }
            if !access.current() { page.ui().close(); return }
            let Ok(state) = result else {
                page.ui().close();
                page.ui().notice("Couldn’t check this season.");
                return
            };
            let n = scope.0;
            let body = &state["request"];
            let requested = state["state"] == "requested" && state["season_number"] == n;
            let action = if state["state"] == "requestable" && state["season_number"] == n
                && body["catalog_season_id"] == id && body["media_type"] == "series"
                && body["seasons"] == json!([n]) && body["tmdb_id"].as_u64().unwrap_or(0) > 0
                && !text(&body["title"]).trim().is_empty() {
                Some((format!("Request Season {n}"),Offer::Request(body.clone())))
            } else if requested && state["requested_by_viewer"] == false && state["following"].is_boolean() {
                let tmdb = state["tmdb_id"].as_u64().unwrap_or(0);
                let on = state["following"] != true;
                let reply = reads.get_requests_feature_status().await;
                access.check_status(&reply);
                let status = reply.unwrap_or_default();
                (tmdb > 0 && status["follow_supported"] == true && status["requests_enabled"] == true
                    && status["allowed"] == true && status["state"] == "available")
                    .then(|| (if on { "Follow series" } else { "Unfollow series" }.to_owned(),Offer::Follow(tmdb,on)))
            } else { None };
            if page.ui().current_panel() != revision || page.gap_season(&id).as_ref() != Some(&scope) { return }
            if !access.current() {
                page.ui().close();
                page.ui().notice("Requests are unavailable for this profile.");
                return
            }
            let Some((label,offer)) = action else {
                page.ui().close();
                page.ui().notice(if requested { "Season already requested." } else { "This episode isn’t available." });
                return
            };
            let title = if requested { format!("Season {n} · Requested") } else { format!("Season {n} · Missing episodes") };
            let ui = page.ui().clone();
            ui.panel(json!({"title":title,"lines":[{"label":label},{"label":"Close"}]}),move |index| {
                page.ui().close();
                if index != 0 || !access.current() || page.gap_season(&id).as_ref() != Some(&scope) { return }
                let (api,page,id) = (api.clone(),page.clone(),id.clone());
                let (offer,scope,access) = (offer.clone(),scope.clone(),access.clone());
                page.ui().clone().spawn(async move {
                    let current = || access.current() && page.gap_season(&id).as_ref() == Some(&scope);
                    if !current() { return }
                    let api = api.requests_while(&current);
                    let result = match &offer {
                        Offer::Follow(tmdb,on) => api.follow_season(&id,*tmdb,*on).await,
                        Offer::Request(body) => api.submit_request(body).await.map(|_| ()),
                    };
                    let visible = current();
                    access.check_write(&result);
                    if !visible { return }
                    page.ui().notice(match result {
                        Ok(()) if matches!(offer,Offer::Follow(..)) => "Series notifications updated.",
                        Ok(()) => "Season requested.",
                        Err(err) if err.answered(409) => "Season changed. Open the episode again.",
                        Err(_) => "Couldn’t confirm the change. Check Requests.",
                    });
                });
            },None);
        });
    }
}
