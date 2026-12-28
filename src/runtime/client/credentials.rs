//! Each saved account has one rotation in flight across native operations and
//! HTTP. A page keeps a grant by identity, never a mutable registry snapshot.
use super::{Client, Error, Result};
use crate::runtime::tasks::Shared;
use serde_json::{json, Value};
use std::{cell::{Cell, RefCell}, rc::{Rc, Weak}};

#[derive(Clone, Ord, PartialOrd, PartialEq, Eq)]
pub(super) struct Owner(String, String);
impl Owner {
    fn read(data: &Value) -> Result<Self> {
        let field = |key: &str| data[key].as_str().filter(|v| !v.is_empty()).map(str::to_owned).ok_or(Error::Changed);
        let server = field("serverUrl")?;
        super::root(&server)?;
        Ok(Self(server, field("userId")?))
    }
}

#[derive(Clone, PartialEq, Eq)]
struct Pair {
    access: String,
    refresh: String,
}

impl Pair {
    fn read(data: &Value) -> Self {
        Self {
            access: data["accessToken"].as_str().unwrap_or_default().into(),
            refresh: data["refreshToken"].as_str().unwrap_or_default().into(),
        }
    }

    fn attach(&self, mut data: Value) -> Value {
        data["accessToken"] = self.access.clone().into();
        data["refreshToken"] = self.refresh.clone().into();
        data
    }
}

type Renewal = Shared<Result<()>>;

pub(super) struct Login {
    // The local installation that admitted this viewer or borrowed profile.
    // Credential rotation keeps it. Reinstalling an identical login does not.
    installed: Weak<()>,
    pair: RefCell<Pair>,
    pending: RefCell<Option<Renewal>>,
    ended: Cell<bool>,
}

impl Login {
    fn new(pair: Pair, installed: Weak<()>) -> Rc<Self> {
        Rc::new(Self { installed, pair: RefCell::new(pair), pending: RefCell::new(None), ended: Cell::new(false) })
    }

    pub(super) fn idle(&self) -> bool { self.pending.borrow().is_none() }

    async fn settle(&self) {
        let pending = self.pending.borrow().clone();
        if let Some(wait) = pending { let _ = wait.wait().await; }
    }
}

#[derive(Clone, PartialEq, Eq)]
struct Scope {
    owner: Owner,
    profile: Option<String>,
    proof: Option<String>,
    restricted: bool,
}

impl Scope {
    fn read(data: &Value) -> Result<Self> {
        let field = |key: &str| match data.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) if s.is_empty() => Ok(None),
            Some(Value::String(s)) if !s.trim().is_empty() && !s.chars().any(char::is_control) => Ok(Some(s.clone())),
            _ => Err(Error::Changed),
        };
        let profile = field("profileId")?;
        let proof = field("profileToken")?;
        if profile.is_none() && proof.is_some() { return Err(Error::Changed) }
        Ok(Self {
            owner: Owner::read(data)?,
            restricted: profile.is_some() && data["profileIsChild"] != false,
            profile, proof,
        })
    }
}

/// A temporary login has its own pair. Its accepted host and profile must
/// remain live for its entire life. It cannot be put in the saved login map.
#[derive(Clone)]
pub(crate) struct Session {
    fields: Rc<Value>,
    login: Rc<Login>,
    host: Scope,
    generation: u64,
    refusal: Option<Rc<dyn Fn()>>,
}

impl Session {
    pub fn fields(&self) -> &Value { &self.fields }
    pub fn server(&self) -> &str { &self.host.owner.0 }
    pub fn profile(&self) -> Value {
        let mut profile = json!({"id":self.fields["profileId"]});
        if let Some(proof) = self.fields["profileToken"].as_str().filter(|s| !s.is_empty()) {
            profile["token"] = proof.into();
        }
        profile
    }
    pub fn temporary(&self) -> bool { self.refusal.is_some() }
    pub fn ended(&self) -> bool { self.login.ended.get() }
    pub fn end_loan(&self) { if self.temporary() { self.login.ended.set(true) } }
    pub fn same_login(&self, other: &Self) -> bool { Rc::ptr_eq(&self.login, &other.login) }

