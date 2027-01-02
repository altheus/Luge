// The adult's PIN belongs to the source household. Verify it before moving
// to the selected server, and never install its token as the active profile.
use super::*;

pub(in crate::runtime::entry) struct Question {
    owner: Departure,
    who: Session,
    adult: Value,
    server: Server,
    root: bool,
}

pub(in crate::runtime::entry) struct Permit {
    source: Destination,
    pub(in crate::runtime::entry) target: Departure,
}

impl Permit {
    fn current(&self, app: &Entry) -> bool {
        if self.target != app.departure() { return false; }
        let Ok(all) = app.ui.saved().edit(|r,s| r.all(s)) else { return false };
        let Some(row) = all.iter().find(|r| r["id"] == self.source.server && r["url"] == self.source.url) else { return false };
        let Some(account) = rows(&row["accounts"]).iter().find(|a| a.get("id") == self.source.account.as_ref()) else { return false };
        let session = &account["session"];
        session.is_object() && self.source.login.is_some() && app.saved_login(row,account) == self.source.login
            && session.get("profileId") == self.source.profile.as_ref()
            && session.get("profileToken") == self.source.proof.as_ref()
    }
}

fn adults(people: &[Value]) -> Vec<Value> {
    people.iter().filter(|p| p["isChild"] == false && p["hasPin"] == true && !text(p,"id").is_empty()
        && people.iter().filter(|q| q["id"] == p["id"]).count() == 1).cloned().collect()
}

impl Entry {
    pub(in crate::runtime::entry) fn network_scope(&self) -> bool {
        if self.moving() || account::network_disabled(&self.ui.saved().store.borrow()) { return false; }
        if let Some(session) = self.ui.saved().active() {
            return session["profileIsChild"] == false && session["temporary"] != true;
        }
        let state = self.state.borrow();
        if let Some(permit) = &state.network_permit { return permit.current(self); }
        // An expired login cannot verify an adult. The TV PIN approves
        // navigation only, including after switching to a new address.
        if child::held_by(&self.ui.saved().store.borrow()).is_some() { return false; }
        state.restricted_origin.map_or_else(|| {
            // A restarted unsigned selector can still belong to a saved
            // restricted household. Do not infer adult status from absence.
            self.ui.saved().edit(|r,s| r.all(s)).is_ok_and(|all| all.iter().all(|row|
                rows(&row["accounts"]).iter().all(|a| !a["session"].is_object()
                    || a["session"]["profileIsChild"] == false)))
        }, |blocked| !blocked)
    }

    pub(super) fn find_adults(&self, root: bool) {
        if account::network_disabled(&self.ui.saved().store.borrow()) { return; }
        let Ok(who) = self.ui.session() else { return };
        if who.temporary() || who.fields()["profileIsChild"] == false { return; }
        let revision = self.ui.current_panel();
        let owner = self.departure();
        let app = self.clone();
        self.ui.spawn(async move {
            let current = || app.departure() == owner && app.ui.current_panel() == revision && !app.locked();
            if !current() { return; }
            let Ok(data) = app.ui.client().guarded(&who,"profiles",json!({}),&current).await else { return };
            let options = adults(rows(&data));
            if current() && !options.is_empty() { app.account_menu(root,&options); }
        });
    }

    pub(super) fn adult_question(&self, adult: Value, server: Server, root: bool, error: &str) {
        let Ok(who) = self.ui.session() else { return };
        if who.temporary() || !server.current(self) || self.locked() { return; }
        self.advance();
        let owner = self.departure();
        self.draw(json!({"kind":"pin","title":adult["name"],"chosen":adult["id"],"error":error,
            "text":self.ui.language().word(crate::localize::Key::CommonSignIn)}));
        self.state.borrow_mut().network_question = Some(Question { owner, who, adult, server, root });
    }

    pub(in crate::runtime::entry) fn adult_answer(&self, digits: Option<&str>) {
        let Some(Question {owner,who,adult,server,root}) = self.state.borrow_mut().network_question.take() else { return };
        if owner != self.departure() || self.ui.client().check(&who).is_err() { return self.restart(); }
        let Some(pin) = digits else { return self.choose("") };
        if pin.len()!=4 || !pin.bytes().all(|b| b.is_ascii_digit()) { return self.choose(""); }
        let Some(source) = owner.destination else { return };
        let args = json!({"id":adult["id"],"pin":pin});
        self.advance();
        self.wait(self.ui.language().word(crate::localize::Key::CommonLoading));
        let visit = self.departure();
        let epoch = self.state.borrow().network_epoch;
        let app = self.clone();
        self.ui.spawn(async move {
            let current = || epoch == app.state.borrow().network_epoch && visit == app.departure() && server.current(&app) && !app.locked() &&
                app.ui.client().check(&who).is_ok() && !app.awaiting_storage();
            let verified = app.ui.client().guarded(&who,"verifyPin",args,&current).await;
            if !current() { return; }
            if !matches!(verified, Ok(Value::String(ref token)) if !token.is_empty()) {
                return app.adult_question(adult,server,root,"Couldn't verify the PIN.");
            }
            let fresh = app.ui.client().guarded(&who,"profiles",json!({}),&current).await;
            if !current() { return; }
            if !fresh.is_ok_and(|v| adults(rows(&v)).iter().any(|a| a["id"] == adult["id"])) { return app.choose(""); }
            let target = server.id.clone();
            app.choose_account(Pick::Add(server),root);
            let destination = app.departure();
            if destination.destination.as_ref().is_some_and(|d| d.server == target && !d.live)
                && app.state.borrow().front["kind"] == "code" {
                app.state.borrow_mut().network_permit = Some(Permit {source,target:destination});
            }
        });
    }
}
