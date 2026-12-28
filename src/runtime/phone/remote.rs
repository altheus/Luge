use super::*;
use std::collections::{BTreeMap, BTreeSet};

struct Loan {
    who: Session,
    // Closed retires commands. Stopped retires the native request lane.
    pending_stops: BTreeSet<u64>,
    announced: BTreeSet<u64>,
    returning: bool,
}

#[derive(Clone)]
struct Player {
    n: u64,
    who: Session,
}

#[derive(Default)]
pub(super) struct Remote {
    loans: BTreeMap<u64, Loan>,
    player: Option<Player>,
    last_loan: u64,
}

impl Remote {
    fn key(&self, who: &Session) -> Option<u64> {
        self.loans.iter().find(|(_, loan)| loan.who.same_login(who)).map(|(&key, _)| key)
    }
}

fn grant(message: &Value) -> Option<Value> {
    // Only the existing native handoff verifier emits lend. It checks
    // temporary, expiry, server, viewer and the approved offer first.
    if message.get("temporary").is_some_and(|flag| flag != true) { return None; }
    let server = text(message, "serverUrl");
    client::root(server).ok()?;
    for field in ["profileId", "userId"] {
        let id = text(message, field);
        if id.trim().is_empty() || id.chars().any(char::is_control) { return None; }
    }
    for field in ["accessToken", "refreshToken", "profileToken"] {
        if !crate::silo::token(text(message, field)) { return None; }
    }
    Some(json!({
        "serverUrl":server, "userId":message["userId"], "username":text(message,"username"),
        "profileId":message["profileId"], "profileToken":message["profileToken"],
        "profileMetadataLoaded":true, "temporary":true,
        "accessToken":message["accessToken"], "refreshToken":message["refreshToken"]
    }))
}

impl Phone {
    pub(super) fn lend(&self, message: &Value) {
        let Some(key) = message["lent"].as_u64().filter(|n| *n > 0) else { return };
        {
            let mut s = self.state.borrow_mut();
            if key <= s.remote.last_loan { return; }
            s.remote.last_loan = key;
        }
        let Some(mut data) = grant(message) else {
            return self.host.phones(json!({"do":"refused","n":key}));
        };
        let viewer = self.viewer().filter(|v| {
            // Phones trims final separators for the handoff transport.
            v.who.server().trim().trim_end_matches('/') == text(&data,"serverUrl")
        });
        if let Some(viewer) = viewer {
            data["serverUrl"] = viewer.who.server().into();
            let weak = self.weak.clone();
            let refused = Rc::new(move || {
                if let Some(app) = weak.upgrade() {
                    app.host.phones(json!({"do":"refused","n":key}));
                }
            });
            if let Ok(who) = self.ui.client().loan(data.clone(), refused) {
                let loan = Loan { who, pending_stops: BTreeSet::new(), announced: BTreeSet::new(), returning: false };
                self.state.borrow_mut().remote.loans.insert(key, loan);
                return;
            }
        }
        // A late approval can arrive after expiry or a server switch.
        // Return it only to its issuer, never through the saved-login API.
        let weak = self.weak.clone();
        self.ui.spawn(async move {
            if let Some(app) = weak.upgrade() {
                let _ = app.ui.client().return_unused_loan(&data).await;
            }
        });
        self.host.phones(json!({"do":"refused","n":key}));
        if self.viewer().is_none() { self.away(); }
    }

    pub(super) fn end(&self, message: &Value) {
        let Some(key) = message["lent"].as_u64() else { return };
        let who = {
            let mut s = self.state.borrow_mut();
            let Some(loan) = s.remote.loans.get_mut(&key) else { return };
            if loan.returning { return; }
            loan.returning = true;
            loan.who.clone()
        };
        who.end_loan();
        self.ui.end_loan(&who);
        self.host.end_loan(&who);
        // A refresh refusal can revoke the grant before this callback.
        // Match the open run by loan identity even when playing() hides it.
        if message["stop"] == true { self.host.drop_loan(&who); }
        self.finish_loan(key);
    }

    fn finish_loan(&self, key: u64) {
        let finished = {
            let mut s = self.state.borrow_mut();
            let loans = &mut s.remote.loans;
            if !loans.get(&key).is_some_and(|l| l.returning && l.pending_stops.is_empty()) { return; }
            loans.remove(&key)
        };
        if let Some(loan) = finished {
            let client = self.ui.client().clone();
            self.ui.spawn(async move {
                // Client waits for a rotation that was already in flight.
                let _ = client.return_loan(&loan.who).await;
            });
        }
    }

    pub(crate) fn opened(&self, n: u64, who: &Session, item_id: &str, snapshot: Value) {
        let lent = {
            let mut s = self.state.borrow_mut();
            let remote = &mut s.remote;
            let lent = remote.key(who);
            if let Some(key) = lent {
                let Some(loan) = remote.loans.get_mut(&key) else { return };
                if !loan.pending_stops.insert(n) || loan.returning { return; }
                loan.announced.insert(n);
            } else if who.temporary() { return; }
            remote.player = Some(Player { n, who: who.clone() });
            lent
        };
        let mut order = json!({"do":"player","n":n,"contentId":item_id,"film":snapshot,
            "profileId":who.fields()["profileId"],"userId":who.fields()["userId"]});
        if let Some(key) = lent { order["lent"] = key.into(); }
        self.host.phones(order);
    }