    // Learning that an unclassified profile is a child leaves it restricted.
    // Page data can survive that update, but neither a change of access nor
    // a replacement proof, login or viewer may reuse it.
    pub fn same_page_scope(&self, other: &Self) -> bool {
        self.same_login(other) && self.host == other.host && self.generation == other.generation
    }
    pub(super) fn bearer(&self) -> String { self.login.pair.borrow().access.clone() }

    fn projection(mut fields: Value, temporary: bool) -> Value {
        if let Some(map) = fields.as_object_mut() {
            map.remove("accessToken");
            map.remove("refreshToken");
            if temporary { map.insert("temporary".into(), Value::Bool(true)); }
            else { map.remove("temporary"); }
        }
        fields
    }

    fn new(fields: Value, host: Scope, login: Rc<Login>, generation: u64, refusal: Option<Rc<dyn Fn()>>) -> Self {
        let fields = Rc::new(Self::projection(fields, refusal.is_some()));
        Self { fields, host, login, generation, refusal }
    }
}

impl Client {
    fn installed(&self) -> Result<Weak<()>> {
        self.0.accounts.edit(|reg, store| reg.selected_lifetime(store)).ok_or(Error::Changed)
    }

    pub fn session(&self) -> Result<Session> {
        self.0.accounts.retry();
        let data = self.0.accounts.active().ok_or(Error::Changed)?;
        let host = Scope::read(&data)?;
        let pair = Pair::read(&data);
        if data.get("temporary").is_some_and(|v| !v.is_null() && v != false) ||
            (pair.access.is_empty() && pair.refresh.is_empty()) {
            return Err(Error::Changed)
        }
        let installed = self.installed()?;
        let mut saved = self.0.saved.borrow_mut();
        let login = match saved.get(&host.owner) {
            Some(login) if login.installed.ptr_eq(&installed) && !login.ended.get() && *login.pair.borrow() == pair => login.clone(),
            _ => {
                let fresh = Login::new(pair, installed);
                saved.insert(host.owner.clone(), fresh.clone());
                fresh
            }
        };
        Ok(Session::new(data, host, login, self.0.generation.get(), None))
    }

    /// Only the current verified session can supply the player with headers.
    pub fn account_headers(&self, who: &Session) -> Result<Value> {
        self.check(who)?;
        let mut heads = json!({});
        let access = who.bearer();
        if !access.is_empty() {
            if access.chars().any(char::is_control) { return Err(Error::Changed) }
            heads["Authorization"] = format!("Bearer {access}").into();
        }
        // Scope::read rejects control characters and a proof without a profile.
        let scope = Scope::read(who.fields())?;
        if let Some(id) = scope.profile {
            heads["X-Profile-Id"] = id.into();
            if let Some(proof) = scope.proof { heads["X-Profile-Token"] = proof.into() }
        }
        Ok(heads)
    }

    /// Recheck both fields against all saved grants, including rotations
    /// held in memory while a disk write is deferred.
    fn check_loan_pair(&self, pair: &Pair) -> Result<()> {
        if !crate::silo::token(&pair.access) || !crate::silo::token(&pair.refresh) ||
            pair.access == pair.refresh { return Err(Error::Changed) }
        let overlaps = |saved: &Pair| {
            saved.access == pair.access || saved.refresh == pair.refresh ||
            saved.refresh == pair.access || saved.access == pair.refresh
        };
        let rows = self.0.accounts.edit(|reg, store| reg.all(store)).map_err(|_| Error::Changed)?;
        if rows.iter().flat_map(|row| row["accounts"].as_array().into_iter().flatten())
            .any(|row| overlaps(&Pair::read(&row["session"]))) ||
            self.0.saved.borrow().values().any(|login| overlaps(&login.pair.borrow())) {
            return Err(Error::Changed)
        }
        Ok(())
    }

