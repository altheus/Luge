use super::*;
use crate::runtime::catalog::browse;

/// Call after checking the visit or request ticket. Every profile list
/// can restrict a viewer. Only legacy auto-login can learn adult status.
pub(crate) fn observe_profiles(ui: &Ui, who: &Session, login: &Weak<()>, rows: &[Value]) -> Option<Session> {
    observe(ui, who, login, rows, true)
}

fn observe(ui: &Ui, who: &Session, login: &Weak<()>, rows: &[Value], rebind: bool) -> Option<Session> {
    let expected = ui.client().snapshot(who).ok()?;
    let result = ui.saved().edit(|registry, store| {
        if !registry.selected_lifetime(store).is_some_and(|active| active.ptr_eq(login)) {
            return Err(account::Error::Changed);
        }
        if profile::reported_child(rows, text(&expected, "profileId")) != Some(true) {
            return Ok(false);
        }
        registry.learn_profile_kind(store, &expected, rows, ui.now())
    });
    #[cfg(feature = "player")]
    match &result {
        Ok(false) => ui.lossless().observe(ui, who, rows),
        // The matched login is already restricted in memory. Its previous
        // adult session can no longer pass the normal observation guard.
        Ok(true) | Err(account::Error::Save) => ui.lossless().end_viewer(),
        Err(_) => {}
    }
    match result {
        Ok(false) => Some(who.clone()),
        Ok(true) | Err(account::Error::Save) => {
            // Withdraw questions and approvals even if the PIN was off.
            ui.phones_away();
            if result.is_err() { ui.notice(RETRY); }
            let restricted = ui.session().ok()?;
            if restricted.fields()["profileIsChild"] != true { return None; }
            if !who.same_page_scope(&restricted) {
                // A late Settings or sidebar response can restrict a viewer
                // while the previous viewer's provider results are visible.
                if ui.panel_is("Playback Options") { ui.close(); }
                ui.complete_resolution(&restricted);
            }
            if rebind { ui.phones_for(); }
            Some(restricted)
        }
        Err(_) => None,
    }
}

pub(super) struct Removal {
    owner: Weak<()>,
    primary: String,
    id: String,
}

#[derive(Clone)]
pub(super) struct Choice {
    profile: Value,
    manage: Option<bool>,
}

pub(super) fn tiles(server: &str, people: &[Value]) -> Vec<Value> {
    people.iter().map(|p| {
        let avatar = p["avatarEmoji"].as_str();
        let name = text(p, "name");
        json!({"id":text(p,"id"),"name":name,
            "image":avatars::url(server, avatar, p["avatarUrl"].as_str()),
            "initial":avatars::avatar_text(avatar, name)})
    }).collect()
}

impl Entry {
    // A required wake invalidates the response even when the server
    // completed DELETE. Keep no manager proof and never restore the tile.
    pub(super) fn pending_removal(&self, owner: &Weak<()>, primary: String, id: String) {
        if self.account_lifetime().is_some_and(|live| live.ptr_eq(owner)) {
            self.state.borrow_mut().unconfirmed = Some(Removal { owner: owner.clone(), primary, id });
        }
    }

    pub(super) fn discard_stale_removal(&self) {
        if self.state.borrow().unconfirmed.is_none() { return; }
        let current = self.account_lifetime();
        let cleared = self.ui.saved().active().is_some_and(|v| v["profileId"].is_null() && v["profileToken"].is_null());
        let mut s = self.state.borrow_mut();
        if !cleared || !s.unconfirmed.as_ref().is_some_and(|r| current.as_ref().is_some_and(|live| live.ptr_eq(&r.owner))) {
            s.unconfirmed = None;
        }
    }

    fn reconcile_removal(&self, who: &Session, people: &[Value]) {
        self.discard_stale_removal();
        let mut s = self.state.borrow_mut();
        let Some(pending) = &s.unconfirmed else { return };
        let Some(manager) = profile::household_primary(people) else { return };
        if manager["id"] != pending.primary { return; }
        let mut ids = BTreeSet::new();
        for p in people {
            let id = text(p, "id");
            if id.trim().is_empty() || id.chars().any(char::is_control) || !ids.insert(id) { return; }
        }
        let Some(removal) = s.unconfirmed.take() else { return };
        drop(s);
        if !ids.contains(removal.id.as_str()) {
            self.ui.saved().edit(|_, store| {
                browse::forget_recent_searches(store, who.server(), text(who.fields(),"userId"), Some(&removal.id));
            });
        }
    }

