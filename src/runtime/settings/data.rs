//! Discovery is scoped to the visible visit. Slow reads must not replace an
//! edit made while they were in flight, even if the server omitted its key.
use super::*;
use std::{future::poll_fn, pin::pin, task::Poll};

async fn pair<A, B>(a: impl Future<Output = Result<A>>, b: impl Future<Output = Result<B>>) -> Result<(A, B)> {
    let (mut a, mut b) = (pin!(a), pin!(b));
    let (mut left, mut right) = (None, None);
    poll_fn(|cx| {
        if left.is_none() {
            if let Poll::Ready(value) = a.as_mut().poll(cx) { left = Some(value?); }
        }
        if right.is_none() {
            if let Poll::Ready(value) = b.as_mut().poll(cx) { right = Some(value?); }
        }
        if left.is_some() && right.is_some() {
            Poll::Ready(Ok((left.take().unwrap(), right.take().unwrap())))
        } else { Poll::Pending }
    }).await
}

impl Editor {
    pub(super) fn discover(&self) {
        self.spawn(move |e| async move {
            if !e.visible() { return }
            let Ok(reply) = e.ui.client().get(&e.who, api::ACCOUNT).await else { return };
            if !e.visible() { return }
            e.state.borrow_mut().role = api::account_role(&reply).to_owned();
            e.draw();
        });
        self.spawn(move |e| async move {
            let id = text(&e.who.fields()["profileId"]);
            if id.is_empty() || e.who.temporary() || !e.visible() { return }
            // A child restriction belongs to the login. Only an adult grant
            // and the controls it enables belong to this particular visit.
            let Ok(Value::Array(rows)) = e.ui.client().guarded(&e.who, "profiles", json!({}), &|| e.live()).await
                else { return };
            let Some(live) = e.observe_viewer(&rows) else { return };
            if !e.visible() { return }
            let adult = live.fields()["profileIsChild"] == false
                && crate::runtime::account::profile::reported_child(&rows, id) == Some(false);
            e.state.borrow_mut().adult = adult;
            #[cfg(feature = "player")]
            { e.state.borrow_mut().primary = adult && crate::runtime::lossless::owner(&live, &rows); }
            if !adult { e.host.entry().retire_child_pin_edit(); }
            e.draw();
        });
    }

    pub(super) fn discover_not_interested(&self) {
        if self.state.borrow().not_interested_available.is_some() { return }
        self.state.borrow_mut().not_interested_available = Some(false);
        self.spawn(|e| async move {
            if !e.visible() { return }
            let available = crate::runtime::titles::not_interested_available(e.ui.client(),&e.who).await == Ok(true);
            if available && e.visible() {
                e.state.borrow_mut().not_interested_available = Some(true);
                e.draw();
            }
        });
    }

    // Every profile read can withdraw access, including a device confirmation.
    pub(super) fn observe_viewer(&self, rows: &[Value]) -> Option<Session> {
        // Learning the restriction invalidates the current editor too.
        let current = self.settings.editor();
        let live = crate::runtime::entry::observe_profiles(&self.ui, &self.who, &self.login, rows)?;
        if live.fields()["profileIsChild"] != self.who.fields()["profileIsChild"] {
            self.host.entry().restrict_viewer();
            if !self.host.entry().allows_phone_rebind() { return None }
            self.ui.bar();
            if let Some(editor) = current {
                self.settings.show_with_sign_out(editor.pending_sign_out());
            } else {
                self.ui.again();
            }
            return None;
        }
        Some(live)
    }

