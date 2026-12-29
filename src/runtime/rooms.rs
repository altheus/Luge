//! One engagement per viewer. Only panel revisions and public labels cross to the renderer.
mod sync;
mod wire;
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

pub(super) fn eligible(who: &Session) -> bool {
    !who.temporary() && who.fields()["profileIsChild"] == false && !id(&who.fields()["profileId"]).is_empty()
}

pub(super) fn menu(ui: &Ui, item: Value, choices: Value) {
    menu_with_mix(ui, item, choices, None)
}

pub(super) fn menu_with_mix(ui: &Ui, item: Value, choices: Value, mix: Option<super::details::RoomMix>) {
    let Ok(who) = ui.session() else { return };
    let Some(play) = ui.room_player() else { return };
    let Some(base) = play.idle_generation() else { ui.notice("Finish playback first."); return };
    if !eligible(&who) { ui.notice(DENIED); return }
    let mix = if choices["audioIndex"].is_null() { None } else {
        let Some(mix) = mix else { ui.notice("Choose audio in Options."); return };
        Some((id(&item["Id"]), mix))
    };
    let owner = Rc::new(Owner { mix, ui: ui.clone(), who, play, viewer: ui.viewer(), visit: ui.visit(), epoch: ui.room_epoch(), panel: Cell::new(0), run: Cell::new(None), base: Cell::new(base) });
    let o = owner.clone();
    let p = ui.panel(json!({"title": "Watch Together", "lines": [ {"label": "Create Room", "under": item["Name"] }, {"label": "Join with Code", "more": true }] }), move |i| {
        if !o.live() { return }
        if i == 0 { o.begin(Entry::Create(item.clone(), choices.clone())) } else { o.keyboard(String::new()) }
    }, None);
    owner.panel.set(p);
}

enum Entry { Create(Value, Value), Join(String) }

struct Owner {
    mix: Option<(String, super::details::RoomMix)>,
    ui: Ui, who: Session, play: Rc<Play>, viewer: u64, visit: u64, epoch: u64, panel: Cell<u64>, run: Cell<Option<u64>>, base: Cell<u64>
}

impl Owner {
    fn current(&self) -> bool {
        self.ui.viewer() == self.viewer && self.ui.room_epoch() == self.epoch && self.ui.visit() == self.visit &&
        self.ui.client().check(&self.who).is_ok() && eligible(&self.who) &&
        self.play.room_generation() == self.base.get()
    }

    fn live(&self) -> bool { self.current() && self.ui.current_panel() == self.panel.get() }

    fn check(&self) -> Result<()> { self.live().then_some(()).ok_or(CHANGED) }

    fn keyboard(self: &Rc<Self>, prefix: String) {
        let mut lines = vec![json!({"label": "Delete last character"})];
        for c in code().chars() { lines.push(json!({"label": c.to_string() })) }
        let o = self.clone();
        self.panel.set(self.ui.panel(json!({"title": "Join with Code", "text": format!("{}{}", prefix, "·".repeat(8-prefix.len())), "at": 1, "lines": lines }), move |i| {
            if !o.live() { return }
            let mut next = prefix.clone();
            if i == 0 { next.pop(); } else if let Some(c) = code().chars().nth(i-1) { next.push(c) }
            if valid_code(&next) { o.begin(Entry::Join(next)) } else { o.keyboard(next) }
        }, None));
    }

    fn busy(&self, words: &str) {
        let ui = self.ui.clone();
        self.panel.set(ui.clone().panel(json!({"title": "Watch Together", "text": words, "lines": [ {"label": "Cancel"}] }), move |_|ui.close(), None));
    }

    fn stop(&self) {
        if let Some(n) = self.run.take() { self.play.room_stop(n) }
    }

    fn begin(self: &Rc<Self>, entry: Entry) {
        self.busy(BUSY);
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
            if o.panel.get() != 0 && o.ui.current_panel() == o.panel.get() { o.ui.close() }
            if current { if let Err(why) = result { o.ui.notice(why) } }
        });
    }

    async fn http(&self, method: &'static str, path: &str, data: Option<Value>, proof: Option<&str>, status: u16) -> Result<Value> {
        self.check()?;
        let mut req = Request::write(method, format!("/watch-together{path}"), data.as_ref()).without_replay();
        req.room_token = proof.map(String::from);
        let answer = self.ui.client().room_response(&self.who, &req, &||!self.live()).await.map_err(|_|LOST)?;
        self.check()?;
        if answer.status != status { return Err(match answer.status { 401|403 => DENIED, 404 => "Room not found.", 409 => "The room changed or ended.", _ => LOST }) }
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
        let caps = self.http("GET", "/capabilities", None, None, 200).await?;
        if !wire::available(&caps) { return Err(DENIED) }
        // Do not replay an uncertain creation or start. An explicit join reads the actual room.
        let mut room = match entry {
            Entry::Join(c) if valid_code(&c) => {
                let r = Room::read(self.http("POST", "/join", Some(json!({"code": c })), None, 200).await?, None)?;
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
enum Action { Ready(bool), Start, Policy(bool, bool), Close, Leave }

impl Owner {
    fn lobby(&self, r: &Value, caps: &Value, title: &str, send: mpsc::SyncSender<(Value, Action)>) {
        let mut lines = vec![];
        let mut actions = vec![];
        let mut add = |label: &str, action: Action| {
            lines.push(json!({"label": label })); actions.push(action);
        };
        let staged = r["selected_content_id"].is_string() && r["selection_mode"] == "host_pick";
        let ready = sync::me(r).is_some_and(|m|m["lobby_ready"] == true);
        if staged && caps["lobby_ready"] == true { add(if ready {"Not Ready"} else {"I’m Ready"}, Action::Ready(!ready)) }
        if host(r) {
            if staged && caps["staged_selection"] == true { add("Start Playback", Action::Start) }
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
        self.panel.set(self.ui.panel(json!({"title": "Watch Together", "eyebrow": format!("Room code  {}", id(&r["code"])), "text": title, "lines": lines }), move |i| {
            if let Some(&action) = actions.get(i) { let _ = send.try_send((view.clone(), action)); }
            else { ui.notice("Each viewer marks their own readiness.") }
        }, None))
    }

    async fn connected(&self, room: &mut Room, caps: &Value, link: &mut wire::Link) -> Result<()> {
        let mut clock = sync::Clock::default();
        let mut player = sync::Player::default();
        let mut admitted = false;
        let mut drawn = Value::Null;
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
            while let Some(event) = link.next() {
                match &event.news {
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
                if drawn != *r {
                    if let Some((_, title)) = &staged { self.lobby(r, caps, title, tx.clone()) }
                    drawn = r.clone()
                }
                if let Ok((old, action)) = rx.try_recv() {
                    if old != *r { self.ui.delay(50).await; continue }
                    while rx.try_recv().is_ok() {}
                    match action {
                        Action::Leave => return Ok(()),
                        Action::Ready(yes) => link.send(json!({"type": "lobby_ready", "ready": yes })),
                        Action::Close => return room.close(self).await,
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
                            drawn = Value::Null;
                            room.change(self, verb, path, data).await.map_err(|e|if e == LOST {"Room update unconfirmed. Join again to check."} else { e })?;
                            continue
                        }
                        _ => return Err(DENIED)
                    }
                }
            } else {
                drawn = Value::Null;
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
