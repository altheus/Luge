//! Silo pages and native commands use the same credentials and request queue.
//! State, callbacks and authentication live entirely on the core thread.
mod credentials;
mod error;
mod request;
mod saved;
#[cfg(test)]
pub(crate) mod fixture;
#[cfg(test)]
mod tests;

pub(crate) use credentials::Session;
pub(crate) use error::{Error, Result};
pub(crate) use request::{root, Request};
pub(crate) use saved::{AccountEvent, Saved};

use self::credentials::{Login, Owner};
use super::{
    tasks::{Shared, Spawner},
    transport::{Reply, Transport, Work},
};
use crate::{http::Answer, store::Store};
use serde_json::{json, Value};
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    rc::Rc,
};

type Pending = Shared<Result<Value>>;

struct Inner {
    io: Transport,
    spawner: Spawner,
    accounts: Rc<Saved>,
    store: Rc<RefCell<Store>>,
    generation: Cell<u64>,
    saved: RefCell<BTreeMap<Owner, Rc<Login>>>,
    pairing: RefCell<BTreeMap<String, Pending>>,
}

#[derive(Clone)]
pub(crate) struct Client(Rc<Inner>);

impl Client {
    pub fn new(io: Transport, spawner: Spawner, accounts: Rc<Saved>) -> Self {
        let store = accounts.store.clone();
        Self(Rc::new(Inner {
            io, spawner, accounts, store,
            generation: Cell::new(0), saved: RefCell::default(), pairing: RefCell::default(),
        }))
    }

    pub fn device_id(&self) -> Result<String> {
        const NAME: &str = "silo-webos-device-id";
        let mut store = self.0.store.borrow_mut();
        if let Some(id) = store.get(NAME).filter(|id| !id.is_empty()) {
            return if crate::silo::token(&id) { Ok(id) } else { Err(Error::Changed) }
        }
        let bytes = crate::core::random(16).ok_or(Error::Plain("The TV couldn't generate a random value."))?;
        let id = format!("webos-{bytes}");
        store.set(NAME.into(), id.clone());
        Ok(id)
    }

    /// The operation name is part of the application, never a service response.
    async fn exchange(&self, server: &str, op: &'static str, mut args: Value) -> Result<Value> {
        let server = root(server)?;
        let map = args.as_object_mut().ok_or_else(Error::invalid)?;
        map.insert("op".into(), op.into());
        map.remove("client_device");
        if matches!(op, "networkLogin" | "password" | "setup" | "signup" | "poll") {
            map.insert("client_device".into(), self.device_id()?.into());
        }
        let poll = op == "deviceCall" && args["route"] == "sync";
        match self.0.io.send(Work::Silo { server, command: args, poll }).await {
            Reply::Native(reply) => {
                if let Some(problem) = reply.get("error") { return Err(Error::native(op, problem)) }
                reply.get("ok").cloned().ok_or_else(Error::invalid)
            }
            _ => Err(Error::Network),
        }
    }

    pub async fn public(&self, server: &str, op: &'static str, args: Value) -> Result<Value> {
        if !matches!(op, "providers" | "needsSetup" | "invites" | "checkAddress" | "networkLogin" | "password" | "setup" | "signup") {
            return Err(Error::invalid())
        }
        self.exchange(server, op, args).await
    }

    pub async fn call(&self, who: &Session, op: &'static str, args: Value) -> Result<Value> {
        self.guarded(who, op, args, &|| true).await
    }

