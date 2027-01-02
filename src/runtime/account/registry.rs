use super::{address, child::Hold, commit, profile, remove, temporary, text, Error, Result};
use crate::store::Store;
use serde_json::{json, Value};
use std::{collections::{BTreeSet, HashMap, HashSet}, rc::{Rc, Weak}};

mod relocate;
pub(crate) use relocate::network_disabled;

const SERVERS: &str = "silo-webos-servers-v1";
const SELECTED: &str = "silo-webos-active-server-v1";

// Keep the local ids AND the original address. Two servers may have the
// same user id. A forgotten account may later be added under a new id.
type Slot = [String; 4];

fn slot(row: &Value, account: &Value) -> Option<Slot> {
    Some([
        text(row, "id")?.into(),
        text(row, "url")?.into(),
        text(account, "id")?.into(),
        text(account, "userId")?.into(),
    ])
}

struct Pending {
    // The disk grant before the first failed update, even after N rotations.
    before: Option<Value>,
    refresh: Option<String>,
}

#[derive(Default)]
struct Installed {
    marker: Rc<()>,
    // IDs only. Neither tiles nor their signed images survive a wake.
    profile_ids: BTreeSet<String>,
}

#[derive(Default)]
pub(crate) struct Registry {
    bearers: HashMap<Slot, String>,
    // Viewer resets discard idle client logins. A saved sign-in lasts
    // through those resets and token rotation, but not a fresh login.
    lifetimes: HashMap<Slot, Installed>,
    deferred: HashMap<Slot, Pending>,
    retry_after: u64,
    credentials: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Selection {
    Restore,
    ChooseProfile,
    ChooseAfterPin,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[must_use]
pub(crate) enum Renewal {
    Obsolete,
    Saved,
    // Surface the corresponding host notice once, never on a retry.
    DeferredRenewal,
    DeferredExpiry,
}

fn identify(kind: &str) -> Result<String> {
    let mut random = [0; 16];
    getrandom::fill(&mut random).map_err(|_| Error::Random)?;
    Ok(format!("{kind}-{}", data_encoding::HEXLOWER.encode(&random)))
}

fn server_name(url: &str) -> Result<String> {
    // The client has already validated the server address. Preserve its
    // path and case in storage. Only the generated label uses the host.
    let (_, rest) = url.split_once("://").ok_or(Error::InvalidIdentity)?;
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = if host.starts_with('[') {
        &host[..=host.find(']').ok_or(Error::InvalidIdentity)?]
    } else {
        host.split(':').next().unwrap_or("")
    };
    if host.is_empty() || host.contains('@') {
        return Err(Error::InvalidIdentity);
    }
    Ok(host.to_lowercase())
}

fn find_server(rows: &[Value], url: &str) -> Option<usize> {
    rows.iter().position(|row| text(row, "url").map(address) == Some(address(url)))
}

fn server(rows: &mut Vec<Value>, url: &str, name: Option<&str>, now: u64) -> Result<usize> {
    let url = address(url);
    let name = name.filter(|s| !s.is_empty());
    if let Some(i) = find_server(rows, url) {
        if let Some(name) = name {
            rows[i]["name"] = json!(name);
        }
        return Ok(i);
    }
    let label = match name {
        Some(label) if !url.is_empty() => label.to_owned(),
        _ => server_name(url)?,
    };
    rows.push(json!({"id":identify("srv")?, "url":url, "name":label,
        "accounts":[], "lastUsedAt":now}));
    Ok(rows.len() - 1)
}

// The only conversion of the rollback file. Never use a projected session
// to rebuild a stored row. In particular, keep opaque sessions and fields.
fn decode(store: &Store) -> Result<(Vec<Value>, bool)> {
    let mut rows: Vec<Value> = match store.get(SERVERS) {
        None => Vec::new(),
        Some(raw) => serde_json::from_str(&raw).map_err(|_| Error::InvalidRegistry)?,
    };
    let mut migrated = false;
    for row in &mut rows {
        if let Some(list) = row["accounts"].as_array() {
            if !list.iter().all(Value::is_object) {
                return Err(Error::InvalidRegistry);
            }
            continue;
        }
        if !row.is_object() || !row["accounts"].is_null() {
            return Err(Error::InvalidRegistry);
        }
        migrated = true;
        row["accounts"] = json!([]);
        if let Some(session) = remove(row, "session").filter(|s| !s.is_null()) {
            let id = format!("acct-{}", text(row, "id").ok_or(Error::InvalidRegistry)?);
            let mut account = json!({"id":id, "userId":session["userId"].as_str().unwrap_or(""),
                "username":session["username"].as_str().unwrap_or(""), "session":session});
            if let Some(used) = row.get("lastUsedAt") {
                account["lastUsedAt"] = used.clone();
            }
            row["activeAccountId"] = json!(id);
            row["accounts"] = json!([account]);
        }
    }
    Ok((rows, migrated))
}

fn accounts(row: &Value) -> &[Value] {
    row["accounts"].as_array().expect("decoded accounts")
}

fn account_index(row: &Value, user: Option<&str>) -> Option<usize> {
    let (key, value) = match user {
        Some("") => return None,
        Some(id) => ("userId", id),
        None => ("id", text(row, "activeAccountId")?),
    };
    accounts(row).iter().position(|a| text(a, key) == Some(value))
}

// Recovery and profile writes must select the very same local row that
// a URL/user lookup will edit. Ambiguous legacy rows cannot be redirected
// by array order. An expired account still has a durable local identity.
fn selected_slot(store: &Store, rows: &[Value]) -> Option<Slot> {
    let selected = store.get(SELECTED)?;
    let row = rows.iter().find(|r| r["id"] == selected)?;
    let url = address(text(row, "url")?);
    if url.is_empty() || selected.trim().is_empty()
        || rows.iter().filter(|r| r["id"] == selected || text(r, "url").map(address) == Some(url)).count() != 1 {
        return None;
    }
    let id = text(row, "activeAccountId")?;
    let account = accounts(row).iter().find(|a| a["id"] == id)?;
    let user = text(account, "userId")?;
    if id.trim().is_empty() || user.trim().is_empty()
        || accounts(row).iter().filter(|a| a["id"] == id || a["userId"] == user).count() != 1 {
        return None;
    }
    let key = slot(row, account)?;
    if !account["session"].is_null() && bound(&key, account).is_none() {
        return None;
    }
    Some(key)
}

pub(super) fn recovery_slot(store: &Store) -> Option<[String; 4]> {
    let (rows, _) = decode(store).ok()?;
    selected_slot(store, &rows)
}

fn bound<'a>(key: &Slot, account: &'a Value) -> Option<&'a Value> {
    let saved = account.get("session")?;
    (!temporary(saved) && text(saved, "userId")? == key[3]
        && address(text(saved, "serverUrl")?) == address(&key[1])).then_some(saved)
}

