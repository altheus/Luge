//! One film in the player: its session with Silo from Play to the stop. Silo plans, the player owns the picture, and the
//! pages know the titles. All three are slow, and may fail or answer late, in any order.
pub(super) mod p7;
pub(super) mod picture;
mod preview;
mod saved;
use super::desk::{answer, name, Desk, For, Out, Who, LEFT};
use super::order::{self, Way};
use super::control::{self, Action, Control};
use super::parts::{self, Parts};
use super::{id, list, num, pick, plan::{self, Active, Answer, App}, sound, text, yes};
use serde_json::{json, Value};
use plx_base::diag::timing::{Reason, Step, Ticket, TIMELINE};
use super::transcode;
use spool_handoff::{Command, Event, Failure, LinkReason, Order, Secret, SleepChoice, SleepMenu, State, Want};

/// Silo ends a session after 45 s without a sign of life.
const REPORT_EVERY: u64 = 10_000;
/// A report without an answer in this time no longer holds back the next.
const REPORT_STUCK: u64 = 30_000;
/// How long a server in trouble is asked again: at a start the viewer is waiting, later the film still plays.
const START_TRIES: u64 = 8_000;
const PATIENCE: u64 = 120_000;
/// A second failure within this time is the same problem.
const SAME_PROBLEM: u64 = 60_000;
pub(super) const RECONNECT_RETRIES: u32 = 12;
/// Include time in the worker queue and on the way back to Films.
pub(super) const RESPONSE_MS: u64 = crate::http::PLAN_TIMEOUT_MS + 2_000;

/// The order waits this long for markers and the next episode, then goes without them.
const EXTRAS_WAIT: u64 = 1500;
/// How long an open player waits for the next film.
const HANDOVER: u64 = 5000;
/// The player says where it is every 5 s.
const BETWEEN_REPORTS: u64 = 5500;

const LOST: &str = "Playback stopped because the server couldn't be reached.";
const FAILED: &str = "Playback failed.";
const NOT_ORIGINAL: &str = "Silo couldn’t send the original 4K file.";
const UNPLAYABLE: &str = "This file couldn't be played.";
const SECOND_LOST: &str = "Second subtitle unavailable.";
const ASLEEP: &str = "The sleep timer ended playback.";
pub const SWITCHING: &str = "The TV is still switching. Try again in a moment.";

/// The foreground can outlive a page event. Only the current order may draw
/// this snapshot, and only its exhausted generation may request another try.
#[derive(Clone, Debug)]
pub struct Recovery {
    pub n: u64,
    // The failed order stays identifiable even if the foreground receives
    // both a retry acknowledgement and its replacement in the same tick.
    origin: String,
    pub order: String,
    pub generation: String,
    pub state: &'static str,
    retries: u32,
    awaiting_picture: bool,
}
impl Recovery {
    fn show(&self, desk: &mut Desk, state: &str) {
        desk.page(json!({"is":"recovery","n":self.n,"origin":self.origin,"order":self.order,"generation":self.generation,"state":state}));
    }
}

/// What Silo is asked for.
#[derive(Clone, Debug)]
enum Ask { Start, Replan(Option<&'static str>) }
/// What the answer is for.
#[derive(Clone, Debug)]
enum Then {
    First,
    /// A saved subtitle may refresh its own inventory, never the film or mix.
    Saved,
    /// The address ran out: a new one, and the film plays on.
    Renew,
    /// The reader still has the old film and may be able to keep its buffer.
    NodeLost,
    /// The film stopped for want of data.
    Again,
    /// The delivery node failed before the first picture.
    Node(Failure),
    /// A server command rules out this particular route, in this session.
    Withdraw(String),
    /// Keep a guest login or a one-use transfer and replace only its delivery.
    Convert,
    /// Another file of the title; `back`: that one won't do, so the old one again.
    Switch { was: Box<Was>, back: bool },
}

impl Then {
    /// A one-use start can need another delivery before its first order.
    fn opening(&self, order: Option<&Order>) -> bool {
        matches!(self, Self::First) || matches!(self, Self::Convert) && order.is_none()
    }
}

#[derive(Clone, Debug)]
struct Was { file: Value, sound: Option<i64>, automatic: bool }

/// A seek can land on the old film before the replacement is ready.
struct PendingSeek { target: u64, sent: u64 }
impl PendingSeek {
    fn reached(&self, now: u64, at: u64) -> bool {
        // Allow one second either side (the smallest move the paused player
        // reports), plus the playback time since the command.
        let elapsed = now.saturating_sub(self.sent);
        at >= self.target.saturating_sub(1000) && at.saturating_sub(self.target) <= elapsed.saturating_add(1000)
    }
}

#[derive(Clone, Copy)]
enum Wake {
    /// An earlier start or stop may release this wait before its deadline.
    Cleanup(u64),
    /// Only the timer may end the server's backoff.
    Retry(u64),
    /// The local ask ID changes on each replay of the same Silo request.
    Response { id: u64, until: u64 },
}
impl Wake {
    fn at(self) -> u64 { match self { Self::Cleanup(at) | Self::Retry(at) | Self::Response { until: at, .. } => at } }
}

/// One thing at a time is asked about the plan.
struct Job {
    ask: Ask,
    /// Keep the origin constraint even if a lost session requires a new start.
    origin_only: bool,
    then: Then,
    until: u64,
    tries: u32,
    wake: Option<Wake>,
    /// Sent as it is until it is answered: Silo knows a request by its names, so nothing is done twice.
    sent: Option<(String, Value, Vec<String>)>,
    asking: Option<u64>,
    /// Not yet begun anew after a no that a new attempt can change.
    fresh: bool,
    attempt: String,
    /// The plan is there; the pages are asked for its words.
    dressing: bool,
}
const MANUAL_LOSS: &str = "Selected subtitle unavailable.";

/// Keep the negotiated track in the player. Only the previous play number
/// crosses the page boundary, never URLs or session-specific track numbers.
pub(super) struct RetryCaption {
    who: Who,
    user: String,
    item: String,
    file: String,
    track: Box<order::CaptionKey>,
}

// Keep only the identity of the failed original across an alternate
// copy's sound relaunch. The new Watch supplies the actual file and mix.
pub(super) struct RetryCopy {
    who: Who,
    user: String,
    item: String,
    alternate: String,
    original: String,
    mix: Value,
}

impl RetryCopy {
    fn resume(self, who: &Who, open: &Value) -> Option<String> {
        (!who.temporary && who.n == self.who.n.checked_add(1)?
            && open["copyFrom"].as_u64() == Some(self.who.n)
            && who.server == self.who.server && who.profile == self.who.profile
            && id(&open["user"]) == self.user && id(&open["item"]) == self.item
            && open["localAudio"] == self.alternate && open["audioMix"] == self.mix
            && open.get("localP81").is_none()).then_some(self.original)
    }
}

impl RetryCaption {
    fn resume(self, who: &Who, open: &Value) -> Option<Pick> {
        if who.temporary || who.n == self.who.n || who.server != self.who.server
            || who.profile != self.who.profile || id(&open["user"]) != self.user
            || id(&open["item"]) != self.item || !(open["localAudio"] == self.file || open["localP81"] == self.file
                || open["convert"] == true && open["choices"]["fileId"] == self.file)
            || open["captionFrom"].as_u64() != Some(self.who.n) { return None }
        Some(Pick::Selected { file:self.file, track:self.track })
    }
}

enum Pick {
    Stored(order::Stored),
    Lost,
    Auto,
    Off,
    /// An initial Watch choice, or the exact session number on a remote start.
    At(i64),
    /// A manual choice made or resolved against an accepted plan.
    Selected { file: String, track: Box<order::CaptionKey> },
}
#[derive(Clone, Copy, PartialEq)]
enum Go { Next(bool), Previous, End }
#[derive(serde::Serialize)]
#[serde(rename_all = "lowercase")]
enum EndCause { Natural, Held, Interrupted, Shuffle }

/// What the player does when the film is over.
enum Player { Stops, Waits, Gone }

enum LocalRetry { Decode(i64), Stereo(i64), BaseLayer }

/// A complete projection that can be inspected without retiring the
/// current film or reinterpreting any of its track numbers.
struct Mount {
    order: Order,
    captions: Vec<order::CaptionKey>,
    pair: Option<order::Pair>,
    notice: Option<&'static str>,
    primary: Option<i64>,
}

struct Target<'a> {
    id: &'a str,
    active: &'a Active,
    dress: &'a Value,
    at_ms: u64,
    subtitle: Option<i64>,
    saved: bool,
}

pub struct Play {
    timing: Option<Ticket>,
    pub who: Who,
    way: Way,
    /// The message this play began with.
    pub open: Value,
    pub watch: Value,
    /// The file that plays.
    pub file: Value,
    pub active: Option<Active>,
    pub(super) control: Control,
    preview: preview::Preview,
    pub order_id: String,
    dismissed_next: bool,
    pub order: Option<Order>,
    /// The track numbers the player reports still belong to this original
    /// while the page prepares the next one.
    ordered_file: String,
    ordered_captions: Vec<order::CaptionKey>,
    // Both IDs address ordered_captions until the next order is sent.
    paired: Option<order::Pair>,
    upper: crate::upper::Preferences,
    retain_upper: bool,
    pub dress: Value,
    pub extras: Value,
    pub started: bool,
    // A successful retry can clear recovery before the final Ended event.
    interrupted: bool,
    // Set only by local branches. A start has one terminal diagnostic.
    start_reason: &'static str,
    audio_fallback: Option<String>,
    pub(super) local_retry_order: Option<String>,
    // Only the automatic sibling of a failed full layer has this fallback.
    base_after_copy: Option<Box<Was>>,
    retry_original: Option<String>,
    // Keep the saved position across a resume or an interrupted seek.
    // The replacement order takes ownership when it shows a picture.
    unplayed_resume: Option<f64>,
    pub state: State,
    at_ms: u64,
    heard: u64,
    pending_seek: Option<PendingSeek>,
    /// Before we know which file opens, a phone seeks on the whole title.
    item_seek: Option<u64>,
    /// The saved whole-item position and the viewer's rewind. Only for split titles.
    resume: Option<(f64, f64)>,
    pub sound: Option<i64>,
    pub(super) explicit_audio: bool,
    /// Once the local encoder fails, no renewal of this play may reopen it.
    stereo_only: bool,
    pub(super) phone_audio: super::phone::PhoneAudio,
    pub subtitle: Option<i64>,
    pick: Pick,
    subtitle_notice: Option<&'static str>,
    job: Option<Job>,
    /// The order goes then, or as soon as the extras are there.
    due: Option<u64>,
    /// An explicit Play overrides a paused sample when the next order goes out.
    pause_request: Option<bool>,
    /// What this title last confirmed, even while a replacement buffers.
    confirmed_pause: Option<bool>,
    /// The film ended or another is wanted, and what follows waits for the extras.
    wish: Option<(Go, String)>,
    ended: bool,
    advancing: bool,
    reported: u64,
    reporting: Option<u64>,
    report_again: bool,
    /// The playback whose delivery node failed: the main server was asked, once.
    node: String,
    /// A reader rejecting the renewed file must reopen the accepted origin once.
    node_renewed: Option<String>,
    failed_meanwhile: Option<(String, Failure)>,
    renewed: Option<u64>,
    restarted: Option<u64>,
    recovery: Option<Recovery>,
    /// The server turned a signed address down: the sign-in goes with it.
    sign_in: bool,
    over: bool,
}

/// The film that is on, and what is left of those before it.
#[derive(Default)]
pub struct Films { pub play: Option<Play>, pub desk: Desk, devices: super::devices::Devices }
/// What the store holds of this.
#[derive(Default)]
pub struct Kept { pub settings: Value, pub left: Option<String> }

impl Films {
    #[cfg(feature = "player")]
    pub(crate) fn shelf_current(&self, n: u64, order: &str) -> bool {
        self.autoplay_current(n, order)
            && self.play.as_ref().is_some_and(|p| matches!(p.state, State::Playing | State::Paused))
    }

    /// The order still owns its settings while the decoder buffers or seeks.
    #[cfg(feature = "player")]
    pub(crate) fn autoplay_current(&self, n: u64, order: &str) -> bool {
        self.play.as_ref().is_some_and(|p| p.who.n == n && !order.is_empty()
            && p.order_id == order && p.order.as_ref().is_some_and(|o| o.id == order)
            && p.started && p.open["room"].is_null() && !p.ended && !p.over && !p.advancing
            && p.wish.is_none() && p.recovery.is_none() && p.failed_meanwhile.is_none())
    }

    #[cfg(feature = "player")]
    pub(crate) fn dismiss_next(&mut self, order: &str) {
        let Some(p) = self.play.as_mut().filter(|p| !order.is_empty() && p.order_id == order
            && p.order.as_ref().is_some_and(|o| o.id == order && o.next.is_some())
            && p.started && !p.ended && !p.over && !p.advancing && !p.in_room()) else { return };
        p.dismissed_next = true;
        if matches!(p.wish, Some((Go::Next(true), _))) { p.wish = None; }
    }

    // The local decoder clock starts at zero on each part. Capture the
    // mounted original and convert once, while this order still owns it.
    #[cfg(feature = "player")]
    pub(crate) fn shelf_origin(&self, n: u64, order: &str, at_ms: u64) -> Option<(String, String, f64)> {
        if !self.shelf_current(n, order) { return None }
        let p = self.play.as_ref()?;
        let file = &p.ordered_file;
        if file.is_empty() || id(&p.file["file_id"]) != *file || p.busy() || p.needs_same_session()
            || p.active.as_ref()?.file() != *file { return None }
        let cut = pick::editions(&p.watch).into_iter().find(|c| c.all.contains(file))?;
        let local = at_ms as f64 / 1000.0;
        let at = match Parts::of(&p.watch, &p.file) {
            Some(parts) => parts.clock(local)?.0,
            None => local,
        };
        Self::return_entry(&p.watch, file, &cut.id, at)?;
        Some((file.clone(), cut.id, at))
    }

    // Only the first part can be an entry point. Prove that the new Watch
    // still routes this exact edition and whole-title offset to the old file.
    #[cfg(feature = "player")]
    pub(crate) fn return_entry(watch: &Value, file: &str, edition: &str, at: f64) -> Option<String> {
        if !at.is_finite() || at < 0.0 || file.is_empty() { return None }
        let cut = pick::editions(watch).into_iter().find(|c| c.id == edition && c.all.iter().any(|f| f == file))?;
        for entry in cut.files {
            let actual = if let Some(parts) = Parts::of(watch, entry) {
                let Some((index, local)) = parts.locate(at) else { continue };
                let Some(copy) = parts.copy(index, entry, local, true) else { continue };
                copy
            } else { entry };
            if id(&actual["file_id"]) == file && actual["unreadable"].as_bool() != Some(true) {
                return Some(id(&entry["file_id"]))
            }
        }
        None
    }

    pub fn recovery(&self, order: &str) -> Option<&Recovery> {
        self.play.as_ref()?.recovery.as_ref().filter(|r| r.order == order)
    }
    pub fn foreground(&mut self, now: u64, visible: bool, free: bool) {
        self.devices.foreground(now, visible, free);
        self.tick(now);
    }
    /// A message from the pages, and the answer to it.
    pub fn tell(&mut self, now: u64, message: &Value, kept: Kept) -> Value {
        self.tell_timed(now, message, kept, None)
    }

