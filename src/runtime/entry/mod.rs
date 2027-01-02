//! Account navigation. The registry owns all sign-ins. A step invalidates
//! pending work, while a revision identifies the exact question drawn.
mod accounts;
mod family;
mod relocate;
mod household;
mod pin;
mod profiles;
pub(crate) use profiles::observe_profiles;
mod signin;
mod server_options;
mod signup;
#[cfg(test)]
mod tests;

use super::{
    account::{self, avatars, child, profile, Selection},
    client::{self, Error, Result, Session},
    ui::Ui,
};
use serde_json::{json, Value};
use std::{cell::RefCell, collections::BTreeSet, rc::{Rc, Weak}};

#[derive(Clone)]
pub(crate) struct Entry {
    ui: Ui,
    state: Rc<RefCell<State>>,
}

type Typed = Box<dyn FnOnce(&Entry, Option<String>)>;

#[derive(Default)]
struct State {
    step: u64,
    viewer: u64,
    revision: u64,
    front: Value,
    code_destination: Option<Destination>,
    typing: Option<Typed>,
    pad: pin::Pad,
    visibility: profile::Visibility,
    approval: Option<Approval>,
    restriction: u64,
    pending_sign_out: Option<Departure>,
    may_return: bool,
    returning: Option<(String, String)>,
    corrected: Option<String>,
    recovery: Option<Rc<child::Owner>>,
    invites: BTreeSet<String>,
    providers: Vec<Value>,
    restricted_origin: Option<bool>,
    escape: Option<Departure>,
    relocate: relocate::Move,
    refresh_family: bool,
    network_epoch: u64,
    network_question: Option<accounts::gate::Question>,
    network_permit: Option<accounts::gate::Permit>,
    people: Vec<Value>,
    chooser_owner: Option<Departure>,
    chooser: Option<Session>,
    chooser_login: Weak<()>,
    // These survive viewer resets independently of selectable tiles. A
    // weak reference cannot extend the lifetime of the saved sign-in.
    unconfirmed: Option<profiles::Removal>,
    deleting: Vec<(Weak<()>, super::tasks::Shared<()>)>,
    chosen: Option<profiles::Choice>,
    managing: household::Management,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Step(u64, u64);

#[derive(Clone)]
pub(crate) struct LoginMarker(Weak<()>);

impl PartialEq for LoginMarker {
    fn eq(&self, other: &Self) -> bool { self.0.ptr_eq(&other.0) }
}

impl Eq for LoginMarker {}

struct Approval {
    viewer: u64,
    destination: Option<Destination>,
    pin: child::PinState,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Departure {
    step: Step,
    visit: u64,
    destination: Option<Destination>,
}

// Login forms must remain on the same local selection. Token rotation is
// independent, but replacement of the viewer or their proof is significant.
#[derive(Clone, PartialEq, Eq)]
struct Destination {
    server: String,
    url: String,
    account: Option<Value>,
    user: Option<Value>,
    live: bool,
    login: Option<LoginMarker>,
    profile: Option<Value>,
    proof: Option<Value>,
}

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or_default()
}

fn rows(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}

const RETRY: &str = "Couldn't save the account on this TV. Please try again.";

impl Entry {
    pub(crate) fn new(ui: Ui) -> Self {
        let state = State { viewer: ui.viewer(), front: json!({"kind":"none"}), ..Default::default() };
        Self { ui, state: Rc::new(RefCell::new(state)) }
    }

    pub(crate) fn show(&self, _kind: &str, _id: &str) -> bool {
        // Start is an overlay driven by begin, never a page in the Back stack.
        false
    }

    pub(crate) fn restrict_viewer(&self) {
        let chooser = {
            let mut s = self.state.borrow_mut();
            s.approval = None;
            s.restriction += 1;
            s.restricted_origin = Some(true);
            s.network_permit = None;
            s.network_question = None;
            s.chooser_owner.take().filter(|_| !s.pad.active())
        };
        self.retire_child_pin_edit();
        if self.state.borrow().managing.allowances {
            self.ui.close();
            return self.choose("Profile access changed.");
        }
        // The sidebar can invalidate a pending read or the tiles already
        // on screen. Never replace a newer question or reuse adult tiles.
        if self.ui.current_panel() == 0 && chooser.is_some_and(|owner| owner == self.departure())
            && self.ui.saved().active().is_some_and(|who| who["profileIsChild"] == true) {
            self.state.borrow_mut().people.clear();
            self.choose("");
        }
    }