// Removing a live restricted profile must not leave the chooser with
// a missing marker or with a different account's recovery identity.
fn expiry_hold(store: &Store, row: &Value, account: &Value, live: &Value) -> Result<Hold> {
    if store.get(SELECTED).as_deref() == text(row, "id")
        && row["activeAccountId"] == account["id"] && profile::childs_app(live) {
        Hold::for_profile(live)
    } else {
        Ok(Hold::Keep)
    }
}

fn replace_grant(account: &mut Value, refresh: Option<&str>) {
    if let Some(refresh) = refresh {
        account["session"]["accessToken"] = json!("");
        account["session"]["refreshToken"] = json!(refresh);
    } else {
        remove(account, "session");
    }
}

fn mark_selected(row: &mut Value, index: Option<usize>, now: u64) -> Result<String> {
    if let Some(i) = index {
        let id = text(&row["accounts"][i], "id").ok_or(Error::InvalidRegistry)?.to_owned();
        row["accounts"][i]["lastUsedAt"] = json!(now);
        row["activeAccountId"] = json!(id);
    }
    row["lastUsedAt"] = json!(now);
    Ok(text(row, "id").ok_or(Error::InvalidRegistry)?.to_owned())
}

pub(super) fn forget_profile(session: &mut Value) {
    for key in ["profileId", "profileToken", "profileName", "profileAvatar",
                "profileIsChild", "profileMetadataLoaded"] {
        remove(session, key);
    }
}

impl Registry {
    fn installed(&mut self, store: &Store) -> Option<&mut Installed> {
        let rows = self.read(store).ok()?;
        let key = selected_slot(store, &rows)?;
        let row = rows.iter().find(|row| row["id"] == key[0])?;
        self.session(row, &accounts(row)[account_index(row, None)?])?;
        Some(self.lifetimes.entry(key).or_default())
    }