    pub(crate) fn tell_timed(&mut self, now: u64, message: &Value, kept: Kept, timing: Option<Ticket>) -> Value {
        self.desk.kept = kept.settings;
        let mut said = Value::Null;
        if message["do"] == "viewer" { self.desk.retry_caption = None; self.desk.retry_copy = None; }
        if message["do"] == "viewer" || text(&message["do"]).starts_with("device") {
            said = self.devices.tell(now, message, &mut self.play, &mut self.desk);
        }
        if message["do"] == "open" { self.open(now, message, kept.left, timing) }
        if message["do"] == "answer" { self.answer(now, message) }
        if let Some(play) = self.play.as_mut().filter(|p| message["n"].is_null() || num(&message["n"]) == Some(p.who.n as f64)) {
            match text(&message["do"]) {
                "captions" => said = play.caption_reply(&mut self.desk, now, message).unwrap_or_default(),
                "watch" => play.watched(&mut self.desk, now, message),
                "extras" => play.more(message),
                #[cfg(feature = "player")]
                "autoplay" if message["order"] == play.order_id && message["n"].as_u64() == Some(play.who.n)
                    && play.open["kind"] == "Episode" && play.open["room"].is_null()
                    && !yes(&play.open["shuffle"]) && play.started && !play.ended && !play.over => {
                    let allowed = play.hold(&self.desk, now).is_none();
                    if let Some(next) = play.order.as_mut().and_then(|o| o.up_next.as_mut()) {
                        // An unconfirmed preference cannot authorise an automatic start.
                        let enabled = message["enabled"] == true;
                        play.extras["plays_on"] = enabled.into();
                        next.auto = enabled && allowed && !play.dismissed_next;
                    }
                }
                "dress" => play.dressed(&mut self.desk, now, message),
                "cast" => if text(&message["order"]) == play.order_id { self.desk.player(Command::Cast { order_id: play.order_id.clone(), people: order::cast(&play.way, &message["people"]), logo: order::title(&play.way, message).logo }) },
                // Another title is opened, or the profile closes. The player waits a moment for the next order.
                "drop" => play.finish(&mut self.desk, now, Player::Waits),
                "retry" if message["n"].as_u64() == Some(play.who.n) && message["order"] == play.order_id =>
                    play.retry(&mut self.desk, &message["generation"]),
                "stop" => play.stop_requested(&mut self.desk, now),
                "roomSample" if play.in_room() => said = play.room_sample(now),
                "roomResult" if play.in_room() => {
                    play.control.room_result(&mut self.desk, now, text(&message["control"]), message["ok"] == true);
                }
                "roomApply" if play.in_room() => said = play.command(&mut self.desk, now, message),
                "snapshot" => said = play.snapshot(&self.desk, now),
                "command" if message["order"].is_null() || message["order"] == play.order_id => {
                    if play.in_room() {
                        // This synchronous phone RPC cannot truthfully confirm a
                        // future group command. Explicitly refuse transport here.
                        said = match text(&message["name"]).trim() {
                            "pause" | "play" | "play_pause" | "seek" | "play_next" | "context_action" =>
                                "Use the Watch Together controls on the TV.".into(),
                            _ => play.command(&mut self.desk, now, message),
                        }
                    } else if !self.devices.press(now, play, message) { said = play.command(&mut self.desk, now, message) }
                }
                _ => {}
            }
        }
        self.tick(now);
        said
    }
    fn open(&mut self, now: u64, message: &Value, left: Option<String>, timing: Option<Ticket>) {
        if let Some(mut last) = self.play.take() { last.finish(&mut self.desk, now, Player::Waits) }
        let desk = &mut self.desk;
        desk.close_at = None;
        desk.app = App { version: text(&message["app"]["version"]).into(), agent: text(&message["app"]["agent"]).into() };
        if !yes(&message["goes_on"]) {
            desk.sleep.at = num(&message["sleep"]).map(|minutes| now + (minutes * 60_000.0) as u64);
            desk.sleep.episode = message["sleep"] == "end";
            desk.sleep.minutes = num(&message["sleep"]).map(|n| n as u16);
        }
        let who = Who {
            n: num(&message["n"]).unwrap_or(0.0) as u64, server: text(&message["server"]).into(),
            profile: id(&message["profile"]), temporary: yes(&message["temporary"]),
        };
        desk.left_behind(&who, left, now);
        desk.server(&who);
        let retain_upper = !who.temporary && !who.profile.trim().is_empty() && !who.server.trim().is_empty()
            && message["user"].as_str().is_some_and(|user| !user.trim().is_empty());
        let mut open = message.clone();
        let retry = desk.retry_caption.take().and_then(|c| c.resume(&who, &open));
        let seed = open.as_object_mut().and_then(|o| o.remove("upperPrefs"));
        let upper = seed.as_ref().filter(|_| retain_upper).map(crate::upper::Preferences::from_seed).unwrap_or_default();
        let mut play = Play {
            upper, retain_upper, base_after_copy: None,
            interrupted: message["recoveryUsed"] == true || message["localAudio"].is_string()
                || message["localP81"].is_string() || message["convert"] == true,
            retry_original: desk.retry_copy.take().and_then(|c| c.resume(&who, &open)),
            stereo_only: message["localAudio"].is_string() && message["stereoOnly"] == true,
            who, way: Way { server: text(&message["server"]).into(), ..Way::default() }, open, watch: Value::Null, file: Value::Null, active: None, control: Control::default(), preview: preview::Preview::default(), order_id: name(), dismissed_next: false, order: None, ordered_file: String::new(), ordered_captions: Vec::new(), paired: None, dress: Value::Null, extras: json!({}),
            timing, started: false, start_reason: "start_cancelled", audio_fallback: None, local_retry_order: None, unplayed_resume: None, state: State::Buffering, at_ms: 0, heard: now, pending_seek: None, item_seek: None, resume: None, sound: None, explicit_audio: false, phone_audio: Default::default(), subtitle: None, pick: Pick::Auto, subtitle_notice: None, job: None, due: None, pause_request: None, confirmed_pause: None, wish: None, ended: false, advancing: false,
            reported: now, reporting: None, report_again: false, node: String::new(), node_renewed: None, failed_meanwhile: None, renewed: None, restarted: None, recovery: None, sign_in: false, over: false,
        };
        // A same-film automatic relaunch can start paused even before the
        // replacement has a picture. Ordinary starts never inherit Pause.
        if message["localAudio"].is_string() || message["localP81"].is_string() || message["convert"] == true {
            if message["retryPaused"] == true { play.pause_request = Some(true); }
            play.unplayed_resume = num(&message["retryBookmark"]).filter(|at| *at >= 0.0);
        }
        if let Some(selected) = retry {
            play.pick = selected;
        } else if message.get("captionFrom").is_some() {
            play.subtitle_notice = Some(MANUAL_LOSS);
        }
        self.devices.opening(now, &mut play, desk);
        play.signed(&message["heads"]);
        // Before Silo has answered: from here on the player's own screen shows the title.
        play.opening(desk);
        self.play = Some(play);
    }
    fn answer(&mut self, now: u64, message: &Value) {
        let ask = num(&message["id"]).unwrap_or(0.0) as u64;
        // The channel may deliver a reply at the deadline before the timer fires.
        if let Some(play) = &mut self.play { play.response_deadline(&mut self.desk, now, Some(ask)) }
        let Some((owner, what)) = self.desk.answered(ask) else {
            self.desk.late_answer(ask, message, now);
            return
        };
        let said = answer(&message["status"], &message["body"], &message["wait"]);
        let desk = &mut self.desk;
        let mut play = self.play.as_mut();
        if let Some(play) = play.as_mut().filter(|p| p.who.n == owner.n) { play.signed(&message["heads"]) }
        // Re-evaluate the gate immediately when an earlier start or its
        // cleanup returns. Even unsent jobs can be waiting on Retry-After.
        if matches!(what, For::Stop | For::Plan { starts: true }) {
            if let Some(job) = play.as_mut().and_then(|p| p.job.as_mut()).filter(|j| matches!(j.wake, Some(Wake::Cleanup(_)))) {
                job.wake = None;
            }
        }
        match what {
            For::Stop => {
                if let Some((session, received)) = desk.stopped(ask, now, &said) {
                    self.devices.stopped(owner.n, &session, received && message["status"] == 200);
                }
            }
            For::Ticket => if let Some(play) = play.filter(|p| p.who.n == owner.n) {
                let status = num(&message["status"]).unwrap_or(0.0) as u16;
                if let Some(why) = play.control.minted(desk, &play.who, now, ask, status, said) { play.leave(desk, now, Some(why)) }
            },
            For::Server => {
                if matches!(&said, Answer::Fine(body) if desk.is(&owner, body)) { return }
                desk.give_up_stops(owner.n);
                if let Some(play) = play.filter(|p| p.who.n == owner.n) { play.told(desk, now, if let Answer::Fine(_) = said { Answer::Fault("no installation".into()) } else { said }) }
            }
            For::Plan { starts } => match (play.filter(|p| p.who.n == owner.n && p.job.as_ref().and_then(|j| j.asking) == Some(ask)), said) {
                (Some(play), said) => play.told(desk, now, said),
                // The viewer or the part changed before the session arrived. We never
                // showed a frame, so an invented zero must not replace the saved place.
                (None, Answer::Plan(plan)) if starts => desk.stop_session(&owner, id(&plan["session_id"]), None, now),
                (None, Answer::Converted(session)) if starts => desk.stop_session(&owner, session, None, now),
                _ => {}
            },
            For::Report { session } => if let Some(play) = play.filter(|p| p.who.n == owner.n && p.reporting == Some(ask)) { play.heard_report(desk, now, session, said) },
        }
    }
    /// A ticket names one session, even across a change of part or profile.
    pub fn socket(&mut self, now: u64, key: u64, news: &crate::socket::News) {
        if let Some(play) = &mut self.play {
            let desk = &mut self.desk;
            if let crate::socket::News::Received(frame) = news {
                play.caption_frame(desk, key, frame);
            }
            let in_room = play.in_room();
            match play.control.heard(desk, now, key, news, in_room) {
                Some(Action::Pause(paused)) => {
                    let name = match paused { Some(true) => "pause", Some(false) => "play", None => "play_pause" };
                    if in_room {
                        play.room_input(desk, &json!({"name": name, "control":play.control.room_id()}));
                    } else {
                        play.command(desk, now, &json!({ "name": name }));
                    }
                }
                Some(Action::Stop(why)) => play.leave(desk, now, Some(&why)),
                Some(Action::Notice(words)) => play.refuse(desk, &words),
                None => {}
            }
        }
        self.tick(now);
    }
    pub fn group_press(&mut self, now: u64, message: &Value) {
        if let Some(play) = self.play.as_mut().filter(|p| p.order_id == message["order"]) {
            if !play.room_input(&mut self.desk, message) && !self.devices.press(now, play, message) {
                play.command(&mut self.desk, now, message);
            }
        }
        self.tick(now);
    }
    /// What the player says.
    pub fn event(&mut self, now: u64, event: &Event) {
        if let Some(play) = &mut self.play { play.event(&mut self.desk, now, event) }
        self.tick(now);
    }
    /// Does what is due. Called after everything, and at `next`.
    pub fn tick(&mut self, now: u64) {
        self.desk.send_stops(now);
        if let Some(play) = &mut self.play {
            play.tick(&mut self.desk, now);
            play.check_stream(&mut self.desk);
            if play.advancing { self.devices.advancing(now, play) }
        }
        if self.play.as_ref().is_some_and(|p| p.over) { self.play = None }
        self.devices.tick(now, self.play.as_mut(), &mut self.desk);
        if self.play.as_ref().is_some_and(|p| p.over) { self.play = None }
        let pending = self.play.as_ref().and_then(|p| p.job.as_ref().map(|j| (p.who.n, j.attempt.as_str())));
        let adopted = self.play.as_ref().and_then(|p| p.active.as_ref().map(|a| (p.who.n, a.attempt.as_str())));
        if self.desk.settle_starts(now, pending, adopted) {
            if let Some(job) = self.play.as_mut().and_then(|p| p.job.as_mut()).filter(|j| matches!(j.wake, Some(Wake::Cleanup(_)))) {
                job.wake = Some(Wake::Cleanup(now));
            }
        }
        self.desk.release_finished();
        if self.desk.close_at.is_some_and(|at| now >= at) { self.desk.close_at = None; self.desk.player(Command::Stop) }
    }
    /// When something is due by itself.
    pub fn next(&self) -> Option<u64> {
        let play = self.play.as_ref();
        let job = play.and_then(|p| p.job.as_ref());
        let report = play.filter(|p| p.active.is_some() && p.recovery.is_none()).map(|p| p.reported + if p.reporting.is_some() { REPORT_STUCK } else { REPORT_EVERY });
        [self.desk.close_at, self.desk.next_stop(), self.devices.next(), play.and_then(|p| p.control.next()), job.and_then(|j| j.wake).map(Wake::at), play.and_then(|p| p.due), report, play.filter(|p| !p.ended).and(self.desk.sleep.at)].into_iter().flatten().min()
    }
}

impl Play {
    fn signed(&mut self, heads: &Value) {
        if let Some(heads) = heads.as_object() { self.way.heads = heads.iter().filter_map(|(k, v)| Some((k.clone(), Secret(v.as_str()?.into())))).collect() }
    }
    /// Where the film is by now: the player's last word is up to 5 s old.
    pub fn place(&self, now: u64) -> u64 {
        if self.recovery.is_some() || !self.started || self.state != State::Playing { return self.at_ms }
        let at = self.at_ms.saturating_add(now.saturating_sub(self.heard).min(BETWEEN_REPORTS));
        self.order.as_ref().and_then(|o| o.duration_ms).map_or(at, |end| at.min(end)).max(self.at_ms)
    }
    fn bookmark(&self) -> f64 { self.unplayed_resume.unwrap_or(self.at_ms as f64 / 1000.0) }
    fn move_to(&mut self, at: u64, now: u64) { (self.at_ms, self.heard) = (at, now) }

    fn auto_mix(&self) -> bool {
        !self.explicit_audio && !self.converting() && !self.in_room()
            && !self.open["remote"].is_object() && self.open.get("localAudio").is_none()
            && self.open.get("localP81").is_none() && Parts::of(&self.watch, &self.file).is_none()
    }

    fn pinned(&self) -> bool { yes(&self.open["choices"]["pinsVersion"]) }

    // A guest has a temporary login. A moved film has a one-use attempt.
    // Both must keep the original play, including its captions and controls.
    fn needs_same_session(&self) -> bool {
        self.who.temporary || self.open["remote"].is_object()
    }

    // A room owns its shared version. A split title uses a file-relative
    // clock here, whereas a new page launch would use the whole title.
    fn local_only(&self) -> bool {
        self.in_room() || Parts::of(&self.watch, &self.file).is_some()
    }

    fn mounted_original(&self) -> bool {
        let file = id(&self.file["file_id"]);
        !self.busy() && !self.ended && !self.advancing
            && !file.is_empty() && self.ordered_file == file
            && self.order.as_ref().is_some_and(|o| o.delivery == spool_handoff::Delivery::File)
            && self.active.as_ref().is_some_and(|a| a.file() == file && a.plan["delivery"] == "original_http")
    }

