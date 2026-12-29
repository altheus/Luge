//! The server's control channel is bound to the profile, session and one socket.
//! No position travels over it. Progress still goes through the normal reporter.
use super::{desk::{Desk, For, Out, Who}, encoded, num, plan::Answer, text};
use crate::socket::{News, Order};
use serde_json::{json, Value};
use spool_handoff::Secret;
use std::collections::VecDeque;

pub const FEATURE: &str = "plan_invalidated_v1";
pub const WITHDRAWN: &str = "The server withdrew this playback plan.";
const PROTOCOL: &str = "silo.playback-control.v2";
const COMMANDS: [&str; 9] = ["pause", "unpause", "play_pause", "stop", "terminate", "display_message", "server_restarting", "server_shutting_down", "plan_invalidated"];

#[derive(Default)]
enum Lane {
    #[default]
    Off,
    Retry(u64),
    Mint(u64),
    Opening(u64),
    Live(u64),
}

struct Withdrawal { id: String, plan: String, reason: String, until: u64 }
#[derive(Default)]
pub struct Control {
    session: String,
    lane: Lane,
    retries: u32,
    pending: VecDeque<Withdrawal>,
    results: VecDeque<(String, bool)>,
    // A room accepts transport requests on its own socket. Completion
    // requires an observed group outcome on this same playback session.
    room: Option<(String, u64)>,
}

pub enum Action {
    Pause(Option<bool>),
    Stop(String),
    Notice(String),
}

fn message(value: &Value) -> String {
    text(value).chars().filter(|c| !c.is_control()).take(200).collect()
}
fn address(server: &str, session: &str) -> Option<Secret> {
    let source = server.trim_end_matches('/');
    let (scheme, rest) = source.split_once("://")?;
    let scheme = match scheme { "https" => "wss", "http" => "ws", _ => return None };
    if rest.is_empty() || rest.starts_with('/') || rest.contains(['@', '?', '#', '\\']) || rest.chars().any(|c| c.is_control() || c.is_whitespace()) { return None }
    Some(Secret(format!("{scheme}://{rest}/api/v2/playback/sessions/{}/control/ws", encoded(session))))
}

impl Control {
    pub fn generation(&self, session: &str) -> Option<u64> {
        match self.lane {
            Lane::Live(n) if self.session == session => Some(n),
            _ => None,
        }
    }