    /// Bind an action to a row returned by all(), including an expired
    /// entry. A fresh sign-in at the same local ID has its own marker.
    pub(crate) fn account_lifetime(&mut self, server: &Value, account: &Value) -> Option<Weak<()>> {
        Some(Rc::downgrade(&self.lifetimes.entry(slot(server, account)?).or_default().marker))
    }

    pub(crate) fn selected_lifetime(&mut self, store: &Store) -> Option<Weak<()>> {
        Some(Rc::downgrade(&self.installed(store)?.marker))
    }

    pub(super) fn known_profiles(&self, row: &Value, account: &Value) -> Option<&BTreeSet<String>> {
        Some(&self.lifetimes.get(&slot(row, account)?)?.profile_ids)
    }

    pub(crate) fn remember_profiles(&mut self, store: &Store, owner: &Weak<()>, profiles: &[Value]) {
        let Some(login) = self.installed(store) else { return };
        if !Rc::downgrade(&login.marker).ptr_eq(owner) { return; }
        login.profile_ids.extend(profiles.iter().filter_map(|p| text(p, "id"))
            .filter(|id| !id.trim().is_empty() && !id.chars().any(char::is_control))
            .map(str::to_owned));
    }

    fn remember(&mut self, slot: Slot, value: Option<&str>) {
        if let Some(token) = value.filter(|v| !v.is_empty()) {
            self.bearers.insert(slot, token.to_owned());
        } else {
            self.bearers.remove(&slot);
        }
    }

    fn overlay(&mut self, rows: &mut [Value]) {
        if self.deferred.is_empty() {
            return;
        }
        let mut obsolete: HashSet<_> = self.deferred.keys().cloned().collect();
        for row in rows {
            for i in 0..accounts(row).len() {
                let account = &row["accounts"][i];
                let Some(key) = slot(row, account) else { continue };
                let Some(pending) = self.deferred.get(&key) else { continue };
                let Some(saved) = bound(&key, account) else { continue };
                if saved.get("refreshToken") == pending.before.as_ref() {
                    obsolete.remove(&key);
                    replace_grant(&mut row["accounts"][i], pending.refresh.as_deref());
                }
            }
        }
        for key in obsolete {
            self.deferred.remove(&key);
            self.lifetimes.remove(&key);
            self.bearers.remove(&key);
        }
    }

    fn read(&mut self, store: &Store) -> Result<Vec<Value>> {
        let (mut rows, _) = decode(store)?;
        self.overlay(&mut rows);
        Ok(rows)
    }

    fn persist(&mut self, store: &mut Store, rows: &[Value], selected: Option<Option<String>>,
               hold: &Hold) -> Result<()> {
        self.persist_change(store, rows, selected, hold, None, false)
    }

    fn persist_change(&mut self, store: &mut Store, rows: &[Value], selected: Option<Option<String>>,
                            hold: &Hold, removal: Option<(&str, &[(String, Vec<String>)])>, login: bool) -> Result<()> {
        // Only strip a legacy bearer if the account can open again with
        // its refresh grant. No newly issued bearer ever enters these rows.
        let mut disk = std::borrow::Cow::Borrowed(rows);
        let mut legacy = Vec::new();
        for (i, row) in rows.iter().enumerate() {
            for (n, account) in accounts(row).iter().enumerate() {
                let Some(key) = slot(row, account) else { continue };
                let Some(saved) = bound(&key, account) else { continue };
                if text(saved, "refreshToken").is_none() {
                    continue;
                }
                if let Some(bearer) = text(saved, "accessToken") {
                    disk.to_mut()[i]["accounts"][n]["session"]["accessToken"] = json!("");
                    legacy.push((key, bearer));
                }
            }
        }
        let encoded = serde_json::to_string(disk.as_ref()).map_err(|_| Error::Save)?;
        let mut changes = vec![(SERVERS, Some(encoded))];
        if let Some(id) = selected {
            changes.push((SELECTED, id));
        }
        hold.append(&mut changes);
        if let Some((url, departed)) = removal {
            let retiring = self.departing_child(store,url,departed)?;
            // The candidate already contains the new registry. Inspect it
            // without touching the live registry's pending grant overlays.
            let edits = serde_json::to_string(&changes).map_err(|_| Error::Save)?;
            if !store.commit_account_with(&edits, |candidate| {
                if let Some(owner) = retiring { Self::hold_network(candidate,owner); }
                // Keep chooser evidence for surviving slots only. Never copy
                // bearer tokens or deferred changes into the staging registry.
                let mut after = Registry::default();
                for row in rows {
                    for account in accounts(row) {
                        let Some(key) = slot(row, account) else { continue };
                        if let Some(login) = self.lifetimes.get(&key) {
                            after.lifetimes.entry(key).or_default().profile_ids.clone_from(&login.profile_ids);
                        }
                    }
                }
                departed.iter().all(|(user, profiles)| {
                    let ids = profiles.iter().map(String::as_str).collect::<Vec<_>>();
                    after.stage_departure(candidate, url, user, &ids).is_ok()
                })
            }) { return Err(Error::Save) }
        } else if login && self.restoring(store) {
            let edits = serde_json::to_string(&changes).map_err(|_| Error::Save)?;
            if !Self::restore_network(store,&edits) { return Err(Error::Save); }
        } else if login && store.provisional() {
            let edits = serde_json::to_string(&changes).map_err(|_| Error::Save)?;
            if !store.first_login(&edits) { return Err(Error::Save) }
        } else {
            commit(store, &changes)?;
        }
        for (key, bearer) in legacy {
            self.bearers.entry(key).or_insert_with(|| bearer.to_owned());
        }
        self.deferred.clear();
        Ok(())
    }