    fn pin_current_file(&mut self) {
        self.open["choices"]["fileId"] = id(&self.file["file_id"]).into();
        self.open["choices"]["pinsVersion"] = true.into();
    }

    fn bind_local(&mut self, route: LocalRetry) {
        let file = id(&self.file["file_id"]);
        // Keep automatic selection for the next part of this cut.
        if !self.local_only() { self.pin_current_file(); }
        match route {
            LocalRetry::Decode(at) | LocalRetry::Stereo(at) => {
                self.sound = Some(at);
                self.explicit_audio = true;
                self.stereo_only = matches!(route, LocalRetry::Stereo(_));
                self.open["localAudio"] = file.into();
            }
            LocalRetry::BaseLayer => self.open["localP81"] = file.into(),
        }
    }

    fn retry_in_place(&mut self, desk: &mut Desk, now: u64, route: LocalRetry) -> bool {
        let exhausted = match route {
            LocalRetry::Stereo(_) => self.stereo_only,
            LocalRetry::Decode(_) => self.open.get("localAudio").is_some(),
            LocalRetry::BaseLayer => self.open["recoveryUsed"] == true,
        };
        if exhausted || !self.mounted_original() { return false }
        if matches!(route, LocalRetry::BaseLayer) && self.started && !self.local_only() {
            self.open["recoveryUsed"] = true.into();
        }
        self.bind_local(route);
        // send_order keeps the same server session and uses a fresh player
        // ID, so late progress or Back from the failed order cannot commit.
        self.send_order(desk, now);
        if self.in_room() { self.local_retry_order = Some(self.order_id.clone()); }
        true
    }

    pub fn seek(&mut self, desk: &mut Desk, now: u64, to_ms: u64) -> Result<(), &'static str> {
        if self.watch.is_null() || self.resume.is_some() {
            self.item_seek = Some(to_ms);
            return Ok(());
        }
        let to_ms = if let Some(parts) = Parts::of(&self.watch, &self.file) {
            let (index, local) = parts.locate(to_ms as f64 / 1000.0).ok_or(parts::MISSING)?;
            if index != parts.index {
                let file = parts.copy(index, &self.file, local, self.pinned()).ok_or(parts::MISSING)?.clone();
                self.change_part(desk, now, file, local);
                return Ok(());
            }
            (local * 1000.0).round() as u64
        } else { to_ms };
        // Play replaces even the seeks queued by the player before its first picture.
        if self.busy() || !self.started { self.pending_seek = Some(PendingSeek { target: to_ms, sent: now }) }
        if self.order.is_some() { desk.player(Command::Seek { to_ms }) }
        Ok(())
    }
    pub fn seconds(&self, now: u64) -> f64 { self.place(now) as f64 / 1000.0 }
    /// Silo is being asked, or the player waits for its order.
    pub fn busy(&self) -> bool { self.job.is_some() || self.due.is_some() }
    pub(super) fn wants_pause(&self) -> bool {
        self.pause_request.unwrap_or(self.state == State::Paused)
    }
    pub(super) fn sampled_pause(&self) -> bool {
        // Only a new handoff has to rely on the requested initial state.
        self.confirmed_pause.unwrap_or_else(|| self.wants_pause())
    }
    pub(super) fn pause(&mut self, desk: &mut Desk, paused: bool) {
        // A command sent to the outgoing player also applies to its replacement.
        if !self.started || self.busy() { self.pause_request = Some(paused) }
        desk.player(if paused { Command::Pause } else { Command::Resume });
    }
    pub fn finished(&self) -> bool { self.over }
    pub fn unsettled(&self) -> bool { self.busy() || self.pending_seek.is_some() || self.item_seek.is_some() || self.state == State::Buffering }
    pub fn last_sample(&self) -> u64 { self.heard }
    pub fn end_here(&mut self, desk: &mut Desk, now: u64) {
        self.move_to(self.place(now), now);
        self.leave(desk, now, None)
    }
    pub fn switching(&self) -> bool { matches!(self.job, Some(Job { then: Then::Switch { .. }, .. })) }

    // ---- The start

    fn opening(&self, desk: &mut Desk) {
        desk.player(Command::Opening {
            order_id: self.order_id.clone(), title: order::title(&self.way, &self.open["title"]), loading: list(&self.open["loading"]).iter().map(|w| text(w).into()).collect(),
            wash: self.open["wash"].as_str().map(Into::into), reduce_motion: yes(&self.open["reduce_motion"]),
        });
    }

    /// The title's files and where it was left. Null: it can't be read.
    fn watched(&mut self, desk: &mut Desk, now: u64, message: &Value) {
        if !self.watch.is_null() { return }
        self.start_reason = "start_watch";
        if yes(&message["audioUnavailable"]) {
            self.start_reason = "start_audio_missing";
            return self.leave(desk, now, Some(super::phone::NO_MIX))
        }
        if self.open.get("localP81").is_none() && self.open.get("localAudio").is_none() && !self.converting() { p7::rearm() }
        let watch = &message["watch"];
        let mut choices = self.open["choices"].clone();
        let pick = picture::decision(&self.open, watch, &mut choices);
        if let (Some(ticket), Some((file, reason))) = (self.timing, pick) {
            ticket.mark(picture::selection_step(&self.open, watch, file, reason));
        }
        let file = pick.map(|(file, _)| file).cloned().unwrap_or_default();
        if let Some(at) = message["savedAudio"].as_i64().filter(|_| choices["audioIndex"].is_null()) {
            if message.get("savedAudioFile").is_some_and(|key| id(key).is_empty() || id(key) != id(&file["file_id"])) {
                return self.leave(desk, now, Some(super::phone::NO_MIX))
            }
            choices["audioIndex"] = at.into();
        }
        let only_sound = picture::codec(&file).is_empty() && !list(&file["audio_tracks"]).is_empty();
        if file.is_null() || only_sound { return self.cannot(desk, now) }
        if let Some(retry) = self.open.get("localAudio") {
            if self.converting() || !self.pinned()
                || self.in_room() || self.who.temporary || self.open["remote"].is_object()
                || Parts::of(watch, &file).is_some() || id(&file["file_id"]).is_empty()
                || retry.as_str() != Some(id(&file["file_id"]).as_str()) {
                return self.cannot(desk, now)
            }
            if self.open["audioMix"].is_null() || self.open["audioMix"] != p7::mix(&file, choices["audioIndex"].as_i64()) {
                return self.leave(desk, now, Some(super::phone::NO_MIX))
            }
            self.base_after_copy = self.retry_original.take().and_then(|original| {
                let cut = pick::editions(watch).into_iter().find(|c| c.files.contains(&&file))?;
                let source = cut.files.into_iter().find(|f| id(&f["file_id"]) == original)?;
                if !p7::known(source, &Value::Null) || !p7::plausible(source)
                    || Parts::of(watch, source).is_some() { return None }
                let at = pick::exact_sound(&file, source, choices["audioIndex"].as_i64()?)?;
                Some(Box::new(Was { file:source.clone(), sound:Some(at), automatic:true }))
            });
        }
        if self.open.get("localP81").is_some() && (self.needs_same_session() || Parts::of(watch, &file).is_some() || self.converting() || !self.pinned()
            || self.open["localP81"].as_str() != Some(id(&file["file_id"]).as_str())) {
            return self.cannot(desk, now)
        }
        if self.open.get("localP81").is_some() && self.open["p81Mix"] != p7::mix(&file, choices["audioIndex"].as_i64()) {
            return self.leave(desk, now, Some(super::phone::NO_MIX))
        }
        if let Some(identity) = self.open.get("conversionMix") {
            if !self.converting() || !identity.is_array() || id(&choices["fileId"]) != id(&file["file_id"])
                || identity != &p7::mix(&file, choices["audioIndex"].as_i64()) {
                return self.leave(desk, now, Some(super::phone::NO_MIX))
            }
        }
        if self.converting() && (!transcode::allowed(&file, &desk.kept) || !self.pinned()
            || self.who.temporary || self.open["remote"].is_object() || Parts::of(watch, &file).is_some()) {
            return self.cannot(desk, now)
        }
        // The override applies only after selection, never to the ranking.
        picture::try_fel(&mut self.open, &file);
        (self.watch, self.file) = (watch.clone(), file);
        // A server move carries a precise sample for one file. It is not a
        // resume, and falling back to another copy can put it on a different clock.
        let remote = &self.open["remote"];
        if remote.is_object() {
            if self.who.temporary || id(&self.file["file_id"]) != id(&choices["fileId"])
                || Parts::of(watch, &self.file).is_some() || text(&remote["attempt"]).is_empty()
                || num(&self.open["start"]).is_none_or(|n| n < 0.0)
                || num(&choices["audioIndex"]).is_some_and(|at| sound(&self.file, at as i64).is_none()) {
                return self.cannot(desk, now)
            }
            if yes(&remote["paused"]) { self.pause_request.get_or_insert(true); }
        }
        // From an asked-for place, else the saved one, a little before it: nobody remembers the last seconds.
        let from = num(&self.open["start"]).or_else(|| num(&watch["user_data"]["position_seconds"])).unwrap_or(0.0);
        let retry = self.open.get("localAudio").is_some() || self.open.get("localP81").is_some();
        // A shelf return carries the confirmed position on the pinned original.
        let returning = yes(&self.open["returnToTitle"]) && yes(&self.open["explicit"]);
        let back = if returning || remote.is_object() || self.converting() || retry { 0.0 } else {
            num(&desk.kept["player.resume_rewind_seconds"]).filter(|s| *s >= 0.0).map_or(7.0, |s| s.min(60.0))
        };
        if !choices["audioIndex"].is_null() {
            self.start_reason = "start_audio_missing";
            let at = choices["audioIndex"].as_f64().filter(|n| n.fract() == 0.0).map(|n| n as i64);
            if at.and_then(|n| pick::audio_row(&self.file, n)).is_none()
                || !id(&choices["fileId"]).is_empty() && id(&choices["fileId"]) != id(&self.file["file_id"]) {
                return self.leave(desk, now, Some(super::phone::NO_MIX))
            }
            self.sound = at;
            self.explicit_audio = true;
        } else if self.auto_mix() {
            // Original files retain their complete inventory. Ask for the
            // chosen index even if a legacy plan echoes a different default.
            self.sound = pick::request_mix(&self.file);
            if let Some(words) = message["audioFallback"].as_str() {
                if let Some(ticket) = self.timing { ticket.mark(Step::Fallback(Reason::AudioFallback)); }
                desk.log("audio_preference_fallback");
                self.audio_fallback = Some(words.into());
                if id(&message["fallbackFile"]) == id(&self.file["file_id"]) {
                    if let Some((at, language)) = message["fallbackAudio"].as_i64().and_then(|at| {
                        let (_, track) = pick::audio_row(&self.file, at)?;
                        Some((at, track["language"].clone()))
                    }) {
                        // Later main-track checks must use the same language as the start.
                        self.file["effective_audio_language"] = language;
                        self.file["effective_audio_track_index"] = at.into();
                        self.sound = Some(at);
                    }
                }
            }
        }
        // A retry can already have a negotiated identity. Rebind it to the
        // refreshed inventory in dressed, never to the old Watch number.
        if !matches!(self.pick, Pick::Selected { .. }) {
            let index = num(&choices["subtitleIndex"]);
            self.pick = if yes(&choices["subtitleOff"]) || index.is_some_and(|n| n < 0.0) {
                Pick::Off
            } else if let Some(pick) = choices.get("storedSubtitle").filter(|_| !remote.is_object() && !self.who.temporary) {
                order::Stored::parse(pick).map_or(Pick::Lost, Pick::Stored)
            } else {
                index.map_or(Pick::Auto, |n| Pick::At(n as i64))
            };
        }
        if Parts::of(watch, &self.file).is_some() {
            if from > 0.0 && !yes(&self.open["explicit"]) {
                self.resume = Some((from, back));
            } else if !self.start_at(now, from, 0.0) {
                return self.leave(desk, now, Some(parts::MISSING));
            }
        } else {
            if !remote.is_object() && !self.in_room() && self.unplayed_resume.is_none() {
                // Start Over and accepted compatibility offers have a new
                // target but still refer to the same item's saved progress.
                self.unplayed_resume = num(&watch["user_data"]["position_seconds"])
                    .filter(|&saved| saved >= 0.0)
                    .or_else(|| (from > 0.0 && !yes(&self.open["explicit"])
                        && !self.converting() && !retry).then_some(from));
            }
            self.move_to(((from - back).max(0.0) * 1000.0).round() as u64, now);
        }
        // Preserve the main mix if the only local option needs a downmix.
        // Reuse the conversion identity checks, including duplicate/role guards.
        if self.auto_mix() && self.open["video"]["localDownmix"] == true {
            let at = if !pick::main_available(&self.file) {
                pick::consent_mix(&self.file).ok().flatten()
            } else if self.open["video"]["localSurround"] == true {
                pick::surround_main(&self.file)
            } else { None };
            if let Some(at) = at {
                if sound(&self.file,at).is_some_and(pick::downmix) {
                    self.sound = Some(at);
                    self.explicit_audio = true;
                }
            }
        }
        if !self.converting() && (order::needs_another(&self.open, &self.file)
            || picture::needs_delivery_change(&self.open, &self.file)
            || self.auto_mix() && !pick::main_available(&self.file)) {
            return self.offer(desk, now, true)
        }
        self.start_reason = "start_cancelled";
        self.begin(Ask::Start, Then::First, now);
    }

    // An explicit position, or a server which cannot resolve a saved part.
    fn start_at(&mut self, now: u64, position: f64, rewind: f64) -> bool {
        let Some(parts) = Parts::of(&self.watch, &self.file) else { return false };
        let Some((index, at)) = (if position <= 0.0 { Some((1, 0.0)) } else { parts.locate(position) }) else { return false };
        let Some(file) = parts.copy(index, &self.file, at, self.pinned()) else { return false };
        if file["file_id"] != self.file["file_id"] && !self.use_part(file.clone()) { return false }
        self.move_to(((at - rewind).max(0.0) * 1000.0).round() as u64, now);
        true
    }
    fn use_part(&mut self, file: Value) -> bool {
        let matched = pick::same_sound(&self.file, &file, self.sound);
        if self.sound.is_some() && matched.is_none() { return false }
        self.paired = None;
        self.sound = matched;
        if let Pick::At(at) = self.pick {
            self.pick = match pick::same_subtitle(&self.file, &file, Some(at)) {
                Some(index) => Pick::At(index),
                None => {
                    self.subtitle_notice = Some(MANUAL_LOSS);
                    Pick::Off
                }
            };
        }
        // The layer belongs to the old file. Keep the existing sound step
        // for the matched track without trying a refused route again.
        if let Some(fields) = self.open.as_object_mut() {
            fields.remove("localP81");
            if let Some(audio) = fields.get_mut("localAudio") { *audio = id(&file["file_id"]).into(); }
        }
        self.file = file;
        true
    }
    fn change_part(&mut self, desk: &mut Desk, now: u64, file: Value, local: f64) {
        if order::needs_another(&self.open, &file) { return self.cannot(desk, now) }
        self.control.close(desk);
        if let Some(mut active) = self.active.take() { desk.stop(&self.who, &mut active, self.bookmark(), now) }
        self.clear_recovery(desk);
        if !self.use_part(file) { return self.leave(desk, now, Some(super::phone::NO_MIX)) }
        self.move_to((local * 1000.0).round() as u64, now);
        if self.state == State::Paused { self.pause_request.get_or_insert(true); }
        (self.state, self.started, self.ended) = (State::Buffering, false, false);
        (self.wish, self.due, self.order, self.order_id) = (None, None, None, name());
        (self.pending_seek, self.item_seek, self.resume) = (None, None, None);
        (self.reporting, self.report_again, self.reported) = (None, false, now);
        (self.failed_meanwhile, self.renewed, self.restarted, self.sign_in) = (None, None, None, false);
        self.opening(desk);
        self.begin(Ask::Start, Then::First, now);
    }
    fn begin(&mut self, ask: Ask, then: Then, now: u64) {
        self.node_renewed = None;
        let until = now + if let Then::First = then { START_TRIES } else { PATIENCE };
        let fixed = matches!(then, Then::First) && self.open["remote"].is_object();
        let attempt = if fixed { text(&self.open["remote"]["attempt"]).to_owned() } else { format!("webos:{}", name()) };
        let origin_only = matches!(ask, Ask::Replan(Some(_)))
            || self.active.as_ref().is_some_and(|a| a.attempt == self.node);
        self.job = Some(Job { ask, origin_only, then, until, tries: 0, wake: None, sent: None, asking: None, fresh: !fixed, attempt, dressing: false });
    }
    /// Settings, markers and neighbours, as they come; `all`: that was the last.
    fn more(&mut self, message: &Value) {
        if let (Some(all), Some(more)) = (self.extras.as_object_mut(), message["extras"].as_object()) { all.extend(more.clone()) }
    }
    fn all(&self) -> bool { yes(&self.extras["all"]) }

