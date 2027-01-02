//! Core-side owner of a native film. A closed film no longer accepts commands,
//! but its original sign-in belongs to it until Desk releases its final stop.
#[path = "../rooms/play.rs"]
mod room_play;
mod events;
#[cfg(feature = "player")]
mod end;
pub(crate) mod device_captions;
mod extras;
mod shuffle;
#[cfg(feature = "player")]
mod shelf;
mod loading;
mod phone;
mod title;
mod upper;
mod captions;
#[cfg(test)]
mod tests;

use super::{
    account::profile::childs_app, catalog::metadata::order_picture, client::{self, Session},
    details::{playback, Details}, library::cards::backdrop_url, prefs::local, tasks::Shared, ui::Ui,
};
use serde_json::{json, Value};
use plx_base::diag::timing::{Step, Ticket, TIMELINE};
use std::{cell::{Cell, RefCell}, collections::BTreeMap, future::{poll_fn, Future}, pin::pin, rc::Rc, task::Poll};

pub(crate) trait Host {
    #[cfg(feature = "player")]
    fn shelf_current(&self, _n: u64, _order: &str) -> bool { false }
    #[cfg(feature = "player")]
    fn autoplay_current(&self, _n: u64, _order: &str) -> bool { false }
    #[cfg(feature = "player")]
    fn shelf_origin(&self, _n: u64, _order: &str, _at_ms: u64) -> Option<(String, String, f64)> { None }
    fn film(&self, message: Value) -> Value;
    fn open_film(&self, message: Value, _ticket: Option<Ticket>) { self.film(message); }
    fn account_headers(&self, who: &Session) -> client::Result<Value>;
    fn details(&self) -> Details;
    fn opened(&self, n: u64, who: &Session, item_id: &str, snapshot: Value);
    fn closed(&self, n: u64, who: &Session);
    fn stopped(&self, n: u64, who: &Session);
    #[cfg(test)]
    fn left(&self, item: &Value, position: f64, watched: bool);
    fn outdate(&self, who: &Session);
    #[cfg(test)]
    fn settled(&self, ids: &[String]);
    fn log(&self, words: &str);
}

fn text(v: &Value) -> &str { v.as_str().unwrap_or_default() }
fn list(v: &Value) -> &[Value] { v.as_array().map(Vec::as_slice).unwrap_or_default() }

type Reading = Shared<Option<Rc<Value>>>;

struct Run {
    #[cfg(feature = "player")]
    return_origin: Option<shelf::Origin>,
    ticket: Option<Ticket>,
    shuffle: Option<super::details::shuffle::Shuffle>,
    room: Option<u64>,
    press: RefCell<std::collections::VecDeque<Value>>,
    n: u64,
    viewer: u64,
    #[cfg(feature = "player")]
    origin: end::Origin,
    who: Session,
    item: Value,
    choices: Value,
    cap: u32,
    watch: Reading,
    opening_subtitles: RefCell<Option<Shared<()>>>,
    closed: Shared<()>,
    #[cfg(feature = "player")]
    autoplay: Cell<Option<bool>>,
    facts: RefCell<String>,
    cast: RefCell<Option<Reading>>,
    next: RefCell<Option<Value>>,
    previous: RefCell<Option<Value>>,
    seen: RefCell<Value>,
    info: RefCell<phone::Info>,
    settle: Cell<bool>,
    captions: RefCell<captions::Screen>,
}

impl Run {
    fn id(&self) -> &str { text(&self.item["Id"]) }
    fn library(&self) -> Option<&str> { self.item["LibraryId"].as_str() }
}

#[derive(Default)]
struct Launch {
    #[cfg(feature = "player")]
    returning: bool,
    #[cfg(feature = "player")]
    return_origin: Option<shelf::Origin>,
    retry_of: Option<Ticket>,
    bound_retry: bool,
    copy_from: Option<u64>,
    recovery_used: bool,
    stereo_only: bool,
    retry_paused: bool,
    retry_bookmark: Option<f64>,
    shuffle: Option<super::details::shuffle::Shuffle>,
    room: Option<u64>,
    convert: bool,
    conversion_mix: Option<Value>,
    retry_caption: Option<u64>,
    local_audio: Option<(String, Value, Option<u64>)>,
    local_p81: Option<(String, Value)>,
    watch: Option<Value>,
    remote: Option<Value>,
    played: u64,
    goes_on: bool,
}

pub(crate) struct Play {
    #[cfg(feature = "player")]
    end: end::State,
    #[cfg(feature = "player")]
    shelf: RefCell<Option<shelf::Visit>>,
    room_end: RefCell<Option<(u64, String)>>,
    ui: Ui,
    host: Rc<dyn Host>,
    count: Cell<u64>,
    active: Cell<Option<u64>>,
    runs: RefCell<BTreeMap<u64, Rc<Run>>>,
}