    // A server-confirmed restriction takes effect even if the atomic
    // write failed. Stage only the two metadata fields and held marker in
    // the same dirty Store. Preserve pending rotation and expiry overlays.
    pub(super) fn defer_child(&self, store: &mut Store, next: &Value) -> Result<()> {
        let (mut rows, _) = decode(store)?;
        let key = selected_slot(store, &rows).ok_or(Error::Changed)?;
        let row = rows.iter_mut().find(|r| r["id"] == key[0]).ok_or(Error::Changed)?;
        let index = account_index(row, None).ok_or(Error::Changed)?;
        let session = &mut row["accounts"][index]["session"];
        if session["profileId"] != next["profileId"] || session.get("profileToken") != next.get("profileToken") {
            return Err(Error::Changed);
        }
        let hold = Hold::for_profile(next)?;
        session["profileIsChild"] = true.into();
        session["profileMetadataLoaded"] = true.into();
        store.set(SERVERS.into(), serde_json::to_string(&rows).map_err(|_| Error::Save)?);
        hold.defer_expiry(store);
        Ok(())
    }

    pub(crate) fn migrate_sign_ins(&mut self, store: &mut Store) -> Result<()> {
        let (mut rows, migrated) = decode(store)?;
        if migrated {
            self.overlay(&mut rows);
            self.persist(store, &rows, None, &Hold::Keep)?;
        }
        Ok(())
    }

    fn session(&self, row: &Value, account: &Value) -> Option<Value> {
        let key = slot(row, account)?;
        let saved = bound(&key, account)?;
        let bearer = self.bearers.get(&key).map(String::as_str)
            .or_else(|| text(saved, "accessToken")).unwrap_or("");
        if bearer.is_empty() && text(saved, "refreshToken").is_none() {
            return None;
        }
        let mut session = saved.clone();
        session["accessToken"] = json!(bearer);
        Some(session)
    }

    fn view(&self, mut row: Value) -> Value {
        let active = account_index(&row, None);
        remove(&mut row, "session");
        for i in 0..accounts(&row).len() {
            if let Some(session) = self.session(&row, &row["accounts"][i]) {
                if active == Some(i) {
                    row["session"] = session.clone();
                }
                row["accounts"][i]["session"] = session;
            } else {
                remove(&mut row["accounts"][i], "session");
            }
        }
        row
    }

    pub(crate) fn all(&mut self, store: &Store) -> Result<Vec<Value>> {
        let mut rows = self.read(store)?;
        rows.sort_by_key(|row| std::cmp::Reverse(row["lastUsedAt"].as_u64().unwrap_or(0)));
        Ok(rows.into_iter().map(|row| self.view(row)).collect())
    }

    pub(crate) fn saved_accounts(&mut self, store: &Store) -> Result<usize> {
        Ok(self.read(store)?.iter().map(|row| accounts(row).len()).sum())
    }

