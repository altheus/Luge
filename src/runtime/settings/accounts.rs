use super::*;

/// Do not capture a grant in a button. Recheck both opaque registry IDs
/// before removing an inactive account, even after the confirmation.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct Account {
    server: String,
    url: String,
    slot: String,
    user: String,
    name: String,
    household: String,
    current: bool,
    login: Option<LoginMarker>,
}

impl Account {
    fn new(app: &Entry, server: &Value, account: &Value, active: &Value) -> Self {
        Self {
            server: text(&server["id"]).into(),
            url: text(&server["url"]).into(),
            slot: text(&account["id"]).into(),
            user: text(&account["userId"]).into(),
            name: text(&account["username"]).into(),
            household: text(&server["name"]).into(),
            login: app.saved_login(server, account),
            current: server["id"] == active["id"] && account["id"] == server["activeAccountId"],
        }
    }
}

impl Editor {
    pub(super) fn current_account(&self) -> Option<Account> {
        let active = self.ui.saved().selected().ok()??;
        let account = list(&active["accounts"]).iter().find(|row| row["id"] == active["activeAccountId"])?;
        Some(Account::new(self.host.entry(), &active, account, &active))
    }

    pub(super) fn accounts(&self, s: &mut State) -> Vec<Group> {
        if self.host.entry().family_limited() {
            return vec![Group::new("",vec![Row::note(self.ui.language().word(crate::localize::Key::LugeSwitchAdult))])];
        }
        let saved = self.ui.saved();
        let active = saved.selected().ok().flatten().unwrap_or_default();
        let servers = saved.edit(|registry, store| registry.all(store)).unwrap_or_default();
        let mut groups = vec![];
        let mut n = 0;
        for server in servers {
            let name = text(&server["name"]);
            let mut rows = vec![];
            if server["id"] == active["id"] && name != self.who.server() {
                rows.push(Row::fixed("Address", self.who.server()));
            }
            if list(&server["accounts"]).is_empty() { rows.push(Row::fixed("No accounts signed in", "")); }
            for row in list(&server["accounts"]) {
                let one = Account::new(self.host.entry(), &server, row, &active);
                let name = if one.name.is_empty() { "Account" } else { &one.name };
                let suffix = if one.current { " (current)" } else if row["session"].is_object() { "" }
                    else { " (sign in again)" };
                rows.push(Row::value(&format!("account-{n}"), &format!("{name}{suffix}"), "Sign Out", Action::SignOut(one)));
                n += 1;
            }
            groups.push(Group::new(name, rows));
        }
        groups.push(Group::new("", vec![
            Row::value("change-account", "Change Account", "", Action::Navigate("changeAccount")),
            Row::value("change-server", "Manage Servers", "", Action::Navigate("changeServer")),
        ]));
        if devices::allowed(&self.who, s) {
            groups.push(devices::group());
        }
        if s.adult && self.who.fields()["profileIsChild"] == false {
            let mut rows = vec![];
            if child::pin_set(&saved.store.borrow()) {
                rows.push(Row::value("child-pin", "Change PIN", "On", Action::Pin("change")));
                rows.push(Row::value("child-pin-remove", "Remove PIN", "", Action::Pin("remove")));
            } else { rows.push(Row::value("child-pin", "PIN for Leaving", "Off", Action::Pin("set"))); }
            groups.push(Group::new("Children's Profiles", rows));
        }
        groups.push(Group::new("Phone Remote", self.phone_rows(s)));
        groups
    }

    pub(super) fn pin(&self, mode: &str) {
        let weak = Rc::downgrade(&self.settings);
        let (epoch, visit) = (self.epoch, self.visit);
        let current = move || {
            let e = weak.upgrade()?.editor()?;
            let allowed = e.epoch == epoch && e.visit == visit && e.who.fields()["profileIsChild"] == false
                && e.state.borrow().adult;
            allowed.then_some(e)
        };
        if current().is_none() { return }
        let guard = current.clone();
        self.host.entry().edit_child_pin_guarded(mode, Rc::new(move || guard().is_some()), Rc::new(move |_| {
            if let Some(editor) = current() { editor.draw(); }
        }));
    }

    // A child report invalidates the old editor and any prior permission.
    // Keep only the question. Confirming it still goes through authorize_removal.
    pub(super) fn pending_sign_out(&self) -> Option<Account> {
        let owner = self.host.entry().departure();
        let account = {
            let state = self.state.borrow();
            let [Action::Close, Action::Remove(account, from)] = state.over.as_ref()?.actions.as_slice()
                else { return None };
            if *from != owner || account.login.is_none() { return None }
            account.clone()
        };
        if !account.current { return Some(account) }
        // Saving the child flag can also fill in a missing display name.
        self.current_account().filter(|current| current.login == account.login)
    }

    pub(super) fn sign_out(&self, account: Account) {
        let name = if account.name.is_empty() { "this account" } else { &account.name };
        let title = format!("Sign out of {name}?");
        let words = format!("This TV will forget the account and its saved profile settings. Your profiles and viewing history will remain on {}.", account.household);
        self.ask(&title, &words, "Sign out", Action::Remove(account, self.host.entry().departure()));
    }

    pub(super) fn remove(&self, account: Account, owner: Departure) {
        let entry = self.host.entry();
        if owner != entry.departure() || account.login.is_none() { return self.draw(); }
        let Some(current) = self.current_account() else { return self.draw() };
        if account.current {
            if current == account { entry.queue_sign_out(owner); }
            return self.draw()
        }
        self.draw();
        let editor = self.clone();
        entry.authorize_removal(move |_| {
            if editor.visible() { editor.remove_inactive(account); }
        });
    }

