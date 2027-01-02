// Access to household navigation is independent of normal viewing preferences.
// The existing child marker follows the selected account across renewal and restart.
use super::*;
use crate::localize::Key;

impl Entry {
    pub(crate) fn family_limited(&self) -> bool {
        let saved = self.ui.saved();
        let Ok(current) = saved.selected() else { return true };
        if current.as_ref().is_none_or(|r| r["activeAccountId"].is_null() && r["session"].is_null()) { return false; }
        let store = saved.store.borrow();
        child::limited(&store, current.as_ref().and_then(|r| r.get("session")))
    }

    pub(super) fn expired_child(&self) -> bool {
        if !self.family_limited() { return false; }
        let Some(dest) = self.destination() else { return false };
        !dest.live && dest.account.is_some() && dest.user.is_some()
    }

    pub(super) fn family_expiry(&self) {
        self.reset();
        let lang = self.ui.language();
        let again = lang.word(Key::AccountSignInAgain);
        self.draw(json!({"kind":"profiles","title":again,"people":[],
            "actions":[[again,"sameAccount"],[lang.word(Key::MenuChangeAccount),"escapeAccount"],[lang.word(Key::CommonSignOut),"escapeOut"]]}));
        let owner = self.departure();
        self.state.borrow_mut().escape = Some(owner);
    }

    pub(super) fn family_action(&self, name: &str) {
        if !self.family_limited() { return; }
        let Some(dest) = self.destination() else { return };
        let owner = self.departure();
        if name == "sameAccount" {
            if dest.user.as_ref().is_some_and(|v| v.as_str().is_some_and(|s| !s.is_empty())) {
                self.sign_in(&dest.url, true, "");
            }
            return;
        }
        if self.state.borrow().escape.as_ref() != Some(&owner) { return; }
        let out = name == "escapeOut";
        let app = self.clone();
        let lang = self.ui.language();
        let action = lang.word(if out { Key::CommonSignOut } else { Key::MenuChangeAccount });
        self.ui.ask(action, &dest.url.clone(), action, move || {
            if owner != app.departure() || app.state.borrow().escape.as_ref() != Some(&owner) { return; }
            if out {
                if dest.live { return app.leave_account(); }
                let Some(user) = dest.user.as_ref().and_then(Value::as_str) else { return };
                if app.ui.saved().edit(|r,s| r.remove_account(s,&dest.url,Some(user))).is_err() {
                    return app.ui.notice(RETRY);
                }
                if app.ui.saved().removed(&dest.url, user).is_err() { app.ui.notice(RETRY); }
                if app.ui.saved().edit(|_,s| child::release_child(s)).is_err() { return app.ui.notice(RETRY); }
                app.restart();
            } else {
                app.account_menu(false,&[]);
            }
        },lang.word(Key::CommonCancel),out);
    }

    pub(super) fn no_adults(&self, people: &[Value]) -> bool {
        let mut ids = std::collections::BTreeSet::new();
        people.iter().all(|p| p["isChild"] == true && p["hasPin"].is_boolean()
            && !text(p,"id").trim().is_empty() && ids.insert(text(p,"id")))
    }

    pub(super) fn allow_escape(&self) -> bool {
        let current = self.departure();
        self.state.borrow().escape.as_ref() == Some(&current)
    }
}