    /// The phone handoff verifier has already checked the issuer and offer.
    fn standalone_loan(&self, data: &Value) -> Result<(Scope, Pair)> {
        let scope = Scope::read(data)?;
        if data["temporary"] != true || scope.profile.is_none() ||
            !scope.proof.as_deref().is_some_and(crate::silo::token) { return Err(Error::Changed) }
        let pair = Pair::read(data);
        self.check_loan_pair(&pair)?;
        Ok((scope, pair))
    }

    /// A late handoff can arrive after switching servers. Return it to its
    /// own issuer without detaching the saved login or deleting profile data.
    pub async fn return_unused_loan(&self, data: &Value) -> Result<()> {
        let (guest, pair) = self.standalone_loan(data)?;
        self.end(&guest.owner, pair, false).await
    }

    pub fn loan(&self, data: Value, refusal: Rc<dyn Fn()>) -> Result<Session> {
        let tv = self.0.accounts.active().ok_or(Error::Changed)?;
        let host = Scope::read(&tv)?;
        let (guest, pair) = self.standalone_loan(&data)?;
        if host.owner.0 != guest.owner.0 || host.profile.is_none() { return Err(Error::Changed) }
        Ok(Session::new(data, host, Login::new(pair, self.installed()?), self.0.generation.get(), Some(refusal)))
    }

    pub fn forget(&self) {
        self.0.generation.set(self.0.generation.get() + 1);
        // Keep only rotations a detached logout or a new profile may still need.
        self.0.saved.borrow_mut().retain(|_, login| !login.idle());
    }

    pub fn check(&self, who: &Session) -> Result<()> {
        if who.ended() || who.generation != self.0.generation.get() { return Err(Error::Changed) }
        let tv = self.0.accounts.active().ok_or(Error::Changed)?;
        if !who.login.installed.ptr_eq(&self.installed()?) || Scope::read(&tv)? != who.host {
            return Err(Error::Changed)
        }
        if who.temporary() { return self.check_loan_pair(&who.login.pair.borrow()) }
        if !self.owns(who) || *who.login.pair.borrow() != Pair::read(&tv) {
            return Err(Error::Changed)
        }
        Ok(())
    }

    pub fn snapshot(&self, who: &Session) -> Result<Value> {
        self.check(who)?;
        if who.temporary() { return Err(Error::Changed) }
        // Preserve the saved shape, including missing or null legacy fields.
        // A profile write must still be based on the exact metadata displayed.
        let live = self.0.accounts.active().ok_or(Error::Changed)?;
        if Session::projection(live.clone(), false) != *who.fields() { return Err(Error::Changed) }
        Ok(live)
    }

    fn owns(&self, who: &Session) -> bool {
        // A rotation may finish after switching accounts. Its original
        // login must still exist even if its slot and pair were reused.
        who.login.installed.strong_count() != 0 &&
            self.0.saved.borrow().get(&who.host.owner).is_some_and(|live| Rc::ptr_eq(live, &who.login))
    }

    /// The rotation runs on the core even if its first waiter navigates away.
    /// A slow 401 for a previous pair shares the completed rotation as well.
    pub(super) async fn refresh(&self, who: &Session, sent: &str, previous: &str) -> Result<()> {
        self.check(who)?;
        {
            let pair = who.login.pair.borrow();
            if pair.access != sent || pair.refresh != previous { return Ok(()) }
        }
        let running = who.login.pending.borrow().clone();
        let pending = running.unwrap_or_else(|| {
            let pending = Renewal::default();
            who.login.pending.replace(Some(pending.clone()));
            let (client, who, done) = (self.clone(), who.clone(), pending.clone());
            self.0.spawner.spawn(async move {
                let result = client.rotate(&who).await;
                who.login.pending.replace(None);
                done.finish(result);
            });
            pending
        });
        pending.wait().await?;
        self.check(who)
    }

