use super::*;
use crate::runtime::{catalog::pick::{self, Query, PickPage}, library::cards::catalog_card};

impl Browse {
    async fn pick_read(&self, who: &Session, query: &Query) -> Result<PickPage> {
        let api = self.ui.library(who)?;
        let mut params = api.artwork_width_params(&pick::WIDTHS).await?;
        for (field,value) in query.params() { params.add(field,value); }
        let data = self.ui.client().get(who,params.path(pick::CARDS)).await?;
        Ok(pick::page(&data,catalog_card))
    }

    // Register the waiter in the same turn as Fill::Read, before any other
    // action can see Pending. The catalog query owns its own expiry ticket.
    fn pick_wait(&self, p: &Page, fill: Fill, mood: &str) -> Option<Shared<Result<()>>> {
        let query = match fill {
            Fill::Ready => return None,
            Fill::Pending => return self.state.borrow().pick.reads.get(mood).cloned(),
            Fill::Read(query) => query,
        };
        let reply = Shared::default();
        self.state.borrow_mut().pick.reads.insert(mood.to_owned(),reply.clone());
        let (this,p,mood,done) = (self.clone(),p.clone(),mood.to_owned(),reply.clone());
        self.ui.spawn(async move {
            let result = this.pick_read(&p.who,&query).await;
            let error = result.as_ref().err().cloned();
            let now = this.ui.now() as i64;
            let accepted = if this.live(&p) {
                let mut state = this.state.borrow_mut();
                let pick = &mut state.pick;
                if pick.reads.get(&mood).is_some_and(|read| read.same(&done)) { pick.reads.remove(&mood); }
                pick.visits.complete(query,result.ok(),now)
            } else { false };
            done.finish(if accepted { error.map_or(Ok(()), Err) } else { Err(Error::Changed) });
        });
        Some(reply)
    }

    pub(super) fn prefetch(&self, p: &Page, fill: Fill, count: usize, answers: Value) {
        let Some(mut pending) = self.pick_wait(p,fill,text(&answers["mood"])) else { return };
        let (this,p) = (self.clone(),p.clone());
        self.ui.spawn(async move {
            while pending.wait().await.is_ok() && this.current(&p) {
                let next = this.visit_pick(&p,|v| v.fill(count,Some(&answers)));
                let Some(read) = this.pick_wait(&p,next,text(&answers["mood"])) else { return };
                pending = read;
            }
        });
    }

    async fn advance_pick(&self, p: &Page, run: u64, work: &Work) -> Result<()> {
        if let Work::Length(length) = work {
            let now = self.ui.now() as i64;
            self.visit_pick(p,|v| v.refresh_if_stale(now));
            while self.active_pick(p,run) {
                let fill = self.visit_pick(p,|v| v.start());
                let Some(wait) = self.pick_wait(p,fill,"") else { break };
                wait.wait().await?;
            }
            if !self.active_pick(p,run) { return Ok(()) }
            let title = self.visit_pick(p,|v| { v.choose_length(length); v.step == "title" });
            if !title { return Ok(()) }
        }
        while self.active_pick(p,run) {
            let now = self.ui.now() as i64;
            let (advanced,fill,answers) = self.visit_pick(p,|v| {
                let (done,read) = v.advance(now);
                (done,read,v.answers.clone())
            });
            if advanced {
                self.prefetch(p,fill,3,answers);
                return Ok(())
            }
            let wait = self.pick_wait(p,fill,text(&answers["mood"])).ok_or_else(Error::invalid)?;
            wait.wait().await?;
        }
        Ok(())
    }

    pub(super) fn attempt(&self, p: &Page, work: Work) {
        let run = {
            let mut state = self.state.borrow_mut();
            state.pick.run += 1;
            state.pick.busy = true;
            state.pick.failed = None;
            state.pick.run
        };
        self.draw_pick(p);
        let (this,p) = (self.clone(),p.clone());
        self.ui.spawn(async move {
            if !this.active_pick(&p,run) { return }
            let result = this.advance_pick(&p,run,&work).await;
            if !this.active_pick(&p,run) { return }
            this.state.borrow_mut().pick.busy = false;
            match result {
                Err(Error::Changed) => return,
                Err(error) => {
                    let words = error.text("The suggestions couldn't be loaded.");
                    this.state.borrow_mut().pick.failed = Some((words,work));
                }
                Ok(()) if this.visit_pick(&p,|v| v.step == "title") => this.freshen(&p),
                _ => {}
            }
            this.draw_pick(&p);
        });
    }
}