impl Play {
    pub(crate) fn new(ui: Ui, host: Rc<dyn Host>) -> Rc<Self> {
        Rc::new(Self {
            #[cfg(feature = "player")]
            end: end::State::default(),
            #[cfg(feature = "player")]
            shelf: RefCell::default(),
            room_end: RefCell::default(), ui, host, count: Cell::new(0), active: Cell::new(None), runs: RefCell::default() })
    }

    fn on(&self) -> Option<Rc<Run>> { self.runs.borrow().get(&self.active.get()?).cloned() }
    fn owns(&self, run: &Run) -> bool {
        run.viewer == self.ui.viewer() && self.ui.client().check(&run.who).is_ok()
    }
    fn current(&self, run: &Run) -> bool { self.active.get() == Some(run.n) && self.owns(run) }

    // A close wakes outstanding metadata reads immediately. Dropping their
    // futures releases transport slots, including a pending cast fallback.
    // Native asks live separately so delayed starts always reach Desk.
    fn during(&self, run: &Run, job: impl Future<Output = ()> + 'static) {
        let signal = run.closed.clone();
        self.ui.spawn(async move {
            let mut closed = pin!(signal.wait());
            let mut work = pin!(job);
            poll_fn(|cx| {
                if closed.as_mut().poll(cx).is_ready() { Poll::Ready(()) }
                else { work.as_mut().poll(cx) }
            }).await;
        });
    }

    // A competing film that both opens and closes during a background
    // selection still owns that interaction. Never replace it on completion.
    pub(crate) fn idle_generation(&self) -> Option<u64> {
        // A closed run still owns its last position until Films confirms
        // stopped. A Home read started before then can return stale progress.
        (self.active.get().is_none() && self.runs.borrow().is_empty()).then(|| self.count.get())
    }

    pub(crate) fn playing(&self) -> Option<Session> {
        self.on().filter(|run| self.owns(run)).map(|run| run.who.clone())
    }

    pub(crate) fn start(self: &Rc<Self>, who: Session, item: Value, start: Value, choices: Value) {
        self.open(who, item, start, choices, Launch::default());
    }

    // Title pages already resolved the Watch used for the numeric position.
    // Re-reading it here could attach that position to a different copy.
    pub(crate) fn start_ready(self: &Rc<Self>, who: Session, item: Value, start: Value, choices: Value, watch: Value) {
        self.open(who, item, start, choices, Launch { watch: Some(watch), ..Launch::default() });
    }

    pub(crate) fn start_remote(self: &Rc<Self>, who: Session, item: Value, start: Value, choices: Value, remote: Value) {
        self.open(who, item, start, choices, Launch { remote: Some(remote), ..Launch::default() });
    }

