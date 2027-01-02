use super::*;
use crate::runtime::catalog::episodes::{episode_of_card,episode_of_target,home_card,offered_episode,resume_season,season_number};

impl Browse {
    async fn next_up(&self, who: &Session, series: &Value) -> Result<Option<Value>> {
        let client = self.ui.client();
        let id = text(&series["Id"]);
        let library = series["LibraryId"].as_str();
        let recent = self.recent_home_rails(who);
        let mut loaded = HashMap::new();
        if let Some(hint) = home_card(&recent,id) {
            if let Some(n) = hint["ParentIndexNumber"].as_u64().and_then(|n| u32::try_from(n).ok()) {
                if let Ok(rows) = titles::get_episodes(client,who,id,n,library).await {
                    if let Some(found) = episode_of_card(list(&rows),hint) { return Ok(Some(found.clone())) }
                    loaded.insert(n,rows);
                }
            }
        }
        let detail = async { Ok(titles::get_catalog_item(client,who,id,library).await.unwrap_or_default()) };
        let (detail,seasons) = pair(detail,titles::get_seasons(client,who,id,library)).await?;
        let target = &detail["PlayTarget"];
        let preferred = resume_season(list(&seasons));
        let number = preferred.map(season_number).unwrap_or_default();
        let number = u32::try_from(number).map_err(|_| Error::invalid())?;
        let target_season = target["season"].as_u64().and_then(|n| u32::try_from(n).ok());
        for n in target_season.filter(|&n| n != number).into_iter().chain(preferred.map(|_| number)) {
            let rows = match loaded.remove(&n) {
                Some(read) => read,
                None => titles::get_episodes(client,who,id,n,library).await?,
            };
            if let Some(found) = episode_of_target(list(&rows),target) { return Ok(Some(found.clone())) }
            if n == number { return Ok(offered_episode(list(&rows),preferred,None).cloned()) }
        }
        Ok(None)
    }

    /// Keep the chosen library through every lookup. Watch supplies the
    /// active device's position, including an explicit restart at zero.
    pub(crate) async fn resolve_card_play(&self, who: &Session, card: &Value) -> Result<Option<(Value, Value, Value)>> {
        self.ui.client().check(who)?;
        let target = if card["Type"] == "Series" {
            let Some(episode) = self.next_up(who,card).await? else { return Ok(None) };
            episode
        } else { card.clone() };
        self.ui.watch_start(who,&target).await
    }

    pub(super) fn play_pick(&self, p: &Page) {
        let Some(item) = self.visit_pick(p,|visit| {
            visit.button = "play";
            visit.current().map(|one| one.candidate.item.clone())
        }) else { return };
        {
            let mut state = self.state.borrow_mut();
            state.pick.run += 1;
            state.pick.busy = false;
        }
        self.play_card(p, item);
    }

    pub(in crate::runtime::browse) fn play_card(&self, p: &Page, item: Value) {
        let cancelled = self.ui.begin_pick_start();
        let (this,p) = (self.clone(),p.clone());
        self.ui.spawn(async move {
            // The page read ticket changes on every redraw. The launch
            // belongs to the viewer and visible level until superseded.
            let mut stop = pin!(cancelled.wait());
            let mut read = pin!(this.resolve_card_play(&p.who, &item));
            let found = poll_fn(|cx| {
                if stop.as_mut().poll(cx).is_ready() || !this.live(&p) {
                    return Poll::Ready(Err(Error::Changed))
                }
                read.as_mut().poll(cx)
            }).await;
            match found {
                Ok(Some((item, start, watch))) => this.ui.play_ready(&p.who, item, start, json!({}), watch),
                Ok(None) => this.ui.notice("This title has no playable file yet."),
                Err(Error::Changed) => {}
                Err(error) => this.ui.notice(&error.text("Couldn't start this one.")),
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::client::fixture::{viewer, Fixture};

    #[test]
    fn later_season_target_keeps_the_selected_library() {
        let mut f = Fixture::new(viewer());
        let app = Browse::new(Ui::fixture(&f));
        let result = f.launch(move |client| async move {
            let who = client.session().unwrap();
            app.next_up(&who,&json!({"Id":"s","Type":"Series","LibraryId":"4"})).await
        });
        let (detail,command) = f.operation("catalogItem");
        assert_eq!(command["library"],"4");
        let (seasons,command) = f.operation("seasons");
        assert_eq!(command["library"],"4");
        f.reply(seasons,json!({"ok":[{"season_number":1,"episode_count":4}]}));
        f.reply(detail,json!({"ok":{"content_id":"s","type":"series","play_content_id":"e","play_season_number":2}}));
        let (episodes,command) = f.operation("episodes");
        assert_eq!(command["season"],2);
        assert_eq!(command["library"],"4");
        f.reply(episodes,json!({"ok":[{"content_id":"e","season_number":2,"episode_number":1}]}));
        let target = result.take().unwrap().unwrap();
        assert_eq!(target["Id"],"e");
        assert_eq!(target["LibraryId"],"4");
        assert_eq!(target["Type"],"Episode");
    }
}
