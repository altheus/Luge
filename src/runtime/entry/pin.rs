use super::*;
use child::{Check, Prompts, StartCheck};
use zeroize::Zeroizing;

type Answer = Box<dyn FnOnce(&Entry, bool)>;

#[derive(Default)]
pub(super) struct Pad {
    prompts: Prompts,
    question: Option<Question>,
    serial: u64,
    busy: bool,
    explaining: bool,
}

struct Question {
    step: Step,
    destination: Option<Destination>,
    pin: child::PinState,
    restriction: u64,
    visit: u64,
    title: &'static str,
    text: String,
    phase: Phase,
    answer: Answer,
    allowed: Option<Rc<dyn Fn() -> bool>>,
}

enum Phase {
    Request(u64, bool),
    Current { remove: bool },
    New,
    Confirm(Zeroizing<String>),
}

impl Pad {
    pub(super) fn active(&self) -> bool { self.question.is_some() }

    pub(super) fn viewer_changed(&self, viewer: u64) -> bool {
        self.question.as_ref().is_some_and(|q| q.step.1 != viewer)
    }
}

fn wait_label(ms: u64) -> String {
    let n = ms.div_ceil(1000);
    match n {
        1 => "1 second".into(),
        0..=59 => format!("{n} seconds"),
        _ => format!("{}:{:02}", n / 60, n % 60),
    }
}

impl Entry {
    pub(super) fn needs_pin(&self) -> bool {
        let session = self.ui.saved().active();
        child::leaving_needs_pin(&self.ui.saved().store.borrow(), session.as_ref())
    }

    fn pin_state(&self) -> child::PinState {
        child::PinState::capture(&self.ui.saved().store.borrow())
    }

    pub(super) fn approved(&self) -> bool {
        self.state.borrow().approval.as_ref().is_some_and(|a|
            a.viewer == self.ui.viewer() && a.destination == self.destination() && a.pin == self.pin_state())
    }

    pub(super) fn approve_destination(&self) {
        let approval = Approval {
            viewer: self.ui.viewer(), destination: self.destination(), pin: self.pin_state(),
        };
        self.state.borrow_mut().approval = Some(approval);
    }

    pub(super) fn locked(&self) -> bool {
        !self.approved() && self.needs_pin()
    }

    // Removing an inactive account can leave this viewer on the same
    // Settings page. Its PIN answer authorizes only this one operation.
    pub(crate) fn authorize_removal(&self, run: impl FnOnce(&Entry) + 'static) {
        if !self.locked() { return run(self); }
        self.request("To sign out, enter the children's PIN.".into(), true, Box::new(move |app, passed| {
            if passed { run(app); }
        }));
    }

    pub(super) fn leave(&self, to: &str, go: impl FnOnce(&Entry) + 'static) {
        self.leave_or(to, go, |_| {});
    }

    pub(super) fn leave_or(&self, to: &str, go: impl FnOnce(&Entry) + 'static,
                           cancel: impl FnOnce(&Entry) + 'static) {
        if !self.locked() { return go(self); }
        let question = format!("To {to}, enter the children's PIN.");
        self.request(question, true, Box::new(move |app, passed| {
            if !passed { return cancel(app); }
            let recovering = app.state.borrow_mut().recovery.take().is_some();
            if recovering { app.advance(); }
            app.approve_destination();
            go(app);
        }));
    }

    // Devices can withdraw only their own question. They cannot settle it
    // or start recovery and a second operation never shares an answer.
    pub(crate) fn request_pin(&self, words: &str, done: Rc<dyn Fn(bool)>) -> Option<u64> {
        self.request(words.into(), false, Box::new(move |_, ok| done(ok)))
    }

    pub(crate) fn withdraw_pin(&self, id: u64) {
        let mine = self.state.borrow().pad.prompts.current().is_some_and(|q| q.id == id && !q.can_forget);
        if mine { self.dismiss_pad(false, true); }
    }

    fn request(&self, words: String, recover: bool, answer: Answer) -> Option<u64> {
        let id = {
            let mut s = self.state.borrow_mut();
            if s.pad.active() { None } else { s.pad.prompts.ask(recover) }
        };
        let Some(id) = id else { answer(self, false); return None };
        self.start_pad("Children’s PIN", words, Phase::Request(id, recover), answer, None);
        Some(id)
    }