    pub(super) fn choose(&self, error: &str) {
        if self.awaiting_storage() { return }
        self.retire_move();
        self.state.borrow_mut().managing = Default::default();
        self.load_profiles(error, None);
    }

    pub(super) fn load_profiles(&self, error: &str, saved: Option<bool>) {
        let step = self.advance();
        let Ok(who) = self.ui.session() else {
            if self.ui.saved().active().is_none() { self.begin(""); }
            else { self.profile_failure("Couldn't load the profiles."); }
            return;
        };
        let Some(account) = self.account_lifetime() else {
            return self.profile_failure("Couldn't load the profiles.");
        };
        let owner = (who.fields()["profileIsChild"] != true).then(|| self.departure());
        let (loading, pending) = {
            let mut s = self.state.borrow_mut();
            // Cached tiles never keep a previous form's revision alive.
            let loading = s.front["kind"] != "profiles" || s.people.is_empty();
            s.chooser = None;
            s.chooser_owner = owner;
            let pending = s.deleting.iter().find(|(owner,_)| owner.ptr_eq(&account))
                .map(|(_,done)| done.clone());
            (loading, pending)
        };
        if loading { self.wait("Loading profiles"); }
        let (app, message) = (self.clone(), error.to_owned());
        self.ui.spawn(async move {
            // Back may leave the editor while DELETE is in flight. A
            // concurrent read could offer the disappearing tile again.
            let current = || step == app.step() && app.account_lifetime().is_some_and(|live| live.ptr_eq(&account));
            let who = if let Some(done) = pending {
                done.wait().await;
                if !current() { return; }
                // The saved login can rotate while the old viewer is gone.
                let Ok(live) = app.ui.session() else { return };
                if live.fields() != who.fields() { return; }
                live
            } else { who };
            let reply = app.ui.client().guarded(&who, "profiles", json!({}), &current).await;
            if !current() || app.ui.client().check(&who).is_err() { return; }
            let people = match reply {
                Ok(Value::Array(list)) => list,
                Ok(_) => return app.profile_failure("Couldn't load the profiles."),
                Err(Error::Network) if app.ui.language().tag()!="en" => return app.profile_failure(app.ui.language().word(crate::localize::Key::TvSignInErrorNetwork)),
                Err(e) if e.code() == Some("password_change_required") => return app.profile_failure(
                    "This account has a temporary password. Choose a new one in Silo on the web, then try again."),
                Err(e) => return app.profile_failure(&e.text("Couldn't load the profiles.")),
            };
            let protected = app.ui.saved().store.borrow().protected();
            if protected {
                let mut ids = std::collections::BTreeSet::new();
                if people.iter().any(|row| {
                    let id = text(row, "id");
                    id.trim().is_empty() || id.chars().any(char::is_control) || !ids.insert(id)
                        || !row["isChild"].is_boolean() || !row["hasPin"].is_boolean()
                }) {
                    return app.profile_failure("Couldn’t confirm the profile settings. Try again.");
                }
            }
            let Some(live) = observe(&app.ui, &who, &account, &people, !protected) else { return };
            app.retire_move();
            if people.is_empty() && !app.family_limited() {
                return app.profile_failure("If you have no profiles, add one in Silo on the web, then try again.");
            }
            let restricted = live.fields()["profileIsChild"] != who.fields()["profileIsChild"];
            app.present_profiles(live, account, people, restricted, &message);
            if let Some(offer) = saved { app.after_save(offer); }
        });
    }