    fn tick(&mut self, desk: &mut Desk, now: u64) {
        if self.over { return }
        if self.control.expired(now) { return self.leave(desk, now, Some(control::WITHDRAWN)) }
        if desk.sleep.at.is_some_and(|at| now >= at) && !self.ended {
            desk.sleep = Default::default();
            desk.log("the sleep timer");
            return self.leave(desk, now, Some(ASLEEP));
        }
        self.work(desk, now);
        if self.all() { if let Some((go, order)) = self.wish.take() { if go == Go::End || order == self.order_id { self.go(desk, now, go) } } }
        if self.over { return }
        if self.due.is_some_and(|at| now >= at || self.all()) { self.send_order(desk, now) }
        if self.over { return }
        self.control.mint(desk, &self.who, now);
        if !self.busy() {
            if let Some(active) = &self.active {
                let current = id(&active.plan["plan_id"]);
                if let Some((reason, until)) = self.control.withdrawn(desk, &current) {
                    if id(&active.plan["plan_attempt_key"]).is_empty() { return self.leave(desk, now, Some(control::WITHDRAWN)) }
                    self.begin(Ask::Replan(None), Then::Withdraw(reason), now);
                    if let Some(job) = &mut self.job { job.until = until }
                    self.work(desk, now);
                }
            }
        }
        self.report(desk, now, false);
    }

    // ---- What Silo is asked

    fn response_deadline(&mut self, desk: &mut Desk, now: u64, answer: Option<u64>) {
        let Some(job) = &mut self.job else { return };
        let Some(Wake::Response { id, until }) = job.wake else { return };
        if now < until {
            if answer == Some(id) { job.wake = None }
            return
        }
        job.wake = None;
        desk.retire_request(id, &job.attempt);
        self.told(desk, now, Answer::Away(None));
    }

