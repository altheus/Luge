//! Numeric playback boundaries. Only a live local Settings grant owns a session.
//! Jobs carry a ticket from dispatch. They must never look up the latest play
//! when a result arrives: the same title might have been opened again.
mod reason;
mod report;
pub use reason::Reason;
use std::collections::VecDeque;
use std::sync::{Mutex, atomic::{AtomicU32, Ordering::{Acquire, Release, Relaxed}}};

const DAY: u64 = 86_400_000;
const LIMIT: usize = 128 * 1024 / std::mem::size_of::<Record>();

#[cfg(target_os = "linux")]
fn clock() -> Option<u64> {
    let mut time = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: the kernel writes exactly one timespec to this live local.
    if unsafe { libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut time) } != 0 { return None }
    let secs = u64::try_from(time.tv_sec).ok()?;
    let nanos = u64::try_from(time.tv_nsec).ok()?;
    if nanos >= 1_000_000_000 { return None }
    secs.checked_mul(1000)?.checked_add(nanos / 1_000_000)
}

// Do not substitute a clock that stops in suspend.
#[cfg(not(target_os = "linux"))]
fn clock() -> Option<u64> { None }

pub static TIMELINE: Timeline = Timeline::new(clock);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Ticket {
    epoch: u16,
    pub play: u32,
    pub attempt: u16,
    pub op: u32,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Step {
    Intent, Request, Answer, Choice { copy: u16, copies: u16, reason: Reason },
    Fallback(Reason), Route, Open, Dispatch, InPlace, Closing, Closed, Source,
    Key, Prime, Picture, Retry, Superseded, Cancelled, Refused(Reason), Stop,
}

#[derive(Clone, Copy, Debug)]
pub struct Record {
    pub seq: u32,
    pub ms: u32,
    pub ticket: Ticket,
    pub step: Step,
}

pub struct Snapshot {
    pub rows: Vec<Record>,
    pub lost: u32,
    pub remaining_ms: u32,
}

struct Session {
    since: u64,
    ms: u32,
    current: Option<Ticket>,
    retired: Option<Ticket>,
    // Physical attempt identity is local to dispatch, never recorded or exported.
    source: Option<(u64, u64)>,
    // The route owner increments next_start_attempt on every physical load,
    // including track changes and retries inside the same transaction. Keep
    // this watermark through teardown, when source itself has to be absent.
    last_generation: Option<u64>,
    seek: Option<u32>,
    presented: bool,
    plays: u32,
    seq: u32,
    rows: VecDeque<Record>,
}

impl Session {
    fn push(&mut self, ticket: Ticket, step: Step) {
        if self.rows.len() == LIMIT { self.rows.pop_front(); }
        self.seq = self.seq.saturating_add(1);
        self.rows.push_back(Record { seq: self.seq, ms: self.ms, ticket, step });
    }

    fn begin(&mut self, ticket: Ticket, previous: Step) -> Ticket {
        if let Some(old) = self.current {
            if !self.presented || previous == Step::Retry { self.push(old, previous); }
        }
        if ticket.op == 0 {
            self.source = None;
            self.last_generation = None;
        }
        self.seek = None;
        self.current = Some(ticket);
        self.retired = None;
        self.presented = false;
        self.push(ticket, Step::Intent);
        ticket
    }
}

pub struct Timeline {
    clock: fn() -> Option<u64>,
    // Upper half is the generation, lower half counts contention losses.
    // The disabled value is zero. Neither counter wraps into another grant.
    gate: AtomicU32,
    state: Mutex<(u16, Option<Session>)>,
}

/// Dropping this value ends consent, even when jobs still hold tickets.
pub struct Grant<'a> {
    timeline: &'a Timeline,
    epoch: u16,
}

impl Timeline {
    const fn new(clock: fn() -> Option<u64>) -> Self {
        Self { clock, gate: AtomicU32::new(0), state: Mutex::new((0, None)) }
    }