    /// Device ownership may change while a refresh is outstanding. Check it
    /// immediately before every dispatch and after every completion.
    pub async fn guarded(&self, who: &Session, op: &'static str, mut args: Value, current: &dyn Fn() -> bool) -> Result<Value> {
        if !who.temporary() { self.0.accounts.retry() }
        self.check(who)?;
        let (sent, refresh) = self.tokens(who);
        let fields = args.as_object().ok_or_else(Error::invalid)?;
        if !current() || fields.contains_key("access") || fields.contains_key("refresh") ||
            fields.get("profile").is_some_and(|p| *p != who.profile()) ||
            matches!(op, "providers" | "networkLogin" | "password" | "setup" | "signup" | "renew" | "signOut" | "pair" | "poll") {
            return Err(Error::Changed)
        }
        if !sent.is_empty() {
            args["access"] = sent.clone().into();
            let reply = self.exchange(who.server(), op, args.clone()).await;
            self.check(who)?;
            if !current() { return Err(Error::Changed) }
            // A limit write requires a fresh household check before any new attempt.
            if op == "updateProfile" && ["max_advisory_age", "require_advisory_age", "max_playback_quality"]
                .iter().any(|key| args["fields"].get(*key).is_some()) { return reply; }
            if !matches!(&reply, Err(err) if err.status() == Some(401)) { return reply }
        }
        self.refresh(who, &sent, &refresh).await?;
        if !current() { return Err(Error::Changed) }
        args["access"] = who.bearer().into();
        let reply = self.exchange(who.server(), op, args).await;
        self.check(who)?;
        if !current() { return Err(Error::Changed) }
        reply
    }

    pub async fn request(&self, who: &Session, request: Request) -> Result<Value> {
        self.request_when(who, request, &|| true).await
    }

    /// Check the action that authorized a request before every send, including
    /// after a shared token renewal. A refusal already in flight still reaches
    /// the original viewer, even if a newer query has replaced the result set.
    pub(super) async fn request_when(&self, who: &Session, request: Request,
        current: &dyn Fn() -> bool) -> Result<Value> {
        let response = self.response_when(who, &request, &|| false, current).await?;
        request.json(&response)
    }

    pub async fn get(&self, who: &Session, path: impl Into<String>) -> Result<Value> {
        self.request(who, Request::get(path)).await
    }

    async fn fetch(&self, who: &Session, req: &Request, bearer: &str) -> Result<Rc<Answer>> {
        let id = if req.needs_device() { self.device_id()? } else { String::new() };
        match self.0.io.send(req.work(who.fields(), bearer, &id)?).await {
            Reply::Http(Some(data)) => Ok(data),
            _ => Err(Error::Network),
        }
    }