    pub(crate) fn active(&mut self, store: &Store) -> Result<Option<Value>> {
        let selected = store.get(SELECTED);
        let rows = self.read(store)?;
        Ok(selected.and_then(|id| rows.into_iter().find(|row| row["id"] == id))
            .map(|row| self.view(row)))
    }

    pub(crate) fn session_for(&mut self, store: &Store, url: &str, user: &str) -> Result<Option<Value>> {
        let rows = self.read(store)?;
        let Some(i) = find_server(&rows, url) else { return Ok(None) };
        let row = &rows[i];
        Ok(account_index(row, Some(user)).and_then(|n| self.session(row, &row["accounts"][n])))
    }

    fn select(&mut self, store: &mut Store, mut rows: Vec<Value>, i: usize,
              account: Option<usize>, mode: Selection, now: u64) -> Result<Value> {
        let row = &mut rows[i];
        let switching = store.get(SELECTED).as_deref() != text(row, "id")
            || account != account_index(row, None);
        let id = mark_selected(row, account, now)?;
        let mut hold = Hold::Keep;
        // Selecting a server alone does not choose a different account. A
        // signed-out destination cannot release a previous household either.
        if let Some(n) = account {
            if let Some(live) = self.session(row, &row["accounts"][n]) {
                hold = Hold::for_profile(&live)?;
                if mode == Selection::ChooseAfterPin && switching && text(&live, "profileId").is_none()
                    && !profile::malformed_selection(&live) {
                    hold = Hold::Release;
                }
                if mode != Selection::Restore {
                    // Edit the stored tree, never the projected runtime bearer.
                    forget_profile(&mut row["accounts"][n]["session"]);
                }
            }
        }
        self.persist(store, &rows, Some(Some(id)), &hold)?;
        Ok(self.view(rows.swap_remove(i)))
    }

    pub(crate) fn upsert(&mut self, store: &mut Store, url: &str, name: Option<&str>, now: u64) -> Result<Value> {
        let mut rows = self.read(store)?;
        let i = server(&mut rows, url, name, now)?;
        self.select(store, rows, i, None, Selection::Restore, now)
    }

    pub(crate) fn rename_server(&mut self, store: &mut Store, id: &str, url: &str,
                                before: &str, name: &str) -> Result<()> {
        let name = name.trim();
        if name.is_empty() || name.encode_utf16().count() > 80 || name.chars().any(|c| c.is_control()) {
            return Err(Error::InvalidIdentity);
        }
        let mut rows = self.read(store)?;
        let mut matching = rows.iter_mut().filter(|row| row["id"] == id || row["url"] == url);
        let row = matching.next().ok_or(Error::Changed)?;
        if matching.next().is_some() || row["id"] != id || row["url"] != url || row["name"] != before {
            return Err(Error::Changed);
        }
        if name == before { return Ok(()) }
        row["name"] = json!(name);
        self.persist(store, &rows, None, &Hold::Keep)
    }

    pub(crate) fn activate(&mut self, store: &mut Store, id: &str, now: u64) -> Result<Option<Value>> {
        let rows = self.read(store)?;
        let Some(i) = rows.iter().position(|r| r["id"] == id) else { return Ok(None) };
        self.select(store, rows, i, None, Selection::Restore, now).map(Some)
    }

    pub(crate) fn activate_account(&mut self, store: &mut Store, server_id: &str, account_id: &str,
                                   mode: Selection, now: u64) -> Result<Option<Value>> {
        let rows = self.read(store)?;
        let Some(i) = rows.iter().position(|r| r["id"] == server_id) else { return Ok(None) };
        let Some(n) = accounts(&rows[i]).iter().position(|a| a["id"] == account_id) else { return Ok(None) };
        self.select(store, rows, i, Some(n), mode, now).map(Some)
    }