    pub fn enable(&self) -> Option<Grant<'_>> {
        let mut state = self.state.lock().ok()?;
        self.gate.store(0, Release);
        state.1 = None;
        let since = (self.clock)()?;
        let epoch = state.0.checked_add(1)?;
        *state = (epoch, Some(Session { since, ms: 0, current: None, retired: None, source: None, last_generation: None, seek: None, presented: false,
            plays: 0, seq: 0, rows: VecDeque::with_capacity(LIMIT) }));
        self.gate.store(u32::from(epoch) << 16, Release);
        Some(Grant { timeline: self, epoch })
    }

    // Only the owner may take a blocking lock. On the producer path a busy
    // ring counts a missing boundary and returns immediately.
    fn with<T>(&self, expected: Option<u16>, owner: bool, f: impl FnOnce(u16, &mut Session) -> Option<T>) -> Option<T> {
        let gate = self.gate.load(Acquire);
        let epoch = (gate >> 16) as u16;
        if epoch == 0 || expected.is_some_and(|e| e != epoch) { return None }
        let mut state = if owner {
            self.state.lock().ok()?
        } else if let Ok(state) = self.state.try_lock() {
            state
        } else {
            let _ = self.gate.try_update(Relaxed, Relaxed, |n|
                (n >> 16 == gate >> 16 && n as u16 != u16::MAX).then(|| n + 1));
            return None;
        };
        if state.0 != epoch { return None }
        let session = state.1.as_mut()?;
        let elapsed = (self.clock)().and_then(|now| now.checked_sub(session.since));
        let Some(ms) = elapsed.filter(|&t| t < DAY && t >= u64::from(session.ms)) else {
            self.gate.store(0, Release);
            state.1 = None;
            return None;
        };
        session.ms = ms as u32;
        f(epoch, session)
    }

    #[cfg(test)]
    fn active(&self) -> bool { self.with(None, true, |_, _| Some(())).is_some() }

    #[cfg(test)]
    fn play(&self) -> Option<Ticket> { self.begin_play(None) }

    fn begin_play(&self, expected: Option<u16>) -> Option<Ticket> {
        self.with(expected, false, |epoch, s| {
            s.plays = s.plays.checked_add(1)?;
            let ticket = Ticket { epoch, play: s.plays, attempt: 1, op: 0 };
            Some(s.begin(ticket, Step::Superseded))
        })
    }

    pub fn retry(&self, old: Ticket) -> Option<Ticket> {
        self.with(Some(old.epoch), false, |_, s| {
            let old = s.current.or(s.retired).filter(|t| t.order() == old.order())?;
            if s.retired == Some(old) { s.push(old, Step::Retry); }
            Some(s.begin(Ticket { attempt: old.attempt.checked_add(1)?, op: 0, ..old }, Step::Retry))
        })
    }

    #[cfg(test)]
    fn skip(&self, old: Ticket) -> Option<Ticket> {
        self.with(Some(old.epoch), false, |_, s| {
            if s.current != Some(old) { return None }
            Some(s.begin(Ticket { op: old.op.checked_add(1)?, ..old }, Step::Superseded))
        })
    }

    /// A physical generation and a local seek epoch must both match. Neither
    /// value is included in records or exposed in diagnostics.
    pub fn seek(&self, source: (u64, u64), epoch: u32) {
        self.with(None, false, |_, s| {
            let old = s.current.filter(|_| s.source == Some(source))?;
            s.begin(Ticket { op: old.op.checked_add(1)?, ..old }, Step::Superseded);
            s.seek = Some(epoch);
            Some(())
        });
    }

    pub fn dispatch(&self, source: (u64, u64), epoch: u32, reload: bool) -> Option<Ticket> {
        self.with(None, false, |_, s| {
            let current = s.current.filter(|_| s.source == Some(source) && s.seek == Some(epoch))?;
            if s.presented { return None }
            if s.rows.back().is_some_and(|row| row.step == Step::Intent) { s.push(current, Step::Dispatch); }
            if reload {
                s.source = None;
                s.push(current, Step::Closing);
            } else {
                s.push(current, Step::InPlace);
            }
            Some(current)
        })
    }

    fn snapshot(&self, epoch: u16, ticket: Option<Ticket>) -> Option<Snapshot> {
        // Reserve before locking. No allocation or formatting under the lock.
        if self.gate.load(Acquire) >> 16 != u32::from(epoch) { return None }
        let mut rows = Vec::with_capacity(LIMIT);
        self.with(Some(epoch), true, |_, s| {
            if let Some(ticket) = ticket {
                if s.current?.order() != ticket.order() { return None }
            }
            rows.extend(s.rows.iter().copied());
            let busy = self.gate.load(Relaxed) & 0xffff;
            Some(Snapshot {
                rows,
                lost: (s.seq - s.rows.len() as u32).saturating_add(busy),
                remaining_ms: DAY as u32 - s.ms,
            })
        })
    }

    pub fn enabled(&self) -> bool { self.gate.load(Acquire) != 0 }

    /// Only a route that still owns this order can bind a physical start.
    pub fn bind(&self, ticket: Ticket, source: (u64, u64)) {
        self.with(Some(ticket.epoch), false, |_, s| {
            let current = s.current?;
            if current.order() != ticket.order() || s.last_generation.is_some_and(|last| source.1 <= last) {
                return None;
            }
            s.last_generation = Some(source.1);
            s.source = Some(source);
            Some(())
        });
    }

    pub fn capture(&self, source: (u64, u64)) -> Option<Ticket> {
        self.with(None, false, |_, s| s.current.filter(|_| s.source == Some(source)))
    }

    pub fn mark(&self, ticket: Ticket, step: Step) {
        self.with(Some(ticket.epoch), false, |_, s| {
            let current = s.current?;
            let ticket = if step == Step::Stop && current.order() == ticket.order() { current } else { ticket };
            if current != ticket { return None }
            match step {
                Step::Cancelled | Step::Refused(_) | Step::Stop => {
                    s.retired = s.current.take();
                    s.source = None;
                }
                _ if s.presented => return None,
                Step::Picture => s.presented = true,
                _ => {}
            }
            s.push(ticket, step);
            Some(())
        });
    }
}