    async fn rotate(&self, who: &Session) -> Result<()> {
        let pair = who.login.pair.borrow().clone();
        // The rotation task can start after a new saved sign-in. A retired
        // loan may still need a distinct replacement for its final logout.
        if who.temporary() { self.check_loan_pair(&pair)?; }
        let result = if pair.refresh.is_empty() {
            Err(Error::expired())
        } else {
            self.exchange(who.server(), "renew", json!({"refresh":pair.refresh})).await
        };
        let next = match result {
            Ok(data) => {
                let next = Pair::read(&data);
                if who.temporary() {
                    // Treat a colliding replacement as refusal. Never install
                    // it for replay, a delayed stop or a queued handback.
                    self.check_loan_pair(&next).ok().map(|()| next)
                } else {
                    if !crate::silo::token(&next.access) || !crate::silo::token(&next.refresh) { return Err(Error::invalid()) }
                    Some(next)
                }
            }
            Err(error) if error.status() == Some(401) => None,
            Err(error) => return Err(error),
        };
        if let Some(refused) = &who.refusal {
            if next.is_none() && !who.login.ended.replace(true) { refused() }
        } else {
            let Owner(server, user) = &who.host.owner;
            // Do not write a borrowed screen's profile or its stale proof.
            let live = self.0.accounts.saved(server, user).filter(|live|
                Owner::read(live).ok().as_ref() == Some(&who.host.owner) && Pair::read(live) == pair
            );
            if let Some(owner) = live.filter(|_| self.owns(who)) {
                if let Some(next) = &next {
                    self.0.accounts.renew(&owner, &next.attach(json!({})))?;
                } else {
                    self.0.saved.borrow_mut().remove(&who.host.owner);
                    who.login.ended.set(true);
                    self.0.accounts.expire(&owner)?;
                }
            } else if next.is_none() {
                return Err(Error::Changed)
            }
        }
        let Some(next) = next else { return Err(Error::expired()) };
        who.login.pair.replace(next);
        Ok(())
    }

    pub(super) fn tokens(&self, who: &Session) -> (String, String) {
        let pair = who.login.pair.borrow();
        // Terminal playback cleanup reads the pair even after revocation.
        if who.temporary() && self.check_loan_pair(&pair).is_err() {
            return (String::new(), String::new())
        }
        (pair.access.clone(), pair.refresh.clone())
    }

    /// Call after the local sign-out. The only possible consumer of a late
    /// replacement pair is the logout request to the original server.
    pub async fn logout(&self, data: &Value, profiles: bool) -> Result<()> {
        let owner = Owner::read(data)?;
        let pair = Pair::read(data);
        let login = {
            let mut saved = self.0.saved.borrow_mut();
            if saved.get(&owner).is_some_and(|login| *login.pair.borrow() == pair) {
                saved.remove(&owner)
            } else { None }
        };
        let pair = if let Some(login) = login {
            login.ended.set(true);
            login.settle().await;
            let pair = login.pair.borrow().clone();
            pair
        } else { pair };
        self.end(&owner, pair, profiles).await
    }

    pub async fn return_loan(&self, who: &Session) -> Result<()> {
        if !who.temporary() { return Err(Error::Changed) }
        who.end_loan();
        who.login.settle().await;
        let pair = who.login.pair.borrow().clone();
        self.check_loan_pair(&pair)?;
        self.end(&who.host.owner, pair, false).await
    }

    async fn end(&self, owner: &Owner, pair: Pair, profiles: bool) -> Result<()> {
        let reply = self.exchange(&owner.0, "signOut", json!({
            "access":pair.access, "refresh":(!pair.refresh.is_empty()).then_some(pair.refresh),
            "profiles":profiles,
        })).await?;
        // A failed server logout can still carry the list for local cleanup.
        if profiles {
            let ids = reply["profiles"].as_array().ok_or_else(Error::invalid)?
                .iter().map(Value::as_str).collect::<Option<Vec<_>>>().ok_or_else(Error::invalid)?;
            self.0.accounts.cleanup(&owner.0, &owner.1, &ids)?;
        }
        match reply["ended"].as_bool() {
            Some(true) => Ok(()),
            Some(false) => Err(Error::Network),
            None => Err(Error::invalid()),
        }
    }
}
