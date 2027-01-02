// A replacement server cannot authorize an existing saved login. Until
// its own grant arrives even the selected address is kept off disk.
use super::*;
use crate::localize::Key;

#[derive(Default)]
pub(super) struct Move {
    failed: Option<Departure>,
    retry: Option<Departure>,
    offered: Option<Departure>,
    source: Option<Departure>,
    address: Option<String>,
}

impl Entry {
    pub(super) fn retire_move(&self) {
        self.state.borrow_mut().relocate = Move::default();
    }

    pub(super) fn retry_profiles(&self) {
        let retry = self.state.borrow().relocate.failed.as_ref() == Some(&self.departure());
        self.choose("");
        if retry {
            let owner = self.departure();
            self.state.borrow_mut().relocate.retry = Some(owner);
        }
    }

    pub(super) fn failed_read(&self, words: &str) -> bool {
        if !(self.family_limited() || self.needs_pin()) { return false; }
        let current = self.departure();
        if !current.destination.as_ref().is_some_and(|d| d.live && d.login.is_some()) { return false; }
        let lang = self.ui.language();
        let mut actions = vec![[lang.word(Key::CommonTryAgain),"profiles"]];
        if self.family_limited() {
            actions.push([lang.word(Key::AccountSignInAgain),"sameAccount"]);
        } else {
            actions.extend([[lang.word(Key::MenuChangeAccount),"changeAccount"],[lang.word(Key::CommonSignOut),"signOut"]]);
        }
        {
            let mut s = self.state.borrow_mut();
            if s.relocate.retry.take().as_ref() == Some(&current) {
                actions.push([lang.word(Key::LugeNewAddress),"newAddress"]);
                s.relocate.offered = Some(current.clone());
            }
            s.relocate.failed = Some(current);
        }
        self.draw(json!({"kind":"profiles","title":"Who's watching?","prompt":"viewer","text":"","error":words,
            "people":[],"actions":actions}));
        true
    }

    pub(super) fn move_question(&self) {
        let owner = self.departure();
        if self.state.borrow().relocate.offered.as_ref() != Some(&owner) { return; }
        self.leave("change server",move |app| {
            if owner != app.departure() || app.state.borrow().relocate.offered.as_ref() != Some(&owner) { return; }
            let lang = app.ui.language();
            let title = lang.word(Key::LugeNewAddress);
            let next = app.clone();
            app.ui.ask(title,lang.word(Key::LugeAllSignIn),title,move || {
                if next.departure()!=owner || next.locked() || next.state.borrow().relocate.offered.as_ref()!=Some(&owner) { return; }
                next.retire_move();
                next.state.borrow_mut().relocate.source = Some(owner.clone());
                next.ask_server("","",None);
            },lang.word(Key::CommonCancel),true);
        });
    }

    pub(super) fn move_pending(&self) -> bool {
        let s = self.state.borrow();
        s.relocate.failed.is_some() || s.relocate.retry.is_some()
    }

    pub(super) fn moving(&self) -> bool { self.state.borrow().relocate.source.is_some() }

    pub(super) fn move_current(&self) -> bool {
        if !self.family_limited() && !self.needs_pin() { return false; }
        let now = self.departure();
        self.state.borrow().relocate.source.as_ref().is_some_and(|d|
            d.destination==now.destination && d.visit==now.visit && d.step.1==now.step.1) && !self.locked()
    }

    pub(super) fn move_address(&self, input: &str) {
        if !self.move_current() { return self.restart(); }
        let url = signin::address(input);
        let Ok(root) = client::root(&url) else {
            return self.ask_server("", "Enter the Silo server address without account details or a query.",None);
        };
        if Self::unusable_port(input) {
            return self.ask_server(input,crate::localize::device().word(Key::LugeSetupInvalidPort),None);
        }
        if root.starts_with("http://") { return self.confirm_cleartext(input,&url); }
        self.replace_address(&url);
    }

    pub(super) fn replace_address(&self, url: &str) {
        let Ok(url) = client::root(url) else { return self.restart() };
        self.state.borrow_mut().relocate.address = Some(url);
        self.current_code(true);
    }

    pub(super) fn replacement(&self) -> Option<String> { self.state.borrow().relocate.address.clone() }

    pub(super) fn commit_move(&self, grant: &Value) -> Result<()> {
        if !self.move_current() { return Err(Error::Changed); }
        let result = self.ui.saved().edit(|r,s| r.relocate(s,grant,self.ui.now()));
        if result.is_err() {
            if self.ui.saved().store.borrow().fenced() {
                self.retire_move();
                self.advance();
                self.ui.phones_away();
                return Err(Error::Changed);
            }
            return Err(Error::Plain(RETRY));
        }
        self.ui.client().retire_households();
        self.reset();
        self.ui.retire_households();
        self.state.borrow_mut().restricted_origin = None;
        self.choose("");
        Ok(())
    }
}