    pub(super) fn present_profiles(&self, who: Session, account: Weak<()>, people: Vec<Value>,
                                    restricted: bool, message: &str) {
        let mut actions = Vec::new();
        let limited = self.family_limited();
        if !limited && profile::household_primary(&people).is_some() {
            actions.push(["Add profile", "addProfile"]);
            actions.push(["Manage", "manageProfiles"]);
        }
        if !limited {
            actions.extend([["Change account", "changeAccount"], ["Sign out", "signOut"]]);
        } else if self.no_adults(&people) {
            let owner = self.departure();
            self.state.borrow_mut().escape = Some(owner);
            use crate::localize::Key;
            let lang = self.ui.language();
            if people.is_empty() { actions.push([lang.word(Key::CommonTryAgain),"profiles"]); }
            actions.extend([[lang.word(Key::MenuChangeAccount),"escapeAccount"],[lang.word(Key::CommonSignOut),"escapeOut"]]);
        }
        let page = json!({"kind":"profiles","title":"Who's watching?","prompt":"viewer",
            "text":format!("Signed in as {}",text(who.fields(),"username")),"error":message,
            "people":tiles(who.server(), &people),"actions":actions});
        self.ui.saved().edit(|reg,s| reg.remember_profiles(s, &account, &people));
        self.reconcile_removal(&who, &people);
        // Keep ownership through display until advance retires this chooser.
        // Its own child report already supplied a restricted session.
        if restricted {
            self.state.borrow_mut().chooser_owner = None;
            self.restrict_viewer();
        }
        {
            let mut s = self.state.borrow_mut();
            if restricted { s.managing = Default::default(); }
            s.people = people;
            s.chooser = Some(who);
            s.chooser_login = account;
        }
        self.draw(page);
    }

    fn profile_failure(&self, words: &str) {
        {
            let mut s = self.state.borrow_mut();
            s.people.clear();
            s.chooser = None;
            s.chooser_owner = None;
            s.managing = Default::default();
        }
        if self.failed_read(words) { return; }
        self.draw(json!({"kind":"profiles","title":"Who's watching?","prompt":"viewer","text":"","error":words,
            "people":[],"actions":[["Try again","profiles"],["Change account","changeAccount"],["Sign out","signOut"]]}));
    }

    pub(super) fn chooser(&self) -> Option<Session> {
        let login = self.account_lifetime()?;
        let state = self.state.borrow();
        if !state.chooser_login.ptr_eq(&login) { return None; }
        state.chooser.clone().filter(|who| self.ui.client().check(who).is_ok())
    }

    pub(super) fn pick(&self, id: &str) {
        if self.management_pick(id) { return; }
        let Some(who) = self.chooser() else { return };
        let profile = {
            let state = self.state.borrow();
            let mut found = state.people.iter().filter(|p| p["id"] == id);
            found.next().filter(|_| found.next().is_none()).cloned()
        };
        let Some(profile) = profile else { return self.choose("") };
        let leave = child::choosing_leaves_child(who.fields()["profileId"].as_str(), id)
            || (who.fields()["profileIsChild"] == true && profile["isChild"] == false);
        let go = move |app: &Entry| {
            if app.chooser().is_none() || app.ui.client().check(&who).is_err() { return; }
            match profile["hasPin"].as_bool() {
                Some(true) => app.profile_pin(profile, None, ""),
                Some(false) => app.open_profile(&who, &profile, None),
                None => app.choose("Couldn't load the profiles."),
            }
        };
        if leave { self.leave("change profile", go); } else { go(self); }
    }

    pub(super) fn profile_pin(&self, profile: Value, manage: Option<bool>, error: &str) {
        let Some(who) = self.chooser() else { return };
        self.advance();
        let tile = tiles(who.server(), std::slice::from_ref(&profile)).remove(0);
        let mut page = json!({"kind":"pin","title":tile["name"],"chosen":tile["id"],
            "url":tile["image"],"code":tile["initial"]});
        if manage.is_some() { page["text"] = "Confirm your PIN to edit profiles".into(); }
        if !error.is_empty() { page["error"] = error.into(); }
        self.state.borrow_mut().chosen = Some(Choice { profile, manage });
        self.draw(page);
    }

    pub(super) fn verify(&self, digits: &str) {
        let Some(who) = self.chooser() else { return };
        let choice = self.state.borrow_mut().chosen.take();
        let Some(Choice { profile, manage }) = choice else { return };
        let step = self.advance();
        let args = json!({"id":profile["id"],"pin":digits});
        let app = self.clone();
        self.ui.spawn(async move {
            let current = || app.step() == step && app.chooser().is_some();
            let response = app.ui.client().guarded(&who, "verifyPin", args, &current).await;
            if !current() || app.ui.client().check(&who).is_err() { return; }
            match response {
                Ok(Value::String(token)) if !token.is_empty() => {
                    if let Some(add) = manage { app.unlock(&profile, Some(token), add); }
                    else { app.open_profile(&who, &profile, Some(&token)); }
                }
                other => {
                    let e = other.err().unwrap_or_else(Error::invalid);
                    app.profile_pin(profile, manage, &e.text("Couldn't verify the PIN."));
                }
            }
        });
    }