    fn work(&mut self, desk: &mut Desk, now: u64) {
        self.response_deadline(desk, now, None);
        if self.over { return }
        let Some(job) = &mut self.job else { return };
        if self.recovery.as_ref().is_some_and(|r| r.state == "exhausted") { return }
        if job.asking.is_some() || job.dressing || job.wake.is_some_and(|wake| now < wake.at()) { return }
        job.wake = None;
        let Some(server) = desk.server(&self.who) else {
            if self.recovery.is_some() {
                job.wake = desk.asking_server(&self.who).map(|id| Wake::Response { id, until: now + RESPONSE_MS });
            }
            return
        };
        if job.sent.is_none() && !server.has(parts::FEATURE) {
            if let Some((position, back)) = self.resume.take() {
                if !self.start_at(now, position, back) { return self.leave(desk, now, Some(parts::MISSING)) }
            }
        }
        let (at, sound) = (self.seconds(now), self.sound);
        let Some(job) = &mut self.job else { return };
        if job.sent.is_none() {
            let starts = matches!(job.ask, Ask::Start);
            if starts && desk.starting(&self.who.server) {
                // Leave Back responsive. If the earlier POST never answers,
                // fail the new launch within its normal startup budget.
                if now >= job.until { return self.leave(desk, now, Some(SWITCHING)) }
                job.wake = Some(Wake::Cleanup(job.until));
                return
            }
            if let Some(until) = desk.stopping(now).filter(|_| starts) { job.wake = Some(Wake::Cleanup(until)); return }
            let mut sent = match (&job.ask, &self.active) {
                (Ask::Replan(node), Some(active)) => {
                    let request = format!("replan:{}", name());
                    let (body, tried) = match &job.then {
                        Then::Withdraw(reason) => active.failed_route(&server, &desk.app, &request, &self.file, sound, at,
                            (reason, "The server invalidated this plan.")),
                        Then::Convert if self.open["h264Only"] == true =>
                            active.failed_route(&server, &desk.app, &request, &self.file, sound, at,
                                ("container_unsupported", "The segmented player requires MPEG-TS.")),
                        Then::Convert => active.failed_route(&server, &desk.app, &request, &self.file, sound, at,
                            ("direct_play_failed", "The player could not play the original file.")),
                        Then::Again if self.recovery.is_some() && node.is_none() =>
                            active.reconnect(&server, &desk.app, &request, &self.file, sound, at),
                        _ => active.replan(&server, &desk.app, &request, &self.file, sound, at, *node),
                    };
                    (format!("/playback/{}/replan", super::encoded(&active.session())), body, tried)
                }
                _ => {
                    let mut body = plan::start(&server, &desk.app, &self.who.profile, &job.attempt, &self.file, sound, at);
                    if self.resume.is_some() { body.as_object_mut().expect("start").remove("start_position"); }
                    let fixed = (yes(&self.open["choices"]["pinsVersion"]) || matches!(job.then, Then::Switch { .. })
                        || matches!(job.then, Then::First) && sound.is_some()) && server.has("fixed_media_file_v1");
                    if self.open["video"]["detected"] == true || p7::known(&self.file, &Value::Null) || self.open.get("localP81").is_some()
                        || job.origin_only || self.recovery.is_some() || fixed || matches!(job.then, Then::First) && self.open["remote"].is_object() {
                        body["allow_alternate_versions"] = false.into();
                    }
                    ("/playback/start".into(), body, Vec::new())
                }
            };
            if yes(&self.open["convert"]) {
                transcode::request(&mut sent.1, num(&self.open["cap"]).unwrap_or(2160.0) as u32, &self.open);
            } else {
                picture::capabilities(&self.open, &self.file, &mut sent.1);
            }
            p7::limit_request(&mut sent.1, self.open.get("localP81").is_some());
            job.sent = Some(sent);
        }
        let (path, body, _) = job.sent.as_ref().expect("made above");
        let id = desk.ask(&self.who, For::Plan { starts: matches!(job.ask, Ask::Start) }, "POST", path.clone(), Some(body));
        job.asking = Some(id);
        if self.recovery.is_some() || matches!(job.then, Then::NodeLost) { job.wake = Some(Wake::Response { id, until: now + RESPONSE_MS }) }
    }
    /// The answer to that, or no answer about the server itself.
    fn told(&mut self, desk: &mut Desk, now: u64, said: Answer) {
        let Some(job) = &mut self.job else { return };
        if job.dressing || self.recovery.as_ref().is_some_and(|r| r.state == "exhausted") { return }
        if self.control.expired(now) { return self.leave(desk, now, Some(control::WITHDRAWN)) }
        job.asking = None;
        let starts = matches!(job.ask, Ask::Start);
        // As with HLS, a refused delivery can name a separate session.
        // Leave the active session to its normal final position report.
        if let Answer::Converted(session) = &said {
            if starts || self.active.as_ref().is_some_and(|a| a.session() != session.as_str()) {
                desk.stop_session(&self.who, session.clone(), None, now);
            }
        }
        match said {
            Answer::Plan(plan) if matches!(job.then, Then::Saved) => return self.saved_plan(desk, now, plan),
            Answer::Plan(plan) => return self.adopt(desk, now, plan),
            Answer::Ended(words) => return self.leave(desk, now, Some(words)),
            _ if matches!(job.then, Then::Saved) => return self.saved_unavailable(desk, now),
            Answer::Away(wait) if matches!(job.then, Then::NodeLost) && self.recovery.is_none() => {
                if !self.started { return self.leave(desk, now, Some(LOST)) }
                self.reconnect(desk, now);
                return self.backoff(desk, now, wait)
            }
            Answer::Away(wait) if self.recovery.is_some() => return self.backoff(desk, now, wait),
            Answer::Moved if starts && self.recovery.is_some() => {
                desk.forget(&self.who);
                job.sent = None;
                job.attempt = format!("webos:{}", name());
                return self.backoff(desk, now, None);
            }
            Answer::Away(wait) if now < job.until => {
                job.tries += 1;
                job.wake = Some(Wake::Retry(now + wait.unwrap_or(500 << job.tries.min(5)).min(15_000)));
                return;
            }
            Answer::Gone if matches!(job.then, Then::NodeLost) && !starts && self.started && self.recovery.is_none() => {
                self.reconnect(desk, now);
                return self.anew(desk, now)
            }
            _ if matches!(job.then, Then::NodeLost) && self.recovery.is_none() => return self.no_plan(desk, now, said),
            _ if matches!(job.then, Then::Withdraw(_) | Then::Convert) => return self.no_plan(desk, now, said),
            Answer::Moved => { desk.forget(&self.who); if job.fresh { return self.anew(desk, now) } }
            // This session can't go on, though a new one can.
            Answer::Gone | Answer::Conflict | Answer::No { again: true, .. } if !starts => return self.anew(desk, now),
            Answer::No { again: true, .. } if job.fresh => return self.anew(desk, now),
            _ => {}
        }
        self.no_plan(desk, now, said)
    }
    /// The same as a new attempt, in a session of its own.
    fn anew(&mut self, desk: &mut Desk, now: u64) {
        let (at, Some(job)) = (self.bookmark(), &mut self.job) else { return };
        self.control.close(desk);
        (self.reporting, self.report_again) = (None, false);
        if let Some(mut active) = self.active.take() { desk.log("the session can't go on; starting another"); desk.stop(&self.who, &mut active, at, now) }
        (job.ask, job.sent, job.fresh, job.attempt) = (Ask::Start, None, false, format!("webos:{}", name()));
    }
    /// A rejected switch can still use the film on screen. Release the
    /// rejected session before asking for the previous original again.
    fn reject_file(&mut self, desk: &mut Desk, now: u64, plan: &Value) {
        self.start_reason = "start_reject_file";
        let session = id(&plan["session_id"]);
        if self.active.as_ref().is_none_or(|a| a.session() != session) {
            desk.stop_session(&self.who, session, None, now);
        }
        if matches!(self.job.as_ref().map(|j| &j.then), Some(Then::Switch { back: false, .. })) {
            self.no_plan(desk, now, Answer::No { reason: "unsupported replacement".into(), again: false });
        } else {
            self.cannot(desk, now);
        }
    }
    fn adopt(&mut self, desk: &mut Desk, now: u64, mut plan: Value) {
        let mut retry_avc = false;
        let first = self.job.as_ref().is_some_and(|j| j.then.opening(self.order.as_ref()));
        if self.converting() {
            // The converted feed carries a single mix. The player cannot
            // correct an absent or conflicting server selection afterwards.
            let selected = &plan["selected_tracks"]["audio"];
            let wrong_mix = self.sound.is_some_and(|at| selected["index"].as_i64() != Some(at)
                || !selected["id"].is_null() && text(&selected["id"]) != format!("file:{}:audio:{at}",id(&self.file["file_id"])));
            // Silo encodes HEVC as fragmented MP4. A guest or transfer
            // must keep its session even if no picture has played yet.
            if !wrong_mix && plan["delivery"] == "server_transcode_hls"
                && plan["effective_recipe"]["video_codec"] == "hevc"
                && self.open["video"]["hevc"] == true && self.open["h264Only"] != true
                && id(&plan["effective_media_file_id"]) == id(&self.file["file_id"]) {
                if self.active.is_none() && first && !self.needs_same_session() {
                    desk.stop_session(&self.who,id(&plan["session_id"]),None,now);
                    self.open["h264Only"] = true.into();
                    return self.begin(Ask::Start,Then::First,now)
                }
                retry_avc = self.needs_same_session()
                    && (first && self.active.is_none() || self.job.as_ref().is_some_and(|j| matches!(j.then, Then::Convert)))
                    && ["session_id", "plan_id", "plan_attempt_key"].iter().all(|key| !id(&plan[*key]).is_empty());
            }
            if wrong_mix || !transcode::allowed(&self.file, &desk.kept)
                || !retry_avc && !transcode::accepts_for(&plan, &self.file, num(&self.open["cap"]).unwrap_or(2160.0) as u32, &self.open)
                || !transcode::valid_url(&order::media(&self.way, &plan, false).url.0) {
                return self.reject_file(desk, now, &plan)
            }
        } else if transcode::hls(&plan) {
            // An unsolicited conversion is a refusal, including on renewal.
            // Keep the original in control and retire any separate session.
            let session = id(&plan["session_id"]);
            if self.active.as_ref().is_none_or(|a| a.session() != session) {
                desk.stop_session(&self.who, session.clone(), None, now);
            }
            return self.no_plan(desk, now, Answer::Converted(session))
        }
        let asked = id(&self.file["file_id"]);
        let effective = id(&plan["effective_media_file_id"]);
        let parts = Parts::of(&self.watch, &self.file);
        let origin_only = self.job.as_ref().is_some_and(|j| j.origin_only);
        if origin_only && !order::select_origin(&self.way, &mut plan) {
            return self.reject_file(desk, now, &plan);
        }
        // An outage is not consent to switch editions, even on a legacy server.
        if (origin_only || self.recovery.is_some()) && (effective != asked || text(&plan["stream"]["url"]).is_empty()
            || self.active.as_ref().is_some_and(|a| a.session() != id(&plan["session_id"]))) {
            return self.reject_file(desk, now, &plan);
        }
        let first_pick = self.sound.is_some() && first;
        if (self.pinned() || first_pick) && effective != asked {
            // A whole-title resume can resolve to a different disc in this cut.
            // A different copy of the same disc is still a substitution.
            let fixed = self.job.as_ref().and_then(|job| job.sent.as_ref())
                .is_some_and(|(_, body, _)| body["allow_alternate_versions"] == false);
            let next_part = self.resume.is_some() && parts.as_ref().is_some_and(|p|
                p.resumes_version(&self.file, &effective, fixed));
            if !next_part { return self.reject_file(desk, now, &plan) }
        }
        if self.open["remote"].is_object() && first {
            let sound = num(&plan["selected_tracks"]["audio"]["index"]).map(|n| n as i64);
            let missing_text = if let Pick::At(at) = self.pick {
                order::page_caption(&plan, &self.file, at).is_none()
            } else { false };
            if effective != asked || missing_text || self.sound.is_some() && self.sound != sound {
                desk.stop_session(&self.who, id(&plan["session_id"]), None, now);
                return self.cannot(desk, now)
            }
        }
        // A start or retry can choose a different original. Check it before
        // adopting the session, refreshing a URL or asking the pages to dress it.
        let selected = list(&self.watch["versions"]).iter().find(|f| id(&f["file_id"]) == effective);
        let protected = self.p7() || p7::source7(&self.file, &plan["source"])
            || selected.is_some_and(|f| p7::known(f, &Value::Null));
        if protected && (asked.is_empty() || effective != asked || retry_avc) {
            return self.reject_file(desk, now, &plan)
        }
        let changed = !effective.is_empty() && effective != asked;
        // An original carries every stream. A stale plan's default must
        // never replace the local selection on the new player order.
        let mut wanted = if changed {
            selected.and_then(|f| pick::same_sound(&self.file, f, self.sound))
        } else if self.sound.is_none() && self.auto_mix() && first {
            pick::auto_sounds(&self.file).first().copied()
        } else { self.sound };
        if self.sound.is_some() && wanted.is_none() {
            return self.reject_file(desk, now, &plan)
        }
        // A server echo is never a way to resolve a duplicate or invalid
        // stream ID. Refuse an ambiguous original before adopting it.
        if wanted.is_none() && self.auto_mix() {
            let playing = selected.unwrap_or(&self.file);
            let audio = list(&playing["audio_tracks"]);
            if !audio.is_empty() {
                let echo = &plan["selected_tracks"]["audio"]["index"];
                let at = if echo.is_null() { Some(super::index(&audio[0],0)) } else { echo.as_i64() };
                let confirmed = at.and_then(|id| pick::confirmed_sounds(playing, id).first().copied());
                if confirmed.is_none() { return self.reject_file(desk, now, &plan) }
                if audio.len() > 1 && first {
                    wanted = confirmed;
                }
            }
        }
        // Switching asks for an exact copy, including when restoring the old
        // one. A new copy without a Watch entry has no usable track map.
        if (self.order.is_some() && effective.is_empty())
            || changed && (self.switching() || self.open["video"]["detected"] == true && parts.is_none()
                || (selected.is_none() && parts.is_none()))
            || !self.converting() && (selected.is_some_and(|f| order::needs_another(&self.open, f)
                || picture::needs_delivery_change(&self.open, f))
            || order::needs_another_source(&self.open, selected.unwrap_or(&self.file), &plan["source"])) {
            return self.reject_file(desk, now, &plan)
        }
        if let Some(job) = self.job.as_ref().filter(|j| matches!(j.then, Then::Withdraw(_) | Then::Convert)) {
            let key = id(&plan["plan_attempt_key"]);
            let valid = self.active.as_ref().is_some_and(|a| a.session() == id(&plan["session_id"]) &&
                !id(&plan["plan_id"]).is_empty() && id(&plan["plan_id"]) != id(&a.plan["plan_id"]))
                && !key.is_empty() && job.sent.as_ref().is_some_and(|(_, _, tried)| !tried.contains(&key))
                && !text(&plan["stream"]["url"]).is_empty()
                && selected.is_some();
            if !valid {
                if matches!(job.then, Then::Convert) { return self.reject_file(desk, now, &plan) }
                return self.leave(desk, now, Some(control::WITHDRAWN))
            }
        }
        if let Some(parts) = parts {
            let resolved = parts.includes(&effective, self.resume.is_some()) && selected.is_some();
            let local = num(&plan["timeline"]["source_start_seconds"]).or_else(|| num(&plan["timeline"]["player_start_seconds"]));
            let length = num(&plan["source"]["duration_seconds"]).filter(|n| *n > 0.0)
                .or_else(|| selected.and_then(|f| num(&f["duration"])).filter(|n| *n > 0.0));
            let invalid = self.resume.is_some() && local.is_none_or(|at| at < 0.0 || length.is_some_and(|end| at > end));
            if invalid || !resolved {
                let session = id(&plan["session_id"]);
                if self.active.as_ref().is_none_or(|a| a.session() != session) { desk.stop_session(&self.who, session, None, now) }
                return self.leave(desk, now, Some(parts::MISSING));
            }
            if let Some((_, rewind)) = self.resume.take() {
                self.move_to(((local.unwrap_or_default() - rewind).max(0.0) * 1000.0).round() as u64, now);
            }
        }
        if protected && p7::minimal(&self.file, &plan["source"]) && !self.converting() {
            if !p7::compatible(&self.file, &plan) { return self.reject_file(desk, now, &plan) }
        } else if protected && !self.check_p7(desk, now, &plan) { return }
        let Some(job) = &mut self.job else { return };
        if effective.is_empty() {
            // A legacy fallback is not confirmation of the negotiated original.
            if matches!(self.pick, Pick::Stored(_)) { self.pick = Pick::Lost; }
            plan["effective_media_file_id"] = asked.clone().into();
        }
        let step = format!("plan:{}", name());
        let Some((_, sent, tried)) = job.sent.take() else { return };
        let can_renew_node = matches!(job.then, Then::NodeLost) && self.recovery.is_none()
            && self.failed_meanwhile.is_none() && self.order.as_ref().is_some_and(|o|
                o.media.headers == order::media(&self.way, &plan, self.sign_in).headers);
        // Keep the same numbering on subsequent expiry renewals of the switched stream.
        let align = can_renew_node || job.origin_only && matches!(job.then, Then::Renew);
        let captions_compatible = !align || self.active.as_ref().is_some_and(|a|
            order::align_inventory(a, &mut plan, &self.file));
        match (&job.ask, &mut self.active) {
            (Ask::Replan(_), Some(active)) => active.follow(plan, step, tried),
            _ => self.active = Some(Active::new(plan, job.attempt.clone(), step, &sent)),
        }
        let active = self.active.as_ref().expect("set above");
        if job.origin_only { self.node = active.attempt.clone(); }
        if active.has(control::FEATURE) { self.control.start(desk, active.session(), now) }
        let file = active.file();
        if let Some(playing) = list(&self.watch["versions"]).iter().find(|f| id(&f["file_id"]) == file) {
            if changed { self.sound = wanted.or_else(|| active.sound().filter(|&at| super::sound(playing, at).is_some())); }
            if changed || self.audio_fallback.is_none() {
                self.file = playing.clone();
            }
        }
        if !self.who.temporary {
            let saved = json!({ "sessionId": active.session(), "serverUrl": self.who.server, "profileId": self.who.profile });
            desk.out.push_back(Out::Keep(LEFT, Some(saved.to_string())));
        }
        // The server has only just heard where the film is.
        self.reported = now;
        if retry_avc {
            // Only after the file, mix, session and new plan key have
            // passed validation. Never issue an order for the fMP4 plan.
            self.open["h264Only"] = true.into();
            return self.begin(Ask::Replan(None), Then::Convert, now)
        }
        match &job.then {
            Then::Saved => unreachable!("a saved subtitle is staged before adoption"),
            Then::First => {
                self.sound = wanted.or_else(|| active.sound());
                // Another file than the one asked for: the viewer's numbers mean nothing there.
                if file != asked && matches!(self.pick, Pick::At(_)) {
                    self.pick = Pick::Off;
                    self.subtitle_notice = Some(MANUAL_LOSS);
                }
            }
            Then::NodeLost => {
                // read-ahead validates size and ETag before publishing new bytes.
                if can_renew_node && captions_compatible && self.same_captions() {
                    self.node_renewed = Some(self.order_id.clone());
                    self.renew(desk);
                    return self.done(desk, now)
                }
                // A buffering sample can follow a pause without resuming play.
                if self.confirmed_pause == Some(true) { self.pause_request.get_or_insert(true); }
            }
            Then::Renew => {
                self.renewed = Some(now);
                // The old session may already have expired. The file asked
                // for still identifies the picture and sound in the player.
                if !yes(&self.open["convert"]) && !changed && captions_compatible && self.same_captions() { self.renew(desk); return self.done(desk, now) }
                self.move_to(self.place(now), now);
            }
            Then::Again => self.renewed = Some(now),
            Then::Convert => {} // The failed player stopped at the confirmed sample.
            Then::Withdraw(_) => self.move_to(self.place(now), now),
            Then::Node(_) => desk.log(format!("the main server answered{}", if order::media(&self.way, &active.plan, self.sign_in).monitor_node { ", with a delivery node" } else { "" })),
            Then::Switch { back, was } => {
                if was.automatic { self.base_after_copy = Some(was.clone()); }
                else if !*back { self.open["choices"]["pinsVersion"] = true.into(); }
                self.sound = wanted.or_else(|| active.sound());
                self.move_to(self.place(now), now);
            }
        }
        // The pages know the words for what plays now.
        if let Some(job) = &mut self.job { job.dressing = true }
        let plan = &self.active.as_ref().expect("set above").plan;
        desk.page(json!({ "is": "dress", "n": self.who.n, "file": file, "sound": self.sound, "inventory": order::page_inventory(plan, &self.file) }));
    }
    fn same_captions(&self) -> bool {
        self.active.as_ref().is_some_and(|a| self.ordered_file == a.file()
            && self.ordered_captions == order::caption_keys(&a.plan, &self.file)
            && match &self.pick {
                Pick::Stored(pick) => self.subtitle.is_some() && pick.resolve(&a.plan, &self.file) == self.subtitle,
                Pick::Selected { file, track } => self.subtitle.is_some()
                    && track.follow(&self.ordered_captions, *file == a.file()) == self.subtitle,
                Pick::Lost => false,
                _ => true,
            })
    }
    fn dressed(&mut self, desk: &mut Desk, now: u64, message: &Value) {
        if self.saving() || !message["savedRequest"].is_null() {
            return self.saved_dressed(desk, now, message)
        }
        let Some(job) = self.job.take_if(|j| j.dressing) else { return };
        self.dress = message["dress"].clone();
        let first = job.then.opening(self.order.as_ref());
        let back = matches!(job.then, Then::Switch { back: true, .. });
        if back && self.failed_meanwhile.is_none() && self.same_captions() {
            // The old film never stopped: it only needs the new session's address.
            self.renew(desk);
            self.refuse(desk, "That version can't play as the original file.");
            return self.done(desk, now);
        }
        let Some(active) = &self.active else { return };
        let next = order::caption_keys(&active.plan, &self.file);
        let had_subtitle = self.subtitle.is_some();
        self.subtitle = match &self.pick {
            Pick::Auto => num(&self.dress["subtitle"]).map(|n| n as i64).filter(|n| *n >= 0),
            Pick::Off | Pick::Lost => None,
            Pick::Stored(pick) => pick.resolve(&active.plan, &self.file),
            Pick::At(at) if self.open["remote"].is_object() => Some(*at),
            Pick::At(at) => order::preview_caption(&self.file, *at, &next),
            Pick::Selected { file, track } => track.follow(&next, *file == active.file()),
        };
        if matches!(self.pick, Pick::Stored(_) | Pick::Lost) && self.subtitle.is_none() {
            self.pick = Pick::Off;
            desk.page(json!({"is":"storedLost","n":self.who.n,"pick":self.open["choices"]["storedSubtitle"]}));
            self.subtitle_notice = Some("Downloaded subtitle unavailable.");
        }
        // A matched choice now belongs to this original. Its next renewal
        // must follow this track, even if the previous original used a different ID.
        if matches!(self.pick, Pick::At(_) | Pick::Selected { .. }) {
            if let Some(track) = next.into_iter().find(|c| Some(c.index()) == self.subtitle) {
                self.pick = Pick::Selected { file: active.file(), track: Box::new(track) };
            } else if matches!(self.pick, Pick::At(_)) {
                if !self.open["remote"].is_object() {
                    self.subtitle_notice = Some(MANUAL_LOSS);
                }
                self.pick = Pick::Off;
            } else if had_subtitle || first && self.open.get("captionFrom").is_some() {
                // Warn on the transition only. Keep the identity so it can return.
                self.subtitle_notice = Some(MANUAL_LOSS);
            }
        }
        self.failed_meanwhile = None;
        self.due = Some(if first { now + EXTRAS_WAIT } else { now });
    }
    /// The film goes on where it is, at the new address.
    fn renew(&mut self, desk: &mut Desk) {
        let Some(active) = &self.active else { return };
        let media = order::media(&self.way, &active.plan, self.sign_in);
        if let Some(order) = &mut self.order { order.media = media.clone() }
        desk.player(Command::Renew { order_id: self.order_id.clone(), media, subtitles: order::subtitle_links(&self.way, &active.plan, &self.file) });
    }
    fn refuse(&self, desk: &mut Desk, words: &str) { desk.player(Command::Refused { order_id: self.order_id.clone(), message: words.into() }) }
    fn done(&mut self, desk: &mut Desk, now: u64) {
        self.job = None;
        // A renewal without a replacement leaves the current player in control.
        if self.started { self.pause_request = None }
        // An in-place renewal or a refused change leaves the original seek alone.
        self.pending_seek = None;
        if let Some((order, why)) = self.failed_meanwhile.take() { if order == self.order_id { self.failed(desk, now, why, None) } }
    }
    fn no_plan(&mut self, desk: &mut Desk, now: u64, said: Answer) {
        let Some(job) = self.job.take() else { return };
        if matches!(job.then, Then::First) { self.start_reason = "start_no_plan"; }
        if matches!(job.then, Then::First) && matches!(&said, Answer::No { reason, .. } if matches!(reason.as_str(), "no_playable_file" | "adaptation_exhausted" | "adaptation_unavailable" | "client_hls_unsupported" | "no_alternate_version" | "bitrate_policy_unavailable")) {
            return self.offer(desk, now, false)
        }
        let away = matches!(said, Answer::Away(_) | Answer::Fault(_) | Answer::Moved | Answer::Gone);
        let why = match said { Answer::No { reason, .. } => reason, Answer::Fault(code) => code, Answer::Converted(_) => "not the original".into(), Answer::Away(_) => "no answer".into(), other => format!("{other:?}") };
        match job.then {
            Then::Saved => self.saved_unavailable(desk, now),
            Then::First => {
                if away { self.leave(desk, now, Some(if why == "no answer" { "Playback failed. The server can't be reached." } else { FAILED })) } else if pick::is_4k(&self.file) { self.leave(desk, now, Some(NOT_ORIGINAL)) } else { self.cannot(desk, now) }
            }
            Then::Renew => {
                desk.log(format!("no new address: {why}"));
                self.refuse(desk, "The server didn't send a new address.");
                self.done(desk, now)
            }
            Then::NodeLost | Then::Again => { desk.log(format!("no new address: {why}")); self.leave(desk, now, Some(LOST)) }
            Then::Node(failure) => {
                desk.log(format!("no file from the main server: {why}"));
                // No answer says nothing about the file.
                if away { self.leave(desk, now, Some(LOST)) } else { self.failed_meanwhile = None; self.failed(desk, now, failure, None) }
            }
            Then::Switch { was, back: false } => {
                desk.log(format!("no other file: {why}"));
                if was.automatic { return self.base_after_sibling(desk, now, *was) }
                (self.file, self.sound) = (was.file.clone(), was.sound);
                self.begin(Ask::Start, Then::Switch { was, back: true }, now)
            }
            Then::Withdraw(_) => self.leave(desk, now, Some(control::WITHDRAWN)),
            Then::Convert => self.cannot(desk, now),
            Then::Switch { .. } => self.leave(desk, now, Some(FAILED)),
        }
    }