    #[cfg(test)]
    pub(crate) fn edit_child_pin(&self, mode: &str, done: Rc<dyn Fn(bool)>) {
        self.open_household_pin_editor(mode, None, done);
    }

    pub(crate) fn edit_child_pin_guarded(&self, mode: &str, current: Rc<dyn Fn() -> bool>, done: Rc<dyn Fn(bool)>) {
        if !current() { return done(false) }
        self.open_household_pin_editor(mode, Some(current), done);
    }

    /// Retire only a PIN editor whose own authorization has ended. A pending
    /// request from profile selection or a phone has a separate owner.
    pub(crate) fn retire_child_pin_edit(&self) {
        let guarded = self.state.borrow().pad.question.as_ref().is_some_and(|q| q.allowed.is_some());
        if guarded && !self.question_current() { self.dismiss_pad(false, true) }
    }

    fn open_household_pin_editor(&self, mode: &str, allowed: Option<Rc<dyn Fn() -> bool>>, done: Rc<dyn Fn(bool)>) {
        let set = child::pin_set(&self.ui.saved().store.borrow());
        if self.state.borrow().pad.active() { return done(false); }
        let (title, phase) = match (mode, set) {
            ("set", false) => ("Set a household PIN", Phase::New),
            ("change", true) => ("Change the household PIN", Phase::Current { remove: false }),
            ("remove", true) => ("Remove the household PIN", Phase::Current { remove: true }),
            _ => return done(false),
        };
        let words = if set { "Type your current PIN." } else { NEW };
        self.start_pad(title, words.into(), phase, Box::new(move |_, saved| done(saved)), allowed);
    }

    fn start_pad(&self, title: &'static str, text: String, phase: Phase, answer: Answer, allowed: Option<Rc<dyn Fn() -> bool>>) {
        self.ui.end_debug();
        let question = Question { step: self.step(), destination: self.destination(),
            pin: self.pin_state(), restriction: self.state.borrow().restriction, visit: self.ui.visit(),
            title, text, phase, answer, allowed };
        {
            let mut s = self.state.borrow_mut();
            s.pad.question = Some(question);
            s.pad.busy = false;
            s.pad.explaining = false;
        }
        self.draw_pad("");
    }

    pub(super) fn dismiss_pad(&self, passed: bool, restore: bool) {
        let (question, mut front) = {
            let mut s = self.state.borrow_mut();
            let Some(q) = s.pad.question.take() else { return };
            if let Phase::Request(id, _) = &q.phase { s.pad.prompts.withdraw(*id); }
            s.pad.serial += 1;
            (q, s.front.clone())
        };
        let current = question.step == self.step() && question.destination == self.destination();
        if restore {
            if front["kind"] != "none" { front["over"] = true.into(); }
            self.put(front);
        }
        // External waiters always receive a denial on expiry or withdrawal.
        // Stale navigation callbacks must never redraw their old form.
        if current || !matches!(question.phase, Phase::Request(_, true)) {
            (question.answer)(self, current && passed);
        }
    }

    fn draw_pad(&self, error: &str) {
        let (serial, wait, page) = {
            let mut s = self.state.borrow_mut();
            s.pad.serial += 1;
            s.pad.busy = false;
            s.pad.explaining = false;
            let Some(q) = &s.pad.question else { return };
            let checked = matches!(q.phase, Phase::Current { .. } | Phase::Request(..));
            let wait = if checked {
                child::pin_wait_left(&self.ui.saved().store.borrow(), self.ui.now())
            } else { 0 };
            let message = if wait > 0 { format!("Try another PIN in {}.", wait_label(wait)) } else { error.into() };
            (s.pad.serial, wait, json!({"kind":"pin","over":true,"title":q.title,"text":q.text,
                "error":message,"label":"Cancel","forgot":matches!(q.phase,Phase::Request(_,true)),"busy":wait>0}))
        };
        self.put(page);
        if wait > 0 {
            let app = self.clone();
            self.ui.spawn(async move {
                app.ui.delay(500).await;
                if app.state.borrow().pad.serial != serial { return; }
                if !app.question_current() { return app.dismiss_pad(false, true); }
                app.draw_pad("");
            });
        }
    }