    fn open_profile(&self, who: &Session, profile: &Value, proof: Option<&str>) {
        let Ok(expected) = self.ui.client().snapshot(who) else { return };
        let result = self.ui.saved().edit(|r, s| r.select_profile(s, &expected, profile, proof, self.ui.now()));
        if result.is_err() { return self.choose(RETRY); }
        self.forget_people();
        if profile["isChild"] == false && profile["hasPin"] == false && proof.is_none()
            && self.offer_launch(text(profile,"name")) {
            return;
        }
        self.enter_selected(false);
    }

    fn offer_launch(&self, name: &str) -> bool {
        use crate::localize::Key;
        if name.trim().is_empty() || self.locked()
            || !profile::launch_offer_pending(&self.ui.saved().store.borrow()) {
            return false;
        }
        let Ok(who) = self.ui.session() else { return false };
        if who.temporary() || who.fields()["profileIsChild"] != false { return false }
        let lang = self.ui.language();
        let title = lang.word(Key::LugeLaunchOfferTitle).replacen("{name}",name,1);
        let owner = self.departure();
        let finish = move |app: &Entry, remember| {
            app.ui.close();
            if owner != app.departure() || app.locked() || app.ui.client().check(&who).is_err() { return }
            if app.ui.saved().edit(|_,store| profile::answer_launch_offer(store,remember)).is_err() {
                return app.choose(RETRY);
            }
            app.enter_selected(false);
        };
        let choose = finish.clone();
        self.panel(json!({"title":title,"text":lang.word(Key::LugeLaunchOfferBody),
            "at":0,"lines":[{"label":lang.word(Key::LugeLaunchOfferAsk)},{"label":lang.word(Key::LugeLaunchOfferRemember)}]}),
            move |app,n| choose(app,n == 1),move |app| finish(app,false));
        true
    }

    pub(super) fn enter(&self, launch: bool) {
        if self.ui.saved().store.borrow().protected() { return self.choose(""); }
        self.enter_selected(launch);
    }

    fn enter_selected(&self, launch: bool) {
        let Ok(who) = self.ui.session() else { return self.choose("") };
        if text(who.fields(), "profileId").is_empty() { return self.choose(""); }
        let stored = self.ui.saved().edit(|reg, store| {
            child::note_current_profile(reg, store)?;
            if launch { profile::clear_backgrounded(store); }
            Ok::<_, account::Error>(())
        });
        if stored.is_err() { return self.choose(RETRY); }
        let step = self.advance();
        {
            let mut s = self.state.borrow_mut();
            s.approval = None;
            s.may_return = false;
            s.returning = None;
            s.people.clear();
            s.chooser = None;
        }
        let account = self.account_lifetime();
        self.ui.load_resolution(&who);
        self.draw(json!({"kind":"none"}));
        self.ui.phones_for();
        self.ui.bar();
        let app = self.clone();
        self.ui.spawn(async move {
            let watching = || app.step() == step && app.state.borrow().front["kind"] == "none"
                && app.ui.client().check(&who).is_ok();
            if !watching() { return; }
            app.ui.home().await;
            if who.fields()["profileIsChild"].is_boolean() { return; }
            let Some(account) = account else { return };
            while watching() {
                if !app.ui.at("rails", "home") {
                    app.ui.home_response().wait().await;
                    continue;
                }
                let visit = app.ui.visit();
                let Ok(Value::Array(list)) = app.ui.client().guarded(&who, "profiles", json!({}), &watching).await
                    else { return };
                if !watching() { return; }
                let Ok(expected) = app.ui.client().snapshot(&who) else { return };
                if !app.account_lifetime().is_some_and(|live| live.ptr_eq(&account)) { return; }
                let Some(child) = profile::reported_child(&list, text(&expected, "profileId")) else { return };
                // A late promotion would invalidate the title or settings
                // already in use. Ask afresh on Home. Restrictions apply now.
                if !child && app.ui.visit() != visit { continue; }
                app.ui.saved().edit(|reg, store| reg.remember_profiles(store, &account, &list));
                if child {
                    // Already restricted. Retire approvals, leaving the
                    // in-flight library, search and preference reads intact.
                    if observe_profiles(&app.ui, &who, &account, &list).is_some() {
                        app.restrict_viewer();
                    }
                    return;
                }
                let learned = app.ui.saved().edit(|reg, store| {
                    reg.learn_profile_kind(store, &expected, &list, app.ui.now())
                });
                if learned != Ok(true) { return; }
                // The restricted grant has ended. Rebuild Home and read
                // the confirmed viewer's settings before showing stills.
                let Ok(current) = app.ui.session() else { return };
                app.ui.complete_resolution(&current);
                app.ui.phones_for();
                app.ui.bar();
                app.ui.again();
                return;
            }
        });
    }

