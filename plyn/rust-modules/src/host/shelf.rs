//! An in-process request. The page owner keeps the actual catalogue and playback objects.
use std::sync::{Arc, atomic::{AtomicBool, Ordering}, mpsc::SyncSender};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ShelfId {
    pub visit: u64,
    pub request: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ShelfPick {
    pub id: ShelfId,
    pub revision: u64,
    pub key: u64,
}

pub struct ShelfRow {
    pub key: u64,
    pub main: String,
    pub sub: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ShelfKind { Episodes, OnDeck }

impl ShelfKind {
    pub fn limit(self) -> usize {
        match self { Self::Episodes => 10, Self::OnDeck => 12 }
    }
}

/// Cancellation and the final synchronous switch race for one decision.
#[derive(Clone, Default)]
pub struct ShelfPermit(Arc<AtomicBool>);

impl ShelfPermit {
    pub fn live(&self) -> bool { !self.0.load(Ordering::Acquire) }
    pub fn revoke(&self) { self.0.store(true, Ordering::Release); }
    pub fn claim(&self) -> bool { !self.0.swap(true, Ordering::AcqRel) }
}

pub enum ShelfRequest {
    Open { id: ShelfId, kind: ShelfKind, order: String, permit: ShelfPermit, reply: SyncSender<ShelfReply> },
    Select(ShelfPick),
    Return { id: ShelfId, key: u64, order: String, permit: ShelfPermit, reply: SyncSender<ShelfReply> },
    Commit { pick: ShelfPick, position_ms: Option<u64>, retain: Option<u64> },
    Cancel(ShelfId),
}

pub enum ShelfReply {
    Ready { id: ShelfId, kind: ShelfKind, revision: u64, rows: Vec<ShelfRow> },
    Empty(ShelfId, ShelfKind),
    Refused(ShelfId, ShelfKind),
    Prepared(ShelfPick),
}