    pub(super) fn pad_input(&self, action: &str, value: &str) {
        if !self.question_current() { return self.dismiss_pad(false, true) }
        let (explaining, forgot, busy) = {
            let s = self.state.borrow();
            (s.pad.explaining, s.pad.prompts.current().is_some_and(|q| q.can_forget), s.pad.busy)
        };
        match (explaining, action, value) {
            (false, "pinBack", _) => self.dismiss_pad(false, true),
            (false, "pin", digits) if !busy => self.submit_pad(digits),
            (false, "padForgot", _) if forgot && !busy => self.explain_recovery(),
            (true, "act", "padAgain") => self.draw_pad(""),
            (true, "act", "padSignIn") if forgot => {
                let current = self.question_current();
                self.dismiss_pad(false, true);
                if current { self.recover(); }
            }
            _ => {}
        }
    }

    fn question_current(&self) -> bool {
        let step = self.step();
        let destination = self.destination();
        let allowed = {
            let state = self.state.borrow();
            let Some(question) = &state.pad.question else { return false };
            if question.step != step || question.destination != destination || question.pin != self.pin_state()
                || (matches!(question.phase, Phase::Request(_, true)) &&
                    (question.restriction != state.restriction || question.visit != self.ui.visit())) {
                return false
            }
            question.allowed.clone()
        };
        allowed.is_none_or(|current| current())
    }

    fn submit_pad(&self, digits: &str) {
        if !self.question_current() { return self.dismiss_pad(false, true); }
        let now = self.ui.now();
        let (serial, request, setting, work) = {
            let mut s = self.state.borrow_mut();
            let Some(q) = &mut s.pad.question else { return };
            let id = match &q.phase {
                Phase::New | Phase::Confirm(_) if !child::valid_pin(digits) => {
                    drop(s);
                    return self.draw_pad("Please try again.");
                }
                Phase::New => {
                    q.phase = Phase::Confirm(Zeroizing::new(digits.into()));
                    q.text = "Confirm your four digits.".into();
                    drop(s);
                    return self.draw_pad("");
                }
                Phase::Confirm(first) if first.as_str() != digits => {
                    q.phase = Phase::New;
                    q.text = NEW.into();
                    drop(s);
                    return self.draw_pad("The numbers differ. Start again.");
                }
                Phase::Request(id, _) => Some(*id),
                _ => None,
            };
            let setting = matches!(q.phase, Phase::Confirm(_));
            s.pad.serial += 1;
            s.pad.busy = true;
            let work = self.ui.saved().edit(|_, store| {
                if setting { child::begin_set(store, digits).map(StartCheck::Derive) }
                else if let Some(id) = id { s.pad.prompts.submit(store, id, digits, now) }
                else if child::pin_set(store) { child::begin_check(store, digits, now) }
                else { Err(account::Error::Changed) }
            });
            (s.pad.serial, id, setting, work)
        };
        let work = match work {
            Ok(StartCheck::Derive(work)) => work,
            Ok(StartCheck::Done(result)) => return self.checked(Ok(result)),
            Err(_) => return self.draw_pad("Please try again."),
        };
        let app = self.clone();
        self.ui.spawn(async move {
            let reply = app.ui.pin(work).await;
            if app.state.borrow().pad.serial != serial { return; }
            if !app.question_current() { return app.dismiss_pad(false, true); }
            let result = app.ui.saved().edit(|_, store| {
                if setting { reply.finish_set(store).map(|_| Check::Passed) }
                else if let Some(id) = request { app.state.borrow_mut().pad.prompts.finish(store, id, reply) }
                else { reply.finish_check(store) }
            });
            app.checked(result);
        });
    }

    fn checked(&self, result: std::result::Result<Check, account::Error>) {
        match result {
            Err(_) => return self.draw_pad("Please try again."),
            Ok(Check::Denied { .. }) => return self.draw_pad("That isn't the PIN."),
            Ok(Check::Passed) => {}
        }
        let mut s = self.state.borrow_mut();
        let Some(q) = &mut s.pad.question else { return };
        if let Phase::Current { remove } = q.phase {
            if !remove {
                q.phase = Phase::New;
                q.text = NEW.into();
                drop(s);
                return self.draw_pad("");
            }
            if self.ui.saved().edit(|_, store| child::clear_pin(store)).is_err() {
                drop(s);
                return self.draw_pad("Please try again.");
            }
        }
        drop(s);
        self.dismiss_pad(true, true);
    }