    // The client has already exchanged the grant. Scope this result to its
    // exact owner, even when a different profile is now on screen.
    fn renewal(&mut self, store: &mut Store, owner: &Value, grant: Option<&Value>) -> Result<Renewal> {
        if temporary(owner) {
            return Ok(Renewal::Obsolete);
        }
        let url = text(owner, "serverUrl").ok_or(Error::InvalidIdentity)?;
        let user = text(owner, "userId").ok_or(Error::InvalidIdentity)?;
        let mut rows = self.read(store)?;
        let Some(i) = find_server(&rows, url) else { return Ok(Renewal::Obsolete) };
        let row = &rows[i];
        let Some(n) = account_index(row, Some(user)) else { return Ok(Renewal::Obsolete) };
        let account = &row["accounts"][n];
        let Some(live) = self.session(row, account) else { return Ok(Renewal::Obsolete) };
        if ["serverUrl", "userId", "accessToken", "refreshToken"].iter()
            .any(|k| live.get(*k) != owner.get(*k)) {
            return Ok(Renewal::Obsolete);
        }

        let key = slot(row, account).ok_or(Error::InvalidIdentity)?;
        let before = match self.deferred.get(&key) {
            Some(pending) => pending.before.clone(),
            None => live.get("refreshToken").cloned(),
        };
        let (access, refresh) = match grant {
            Some(pair) => (Some(text(pair, "accessToken").ok_or(Error::InvalidIdentity)?),
                           Some(text(pair, "refreshToken").ok_or(Error::InvalidIdentity)?)),
            None => (None, None),
        };
        let hold = if refresh.is_none() {
            expiry_hold(store, row, account, &live)?
        } else {
            Hold::Keep
        };
        replace_grant(&mut rows[i]["accounts"][n], refresh);
        let result = if self.persist(store, &rows, None, &hold).is_ok() {
            Renewal::Saved
        } else {
            hold.defer_expiry(store);
            self.deferred.insert(key.clone(), Pending { before, refresh: refresh.map(str::to_owned) });
            self.retry_after = 0;
            if grant.is_some() { Renewal::DeferredRenewal } else { Renewal::DeferredExpiry }
        };
        if grant.is_none() { self.lifetimes.remove(&key); }
        self.remember(key, access);
        Ok(result)
    }

    pub(crate) fn renew_session(&mut self, store: &mut Store, owner: &Value, pair: &Value) -> Result<Renewal> {
        self.renewal(store, owner, Some(pair))
    }

    pub(crate) fn expire_session(&mut self, store: &mut Store, owner: &Value) -> Result<Renewal> {
        self.renewal(store, owner, None)
    }

    pub(crate) fn retry_renewals(&mut self, store: &mut Store, monotonic_ms: u64) -> Result<()> {
        if !self.deferred.is_empty() && monotonic_ms >= self.retry_after {
            let rows = self.read(store)?;
            if !self.deferred.is_empty() && self.persist(store, &rows, None, &Hold::Keep).is_err() {
                self.retry_after = monotonic_ms.saturating_add(10_000);
            }
        }
        Ok(())
    }

    // Only child::install_login may request the recovery transaction.
    pub(super) fn install_verified(&mut self, store: &mut Store, next: &Value, recover: bool, now: u64) -> Result<()> {
        let mode = if recover { Save::Recover } else { Save::Verified };
        if store.protected() && ["refreshToken", "accessToken"].iter().any(|field|
            text(next, field).is_none_or(|value| value.trim().is_empty())) {
            return Err(Error::InvalidIdentity)
        }
        // A sign-in grants an account, never the choice of a viewer.
        // A protected TV must ask Silo for its current profiles first.
        let mut account;
        let next = if store.protected() {
            account = next.clone();
            forget_profile(&mut account);
            &account
        } else { next };
        self.save(store, next, true, mode, now).map(|_| ())
    }

    // Called only by the profile rules after validating the operation.
    pub(super) fn replace_profile(&mut self, store: &mut Store, expected: &Value,
                                  next: &Value, now: u64) -> Result<()> {
        self.save(store, next, true, Save::ReplaceProfile(expected), now).map(|_| ())
    }