    pub(super) fn visibility(&self, visible: bool, now: u64, free: bool) {
        if !visible {
            if self.moving() || self.move_pending() {
                self.reset();
                self.wait("Loading profiles");
                self.state.borrow_mut().refresh_family = true;
            }
            let mut s = self.state.borrow_mut();
            s.network_epoch += 1;
            if s.escape.take().is_some() {
                s.refresh_family = true;
            }
            if s.network_question.is_some() || s.network_permit.is_some() {
                s.network_question = None;
                s.network_permit = None;
                s.providers.clear();
            }
        }
        let flow = {
            let s = self.state.borrow();
            s.front["kind"] != "none" || s.pad.active() || self.approved() || s.recovery.is_some()
        };
        let due = self.ui.saved().edit(|_, store| {
            let force = flow && profile::requires_selection(store, now, false);
            self.state.borrow_mut().visibility.update(store, visible, free || force, now)
        });
        let refresh = visible && std::mem::take(&mut self.state.borrow_mut().refresh_family);
        if !due && !refresh { return; }
        let choose = self.ui.saved().active().is_some_and(|v| flow || !text(&v,"profileId").is_empty());
        if !flow && !choose { return }
        // A required chooser replaces the browsing visit too. Retire its
        // panel and pending callbacks before loading the next viewer.
        self.reset();
        if flow { self.wait("Loading profiles"); }
        if choose { self.choose(""); } else { self.begin(""); }
    }

    pub(crate) fn expired(&self, server: &str, user: &str) {
        if self.ui.saved().edit(|r,s| r.visible_expiry(s, server, user)) != Ok(true) { return; }
        self.ui.drop_play();
        self.reset();
        if self.expired_child() { return self.family_expiry(); }
        self.sign_in(server, false, "You were signed out. Sign in again to continue.");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::client::fixture::{as_loan, viewer, Fixture};
    use std::rc::Rc;

    // A guest is refused twice over: as the saved viewer, and as a loan picking a profile.
    #[test]
    fn a_guest_never_gets_the_launch_offer() {
        for guest in [false, true] {
            let f = Fixture::writable(if guest { as_loan(viewer()) } else { viewer() });
            profile::arm_launch_offer(&mut f.saved.store.borrow_mut());
            let app = Entry::new(crate::runtime::ui::Ui::fixture(&f));
            assert_eq!(app.offer_launch("Viewer"), !guest);
            assert!(profile::launch_offer_pending(&f.saved.store.borrow()));
        }
        for guest in [false, true] {
            let f = Fixture::writable(viewer());
            profile::arm_launch_offer(&mut f.saved.store.borrow_mut());
            let app = Entry::new(crate::runtime::ui::Ui::fixture(&f));
            let who = if guest {
                app.ui.client().loan(as_loan(viewer()), Rc::new(|| {})).unwrap()
            } else { app.ui.session().unwrap() };
            let picked = json!({"id":"one","name":"Viewer","isChild":false,"hasPin":false});
            app.open_profile(&who, &picked, None);
            assert_eq!(app.ui.panel_is("Open Viewer automatically?"), !guest);
            assert!(profile::launch_offer_pending(&f.saved.store.borrow()));
        }
    }
}
