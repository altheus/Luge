//! Share discovery even if the initiating page closes. A refused operation
//! is retryable. Successful false is a real answer from an older server.
use super::{catalog, Client, Error, Result, Session};
use crate::runtime::tasks::{Shared, Spawner};
use serde_json::json;
use std::{cell::RefCell, rc::Rc};

type Read = Shared<Result<bool>>;
type Slot = Rc<RefCell<Option<Read>>>;

/// Construct one per active session and one independently for each loan.
/// Drop on forget. The owner check also rejects retained or misrouted handles.
pub(crate) struct Capabilities {
    owner: Session,
    spawner: Spawner,
    photos: Slot,
    lists: Slot,
}

impl Capabilities {
    pub(crate) fn new(who: &Session, spawner: &Spawner) -> Self {
        Self { owner: who.clone(), spawner: spawner.clone(), photos: Slot::default(), lists: Slot::default() }
    }

    fn check(&self, client: &Client, who: &Session) -> Result<()> {
        if !self.owner.same_login(who) { return Err(Error::Changed) }
        client.check(&self.owner)?;
        client.check(who)
    }

    async fn read(&self, client: &Client, who: &Session, slot: &Slot, op: &'static str) -> Result<bool> {
        self.check(client, who)?;
        let existing = slot.borrow().clone();
        let pending = existing.unwrap_or_else(|| {
            let pending = Read::default();
            slot.replace(Some(pending.clone()));
            let (client, who, done, slot) = (client.clone(), who.clone(), pending.clone(), slot.clone());
            self.spawner.spawn(async move {
                let result = catalog(&client, &who, op, json!({})).await
                    .and_then(|v| v.as_bool().ok_or_else(Error::invalid));
                if result.is_err() { slot.replace(None); }
                done.finish(result);
            });
            pending
        });
        let result = pending.wait().await;
        self.check(client, who)?;
        result
    }

    pub(super) async fn photo_widths(&self, client: &Client, who: &Session) -> Result<bool> {
        self.read(client, who, &self.photos, "photoWidths").await
    }

    pub(super) async fn personal_lists(&self, client: &Client, who: &Session) -> Result<bool> {
        self.read(client, who, &self.lists, "personalLists").await
    }
}
