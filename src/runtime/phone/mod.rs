//! Core-thread bridge to Phones and Films. Native code owns transport,
//! encryption, approvals, deadlines and directory protocol. Only native
//! callbacks can submit wire messages. Page actions cannot mint a loan.
mod consent;
mod devices;
mod menu;
mod remote;
#[cfg(test)]
mod tests;

use super::{
    account::child,
    client::{self, Error, Session},
    details::playback,
    titles,
    ui::{Screens, Ui},
};
use serde_json::{json, Value};
use std::{cell::RefCell, rc::{Rc, Weak}};

pub(crate) trait Host {
    fn phones(&self, order: Value);
    fn phone_ready(&self, n: u64) -> bool;
    fn film(&self, message: Value) -> Value;
    // Entry owns the one-use question, non-recovery PIN UI and derivation.
    fn request_pin(&self, words: &str, done: Rc<dyn Fn(bool)>) -> Option<u64>;
    fn withdraw_pin(&self, id: u64);
    fn start(&self, who: Session, item: Value, start: Value, choices: Value);
    fn start_remote(&self, who: Session, item: Value, start: Value, choices: Value, remote: Value);
    fn drop_play(&self, borrowed: bool);
    fn end_loan(&self, who: &Session);
    fn drop_loan(&self, who: &Session);
    fn playing(&self) -> Option<Session>;
    fn snapshot(&self) -> Option<Value>;
    fn command(&self, command: &Value) -> Result<(), String>;
}

pub(crate) struct Phone {
    ui: Ui,
    host: Rc<dyn Host>,
    state: RefCell<State>,
    weak: Weak<Self>,
}

#[derive(Default)]
struct State {
    epoch: u64,
    viewer: Option<Viewer>,
    account: Option<Account>,
    available: bool,
    consent: consent::Questions,
    remote: remote::Remote,
}

#[derive(Clone)]
struct Viewer {
    epoch: u64,
    generation: u64,
    login: Weak<()>,
    who: Session,
}

#[derive(Clone)]
struct Account {
    server: String,
    user: String,
    login: Weak<()>,
}

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or_default()
}

impl Account {
    fn matches(&self, who: &Session, login: &Weak<()>) -> bool {
        self.login.ptr_eq(login) && self.server == who.server() && self.user == who.fields()["userId"]
    }
}

impl Phone {
    pub(crate) fn new(ui: Ui, host: Rc<dyn Host>) -> Rc<Self> {
        let phone = Rc::new_cyclic(|weak| Self {
            ui, host, weak: weak.clone(), state: RefCell::default(),
        });
        phone.ui.bind_screens(Box::new(menu::Adapter(phone.weak.clone())));
        phone
    }

    fn login(&self) -> Option<Weak<()>> {
        self.ui.saved().edit(|registry, store| registry.selected_lifetime(store))
    }

    fn locked(&self) -> bool {
        let session = self.ui.saved().active();
        child::leaving_needs_pin(&self.ui.saved().store.borrow(), session.as_ref())
    }

    fn current(&self, viewer: &Viewer) -> bool {
        self.state.borrow().viewer.as_ref().is_some_and(|v| v.epoch == viewer.epoch)
            && viewer.generation == self.ui.viewer()
            && self.login().is_some_and(|login| login.ptr_eq(&viewer.login))
            && self.ui.client().check(&viewer.who).is_ok()
    }

    fn viewer(&self) -> Option<Viewer> {
        let viewer = self.state.borrow().viewer.clone()?;
        self.current(&viewer).then_some(viewer)
    }

    fn account_current(&self) -> bool {
        let Some(account) = self.state.borrow().account.clone() else { return false };
        let Some(login) = self.login() else { return false };
        self.ui.saved().active().is_some_and(|live| account.login.ptr_eq(&login)
            && live["serverUrl"] == account.server && live["userId"] == account.user)
    }