impl Ticket {
    // The handoff crate has no dependency on the playback implementation.
    // These local counters travel only on the process's in-memory Order.
    pub fn order(self) -> (u16,u32,u16) { (self.epoch,self.play,self.attempt) }
    pub fn from_order((epoch,play,attempt): (u16,u32,u16)) -> Self {
        Self { epoch,play,attempt,op:0 }
    }
    /// Revalidate before drawing cached rows, even between samples.
    pub fn live(self) -> bool {
        TIMELINE.with(Some(self.epoch), true, |_, s| {
            (s.current?.order() == self.order()).then_some(())
        }).is_some()
    }

    pub fn report(self) -> Option<Vec<(&'static str, String)>> {
        Some(TIMELINE.snapshot(self.epoch, Some(self))?.report())
    }

    pub fn mark(self, step: Step) { TIMELINE.mark(self, step); }
}

impl Grant<'_> {
    pub fn active(&self) -> bool {
        self.timeline.with(Some(self.epoch), true, |_, _| Some(())).is_some()
    }

    pub fn play(&self) -> Option<Ticket> {
        self.timeline.begin_play(Some(self.epoch))
    }

    pub fn snapshot(&self) -> Option<Snapshot> {
        self.timeline.snapshot(self.epoch, None)
    }
}

impl Drop for Grant<'_> {
    fn drop(&mut self) {
        let mut state = self.timeline.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.0 == self.epoch {
            self.timeline.gate.store(0, Release);
            state.1 = None;
        }
    }
}

#[cfg(test)]
mod tests;