    fn save(&mut self, store: &mut Store, next: &Value, activate: bool,
            mode: Save<'_>, now: u64) -> Result<String> {
        if temporary(next) {
            return Err(Error::Temporary);
        }
        let user = text(next, "userId").ok_or(Error::InvalidIdentity)?;
        let url = text(next, "serverUrl").ok_or(Error::InvalidIdentity)?;
        let mut rows = self.read(store)?;
        let selected = match mode {
            Save::ReplaceProfile(expected) => Some((selected_slot(store, &rows).ok_or(Error::Changed)?, expected)),
            Save::Verified | Save::Recover => None,
        };
        let login = selected.is_none();
        let i = if login {
            server(&mut rows, url, None, now)?
        } else {
            find_server(&rows, url).ok_or(Error::Changed)?
        };
        let row = &mut rows[i];
        let n = match account_index(row, Some(user)) {
            Some(index) => index,
            None if !login => return Err(Error::Changed),
            None => {
                let list = row["accounts"].as_array_mut().ok_or(Error::InvalidRegistry)?;
                list.push(json!({"id":identify("acct")?, "userId":user, "lastUsedAt":now}));
                list.len() - 1
            }
        };
        let account = &row["accounts"][n];
        let key = slot(row, account).ok_or(Error::InvalidIdentity)?;
        if login && profile::malformed_selection(next) {
            return Err(Error::InvalidIdentity);
        }
        if let Some((selected, basis)) = selected {
            let current = self.session(row, account).ok_or(Error::Changed)?;
            if selected != key || basis != &current
                || ["serverUrl", "userId", "accessToken", "refreshToken"].iter()
                    .any(|k| current.get(*k) != next.get(*k)) {
                return Err(Error::Changed);
            }
        }
        let active = store.get(SELECTED).as_deref() == text(row, "id")
            && row["activeAccountId"] == account["id"];
        let previous = if active && !login && text(next, "profileId").is_none() {
            expiry_hold(store, row, account, &account["session"])?
        } else {
            Hold::Keep
        };
        let keep_child = active && login && super::child::limited(store,row["accounts"][n].get("session"));
        let prior_hold = if keep_child { expiry_hold(store,row,&row["accounts"][n],&row["accounts"][n]["session"])? } else { Hold::Keep };
        let account = &mut row["accounts"][n];
        if (login && text(next, "username").is_some()) || text(account, "username").is_none() {
            if let Some(name) = next.get("username") {
                account["username"] = name.clone();
            }
        }
        let mut snapshot = remove(account, "session").filter(Value::is_object).unwrap_or_else(|| json!({}));
        forget_profile(&mut snapshot);
        if login {
            remove(&mut snapshot, "refreshToken");
            remove(&mut snapshot, "temporary");
        }
        for (name, value) in next.as_object().ok_or(Error::InvalidIdentity)? {
            if name != "accessToken" {
                snapshot[name.as_str()] = value.clone();
            }
        }
        // Preserve only an existing access-only disk credential on a
        // profile edit. Login always drops the prior access credential.
        if login || text(&snapshot, "refreshToken").is_some() || text(&snapshot, "accessToken").is_none() {
            snapshot["accessToken"] = json!("");
        }
        let hold = match mode {
            Save::Recover => Hold::Recover,
            Save::Verified if keep_child => prior_hold,
            Save::Verified if store.protected() => Hold::Keep,
            Save::Verified if activate && !profile::childs_app(&snapshot) => Hold::Release,
            Save::ReplaceProfile(_) if text(&snapshot, "profileId").is_none() => previous,
            _ if activate || active => Hold::for_profile(&snapshot)?,
            _ => Hold::Keep,
        };
        account["session"] = snapshot;
        let selection = if activate { Some(Some(mark_selected(row, Some(n), now)?)) } else { None };
        self.persist_change(store, &rows, selection, &hold, None, login)?;
        let id = key[2].clone();
        if login { self.lifetimes.remove(&key); }
        self.remember(key, text(next, "accessToken"));
        Ok(id)
    }

    // Settings confirmed a particular inactive row. The older live
    // sign-out path resolves by address/user, so verify its destination too.
    pub(crate) fn removal_target(&mut self, store: &Store, server: &str, url: &str,
                                 account: &str, user: &str) -> Result<bool> {
        let rows = self.read(store)?;
        let row = &rows[find_server(&rows, url).ok_or(Error::Changed)?];
        let n = account_index(row, Some(user)).ok_or(Error::Changed)?;
        let target = &accounts(row)[n];
        if row["id"] != server || target["id"] != account
            || rows.iter().filter(|r| r["id"] == server).count() != 1
            || accounts(row).iter().filter(|a| a["id"] == account || a["userId"] == user).count() != 1 {
            return Err(Error::Changed);
        }
        Ok(self.session(row, target).is_some())
    }

    // Snapshot only identities before remove retires their installed lifetimes.
    // Never use a different server's active chooser to supply these profiles.
    pub(crate) fn remove_household(&mut self, store: &mut Store, id: &str, url: &str)
        -> Result<Vec<(String, Vec<String>)>>
    {
        let rows = self.read(store)?;
        let mut matching = rows.iter().filter(|r| r["id"] == id);
        let row = matching.next().ok_or(Error::Changed)?;
        if matching.next().is_some() || row["url"] != url || address(url).is_empty() {
            return Err(Error::Changed);
        }
        self.remove_row(store, rows, id)
    }

