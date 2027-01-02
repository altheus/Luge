//! One engagement per viewer. Only panel revisions and public labels cross to the renderer.
mod picker;
mod sync;
mod wire;
#[cfg(test)]
mod lobby_tests;
#[cfg(test)]
mod picker_tests;
use crate::localize::Key;
use super::{client::{ Request, Session }, details::playback, play::Play, titles, ui::Ui };
use crate::socket::{ Socket, News, Order, Event };
use serde_json::{ Value, json };
use std::{ cell::Cell, rc::Rc, sync::{ Arc, mpsc }, time::Instant };
use wire::{ Room, id, number, host, code, valid_code };
type Result<T> = std::result::Result<T, &'static str>;
const LOST: &str = "Watch Together disconnected. Join again to reconnect.";
const DENIED: &str = "Watch Together isn’t available for this profile.";
const SOURCE: &str = "This room’s version isn’t available for this profile.";
const CHANGED: &str = "Playback changed.";
const BUSY: &str = "Connecting…";
const REPLACED: &str = "This profile joined on another device.";
const CLOSED: &str = "The room has ended.";
const NOT_FOUND: &str = "Room not found.";
const CHANGED_ROOM: &str = "The room changed or ended.";

pub(super) fn eligible(who: &Session) -> bool {
    !who.temporary() && who.fields()["profileIsChild"] == false && !id(&who.fields()["profileId"]).is_empty()
}