    fn remove_inactive(&self, account: Account) {
        let saved = self.ui.saved();
        let active = saved.selected().ok().flatten().unwrap_or_default();
        let servers = saved.edit(|registry, store| registry.all(store)).unwrap_or_default();
        let present = servers.iter().any(|server| list(&server["accounts"]).iter()
            .any(|row| Account::new(self.host.entry(), server, row, &active) == account));
        if !present || !self.visible() { return self.draw() }
        let removed = match saved.edit(|r,s| r.removal_target(s, &account.server, &account.url, &account.slot, &account.user)) {
            Ok(true) => saved.saved(&account.url, &account.user)
                .is_some_and(|grant| self.host.entry().end_sign_in(&grant).is_ok()),
            // Expiry retired the grant and chooser. Only the exact account scope is known.
            Ok(false) => saved.edit(|r,s| r.remove_account(s, &account.url, Some(&account.user))).is_ok()
                && saved.removed(&account.url, &account.user).is_ok(),
            Err(_) => false,
        };
        if !removed { self.ui.notice("Couldn't sign out. Try again."); }
        self.draw();
    }

    fn phone_rows(&self, s: &mut State) -> Vec<Row> {
        let previous = std::mem::take(&mut s.phone_keys);
        let security = self.host.phone_security();
        if !s.adult || !matches!(security, "plain" | "sealed" | "damaged") {
            return vec![Row::note("An adult can manage phone access here.")]
        }
        let reset = Row::value("phone-reset", "Reset Pairing Code", "", Action::Confirm(
            "Reset Pairing Code?", "All phones will disconnect. To reconnect, each phone must scan the new code and get your approval.",
            "Reset Code", Box::new(Action::ConfigurePhone("rotate"))));
        if security == "damaged" {
            return vec![reset, Row::note("Phone connections are blocked because the saved code couldn't be read.")]
        }
        let sealed = security == "sealed";
        let confirm = if sealed {
            Action::Confirm("Turn Off Encryption?", "All phones will disconnect. After you allow a phone again, its controls and playback details will travel over this network without encryption.",
                "Turn Off", Box::new(Action::ConfigurePhone("disable")))
        } else {
            Action::Confirm("Encrypt Phone Connections?", "All phones will disconnect. To reconnect, scan a code with a compatible Silo app and allow the phone again.",
                "Turn On", Box::new(Action::ConfigurePhone("enable")))
        };
        let mut rows = vec![Row::toggle("phone-encryption", "Encrypt Phone Connections", sealed, confirm)];
        let phones = self.host.allowed_phones();
        if sealed {
            rows.push(Row::value("phone-connect", "Connect a Phone", "Show QR Code", Action::PhoneCode));
            rows.push(reset);
            for (_, name) in phones { rows.push(Row::fixed(&name, "Allowed")); }
        } else {
            if phones.is_empty() {
                rows.push(Row::note("Open Silo on a phone on this network and choose this TV. You'll be asked to allow the phone the first time."));
            }
            for (id, name) in phones {
                let key = previous.get(&id).cloned().unwrap_or_else(|| {
                    self.next_phone.set(self.next_phone.get() + 1);
                    format!("phone-{}", self.next_phone.get())
                });
                s.phone_keys.insert(id.clone(), key.clone());
                rows.push(Row::value(&key, &name, "Forget", Action::ForgetPhone(id)));
            }
        }
        rows
    }

    pub(super) fn forget_phone(&self, id: &str) {
        if !self.state.borrow().adult || self.host.phone_security() != "plain" { return self.draw() }
        if !self.host.forget_phone(id) {
            return self.ui.notice("Couldn't forget this phone. It still has access. Try again.")
        }
        self.state.borrow_mut().phone_keys.remove(id);
        self.draw();
        self.ui.notice("Phone forgotten.");
    }

    pub(super) fn configure(&self, mode: &str) {
        if !self.state.borrow().adult || !matches!((mode, self.host.phone_security()),
            ("enable", "plain") | ("rotate", "sealed" | "damaged") | ("disable", "sealed")) {
            return self.draw()
        }
        let words = if !self.host.phone_encryption(mode) { "Couldn't save the change. Phone access is unchanged." }
            else if mode == "disable" { "Phone encryption is off." }
            else { "Choose Connect a Phone to scan the new code." };
        self.ui.notice(words);
        self.draw();
    }

    pub(super) fn phone_code(&self) {
        if !self.state.borrow().adult || self.host.phone_security() != "sealed" { return self.draw() }
        let qr = self.host.phone_code();
        if qr.is_empty() { return self.ui.notice("Can't show a code yet. Check the TV's network and try again.") }
        let mut sheet = Sheet::new(json!({"kind":"code","title":"Connect a Phone","wide":true,"qr":qr,
            "text":"Scan this code in Silo on a phone connected to this network. Then allow the phone on this TV.",
            "note":"Keep the code private. Reset it if someone else has seen it.","address":"","at":0,
            "buttons":[{"label":"Done","danger":false}]}), vec![Action::Close]);
        sheet.phone = true;
        self.over(sheet);
        let revision = self.sheet_revision.get();
        self.spawn(move |e| async move {
            e.ui.delay(120_000).await;
            if e.visible() && e.sheet_revision.get() == revision && e.state.borrow().over.as_ref().is_some_and(|o| o.phone) {
                e.state.borrow_mut().over = None;
                e.draw();
            }
        });
    }
}