    // Only the exact installed slot can contribute remembered chooser IDs.
    fn departure(&self, row: &Value, account: &Value) -> Result<(String, Vec<String>)> {
        let key = slot(row, account).ok_or(Error::InvalidIdentity)?;
        let mut ids = self.lifetimes.get(&key).map(|login| login.profile_ids.clone()).unwrap_or_default();
        if let Some(profile) = bound(&key, account).and_then(|s| text(s, "profileId")) {
            ids.insert(profile.to_owned());
        }
        Ok((key[3].clone(), ids.into_iter().collect()))
    }

    pub(crate) fn remove_account(&mut self, store: &mut Store, url: &str, user: Option<&str>) -> Result<()> {
        let mut rows = self.read(store)?;
        let Some(i) = find_server(&rows, url) else { return Ok(()) };
        let row = &mut rows[i];
        let Some(n) = account_index(row, user) else { return Ok(()) };
        let account = &row["accounts"][n];
        let key = slot(row, account).ok_or(Error::InvalidIdentity)?;
        let departed = [self.departure(row, account)?];
        let old = row["accounts"].as_array_mut().ok_or(Error::InvalidRegistry)?.remove(n);
        if row["activeAccountId"] == old["id"] {
            remove(row, "activeAccountId");
        }
        self.persist_change(store, &rows, None, &Hold::Keep, Some((&key[1], &departed)), false)?;
        self.lifetimes.remove(&key);
        self.bearers.remove(&key);
        Ok(())
    }

    pub(crate) fn remove(&mut self, store: &mut Store, id: &str) -> Result<()> {
        let rows = self.read(store)?;
        self.remove_row(store, rows, id).map(|_| ())
    }

    fn remove_row(&mut self, store: &mut Store, mut rows: Vec<Value>, id: &str)
        -> Result<Vec<(String, Vec<String>)>>
    {
        let Some(i) = rows.iter().position(|row| row["id"] == id) else { return Ok(Vec::new()) };
        let row = rows.remove(i);
        let clear = (store.get(SELECTED).as_deref() == Some(id)).then_some(None);
        let departed = accounts(&row).iter().map(|a| self.departure(&row, a)).collect::<Result<Vec<_>>>()?;
        let url = text(&row, "url").ok_or(Error::InvalidIdentity)?;
        self.persist_change(store, &rows, clear, &Hold::Keep, Some((url, &departed)), false)?;
        for account in accounts(&row) {
            if let Some(key) = slot(&row, account) {
                self.lifetimes.remove(&key);
                self.bearers.remove(&key);
            }
        }
        Ok(departed)
    }
}

#[derive(Clone, Copy)]
enum Save<'a> {
    Verified,
    Recover,
    ReplaceProfile(&'a Value),
}

// Fixtures can seed an inactive account, replay a snapshot or expire a
// named login. Use the same write and renewal paths as the live runtime.
#[cfg(test)]
impl Registry {
    pub(crate) fn add_sign_in(&mut self, store: &mut Store, next: &Value, activate: bool, now: u64) -> Result<String> {
        self.save(store, next, activate, Save::Verified, now)
    }

    pub(crate) fn save_session(&mut self, store: &mut Store, next: &Value, activate: bool,
                              from_sign_in: bool, now: u64) -> Result<()> {
        let mode = if from_sign_in { Save::Verified } else { Save::ReplaceProfile(next) };
        self.save(store, next, activate, mode, now).map(|_| ())
    }

    pub(crate) fn clear_session(&mut self, store: &mut Store, url: &str, user: Option<&str>) -> Result<()> {
        let rows = self.read(store)?;
        let row = &rows[find_server(&rows, url).ok_or(Error::Changed)?];
        let n = account_index(row, user).ok_or(Error::Changed)?;
        let owner = self.session(row, &row["accounts"][n]).ok_or(Error::Changed)?;
        match self.expire_session(store, &owner)? {
            Renewal::Saved => Ok(()),
            Renewal::DeferredExpiry => Err(Error::Save),
            _ => Err(Error::Changed),
        }
    }
}