    fn open(self: &Rc<Self>, who: Session, item: Value, start: Value, choices: Value, launch: Launch) {
        let Ok(cards) = self.ui.cards(&who) else { return };
        let Ok(heads) = self.host.account_headers(&who) else { return };
        // Direct starts, Next and remote launches can bypass the title page.
        if !launch.bound_retry && self.ui.watches().audio_blocked(&self.ui, &who, &item) { return }
        let display = cards.borrow().for_display(&item);
        let Some(mut title) = self.title(&who, &item, &Value::Null) else { return };
        title["backdrop"] = match order_picture(&display, &Value::Null) {
            Some(url) => url.into(),
            None => backdrop_url(&who, &display).into(),
        };
        let mut choices = choices;
        if choices.get("storedSubtitle").is_some() {
            // Only a local Details start can attest the file for this choice.
            if let Some(watch) = &launch.watch {
                let cap = self.ui.resolution_for(&who);
                let file = playback::select_playback_version(watch, &choices, cap);
                let requested = text(&choices["storedSubtitle"]["fileId"]);
                if who.temporary() || childs_app(who.fields()) || watch["content_id"] != item["Id"]
                    || text(&item["Id"]).is_empty() || requested.is_empty()
                    || !file.is_some_and(|f| f["file_id"] == requested
                        || f["file_id"].as_u64().is_some_and(|n| n.to_string() == requested)) {
                    choices.as_object_mut().unwrap().remove("storedSubtitle");
                    choices["subtitleOff"] = true.into();
                }
            } else if launch.convert || launch.local_p81.is_some() || launch.local_audio.is_some() {
                // Only the current run's verified local choice can reach this
                // callback. Recheck its file before fetching fresh watch data.
                let requested = text(&choices["storedSubtitle"]["fileId"]);
                if who.temporary() || childs_app(who.fields()) || requested.is_empty()
                    || requested != text(&choices["fileId"]) {
                    choices.as_object_mut().unwrap().remove("storedSubtitle");
                    choices["subtitleOff"] = true.into();
                }
            } else {
                choices.as_object_mut().unwrap().remove("storedSubtitle");
            }
        }
        #[cfg(feature = "player")]
        self.dismiss_end();
        let n = self.count.get() + 1;
        self.count.set(n);
        let info = phone::Info::new(&who, &item, self.ui.now());
        let ticket = if launch.remote.is_some() || !self.ui.debug_active() || !self.ui.debug_owner(&who) {
            None
        } else {
            match launch.retry_of {
                Some(old) => TIMELINE.retry(old),
                None => self.ui.debug_play(),
            }
        };
        let run = Rc::new(Run {
            #[cfg(feature = "player")]
            return_origin: launch.return_origin,
            ticket,
            #[cfg(feature = "player")]
            autoplay: Cell::new(None),
            #[cfg(feature = "player")]
            origin: end::Origin::new(&self.ui),
            room: launch.room, press: RefCell::default(),
            n, cap: self.ui.resolution_for(&who), who, item, choices, viewer: self.ui.viewer(),
            shuffle: launch.shuffle, captions: RefCell::default(),
            info: RefCell::new(info), settle: Cell::new(false), watch: Reading::default(), closed: Shared::default(),
            opening_subtitles: RefCell::default(),
            facts: RefCell::default(), cast: RefCell::default(), next: RefCell::default(),
            previous: RefCell::default(), seen: RefCell::default(),
        });
        if let Some(old) = self.on() { self.close(&old); }
        if self.count.get() != n || !self.owns(&run) { return }
        self.ui.set_theme_music(None);
        // A phone or device can start while the local title is still open.
        self.cancel_pending();
        self.runs.borrow_mut().insert(n, run.clone());
        self.active.set(Some(n));
        let fields = run.who.fields();
        let explicit = start.is_object();
        let reduced = local::motion_reduced(&self.ui.saved().store.borrow());
        let mut video = super::picture::selection(self.ui.video_settings(&run.who));
        if local::profile7_always(&self.ui.saved().store.borrow()) { video["always7"] = true.into(); }
        let mut message = json!({
            "video":video,
            "directOnly":local::local_direct_play(&self.ui.saved().store.borrow()) == "only",
            "do":"open", "n":n, "item":run.id(), "kind":run.item["Type"], "user":fields["userId"],
            "temporary":run.who.temporary(), "server":run.who.server(), "heads":heads,
            "app":{"version":include_str!("../../../brand/version").trim(), "agent":crate::APP.trim()},
            "title":title, "loading":loading::words(&display, childs_app(fields)),
            "reduce_motion":reduced, "guided":local::audio_guidance_on(), "explicit":explicit,
            "choices":run.choices, "cap":run.cap, "count":launch.played, "goes_on":launch.goes_on,
        });
        message["captionTools"] = self.caption_eligible(&run).into();
        message["upperPrefs"] = self.upper_seed(&run);
        if run.shuffle.is_some() { message["shuffle"] = true.into(); }
        if let Some(rev) = launch.room { message["room"] = rev.into(); }
        if let Some((file, mix, caption)) = launch.local_audio {
            message["localAudio"] = file.into();
            message["audioMix"] = mix;
            if let Some(n) = launch.copy_from { message["copyFrom"] = n.into(); }
            if launch.stereo_only { message["stereoOnly"] = true.into(); }
            if let Some(from) = caption { message["captionFrom"] = from.into(); }
        }
        if launch.recovery_used { message["recoveryUsed"] = true.into(); }
        if let Some(at) = launch.retry_bookmark { message["retryBookmark"] = at.into(); }
        if launch.retry_paused { message["retryPaused"] = true.into(); }
        if let Some((file, mix)) = launch.local_p81 {
            message["localP81"] = file.into();
            message["p81Mix"] = mix;
        }
        if let Some(from) = launch.retry_caption { message["captionFrom"] = from.into(); }
        if launch.convert {
            message["convert"] = true.into();
            if let Some(mix) = launch.conversion_mix { message["conversionMix"] = mix; }
        }
        #[cfg(feature = "player")]
        if launch.returning { message["returnToTitle"] = true.into(); }
        if !start.is_null() { message["start"] = if explicit { start["seek"].clone() } else { start }; }
        let local_audio = !launch.bound_retry && (launch.remote.is_none() || run.room.is_some()) && !launch.convert;
        if let Some(remote) = launch.remote { message["remote"] = remote; }
        for (key, value) in [("series_id", run.item.get("SeriesId")), ("profile", fields.get("profileId")),
            ("sleep", run.choices.get("sleep")), ("wash", display.get("BackdropThumbhash"))] {
            if let Some(value) = value { message[key] = value.clone(); }
        }
        // Resolve preferences against the very same opening rules as the
        // player. Keep account headers and private links out of this copy.
        let mut selection = json!({});
        for key in ["video", "cap", "room", "shuffle", "localAudio", "localP81", "convert"] {
            if let Some(value) = message.get(key) { selection[key] = value.clone(); }
        }
        if message["remote"].is_object() { selection["remote"] = json!({}); }
        let device_style = self.ui.device_caption_style_at_open(&run.who);
        self.host.open_film(message, ticket);
        if !self.current(&run) { return }
        let snapshot = self.native_snapshot(&run);
        if !self.current(&run) { return }
        self.host.opened(n, &run.who, run.id(), snapshot);
        let (play, mine) = (self.clone(), run.clone());
        self.during(&run, async move {
            if let Some(ticket) = mine.ticket { ticket.mark(Step::Request); }
            let watch = if !play.current(&mine) { None }
                else if let Some(ready) = launch.watch { Some(ready) }
                else if launch.bound_retry { playback::retry_watch(&play.ui, &mine.who, &mine.item).await.ok() }
                else { playback::get_watch_detail(&play.ui, &mine.who, &mine.item, false).await.ok() };
            if let Some(ticket) = mine.ticket { ticket.mark(Step::Answer); }
            let watch = watch.filter(|_| play.current(&mine)).map(Rc::new);
            mine.watch.finish(watch.clone());
            if !play.current(&mine) { return }
            if let Some(detail) = watch.as_deref() { mine.facts.replace(title::facts(detail, &mine)); }
            let mut message = json!({"do":"watch", "n":n, "watch":watch.as_deref()});
            if let Some(detail) = watch.as_deref().filter(|_| local_audio) {
                let saved = playback::audio::replay(&play.ui, &mine.who, &mine.item, detail, &mine.choices, &selection).await;
                if !play.current(&mine) { return }
                match saved {
                    Ok(playback::audio::Replay::Saved(file, at)) => {
                        message["savedAudioFile"] = file;
                        message["savedAudio"] = at.into();
                    }
                    Err(_) => message["audioUnavailable"] = true.into(),
                    Ok(playback::audio::Replay::Fallback { file, track, notice }) => {
                        message["fallbackFile"] = file;
                        message["fallbackAudio"] = track.into();
                        message["audioFallback"] = notice.into();
                    }
                    Ok(playback::audio::Replay::Auto) => {}
                }
            }
            play.host.film(message);
        });
        self.extras(&run, device_style);
    }