    // ---- The order

    /// A film again, at the same place.
    pub fn order_again(&mut self, desk: &mut Desk, now: u64) { self.move_to(self.place(now), now); self.due = Some(now); self.tick(desk, now) }
    fn project(&self, desk: &Desk, now: u64, target: Target<'_>) -> Mount {
        let auto_next = self.extras["plays_on"].as_bool()
            .filter(|_| self.extras["show_next"] != false || yes(&self.open["shuffle"]))
            .map(|on| on && self.hold(desk, now).is_none());
        let mounted = order::caption_keys(&target.active.plan, &self.file);
        let mut order = order::order(order::Parts {
            id: target.id, way: &self.way, active: target.active, file: &self.file, dress: target.dress,
            extras: &self.extras, kept: &desk.kept, opening: &self.open, at_ms: target.at_ms,
            sound: self.sound, subtitle: target.subtitle, sign_in: self.sign_in, auto_next,
        });
        order.sleep = Some(SleepMenu {
            revision: 0,
            choice: if desk.sleep.episode { SleepChoice::EndOfEpisode }
                else { desk.sleep.minutes.map_or(SleepChoice::Off, SleepChoice::Minutes) },
            can_end_episode: !text(&self.watch["series_id"]).is_empty(),
        });
        order.local_p81 = self.local_p81(desk, &target.active.plan);
        order.picture_notice = if self.converting() {
            transcode::notice(&target.active.plan, &self.file, self.sound)
        } else {
            picture::lost_on_source(&self.open, &self.watch, &self.file, &target.active.plan["source"])
        };
        order.keep_audio = self.explicit_audio && order.selected_audio.is_some() && !self.converting();
        if order.delivery == spool_handoff::Delivery::File && self.auto_mix() {
            if let Some(at) = self.sound {
                let ranked = pick::confirmed_sounds(&self.file, at);
                if ranked.first() == Some(&at) {
                    order.auto_audio = ranked.into_iter().map(order::sound_id).collect();
                }
            }
        }
        order.local_audio = !self.converting() && self.open["localAudio"].as_str().is_some_and(|file| {
            !file.is_empty() && file == id(&self.file["file_id"]) && file == id(&target.active.plan["effective_media_file_id"])
        });
        order.stereo_only = order.local_audio && self.stereo_only;
        if Parts::of(&self.watch, &self.file).is_some_and(|p| !p.last()) {
            order.next = None;
            order.up_next = None;
        }
        let file = id(&self.file["file_id"]);
        let primary = order.selected_subtitle.as_deref().and_then(order::number);
        let before = self.paired;
        let mut pair = None;
        let mut notice = self.subtitle_notice;
        (order.secondary_candidates, order.embedded_primaries) = order::candidates(&mounted);
        order.embedded_secondaries = order.embedded_primaries.iter().map(|t| t.id.clone()).collect();
        if !order.secondary_candidates.is_empty() || !order.embedded_secondaries.is_empty() {
            order.secondary_settings = order::upper_settings(&self.file, &mounted, &self.upper);
        }
        if file == self.ordered_file {
            pair = before.and_then(|pair| if target.saved {
                pair.with_saved(&self.ordered_captions, &mounted, primary?)
            } else { pair.follow(&self.ordered_captions, &mounted, primary) });
            order.secondary_subtitle = pair.map(order::Pair::id);
            if before.is_some() && pair.is_none() && primary.is_some() {
                notice = Some(SECOND_LOST);
            }
        } else if notice == Some(SECOND_LOST) {
            notice = None;
        }
        // An audio change or a retry can replace this order before any picture.
        // Keep the explanation until the order that actually starts acknowledges it.
        if notice == Some(SECOND_LOST) {
            if primary.is_some() && pair.is_none() {
                order.subtitle_notice = Some(SECOND_LOST.into());
            } else {
                notice = None;
            }
        } else if primary.is_some() {
            notice = None;
        } else if let Some(notice) = notice {
            order.loading = vec![format!("{notice} Subtitles are off.")];
            order.subtitle_notice = Some(format!("{notice}\nSubtitles are off."));
        }
        if self.caption_order(&order) { order.caption_tools = Some(preview::Preview::default().home()); }
        Mount { order, captions: mounted, pair, notice, primary }
    }

    fn mount(&mut self, next: Mount) {
        let opening = self.phone_audio.opening.filter(|&at| next.order.keep_audio
            && self.ordered_file == id(&self.file["file_id"])
            && next.order.selected_audio == Some(order::sound_id(at)));
        self.phone_audio = Default::default();
        self.phone_audio.opening = opening;
        if self.order_id != next.order.id { self.dismissed_next = false; }
        self.order_id = next.order.id.clone();
        self.ordered_file = id(&self.file["file_id"]);
        self.ordered_captions = next.captions;
        self.paired = next.pair;
        self.subtitle_notice = next.notice;
        // A rejected track was never mounted. A player echo of Off must not
        // overwrite the viewer's saved choice.
        self.subtitle = next.primary;
        self.node_renewed = None;
        if next.order.caption_tools.is_some() { self.preview.home(); }
        self.order = Some(next.order);
    }

    fn send_order(&mut self, desk: &mut Desk, now: u64) {
        self.due = None;
        if let Some(at) = self.item_seek.take() {
            if let Err(why) = self.seek(desk, now, at) { return self.leave(desk, now, Some(why)) }
            if self.over { return }
            if self.job.is_some() { return self.work(desk, now) }
        }
        self.retire_captions(desk);
        let Some(active) = &self.active else { return };
        if self.order.is_some() { self.order_id = name() }
        if let Some(r) = &mut self.recovery {
            (self.reporting, self.report_again) = (None, false);
            r.order = self.order_id.clone();
            r.awaiting_picture = true;
            r.show(desk, r.state);
        }
        self.started = false;
        // Buffering says nothing about Pause. Carry the last confirmed state
        // unless the viewer has explicitly changed it for the replacement.
        if self.sampled_pause() { self.pause_request.get_or_insert(true); }
        let mut next = self.project(desk, now, Target {
            id: &self.order_id, active, dress: &self.dress, at_ms: self.at_ms,
            subtitle: self.subtitle, saved: false,
        });
        if let Some(seek) = self.pending_seek.take() {
            // A seek during a replan changes where the replacement should
            // start. Back, failure and pre-roll still belong to the last
            // picture until the new order reports Started.
            if self.confirmed_pause.is_some() {
                self.unplayed_resume.get_or_insert(self.at_ms as f64 / 1000.);
            }
            next.order.start_ms = seek.target.min(next.order.duration_ms.unwrap_or(u64::MAX));
            self.move_to(next.order.start_ms, now);
        }
        if let Some(words) = self.audio_fallback.take() {
            next.order.picture_notice = Some(match next.order.picture_notice.take() {
                Some(picture) => format!("{words}\n{picture}"),
                None => words,
            });
        }
        if self.order.is_some() {
            self.timing = self.timing.and_then(|ticket| TIMELINE.retry(ticket));
        }
        if let Some(ticket) = self.timing {
            next.order.timing = Some(ticket.order());
            ticket.mark(Step::Route);
        }
        let order = next.order.clone();
        self.mount(next);
        desk.player(Command::Play { order: Box::new(order) });
        // The player keeps this until the first picture.
        if self.wants_pause() { desk.player(Command::Pause) }
        self.done(desk, now)
    }

    // ---- What the player says

    fn event(&mut self, desk: &mut Desk, now: u64, event: &Event) {
        if self.over { return }
        let (order, at) = match event {
            Event::Closing { order_id, at_ms, .. } => (order_id.as_ref(), Some(*at_ms).filter(|_| self.started)),
            Event::Started { order_id, at_ms, .. } => (Some(order_id), Some(*at_ms)),
            // Before the first picture the player has no place of its own, nor always for a film that failed.
            Event::Failed { order_id, at_ms, .. } => (Some(order_id), Some(*at_ms).filter(|at| *at > 0)),
            Event::Progress { order_id, at_ms, .. } | Event::Wanted { order_id, at_ms, .. } | Event::Ended { order_id, at_ms } => (Some(order_id), Some(*at_ms).filter(|at| self.started || *at > 0)),
            Event::SetSleep { order_id, .. }
            | Event::AudioObserved { order_id, .. } | Event::AudioRefused { order_id, .. }
            | Event::Tracks { order_id, .. } | Event::SubtitleTiming { order_id, .. }
            | Event::CaptionTool { order_id, .. } | Event::CaptionDismissed { order_id, .. }
            | Event::SavedResponse { order_id, .. }
            | Event::SecondaryAdjustment { order_id, .. } => (Some(order_id), None),
        };
        // Something the last film still had to say.
        if order.is_some_and(|o| *o != self.order_id) { return }
        if matches!(event, Event::Failed { .. }) { self.interrupted = true; }
        // While Silo replaces a failed route, old samples and duplicate
        // errors cannot move its bookmark. Back must still work immediately.
        if self.job.as_ref().is_some_and(|job| matches!(job.then, Then::Convert)
            || matches!(&job.then, Then::Switch { was, .. } if was.automatic)) {
            if matches!(event, Event::Closing { .. }) { self.leave(desk, now, None); }
            return
        }
        // A pre-roll sample (even a non-zero one) must not move either the
        // bookmark or the target of an origin retry. A stale order was
        // discarded above, so only this film's Started can take ownership.
        let at = if self.unplayed_resume.is_some() && !matches!(event, Event::Started { .. }) {
            if matches!(event, Event::Ended { .. }) {
                return self.leave(desk, now, Some(LOST))
            }
            None
        } else if let Event::Failed { at_ms, retry_at_ms: Some(target), why: Failure::Network, .. } = event {
            if self.started && self.recovery.is_none() {
                // A retry can still fail, or the viewer can press Back before
                // the replacement starts. Only Started commits the new clock.
                self.unplayed_resume = Some(*at_ms as f64 / 1000.0);
                Some(*target)
            } else { at }
        } else { at };
        if let Event::Failed { order_id, why: Failure::Network, renewal_rejected: true, .. } = event {
            // Only a reader rejecting this order's accepted renewal can reuse
            // the origin plan. Ordinary network loss follows normal recovery.
            if !self.busy() && self.node_renewed.as_ref() == Some(order_id) {
                if let Some(at) = at { self.move_to(at, now) }
                if self.confirmed_pause == Some(true) { self.pause_request.get_or_insert(true); }
                self.due = Some(now);
                return
            }
        }
        if let Event::Wanted { what: Want::NewLink, reason: Some(LinkReason::NodeLost), .. } = event {
            if self.busy() || self.recovery.as_ref().is_some_and(|r| !r.awaiting_picture) { return }
            let Some(attempt) = self.node_attempt() else { return };
            if let Some(at) = at.filter(|at| *at > 0) { self.move_to(at, now) }
            if let Some(r) = &mut self.recovery { r.awaiting_picture = false; }
            self.node = attempt;
            self.begin(Ask::Replan(Some("network")), Then::NodeLost, now);
            return
        }
        // Once the transport failed, its samples, duplicate errors and track
        // echoes no longer describe the film. Back still cancels immediately.
        if let Some(r) = &mut self.recovery {
            match event {
                Event::Closing { .. } | Event::Wanted { what: Want::Next | Want::Previous, auto: false, .. } => {}
                Event::Started { at_ms, .. } if r.awaiting_picture => {
                    self.clear_recovery(desk);
                    self.move_to(*at_ms, now);
                }
                Event::Failed { .. } if r.awaiting_picture => r.awaiting_picture = false,
                Event::Wanted { what: Want::NewLink, .. } if r.awaiting_picture => {}
                _ => return,
            }
        } else if let Some(at) = at { self.move_to(at, now) }
        match event {
            Event::Closing { .. } => { desk.log("the player closes"); let at = self.seconds(now); self.finish(desk, now, Player::Gone); self.tell(desk, "back", at, None, 0) }
            Event::SetSleep { revision, choice, .. } => self.set_sleep(desk, now, *revision, *choice),
            Event::CaptionTool { epoch, revision, row, at_ms, .. } =>
                self.caption_press(desk, *epoch, *revision, *row, *at_ms),
            Event::CaptionDismissed { epoch, .. } => self.caption_dismissed(desk, now, *epoch),
            Event::SavedResponse { epoch, replacement, accepted, .. } =>
                self.saved_response(desk, now, *epoch, replacement, *accepted),
            Event::SubtitleTiming { ms, .. } => desk.out.push_back(Out::Setting("player.subtitle_sync_ms", (*ms).into())),
            Event::SecondaryAdjustment { subtitle, secondary_subtitle, delay_ms, style, .. } => {
                if !self.started || self.ended || self.advancing || self.active.is_none() || self.order.is_none()
                    || self.ordered_file != id(&self.file["file_id"]) || self.busy() { return }
                let Some(pair) = order::Pair::reported(&self.ordered_captions, self.subtitle,
                    Some(subtitle), Some(secondary_subtitle)) else { return };
                if self.paired != Some(pair) { return }
                let Some(key) = pair.upper_key(&self.file, &self.ordered_captions) else { return };
                // A change can seed a later replacement of this play, but
                // only the runtime may store it for a still-current viewer.
                let mut edit = json!({"is":"upperPrefs", "n":self.who.n, "key":key});
                if let Some(ms) = delay_ms { edit["delay_ms"] = json!(ms); }
                if let Some(style) = style { edit["style"] = json!(style); }
                if self.upper.edit(&edit).is_some() && self.retain_upper { desk.page(edit); }
            }
            Event::AudioRefused { audio, .. } => {
                if let Some(at) = order::number(audio).filter(|_| audio.starts_with('a')) {
                    self.phone_audio.refused(at);
                }
            }
            Event::AudioObserved { audio, .. } => {
                // In-place link renewal keeps this order. A busy link request
                // must not lose the player's one observation of its first mix.
                if self.started && self.ordered_file == id(&self.file["file_id"]) && !self.switching()
                    && self.due.is_none()
                    && audio.starts_with('a') {
                    if let Some(at) = order::number(audio).filter(|at| pick::audio_row(&self.file, *at).is_some()) {
                        if let Some(mounted) = self.order.as_mut().filter(|o| o.audio.iter().any(|a| a.id == *audio)) {
                            self.sound = Some(at);
                            mounted.selected_audio = Some(audio.clone());
                            if self.phone_audio.opening.take() == Some(at) { self.confirm_audio(desk, at); }
                        }
                    }
                }
            }
            Event::Tracks { audio, subtitle, secondary_subtitle, .. } => {
                if self.order.is_some() && self.ordered_file == id(&self.file["file_id"])
                    && (self.saving() || !self.job.as_ref().is_some_and(|j| j.dressing)) && self.due.is_none() {
                    let sound = audio.as_deref().filter(|a| a.starts_with('a'))
                        .filter(|a| !order::number(a).is_some_and(|at| self.phone_audio.superseded(at)));
                    self.tracks(desk, sound, subtitle.as_deref());
                    self.paired = order::Pair::reported(&self.ordered_captions, self.subtitle,
                        subtitle.as_deref(), secondary_subtitle.as_deref());
                }
            }
            Event::Started { .. } => {
                self.subtitle_notice = None;
                self.unplayed_resume = None;
                (self.started, self.state) = (true, State::Playing);
                self.confirmed_pause.get_or_insert(false);
                if !self.busy() {
                    self.pause_request = None;
                    self.pending_seek = None;
                }
            }
            Event::Progress { at_ms, state, .. } => {
                // Progress can still be from the old timeline while the seek buffers.
                if *state != State::Buffering && self.pending_seek.as_ref().is_some_and(|seek| seek.reached(now, *at_ms)) {
                    self.pending_seek = None;
                }
                let was_paused = self.confirmed_pause == Some(true);
                if *state != State::Buffering { self.confirmed_pause = Some(*state == State::Paused); }
                let changed = (self.confirmed_pause == Some(true)) != was_paused;
                self.state = *state;
                // At once: Silo gives a paused session longer, but only once it knows.
                self.report(desk, now, changed);
            }
            Event::Wanted { what, auto, .. } => {
                desk.log(format!("wanted: {what:?}"));
                match what {
                    Want::NewLink => self.ask_again(Then::Renew, now),
                    Want::Next if !self.ended && (!*auto || !self.dismissed_next) => self.wish = Some((Go::Next(*auto), self.order_id.clone())),
                    Want::Previous if !self.ended => self.wish = Some((Go::Previous, self.order_id.clone())),
                    Want::Cast => desk.page(json!({ "is": "cast", "n": self.who.n, "order": self.order_id })),
                    Want::WebPlayer => self.refuse(desk, "There is no other player here."),
                    _ => {}
                }
            }
            Event::Ended { .. } => {
                if let Some(parts) = Parts::of(&self.watch, &self.file).filter(|p| !p.last()) {
                    let Some(file) = parts.copy(parts.index + 1, &self.file, 0.0, self.pinned()) else { return self.leave(desk, now, Some(parts::MISSING)) };
                    return self.change_part(desk, now, file.clone(), 0.0);
                }
                if matches!(self.wish, Some((Go::Next(_) | Go::Previous, _))) { self.interrupted = true; }
                self.ended = true;
                self.wish = Some((Go::End, self.order_id.clone()))
            }
            Event::Failed { why, attempted_audio, .. } => {
                desk.log(format!("failed: {why:?}"));
                self.failed(desk, now, *why, attempted_audio.as_deref())
            }
        }
    }
    pub(super) fn secondary_subtitle(&self) -> Option<String> { self.paired.map(order::Pair::id) }

