use super::*;
use api::Scope;

// Preserve an absent row separately from an explicit null. Each key has
// its own revision so a late refusal cannot roll back a later choice.
struct Edit {
    key: &'static str,
    revision: u64,
    chosen: Snapshot,
    device: bool,
    request: Result<Option<Value>>,
}

impl Editor {
    fn stage(&self, key: &'static str, value: Value) -> Edit {
        let mut s = self.state.borrow_mut();
        let device = s.layered(key);
        let before = s.values.get(key).cloned();
        let source = s.sources.get(key).cloned();
        let revision = s.begin_edit(key, Snapshot::Setting(before, source));
        s.error.clear();
        let field = s.field(key);
        let clear = value.is_null() && key != RATE && !(device && matches!(key, LANGUAGE | FALLBACK));
        let wire = (!clear).then_some(&value);
        let request = match field {
            Some(field) if !api::is_client_local(field) => self.ui.client().device_id().and_then(|id| {
                if device || matches!(key, HDR | VISION) {
                    Ok(Some(api::scoped_change(self.who.fields(), &id, key, Scope::Device, wire)))
                } else {
                    api::setting_change(self.who.fields(), &id, field, wire)
                        .map(Some).map_err(|_| Error::invalid())
                }
            }),
            _ => {
                local::update_local(&mut self.ui.saved().store.borrow_mut(), [(key, Some(value.clone()))]);
                Ok(None)
            }
        };
        s.values[key] = value;
        if device { s.sources.insert(key.into(), if clear { "" } else { "profile_device" }.into()); }
        let chosen = Snapshot::Setting(Some(s.values[key].clone()), s.sources.get(key).cloned());
        drop(s);
        self.redraw();
        Edit { key, revision, chosen, device, request }
    }

    pub(super) fn refresh(&self, key: &str) {
        if matches!(key, api::OVERLAY_KEY | api::OVERLAYS | api::CUSTOM) {
            if let Ok(cards) = self.ui.cards(&self.who) { cards.borrow_mut().invalidate_badges(); }
        }
        if HOME_ROWS.contains(&key) {
            // Silo recomputes membership and ordering. Never re-sort a page
            // here or change the player's separate Next Up preferences.
            let _ = self.host.browse().with_home_cache(&self.who, |cache| cache.clear());
            if self.ui.at("rails", "home") { self.ui.again(); }
        }
        if matches!(key, AUDIO | FALLBACK) || subtitles::is_preference_key(key) { self.ui.watches().invalidate(None); }
        if subtitles::is_preference_key(key) {
            self.spawn(|e| async move { e.host.details().load_subtitle_preferences(&e.who).await; });
        }
        // The native player uses original files. The bitrate is a server
        // preference only. No local conversion or player request is needed.
        if key == QUALITY { self.ui.load_resolution(&self.who); }
    }

    async fn finish(&self, edit: Edit) -> bool {
        let Edit { key, revision, chosen, device, request } = edit;
        let holding = request.as_ref().ok().and_then(Option::as_ref)
            .filter(|_| held::eligible(key)).cloned();
        let result = match request {
            Ok(Some(change)) => self.submit_until(change, &|| !self.state.borrow().awaiting(key, revision)).await,
            Ok(None) => Ok(()),
            Err(error) => Err(error),
        };
        if !self.live() { return false }
        let mut s = self.state.borrow_mut();
        let baseline = holding.as_ref().and_then(|_| s.confirmed_setting(key));
        let intended = match &chosen { Snapshot::Setting(value,_) => value.clone(), _ => None };
        let Some(resolved) = s.resolve(key, revision, result.is_ok().then_some(chosen)) else { return false };
        if resolved.latest {
            if let Err(error) = &result {
                if !self.who.temporary() && !s.saving.contains(key) && held::retryable(error) {
                    if let (Some((before,source)),Some(intended),Some(request)) = (baseline,intended,holding) {
                        let revision = s.revision(key);
                        s.held.insert(key,held::Change {before,source,intended,request,revision});
                    }
                }
                s.error = error.text(if device { "This TV could not save the change." }
                    else { "This change could not be saved." });
            }
        }
        let value = s.values[key].clone();
        drop(s);
        if resolved.saved {
            if key == AGE {
                if let Ok(cards) = self.ui.cards(&self.who) { cards.borrow_mut().display.advisory_age = value == true; }
            }
            if matches!(key, HDR | VISION) && value.is_boolean() {
                self.ui.accept_video_settings(&self.who, &json!({(key):value}));
            }
            self.refresh(key);
        }
        let applied = resolved.latest && result.is_ok();
        if !applied { self.redraw(); }
        applied
    }

    pub(super) fn save(&self, key: &'static str, value: Value) {
        if matches!(key, HDR | VISION) && (!value.is_boolean() || !self.video_supported(&self.state.borrow(), key)) {
            return
        }
        let edit = self.stage(key, value);
        self.spawn(move |e| async move { e.finish(edit).await; });
    }

    pub(super) fn next_episode(&self, mode: &str) {
        let mut changes = api::next_episode_writes(mode, self.state.borrow().has(NEXT[0])).into_iter();
        let Some((key, value)) = changes.next() else { return };
        let first = self.stage(key, value.into());
        let next = self.state.borrow().revision(NEXT[1]);
        self.spawn(move |e| async move {
            if !e.finish(first).await { return }
            for (key, value) in changes {
                if !e.current(key, next) { return }
                let edit = e.stage(key, value.into());
                if !e.finish(edit).await { return }
            }
        });
    }