    pub(super) fn load(&self) {
        let read = {
            let mut s = self.state.borrow_mut();
            s.overlay_config = None;
            s.reads += 1;
            // This read covers the skips, including a retry that has not finished.
            if s.video_skips != Check::Read { s.video_skips = Check::Running; }
            s.reads
        };
        let before = self.state.borrow().writes.clone();
        self.spawn(move |e| async move {
            if !e.visible() { return }
            let result = pair(e.ui.client().get(&e.who, api::CONTRACT), e.ui.effective(&e.who, ALL)).await
                .and_then(|(contract, rows)| {
                    contract["definitions"].as_array().ok_or_else(Error::invalid)?;
                    Ok((contract, rows))
                });
            if !e.visible() { return }
            let (contract, rows) = match result {
                Ok(data) => data,
                Err(error) => {
                    let mut s = e.state.borrow_mut();
                    s.retrying = false;
                    if s.reads == read && s.contract.is_some() { s.video_skips = Check::Failed; }
                    if s.contract.is_some() { s.error = error.text("Couldn't load settings."); }
                    else { s.load_error = error.text("Silo couldn't load these settings."); }
                    drop(s);
                    e.draw();
                    return;
                }
            };
            let brightness = if list(&contract["definitions"]).iter().any(|d| d["key"] == style::BRIGHTNESS_KEY) {
                let read = e.ui.effective(&e.who, &[style::BRIGHTNESS_KEY]).await;
                let b = api::subtitle_brightness(read.as_ref().ok());
                (b["known"] == true).then_some(b)
            } else { None };
            if !e.visible() { return }
            {
                let mut s = e.state.borrow_mut();
                s.retrying = false;
                if s.reads == read { s.video_skips = Check::Read; }
                s.load_error.clear();
                s.contract = Some(contract);
                if s.unchanged(style::BRIGHTNESS_KEY, &before) { s.brightness = brightness; }
                if s.unchanged(LOOK, &before) {
                    s.look = style::parse_appearance(&rows[LOOK]["value"]);
                    s.look_here = device_source(&rows[LOOK]);
                }
            }
            e.take(&rows, &before);
            e.draw();
            for &key in NEWER {
                let s = e.state.borrow();
                if s.unchanged(key, &before) && s.remote(key) {
                    let rev = s.revision(key);
                    e.spawn(move |page| async move {
                        if page.visible() { page.reread(key, rev, true).await; }
                    });
                }
            }
            if e.state.borrow().has(api::OVERLAY_KEY) {
                e.spawn(move |page| async move {
                    let Some((rows, config)) = page.ui.badge_preferences(&page.who,
                        &|| page.visible(), true).await else { return };
                    if !page.visible() { return }
                    let mut s = page.state.borrow_mut();
                    for key in [api::OVERLAY_KEY, api::OVERLAYS, api::CUSTOM] {
                        if !s.unchanged(key, &before) || !s.remote(key) { continue }
                        let row = &rows[key];
                        if row.get("value").is_some() {
                            s.values[key] = if row["source"] == "profile" { row["value"].clone() }
                                else { Value::Null };
                        }
                    }
                    s.overlay_config = Some(config);
                    drop(s);
                    page.draw();
                });
            }
            if e.visible() { e.connection().await; }
        });
    }

    // Reads the video pair again under this viewer. A failure changes nothing else.
    pub(super) fn retry_video_skips(&self) {
        let keys = VIDEO_SKIPS;
        let (read, before) = {
            let mut s = self.state.borrow_mut();
            if s.video_skips != Check::Failed { return }
            s.video_skips = Check::Running;
            (s.reads, s.writes.clone())
        };
        self.draw();
        self.spawn(move |e| async move {
            if !e.visible() { return }
            let reply = e.ui.effective(&e.who, &keys).await;
            if !e.visible() { return }
            {
                let mut s = e.state.borrow_mut();
                if s.reads != read { return }
                let Ok(rows) = reply else {
                    s.video_skips = Check::Failed;
                    drop(s);
                    return e.draw();
                };
                for key in keys {
                    // A choice made since the check was asked for is newer than its answer.
                    if !s.unchanged(key, &before) || s.saving.contains(key) { continue }
                    match rows[key].get("value").filter(|v| !v.is_null()) {
                        Some(value) => s.values[key] = value.clone(),
                        None => { s.values.as_object_mut().unwrap().remove(key); }
                    }
                    s.sources.insert(key.into(), text(&rows[key]["source"]).into());
                }
                s.video_skips = Check::Read;
            }
            e.draw();
        });
    }

    pub(super) fn video_supported(&self, s: &State, key: &str) -> bool {
        !self.who.temporary() && !text(&self.who.fields()["profileId"]).is_empty()
            && s.field(key).is_some_and(|field| permits_device(field) && !api::is_client_local(field)
                && field["value_schema"]["type"] == "boolean")
    }

    pub(super) fn take(&self, rows: &Value, before: &HashMap<String, u64>) {
        if !self.live() { return }
        let active = self.ui.video_settings(&self.who);
        let mut video = json!({});
        let mut got = json!({});
        {
            let mut s = self.state.borrow_mut();
            if let Some(map) = rows.as_object() {
                for (key, entry) in map {
                    if !s.unchanged(key, before) { continue }
                    got[key] = entry["value"].clone();
                    s.sources.insert(key.clone(), text(&entry["source"]).into());
                    let suggested = list(&entry["suggested_values"]);
                    if !suggested.is_empty() { s.suggested.insert(key.clone(), suggested.to_vec()); }
                }
            }
            for (key, value) in s.values.as_object().unwrap() {
                if !s.unchanged(key, before) || ((NEWER.contains(&key.as_str()) || THEME.contains(&key.as_str())) && got.get(key).is_none()) {
                    got[key] = value.clone();
                }
            }
            let store = self.ui.saved().store.borrow();
            api::add_device_values(&mut got, s.definitions(), &local::local_values(&store), ALL);
            // Only a boolean from this response can change playback. A sparse
            // read must not promote a UI default or a legacy TV-wide switch.
            for (key, prior) in [(HDR, active.hdr), (VISION, active.dolby_vision)] {
                if !s.unchanged(key, before) { continue }
                if self.video_supported(&s, key) && rows[key]["value"].is_boolean() {
                    video[key] = rows[key]["value"].clone();
                } else {
                    got[key] = prior.into();
                }
            }
            got[BOOKS] = catalog::audiobooks_shown(&store).into();
            s.values = got;
        }
        if video.get(HDR).is_some() || video.get(VISION).is_some() {
            self.ui.accept_video_settings(&self.who, &video);
        }
        if self.state.borrow().unchanged(QUALITY, before) { self.accept_quality(rows); }
        self.apply_spoilers();
    }

