use super::*;

impl Entry {
    fn network_allowed(&self, login: &Login) -> bool {
        login.current(self) && login.recovery.is_none() && !self.locked() && !self.awaiting_storage()
            && login.destination.url.get(..8).is_some_and(|s| s.eq_ignore_ascii_case("https://"))
            && self.network_scope()
    }

    pub(super) async fn discover(&self, login: &Login) {
        if !self.network_allowed(login) { return; }
        let Ok(list) = self.ui.client().public(&login.destination.url,"providers",json!({})).await else { return };
        if self.network_allowed(login) && !rows(&list).is_empty() {
            self.state.borrow_mut().providers = rows(&list).to_vec();
            self.say(json!({"network":true}));
        }
    }

    pub(super) fn provider_menu(&self, invite: bool) -> bool {
        let Some(login) = Login::capture(self) else { return false };
        if !self.network_allowed(&login) { return false; }
        let providers = self.state.borrow().providers.clone();
        if providers.is_empty() { return false; }
        let lang = crate::localize::device();
        let mut lines = vec![json!({"label":lang.word(LabelKey::TvSignInFormTitle),"more":true})];
        for p in &providers {
            lines.push(json!({"label":format!("{} · {}",lang.word(LabelKey::CommonSignIn),text(p,"name")),"more":true}));
        }
        if invite { lines.push(json!({"label":"Create an account","more":true})); }
        self.panel(json!({"title":lang.word(LabelKey::CommonSignIn),"lines":lines,"at":0}),
            move |app,n| {
                app.ui.close();
                if !app.network_allowed(&login) { return app.restart(); }
                if n == 0 { return app.username("",None); }
                if let Some(selected) = providers.get(n-1) { app.network_start(selected.clone()); }
                else if invite { app.new_account(&login.destination.url,false); }
            }, |app| {
                app.state.borrow_mut().network_permit = None;
                app.ui.close();
            });
        true
    }

    fn network_start(&self, selected: Value) {
        if !self.network_scope() || !self.state.borrow().providers.contains(&selected) { return; }
        let permit = self.state.borrow_mut().network_permit.take();
        self.advance();
        if let Some(mut permit) = permit {
            permit.target = self.departure();
            self.state.borrow_mut().network_permit = Some(permit);
        }
        let Some(login) = Login::capture(self) else { return self.restart() };
        let lang = crate::localize::device();
        self.wait(lang.word(LabelKey::TvSignInFormSubmitting));
        let app = self.clone();
        self.ui.spawn(async move {
            if !app.network_allowed(&login) { return; }
            let url = &login.destination.url;
            let response = app.ui.client().public(url,"networkLogin",json!({"selected":selected})).await;
            let grant = match response {
                Ok(data) => data,
                Err(_) if login.current(&app) => return app.sign_in(url,false,lang.word(LabelKey::TvSignInStatusCouldntFinish)),
                Err(_) => return,
            };
            if !app.network_allowed(&login) { return app.decline_network(grant); }
            app.confirm_network(login,grant);
        });
    }

    fn decline_network(&self, grant: Value) {
        let app = self.clone();
        self.ui.spawn(async move {
            // A replacement session may already own this pair. Never sign it out.
            if app.ui.saved().edit(|reg,store| reg.should_discard_login(store,&grant)) != Ok(true) { return; }
            if app.ui.client().logout(&grant,false).await.is_err() {
                app.ui.notice(crate::localize::device().word(LabelKey::LugeLogoutUnconfirmed));
            }
        });
    }

    fn confirm_network(&self, login: Login, grant: Value) {
        let lang = crate::localize::device();
        let page = json!({"title":text(&grant,"username"),"action_menu":true,"at":0,"resetFocus":true,
            "text":login.destination.url,
            "lines":[{"label":lang.word(LabelKey::CommonCancel)},{"label":lang.word(LabelKey::CommonSignIn)}]});
        // Only one callback may consume a returned login. A replacement page
        // or a late timeout can revoke it, never confirm it.
        let pending = Rc::new(RefCell::new(Some(grant)));
        let until = self.ui.now().saturating_add(60_000);
        let decide = Rc::new(move |app: &Entry, accept: bool| {
            let Some(grant) = pending.borrow_mut().take() else { return };
            let current = login.current(app);
            if current { app.ui.close(); }
            if accept && app.ui.now() < until && app.network_allowed(&login) {
                if app.signed_in(&login,&grant).is_err() && login.current(app) {
                    app.sign_in(&login.destination.url,false,lang.word(LabelKey::TvSignInStatusCouldntFinish));
                }
            } else {
                app.decline_network(grant);
                if current { app.current_code(false); }
            }
        });
        let (yes,no) = (decide.clone(),decide.clone());
        self.panel(page,move |app,n| yes(app,n==1),move |app| no(app,false));
        let app = self.clone();
        self.ui.spawn(async move {
            app.ui.delay(60_000).await;
            decide(&app,false);
        });
    }
}