    pub(super) fn inherit(&self, keys: Vec<&'static str>) {
        self.draw();
        let before = self.state.borrow().writes.clone();
        self.spawn(move |e| async move {
            for key in keys {
                if !e.live() || e.state.borrow().writes.get(key) != before.get(key) { return }
                let revision = e.state.borrow_mut().bump(key);
                let result = e.scoped(key, Scope::Device, None).await;
                if !e.current(key, revision) { return }
                e.state.borrow_mut().saving.remove(key);
                if let Err(error) = result {
                    e.state.borrow_mut().error = error.text("Couldn't reset this setting.");
                    e.redraw();
                    return;
                }
                if key != QUALITY { e.refresh(key); }
                e.reread(key, revision, false).await;
            }
        });
    }

    pub(super) fn reset_playback(&self) {
        self.draw();
        let keys: Vec<_> = self.state.borrow().definitions().iter().filter(|field| permits_device(field))
            .filter_map(|field| PLAYBACK.iter().copied().chain([RETIRED_INTRO])
                .find(|&key| field["key"] == key)).collect();
        let before = self.state.borrow().writes.clone();
        self.spawn(move |e| async move {
            let result = e.reset_keys(keys, before).await;
            if !e.live() || matches!(result, Err(Error::Changed)) { return }
            e.state.borrow_mut().reset_notice = if result.is_ok() { "Playback now follows your profile." }
                else { "Silo did not confirm the reset. Check your connection and try again." }.into();
            e.redraw();
        });
    }

    async fn reset_keys(&self, keys: Vec<&'static str>, before: HashMap<String, u64>) -> Result<()> {
        for key in keys {
            if !self.live() || self.state.borrow().writes.get(key) != before.get(key) { return Err(Error::Changed) }
            let rev = {
                let mut s = self.state.borrow_mut();
                s.saving.remove(key);
                s.bump(key)
            };
            let source = self.state.borrow().sources.get(key).cloned();
            let clear = match source {
                Some(name) => matches!(name.as_str(), "device" | "profile_device"),
                None => data::device_source(&self.ui.effective(&self.who, &[key]).await?[key]),
            };
            if !self.current(key, rev) { return Err(Error::Changed) }
            if clear { self.scoped(key, Scope::Device, None).await?; }
            if !self.current(key, rev) { return Err(Error::Changed) }
            if key == AUDIO { self.ui.watches().invalidate(None); }
        }
        let snapshot = self.state.borrow().writes.clone();
        let rows = self.ui.effective(&self.who, ALL).await?;
        if !self.live() { return Err(Error::Changed) }
        self.take(&rows, &snapshot);
        for &key in NEWER {
            let rev = self.state.borrow().revision(key);
            if self.state.borrow().remote(key) { self.reread(key, rev, false).await; }
            if !self.live() { return Err(Error::Changed) }
        }
        self.ui.load_resolution(&self.who);
        Ok(())
    }

    pub(super) fn spoiler(&self, key: &'static str) {
        let (revision, before, field) = {
            let mut s = self.state.borrow_mut();
            let Some(field) = s.field(key).cloned() else { return };
            if !s.saving.insert(key.into()) { return }
            let before = s.values[key].clone();
            s.values[key] = json!(before != true);
            s.error.clear();
            (s.bump(key), before, field)
        };
        self.apply_spoilers();
        self.redraw();
        self.spawn(move |e| async move {
            let result = async {
                let id = e.ui.client().device_id()?;
                let request = api::setting_change(e.who.fields(), &id, &field, Some(&json!(before != true)))
                    .map_err(|_| Error::invalid())?;
                e.submit(request).await
            }.await;
            if !e.current(key, revision) { return }
            {
                let mut s = e.state.borrow_mut();
                if let Err(error) = result {
                    s.values[key] = before;
                    s.error = error.text("Couldn't save this setting.");
                }
                s.saving.remove(key);
                s.bump(key);
            }
            e.apply_spoilers();
            e.redraw();
        });
    }

    pub(super) fn title_art(&self, show: bool, all: bool, was_all: bool) {
        let (revision, before, source) = {
            let mut s = self.state.borrow_mut();
            if !s.saving.insert(ART.into()) { return }
            let before = s.values[ART].clone();
            s.values[ART] = show.into();
            let source = s.sources.insert(ART.into(), if all { "profile" } else { "profile_device" }.into());
            s.error.clear();
            (s.bump(ART), before, source)
        };
        self.host.browse().choose_title_art(show);
        self.redraw();
        self.spawn(move |e| async move {
            // Save this TV before clearing the shared choice. A queued
            // second press must not interrupt this two-step transaction.
            let result = async {
                let scope = if all { Scope::Profile } else { Scope::Device };
                e.scoped(ART, scope, Some(&Value::Bool(show))).await?;
                if !e.current(ART, revision) { return Err(Error::Changed) }
                if !all && was_all { e.scoped(ART, Scope::Profile, None).await?; }
                e.reread(ART, revision, false).await;
                Ok(())
            }.await;
            if !e.current(ART, revision) { return }
            let mut s = e.state.borrow_mut();
            s.saving.remove(ART);
            s.bump(ART);
            if let Err(error) = result {
                s.values[ART] = before.clone();
                s.sources.insert(ART.into(), source.unwrap_or_default());
                s.error = error.text("Couldn't save title art.");
                drop(s);
                e.host.browse().choose_title_art(before != false);
            } else { drop(s); }
            e.redraw();
        });
    }
}
