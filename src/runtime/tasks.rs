//! The core owns and polls these futures. Only data crosses to worker threads.
//! A wake means "ready after this event", never a second drawing or IO thread.
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    future::{poll_fn, Future},
    pin::Pin,
    rc::Rc,
    sync::{mpsc, Arc},
    task::{Context, Poll, Wake, Waker},
};

type Job = Pin<Box<dyn Future<Output = ()>>>;

struct Ready {
    id: u64,
    queue: mpsc::Sender<u64>,
}

impl Wake for Ready {
    fn wake(self: Arc<Self>) {
        let _ = self.queue.send(self.id);
    }
}

#[derive(Clone)]
pub(crate) struct Spawner {
    next: Rc<Cell<u64>>,
    ready: mpsc::Sender<u64>,
    new: Rc<RefCell<BTreeMap<u64, Job>>>,
}

impl Spawner {
    pub fn spawn(&self, job: impl Future<Output = ()> + 'static) {
        let id = self.next.get();
        self.next.set(id + 1);
        self.new.borrow_mut().insert(id, Box::pin(job));
        let _ = self.ready.send(id);
    }
}

pub(crate) struct Tasks {
    pub spawner: Spawner,
    ready: mpsc::Receiver<u64>,
    waiting: BTreeMap<u64, (Job, Waker)>,
}

impl Default for Tasks {
    fn default() -> Self {
        let (ready, rx) = mpsc::channel();
        let spawner = Spawner { ready, next: Default::default(), new: Default::default() };
        Self { spawner, ready: rx, waiting: BTreeMap::new() }
    }
}

impl Tasks {
    /// Called between incoming events, including after a worker reply or timer.
    /// No borrow of a task map may survive into a poll, since jobs can start jobs.
    pub fn drain(&mut self) {
        while let Ok(id) = self.ready.try_recv() {
            // Shared::wait deduplicates by waker identity. A task waiting on
            // two clocks must reuse the same waker when either one fires.
            let (mut job, wake) = match self.waiting.remove(&id) {
                Some(registered) => registered,
                None => {
                    let Some(job) = self.spawner.new.borrow_mut().remove(&id) else { continue };
                    (job, Waker::from(Arc::new(Ready { id, queue: self.spawner.ready.clone() })))
                }
            };
            if job.as_mut().poll(&mut Context::from_waker(&wake)).is_pending() {
                self.waiting.insert(id, (job, wake));
            }
        }
    }
}

impl Drop for Tasks {
    fn drop(&mut self) {
        self.spawner.new.borrow_mut().clear();
    }
}

/// Many callers may be waiting for one account renewal or one pairing request.
pub(crate) struct Shared<T>(Rc<RefCell<State<T>>>);
enum State<T> {
    Pending(Vec<Waker>),
    Done(T),
}
impl<T> Clone for Shared<T> {
    fn clone(&self) -> Self { Self(self.0.clone()) }
}
impl<T> Default for Shared<T> {
    fn default() -> Self { Self(Rc::new(RefCell::new(State::Pending(vec![])))) }
}
impl<T> Shared<T> {
    pub fn ready(&self) -> Option<T> where T: Clone {
        match &*self.0.borrow() {
            State::Done(value) => Some(value.clone()),
            State::Pending(_) => None,
        }
    }

    pub fn same(&self, other: &Self) -> bool { Rc::ptr_eq(&self.0, &other.0) }

    pub fn finish(&self, value: T) {
        let old = self.0.replace(State::Done(value));
        if let State::Pending(waiters) = old {
            for w in waiters { w.wake() }
        }
    }

    pub async fn wait(&self) -> T where T: Clone {
        poll_fn(|cx| match &mut *self.0.borrow_mut() {
            State::Done(value) => Poll::Ready(value.clone()),
            State::Pending(waiters) => {
                if !waiters.iter().any(|w| w.will_wake(cx.waker())) {
                    waiters.push(cx.waker().clone());
                }
                Poll::Pending
            }
        }).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn simultaneous_timers_keep_one_registration_per_waiting_task() {
        let mut tasks = Tasks::default();
        let reply = Shared::<()>::default();
        let last = reply.clone();
        let count = Rc::new(Cell::new(0));
        let seen = count.clone();
        tasks.spawner.spawn(async move {
            let mut answer = std::pin::pin!(last.wait());
            poll_fn(|cx| {
                seen.set(seen.get() + 1);
                // A faster clock gets polled alongside a longer pending read.
                if seen.get() < 9 { cx.waker().wake_by_ref() }
                answer.as_mut().poll(cx)
            }).await;
        });
        tasks.drain();
        assert_eq!(count.get(), 9);
        let registrations = match &*reply.0.borrow() { State::Pending(waiters) => waiters.len(), _ => unreachable!() };
        assert_eq!(registrations, 1);
        reply.finish(());
        tasks.drain();
        assert_eq!(count.get(), 10);
        assert!(tasks.waiting.is_empty());
    }

    #[test]
    fn callbacks_run_after_the_event_and_share_a_completed_value() {
        let mut tasks = Tasks::default();
        let output = Rc::new(RefCell::new(vec![]));
        let answer = Shared::default();
        for n in 0..3 {
            let (answer, output, spawner) = (answer.clone(), output.clone(), tasks.spawner.clone());
            tasks.spawner.spawn(async move {
                let v = answer.wait().await;
                output.borrow_mut().push(v + n);
                spawner.spawn(async move { output.borrow_mut().push(10 + n) });
            });
        }
        tasks.drain();
        assert_eq!(tasks.waiting.len(), 3);
        answer.finish(1);
        assert!(output.borrow().is_empty());
        tasks.drain();
        assert_eq!(*output.borrow(), [1, 2, 3, 10, 11, 12]);
        assert!(tasks.waiting.is_empty());
    }
}
