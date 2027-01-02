use super::*;
pub(super) mod gate;

// Do not retain grants in a panel. A fresh installation can reuse both
// registry ids and every visible field, even on an inactive server.
#[derive(Clone, PartialEq, Eq)]
struct Server {
    id: String,
    url: String,
    accounts: Vec<LoginMarker>,
}

impl Server {
    fn capture(app: &Entry, row: &Value) -> Option<Self> {
        Some(Self {
            id: text(row, "id").into(),
            url: text(row, "url").into(),
            accounts: rows(&row["accounts"]).iter()
                .map(|a| app.saved_login(row, a)).collect::<Option<_>>()?,
        })
    }

    fn current(&self, app: &Entry) -> bool {
        app.ui.saved().edit(|r,s| r.all(s)).ok().and_then(|all| {
            let row = all.iter().find(|r| r["id"] == self.id)?;
            Self::capture(app, row)
        }).as_ref() == Some(self)
    }
}

#[derive(Clone)]
enum Pick {
    Heading,
    Account(String, String, String, LoginMarker),
    Add(Server),
    Protected(Server, Value),
    Rename,
    Server,
    Remove,
}

impl Entry {
    fn count(&self) -> usize {
        self.ui.saved().edit(|r,s| r.saved_accounts(s)).unwrap_or_default()
    }

    fn from_here(&self) -> bool {
        let departing = self.needs_pin();
        let row = self.ui.saved().selected().ok().flatten().unwrap_or_default();
        let mut s = self.state.borrow_mut();
        if row["session"].is_object() {
            s.restricted_origin = Some(row["session"]["profileIsChild"] != false || row["session"]["temporary"] == true);
        }
        if s.front["kind"] == "none" && !text(&row["session"],"profileId").is_empty() {
            s.may_return = true;
        }
        // Keep the expired selector as well. Back can return to the original
        // locked household even if the new destination has never signed in.
        if s.returning.is_none() && (row.get("session").is_some() || departing) {
            if let (Some(server), Some(account)) = (row["id"].as_str(), row["activeAccountId"].as_str()) {
                s.returning = Some((server.into(), account.into()));
            }
        }
        drop(s);
        departing && self.approved()
    }

    pub(super) fn change_account(&self) {
        self.leave("change account", |app| app.accounts(false));
    }

    pub(super) fn change_server(&self) {
        if self.moving() { return; }
        if self.family_limited() { return; }
        self.leave("change server", |app| {
            let Ok(all) = app.ui.saved().edit(|r,s| r.all(s)) else { return app.ui.notice(RETRY) };
            if all.len() == 1 && rows(&all[0]["accounts"]).is_empty() {
                app.ask_server(text(&all[0],"url"), "", Some(text(&all[0],"id").into()));
            } else { app.accounts(false); }
        });
    }

    pub(super) fn accounts(&self, root: bool) {
        if self.family_limited() {
            if self.expired_child() { return self.family_expiry(); }
            return self.choose("");
        }
        if self.locked() { return self.leave("change account", move |app| app.accounts(root)); }
        self.account_menu(root,&[]);
        // A server change from recovery must not start another household request.
        if self.state.borrow().front["kind"] != "code" { self.find_adults(root); }
    }

    pub(super) fn account_menu(&self, root: bool, adults: &[Value]) {
        self.account_menu_at(root,adults,false);
    }

    fn can_rename_server(&self) -> bool {
        !self.family_limited() && !self.locked() && self.ui.session().is_ok_and(|who|
            !who.temporary() && who.fields()["profileIsChild"] == false)
    }

