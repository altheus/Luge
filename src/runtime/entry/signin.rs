mod network;
use super::*;
use crate::localize::Key as LabelKey;

// Server selection and account authentication precede the new viewer.
// Resolve controls on the device and leave all input and notices intact.
fn entry_label(key: LabelKey, english: &'static str) -> &'static str {
    crate::localize::device().caption(key, english)
}

fn password_label(name: &str) -> String {
    let lang = crate::localize::device();
    if lang.tag() == "en" { format!("Password for {name}") }
    else { format!("{} · {name}", lang.word(LabelKey::SignInPassword)) }
}


pub(super) fn address(typed: &str) -> String {
    let v = typed.trim().trim_end_matches('/');
    let lower = v.to_ascii_lowercase();
    if v.is_empty() || lower.starts_with("https://") || lower.starts_with("http://") {
        v.into()
    } else { format!("https://{v}") }
}

#[derive(Clone)]
pub(super) struct Login {
    step: Step,
    destination: Destination,
    recovery: Option<Rc<child::Owner>>,
    approved: bool,
    replacement: Option<String>,
}

impl Login {
    pub(super) fn capture(app: &Entry) -> Option<Self> {
        let s = app.state.borrow();
        Some(Self { step: app.step(), destination: app.destination()?, replacement: app.replacement(),
            recovery: s.recovery.clone(), approved: app.approved() })
    }

    fn url(&self) -> &str { self.replacement.as_deref().unwrap_or(&self.destination.url) }

    pub(super) fn current(&self, app: &Entry) -> bool {
        if self.replacement != app.replacement() || (self.replacement.is_some() && !app.move_current()) { return false; }
        if self.step != app.step() || app.destination().as_ref() != Some(&self.destination) { return false; }
        let s = app.state.borrow();
        if self.approved != app.approved() { return false; }
        match (&self.recovery, &s.recovery) {
            (None, None) => true,
            (Some(owner), Some(now)) => Rc::ptr_eq(owner, now) && app.owner().as_ref() == Some(owner.as_ref()),
            _ => false,
        }
    }

    fn cancel(&self, app: &Entry) {
        if self.step == app.step() {
            if self.recovery.is_some() {
                app.ui.notice("The PIN is unchanged. Sign in with the original account.");
            }
            app.restart();
        }
    }
}

impl Entry {
    #[cfg(any(test, feature = "tv"))]
    pub(crate) fn after_setup(&self, history: profile::SetupVisibility) {
        self.begin_after("", history.longest);
        // Launch may clear an older persisted timer. Restore the current
        // absence only afterwards, using the original hide time.
        if !self.awaiting_storage() {
            self.ui.saved().edit(|_, store| self.state.borrow_mut().visibility.restore(store, history));
        }
    }

    pub(super) fn begin(&self, notice: &str) { self.begin_after(notice, 0); }

    fn begin_after(&self, notice: &str, elapsed: u64) {
        if self.awaiting_storage() { return }
        use profile::Destination::*;
        let result = self.ui.saved().edit(|registry, store| {
            registry.migrate_sign_ins(store)?;
            registry.at_launch_after(store, self.ui.now(), !notice.is_empty(), elapsed)
        });
        match result {
            Ok(Server) => self.ask_server("", "", None),
            Ok(Accounts) => self.accounts(true),
            Ok(SignIn) if self.expired_child() => self.family_expiry(),
            Ok(SignIn) => {
                if let Some(dest) = self.destination() { self.sign_in(&dest.url, false, notice); }
            }
            Ok(Profiles) => self.choose(""),
            Ok(Home) => self.enter(true),
            Err(_) => self.ui.notice(RETRY),
        }
    }

    pub(super) fn ask_server(&self, value: &str, error: &str, corrected: Option<String>) {
        self.advance();
        if error.is_empty() { self.state.borrow_mut().corrected = corrected; }
        self.draw(json!({"kind":"server","prompt":"server","title":"Choose your server",
            "text":"Enter the address of your Silo server.","value":value,"error":error}));
    }

    pub(super) fn server(&self, typed: &str) {
        if self.moving() { return self.move_address(typed); }
        if self.family_limited() { return self.restart(); }
        let url = address(typed);
        if url.is_empty() { return self.ask_server("", "", None); }
        let Ok(root) = client::root(&url) else {
            return self.ask_server("", "Enter the Silo server address without account details or a query.", None);
        };
        if Self::unusable_port(typed) {
            return self.ask_server(typed,crate::localize::device().word(crate::localize::Key::LugeSetupInvalidPort),None);
        }
        if root.starts_with("http://") {
            return self.confirm_cleartext(typed,&url);
        }
        self.probe_server(typed,&url);
    }

    pub(super) fn probe_server(&self, typed: &str, url: &str) {
        let step = self.advance();
        self.wait("Checking the server…");
        let (app, raw) = (self.clone(), typed.to_owned());
        let target = self.destination();
        // Completion of either branch retires this step. The address probe
        // is advisory and must never hold up a Silo connection indefinitely.
        let (timer, fallback) = (app.clone(), url.to_owned());
        let original = target.clone();
        self.ui.spawn(async move {
            timer.ui.delay(3000).await;
            if step == timer.step() && original == timer.destination() { timer.accept_server(&fallback); }
        });
        let url = url.to_owned();
        self.ui.spawn(async move {
            if step != app.step() || target != app.destination() { return; }
            let jellyfin = app.ui.client().public(&url, "checkAddress", json!({})).await;
            if step != app.step() || target != app.destination() { return; }
            if jellyfin == Ok(Value::Bool(true)) {
                app.ask_server(&raw, "That address is for Jellyfin. Enter the address you use to open Silo.", None);
            } else { app.accept_server(&url); }
        });
    }

    fn accept_server(&self, url: &str) {
        if self.family_limited() { return self.restart(); }
        // The probe and its timeout race. Retire both before opening a PIN
        // prompt so a late reply cannot confirm or replace that prompt.
        if self.locked() {
            self.advance();
            let url = url.to_owned();
            let back = url.clone();
            return self.leave_or("change server", move |app| app.accept_server(&url),
                move |app| app.ask_server(&back, "", None));
        }
        let approved = self.approved();
        let corrected = self.state.borrow_mut().corrected.take();
        let result = self.ui.saved().edit(|reg, store| {
            let fresh_tv = reg.all(store)?.is_empty();
            let row = reg.upsert(store, url, None, self.ui.now())?;
            if fresh_tv { profile::arm_launch_offer(store); }
            if let Some(id) = corrected {
                if row["id"] != id && reg.all(store)?.iter().any(|r| r["id"] == id && rows(&r["accounts"]).is_empty()) {
                    reg.remove(store, &id)?;
                }
            }
            Ok::<_, account::Error>(row)
        });
        match result {
            Err(_) => self.ask_server(url, RETRY, None),
            Ok(row) if row.get("session").is_some() => {
                self.forget_people();
                self.choose("");
            }
            Ok(row) => {
                if approved { self.approve_destination(); }
                self.sign_in(text(&row, "url"), false, "")
            }
        }
    }

    pub(super) fn current_code(&self, fresh: bool) {
        match self.destination() {
            Some(dest) => self.sign_in(&dest.url, fresh, ""),
            None => self.ask_server("", "", None),
        }
    }

    pub(super) fn sign_in(&self, url: &str, fresh: bool, notice: &str) {
        self.advance();
        let Some(login) = Login::capture(self) else { return self.ask_server("", "", None) };
        if !login.current(self) || url.trim_end_matches('/') != login.destination.url.trim_end_matches('/') {
            return login.cancel(self);
        }
        let words = if notice.is_empty() {
            "Scan with your phone. You can also visit the address below and type the sign-in code."
        } else { notice };
        self.state.borrow_mut().code_destination = Some(login.destination.clone());
        self.draw(json!({"kind":"code","same_account":self.moving() || self.family_limited(),"prompt":"create","scan":notice.is_empty(),
            "title":"Use another device","text":words,"status":"Creating sign-in code…"}));
        if !self.moving() && fresh { let _ = self.ui.client().clear_pairing(url); }
        if !self.moving() && login.recovery.is_none() && !self.family_limited() {
            for op in ["needsSetup", "invites"] {
                let (app, attempt) = (self.clone(), login.clone());
                self.ui.spawn(async move {
                    if !attempt.current(&app) { return; }
                    let url = &attempt.destination.url;
                    let result = app.ui.client().public(url, op, json!({})).await;
                    if op == "invites" {
                        let (reader, login) = (app.clone(),attempt.clone());
                        app.ui.spawn(async move { reader.discover(&login).await; });
                    }
                    let Ok(flag) = result else { return };
                    if !attempt.current(&app) { return; }
                    if op == "invites" {
                        let mut s = app.state.borrow_mut();
                        if flag == true { s.invites.insert(url.clone()); } else { s.invites.remove(url); }
                    } else if flag == true {
                        let _ = app.ui.client().clear_pairing(url);
                        app.advance();
                        app.dismiss_pad(false, true);
                        app.ui.close();
                        app.new_account(url, true);
                    }
                });
            }
        }
        let app = self.clone();
        self.ui.spawn(async move { app.pair(login).await; });
    }

    fn say(&self, patch: Value) {
        let mut page = self.state.borrow().front.clone();
        if page["kind"] != "code" { return; }
        if let Some(fields) = patch.as_object() {
            for (key, value) in fields { page[key.as_str()] = value.clone(); }
        }
        self.draw(page);
    }

    async fn pair(&self, login: Login) {
        let url = login.url();
        if !login.current(self) { return; }
        let isolated = login.replacement.is_some() || account::network_disabled(&self.ui.saved().store.borrow());
        let answer = if isolated { self.ui.client().fresh_pair(url).await } else { self.ui.client().pair(url).await };
        if !login.current(self) { return login.cancel(self); }
        let mut pending = match answer {
            Ok(data) => data,
            Err(error) => {
                return self.say(json!({"prompt":"failed","status":"Could not create code",
                    "error":error.text("Request another sign-in code.")}));
            }
        };
        self.say(json!({"prompt":"approval","status":"Waiting for approval…","code":text(&pending,"code"),
            "url":text(&pending,"url"),"qr":self.ui.qr(text(&pending,"qr"))}));
        let mut delay = interval(&pending);
        loop {
            self.ui.delay(delay.saturating_mul(1000)).await;
            if !login.current(self) { return login.cancel(self); }
            let result = if isolated { self.ui.client().fresh_poll(url,text(&pending,"saved")).await }
                else { self.ui.client().poll(url, text(&pending,"saved")).await };
            if let Ok(reply) = &result {
                if reply["status"] == "approved" {
                    if let Err(error) = self.accept_login(&login, &reply["session"],true) {
                        if login.current(self) { self.say(json!({"error":error.text("Couldn't sign in.")})); }
                    }
                    return;
                }
            }
            if !login.current(self) { return login.cancel(self); }
            match result {
                Ok(data) if data["status"] == "pending" => {
                    let failed = !text(&self.state.borrow().front, "error").is_empty();
                    if failed { self.say(json!({"error":""})); }
                    pending = data;
                    delay = interval(&pending);
                }
                Ok(data) => {
                    let denied = data["status"] == "denied";
                    self.say(json!({"code":"","url":"","qr":[],
                        "prompt":if denied {"denied"} else {"expired"},
                        "status":if denied {"Sign-in denied"} else {"Code expired"},
                        "error":if denied {"The other device declined this request."} else {"Request a new code to sign in."}}));
                    return;
                }
                Err(error) => {
                    self.say(json!({"error":error.text("Waiting for sign-in confirmation.")}));
                    let retry = match error { Error::Api { retry: Some(s), .. } => s as u64, _ => 0 };
                    delay = interval(&pending).max(5).max(retry);
                }
            }
        }
    }

    fn discard(&self, grant: &Value) {
        let release = self.ui.saved().edit(|reg, store| reg.should_discard_login(store, grant));
        if release != Ok(true) { return; }
        let (ui, data) = (self.ui.clone(), grant.clone());
        self.ui.spawn(async move {
            // A second reply might have been installed before this job ran.
            if ui.saved().edit(|r, s| r.should_discard_login(s, &data)) == Ok(true) {
                let _ = ui.client().logout(&data, false).await;
            }
        });
    }

    pub(super) fn signed_in(&self, login: &Login, grant: &Value) -> Result<()> {
        self.accept_login(login,grant,false)
    }

    fn accept_login(&self, login: &Login, grant: &Value, credentials: bool) -> Result<()> {
        if self.awaiting_storage() { return Err(Error::Changed) }
        if !matches!(grant.get("temporary"), None | Some(Value::Null) | Some(Value::Bool(false))) {
            return Err(Error::Changed);
        }
        // Transport lowercases only the scheme. Match its validated root,
        // then keep the selected spelling for the registry, recovery and
        // stale-grant checks. Never fold a host or mount, or migrate a row.
        let destination = login.url();
        let roots = (client::root(text(grant, "serverUrl")), client::root(destination));
        if !matches!(roots, (Ok(from), Ok(to)) if from == to) {
            if login.recovery.is_some() { login.cancel(self); }
            return Err(Error::Changed);
        }
        let mut local;
        let grant = if text(grant, "serverUrl") == destination {
            grant
        } else {
            local = grant.clone();
            local["serverUrl"] = json!(destination);
            &local
        };
        if !login.current(self) {
            self.discard(grant);
            login.cancel(self);
            return Err(Error::Changed);
        }
        if login.replacement.is_some() {
            if !credentials { return Err(Error::Changed); }
            return self.commit_move(grant);
        }
        if self.family_limited() {
            let Some(user) = login.destination.user.as_ref().and_then(Value::as_str).filter(|s| !s.is_empty()) else {
                self.discard(grant);
                return Err(Error::Changed);
            };
            if grant["userId"] != user || !grant["profileId"].is_null() || !grant["profileToken"].is_null() {
                self.discard(grant);
                return Err(Error::Plain("Sign in to the locked account."));
            }
        }
        let now = self.ui.now();
        let result = self.ui.saved().edit(|reg, store| {
            let mut install = |reg: &mut account::Registry| {
                if login.approved && login.recovery.is_none() {
                    child::install_approved_login(reg, store, grant, now)
                } else {
                    child::install_login(reg, store, grant, login.recovery.as_deref(), now)
                }
            };
            if credentials { reg.with_credentials(grant,install) } else { install(reg) }
        });
        if let Err(error) = result {
            self.discard(grant);
            if error == account::Error::Locked && login.recovery.is_some() { login.cancel(self); }
            return Err(Error::Plain(if error == account::Error::Locked {
                "Sign in to the locked account."
            } else { RETRY }));
        }
        self.ui.close();
        self.advance();
        self.dismiss_pad(false, false);
        if self.state.borrow_mut().recovery.take().is_some() {
            self.ui.notice("This TV no longer requires a PIN to leave a child profile.");
        }
        self.forget_people();
        if self.ui.saved().store.borrow().protected() && !login.approved {
            self.state.borrow_mut().approval = None;
        } else { self.approve_destination(); }
        // The core confirms any retained local PIN before continuing.
        if self.awaiting_storage() { return Ok(()) }
        self.enter(false);
        Ok(())
    }

    pub(super) fn password(&self) {
        let Some(dest) = self.destination() else { return self.ask_server("", "", None) };
        let invite = {
            let s = self.state.borrow();
            s.recovery.is_none() && s.invites.contains(&dest.url)
        };
        if self.moving() || self.family_limited() { return self.username("",None); }
        if self.provider_menu(invite) { return; }
        if !invite { return self.username("", None); }
        self.panel(json!({"title":"Without a phone","lines":[
            {"label":"Sign in with a password","more":true},{"label":"Create an account","more":true}]}),
            move |app, n| {
                app.ui.close();
                if app.destination().as_ref() != Some(&dest) { return app.restart(); }
                if n == 0 { app.username("", None); } else { app.new_account(&dest.url, false); }
            }, |app| app.ui.close());
    }

    fn username(&self, error: &str, name: Option<String>) {
        self.advance();
        let Some(login) = Login::capture(self) else { return self.ask_server("", "", None) };
        if !login.current(self) { return login.cancel(self); }
        let name = name.or_else(|| (!self.moving()).then(|| self.ui.saved().store.borrow().get("silo-username")).flatten()).unwrap_or_default();
        self.type_line(json!({"title":entry_label(LabelKey::TvSignInFormTitle,"Sign in with a password"),"text":entry_label(LabelKey::SignInForgotLoginPlaceholder,"Username or email"),
            "value":name,"error":error,"label":entry_label(LabelKey::FirstRunTourNext,"Next")}), move |app, input| {
            if !login.current(app) { return login.cancel(app); }
            let Some(name) = input else { return app.current_code(false) };
            let name = name.trim().to_owned();
            if name.is_empty() {
                return app.username("Enter your username or email.", Some(name));
            }
            app.type_line(json!({"title":entry_label(LabelKey::TvSignInFormTitle,"Sign in with a password"),"text":password_label(&name),
                "secret":true,"label":entry_label(LabelKey::SignInSubmit,"Sign in")}), move |app, input| {
                if !login.current(app) { return login.cancel(app); }
                let Some(secret) = input else { return app.username("", Some(name)) };
                app.wait("Signing in…");
                let next = app.clone();
                app.ui.spawn(async move {
                    if !login.current(&next) { return login.cancel(&next); }
                    let result = next.ui.client().public(login.url(), "password",
                        json!({"username":name,"password":secret})).await;
                    let result = result.and_then(|grant| {
                        next.accept_login(&login, &grant,true)?;
                        if login.replacement.is_some() { return Ok(()); }
                        if let Some(user) = grant["username"].as_str() {
                            next.ui.saved().store.borrow_mut().set("silo-username".into(), user.into());
                        }
                        Ok(())
                    });
                    if let Err(error) = result {
                        if login.current(&next) { next.username(&error.text("Couldn't sign in."), Some(name)); }
                        else { login.cancel(&next); }
                    }
                });
            });
        });
    }
}

fn interval(pending: &Value) -> u64 {
    pending["wait"].as_u64().filter(|n| *n > 0).unwrap_or(5)
}