fn words(language: crate::localize::Language, why: &'static str) -> &'static str {
    match why {
        NOT_FOUND => language.word(Key::LugeRoomsUnknownCode),
        CHANGED_ROOM => language.word(Key::LugeRoomsChanged),
        picker::UNCONFIRMED => language.word(Key::LugeRoomsUnconfirmed),
        why => why
    }
}

/// This TV's Watch Together switch, on unless someone turned it off.
const SWITCH: &str = "silo-webos-watch-together";

pub(super) fn enabled(store: &crate::store::Store) -> bool { store.get(SWITCH).as_deref() != Some("0") }

pub(super) fn set_enabled(store: &mut crate::store::Store, on: bool) {
    if on { store.remove(SWITCH) } else { store.set(SWITCH.into(), "0".into()) }
}

/// Whether to offer a room. A room already open does not depend on the switch.
pub(super) fn offered(ui: &Ui, who: &Session) -> bool { eligible(who) && enabled(&ui.saved().store.borrow()) }

pub(super) fn menu(ui: &Ui, item: Value, choices: Value) {
    menu_with_mix(ui, item, choices, None)
}

pub(super) fn menu_with_mix(ui: &Ui, item: Value, choices: Value, mix: Option<super::details::RoomMix>) {
    let Some(mut owner) = owner(ui) else { return };
    owner.mix = if choices["audioIndex"].is_null() { None } else {
        let Some(mix) = mix else { ui.notice("Choose audio in Options."); return };
        Some((id(&item["Id"]), mix))
    };
    let owner = Rc::new(owner);
    let o = owner.clone();
    let p = ui.panel(json!({"title": "Watch Together", "lines": [ {"label": "Create Room", "under": item["Name"] }, {"label": "Join with Code", "more": true }] }), move |i| {
        if !o.live() || !offered(&o.ui, &o.who) { return }
        if i == 0 { o.begin(Entry::Create(item.clone(), choices.clone())) } else { o.keyboard(String::new()) }
    }, None);
    owner.panel.set(p);
}

/// Watch Together with no title in hand: join a room, or start an empty one the server can fill.
pub(super) fn hub(ui: &Ui) {
    // An open panel may be a room's lobby. Replacing it would drop the room.
    if ui.current_panel() != 0 { return }
    let Some(owner) = owner(ui).map(Rc::new) else { return };
    owner.busy(ui.language().word(Key::LugeRoomsConnecting));
    let o = owner.clone();
    ui.spawn(async move {
        let caps = o.http("GET", "/capabilities", None, None, 200).await;
        if !o.live() { return }
        let unavailable = o.ui.language().word(Key::LugeRoomsUnavailable);
        match caps {
            Ok(caps) if wire::available(&caps) => o.entries(caps["staged_selection"] == true),
            answer => {
                o.ui.close();
                o.ui.notice(match answer { Ok(_) | Err(DENIED | NOT_FOUND) => unavailable, Err(why) => words(o.ui.language(), why) });
            }
        }
    });
}

/// The account, device and playback checks every way in shares.
fn owner(ui: &Ui) -> Option<Owner> {
    let who = ui.session().ok()?;
    let play = ui.room_player()?;
    let Some(base) = play.idle_generation() else { ui.notice(ui.language().word(Key::LugeRoomsStopFirst)); return None };
    if !eligible(&who) { ui.notice(DENIED); return None }
    // A menu drawn before the switch was turned off can't open a room.
    if !offered(ui, &who) { return None }
    Some(Owner { mix: None, ui: ui.clone(), who, play, viewer: ui.viewer(), visit: ui.visit(), epoch: ui.room_epoch(), panel: Cell::new(0), run: Cell::new(None), base: Cell::new(base), unknown_code: Cell::new(false) })
}

enum Entry { Create(Value, Value), Host, Join(String) }

struct Owner {
    mix: Option<(String, super::details::RoomMix)>,
    ui: Ui, who: Session, play: Rc<Play>, viewer: u64, visit: u64, epoch: u64, panel: Cell<u64>, run: Cell<Option<u64>>, base: Cell<u64>,
    /// The server knows no room by the code just typed.
    unknown_code: Cell<bool>
}

impl Owner {
    fn current(&self) -> bool {
        self.ui.viewer() == self.viewer && self.ui.room_epoch() == self.epoch && self.ui.visit() == self.visit &&
        self.ui.client().check(&self.who).is_ok() && eligible(&self.who) &&
        self.play.room_generation() == self.base.get()
    }

    fn live(&self) -> bool { self.current() && self.ui.current_panel() == self.panel.get() }

    fn check(&self) -> Result<()> { self.live().then_some(()).ok_or(CHANGED) }

    fn entries(self: &Rc<Self>, can_start: bool) {
        let language = self.ui.language();
        let mut lines = vec![json!({"label": language.word(Key::LugeRoomsJoin), "more": true })];
        if can_start { lines.insert(0, json!({"label": language.word(Key::LugeRoomsStart) })) }
        let o = self.clone();
        self.panel.set(self.ui.panel(json!({"title": "Watch Together", "caption": language.word(Key::WatchPartyPickerWatchTogether), "lines": lines }), move |i| {
            if !o.live() || !offered(&o.ui, &o.who) { return }
            if can_start && i == 0 { o.begin(Entry::Host) } else { o.keyboard(String::new()) }
        }, None));
    }

    fn keyboard(self: &Rc<Self>, prefix: String) {
        let language = self.ui.language();
        let mut lines = vec![json!({"label": language.word(Key::LugeRoomsDelete) })];
        for c in code().chars() { lines.push(json!({"label": c.to_string() })) }
        let o = self.clone();
        self.panel.set(self.ui.panel(json!({"title": "Join with Code", "caption": language.word(Key::LugeRoomsJoin), "text": format!("{}{}", prefix, "·".repeat(8-prefix.len())), "at": 1, "lines": lines }), move |i| {
            if !o.live() { return }
            let mut next = prefix.clone();
            if i == 0 { next.pop(); } else if let Some(c) = code().chars().nth(i-1) { next.push(c) }
            if valid_code(&next) { o.begin(Entry::Join(next)) } else { o.keyboard(next) }
        }, None));
    }

    fn busy(&self, words: &str) {
        let ui = self.ui.clone();
        let language = ui.language();
        self.panel.set(ui.clone().panel(json!({"title": "Watch Together", "caption": language.word(Key::WatchPartyPickerWatchTogether), "text": words,
            "lines": [ {"label": language.word(Key::CommonCancel) }] }), move |_|ui.close(), None));
    }

    fn stop(&self) {
        if let Some(n) = self.run.take() { self.play.room_stop(n) }
    }

    fn begin(self: &Rc<Self>, entry: Entry) {
        // Entry only. Reconnects and open rooms never pass through here.
        if !offered(&self.ui, &self.who) { return }
        self.busy(self.ui.language().word(Key::LugeRoomsConnecting));
        let o = self.clone();
        self.ui.spawn(async move {
            let mut job = std::pin::pin!(o.serve(entry));
            let result = loop {
                use std::{ future::{ Future, poll_fn }, task::Poll };
                let mut timer = std::pin::pin!(o.ui.delay(250));
                let step = poll_fn(|cx| {
                    if !o.live() { return Poll::Ready(Some(Err(CHANGED))) }
                    if let Poll::Ready(r) = job.as_mut().poll(cx) { return Poll::Ready(Some(r)) }
                    timer.as_mut().poll(cx).map(|_|None)
                }).await;
                if let Some(r) = step { break r }
            };
            o.stop();
            let current = o.live();
            // Nothing was joined, so the code can be typed again.
            if o.unknown_code.take() && current {
                o.ui.notice(words(o.ui.language(), NOT_FOUND));
                return o.keyboard(String::new())
            }
            if o.panel.get() != 0 && o.ui.current_panel() == o.panel.get() { o.ui.close() }
            if current { if let Err(why) = result { o.ui.notice(words(o.ui.language(), why)) } }
        });
    }

    async fn http(&self, method: &'static str, path: &str, data: Option<Value>, proof: Option<&str>, status: u16) -> Result<Value> {
        self.check()?;
        let mut req = Request::write(method, format!("/watch-together{path}"), data.as_ref()).without_replay();
        req.room_token = proof.map(String::from);
        let answer = self.ui.client().room_response(&self.who, &req, &||!self.live()).await.map_err(|_|LOST)?;
        self.check()?;
        if answer.status != status { return Err(match answer.status { 401|403 => DENIED, 404 => NOT_FOUND, 409 => CHANGED_ROOM, _ => LOST }) }
        req.json(&answer).map_err(|_|LOST)
    }

    async fn file(&self, item: &Value, choices: &Value) -> Result<(String, Value)> {
        self.check()?;
        if !matches!(item["Type"].as_str(), Some("Movie"|"Episode")) || id(&item["Id"]).is_empty() { return Err(SOURCE) }
        let watch = playback::get_watch_detail(&self.ui, &self.who, item, true).await.map_err(|_|SOURCE)?;
        self.check()?;
        if watch["content_id"] != item["Id"] { return Err(SOURCE) }
        let file = playback::select_playback_version(&watch, choices, self.ui.resolution_for(&self.who)).ok_or(SOURCE)?;
        let fid = number(&file["file_id"]).ok_or(SOURCE)?;
        if choices["pinsVersion"] == true && id(&choices["fileId"]) != fid { return Err(SOURCE) }
        Ok((fid, watch))
    }

    async fn serve(&self, entry: Entry) -> Result<()> {
        // A server with no such endpoint is unsupported, not a wrong code.
        let caps = self.http("GET", "/capabilities", None, None, 200).await.map_err(|e|if e == NOT_FOUND { DENIED } else { e })?;
        if !wire::available(&caps) { return Err(DENIED) }
        // Do not replay an uncertain creation or start. An explicit join reads the actual room.
        let mut room = match entry {
            Entry::Join(c) if valid_code(&c) => {
                let joined = self.http("POST", "/join", Some(json!({"code": c })), None, 200).await
                    .inspect_err(|&why|self.unknown_code.set(why == NOT_FOUND))?;
                let r = Room::read(joined, None)?;
                if r.view["code"] != c { return Err(LOST) }
                r
            }
            Entry::Create(item, choices) if caps["staged_selection"] == true => {
                let (file, watch) = self.file(&item, &choices).await?;
                if let Some((_, mix)) = &self.mix {
                    playback::select_playback_version(&watch, &choices, self.ui.resolution_for(&self.who))
                        .and_then(|f|mix.resolve(f)).ok_or("Choose audio in Options.")?;
                }
                let uuid = crate::silo::room_uuid();
                let mut r = Room::read(self.http("POST", "/rooms", Some(json!({"room_id": uuid, "selection_mode": "host_pick"})), None, 201).await?, Some(&uuid))?;
                if !host(&r.view) { return Err(DENIED) }
                let mut selection = json!({"content_id": item["Id"], "file_id": file });
                if let Some(library) = number(&item["LibraryId"]) { selection["library_id"] = library.into() }
                r.change(self, "PUT", "/staged-selection", Some(selection)).await?;
                if r.view["selected_content_id"] != item["Id"] || id(&r.view["selected_file_id"]) != file { return Err(SOURCE) }
                r
            }
            Entry::Host if caps["staged_selection"] == true => {
                // A lobby this TV could not fill is not worth creating.
                if self.movies().await?.is_empty() { return Err(self.ui.language().word(Key::LugeRoomsNothing)) }
                if !offered(&self.ui, &self.who) { return Err(CHANGED) }
                let uuid = crate::silo::room_uuid();
                let r = Room::read(self.http("POST", "/rooms", Some(json!({"room_id": uuid, "selection_mode": "host_pick"})), None, 201).await?, Some(&uuid))?;
                if !host(&r.view) || r.view["selection_mode"] != "host_pick" { return Err(DENIED) }
                r
            }
            _ => return Err(DENIED)
        };
        let mut failures = 0u32;
        loop {
            self.check()?;
            if failures > 0 {
                self.ui.delay(500 << failures).await;
                match room.change(self, "GET", "", None).await {
                    Err(LOST) if failures < 3 => { failures += 1; continue }
                    other => other?,
                }
            }
            let mut link = match wire::Link::connect(self, &room).await {
                Err(LOST) if failures < 3 => { failures += 1; continue }
                other => other?,
            };
            let started = Instant::now();
            match self.connected(&mut room, &caps, &mut link).await {
                Err(LOST) => {
                    failures = retry_budget(failures, started.elapsed().as_secs()).ok_or(LOST)?;
                    if let Some(n) = self.run.get() { self.play.room_command(n, "pause", 0.0); }
                    else if self.live() { self.busy("Reconnecting…") }
                }
                result => return result
            }
        }
    }

    async fn launch(&self, r: &Value) -> Result<()> {
        let content = r["selected_content_id"].as_str().filter(|s| !s.is_empty()).ok_or(SOURCE)?;
        let library = number(&r["selected_library_id"]);
        let file = number(&r["selected_file_id"]).ok_or(SOURCE)?;
        let item = titles::get_catalog_item(self.ui.client(), &self.who, content, library.as_deref()).await.map_err(|_|SOURCE)?;
        self.check()?;
        if item["Id"] != content { return Err(SOURCE) }
        let mut choices = json!({"fileId": file, "pinsVersion": true });
        let (_, watch) = self.file(&item, &choices).await?;
        if let Some((_, mix)) = self.mix.as_ref().filter(|(id,_)|host(r) && id == content) {
            let at = playback::select_playback_version(&watch, &choices, self.ui.resolution_for(&self.who))
                .and_then(|f|mix.resolve(f)).ok_or("Choose audio in Options.")?;
            choices["audioIndex"] = at.into();
        }
        if self.play.idle_generation() != Some(self.base.get()) { return Err(CHANGED) }
        self.ui.close();
        self.panel.set(0);
        let n = self.play.room_start(self.who.clone(), item, choices, watch, r["selection_revision"].as_u64().ok_or(LOST)?, r["anchor_position_seconds"].as_f64().unwrap_or(0.0)).ok_or(SOURCE)?;
        self.base.set(n);
        self.run.set(Some(n)); Ok(())
    }
}

#[derive(Clone, Copy)]
enum Action { Ready(bool), Start, Resume, Policy(bool, bool), Close, Leave, Answer(bool), Choose, Pick(usize), PickBack }

/// What the lobby shows, across the room's frequent snapshots.
#[derive(Default)]
struct Lobby { drawn: Value, asking: Option<Asking>, starting: Option<Starting>, picking: Option<picker::Picking>, title: String, unplayable: Option<picker::Chosen> }

/// A resume the room has not yet shown the outcome of. It is never resent.
struct Starting { id: String, deadline: u64, accepted: bool, about: [Value; 3] }

/// A host's unanswered question, about one selection.
struct Asking { end: bool, about: [Value; 3] }

fn selection(r: &Value) -> [Value; 3] {
    ["selection_revision", "selected_content_id", "selected_file_id"].map(|key|r[key].clone())
}

/// Where the room can pick this selection up again, if the server keeps one.
fn bookmark(r: &Value, caps: &Value) -> Option<u64> {
    if caps["party_upgrades"] != true || caps["staged_selection"] != true || !host(r)
        || r["phase"] != "lobby" || r["selection_mode"] != "host_pick" || !r["selected_content_id"].is_string() { return None }
    r["resume_position_seconds"].as_f64().filter(|at|at.is_finite() && *at > 0.0).map(|at|at as u64)
}

fn timecode(s: u64) -> String {
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

impl Owner {
    fn lobby(&self, r: &Value, caps: &Value, title: &str, playable: bool, send: mpsc::SyncSender<(Value, Action)>) {
        let mut lines = vec![];
        let mut actions = vec![];
        let mut add = |label: &str, action: Action| {
            lines.push(json!({"label": label })); actions.push(action);
        };
        let staged = r["selected_content_id"].is_string() && r["selection_mode"] == "host_pick";
        let ready = sync::me(r).is_some_and(|m|m["lobby_ready"] == true);
        let replace = picker::may_choose(r, caps) && picker::staged(r);
        if picker::may_choose(r, caps) && !replace { add(self.ui.language().word(Key::LugeRoomsChoose), Action::Choose) }
        if staged && caps["lobby_ready"] == true { add(if ready {"Not Ready"} else {"I’m Ready"}, Action::Ready(!ready)) }
        if host(r) {
            let language = self.ui.language();
            if let Some(at) = bookmark(r, caps).filter(|_|playable) {
                add(&language.word(Key::LugeRoomsResume).replacen("{time}", &timecode(at), 1), Action::Resume);
                add(language.word(Key::LugeRoomsRestart), Action::Start)
            } else if playable && staged && caps["staged_selection"] == true { add("Start Playback", Action::Start) }
            if replace { add(language.word(Key::LugeRoomsChange), Action::Choose) }
            let allow = r["guest_control_policy"] != "guest_play_pause";
            add(if allow {"Allow Guests to Play and Pause"} else {"Only Host Can Play and Pause"}, Action::Policy(allow, false));
            if !allow && caps["party_upgrades"] == true {
                let seek = r["guests_can_seek"] != true;
                add(if seek {"Allow Guest Seeking"} else {"Disable Guest Seeking"}, Action::Policy(true, seek));
            }
            add("End Room for Everyone", Action::Close)
        }
        add("Leave Room", Action::Leave);
        for m in r["members"].as_array().into_iter().flatten().filter(|m|m["connected"] == true) {
            let role = if m["is_host"] == true {"Host"} else {"Guest"};
            let status = if m["lobby_ready"] == true {"Ready"} else {"Waiting"};
            lines.push(json!({"label": m["display_name"], "under": role, "value": status }))
        }
        let view = r.clone();
        let ui = self.ui.clone();
        // A guest's Back just leaves. A host is asked first.
        let back = host(r).then(|| {
            let (view, send) = (r.clone(), send.clone());
            Rc::new(move || { let _ = send.try_send((view.clone(), Action::Leave)); }) as Rc<dyn Fn()>
        });
        self.panel.set(self.ui.panel(json!({"title": "Watch Together", "eyebrow": format!("Room code  {}", id(&r["code"])), "text": title, "lines": lines }), move |i| {
            if let Some(&action) = actions.get(i) { let _ = send.try_send((view.clone(), action)); }
            else { ui.notice("Each viewer marks their own readiness.") }
        }, back))
    }

    fn confirm(&self, end: bool, r: &Value, send: mpsc::SyncSender<(Value, Action)>) {
        let language = self.ui.language();
        let (title, text, yes) = if end {
            (Key::LugeRoomsEnd, Key::LugeRoomsEndQuestion, Key::LugeRoomsEnd)
        } else {
            (Key::LugeRoomsLeave, Key::LugeRoomsLeaveHost, Key::LugeRoomsLeave)
        };
        let (view, cancel) = (r.clone(), send.clone());
        let back: Rc<dyn Fn()> = {
            let view = r.clone();
            Rc::new(move || { let _ = cancel.try_send((view.clone(), Action::Answer(false))); })
        };
        self.panel.set(self.ui.panel(json!({"title": language.word(title), "text": language.word(text), "at": 0,
            "lines": [ {"label": language.word(Key::CommonCancel) }, {"label": language.word(yes), "danger": true } ]}),
            move |i| { let _ = send.try_send((view.clone(), Action::Answer(i == 1))); }, Some(back)));
    }

    fn resume(&self, lobby: &mut Lobby, r: &Value, caps: &Value, link: &mut wire::Link) {
        if lobby.starting.is_some() || bookmark(r, caps).is_none() { return }
        let id = crate::silo::room_uuid();
        link.send(json!({"type": "party_start", "resume": true, "request_id": id }));
        lobby.starting = Some(Starting { id, deadline: self.ui.now() + 2000, accepted: false, about: selection(r) });
    }

    fn start_failed(&self) { self.ui.notice(self.ui.language().word(Key::LugeRoomsStartFailed)) }

    fn party_result(&self, lobby: &mut Lobby, v: &Value) {
        let Some(starting) = lobby.starting.as_mut() else { return };
        if v["action"] != "party_start" || v["request_id"] != starting.id.as_str() { return }
        if v["ok"] == true { starting.accepted = true }
        else {
            lobby.starting = None;
            self.start_failed();
        }
    }

    /// The room left the lobby: nothing asked or awaited there still applies.
    fn withdraw(&self, lobby: &mut Lobby) {
        lobby.drawn = Value::Null;
        lobby.starting = None;
        let asking = lobby.asking.take().is_some();
        if lobby.picking.take().is_some() || asking { self.busy(BUSY) }
    }

    /// Draws the lobby or the host's question, and returns what may now be done.
    fn lobby_step(&self, lobby: &mut Lobby, r: &Value, caps: &Value, title: &str,
        send: &mpsc::SyncSender<(Value, Action)>, got: &mpsc::Receiver<(Value, Action)>) -> Option<Action> {
        if lobby.asking.as_ref().is_some_and(|asked|!host(r) || asked.about != selection(r)) {
            lobby.asking = None;
            lobby.drawn = Value::Null;
        }
        if let Some(starting) = &lobby.starting {
            if !host(r) || starting.about != selection(r) { lobby.starting = None }
            else if self.ui.now() >= starting.deadline {
                // No reply means the outcome is unknown, so say so and leave the choice to the host.
                if !starting.accepted { self.start_failed() }
                lobby.starting = None;
            }
        }
        if lobby.title != title { lobby.title = title.into() }
        self.check_titles(lobby, r, caps);
        // Readiness and member updates must not replace an open question or the titles.
        if lobby.asking.is_none() && lobby.picking.is_none() && lobby.drawn != *r {
            self.lobby(r, caps, title, lobby.unplayable.as_ref() != Some(&picker::chosen(r)), send.clone());
            lobby.drawn = r.clone();
        }
        let (seen, action) = got.try_recv().ok()?;
        if !self.live() { return None }
        match action {
            Action::Answer(yes) => {
                let asked = lobby.asking.take()?;
                lobby.drawn = Value::Null;
                yes.then_some(if asked.end { Action::Close } else { Action::Leave })
            }
            Action::PickBack => { self.leave_titles(lobby); None }
            Action::Pick(row) => { self.picked(lobby, r, row, send); None }
            // A lobby row pressed as the titles opened.
            _ if lobby.picking.is_some() => None,
            Action::Leave | Action::Close if host(r) => {
                if lobby.asking.is_none() {
                    let end = matches!(action, Action::Close);
                    lobby.asking = Some(Asking { end, about: selection(r) });
                    self.confirm(end, r, send.clone());
                }
                None
            }
            Action::Leave => Some(action),
            // The room changed after this row was drawn.
            _ if seen != *r => None,
            Action::Start | Action::Resume if lobby.starting.is_some() => None,
            Action::Choose => { self.choose_title(lobby, r, caps, send); None }
            _ => {
                while got.try_recv().is_ok() {}
                Some(action)
            }
        }
    }

    async fn connected(&self, room: &mut Room, caps: &Value, link: &mut wire::Link) -> Result<()> {
        let mut clock = sync::Clock::default();
        let mut player = sync::Player::default();
        let mut admitted = false;
        let mut lobby = Lobby::default();
        let mut choosing: Option<picker::Job<'_>> = None;
        let mut staged: Option<((String, Option<String>), String)> = None;
        let (tx, rx) = mpsc::sync_channel(1);
        let begin = Instant::now();
        let mut revision = None;
        // Poll catalog and Watch reads alongside the socket so a superseding revision
        // can discard the future before it reaches the native player.
        let mut loading: Option<std::pin::Pin<Box<dyn std::future::Future<Output = Result<()>> + '_>>> = None;
        loop {
            self.check()?;
            let now = self.ui.now() as i64;
            while let Some(news) = link.next() {
                match &news {
                    News::Opened => clock.tick(now, link)?,
                    News::Closed => return Err(LOST),
                    News::Received(v) => match v["type"].as_str() {
                        Some("connection_replaced") => return Err(REPLACED),
                        Some("room_closed") => return Err(CLOSED),
                        Some("error") => return Err("Silo refused the room request."),
                        Some("pong") => clock.pong(v, now),
                        Some("snapshot") => {
                            room.update(&v["room"])?;
                            let me = sync::me(&room.view).ok_or(DENIED)?;
                            if id(&me["profile_id"]) != id(&self.who.fields()["profileId"]) || id(&me["user_id"]) != id(&self.who.fields()["userId"]) { return Err(DENIED) }
                            admitted = true
                        }
                        Some("transport_command") => player.receive(&v["command"]),
                        Some("party_result") => self.party_result(&mut lobby, v),
                        _ => {}
                    }
                }
            }
            if !admitted {
                if begin.elapsed().as_secs()>12 { return Err(LOST) }
                self.ui.delay(100).await;
                continue
            }
            clock.tick(now, link)?;
            let r = &room.view;
            if r["phase"] == "lobby" {
                loading = None;
                revision = None; player = sync::Player::default();
                self.stop();
                let item = id(&r["selected_content_id"]);
                let library = number(&r["selected_library_id"]);
                let key = (item.clone(), library.clone());
                if staged.as_ref().is_none_or(|(last, _)|last != &key) {
                    let title = if item.is_empty() {"Waiting for a selection".to_owned() } else {
                        let card = titles::get_catalog_item(self.ui.client(), &self.who, &item, library.as_deref()).await.map_err(|_|SOURCE)?;
                        self.check()?;
                        if card["Id"] != item || !matches!(card["Type"].as_str(), Some("Movie"|"Episode")) { return Err(SOURCE) }
                        id(&card["Name"])
                    };
                    staged = Some((key, title));
                    continue
                }
                let Some((_, title)) = &staged else { return Err(SOURCE) };
                let action = self.lobby_step(&mut lobby, r, caps, title, &tx, &rx);
                self.title_step(&mut lobby, &mut choosing, room, caps, &tx).await?;
                let r = &room.view;
                if let Some(action) = action {
                    match action {
                        Action::Leave => return Ok(()),
                        Action::Ready(yes) => link.send(json!({"type": "lobby_ready", "ready": yes })),
                        Action::Resume if host(r) => self.resume(&mut lobby, r, caps, link),
                        Action::Close => {
                            self.busy("Updating room…");
                            return room.close(self).await
                        }
                        Action::Start|Action::Policy(..) if host(r) => {
                            let (verb, path, data) = match action {
                                Action::Policy(yes, seek) => {
                                    let mut body = json!({"guest_control_policy": if yes {"guest_play_pause"} else {"host_only"} });
                                    if seek { body["guests_can_seek"] = true.into() }
                                    ("PATCH", "/policy", Some(body))
                                }
                                _ => ("POST", "/playback/start", None)
                            };
                            self.busy("Updating room…");
                            lobby.drawn = Value::Null;
                            room.change(self, verb, path, data).await.map_err(|e|if e == LOST {"Room update unconfirmed. Join again to check."} else { e })?;
                            continue
                        }
                        _ => return Err(DENIED)
                    }
                }
            } else {
                self.withdraw(&mut lobby);
                choosing = None;
                let rev = r["selection_revision"].as_u64().ok_or(LOST)?;
                if revision != Some(rev) {
                    if self.run.get().is_some() && self.play.room_revision() != Some(rev) { self.stop() }
                    loading = None;
                    revision = Some(rev); player = sync::Player::default();
                    player.revision = Some(rev);
                }
                if !r["up_next"].is_null() { loading = None }
                if self.run.get().is_none() && r["up_next"].is_null() {
                    if loading.is_none() && self.play.idle_generation() == Some(self.base.get()) {
                        self.busy("Opening the room’s selection…");
                        let selection = r.clone();
                        loading = Some(Box::pin(async move { self.launch(&selection).await }));
                    }
                    if let Some(job) = loading.as_mut() {
                        use std::task::Poll;
                        let result = std::future::poll_fn(|cx|Poll::Ready(job.as_mut().poll(cx))).await;
                        if let Poll::Ready(value) = result { loading = None; value?; }
                    }
                }
                if let Some(n) = self.run.get() {
                    if let Some(sample) = self.play.room_sample(n) {
                        if let Some(server) = clock.server(now) { player.drive(self, n, r, &sample, link, server)? }
                    } else {
                        self.run.set(None);
                        if self.play.room_exit(n) == "back" && host(r) && caps["stop_playback"] == true {
                            self.busy("Returning to the lobby…");
                            room.change(self, "POST", "/playback/stop", None).await.map_err(|_|"Couldn’t confirm the room stopped.")?;
                            if room.view["phase"] != "lobby" { return Err(CHANGED) }
                            continue
                        }
                        return Ok(())
                    }
                }
            }
            self.ui.delay(if self.run.get().is_some() { 75 } else { 150 }).await
        }
    }
}

fn retry_budget(failures: u32, seconds: u64) -> Option<u32> {
    // A healthy socket earns a new budget, including when its last
    // reconnect needed all three attempts. Short failures stay bounded.
    let prior = if seconds > 30 { 0 } else { failures };
    (prior < 3).then_some(prior + 1)
}

#[test]
fn room_healthy_reattachment_earns_a_fresh_retry_budget() {
    assert_eq!(retry_budget(0, 0), Some(1));
    assert_eq!(retry_budget(1, 0), Some(2));
    assert_eq!(retry_budget(2, 0), Some(3));
    assert_eq!(retry_budget(3, 0), None);
    assert_eq!(retry_budget(3, 31), Some(1));
    assert_eq!(retry_budget(3, 300), Some(1));
}
