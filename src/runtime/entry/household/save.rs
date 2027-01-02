use super::*;

impl Form {
    fn fields(&self, primary: &str) -> std::result::Result<Value, &'static str> {
        if self.name.trim().is_empty() { return Err("Profile name is required"); }
        if access::has_profile_named(&self.profiles, &self.name, self.id.as_deref()) {
            return Err("A profile with this name already exists");
        }
        let ids = self.libraries.as_ref().map(|items| items.iter()
            .filter_map(|l| l["id"].as_u64()).collect::<Vec<_>>());
        let manager = self.id.as_deref() == Some(primary);
        if !manager && self.access.needs_library(self.id.as_ref().map(|_| &self.loaded), ids.as_deref()) {
            return Err(access::CHOOSE_LIBRARY);
        }
        let mut fields = if self.id.is_some() {
            // A child cannot manage the household, and Silo forbids library
            // restrictions on the primary. Keep both out of primary edits.
            let mut fields = if manager {
                if self.access.is_child { return Err("The primary profile must remain an adult.") }
                let mut fields = self.access.profile_fields(&self.loaded, self.requests);
                if let Some(map) = fields.as_object_mut() { map.remove("is_child"); }
                fields
            } else { self.access.update_fields(&self.loaded, ids.as_deref(), self.requests) };
            if self.avatar != self.loaded_avatar { fields["avatar"] = json!(self.avatar); }
            if self.pin_on && !self.pin.is_empty() { fields["pin"] = json!(self.pin); }
            else if !self.pin_on && self.had_pin { fields["pin"] = Value::Null; }
            fields
        } else {
            let mut fields = self.access.create_fields(self.requests);
            fields["avatar"] = json!(self.avatar);
            fields["pin"] = json!(self.pin_on.then_some(&self.pin));
            fields
        };
        if let Some(tags) = self.tags.as_ref().filter(|tags| **tags != self.loaded_tags) {
            fields["excluded_tags"] = json!(tags);
        }
        if let Some(edit) = &self.caps { edit.patch(&mut fields); }
        fields["name"] = self.name.trim().into();
        Ok(fields)
    }
}

impl Entry {
    fn limit_error(&self, message: &str, confirmed: Option<limits::Edit>) {
        use crate::localize::Key;
        let Some((_, proof)) = self.manager() else { return };
        let language = self.ui.language();
        let Some((mut panel, _)) = self.form(|f| {
            f.caps = confirmed;
            f.panel(text(&proof,"id"), language)
        }) else { return };
        self.advance();
        self.state.borrow_mut().managing = Default::default();
        let lines = panel["lines"].as_array_mut().unwrap();
        lines.retain(|line| line["limit"] == true);
        let unknown = lines.is_empty();
        lines.push(json!({"label":language.word(Key::CommonDone)}));
        panel["text"] = if unknown { language.word(Key::LugeUnknownLimits) } else { message }.into();
        panel["at"] = 0.into();
        self.panel(panel, |app,_| app.choose(""), |app| app.choose(""));
    }

    fn save_error(&self, message: String) {
        self.change(|f| { f.busy = false; f.error = message; }, false);
    }