    fn accept_quality(&self, rows: &Value) {
        let value = &rows[QUALITY]["value"];
        if value.is_string() && self.state.borrow().remote(QUALITY) && !self.who.temporary() {
            self.ui.accept_quality(&self.who, value);
        }
    }

    pub(super) fn apply_spoilers(&self) {
        let (images, descriptions) = {
            let s = self.state.borrow();
            let Some(images) = s.values[IMAGES].as_bool() else { return };
            let Some(descriptions) = s.values[DESCRIPTIONS].as_bool() else { return };
            (images || s.saving.contains(IMAGES), descriptions || s.saving.contains(DESCRIPTIONS))
        };
        self.host.browse().choose_spoilers(images, descriptions);
    }

    pub(super) async fn reread(&self, key: &str, rev: u64, visit_only: bool) {
        if !self.current(key, rev) { return }
        let Ok(rows) = self.ui.effective(&self.who, &[key]).await else { return };
        if !self.current(key, rev) || (visit_only && !self.visible()) { return }
        if HOME_ROWS.contains(&key) && rows[key]["value"].is_null() { return }
        if matches!(key, APP_LANGUAGE | FALLBACK) && rows[key].get("value").is_none() { return }
        let value = rows[key].get("value").filter(|v| !v.is_null()).cloned().unwrap_or_else(|| device_default(key));
        {
            let mut s = self.state.borrow_mut();
            s.values[key] = value.clone();
            s.sources.insert(key.into(), text(&rows[key]["source"]).into());
        }
        if key == ART { self.host.browse().choose_title_art(value != false); }
        if key == CARD_PRESENTATION { self.ui.accept_poster_size(&self.who, &rows[key]); }
        if key == QUALITY {
            if rows[key]["value"].is_string() { self.accept_quality(&rows); }
            else { self.ui.load_resolution(&self.who); }
        }
        self.redraw();
    }

    // Stop a retired editor before a 401 can initiate or replay a write.
    pub(super) async fn request(&self, request: Request) -> Result<Value> {
        self.request_until(request, &|| false).await
    }

    pub(super) async fn request_until(&self, request: Request, retired: &dyn Fn() -> bool) -> Result<Value> {
        let reply = self.ui.client().response(&self.who, &request, &|| !self.live() || retired()).await?;
        request.json(&reply)
    }

    pub(super) async fn submit(&self, change: Value) -> Result<()> {
        self.submit_until(change, &|| false).await
    }

    pub(super) async fn submit_until(&self, change: Value, retired: &dyn Fn() -> bool) -> Result<()> {
        self.submit_change(change,retired,true).await
    }

    pub(super) async fn submit_change(&self, change: Value, retired: &dyn Fn() -> bool, replay: bool) -> Result<()> {
        if !self.live() { return Err(Error::Changed) }
        let mut request = Request::get(text(&change["path"])).television();
        request.method = match text(&change["method"]) {
            "PUT" => "PUT", "DELETE" => "DELETE", _ => return Err(Error::invalid()),
        };
        request.body = change["body"].as_str().map(String::from);
        if !replay { request = request.without_replay(); }
        match self.request_until(request, retired).await {
            Err(e) if e.answered(404) && api::change_succeeded(&change, 404) => Ok(()),
            result => result.map(|_| ()),
        }
    }

    pub(super) async fn scoped(&self, key: &str, scope: api::Scope, value: Option<&Value>) -> Result<()> {
        let change = api::scoped_change(self.who.fields(), &self.ui.client().device_id()?, key, scope, value);
        self.submit(change).await
    }

    // A write can outlive a visit. Only the new visit can draw the result.
    pub(super) fn redraw(&self) {
        if self.live() {
            if let Some(current) = self.settings.editor() { current.draw(); }
        }
    }
}

pub(super) fn device_source(row: &Value) -> bool {
    matches!(text(&row["source"]), "profile_device" | "device")
}

impl State {
    pub(super) fn remote(&self, key: &str) -> bool {
        self.field(key).is_some_and(|f| !api::is_client_local(f))
    }
    pub(super) fn unchanged(&self, key: &str, before: &HashMap<String, u64>) -> bool {
        !self.saving.contains(key) && self.writes.get(key) == before.get(key)
    }
}