    pub(crate) fn closed(&self, n: u64, who: &Session) {
        let lent = {
            let mut s = self.state.borrow_mut();
            let remote = &mut s.remote;
            let current = remote.player.as_ref().is_some_and(|p| p.n == n && p.who.same_login(who));
            let lent = remote.key(who);
            // Phones counts each announced loan player. A delayed close
            // still balances that count, even after Next has opened.
            if let Some(key) = lent {
                let Some(loan) = remote.loans.get_mut(&key) else { return };
                if !loan.announced.remove(&n) { return; }
            } else if !current { return; }
            if current { remote.player = None; }
            lent
        };
        let mut order = json!({"do":"closed","n":n});
        if let Some(key) = lent { order["lent"] = key.into(); }
        self.host.phones(order);
    }

    pub(crate) fn stopped(&self, n: u64, who: &Session) {
        if !who.temporary() { return; }
        let key = {
            let mut s = self.state.borrow_mut();
            let Some(key) = s.remote.key(who) else { return };
            if let Some(loan) = s.remote.loans.get_mut(&key) { loan.pending_stops.remove(&n); }
            key
        };
        self.finish_loan(key);
    }

    fn playing(&self) -> Option<Player> {
        let player = self.state.borrow().remote.player.clone()?;
        let who = self.host.playing()?;
        (player.who.same_login(&who) && self.ui.client().check(&player.who).is_ok()).then_some(player)
    }

    pub(super) fn look(&self) {
        let Some(player) = self.playing() else { return };
        if let Some(film) = self.host.snapshot() {
            self.host.phones(json!({"do":"film","n":player.n,"film":film}));
        }
    }

    pub(super) fn command(&self, message: &Value) {
        let Some(n) = message["n"].as_u64() else { return };
        let command = &message["command"];
        let failure = |code: &str, words: &str| self.host.phones(json!({"do":"did","n":n,"code":code,"message":words}));
        if self.playing().is_none() { return failure("player_not_ready", "Nothing is playing on the TV."); }
        if !text(command,"sessionId").is_empty() &&
            !self.host.snapshot().is_some_and(|snapshot| snapshot["sessionId"] == command["sessionId"]) {
            return failure("command_failed", "Playback changed.");
        }
        match self.host.command(command) {
            Ok(()) => self.host.phones(json!({"do":"did","n":n})),
            Err(why) => failure("command_failed", &why),
        }
    }

    pub(super) fn launch(&self, message: &Value) {
        let Some(n) = message["n"].as_u64() else { return };
        let fail = move |app: &Phone, e: Error| {
            app.host.phones(json!({"do":"failed","n":n,"message":e.text("The TV could not play that title.")}));
        };
        let Some(viewer) = self.viewer() else {
            return fail(self, Error::Plain("Select a TV profile before connecting."));
        };
        let who = if message["lent"].is_null() { viewer.who.clone() } else {
            let guest = message["lent"].as_u64().and_then(|k| {
                self.state.borrow().remote.loans.get(&k).filter(|l| !l.returning).map(|l| l.who.clone())
            });
            let Some(who) = guest else { return fail(self, Error::Plain("Reconnect the phone to use its profile.")) };
            who
        };
        let id = text(message,"contentId").to_owned();
        let library = match &message["libraryId"] {
            Value::String(s) => Some(s.clone()),
            Value::Number(n) => Some(n.to_string()),
            Value::Null => None,
            _ => return fail(self, Error::invalid()),
        };
        let start = if message["from"].is_null() { Value::Null } else { json!({"seek":message["from"]}) };
        let choices = message.get("choices").cloned().unwrap_or_else(|| json!({}));
        let weak = self.weak.clone();
        self.ui.spawn(async move {
            let Some(app) = weak.upgrade() else { return };
            let current = || app.current(&viewer) && app.ui.client().check(&who).is_ok();
            if !current() { return fail(&app, Error::Changed); }
            let item = titles::get_catalog_item(app.ui.client(), &who, &id, library.as_deref()).await;
            if who.ended() { return fail(&app, Error::Plain("Reconnect the phone to use its profile.")); }
            if !current() { return fail(&app, Error::Plain("The TV switched profiles. Reconnect your phone.")); }
            let item = match item {
                Ok(item) if !id.is_empty() && item["Id"] == id => item,
                Ok(_) => return fail(&app, Error::invalid()),
                Err(e) => return fail(&app, e),
            };
            app.viewer_for();
            if !current() || !app.host.phone_ready(n) {
                return fail(&app, Error::Plain("That play request ended. Try again."));
            }
            if let Some(words) = app.ui.watches().audio_refusal(&who, &item) {
                return fail(&app, Error::Plain(words));
            }
            app.host.drop_play(false);
            if current() { app.host.start(who, item, start, choices); }
            else { fail(&app, Error::Changed); }
        });
    }
}