    // A missing manual track can return on renewal. Explicit Off cancels that choice.
    pub(super) fn subtitles_off(&mut self, desk: &mut Desk) {
        self.paired = None;
        self.pick = Pick::Off;
        self.subtitle_notice = None;
        if self.order.as_mut().and_then(|o| o.subtitle_notice.take()).is_some()
            || self.started && self.order.as_ref().is_some_and(|o| o.caption_tools.is_some()) {
            // The player may already have a notice or a live preview.
            desk.player(Command::Tracks { order_id: self.order_id.clone(), audio: None, subtitle: None, secondary_subtitle: None });
        }
    }
    fn confirm_audio(&mut self, desk: &mut Desk, at: i64) {
        if let Some((row, track)) = pick::audio_row(&self.file, at) {
            self.sound = Some(at);
            self.explicit_audio = true;
            if let Some(mounted) = &mut self.order {
                mounted.selected_audio = Some(order::sound_id(at));
            }
            desk.page(json!({ "is": "sound", "n": self.who.n, "track": track, "index": at, "ordinal": row }))
        }
    }

    /// A pick in the player is remembered for the series.
    pub fn tracks(&mut self, desk: &mut Desk, audio: Option<&str>, subtitle: Option<&str>) {
        if let Some(at) = audio.and_then(order::number).filter(|at| Some(*at) != self.sound) {
            self.confirm_audio(desk, at);
        }
        let at = subtitle.and_then(order::number);
        if at != self.subtitle {
            let track = at.and_then(|index| order::page_caption(&self.active.as_ref()?.plan, &self.file, index));
            if at.is_some() && track.is_none() { return }
            self.pick = match at {
                None => Pick::Off,
                Some(at) => {
                    let Some(c) = self.ordered_captions.iter().find(|c| c.index() == at) else { return };
                    Pick::Selected { file: self.ordered_file.clone(), track: Box::new(c.clone()) }
                }
            };
            self.subtitle = at;
            self.paired = None;
            self.subtitle_notice = None;
            desk.page(json!({ "is": "subtitle", "n": self.who.n, "track": track }));
        }
    }
    pub fn inventory(&self) -> &[Value] { self.active.as_ref().map_or(&[], |a| list(&a.plan["subtitle"]["inventory"])) }

    fn clear_recovery(&mut self, desk: &mut Desk) {
        if let Some(r) = self.recovery.take() {
            // A gone session or rejected plan may already have a DELETE
            // pending, even when there is no longer an active player.
            desk.bound_recovery_stops(self.who.n);
            r.show(desk, "clear")
        }
    }

    fn retry(&mut self, desk: &mut Desk, generation: &Value) {
        let Some(r) = &mut self.recovery else { return };
        if r.state != "exhausted" || generation.as_str() != Some(r.generation.as_str()) { return }
        // Consume the old action before the immediate retry. A delayed second
        // press must not unlock a later exhaustion on this same order.
        r.generation = name();
        r.state = "reconnecting";
        r.retries = 0;
        r.show(desk, r.state);
    }

    fn backoff(&mut self, desk: &mut Desk, now: u64, after: Option<u64>) {
        let (Some(r), Some(job)) = (&mut self.recovery, &mut self.job) else { return };
        if r.retries >= RECONNECT_RETRIES {
            job.wake = None;
            r.state = "exhausted";
            r.show(desk, r.state);
            return
        }
        // The same POST may have reached Silo. Preserve its body and request
        // ID, including any one-time node refusal, until the reply is known.
        let delay = (1000 << r.retries.min(4)).max(after.unwrap_or_default()).min(15_000);
        r.retries += 1;
        job.wake = Some(Wake::Retry(now + delay));
    }

    fn reconnect(&mut self, desk: &mut Desk, now: u64) {
        if self.job.as_ref().is_some_and(|job| !matches!(job.then, Then::Renew | Then::NodeLost)) { return }
        self.interrupted = true;
        let repeat = self.recovery.is_some() || self.restarted.is_some_and(|at| now - at < SAME_PROBLEM);
        self.restarted = Some(now);
        if self.recovery.is_none() {
            let r = Recovery { n: self.who.n, origin: self.order_id.clone(), order: self.order_id.clone(), generation: name(), state: "reconnecting", retries: 0, awaiting_picture: false };
            r.show(desk, r.state);
            self.recovery = Some(r);
            self.pause_request.get_or_insert(self.confirmed_pause.unwrap_or(self.state == State::Paused));
            self.state = State::Buffering;
        }
        // A renewal already in flight must reopen the stopped film, never
        // apply an in-place Renew or race a second POST.
        if let Some(job) = &mut self.job {
            if matches!(job.then, Then::Renew) { job.then = Then::Again; }
            if let Some(id) = job.asking { job.wake.get_or_insert(Wake::Response { id, until: now + RESPONSE_MS }); }
            return
        }
        self.ask_again(Then::Again, now);
        if repeat { self.backoff(desk, now, None) }
    }

    fn node_attempt(&self) -> Option<String> {
        if !self.order.as_ref()?.media.monitor_node { return None }
        self.active.as_ref().filter(|a| a.attempt != self.node).map(|a| a.attempt.clone())
    }
    fn ask_again(&mut self, then: Then, now: u64) {
        if self.busy() || self.active.is_none() { return }
        if self.renewed.is_some_and(|at| now - at < SAME_PROBLEM) { self.sign_in = !self.sign_in }
        // Keep the normal mid-film restart limits, but skip a fresh link to the failed node.
        if (self.started || self.recovery.is_some()) && matches!(then, Then::Again) {
            if let Some(attempt) = self.node_attempt() {
                self.node = attempt;
                return self.begin(Ask::Replan(Some("network")), then, now);
            }
        }
        self.begin(Ask::Replan(None), then, now)
    }
    /// Before the first picture a delivery node that can't be reached looks like a file that can't be played, so the main
    /// server is asked for the same file, once.
    fn failed(&mut self, desk: &mut Desk, now: u64, why: Failure, attempted_audio: Option<&str>) {
        if why == Failure::Position {
            return self.leave(desk, now, Some("Couldn’t find that position in this file."))
        }
        if matches!(why, Failure::Media | Failure::Decoder | Failure::Player) {
            if let Some(was) = self.base_after_copy.take() {
                return self.base_after_sibling(desk, now, *was)
            }
            // The player can reject a full-layer Load before the parser
            // reports a reason. Keep the mix and try the picture routes first.
            // Before picture, a separate delivery node may be the cause.
            // Let the existing origin retry below rule it out once.
            let check_origin = why == Failure::Media && !self.started && self.node_attempt().is_some();
            if !check_origin && self.p7() && self.open.get("localP81").is_none() {
                return self.p7_failed(desk, now, true)
            }
        }
        let local = self.local_only();
        // Decoder failures have no attempted track ID. A failed layer has
        // its own signal and must never cost the viewer their soundtrack.
        if local && why == Failure::Decoder && !(self.p7() && (p7::failed() || !p7::kept())) {
            let sound = self.sound.or_else(|| self.active.as_ref()?.sound());
            if !self.converting() && self.open.get("localAudio").is_none()
                && !p7::mix(&self.file, sound).is_null()
                && sound.is_some_and(|at| self.retry_in_place(desk, now, LocalRetry::Decode(at))) { return }
            return self.leave(desk, now, Some("Luge couldn’t play this version. Choose another version."))
        }
        // Receiver loss says nothing about the video, server or delivery node.
        // The retry must belong to this exact file and attempted mix.
        if matches!(why, Failure::Passthrough | Failure::Surround) {
            let file = id(&self.file["file_id"]);
            // After a live switch the last acknowledged mix can still be
            // the old one. Identify the failed route without saving it.
            let sound = match attempted_audio {
                Some(key) => self.order.as_ref().and_then(|order| {
                    let at = order::number(key)?;
                    (key == order::sound_id(at) && order.audio.iter().any(|t| t.id == key)).then_some(at)
                }),
                None if !self.started => self.sound.or_else(|| self.active.as_ref()?.sound()),
                None => None,
            };
            let mix = p7::mix(&self.file, sound);
            // Legacy players also used Passthrough for an encoder refusal.
            // A local order cannot attempt a carrier. Its named failure can
            // therefore only advance to stereo, once, on that same mix.
            let encoder = why == Failure::Surround || attempted_audio.is_some()
                && self.order.as_ref().is_some_and(|o| o.local_audio);
            if file.is_empty() || self.ordered_file != file || self.order.is_none() || self.busy()
                || mix.is_null() || self.converting() || self.stereo_only
                || !encoder && self.open.get("localAudio").is_some() {
                return self.leave(desk, now, Some("Audio passthrough unavailable. Check eARC access or turn off forced passthrough."))
            }
            if encoder {
                if sound.is_some_and(|at| self.retry_in_place(desk, now, LocalRetry::Stereo(at))) { return }
                return self.leave(desk, now, Some("The selected soundtrack could not be decoded."))
            }
            if local || self.needs_same_session() {
                if sound.is_some_and(|at| self.retry_in_place(desk, now, LocalRetry::Decode(at))) { return }
                return self.leave(desk, now, Some("Audio passthrough unavailable. Check eARC access or turn off forced passthrough."))
            }
            if let Some(was) = self.base_after_copy.take() {
                desk.retry_copy = Some(RetryCopy {
                    who:self.who.clone(), user:id(&self.open["user"]), item:id(&self.open["item"]),
                    alternate:file.clone(), original:id(&was.file["file_id"]), mix:mix.clone(),
                });
            }
            let at = self.seconds(now);
            let mut offer = json!({"is":"over","n":self.who.n,"how":"back","at":at,
                "recoveryUsed":self.open["recoveryUsed"], "offerLocalAudio":file,"sound":sound,"audioMix":mix,
                "localP81":self.open.get("localP81").is_some()});
            self.retry_state(desk, &mut offer);
            self.finish(desk, now, Player::Stops);
            desk.page(offer);
            return
        }
        // A failed native Load may surface as a generic transport failure.
        // Never replan it into an automatic conversion or an unarmed retry.
        if self.p7() && (p7::failed() || matches!(why, Failure::Media | Failure::Decoder | Failure::Player)
            && (self.open.get("localP81").is_some() || !p7::kept())) {
            return self.p7_failed(desk, now, false)
        }
        if !self.started && why == Failure::Network && self.job.as_ref().is_some_and(|j| matches!(j.then, Then::NodeLost)) {
            self.failed_meanwhile = Some((self.order_id.clone(), why));
            return
        }
        if why == Failure::Network && (self.started || self.recovery.is_some()) && !self.switching() {
            return self.reconnect(desk, now);
        }
        if !self.started && matches!(why, Failure::Media | Failure::Network) {
            let attempt = self.node_attempt();
            if self.switching() || attempt.is_some() && self.busy() { self.failed_meanwhile = Some((self.order_id.clone(), why)); return }
            if let Some(attempt) = attempt {
                self.node = attempt;
                desk.log(format!("the delivery node failed; asking the main server for the file ({why:?})"));
                return self.begin(Ask::Replan(Some(if why == Failure::Media { "media" } else { "network" })), Then::Node(why), now);
            }
        }
        if why == Failure::Network {
            // Its session was stopped for the other file, which is on its way.
            if self.switching() { self.failed_meanwhile = Some((self.order_id.clone(), why)); return }
            if self.restarted.is_some_and(|at| now - at < SAME_PROBLEM) { return self.leave(desk, now, Some(LOST)) }
            self.restarted = Some(now);
            // A new address is on its way already: it goes to a film that stopped.
            if let Some(job) = &mut self.job { if let Then::Renew = job.then { job.then = Then::Again } return }
            return self.ask_again(Then::Again, now);
        }
        if matches!(why, Failure::Media | Failure::Decoder | Failure::Player)
            && (!self.started || !self.busy() && !self.switching() && !self.in_room()
                && self.ordered_file == id(&self.file["file_id"]) && !self.converting()) {
            return self.offer(desk, now, false)
        }
        if pick::is_4k(&self.file) { self.leave(desk, now, Some(UNPLAYABLE)) } else { self.cannot(desk, now) }
    }

    // ---- Where the film is