    pub fn close(&mut self, desk: &mut Desk) {
        self.reject(desk);
        if let Lane::Opening(key) | Lane::Live(key) = self.lane { desk.out.push_back(Out::Socket(Order::Close(key))) }
        *self = Self::default();
    }
    pub fn start(&mut self, desk: &mut Desk, session: String, now: u64) {
        if self.session == session { return }
        self.close(desk);
        self.session = session;
        self.lane = Lane::Retry(now);
    }
    pub fn next(&self) -> Option<u64> {
        let retry = if let Lane::Retry(at) = self.lane { Some(at) } else { None };
        self.pending.iter().map(|w| w.until).chain(retry).chain(self.room.as_ref().map(|p| p.1)).min()
    }
    fn later(&mut self, now: u64, wait: Option<u64>) {
        let delay = (1000u64 << self.retries.min(5)).min(30_000);
        self.retries = self.retries.saturating_add(1);
        self.lane = Lane::Retry(now.saturating_add(delay.max(wait.unwrap_or(0).min(60_000))));
    }
    pub fn mint(&mut self, desk: &mut Desk, who: &Who, now: u64) {
        if self.room.as_ref().is_some_and(|p| now >= p.1) { self.reject_room(desk) }
        if !matches!(self.lane, Lane::Retry(at) if now >= at) { return }
        let Some(server) = desk.server(who) else { self.later(now, None); return };
        let path = format!("/playback/sessions/{}/control/ws-ticket", encoded(&self.session));
        let body = json!({ "installation_id": server.installation });
        self.lane = Lane::Mint(desk.ask(who, For::Ticket, "POST", path, Some(&body)));
    }
    /// A late ticket for a stopped session is discarded, never spent on a new one.
    pub fn minted(&mut self, desk: &mut Desk, who: &Who, now: u64, key: u64, status: u16, said: Answer) -> Option<&'static str> {
        if !matches!(self.lane, Lane::Mint(n) if n == key) { return None }
        if status == 410 {
            self.close(desk);
            return Some(if let Answer::Ended(why) = said { why } else { "The server ended playback." });
        }
        let wait = match said {
            Answer::Fine(data) if data["protocol"] == PROTOCOL => {
                let ticket = text(&data["ticket"]);
                if let Some(address) = address(&who.server, &self.session).filter(|_| {
                    !ticket.is_empty() && ticket.len() <= 4096 && ticket.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
                        && num(&data["expires_in"]).is_some_and(|n| n > 0.0 && n <= 30.0)
                }) {
                    desk.out.push_back(Out::Socket(Order::Open { key, address, protocol: PROTOCOL, ticket: Secret(ticket.into()) }));
                    self.lane = Lane::Opening(key);
                    return None
                }
                None
            }
            Answer::Away(wait) => wait,
            _ => None,
        };
        self.later(now, wait);
        None
    }

    fn send(&self, desk: &mut Desk, message: Value) {
        if let Lane::Live(key) = self.lane { desk.out.push_back(Out::Socket(Order::Send(key, message))) }
    }
    fn result(&self, desk: &mut Desk, id: &str, ok: bool) {
        self.send(desk, json!({"type":"result", "command_id":id, "session_id":self.session, "status":if ok { "completed" } else { "rejected" }}))
    }
    fn finish(&mut self, desk: &mut Desk, id: String, ok: bool) {
        self.result(desk, &id, ok);
        self.results.push_back((id, ok));
        if self.results.len() > 64 { self.results.pop_front(); }
    }
    pub fn room_id(&self) -> Option<&str> { self.room.as_ref().map(|p| p.0.as_str()) }
    fn reject_room(&mut self, desk: &mut Desk) {
        if let Some((id, _)) = self.room.take() { self.finish(desk, id, false) }
    }
    pub fn room_result(&mut self, desk: &mut Desk, now: u64, key: &str, ok: bool) {
        if self.room_id() != Some(key) { return }
        if let Some((id, until)) = self.room.take() { self.finish(desk, id, ok && now < until) }
    }
    pub fn heard(&mut self, desk: &mut Desk, now: u64, key: u64, event: &News, room: bool) -> Option<Action> {
        match event {
            News::Opened if matches!(self.lane, Lane::Opening(n) if n == key) => {
                self.lane = Lane::Live(key);
                self.retries = 0;
                let version = if desk.app.version.trim().is_empty() { "trial" } else { &desk.app.version };
                self.send(desk, json!({"type":"hello", "session_id":self.session,
                    "client":{"name":crate::APP.trim(),"version":version}, "capabilities":{"commands":COMMANDS}}));
            }
            News::Closed if matches!(self.lane, Lane::Opening(n) | Lane::Live(n) if n == key) => {
                self.later(now, None);
                self.reject_room(desk);
                if !self.pending.is_empty() { return Some(Action::Stop(WITHDRAWN.into())) }
            }
            News::Received(frame) if matches!(self.lane, Lane::Live(n) if n == key) => return self.command(desk, now, frame, room),
            _ => {}
        }
        None
    }
    fn command(&mut self, desk: &mut Desk, now: u64, frame: &Value, room: bool) -> Option<Action> {
        if frame["type"] != "command" || frame["session_id"] != self.session { return None }
        let id = frame["command_id"].as_str()?;
        if id.is_empty() || id.len() > 256 || id.chars().any(|c| c.is_control() || c.is_whitespace()) { return None }
        self.send(desk, json!({"type":"ack", "command_id":id, "session_id":self.session, "status":"accepted"}));
        if let Some((_, ok)) = self.results.iter().find(|r| r.0 == id) { self.result(desk, id, *ok); return None }
        if self.pending.iter().any(|w| w.id == id) || self.room_id() == Some(id) { return None }
        let payload = &frame["payload"];
        let action = match text(&frame["name"]) {
            "plan_invalidated" => {
                let (plan, reason) = (text(&payload["plan_id"]), text(&payload["reason"]));
                if plan.is_empty() || plan.len() > 256 || reason.is_empty() || reason.chars().any(char::is_control) || self.pending.len() >= 8 {
                    self.finish(desk, id.into(), false);
                    return Some(Action::Stop(WITHDRAWN.into()));
                }
                let ms = num(&frame["deadline_ms"]).filter(|n| *n > 0.0).unwrap_or(8000.0).min(60_000.0) as u64;
                self.pending.push_back(Withdrawal { id: id.into(), plan: plan.into(), reason: reason.chars().take(64).collect(), until: now.saturating_add(ms) });
                return None
            }
            "pause" => Some(Action::Pause(Some(true))),
            "unpause" => Some(Action::Pause(Some(false))),
            "play_pause" => Some(Action::Pause(None)),
            "stop" | "terminate" => {
                let why = if frame["issued_by"]["kind"] == "admin" { message(&frame["reason"]) } else { String::new() };
                Some(Action::Stop(if why.is_empty() { "The server ended playback.".into() } else { why }))
            }
            "server_restarting" => Some(Action::Notice("The server is restarting.".into())),
            "server_shutting_down" => Some(Action::Notice("The server is shutting down.".into())),
            "display_message" if !text(&payload["message"]).is_empty() => {
                let (name, body) = (message(&payload["title"]), message(&payload["message"]));
                Some(Action::Notice(if name.is_empty() { body } else { format!("{name} · {body}") }))
            }
            _ => None,
        };
        if room && matches!(action, Some(Action::Pause(_))) {
            if self.room.is_some() {
                self.finish(desk, id.into(), false);
                return None
            }
            let ms = frame["deadline_ms"].as_u64().unwrap_or(8000).min(60_000);
            self.room = Some((id.into(), now.saturating_add(ms)));
        } else {
            self.finish(desk, id.into(), action.is_some());
        }
        action
    }

    pub fn expired(&self, now: u64) -> bool { self.pending.iter().any(|w| now >= w.until) }
    pub fn reject(&mut self, desk: &mut Desk) {
        self.reject_room(desk);
        while let Some(w) = self.pending.pop_front() { self.finish(desk, w.id, false) }
    }
    /// Check only after an in-flight plan has settled. A different id means
    /// either the replacement succeeded or this command was already stale.
    pub fn withdrawn(&mut self, desk: &mut Desk, current: &str) -> Option<(String, u64)> {
        while let Some(w) = self.pending.front() {
            if w.plan == current { return Some((w.reason.clone(), w.until)) }
            let w = self.pending.pop_front().expect("front");
            self.finish(desk, w.id, true);
        }
        None
    }
}
