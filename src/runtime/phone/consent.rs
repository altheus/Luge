use super::*;

#[derive(Default)]
pub(super) struct Questions {
    panel: u64,
    pair: Option<Prompt>,
    permit: Option<Prompt>,
}

struct Prompt {
    ticket: Rc<()>,
    id: Option<u64>,
}

#[derive(Clone, Copy)]
enum Kind { Pair, Permit }

impl Questions {
    fn slot(&mut self, kind: Kind) -> &mut Option<Prompt> {
        match kind { Kind::Pair => &mut self.pair, Kind::Permit => &mut self.permit }
    }
}

fn display_name(name: &str) -> String {
    let clean: String = name.chars().map(|c| if c.is_ascii_control() { ' ' } else { c }).collect();
    let clean = clean.trim();
    if clean.is_empty() { return "Phone".into(); }
    if clean.chars().count() > 32 { clean.chars().take(31).chain(['…']).collect() }
    else { clean.into() }
}

impl Phone {
    fn cancel(&self, kind: Kind) {
        let prompt = self.state.borrow_mut().consent.slot(kind).take();
        // Withdrawal can synchronously reply. Retire our ticket first.
        if let Some(id) = prompt.and_then(|p| p.id) { self.host.withdraw_pin(id); }
    }

    pub(super) fn cancel_permit(&self) { self.cancel(Kind::Permit); }

    fn cancel_pair(&self) {
        let panel = std::mem::take(&mut self.state.borrow_mut().consent.panel);
        if panel != 0 && panel == self.ui.current_panel() { self.ui.close(); }
        self.cancel(Kind::Pair);
    }

    pub(super) fn cancel_questions(&self) {
        self.cancel_permit();
        self.cancel_pair();
    }

    fn prompt(&self, viewer: Viewer, kind: Kind, words: String, reply: Value) {
        let ticket = Rc::new(());
        *self.state.borrow_mut().consent.slot(kind) = Some(Prompt { ticket: ticket.clone(), id: None });
        let (weak, mine) = (self.weak.clone(), ticket.clone());
        let answer = Rc::new(move |passed: bool| {
            let Some(app) = weak.upgrade() else { return };
            {
                let mut s = app.state.borrow_mut();
                let slot = s.consent.slot(kind);
                if !slot.as_ref().is_some_and(|p| Rc::ptr_eq(&p.ticket, &mine)) { return; }
                *slot = None;
            }
            let mut answer = reply.clone();
            answer["ok"] = (passed && app.current(&viewer) && app.locked()).into();
            app.host.phones(answer);
        });
        let id = self.host.request_pin(&words, answer.clone());
        if id.is_none() { answer(false); }
        if let Some(p) = self.state.borrow_mut().consent.slot(kind).as_mut().filter(|p| Rc::ptr_eq(&p.ticket, &ticket)) {
            p.id = id;
        }
    }

    pub(super) fn permit(&self, message: &Value) {
        self.cancel_permit();
        let Some(n) = message["n"].as_u64() else { return };
        let mut reply = json!({"do":"permitted","n":n,"ok":false});
        let Some(viewer) = self.viewer() else { return self.host.phones(reply) };
        if !self.locked() {
            reply["ok"] = true.into();
            return self.host.phones(reply);
        }
        let name = display_name(text(message, "name"));
        self.prompt(viewer, Kind::Permit,
            format!("Allow {name} to play from a different profile? Enter the children's PIN."), reply);
    }

    pub(super) fn ask(&self, message: &Value) {
        self.cancel_pair();
        let id = text(message, "id");
        if id.is_empty() { return; }
        let Some(n) = message["n"].as_u64() else { return };
        let device = display_name(text(message, "name"));
        if message["pin"] == true {
            let reply = json!({"do":"pairPin","id":id,"n":n,"ok":false});
            let Some(viewer) = self.viewer().filter(|_| self.locked()) else { return self.host.phones(reply) };
            return self.prompt(viewer, Kind::Pair,
                format!("To remember {device} on this TV, enter the children's PIN."), reply);
        }
        let Some(viewer) = self.viewer() else {
            return self.host.phones(json!({"do":"answer","id":id,"n":n,"word":"dismiss"}));
        };
        let (weak, id) = (self.weak.clone(), id.to_owned());
        let say = Rc::new(move |word: &str| {
            let Some(app) = weak.upgrade() else { return };
            let panel = std::mem::take(&mut app.state.borrow_mut().consent.panel);
            if panel == 0 || app.ui.current_panel() != panel { return; }
            app.ui.close();
            let word = if word != "allow" { word }
                else if !app.current(&viewer) { "dismiss" }
                else {
                    // Send the latest lock state before native consent.
                    app.viewer_for();
                    if app.current(&viewer) { "allow" } else { "dismiss" }
                };
            app.host.phones(json!({"do":"answer","id":id,"n":n,"word":word}));
        });
        let back = say.clone();
        let rev = self.ui.panel(json!({
            "title":format!("Allow {device} to control this TV?"),
            "text":"This phone will be able to start and control playback. You can remove it in Settings.",
            "at":1,"resetFocus":true,"lines":[{"label":"Allow"},{"label":"Don't allow"}]
        }), move |index| say(if index == 0 { "allow" } else { "refuse" }),
            Some(Rc::new(move || back("dismiss"))));
        self.state.borrow_mut().consent.panel = rev;
    }
}