    // A previous callback or a repeated begin can run while the core is
    // switching to the PIN screen. Neither may start a new viewer session.
    fn awaiting_storage(&self) -> bool {
        #[cfg(any(test, feature = "tv"))]
        {
            let store = self.ui.saved().store.borrow();
            store.fenced() || store.pin_required()
        }
        #[cfg(not(any(test, feature = "tv")))]
        false
    }

    pub(crate) fn unlocked(&self) -> bool {
        self.allows_phone_rebind() && !self.state.borrow().pad.active() && !self.locked()
    }

    pub(crate) fn allows_phone_rebind(&self) -> bool {
        if self.awaiting_storage() { return false }
        let s = self.state.borrow();
        s.viewer == self.ui.viewer() && s.front["kind"] == "none"
    }

    pub(crate) fn departure(&self) -> Departure {
        Departure { step: self.step(), visit: self.ui.visit(), destination: self.destination() }
    }

    pub(crate) fn saved_login(&self, server: &Value, account: &Value) -> Option<LoginMarker> {
        self.ui.saved().edit(|reg,_| reg.account_lifetime(server, account)).map(LoginMarker)
    }

    pub(crate) fn on_show(&self, kind: &str) {
        if !matches!(kind, "settings" | "arrange") {
            self.state.borrow_mut().approval = None;
        }
    }

    pub(crate) fn forget(&self) {
        self.discard_stale_removal();
        // ui.forget queues this hook. The next step can already be visible.
        let mut s = self.state.borrow_mut();
        s.managing = Default::default();
        if s.viewer != self.ui.viewer() {
            s.viewer = self.ui.viewer();
            s.approval = None;
            s.recovery = None;
            s.returning = None;
            s.may_return = false;
            s.typing = None;
            s.code_destination = None;
            s.corrected = None;
        }
        if s.chooser.as_ref().is_some_and(|who| self.ui.client().check(who).is_err()) {
            s.chooser = None;
            s.people.clear();
            s.chosen = None;
        }
        let obsolete = s.pad.viewer_changed(self.ui.viewer());
        drop(s);
        if obsolete { self.dismiss_pad(false, false); }
    }

    fn account_lifetime(&self) -> Option<Weak<()>> {
        self.ui.saved().edit(|reg, store| reg.selected_lifetime(store))
    }

    fn destination(&self) -> Option<Destination> {
        let row = self.ui.saved().selected().ok()??;
        let session = &row["session"];
        Some(Destination {
            server: row["id"].as_str()?.into(),
            url: row["url"].as_str()?.into(),
            account: row.get("activeAccountId").cloned(),
            user: rows(&row["accounts"]).iter().find(|a| a["id"] == row["activeAccountId"])
                .and_then(|a| a.get("userId")).cloned(),
            live: session.is_object(),
            login: self.account_lifetime().map(LoginMarker),
            profile: session.get("profileId").cloned(),
            proof: session.get("profileToken").cloned(),
        })
    }

    fn step(&self) -> Step { Step(self.state.borrow().step, self.ui.viewer()) }

    fn advance(&self) -> Step {
        let mut s = self.state.borrow_mut();
        s.step += 1;
        s.escape = None;
        s.refresh_family = false;
        s.providers.clear();
        s.network_question = None;
        s.network_permit = None;
        s.chooser_owner = None;
        s.code_destination = None;
        s.typing = None;
        s.chosen = None;
        Step(s.step, self.ui.viewer())
    }

    fn put(&self, mut page: Value) {
        let revision = {
            let mut s = self.state.borrow_mut();
            s.revision += 1;
            s.revision
        };
        page["revision"] = revision.into();
        self.ui.page("start", "", page);
    }

    fn draw(&self, page: Value) {
        if page["kind"] != "none" { self.ui.phones_away(); }
        let covered = {
            let mut s = self.state.borrow_mut();
            s.front = page.clone();
            s.pad.active()
        };
        if !covered { self.put(page); }
    }

    fn wait(&self, words: &str) {
        self.draw(json!({"kind":"wait","text":words}));
    }

    fn type_line(&self, mut page: Value, done: impl FnOnce(&Entry, Option<String>) + 'static) {
        page["kind"] = "type".into();
        let step = self.step();
        self.state.borrow_mut().typing = Some(Box::new(move |app, answer| {
            if step == app.step() { done(app, answer); }
        }));
        self.draw(page);
    }

    fn forget_people(&self) {
        self.discard_stale_removal();
        {
            let mut s = self.state.borrow_mut();
            s.people.clear();
            s.chooser = None;
            s.chosen = None;
            s.returning = None;
            s.may_return = false;
            s.managing = Default::default();
        }
        self.ui.forget();
        self.state.borrow_mut().viewer = self.ui.viewer();
    }

