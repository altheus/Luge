// The recovery flag contains only the fingerprints of original household identities. A second
// move must never promote the replacement server to a trusted household.
use super::*;

const RETIRED: &str = "luge-retired-households-v1";

pub(crate) fn network_disabled(store: &Store) -> bool { store.get(RETIRED).is_some() }

fn fingerprint(origin: &str, user: &str) -> String {
    super::super::isolation::fingerprint(&[RETIRED,address(origin),user])
}

impl Registry {
    pub(crate) fn with_credentials<T>(&mut self, grant: &Value, work: impl FnOnce(&mut Self) -> T) -> T {
        self.credentials = text(grant,"serverUrl").zip(text(grant,"userId"))
            .map(|(origin,user)| fingerprint(origin,user));
        let result = work(self);
        self.credentials = None;
        result
    }

    pub(super) fn restoring(&self, store: &Store) -> bool {
        let Some(owner) = &self.credentials else { return false };
        let Some(saved) = store.get(RETIRED) else { return false };
        let Ok(owners) = serde_json::from_str::<BTreeSet<String>>(&saved) else { return false };
        owners.contains(owner)
    }

    pub(super) fn restore_network(store: &mut Store, edits: &str) -> bool {
        store.commit_account_with(edits, |draft| { draft.remove(RETIRED); true })
    }

    pub(crate) fn relocate(&mut self, store: &mut Store, grant: &Value, now: u64) -> Result<()> {
        super::super::child::validate_login(grant)?;
        if !grant["profileId"].is_null() || !grant["profileToken"].is_null() || store.provisional()
            || ["refreshToken","accessToken"].iter().any(|key| text(grant,key).is_none_or(|v| v.trim().is_empty())) {
            return Err(Error::InvalidIdentity);
        }
        let user = text(grant,"userId").ok_or(Error::InvalidIdentity)?;
        let url = text(grant,"serverUrl").ok_or(Error::InvalidIdentity)?;
        let mut rows = self.read(store)?;
        let mut owners = BTreeSet::new();
        for row in &mut rows {
            let origin = address(text(row,"url").ok_or(Error::InvalidRegistry)?).to_owned();
            remove(row,"session");
            for account in row["accounts"].as_array_mut().ok_or(Error::InvalidRegistry)? {
                let id = text(account,"userId").ok_or(Error::InvalidRegistry)?.to_owned();
                if remove(account,"session").is_some() { owners.insert(fingerprint(&origin,&id)); }
            }
        }
        let i = server(&mut rows,url,None,now)?;
        let row = &mut rows[i];
        let n = match account_index(row,Some(user)) {
            Some(n) => n,
            None => {
                let list = row["accounts"].as_array_mut().ok_or(Error::InvalidRegistry)?;
                list.push(json!({"id":identify("acct")?, "userId":user}));
                list.len()-1
            }
        };
        let mut session = grant.clone();
        forget_profile(&mut session);
        session["accessToken"] = json!("");
        let account = &mut row["accounts"][n];
        if let Some(name) = text(grant,"username") { account["username"] = name.into(); }
        account["session"] = session;
        let active = mark_selected(row,Some(n),now)?;
        let key = slot(row,&row["accounts"][n]).ok_or(Error::InvalidIdentity)?;
        let edits = json!([[SERVERS,json!(rows).to_string()],[SELECTED,active],["silo-webos-child-held-v1",null]]);
        let retained = store.get(RETIRED).unwrap_or_else(|| json!(owners).to_string());
        if !store.commit_account_with(&edits.to_string(), |draft| {
            draft.set(RETIRED.into(),retained);
            for k in draft.keys() {
                if k.starts_with("silo-webos-pairing-v1:") || k=="silo-username" { draft.remove(&k); }
            }
            crate::phones::retire_access(draft)
        }) {
            store.require_restart();
            return Err(Error::Save);
        }
        *self = Self::default();
        self.remember(key,text(grant,"accessToken"));
        Ok(())
    }
}

impl Registry {
    // Capture the active viewer before removing the slot, while the
    // session or its held owner can still identify a child household.
    pub(super) fn departing_child(&mut self, store: &Store, url: &str,
                                  departed: &[(String,Vec<String>)]) -> Result<Option<String>> {
        let Some(row) = self.active(store)? else { return Ok(None) };
        if text(&row,"url").map(address) != Some(address(url)) { return Ok(None); }
        let Some(n) = account_index(&row,None) else { return Ok(None) };
        let user = text(&row["accounts"][n],"userId").ok_or(Error::InvalidRegistry)?;
        if !departed.iter().any(|(id,_)| id==user) { return Ok(None); }
        let session = &row["session"];
        let held = super::super::child::held_by(store).is_some_and(|owner|
            text(&owner,"serverUrl").map(address)==Some(address(url)) && owner["userId"]==user);
        Ok((profile::childs_app(session) || (text(session,"profileId").is_none() && held))
            .then(|| fingerprint(url,user)))
    }

    pub(super) fn hold_network(draft: &mut Store, owner: String) {
        // A later child sign-out must not make a replacement server
        // authoritative for an earlier household.
        if !network_disabled(draft) { draft.set(RETIRED.into(),json!([owner]).to_string()); }
    }
}