    /// To Silo, when it is due or `at_once`. One at a time, so an older place never lands after a newer one.
    fn report(&mut self, desk: &mut Desk, now: u64, at_once: bool) {
        let since = now - self.reported.min(now);
        if self.over || self.recovery.is_some() || !at_once && since < REPORT_EVERY { return }
        if self.reporting.is_some() && since < REPORT_STUCK { self.report_again |= at_once; return }
        let position = self.bookmark();
        let Some(active) = &mut self.active else { return };
        let Some(server) = desk.server(&self.who) else { return self.reported = now };
        active.sequence += 1;
        (self.reported, self.report_again) = (now, false);
        let body = json!({ "installation_id": server.installation, "sequence": active.sequence, "position": position, "is_paused": self.confirmed_pause == Some(true) });
        let session = active.session();
        self.reporting = Some(desk.ask(&self.who, For::Report { session: session.clone() }, "POST", format!("/playback/{}/progress", super::encoded(&session)), Some(&body)));
    }
    fn heard_report(&mut self, desk: &mut Desk, now: u64, session: String, said: Answer) {
        if self.active.as_ref().is_none_or(|a| a.session() != session) { return }
        self.reporting = None;
        match said {
            Answer::Ended(words) => return self.leave(desk, now, Some(words)),
            // A new session at the same place, before the film runs dry.
            Answer::Gone => self.ask_again(Then::Renew, now),
            Answer::Moved => desk.forget(&self.who),
            _ => {}
        }
        if self.report_again { self.report(desk, now, true) }
    }

    fn set_sleep(&mut self, desk: &mut Desk, now: u64, revision: u64, choice: SleepChoice) {
        let Some(mut menu) = self.order.as_ref().and_then(|order| order.sleep) else { return };
        if !self.started || self.ended || menu.revision != revision || !choice.allowed(menu.can_end_episode)
            || desk.sleep.at.is_some_and(|at| now >= at) { return }
        let minutes = match choice { SleepChoice::Minutes(n) => Some(n), _ => None };
        desk.sleep = super::desk::Sleep {
            minutes, at: minutes.map(|n| now.saturating_add(u64::from(n) * 60_000)),
            episode: choice == SleepChoice::EndOfEpisode,
        };
        menu.revision += 1;
        menu.choice = choice;
        let auto_next = self.extras["plays_on"] == true && self.hold(desk, now).is_none();
        if let Some(order) = &mut self.order {
            order.sleep = Some(menu);
            if let Some(next) = &mut order.up_next { next.auto = auto_next; }
        }
        desk.player(Command::SleepChanged { order_id: self.order_id.clone(), menu, auto_next });
    }

    // ---- The next episode and the end

    /// What keeps the next episode from starting by itself: the words on the player, and those on the page after the end.
    fn hold(&self, desk: &Desk, now: u64) -> Option<(&'static str, Option<&'static str>)> {
        if desk.sleep.episode || desk.sleep.at.is_some_and(|at| at <= now) { return Some(("The sleep timer ends playback after this episode.", Some(ASLEEP))) }
        // While the television reads the screen aloud nothing moves on by itself.
        if yes(&self.open["guided"]) { return Some(("Choose Next to go on to the next episode.", None)) }
        let most = num(&desk.kept["player.passout_threshold"]).filter(|n| *n >= 0.0).unwrap_or(3.0);
        (most > 0.0 && num(&self.open["count"]).unwrap_or(0.0) >= most).then_some(("Still watching? Choose Next to go on.", Some("Playback stopped after several episodes in a row.")))
    }
    pub fn follows_group(&self, desk: &Desk, now: u64) -> bool {
        self.open["kind"] == "Episode" && self.extras["plays_on"] == true && self.hold(desk, now).is_none()
    }
    fn advance(&mut self, desk: &mut Desk, now: u64, at: f64, count: u64) {
        self.advancing = true;
        // A server advance and a fresh Watch may outlive the native handover.
        // Leave the cancellable loading panel reachable throughout.
        let player = if yes(&self.open["shuffle"]) { Player::Stops } else { Player::Waits };
        self.finish(desk, now, player);
        self.tell(desk, "next", at, None, count);
    }
    fn go(&mut self, desk: &mut Desk, now: u64, go: Go) {
        // Disabling automatic advance alone is not a sleep or attention hold.
        let cutoff = self.hold(desk, now);
        let hold = cutoff.or_else(|| (self.extras["plays_on"] != true).then_some(("Choose Next to go on to the next episode.", None)));
        let (next, count, at) = (self.extras["next"].is_object(), num(&self.open["count"]).unwrap_or(0.0) as u64 + 1, self.seconds(now));
        match go {
            Go::End if !self.dismissed_next && hold.is_none() && next && (self.started || !yes(&self.open["shuffle"])) => self.advance(desk, now, at, count),
            Go::End => {
                let cause = if self.dismissed_next || !self.started || self.interrupted || self.recovery.is_some()
                    || self.in_room() || self.who.temporary {
                    EndCause::Interrupted
                } else if yes(&self.open["shuffle"]) {
                    // Only a clean, local finish can offer another pick.
                    // Holds and one-use transfers keep their old outcome.
                    if cutoff.is_none() && !self.needs_same_session() { EndCause::Shuffle }
                    else { EndCause::Interrupted }
                } else if cutoff.is_some() { EndCause::Held } else { EndCause::Natural };
                self.finish(desk, now, Player::Stops);
                let mut message = self.over_message("ended", at, hold.filter(|_| next).and_then(|h| h.1), 0);
                message["endCause"] = json!(cause);
                desk.page(message);
            }
            Go::Next(_) if yes(&self.open["shuffle"]) && !self.started => self.refuse(desk, "Wait for playback to start."),
            Go::Next(true) if self.dismissed_next => (),
            Go::Next(true) if hold.is_some() => self.refuse(desk, hold.expect("checked").0),
            Go::Next(_) if !next => self.refuse(desk, "There's no next episode."),
            Go::Next(auto) => {
                // Pressed on purpose: the timer for the end of the episode is done with.
                if !auto { desk.sleep.episode = false }
                self.advance(desk, now, at, if auto { count } else { 0 })
            }
            Go::Previous if !self.extras["previous"].is_object() => self.refuse(desk, "There's no previous episode."),
            Go::Previous => { self.finish(desk, now, Player::Waits); self.tell(desk, "previous", at, None, 0) }
        }
    }
    /// What a phone's Next asks for.
    pub fn next(&mut self) -> bool { if self.extras["next"].is_object() { self.wish = Some((Go::Next(false), self.order_id.clone())); true } else { false } }
    /// Another file at the same place, in a session of its own.
    pub fn switch(&mut self, desk: &mut Desk, now: u64, file: Value) -> Result<(), &'static str> {
        self.switch_copy(desk, now, file, false)
    }

    fn switch_copy(&mut self, desk: &mut Desk, now: u64, file: Value, automatic: bool) -> Result<(), &'static str> {
        if self.in_room() { return Err("The room uses one shared version.") }
        if self.converting() || self.open.get("localP81").is_some() || self.open.get("localAudio").is_some() {
            return Err("Choose another version from the title page.")
        }
        let matched = if automatic { self.sound.and_then(|n| pick::exact_sound(&self.file, &file, n)) }
            else { pick::same_sound(&self.file, &file, self.sound) };
        if self.sound.is_some() && matched.is_none() { return Err(super::phone::NO_MIX) }
        self.clear_recovery(desk);
        self.base_after_copy = None;
        // Only a viewer-initiated switch leaves the old player running.
        if automatic { self.state = State::Buffering; }
        else { self.move_to(self.place(now), now); }
        self.control.close(desk);
        if let Some(mut active) = self.active.take() { desk.stop(&self.who, &mut active, self.bookmark(), now) }
        if automatic && self.started { self.open["recoveryUsed"] = true.into(); }
        let was = Box::new(Was { automatic, file: std::mem::replace(&mut self.file, file), sound: self.sound });
        self.sound = matched;
        self.begin(Ask::Start, Then::Switch { was, back: false }, now);
        Ok(())
    }

    fn converting(&self) -> bool { yes(&self.open["convert"]) }

    fn retry_state(&self, desk: &mut Desk, offer: &mut Value) {
        // The retry target may include rewind or Start Over. Until Started,
        // keep the outgoing bookmark even when Watch still has an older one.
        offer["retryBookmark"] = self.bookmark().into();
        if self.pause_request.unwrap_or_else(|| self.sampled_pause()) {
            offer["retryPaused"] = true.into();
        }
        let file = id(&self.file["file_id"]);
        match &self.pick {
            Pick::Selected { file: original, track } if original == &file => {
                desk.retry_caption = Some(RetryCaption {
                    who:self.who.clone(), user:id(&self.open["user"]), item:id(&self.open["item"]),
                    file, track:track.clone(),
                });
                offer["captionFrom"] = self.who.n.into();
            }
            Pick::Off | Pick::Selected { .. } | Pick::Lost => offer["captionOff"] = true.into(),
            _ => {}
        }
    }

    fn offer(&mut self, desk: &mut Desk, now: u64, before_start: bool) {
        if self.open["recoveryUsed"] == true { return self.cannot(desk, now) }
        if self.p7() { return self.p7_failed(desk, now, false) }
        if self.converting() || !transcode::allowed(&self.file, &desk.kept) || Parts::of(&self.watch, &self.file).is_some() {
            return self.cannot(desk, now)
        }
        // Only this confirmed file may carry a resolved choice into the
        // automatic retry. Validate its identity again on the next Watch.
        let sound = if self.started {
            self.sound.or_else(|| self.active.as_ref().and_then(Active::sound))
        } else if self.sound.is_none() && (self.auto_mix() || before_start && self.needs_same_session()) {
            let Ok(resolved) = pick::consent_mix(&self.file) else {
                return self.leave(desk,now,Some(super::phone::NO_MIX))
            };
            resolved
        } else { self.sound };
        if self.started && sound.is_none() && !list(&self.file["audio_tracks"]).is_empty() {
            return self.leave(desk,now,Some(super::phone::NO_MIX))
        }
        if self.needs_same_session() {
            // Never reopen a temporary profile or reuse a remote start ID.
            // Before the first request we can ask for HLS directly. After
            // that only the session already playing this file may replan.
            if self.in_room() || !before_start && !self.mounted_original() {
                return self.cannot(desk, now)
            }
            let sound = sound.or_else(|| self.active.as_ref().and_then(Active::sound));
            if (sound.is_some() || !list(&self.file["audio_tracks"]).is_empty()) && p7::mix(&self.file, sound).is_null() {
                return self.leave(desk, now, Some(super::phone::NO_MIX))
            }
            self.sound = sound;
            self.pin_current_file();
            self.open["convert"] = true.into();
            if before_start {
                self.begin(Ask::Start, Then::First, now);
            } else {
                self.state = State::Buffering;
                self.begin(Ask::Replan(None), Then::Convert, now);
            }
            return
        }
        let at = self.seconds(now);
        let mut offer = json!({"is":"over","n":self.who.n,"how":if self.in_room() { "local" } else if pick::is_4k(&self.file) { "back" } else { "cannot" },"at":at,
            "autoConvert":true,"offerConversion":id(&self.file["file_id"])});
        self.retry_state(desk, &mut offer);
        if self.explicit_audio || (self.started || self.auto_mix()) && sound.is_some() {
            let identity = p7::mix(&self.file, sound);
            if identity.is_null() { return self.leave(desk,now,Some(super::phone::NO_MIX)) }
            offer["sound"] = sound.into();
            offer["conversionMix"] = identity;
        }
        self.finish(desk, now, Player::Stops);
        desk.page(offer);
    }

    /// Not for this player: the pages say what the file is.
    fn cannot(&mut self, desk: &mut Desk, now: u64) {
        if self.start_reason == "start_cancelled" { self.start_reason = "start_cannot"; }
        // A failed replacement must also settle the title page and its cache.
        if self.open.get("retryBookmark").is_some() { return self.leave(desk, now, Some(UNPLAYABLE)) }
        let at = self.seconds(now);
        self.finish(desk, now, Player::Stops);
        self.tell(desk, "cannot", at, None, 0)
    }
    pub(super) fn stop_requested(&mut self, desk: &mut Desk, now: u64) {
        // A group stop need not produce a final Closing event on the guest.
        // Persist the same bounded clock we just reported to the room.
        if self.in_room() { self.move_to(self.place(now), now) }
        if !yes(&self.open["shuffle"]) { return self.leave(desk, now, None) }
        let at = self.seconds(now);
        self.finish(desk, now, Player::Stops);
        self.tell(desk, "stop", at, None, 0);
    }
    pub fn leave(&mut self, desk: &mut Desk, now: u64, notice: Option<&str>) { let at = self.at_ms as f64 / 1000.0; self.finish(desk, now, Player::Stops); self.tell(desk, if self.in_room() { "local" } else { "back" }, at, notice, 0) }
    /// Ends Silo's session, once, with the last place.
    fn finish(&mut self, desk: &mut Desk, now: u64, player: Player) {
        if std::mem::replace(&mut self.over, true) { return }
        if let Some(ticket) = self.timing {
            let step = if self.order.is_some() { Step::Stop } else {
                Step::Refused(match self.start_reason {
                    "start_watch" => Reason::Watch,
                    "start_audio_missing" => Reason::MissingAudio,
                    "start_cancelled" => Reason::Cancelled,
                    "start_cannot" => Reason::Cannot,
                    "start_reject_file" => Reason::Rejected,
                    "start_no_plan" => Reason::NoPlan,
                    _ => Reason::Unknown,
                })
            };
            ticket.mark(step);
        }
        if self.order.is_none() { desk.log(self.start_reason); }
        self.retire_captions(desk);
        // Back also removes the job's timer. Bound the outstanding start
        // and any expired copy together while the original run can clean up.
        if let Some(job) = self.job.as_ref().filter(|j| self.recovery.is_some() && matches!(j.ask, Ask::Start)) {
            if let Some(id) = job.asking { desk.retire_request(id, &job.attempt) }
        }
        let cleanup_until = self.recovery.as_ref().map(|_| now.saturating_add(super::desk::STOP_BUDGET));
        self.clear_recovery(desk);
        desk.finished(self.who.n);
        let reader = match player {
            Player::Stops => desk.stop_player(),
            Player::Waits => { desk.close_at = Some(now + HANDOVER); None }
            Player::Gone => None,
        };
        self.control.close(desk);
        if let Some(mut active) = self.active.take() {
            desk.stop_until(&self.who, &mut active, self.bookmark(), now, cleanup_until, reader)
        }
    }
    fn tell(&self, desk: &mut Desk, how: &str, at: f64, notice: Option<&str>, count: u64) {
        desk.page(self.over_message(how, at, notice, count));
    }
    fn over_message(&self, how: &str, at: f64, notice: Option<&str>, count: u64) -> Value {
        let at = self.unplayed_resume.unwrap_or(at);
        let at = match Parts::of(&self.watch, &self.file) {
            None => at,
            Some(parts) => self.resume.map(|(saved, _)| saved).or_else(|| parts.clock(at).map(|p| p.0))
                .or_else(|| num(&self.watch["user_data"]["position_seconds"])).unwrap_or_default(),
        };
        json!({ "is": "over", "n": self.who.n, "how": how, "at": at, "notice": notice, "count": count })
    }
    /// The original files of this cut, before any adaptation for playback.
    pub fn files(&self) -> Vec<&Value> {
        let playing = id(&self.file["file_id"]);
        let mut files = match Parts::of(&self.watch, &self.file) {
            Some(parts) => parts.files(parts.index),
            None => pick::editions(&self.watch).into_iter().find(|e| e.files.iter().any(|f| id(&f["file_id"]) == playing)).map_or(Vec::new(), |e| e.files),
        };
        files.retain(|f| !order::needs_another(&self.open, f));
        if files.len() > 1 { files } else { Vec::new() }
    }
}