    fn account_menu_at(&self, root: bool, adults: &[Value], renamed: bool) {
        let Ok(mut all) = self.ui.saved().edit(|r,s| r.all(s)) else { return self.ui.notice(RETRY) };
        if all.is_empty() { return self.ask_server("", "", None); }
        let active = self.destination();
        let code = self.state.borrow().front["kind"] == "code";
        if root || code { self.advance(); }
        if root { self.wait(""); }
        all.sort_by_key(|row| !active.as_ref().is_some_and(|d| row["id"] == d.server));
        let mut lines = Vec::new();
        let mut picks = Vec::new();
        let mut at = 0;
        for server in &all {
            let id = text(server, "id");
            let url = text(server, "url");
            let label = if all.iter().filter(|r| r["name"] == server["name"]).count() > 1 {
                url.strip_prefix("https://").or_else(|| url.strip_prefix("http://")).unwrap_or(url)
            } else { text(server, "name") };
            lines.push(json!({"label":label,"heading":true}));
            picks.push(Pick::Heading);
            let mut list: Vec<_> = rows(&server["accounts"]).iter().collect();
            list.sort_by_key(|a| std::cmp::Reverse(a["lastUsedAt"].as_u64().unwrap_or_default()));
            for account in list {
                let current = active.as_ref().is_some_and(|d| d.server == id && d.account.as_ref() == account.get("id"));
                let value = if account.get("session").is_none() { "Sign in again" }
                    else if current { at = lines.len(); "Current" } else { "" };
                let name = account["username"].as_str().filter(|s| !s.is_empty()).unwrap_or("Account");
                lines.push(json!({"label":name,"value":value}));
                let Some(login) = self.saved_login(server, account) else { return self.ui.notice(RETRY) };
                picks.push(Pick::Account(id.into(), text(account,"id").into(), text(account,"userId").into(), login));
            }
            if self.family_limited() { continue; }
            lines.push(json!({"label":"Add an account","more":true}));
            let Some(target) = Server::capture(self, server) else { return self.ui.notice(RETRY) };
            picks.push(Pick::Add(target.clone()));
            if url.get(..8).is_some_and(|s| s.eq_ignore_ascii_case("https://")) {
                for adult in adults {
                    lines.push(json!({"label":format!("{} · PIN",self.ui.language().word(crate::localize::Key::CommonSignIn)),
                        "under":adult["name"],"more":true}));
                    picks.push(Pick::Protected(target.clone(),adult.clone()));
                }
            }
        }
        if !self.family_limited() {
        lines.extend([json!({"label":"","heading":true}),json!({"label":"Add server","more":true}),
            json!({"label":"Remove a server","more":true})]);
        picks.extend([Pick::Heading, Pick::Server, Pick::Remove]);
        if self.can_rename_server() {
            if renamed { at = lines.len(); }
            lines.push(json!({"label":self.ui.language().word(crate::localize::Key::LugeRenameSavedServer),"more":true}));
            picks.push(Pick::Rename);
        }
        }
        let owner = self.departure();
        self.panel(json!({"title":"Change account","text":"Choose an account, or add one.","at":at,"resetFocus":renamed,"lines":lines}),
            move |app,n| {
                if owner != app.departure() { return app.ui.close(); }
                let Some(pick) = picks.get(n).cloned() else { return };
                app.ui.close();
                app.leave("change account", move |app| app.choose_account(pick, root));
            }, move |app| {
                if root { return; }
                app.ui.close();
                // PIN-approved Change Server retired the recovery poll.
                if code { app.current_code(true); }
            });
    }

    fn choose_account(&self, pick: Pick, root: bool) {
        if self.family_limited() && (!self.allow_escape() || !matches!(pick,Pick::Account(..))) { return; }
        match pick {
            Pick::Account(server, account, user, login) => {
                let Ok(all) = self.ui.saved().edit(|r,s| r.all(s)) else { return self.ui.notice(RETRY) };
                let Some(row) = all.iter().find(|row| row["id"] == server) else { return };
                let Some(slot) = rows(&row["accounts"]).iter()
                    .find(|a| a["id"] == account && a["userId"] == user) else { return };
                // Expiry can still lead to sign-in. Never switch to a new login
                // installed in place of the displayed one.
                if slot.get("session").is_some() && self.saved_login(row, slot).as_ref() != Some(&login) { return; }
                self.use_account(&server, &account, &user, root);
            }
            Pick::Protected(server,adult) => self.adult_question(adult,server,root,""),
            Pick::Add(server) => {
                if !server.current(self) { return; }
                let approved = self.from_here();
                match self.ui.saved().edit(|r,s| r.activate(s, &server.id, self.ui.now())) {
                    Ok(Some(row)) => {
                        if approved { self.approve_destination(); }
                        self.sign_in(text(&row,"url"), false, "")
                    }
                    Ok(None) => self.accounts(root),
                    Err(_) => self.ui.notice(RETRY),
                }
            }
            Pick::Rename => self.choose_server_name(root,None),
            Pick::Server => { self.from_here(); self.ask_server("", "", None); }
            Pick::Remove => self.remove_servers(root),
            Pick::Heading => {}
        }
    }

