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
        let scope = library.map_or(Scope::Home, Scope::Library);
        self.queued(owner,async {
            match save {
                Some((layout, edit)) if edit["reset"] == true => self.reset(owner,scope,&layout).await,
                Some((layout, edit)) => self.change(owner,scope,&layout,Change::Save(edit)).await,
                None => self.load(owner,scope).await,
            }
        }).await
    }

    async fn queued<T>(&self, owner: &Rc<Viewer>, work: impl Future<Output = Result<T>>) -> Result<T> {
        let key = catalog::home_rails_key(owner.who.fields());
        let done = Shared::default();
        let previous = self.browse.layout_writes.borrow_mut().insert(key.clone(), done.clone());
        if let Some(previous) = previous { previous.wait().await }
        let result = work.await;
        let mut writes = self.browse.layout_writes.borrow_mut();
        if writes.get(&key).is_some_and(|tail| tail.same(&done)) { writes.remove(&key); }
        done.finish(());
        result
    }

    /// The placement menu and editor use the same write queue.
    pub(crate) async fn collection_pin(
        ui: crate::runtime::ui::Ui, browse: crate::runtime::browse::Browse,
        who: crate::runtime::client::Session, scope: Scope, collection: &Value, change: Option<bool>,
        current: &dyn Fn() -> bool,
    ) -> Result<bool> {
        if who.temporary() || !current() { return Err(Error::Changed) }
        let owner = Rc::new(Viewer { generation:ui.viewer(), who });
        let app = Self::new(ui,browse);
        app.state.borrow_mut().owner = Some(owner.clone());
        app.queued(&owner,async {
            if !current() { return Err(Error::Changed) }
            let flags = app.get(&owner,layout::FLAGS).await?;
            let reply = app.get(&owner,scope.path(true)).await?;
            if !current() { return Err(Error::Changed) }
            let baseline = layout::layout(&flags,&reply).map_err(|_| Error::invalid())?;
            if let Some(on) = change {
                if layout::collection_is_pinned(&baseline["rows"],collection) != on {
                    let edit = serde_json::json!({"pin_collection":collection,"pin_visible":on,"hidden":{}});
                    app.change_if(&owner,scope,&baseline,Change::Save(edit),current).await?;
                }
                if !current() { return Err(Error::Changed) }
                let reply = app.get(&owner,scope.path(true)).await?;
                let rows = layout::settings(&reply).map_err(|_| Error::invalid())?;
                return Ok(layout::collection_is_pinned(&Value::Array(rows),collection))
            }
            Ok(layout::collection_is_pinned(&baseline["rows"],collection))
        }).await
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

    async fn reset(&self, owner: &Rc<Viewer>, scope: Scope, layout: &Value) -> Result<Value> {
        self.check(owner)?;
        let who = &owner.who;
        if who.temporary() || !layout["rows"].is_array() { return Err(Error::Changed) }
        let reset = Request::write("DELETE",scope.path(false),None).without_replay();
        let response = self.ui.client().request(who,reset).await;
        self.check(owner)?;
        if let Err(error) = &response {
            if *error != Error::Network && !error.status().is_some_and(|status| status >= 500) {
                return Err(error.clone())
            }
        }
        // A dropped reply is inconclusive. Confirm the override list is
        // empty before retiring this viewer's old local layout.
        let (settings,raw) = self.snapshot(owner,scope).await?;
        if !raw["items"].as_array().is_some_and(Vec::is_empty) {
            return Err(response.err().unwrap_or(Error::invalid()))
        }
        let rows = layout::settings(&settings).map_err(|_| Error::invalid())?;
        if scope == Scope::Home {
            self.browse.with_home_cache(who, |cache| {
                let saved = self.ui.saved();
                let mut store = saved.store.borrow_mut();
                store.remove(&layout::layout_key(who.fields()));
                cache.update_synced(who.fields(),&rows);
            })?;
            self.browse.home_layout_confirmed(who,&rows);
        }
        Ok(serde_json::json!({"rows":rows,"outcome":"saved"}))
    }

    async fn change(
        &self, owner: &Rc<Viewer>, scope: Scope, current: &Value, change: Change,
    ) -> Result<Value> {
        self.change_if(owner,scope,current,change,&|| true).await
    }

    async fn change_if(
        &self, owner: &Rc<Viewer>, scope: Scope, current: &Value, change: Change,
        visible: &dyn Fn() -> bool,
    ) -> Result<Value> {
        if !visible() { return Err(Error::Changed) }
        let (rows, raw) = self.snapshot(owner, scope).await?;
        let who = &owner.who;
        let mut failed = false;
        let importing = matches!(&change, Change::Import(_));
        let custom = matches!(&change,Change::Save(edit) if edit["add_collection"].is_object()
            || edit["delete"].is_string() || edit["pin_collection"].is_object());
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
            let put = if custom { put.without_replay() } else { put };
            match self.ui.client().request_when(who,put,visible).await {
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