    pub(super) fn save(&self) {
        let Some((mut who, proof)) = self.manager() else { return };
        let Some((id, child, false, fields)) = self.form(|f| {
            (f.id.clone(), f.access.is_child, f.busy, f.fields(text(&proof,"id")))
        }) else { return };
        let fields = match fields {
            Ok(fields) => fields,
            Err(words) => return self.save_error(words.into()),
        };
        let limits = self.form(|f| f.caps.clone().filter(|e| e.changed())).flatten();
        let mut args = json!({"manager":proof,"fields":fields});
        let (op, fallback) = if let Some(id) = id {
            if child && who.fields()["profileId"] == id && who.fields()["profileIsChild"] != true {
                // Commit the downgrade even if PATCH fails, or Back retires
                // this editor. Reacquire the restricted client scope.
                let Ok(expected) = self.ui.client().snapshot(&who) else { return };
                let result = self.ui.saved().edit(|r,s| r.restrict_before_edit(s, &expected, &id, self.ui.now()));
                if result.is_err() { return self.save_error(RETRY.into()); }
                let Ok(restricted) = self.ui.session() else { return self.choose("") };
                if !who.same_page_scope(&restricted) { self.ui.complete_resolution(&restricted); }
                who = restricted;
                self.state.borrow_mut().chooser = Some(who.clone());
                self.restrict_viewer();
                self.ui.phones_away();
                self.ui.phones_for();
                self.ui.phones_away();
            }
            args["id"] = id.into();
            ("updateProfile", "Couldn't update the profile.")
        } else { ("createProfile", "Couldn't create the profile.") };
        let offer = child && who.fields()["profileIsChild"] == false;
        // The authorized PATCH already owns its proof. If editing this
        // viewer activated a lock, no later action can reuse that proof.
        let locked = self.locked() || self.family_limited();
        if locked {
            self.state.borrow_mut().managing = Default::default();
            self.ui.close();
            self.advance();
            self.wait("Loading profiles");
        } else {
            self.change(|f| f.busy = true, false);
        }
        let (app, step) = (self.clone(), self.step());
        self.ui.spawn(async move {
            let current = || step == app.step() && if locked { app.chooser().is_some() } else { app.manager().is_some() };
            if let Some(edit) = limits {
                let id = text(&args,"id");
                let read = |data: &Value| {
                    let (live, manager) = app.manager()?;
                    if manager != proof { return None; }
                    limits::Edit::read(data, &manager, id, live.fields(), live.temporary() || app.locked())
                };
                let before = app.ui.client().guarded(&who, "editableProfiles", json!({}), &current).await;
                if !current() { return; }
                let before = before.as_ref().ok().and_then(read);
                if !edit.matches(before.as_ref(), false) { return app.limit_error(fallback, before); }
                let reply = app.ui.client().guarded(&who, op, args.clone(), &current).await;
                if !current() { return; }
                let after = app.ui.client().guarded(&who, "editableProfiles", json!({}), &current).await;
                if !current() { return; }
                let after = after.as_ref().ok().and_then(read);
                if reply.is_err() || !edit.matches(after.as_ref(), true) { return app.limit_error(fallback, after); }
                app.ui.close();
                return app.load_profiles("", Some(offer));
            }
            let reply = app.ui.client().guarded(&who, op, args, &current).await;
            if !current() { return; }
            if locked {
                let error = reply.err().map(|e| e.refusal(fallback)).unwrap_or_default();
                return app.choose(&error);
            }
            if let Err(e) = reply { return app.save_error(e.refusal(fallback)); }
            app.ui.close();
            app.load_profiles("", Some(offer));
        });
    }

    pub(in crate::runtime::entry) fn after_save(&self, offer: bool) {
        if self.manager().is_none() {
            self.state.borrow_mut().managing = Default::default();
            return;
        }
        self.management_list("");
        if !offer { return; }
        let Some(who) = self.chooser() else { return };
        let (state, ui, step) = (Rc::downgrade(&self.state), self.ui.clone(), self.step());
        let current = Rc::new(move || {
            let Some(state) = state.upgrade() else { return false };
            let app = Entry { state, ui: ui.clone() };
            let kind = profile::reported_child(&app.state.borrow().people, text(who.fields(),"profileId"));
            kind == Some(false) && app.step() == step && app.manager().is_some()
                && who.fields()["profileIsChild"] == false && app.ui.client().snapshot(&who).is_ok()
        });
        if !current() || !self.ui.saved().edit(|_,s| child::take_pin_offer(s)) { return; }
        let app = self.clone();
        self.ui.ask("Set a children's PIN?",
            "Require a PIN to leave a child's profile on this TV. You can change this later in Account & Server.",
            "Set a PIN", move || {
                app.edit_child_pin_guarded("set", current.clone(), Rc::new(|_| {}));
            }, "Not now", false);
    }

