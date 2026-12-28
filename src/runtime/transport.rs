//! IO from the core to the fixed worker pool. The worker never owns an account.
//! Dropping a request frees its slot. A late reply cannot reach another caller.
use super::{account::child::{PinReply, PinWork}, tasks::Shared};
use crate::http::Answer;
use serde_json::Value;
use std::{cell::RefCell, collections::{BTreeMap, VecDeque}, rc::{Rc, Weak}, time::Duration};

pub(crate) enum Work {
    Fetch { method: &'static str, url: String, heads: String, body: String },
    Silo { server: String, command: Value, poll: bool },
    Timer(Duration),
    Pin(PinWork),
}

#[derive(Clone)]
pub(crate) enum Reply {
    Http(Option<Rc<Answer>>),
    Native(Rc<Value>),
    Elapsed,
    Pin(Rc<PinReply>),
}

#[derive(Default)]
struct State {
    next: u64,
    unsent: VecDeque<(u64, Work)>,
    pending: BTreeMap<u64, Shared<Reply>>,
}

#[derive(Clone, Default)]
pub(crate) struct Transport(Rc<RefCell<State>>);

struct Registration(Weak<RefCell<State>>, u64);
impl Drop for Registration {
    fn drop(&mut self) {
        if let Some(io) = self.0.upgrade() {
            io.borrow_mut().pending.remove(&self.1);
        }
    }
}

impl Transport {
    pub fn take(&self) -> Option<(u64, Work)> {
        let mut io = self.0.borrow_mut();
        while let Some((id, work)) = io.unsent.pop_front() {
            if io.pending.contains_key(&id) { return Some((id, work)) }
        }
        None
    }

    pub fn deliver(&self, id: u64, reply: Reply) {
        let target = self.0.borrow_mut().pending.remove(&id);
        if let Some(target) = target { target.finish(reply) }
    }

    pub async fn send(&self, work: Work) -> Reply {
        let answer = Shared::default();
        let _slot = {
            let mut io = self.0.borrow_mut();
            io.next += 1;
            let id = io.next;
            io.pending.insert(id, answer.clone());
            io.unsent.push_back((id, work));
            Registration(Rc::downgrade(&self.0), id)
        };
        answer.wait().await
    }

    pub async fn delay(&self, wait: Duration) {
        let _ = self.send(Work::Timer(wait)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{future::Future, task::{Context, Waker}};
    #[test]
    fn cancel_drops_only_one_and_does_not_send_unstarted_work() {
        let io = Transport::default();
        let mut cx = Context::from_waker(Waker::noop());
        let start = || Box::pin(io.delay(Duration::from_secs(3)));
        let (mut abandoned, mut first, mut second) = (start(), start(), start());
        assert!(abandoned.as_mut().poll(&mut cx).is_pending());
        assert!(first.as_mut().poll(&mut cx).is_pending());
        assert!(second.as_mut().poll(&mut cx).is_pending());
        drop(abandoned);
        let id = io.take().unwrap().0;
        let sibling = io.take().unwrap().0;
        assert!(io.take().is_none());
        drop(first);
        io.deliver(id, Reply::Elapsed);
        assert!(second.as_mut().poll(&mut cx).is_pending());
        io.deliver(sibling, Reply::Elapsed);
        assert!(second.as_mut().poll(&mut cx).is_ready());
        assert!(io.0.borrow().pending.is_empty());
    }
}