    pub(crate) fn viewer_for(&self) {
        let (Ok(who), Some(login)) = (self.ui.session(), self.login()) else { return self.away() };
        let id = text(who.fields(), "profileId");
        if id.is_empty() || who.temporary() { return self.away(); }
        let same_account = self.state.borrow().account.as_ref().is_some_and(|a| a.matches(&who, &login));
        let same_viewer = self.viewer().is_some_and(|v| v.who.same_login(&who)
            && v.who.profile() == who.profile());
        if !same_viewer {
            self.cancel_questions();
            let epoch = {
                let mut s = self.state.borrow_mut();
                s.epoch += 1;
                let epoch = s.epoch;
                s.available = false;
                s.viewer = Some(Viewer { epoch, generation: self.ui.viewer(), login: login.clone(), who: who.clone() });
                epoch
            };
            self.host.film(json!({"do":"viewer","epoch":epoch,"server":who.server(),
                "user":who.fields()["userId"],"profile":id}));
        }
        let profile = json!({"id":id,"name":who.fields()["username"],"adult":who.fields()["profileIsChild"] == false});
        if same_account {
            self.host.phones(json!({"do":"profile","profile":profile,"locked":self.locked()}));
            return;
        }
        let (Ok(Some(row)), Ok(device)) = (self.ui.saved().selected(), self.ui.client().device_id()) else {
            return self.away();
        };
        let origin = row["url"].as_str().filter(|v| !v.is_empty()).unwrap_or(who.server());
        let name = row["name"].as_str().filter(|v| !v.is_empty()).unwrap_or_else(||
            origin.split_once("://").and_then(|(_, rest)| rest.split('/').next()).unwrap_or_default());
        self.state.borrow_mut().account = Some(Account { server: who.server().into(),
            user: text(who.fields(), "userId").into(), login });
        self.host.phones(json!({"do":"on","server":who.server(),"origin":origin,"name":name,
            "userId":who.fields()["userId"],"deviceId":device,"profile":profile,"locked":self.locked()}));
    }

    pub(crate) fn away(&self) {
        self.cancel_questions();
        let followed = {
            let mut s = self.state.borrow_mut();
            s.available = false;
            s.viewer.take().is_some()
        };
        if followed { self.host.film(json!({"do":"viewer"})); }
        if self.state.borrow().account.is_some() && !self.account_current() {
            self.state.borrow_mut().account = None;
            self.host.phones(json!({"do":"off"}));
        } else {
            self.host.phones(json!({"do":"profile","profile":null,"locked":self.locked()}));
        }
    }

    pub(crate) fn retire_households(&self) {
        let epoch = self.state.borrow().epoch + 1;
        self.state.replace(State { epoch, ..Default::default() });
        self.host.phones(json!({"do":"retireHouseholds"}));
    }

    pub(crate) fn forget(&self) {
        // Forget can be queued behind the publication of a new viewer.
        if self.viewer().is_none() { self.away(); }
    }

    pub(crate) fn expired(&self, server: &str, user: &str) {
        let applies = self.state.borrow().account.as_ref().is_some_and(|a| a.server == server && a.user == user);
        if applies && !self.account_current() { self.away(); }
    }

    pub(crate) fn on_show(&self, _kind: &str) {
        if self.state.borrow().viewer.is_some() && self.viewer().is_none() { self.away(); }
    }

    pub(crate) fn action(&self, name: &str, _args: &[Value]) -> bool {
        if name != "openScreens" { return false; }
        self.open_screens();
        true
    }

    // Only the native Phones::Out::Core branch may call this entry point.
    pub(crate) fn wire(&self, message: &Value) {
        match text(message, "do") {
            "ask" | "accessChanged" => {
                self.ui.action("phoneAccessChanged", vec![]);
                if message["do"] == "ask" { self.ask(message); }
            }
            "permit" => self.permit(message),
            "unpermit" => self.cancel_permit(),
            "notice" => self.ui.notice(text(message, "words")),
            "lend" => self.lend(message),
            "end" => self.end(message),
            "start" => self.launch(message),
            "look" => self.look(),
            "command" => self.command(message),
            _ => {}
        }
    }
}
