//! The server's realtime connection. Keys belong to one ticket request. A replaced
//! socket cannot send commands to another play, even if a server reuses session ids.
mod stream;
use plx_net::{net::Tls, ws};
use serde_json::Value;
use spool_handoff::Secret;
use std::sync::{Arc, atomic::{AtomicBool, AtomicUsize, Ordering}};
use std::time::Duration;

#[derive(Debug, PartialEq)]
pub enum Order {
    Open { key: u64, address: Secret, protocol: &'static str, ticket: Secret },
    Send(u64, Value),
    Close(u64),
}
pub enum News { Opened, Received(Value), Closed }
pub struct Event { pub key: u64, pub news: News, pending: Arc<AtomicUsize> }
impl Drop for Event {
    fn drop(&mut self) { self.pending.fetch_sub(1, Ordering::Relaxed); }
}
type Tell = Arc<dyn Fn(Event) + Send + Sync>;

struct Live { key: u64, send: ws::Outbox, cancel: Arc<AtomicBool>, connected: Arc<AtomicBool> }
impl Drop for Live {
    fn drop(&mut self) {
        // Queue the close behind any last result. A pending upgrade has no such result.
        if !self.connected.load(Ordering::Acquire) || !self.send.close(1000, String::new()) {
            self.cancel.store(true, Ordering::Release);
            self.send.wake();
        }
    }
}

#[derive(Default)]
pub struct Socket { live: Option<Live> }
impl Socket {
    pub fn order(&mut self, order: Order, tell: Tell) {
        match order {
            Order::Close(key) => { self.live.take_if(|l| l.key == key); }
            Order::Send(key, value) => {
                if let Some(l) = self.live.as_ref().filter(|l| l.key == key) { l.send.text(value.to_string()); }
            }
            Order::Open { key, address, protocol, ticket } => {
                self.live = None;
                let pending = Arc::new(AtomicUsize::new(0));
                let emit = move |news| {
                    let n = pending.fetch_add(1, Ordering::Relaxed);
                    tell(Event { key, news, pending: pending.clone() });
                    n < 32
                };
                let Some((send, inbox)) = ws::channel() else { emit(News::Closed); return };
                let cancel = Arc::new(AtomicBool::new(false));
                let connected = Arc::new(AtomicBool::new(false));
                let live = Live { key, send, cancel: cancel.clone(), connected: connected.clone() };
                let push = emit.clone();
                let started = plx_base::task::spawn_off_frame_sized("control", 512 << 10, move |off| {
                    let dial = ws::Dial { url: &address.0, trust: Tls::Ca, limit: 64 << 10, idle: Duration::from_secs(90) };
                    let proof = format!("silo.ticket.{}", ticket.0);
                    ws::run_with_ticket(off, dial, (protocol, &proof), stream::connect, &cancel, inbox, &mut |event| {
                        if cancel.load(Ordering::Acquire) { return }
                        let news = match event {
                            ws::Event::Opened => { connected.store(true, Ordering::Release); News::Opened }
                            ws::Event::Text(s) => match serde_json::from_str(&s) { Ok(m) => News::Received(m), Err(_) => return },
                            _ => return,
                        };
                        if !push(news) { cancel.store(true, Ordering::Release) }
                    });
                    push(News::Closed);
                });
                if started { self.live = Some(live) } else { emit(News::Closed); }
            }
        }
    }
}