    pub(crate) async fn room_response(&self, who: &Session, req: &Request, retired: &dyn Fn() -> bool) -> Result<Rc<Answer>> {
        // A room proof must never opt into automatic replay. On reconnect
        // only a snapshot may be fetched once more, after a successful
        // rotation for this viewer. No second refresh or mutation retry.
        let snapshot = req.method == "GET" && req.body.is_none() && !req.replay_after_refresh
            && req.room_token.is_some() && req.path.strip_prefix("/watch-together/rooms/")
                .is_some_and(|id| !id.is_empty() && id.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_')));
        let before = who.bearer();
        let reply = self.response(who, req, retired).await?;
        if !snapshot || reply.status != 401 || before.is_empty() { return Ok(reply) }
        self.check(who)?;
        if retired() { return Err(Error::Changed) }
        let fresh = who.bearer();
        if fresh.is_empty() || fresh == before { return Ok(reply) }
        let response = self.fetch(who, req, &fresh).await?;
        self.check(who)?;
        if retired() { return Err(Error::Changed) }
        Ok(response)
    }

    /// Terminal cleanup may stop an existing play as its original viewer.
    /// No new stream, bearer refresh or replay after a viewer change.
    pub async fn response(&self, who: &Session, req: &Request, retired: &dyn Fn() -> bool) -> Result<Rc<Answer>> {
        self.response_when(who, req, retired, &|| true).await
    }

    async fn response_when(&self, who: &Session, req: &Request, retired: &dyn Fn() -> bool,
        current: &dyn Fn() -> bool) -> Result<Rc<Answer>> {
        if !who.temporary() { self.0.accounts.retry() }
        let (sent, refresh) = self.tokens(who);
        let ended = retired();
        if ended || self.check(who).is_err() {
            if ended && req.stop() && !sent.is_empty() {
                return self.fetch(who, req, &sent).await
            }
            return Err(Error::Changed)
        }
        let mut previous = None;
        for attempt in 0..=1 {
            if !current() { return Err(Error::Changed) }
            if attempt == 1 {
                if let Err(failure) = self.refresh(who, &sent, &refresh).await {
                    if failure == Error::Changed && retired() && req.stop() {
                        if let Some(response) = previous { return Ok(response) }
                        if !sent.is_empty() { return self.fetch(who, req, &sent).await }
                    }
                    return Err(failure)
                }
                // Other work may still need the fresh grant. This play no
                // longer owns a retry if it ended during the shared rotation.
                if retired() {
                    if req.stop() {
                        if let Some(response) = previous { return Ok(response) }
                    }
                    return Err(Error::Changed)
                }
                // Refresh the session for future requests. A non-repeatable
                // action still reports its original 401 if it was already sent.
                if !req.replay_after_refresh {
                    if let Some(response) = previous { return Ok(response) }
                }
            } else if sent.is_empty() { continue }
            if !current() { return Err(Error::Changed) }
            let reply = self.fetch(who, req, &who.bearer()).await?;
            let ended = retired();
            if ended || self.check(who).is_err() {
                if ended {
                    if req.stop() { return Ok(reply) }
                    if let Some(id) = req.cleanup(&reply) { return Ok(Rc::new(id)) }
                }
                return Err(Error::Changed)
            }
            if reply.status != 401 || attempt == 1 { return Ok(reply) }
            previous = Some(reply);
        }
        Err(Error::invalid())
    }

    pub fn retire_households(&self) {
        self.0.pairing.borrow_mut().clear();
        self.0.saved.borrow_mut().clear();
        self.0.accounts.retire_events();
    }

    pub async fn fresh_pair(&self, url: &str) -> Result<Value> {
        self.exchange(url,"pair",json!({})).await
    }

    pub async fn fresh_poll(&self, url: &str, ticket: &str) -> Result<Value> {
        self.exchange(url,"poll",json!({"saved":ticket})).await
    }

    fn pairing_key(server: &str) -> Result<String> {
        Ok(format!("silo-webos-pairing-v1:{}", root(server)?))
    }

    pub fn clear_pairing(&self, server: &str) -> Result<()> {
        let key = Self::pairing_key(server)?;
        self.0.pairing.borrow_mut().remove(&key);
        self.0.store.borrow_mut().remove(&key);
        Ok(())
    }

    pub async fn pair(&self, server: &str) -> Result<Value> {
        let key = Self::pairing_key(server)?;
        let running = self.0.pairing.borrow().get(&key).cloned();
        let pending = running.unwrap_or_else(|| {
            let pending = Pending::default();
            self.0.pairing.borrow_mut().insert(key.clone(), pending.clone());
            let (client, server, done) = (self.clone(), server.to_owned(), pending.clone());
            self.0.spawner.spawn(async move {
                let saved = client.0.store.borrow().get(&key);
                let result = client.exchange(&server, "pair", json!({"saved":saved})).await;
                let mut live = client.0.pairing.borrow_mut();
                if live.get(&key).is_some_and(|p| p.same(&done)) {
                    live.remove(&key);
                    if let Some(saved) = result.as_ref().ok().and_then(|v| v["saved"].as_str()) {
                        client.0.store.borrow_mut().set(key, saved.into());
                    }
                }
                done.finish(result);
            });
            pending
        });
        pending.wait().await
    }

    pub async fn poll(&self, server: &str, saved: &str) -> Result<Value> {
        let key = Self::pairing_key(server)?;
        let result = self.exchange(server, "poll", json!({"saved":saved})).await?;
        let mut store = self.0.store.borrow_mut();
        if store.get(&key).as_deref() == Some(saved) {
            if result["status"] == "pending" {
                let next = result["saved"].as_str().ok_or_else(Error::invalid)?;
                store.set(key, next.into());
            } else {
                store.remove(&key);
            }
        }
        Ok(result)
    }
}