    pub(super) fn remove_profile(&self) {
        let Some((who, proof)) = self.manager() else { return };
        let Some((Some(id), false)) = self.form(|f| (f.id.clone(), f.busy)) else { return };
        if proof["id"] == id { return; }
        let name = self.state.borrow().people.iter().find(|p| p["id"] == id).map(|p| text(p,"name").to_owned());
        let Some(name) = name else { return };
        let (app, step, target) = (self.clone(), self.step(), self.destination());
        self.ui.ask(&format!("Delete {name}?"), "This cannot be undone.", "Delete Profile", move || {
            if step != app.step() || target.is_none() || target != app.destination() || app.manager().is_none() {
                return;
            }
            app.delete_profile(&who, &proof, &id);
        }, "Cancel", true);
    }

    fn delete_profile(&self, who: &Session, proof: &Value, id: &str) {
        let Ok(expected) = self.ui.client().snapshot(who) else { return };
        let Some(lifetime) = self.account_lifetime() else { return };
        let selected = expected["profileId"] == id;
        let who = if selected {
            // The server can finish after Back, a lost reply or a restart.
            // Retire this exact viewer and its proof durably first, including
            // the child marker in the same commit. Never restore on error.
            let cleared = self.ui.saved().edit(|reg, store| {
                reg.clear_profile(store, &expected, self.ui.now())
            });
            if cleared.is_err() { return self.save_error(RETRY.into()); }
            self.reset();
            let Ok(account) = self.ui.session() else { return self.begin("") };
            account
        } else {
            self.state.borrow_mut().managing.mode = Mode::Loading;
            self.advance();
            who.clone()
        };
        self.wait("Deleting profile…");
        let done = Shared::default();
        self.state.borrow_mut().deleting.push((lifetime.clone(), done.clone()));
        let (app, step, destination) = (self.clone(), self.step(), self.destination());
        let primary = text(proof, "id").to_owned();
        let args = json!({"manager":proof,"id":id});
        let id = id.to_owned();
        self.ui.spawn(async move {
            // A confirmed removal belongs to its account. Its completion
            // may clean that profile's searches after Back, but may never
            // navigate for a different step or touch a replacement viewer.
            let owner = || app.ui.viewer() == step.1 && app.destination() == destination
                && app.account_lifetime().is_some_and(|live| live.ptr_eq(&lifetime));
            let response = if step == app.step() {
                app.ui.client().guarded(&who, "deleteProfile", args, &owner).await
            } else { Err(Error::Changed) };
            // Publish uncertainty before waking any queued chooser. The
            // fresh list must confirm absence in the original household.
            if selected && response.is_err() && app.destination() == destination {
                app.pending_removal(&lifetime, primary, id.clone());
            }
            app.state.borrow_mut().deleting.retain(|(_,pending)| !pending.same(&done));
            done.finish(());
            if !owner() || app.ui.client().check(&who).is_err() { return; }
            if response.is_ok() {
                app.ui.saved().edit(|_, store| {
                    browse::forget_recent_searches(store, who.server(), text(who.fields(),"userId"), Some(&id));
                });
            }
            if step != app.step() { return; }
            if let Err(e) = response {
                let words = e.refusal("Couldn't delete the profile.");
                if selected { return app.choose(&words); }
                app.ui.notice(&words);
                return app.editor(true);
            }
            if selected { app.choose(""); }
            else { app.load_profiles("", Some(false)); }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edit_omits_untouched_limits_and_explicitly_clears_removed_values() {
        let mut f = Form { id: Some("two".into()), ..Default::default() };
        let row = json!({"name":" Viewer ","avatarEmoji":"preset:farm-hen","isChild":false,"hasPin":true,
            "requestsAllowed":false,"maxContentRating":"PG","libraryRestrictionsEnabled":true,
            "allowedLibraryIds":[1,2]});
        assert!(f.load(&row).is_ok());
        f.libraries = Some(vec![json!({"id":1})]);
        f.requests = true;
        assert!(f.fields("one") == Ok(json!({"name":"Viewer","is_child":false})));
        f.avatar = None;
        f.pin_on = false;
        f.access.set_rating(None);
        assert!(f.fields("one") == Ok(json!({"name":"Viewer","is_child":false,
            "pin":null,"avatar":null,"max_content_rating":null})));
        f.access.set_library(1,false);
        assert!(f.fields("one") == Err(access::CHOOSE_LIBRARY));
    }
}
