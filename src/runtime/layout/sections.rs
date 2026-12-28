//! All Home and library editors for a viewer share one write queue.
//! A migration is part of the read that discovered it.
use super::{catalog, layout, Error, Layout, Rc, Result, Shared, Value, Viewer};
use crate::runtime::client::Request;
use layout::{Change, Confirmation, Scope};
use std::{future::{poll_fn, Future}, pin::pin, task::Poll};

impl Layout {
    pub(super) async fn sections(
        &self, owner: &Rc<Viewer>, library: Option<i64>, save: Option<(Value, Value)>,
    ) -> Result<Value> {
        let key = catalog::home_rails_key(owner.who.fields());
        let done = Shared::default();
        let previous = self.state.borrow_mut().tails.insert(key.clone(), done.clone());
        if let Some(previous) = previous { previous.wait().await }
        let scope = library.map_or(Scope::Home, Scope::Library);
        let result = match save {
            Some((layout, edit)) => self.change(owner, scope, &layout, Change::Save(edit)).await,
            None => self.load(owner, scope).await,
        };
        let mut state = self.state.borrow_mut();
        if state.tails.get(&key).is_some_and(|tail| tail.same(&done)) {
            state.tails.remove(&key);
        }
        done.finish(());
        result
    }

    async fn get(&self, owner: &Rc<Viewer>, path: impl Into<String>) -> Result<Value> {
        self.check(owner)?;
        let result = self.ui.client().get(&owner.who, path).await;
        self.check(owner)?;
        result
    }

    async fn load(&self, owner: &Rc<Viewer>, scope: Scope) -> Result<Value> {
        let read = async {
            let flags = self.get(owner, layout::FLAGS).await?;
            let reply = self.get(owner, scope.path(true)).await?;
            layout::layout(&flags, &reply).map_err(|_| Error::invalid())
        };
        let mut current = match read.await {
            // A missing refresh route or a failed migration is not evidence
            // that this server only supports a local Home layout.
            Err(e) if scope.local_fallback(404) && e.answered(404) => return Ok(Value::Null),
            other => other?,
        };
        let legacy = layout::begin_import(
            &mut self.ui.saved().store.borrow_mut(), owner.who.fields(), scope, &current,
        );
        if let Some(import) = legacy {
            let mut answer = self.change(owner, scope, &current, Change::Import(import)).await?;
            current["rows"] = answer["rows"].take();
        }
        Ok(current)
    }

    // Settings describe visible rows. The raw read also includes overrides
    // for rows that are currently absent. Start both before awaiting either.
    async fn snapshot(&self, owner: &Rc<Viewer>, scope: Scope) -> Result<(Value, Value)> {
        let mut settings = pin!(self.get(owner, scope.path(true)));
        let mut overrides = pin!(self.get(owner, scope.path(false)));
        let (mut rows, mut raw) = (None, None);
        poll_fn(|cx| {
            if rows.is_none() {
                if let Poll::Ready(value) = settings.as_mut().poll(cx) { rows = Some(value?); }
            }
            if raw.is_none() {
                if let Poll::Ready(value) = overrides.as_mut().poll(cx) { raw = Some(value?); }
            }
            if rows.is_some() && raw.is_some() {
                Poll::Ready(Ok((rows.take().unwrap(), raw.take().unwrap())))
            } else {
                Poll::Pending
            }
        }).await
    }

    async fn change(
        &self, owner: &Rc<Viewer>, scope: Scope, current: &Value, change: Change,
    ) -> Result<Value> {
        let (rows, raw) = self.snapshot(owner, scope).await?;
        let who = &owner.who;
        let mut failed = false;
        let importing = matches!(&change, Change::Import(_));
        let plan = layout::plan(who.fields(), scope, current, change, &rows, &raw, || {
            crate::core::random(16).unwrap_or_else(|| {
                failed = true;
                String::new()
            })
        }).map_err(|_| Error::invalid())?;
        if failed { return Err(Error::Plain("The TV couldn't generate a random value.")) }
        let check;
        let refreshed;
        let confirmation = if let Some(body) = &plan.body {
            self.check(owner)?;
            let put = Request::write("PUT", scope.path(false), Some(body));
            match self.ui.client().request(who, put).await {
                Err(_) => {
                    // A replacement may have landed even if its reply was
                    // lost. Read once and let the plan verify the edit.
                    check = self.get(owner, scope.path(true)).await?;
                    Confirmation::LostReply(&check)
                }
                Ok(_) if plan.refresh_custom => {
                    refreshed = self.get(owner, scope.path(true)).await.ok();
                    Confirmation::Saved(refreshed.as_ref())
                }
                Ok(_) => Confirmation::Saved(None),
            }
        } else {
            Confirmation::NoWrite
        };
        self.check(owner)?;
        let answer = self.browse.with_home_cache(who, |cache| {
            plan.finish(who.fields(), &mut self.ui.saved().store.borrow_mut(), cache, confirmation)
        })?.ok_or_else(Error::invalid)?;
        if scope == Scope::Home && (!importing || answer["outcome"] != "changed-elsewhere") {
            self.browse.home_layout_confirmed(who, answer["rows"].as_array().ok_or_else(Error::invalid)?);
        }
        Ok(answer)
    }
}