    fn choose_server_name(&self, root: bool, focus: Option<&str>) {
        use crate::localize::Key;
        if !self.can_rename_server() { return self.accounts(root) }
        let Ok(all) = self.ui.saved().edit(|registry, store| registry.all(store)) else { return self.ui.notice(RETRY) };
        let lang = self.ui.language();
        let title = lang.word(Key::LugeRenameSavedServer);
        let mut targets = vec![];
        let mut lines = vec![];
        let mut at = 0;
        for row in &all {
            let Some(target) = Server::capture(self,row) else { continue };
            if focus == Some(target.id.as_str()) { at = lines.len(); }
            let name = text(row,"name");
            lines.push(json!({"label":name,"value":target.url,"more":true}));
            targets.push((target,name.to_owned()));
        }
        lines.push(json!({"label":lang.word(Key::CommonCancel)}));
        let owner = self.departure();
        self.panel(json!({"title":title,"at":at,"resetFocus":focus.is_some(),"lines":lines}), move |app,n| {
            if owner != app.departure() || !app.can_rename_server() { return app.ui.close() }
            app.ui.close();
            if let Some((server,name)) = targets.get(n) { app.rename_saved_server(server.clone(),name.clone(),root); }
            else { app.account_menu_at(root,&[],true); }
        },move |app| app.account_menu_at(root,&[],true));
    }

    fn rename_saved_server(&self, server: Server, name: String, root: bool) {
        use crate::localize::Key;
        if !self.can_rename_server() || !server.current(self) { return self.accounts(root) }
        let lang = self.ui.language();
        let title = lang.word(Key::LugeRenameSavedServer);
        let finish = lang.word(Key::CommonSave);
        let owner = self.departure();
        let front = self.state.borrow().front.clone();
        self.type_line(json!({"title":title,"text":title,"value":name,"label":finish}), move |app, answer| {
            if owner != app.departure() || !app.can_rename_server() || !server.current(app) { return }
            if let Some(next) = answer {
                let saved = app.ui.saved();
                if saved.edit(|registry, store| registry.rename_server(store,&server.id,&server.url,&name,&next)).is_err() {
                    app.ui.notice(lang.word(Key::CommonRetry));
                }
            }
            app.draw(front);
            app.choose_server_name(root,Some(&server.id));
        });
    }

    pub(super) fn use_account(&self, server: &str, account: &str, user: &str, root: bool) {
        if self.family_limited() && !self.allow_escape() { return; }
        self.ui.close();
        if !root && self.destination().is_some_and(|d| d.live && d.server == server && d.user.as_ref().and_then(Value::as_str) == Some(user)) {
            if self.state.borrow().front["kind"] == "code" { self.current_code(true); }
            return;
        }
        let mode = if self.from_here() { Selection::ChooseAfterPin } else { Selection::ChooseProfile };
        let result = self.ui.saved().edit(|reg, store| reg.activate_account(store, server, account, mode, self.ui.now()));
        match result {
            Ok(Some(row)) if row.get("session").is_some() => {
                self.forget_people();
                self.choose("");
            }
            Ok(Some(row)) => {
                if mode == Selection::ChooseAfterPin { self.approve_destination(); }
                self.sign_in(text(&row, "url"), false, "")
            }
            Ok(None) => self.accounts(root),
            Err(_) => { self.ui.notice(RETRY); self.accounts(root); }
        }
    }

    fn remove_servers(&self, root: bool) {
        let Ok(all) = self.ui.saved().edit(|r,s| r.all(s)) else { return self.ui.notice(RETRY) };
        let active = self.destination();
        let owner = self.departure();
        let mut choices = Vec::new();
        let mut lines = Vec::new();
        for row in &all {
            let Some(server) = Server::capture(self, row) else { return self.ui.notice(RETRY) };
            let here = active.as_ref().is_some_and(|d| d.server == server.id);
            lines.push(json!({"label":row["name"],"value":if here {"Active"} else {""}}));
            choices.push((server, text(row,"name").to_owned(), here));
        }
        self.panel(json!({"title":"Remove a server","text":"Its accounts are signed out on this TV.","lines":lines}),
            move |app,n| {
                let Some((server,name,here)) = choices.get(n) else { return };
                if owner != app.departure() || !server.current(app) { return app.ui.close(); }
                let label = if *here { "Sign out & remove" } else { "Remove" };
                let (next, expected, target, here) = (app.clone(), owner.clone(), server.clone(), *here);
                app.ui.ask(&format!("{label} {name}?"), &server.url, label, move || {
                    if next.family_limited() || expected != next.departure() || !target.current(&next) { return; }
                    let target = target.clone();
                    next.authorize_removal(move |app| {
                        if !target.current(app) { return; }
                        let saved = app.ui.saved();
                        let Ok(departed) = saved.edit(|r,s| r.remove_household(s, &target.id, &target.url))
                            else { return app.ui.notice(RETRY) };
                        for (user, _) in departed {
                            if saved.removed(&target.url, &user).is_err() { app.ui.notice(RETRY); }
                        }
                        app.clear_unused_pin();
                        if here { app.forget_people(); }
                        app.accounts(root || here);
                    });
                }, "Cancel", true);
            }, move |app| app.accounts(root));
    }

