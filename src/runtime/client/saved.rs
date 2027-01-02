//! The registry and the core share the same private Store. There is no second
//! file or persistent cache of logins owned by the request layer.
use super::{Error, Result};
use crate::{runtime::account::{self, Registry, Renewal}, store::Store};
use serde_json::Value;
use std::{cell::RefCell, collections::VecDeque, rc::Rc, time::Instant};

pub(crate) enum AccountEvent {
    UnsavedRenewal,
    UnsavedExpiry,
    ForgetHomeRails { server: String, user: String },
    Expired { server: String, user: String },
}

pub(crate) struct Saved {
    pub store: Rc<RefCell<Store>>,
    registry: RefCell<Registry>,
    consequences: RefCell<VecDeque<AccountEvent>>,
    started: Instant,
}

impl Saved {
    pub fn new(store: Rc<RefCell<Store>>) -> Self {
        Self {
            store, registry: RefCell::default(), consequences: RefCell::default(),
            started: Instant::now(),
        }
    }

    /// The callback is synchronous. Callers must release both handles before
    /// drawing a page, starting another request, or waiting on a reply.
    pub fn edit<T>(&self, work: impl FnOnce(&mut Registry, &mut Store) -> T) -> T {
        work(&mut self.registry.borrow_mut(), &mut self.store.borrow_mut())
    }

    pub fn selected(&self) -> std::result::Result<Option<Value>, account::Error> {
        self.registry.borrow_mut().active(&self.store.borrow())
    }

    pub fn active(&self) -> Option<Value> {
        self.selected().ok()??.get("session").filter(|v| v.is_object()).cloned()
    }

    pub fn saved(&self, server: &str, user: &str) -> Option<Value> {
        self.registry.borrow_mut().session_for(&self.store.borrow(), server, user).ok()?
    }

    pub fn retry(&self) {
        let ms = self.started.elapsed().as_millis() as u64;
        let _ = self.edit(|reg, store| reg.retry_renewals(store, ms));
    }

    pub(super) fn retire_events(&self) { self.consequences.borrow_mut().clear(); }

    pub fn renew(&self, owner: &Value, pair: &Value) -> Result<()> {
        match self.edit(|reg, store| reg.renew_session(store, owner, pair)) {
            Ok(Renewal::Saved) => (),
            Ok(Renewal::DeferredRenewal) => self.consequences.borrow_mut().push_back(AccountEvent::UnsavedRenewal),
            _ => return Err(Error::Changed),
        }
        Ok(())
    }

    // The local commit already retired the disk data. Notify Home only
    // after success and only when no alias still owns this account.
    pub(crate) fn removed(&self, server: &str, user: &str) -> Result<()> {
        if !self.edit(|reg, store| reg.owns_account(store, server, user)).map_err(|_| Error::Changed)? {
            self.consequences.borrow_mut().push_back(AccountEvent::ForgetHomeRails {
                server: server.into(), user: user.into(),
            });
        }
        Ok(())
    }

    pub(crate) fn cleanup(&self, server: &str, user: &str, ids: &[&str]) -> Result<()> {
        match self.edit(|reg, store| reg.cleanup_departure(store, server, user, ids)) {
            Ok(account::Cleanup::StillSignedIn) => (),
            Ok(account::Cleanup::ForgetHomeRails) => self.consequences.borrow_mut().push_back(
                AccountEvent::ForgetHomeRails { server: server.into(), user: user.into() }
            ),
            Err(_) => return Err(Error::Changed),
        }
        Ok(())
    }

    pub fn expire(&self, owner: &Value) -> Result<()> {
        let server = owner["serverUrl"].as_str().ok_or(Error::Changed)?;
        let user = owner["userId"].as_str().ok_or(Error::Changed)?;
        match self.edit(|reg, store| reg.expire_session(store, owner)) {
            Ok(Renewal::Saved) => (),
            Ok(Renewal::DeferredExpiry) => self.consequences.borrow_mut().push_back(AccountEvent::UnsavedExpiry),
            _ => return Err(Error::Changed),
        }
        if self.visible_expiry(server, user) {
            self.consequences.borrow_mut().push_back(AccountEvent::Expired {
                server: server.into(), user: user.into(),
            });
        }
        Ok(())
    }

    fn visible_expiry(&self, server: &str, user: &str) -> bool {
        self.registry.borrow_mut().visible_expiry(&self.store.borrow(), server, user).unwrap_or(false)
    }

    // A replacement login can be installed before the event loop repaints.
    pub fn event(&self) -> Option<AccountEvent> {
        loop {
            let item = self.consequences.borrow_mut().pop_front()?;
            if let AccountEvent::Expired { server, user } = &item {
                if !self.visible_expiry(server, user) { continue }
            }
            return Some(item)
        }
    }
}