    pub(super) fn owner(&self) -> Option<child::Owner> {
        let session = self.ui.saved().active();
        let store = self.ui.saved().store.borrow();
        if !child::leaving_needs_pin(&store, session.as_ref()) { return None; }
        child::Owner::capture(&store, session.as_ref())
    }

    fn explain_recovery(&self) {
        {
            let mut s = self.state.borrow_mut();
            s.pad.serial += 1;
            s.pad.explaining = true;
        }
        let row = self.ui.saved().selected().ok().flatten().unwrap_or_default();
        let name = rows(&row["accounts"]).iter().find(|a| a["id"] == row["activeAccountId"])
            .and_then(|a| a["username"].as_str()).filter(|s| !s.is_empty() && self.owner().is_some())
            .unwrap_or("your account");
        let place = row["name"].as_str().map(|n| format!(" on {n}")).unwrap_or_default();
        self.put(json!({"kind":"ask","over":true,"title":"Forgot the PIN?",
            "text":format!("To remove this TV’s PIN, confirm {name}{place}. Use your password or a device already signed in to that account."),
            "actions":[["Enter PIN","padAgain"],["Sign in again","padSignIn"]]}));
    }

    fn recover(&self) {
        let Some(owner) = self.owner() else {
            return self.offer_return();
        };
        let url = owner.server_url().to_owned();
        let watching = self.ui.saved().active().is_some_and(|v| !text(&v,"profileId").is_empty());
        {
            let mut s = self.state.borrow_mut();
            s.recovery = Some(Rc::new(owner));
            if s.front["kind"] == "none" && watching { s.may_return = true; }
        }
        self.ui.close();
        self.sign_in(&url, true, "Sign in to the same account again, and the children's PIN is removed from this TV.");
    }
}

const NEW: &str = "Set a four-digit PIN. You’ll need it to leave a child’s profile.";
impl Entry {
    // After restarting on a signed-out destination the in-memory Back
    // target is gone. A marker may suggest a destination, never authorise
    // a reset, restore an adult, or displace an open account.
    fn return_target(&self) -> Option<(String, String)> {
        if self.ui.saved().active().is_some() || !self.needs_pin() { return None; }
        let held = child::held_by(&self.ui.saved().store.borrow())?;
        let url = text(&held, "serverUrl").trim().trim_end_matches('/');
        let user = text(&held, "userId");
        if url.is_empty() || user.is_empty() { return None; }
        let servers = self.ui.saved().edit(|r,s| r.all(s)).ok()?;
        let mut candidates = servers.iter().filter(|r| text(r,"url").trim().trim_end_matches('/') == url);
        let row = candidates.next()?;
        let server = row["id"].as_str()?;
        if candidates.next().is_some() || servers.iter().filter(|r| r["id"] == server).count() != 1 { return None; }
        let accounts = rows(&row["accounts"]);
        let mut matches = accounts.iter().filter(|a| a["userId"] == user);
        let target = matches.next()?;
        let account = target["id"].as_str()?;
        if matches.next().is_some() || accounts.iter().filter(|a| a["id"] == account).count() != 1 { return None; }
        if target.get("session").is_some_and(|v| !profile::childs_app(v) && !text(v,"profileId").is_empty()) {
            return None;
        }
        let current = self.destination()?;
        if current.server == server && current.account.as_ref().and_then(Value::as_str) == Some(account) {
            return None;
        }
        Some((server.into(), account.into()))
    }

    fn offer_return(&self) {
        let Some(target) = self.return_target() else {
            return self.ui.notice("The PIN is unchanged. Confirm the original account.");
        };
        let destination = self.destination();
        self.panel(json!({"title":"Return to the original account?",
            "text":"The PIN is unchanged. Return to the locked household to confirm its account.",
            "lines":[{"label":"Cancel"},{"label":"Return to account"}]}), move |app,n| {
            app.ui.close();
            if n != 1 || app.destination() != destination || app.return_target().as_ref() != Some(&target) { return; }
            let result = app.ui.saved().edit(|reg,store| {
                reg.activate_account(store, &target.0, &target.1, Selection::Restore, app.ui.now())
            });
            if !matches!(result, Ok(Some(_))) { return app.ui.notice(RETRY); }
            app.reset();
            app.wait("Loading profiles");
            if app.owner().is_some() { app.recover(); } else { app.begin(""); }
        }, |app| app.ui.close());
    }
}