    pub(super) fn back(&self) {
        if self.moving() {
            if self.state.borrow().front["kind"] == "code" && self.move_current() {
                return self.ask_server(&self.replacement().unwrap_or_default(),"",None);
            }
            return self.choose("");
        }
        if self.management_back() { return; }
        let returning = self.state.borrow().returning.clone();
        if returning.is_none() && self.ui.saved().active().is_none() && self.count() > 0 && self.locked() {
            return self.leave("change account", Self::back);
        }
        self.advance();
        {
            let mut s = self.state.borrow_mut();
            s.recovery = None;
            s.corrected = None;
            s.returning = None;
        }
        if let Some((server, account)) = returning {
            let result = self.ui.saved().edit(|r,s| r.activate_account(s, &server, &account, Selection::Restore, self.ui.now()));
            let Ok(Some(row)) = result else { return self.restart() };
            if row.get("session").is_none() {
                self.state.borrow_mut().approval = None;
                return self.sign_in(text(&row, "url"), true, "");
            }
        }
        match self.ui.saved().active() {
            Some(session) if !text(&session,"profileId").is_empty() && self.state.borrow().may_return => self.enter(false),
            Some(_) => self.choose(""),
            None if self.count() > 0 => self.accounts(true),
            None => self.ask_server("", "", None),
        }
    }

    fn clear_unused_pin(&self) {
        if self.ui.saved().edit(child::clear_pin_without_accounts).is_err() {
            self.ui.notice("Signed out. The children's PIN could not be cleared.");
        }
    }

    pub(crate) fn end_sign_in(&self, gone: &Value) -> Result<()> {
        let server = gone["serverUrl"].as_str().ok_or(Error::Changed)?;
        let user = gone["userId"].as_str().ok_or(Error::Changed)?;
        if server.is_empty() || user.is_empty() || self.ui.saved().saved(server, user).as_ref() != Some(gone) {
            return Err(Error::Changed);
        }
        self.ui.saved().edit(|r,s| r.remove_account(s, server, Some(user))).map_err(|_| Error::Plain(RETRY))?;
        self.discard_stale_removal();
        let (ui, grant) = (self.ui.clone(), gone.clone());
        self.ui.spawn(async move {
            if ui.client().logout(&grant, true).await.is_err() && ui.saved().store.borrow().protected() {
                ui.notice("Signed out here. Revoke this TV’s session in Silo to finish signing out.");
            }
        });
        self.clear_unused_pin();
        self.ui.saved().removed(server, user)
    }

    pub(super) fn leave_account(&self) {
        let Some(gone) = self.ui.saved().active() else { return };
        if self.end_sign_in(&gone).is_err() {
            self.ui.notice(RETRY);
            if self.ui.saved().active().is_some() { return; }
        }
        if self.ui.saved().edit(|_,s| child::release_child(s)).is_err() {
            self.ui.notice("Signed out. The children's PIN could not be cleared.");
        }
        self.reset();
        if self.count() > 0 { self.accounts(true); } else { self.begin(""); }
    }

    pub(crate) fn queue_sign_out(&self, owner: Departure) {
        self.state.borrow_mut().pending_sign_out = Some(owner);
        self.ui.action("leaveAccount", vec![]);
    }

    pub(super) fn finish_sign_out(&self) {
        let owner = self.state.borrow_mut().pending_sign_out.take();
        if owner == Some(self.departure()) { self.authorize_removal(Self::leave_account); }
    }

    pub(super) fn sign_out(&self) {
        if self.family_limited() { return; }
        self.leave("sign out", |app| {
            let (next, owner) = (app.clone(), app.departure());
            app.ui.ask("Sign out?", "You will need to sign in again to watch on this TV.", "Sign Out", move || {
                if !next.family_limited() && owner == next.departure() { next.authorize_removal(Self::leave_account); }
            }, "Stay Signed In", true);
        });
    }
}