    fn close(&self, run: &Run) {
        if self.active.get() != Some(run.n) { return }
        #[cfg(feature = "player")]
        self.shelf.take();
        self.active.set(None);
        run.closed.finish(());
        // Unblock a pending choice and retire signed artwork on close.
        // Only native cleanup and viewer-scoped settlement still need the run.
        run.watch.finish(None);
        run.cast.take();
        run.seen.take();
        run.info.borrow_mut().clear();
        self.host.closed(run.n, &run.who);
    }

    fn cancel_pending(&self) {
        self.ui.cancel_pick_start();
        self.host.details().cancel_pending();
    }

    pub(crate) fn drop_play(&self, borrowed: bool) {
        if !borrowed {
            #[cfg(feature = "player")]
            self.dismiss_end();
            self.cancel_pending();
        }
        let Some(run) = self.on() else { return };
        if borrowed && !run.who.temporary() { return }
        self.drop_run(&run);
    }

    // Revocation ends control immediately. The exact loan still owns the
    // native film to be closed, even after playing() stops exposing it.
    pub(crate) fn drop_loan(&self, who: &Session) {
        let Some(run) = self.on() else { return };
        if run.who.temporary() && run.who.same_login(who) { self.drop_run(&run); }
    }

    fn drop_run(&self, run: &Run) {
        self.close(run);
        self.host.film(json!({"do":"drop", "n":run.n}));
        if !run.who.temporary() && self.owns(run) {
            self.ui.watches().invalidate(Some(run.id()));
            self.host.outdate(&run.who);
        }
    }

    pub(crate) fn forget(&self) {
        for run in self.runs.borrow().values() { run.settle.set(false); }
        self.drop_play(false);
    }
}

#[cfg(test)]
pub(crate) use tests::{recovery_launch, bookmark_page, borrowed_launch, saving_page};
#[cfg(test)]
pub(super) use tests::room_fixture;
