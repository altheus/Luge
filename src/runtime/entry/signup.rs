use super::*;
use signin::Login;

type Draft = Rc<RefCell<Form>>;

#[derive(Default)]
pub(super) struct Form {
    pub(super) first: bool,
    pub(super) fields: [String; 4],
    at: usize,
    busy: bool,
    error: String,
}

const LABELS: [&str; 4] = ["Username", "Email", "Password", "Invite code"];

impl Form {
    fn title(&self) -> &'static str {
        if self.first { "Set up your server" } else { "Create your account" }
    }

    pub(super) fn wrong(&self) -> Option<(usize, &'static str)> {
        let [name, email, password, invite] = &self.fields;
        let size = |v: &str| v.chars().count();
        let email = email.trim();
        if !(1..=254).contains(&size(name.trim())) {
            Some((0, "Enter a username of up to 254 characters."))
        } else if size(email) > 254 || email.chars().any(char::is_whitespace)
            || !email.split_once('@').is_some_and(|(a,b)| !a.is_empty() && !b.is_empty() && !b.contains('@')) {
            Some((1, "Check the email address."))
        } else if size(password) < 8 {
            Some((2, "Use at least 8 characters for your password."))
        } else if password.len() > 72 {
            Some((2, "Use at most 72 UTF-8 bytes for your password."))
        } else if !self.first && !(1..=128).contains(&size(invite.trim())) {
            Some((3, "Enter the invite code from your server."))
        } else { None }
    }

    pub(super) fn args(&self) -> Value {
        let [username,email,password,invite] = &self.fields;
        let mut args = json!({"username":username.trim(),"email":email.trim(),"password":password});
        if !self.first { args["invite"] = invite.trim().into(); }
        args
    }

    fn panel(&self) -> Value {
        let mut lines: Vec<_> = LABELS.iter().take(if self.first { 3 } else { 4 }).enumerate()
            .map(|(i,label)| {
                let value = if i >= 2 { "•".repeat(self.fields[i].encode_utf16().count().min(12)) }
                    else { self.fields[i].clone() };
                json!({"label":label,"value":value,"more":true})
            }).collect();
        lines.push(json!({"label":if self.busy {"Creating account…"} else {"Create account"}}));
        lines.push(json!({"label":if self.first {"Change server"} else {"Sign in instead"}}));
        let words = if !self.error.is_empty() { self.error.as_str() }
            else if self.first { "The first account you create will be the server administrator." }
            else { "Use your invitation to create a Silo account." };
        json!({"title":self.title(),"at":self.at,"text":words,"lines":lines})
    }
}

impl Entry {
    pub(super) fn new_account(&self, url: &str, first: bool) {
        self.advance();
        let Some(target) = self.destination().filter(|d| d.url == url) else { return self.restart() };
        self.wait("");
        self.signup(target, Rc::new(RefCell::new(Form { first, ..Default::default() })));
    }

    fn signup(&self, dest: Destination, draft: Draft) {
        if self.destination().as_ref() != Some(&dest) { return; }
        let first = draft.borrow().first;
        let last = if first { 3 } else { 4 };
        let page = draft.borrow().panel();
        let (back, target) = (draft.clone(), dest.clone());
        self.panel(page, move |app, n| {
            if draft.borrow().busy || app.destination().as_ref() != Some(&dest) { return; }
            draft.borrow_mut().at = n;
            app.ui.close();
            if n < last {
                let mut page = json!({"title":draft.borrow().title(),"text":LABELS[n],"secret":n>=2,"label":"Done"});
                if n < 2 { page["value"] = json!(draft.borrow().fields[n]); }
                let (draft, dest) = (draft.clone(), dest.clone());
                app.type_line(page, move |app, answer| {
                    if app.destination().as_ref() != Some(&dest) { return app.restart(); }
                    if let Some(value) = answer {
                        let mut form = draft.borrow_mut();
                        form.fields[n] = value;
                        form.error.clear();
                        form.at = n + 1;
                    }
                    app.wait("");
                    app.signup(dest, draft);
                });
            } else if n == last || first {
                let creating = n == last;
                let (on_yes, on_no, target, original) = (draft.clone(), draft.clone(), dest.clone(), dest.clone());
                app.leave_or(if creating { "create an account" } else { "change server" }, move |app| {
                    if app.destination().as_ref() != Some(&target) { return app.restart(); }
                    if creating { return app.create_account(target, on_yes); }
                    let correct = app.ui.saved().selected().ok().flatten()
                        .filter(|row| rows(&row["accounts"]).is_empty()).map(|_| target.server);
                    app.ask_server(&target.url, "", correct);
                }, move |app| app.signup(original, on_no));
            } else { app.current_code(false); }
        }, move |app| {
            if !first && !back.borrow().busy && app.destination().as_ref() == Some(&target) {
                app.ui.close();
                app.current_code(false);
            }
        });
    }

    fn create_account(&self, dest: Destination, draft: Draft) {
        let Some(login) = Login::capture(self) else { return };
        let invalid = draft.borrow().wrong();
        if let Some((at,error)) = invalid {
            draft.borrow_mut().at = at;
            draft.borrow_mut().error = error.into();
            return self.signup(dest, draft);
        }
        let (first, args) = {
            let mut form = draft.borrow_mut();
            if form.busy { return; }
            form.busy = true;
            form.error.clear();
            (form.first, form.args())
        };
        self.signup(dest.clone(), draft.clone());
        let next = self.clone();
        self.ui.spawn(async move {
            if !login.current(&next) { return; }
            let op = if first { "setup" } else { "signup" };
            let answer = next.ui.client().public(&dest.url, op, args).await;
            if let Err(error) = answer.and_then(|grant| next.signed_in(&login, &grant)) {
                if !login.current(&next) { return; }
                draft.borrow_mut().busy = false;
                draft.borrow_mut().error = error.refusal(if first {
                    "Couldn't set up the server."
                } else { "Couldn't create the account." });
                next.signup(dest, draft);
            }
        });
    }
}