    fn reset(&self) {
        self.retire_move();
        self.advance();
        {
            let mut s = self.state.borrow_mut();
            s.approval = None;
            s.corrected = None;
            s.recovery = None;
        }
        self.ui.close();
        self.dismiss_pad(false, false);
        self.forget_people();
    }

    fn restart(&self) {
        self.reset();
        self.begin("");
    }

    fn panel(&self, list: Value, choose: impl Fn(&Entry, usize) + 'static, back: impl Fn(&Entry) + 'static) {
        let step = self.step();
        let (yes, no) = (self.clone(), self.clone());
        self.ui.panel(list, move |n| {
            if step == yes.step() { choose(&yes, n); }
        }, Some(Rc::new(move || {
            if step == no.step() { back(&no); }
        })));
    }

    pub(crate) fn action(&self, name: &str, args: &[Value]) -> bool {
        if self.awaiting_storage() || self.ui.saved().store.borrow().fenced() { return true }
        if self.moving() && !matches!(name,"startAction"|"profileVisibility") { return true; }
        if matches!(name, "changeAccount" | "whichAccount" | "changeServer" | "signOut" |
            "leaveAccount" | "addProfile" | "manageProfiles") && self.family_limited() { return true; }
        let arg = |i: usize| args.get(i).and_then(Value::as_str).unwrap_or_default();
        match name {
            "startAction" => {
                let revision = self.state.borrow().revision;
                if revision != 0 && args.first().and_then(Value::as_u64) == Some(revision) {
                    self.input(arg(1), arg(2));
                }
            }
            "begin" => self.begin(arg(0)),
            "profileVisibility" => self.visibility(args.first() == Some(&Value::Bool(true)),
                args.get(1).and_then(Value::as_u64).unwrap_or_else(|| self.ui.now()),
                args.get(2).or_else(|| args.get(1).filter(|v| v.is_boolean())) != Some(&Value::Bool(false))),
            "switchProfile" => self.leave("switch profile", |app| {
                app.state.borrow_mut().may_return = true;
                app.choose("");
            }),
            "changeAccount" => self.change_account(),
            "whichAccount" => self.accounts(true),
            "changeServer" => self.change_server(),
            "openSettings" => self.leave("open Settings", |app| app.ui.page("go", "", json!(["settings",""]))),
            "signOut" => self.sign_out(),
            "leaveAccount" => self.finish_sign_out(),
            "profiles" => self.choose(""),
            "addProfile" => self.manage(true),
            "manageProfiles" => self.manage(false),
            "doneManaging" => self.choose(""),
            _ => return false,
        }
        true
    }

    fn input(&self, name: &str, value: &str) {
        if self.state.borrow().pad.active() {
            self.pad_input(name, value);
            return;
        }
        if self.ui.current_panel() != 0 { return; }
        let page = self.state.borrow().front.clone();
        let kind = text(&page, "kind");
        if kind == "code" && self.state.borrow().code_destination != self.destination() {
            return self.restart();
        }
        match (kind, name) {
            ("type", "typed" | "typeBack") => {
                let done = self.state.borrow_mut().typing.take();
                if let Some(done) = done { done(self, (name == "typed").then(|| value.into())); }
            }
            ("server", "server") => self.server(value),
            ("server", "serverOptions") => self.server_options(value),
            ("code", "password") => self.password(),
            ("code", "newCode") => self.leave("change account", |app| app.current_code(true)),
            ("code", "changeServer") => self.change_server(),
            ("profiles", "profile") => self.pick(value),
            ("pin", "pin" | "pinBack") if self.state.borrow().network_question.is_some() =>
                self.adult_answer((name == "pin").then_some(value)),
            ("pin", "pin") => self.verify(value),
            ("pin", "pinBack") => self.choose(""),
            ("profiles", "act") if rows(&page["actions"]).iter().any(|a| a[1] == value) => {
                let (what, arg) = value.split_once(':').unwrap_or((value, ""));
                match what {
                    "profiles" => self.retry_profiles(),
                    "newAddress" => self.move_question(),
                    "sameAccount" | "escapeAccount" | "escapeOut" => self.family_action(what),
                    "avatarsOf" => self.avatar_picker(Some(arg)),
                    "noAvatar" => self.set_avatar(None),
                    "avatarBack" => self.editor(true),
                    _ => { self.action(what, &[]); }
                }
            }
            ("wait" | "profiles" | "code" | "server", "startBack") => self.back(),
            _ => {}
        }
    }
}
