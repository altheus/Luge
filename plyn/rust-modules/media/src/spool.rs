//! **Films ordered by Spool's web app**: the switch that makes this process a player and nothing
//! else, and the addresses of the film that plays.
//!
//! Addresses and headers stay in here. The rest of the player names the film
//! [`FILM_URL`] and its other files by [`key`], so neither can reach a log or a screen.
use plx_net::range_io::parallel::{fetch, Config, ParallelFactory, RenewableLink};
pub use spool_handoff::{Audio, DolbyVision, Layer, SignalDelivery, SignalRate, SourceSignal, Subtitle, SubtitleSource};
use spool_handoff::{Delivery, Link, Order, Settings, SubtitleLook, Title, UpNext, Video, Words};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

mod controls;
pub use controls::{note_auto_intro, note_jump, sleep_changed, sleep_press, sleep_state, solo_playback,
    take_undo, undo_epoch, undo_receipt, SleepChoice, SleepState, UndoReceipt};
pub(crate) use controls::{cancel_undo, feed_seek, uri_landing, uri_seek};
mod captions;
pub use captions::{accepts_saved, caption_event, caption_menu, caption_page, choose_caption, dismiss_captions,
    live_text, previewing, CaptionMenu, CaptionOffer, CaptionRow};
pub(crate) use captions::{live_source, replaces_primary};
mod paired;
pub use paired::{choose_secondary, ordered_secondary, poll_secondary, secondary_choices, temporary_subtitle, SecondaryChoices, SecondaryRow};
pub(crate) use paired::{embedded_order, upper_kind, owns_secondary, primary_kind, read_secondary, EmbeddedOrder, PrimaryKind};

/// Stands for the film wherever the player wants an address. It leads nowhere on purpose: a request
/// that reaches the network with it is a fault.
pub const FILM_URL: &str = "http://spool.invalid/film";
pub const PLAYLIST_URL: &str = "https://spool.invalid/film.m3u8";
const KEY: &str = "spool:";
/// More than any subtitle or picture needs.
const MAX_FILE: usize = 32 << 20;

static ON: AtomicBool = AtomicBool::new(false);
static FILM: Mutex<Option<Film>> = Mutex::new(None);
/// Something about [`FILM`]'s subtitle links changed.
static CHANGED: Condvar = Condvar::new();
static LOADING: Mutex<Option<Loading>> = Mutex::new(None);
static NOTICE: Mutex<Option<(String, Instant)>> = Mutex::new(None);
/// The viewer's settings, from the film's order. They stay until the next one.
static SETTINGS: Mutex<Option<Settings>> = Mutex::new(None);
/// The subtitle timing the viewer chose in the player, until [`new_timing`] takes it.
static TIMING: Mutex<Option<i32>> = Mutex::new(None);
const NOTICE_TIME: Duration = Duration::from_secs(6);

struct Film {
    autoplay: Option<(crate::route::RouteStartAttempt, bool)>,
    controls: controls::Controls,
    captions: captions::Captions,
    playlist: Option<String>,
    // (local P8.1 grant, viewer wants Dolby Vision), only for a P7 original.
    p7: Option<(bool, bool)>,
    p7_granted_at_open: bool,
    link: Arc<RenewableLink>,
    files: Vec<(String, Link)>,
    /// The order's name of each subtitle with a file of its own, and its [`key`].
    subtitles: Vec<(String, String)>,
    embedded: EmbeddedOrder,
    paired: Vec<usize>,
    upper: Vec<usize>,
    temporary_subtitle: bool,
    /// The server refused a subtitle's address, and its reader waits for a new one.
    waiting: bool,
    /// How many answers there were to that, new addresses or none.
    answers: u32,
    closed: bool,
    up_next: Option<UpNext>,
    id: String,
    about: Arc<About>,
    cast: Option<Arc<Vec<Person>>>,
    /// Info is open and has no cast to show, until [`wants_cast`] takes it.
    asks_cast: bool,
    /// Owned by this film, so a replacement or a closed order can never inherit it.
    subtitle_notice: Option<(String, Instant)>,
}

/// What the web app says about the film, ready to show. A field it left out is empty.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct About {
    /// Local timing grant only. Never read from or written to the wire.
    pub timing: Option<plx_base::diag::timing::Ticket>,
    /// The order's own name, which the announcement of its title had too.
    pub id: String,
    pub words: Words,
    /// An episode's own name, and `S2:E4` or its air date. A film has neither.
    pub episode: String,
    pub code: String,
    /// The [`key`] of the film's or the show's name as a picture.
    pub logo: String,
    /// The [`key`] of the wide picture to show while the film loads.
    pub backdrop: String,
    /// What to say meanwhile, one after the other. The first is on the web app's screen already.
    pub loading: Vec<String>,
    /// The backdrop's ThumbHash, until the picture is there. Empty: none.
    pub wash: String,
    /// Nothing moves or fades that doesn't have to.
    pub reduce_motion: bool,
    pub video: Video,
    pub audio: Vec<Audio>,
    pub subtitles: Vec<Subtitle>,
}

impl About {
    /// A process-local grant is never restored from an external order.
    pub fn timing(&self) -> Option<plx_base::diag::timing::Ticket> { self.timing }

    /// What to say of the sound track the player calls `id` ([`crate::route::cur_audio_sid`]).
    pub fn audio_words(&self, id: i64) -> &str {
        self.sound(id).map_or("", |a| a.words.as_str())
    }

    /// That track itself.
    pub fn sound(&self, id: i64) -> Option<&Audio> {
        self.audio.get(crate::route::silo::audio_place(id)?)
    }

    /// The subtitle the player calls `id` ([`crate::route::cur_sub_sid`]). Nothing for off.
    pub fn subtitle(&self, id: i64) -> Option<&Subtitle> {
        self.subtitles.get(crate::route::silo::subtitle_place(id)?)
    }
}

/// Where a film's start is, from what really happened: nothing here runs on a timer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Loading {
    /// The web app still asks the server for the film.
    Order,
    /// The film's file and the television's decoder open.
    Opening,
    /// How much of what the first picture needs is there, in thousandths.
    Filling(u16),
}

/// One of the film's cast. `photo` is a [`key`]; it and `role` can be empty.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Person {
    pub name: String,
    pub role: String,
    pub photo: String,
}

impl Film {
    fn answered(&mut self) {
        self.waiting = false;
        self.answers += 1;
        CHANGED.notify_all();
    }
}

/// From now on this process plays Spool's orders only, and no other request leaves it.
pub fn turn_on() {
    ON.store(true, Ordering::Release);
    plx_net::net::seal();
}

pub fn on() -> bool {
    plx_base::flavor::SPOOL_ONLY || ON.load(Ordering::Acquire)
}

/// The switch alone, on until this is dropped. Hold `plx_base::testlock::serial()`.
#[cfg(test)]
pub struct OnForTest(());

#[cfg(test)]
impl OnForTest {
    pub fn new() -> OnForTest {
        ON.store(true, Ordering::Release);
        OnForTest(())
    }
}

#[cfg(test)]
impl Drop for OnForTest {
    fn drop(&mut self) {
        ON.store(false, Ordering::Release);
    }
}

fn film() -> MutexGuard<'static, Option<Film>> {
    FILM.lock().unwrap_or_else(|e| e.into_inner())
}

/// The film's own name for one of its small files.
#[derive(Clone, Copy, Debug)]
pub enum File {
    Poster,
    Logo,
    Backdrop,
    Previous,
    Next,
    Chapter(usize),
    Subtitle(usize),
    Person(usize),
}

/// What the player calls `file` of the order `id`.
pub fn key(id: &str, file: File) -> String {
    format!("{KEY}{id}:{file:?}")
}

pub fn is_key(key: &str) -> bool {
    key.starts_with(KEY)
}

fn headers(link: &Link) -> Vec<String> {
    link.headers.iter().map(|(name, value)| format!("{name}: {}", value.0)).collect()
}

fn files(order: &Order) -> Vec<(String, Link)> {
    let near = |n: &Option<spool_handoff::Neighbour>| n.as_ref().and_then(|n| n.title.poster.clone());
    let one = [
        (File::Poster, order.title.poster.clone()),
        (File::Logo, order.title.logo.clone()),
        (File::Backdrop, order.title.backdrop.clone()),
        (File::Previous, near(&order.previous)),
        (File::Next, near(&order.next)),
    ];
    let chapters = order.chapters.iter().enumerate().map(|(i, c)| (File::Chapter(i), c.image.clone()));
    let subtitles = order.subtitles.iter().enumerate().map(|(i, s)| (File::Subtitle(i), match &s.source {
        SubtitleSource::Link { link } => Some(link.clone()),
        SubtitleSource::File { .. } => None,
    }));
    one.into_iter().chain(chapters).chain(subtitles)
        .filter_map(|(file, link)| named(&order.id, file, link))
        .collect()
}

/// A small file and its [`key`], when there is one.
fn named(id: &str, file: File, link: Option<Link>) -> Option<(String, Link)> {
    Some((key(id, file), link.filter(|l| !l.url.0.is_empty())?))
}

// Number collisions in the displayed text once, before a second-track menu
// can hide the primary. Keep both the order and the actual stream keys intact.
fn distinguish<'a>(rows: impl Iterator<Item = ((&'a str, &'a str, &'a str), &'a mut String)>) {
    let mut groups = BTreeMap::new();
    for (key, field) in rows {
        groups.entry(key).or_insert_with(Vec::new).push(field);
    }
    for group in groups.into_values().filter(|g| g.len() > 1) {
        for (i, field) in group.into_iter().enumerate() {
            let number = plx_os::i18n::msg::widgets_tracks_track_ordinal(i as i64 + 1);
            if field.is_empty() {
                field.push_str(&number);
            } else {
                field.insert_str(0, &format!("{number} · "));
            }
        }
    }
}

pub fn about_of(order: &Order) -> About {
    let picture = |file, link: &Option<Link>| named(&order.id, file, link.clone()).map(|(key, _)| key).unwrap_or_default();
    let mut audio = order.audio.clone();
    let mut subtitles = order.subtitles.clone();
    distinguish(order.audio.iter().zip(&mut audio).filter(|(a, _)| !a.row.is_empty())
        .map(|(a, shown)| ((a.row.as_str(), "", ""), &mut shown.row)));
    distinguish(order.subtitles.iter().zip(&mut subtitles).filter(|(s, _)| !s.name.is_empty())
        .map(|(s, shown)| ((s.name.as_str(), s.second.as_str(), s.detail.as_str()), &mut shown.second)));
    About {
        timing: order.timing.map(plx_base::diag::timing::Ticket::from_order),
        id: order.id.clone(),
        words: order.words.clone(),
        episode: order.title.episode.clone(),
        code: order.title.code.clone(),
        logo: picture(File::Logo, &order.title.logo),
        backdrop: picture(File::Backdrop, &order.title.backdrop),
        loading: order.loading.clone(),
        wash: String::new(),
        reduce_motion: order.settings.as_ref().is_some_and(|s| s.reduce_motion),
        video: order.video.clone(),
        audio,
        subtitles,
    }
}

fn own_files(order: &Order) -> Vec<(String, String)> {
    order.subtitles.iter().enumerate()
        .filter(|(_, s)| matches!(s.source, SubtitleSource::Link { .. }))
        .map(|(i, s)| (s.id.clone(), key(&order.id, File::Subtitle(i))))
        .collect()
}

/// The viewer's settings from here on. Before the film is planned: they reach the plan too.
pub fn follow(settings: Option<Settings>) {
    *SETTINGS.lock().unwrap_or_else(|e| e.into_inner()) = settings;
    *TIMING.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

fn setting<T>(read: impl FnOnce(&Settings) -> T) -> Option<T> {
    if !on() {
        return None;
    }
    SETTINGS.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(read)
}

/// `None` in all of these: the player's own setting counts.
pub fn dolby_vision() -> Option<bool> {
    setting(|s| s.dolby_vision)
}

pub fn skip_ns(forward: bool) -> Option<i64> {
    setting(|s| if forward { s.skip_forward_ms } else { s.skip_back_ms }).filter(|ms| *ms > 0).map(|ms| i64::from(ms) * 1_000_000)
}

pub fn subtitle_timing_ms() -> Option<i32> {
    setting(|s| s.subtitle_timing_ms)
}

pub fn subtitle_look() -> Option<SubtitleLook> {
    setting(|s| s.subtitle_look).flatten()
}

/// The viewer moved the subtitles. A film that starts again keeps it.
pub fn note_timing(ms: i64) {
    let ms = ms.clamp(i32::MIN as i64, i32::MAX as i64) as i32;
    if let Some(settings) = SETTINGS.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        settings.subtitle_timing_ms = ms;
    }
    *TIMING.lock().unwrap_or_else(|e| e.into_inner()) = Some(ms);
}

pub fn new_timing() -> Option<i32> {
    TIMING.lock().unwrap_or_else(|e| e.into_inner()).take()
}

/// A picture that is on the graphics side already, with its size.
pub type Still = (u32, f32, f32);
static STILL: Mutex<Option<Still>> = Mutex::new(None);

/// What the screen before the start screen shows, when both are this program's: the start screen begins with it
/// instead of black. It has to stay there until this is `None` again.
pub fn set_still(still: Option<Still>) {
    *STILL.lock().unwrap_or_else(|e| e.into_inner()) = still;
}
pub fn still() -> Option<Still> {
    *STILL.lock().unwrap_or_else(|e| e.into_inner())
}

/// An order with nothing to play: what is known of a title while the server is asked for it.
pub fn announced(id: String, title: Title, loading: Vec<String>) -> Order {
    Order {
        timing: None, id, title, loading, local_p81: false, local_audio: false, stereo_only: false, keep_audio: false, auto_audio: Vec::new(), subtitle_notice: None, picture_notice: None, try_fel: false, media: Link::default(), delivery: Delivery::File, container: String::new(), bitrate_kbps: 0, duration_ms: None, start_ms: 0,
        video: Video::default(), audio: Vec::new(), selected_audio: None, subtitles: Vec::new(), selected_subtitle: None, secondary_candidates: Vec::new(), embedded_primaries: Vec::new(), embedded_secondaries: Vec::new(), secondary_subtitle: None, secondary_settings: None, caption_tools: None, sleep: None, chapters: Vec::new(),
        markers: Vec::new(), previous: None, next: None, up_next: None, settings: None, words: Words::default(),
    }
}

/// Shows `order`, made by [`announced`], until the real one with its id comes.
pub fn announce(order: &Order, wash: Option<String>, reduce_motion: bool) {
    open(order);
    if let Some(film) = film().as_mut() {
        film.link.close();
        film.closed = true;
        let about = Arc::make_mut(&mut film.about);
        (about.wash, about.reduce_motion) = (wash.unwrap_or_default(), reduce_motion);
    }
}

/// Makes `order` the film that is read from here on. A reader of the film before it gives up.
pub fn open(order: &Order) {
    let paired = paired::candidates(order);
    let embedded = paired::embedded(order);
    let upper = paired::upper_places(order, &embedded);
    let mut eligible = paired.clone();
    eligible.extend_from_slice(&upper);
    crate::player::secondary::begin_order(order, &eligible);
    let link = Arc::new(RenewableLink::for_film(order.media.url.0.clone(), headers(&order.media), order.media.monitor_node));
    let mut about = about_of(order);
    // The order of a title that was announced: its screen goes on.
    if let Some(before) = film().as_ref().filter(|f| f.id == order.id) {
        about.wash = before.about.wash.clone();
    }
    let new = Film {
        autoplay: None,
        controls: controls::Controls::new(order.sleep),
        captions: captions::Captions::new(order.caption_tools.as_ref()),
        embedded, upper,
        paired, temporary_subtitle: false,
        // The native failure latch is reset by a fresh Load. The checked
        // order keeps its own choice through renewals and feed reopens.
        p7_granted_at_open: order.local_p81 && order.delivery == Delivery::File && !order.id.is_empty()
            && order.video.codec.eq_ignore_ascii_case("hevc"),
        p7: order.video.dolby_vision.filter(|d| order.delivery == Delivery::File
            && d.profile == 7 && d.enhancement_layer && matches!(d.bl_compat_id, 1 | 6))
            .map(|_| (order.local_p81, order.settings.as_ref().is_none_or(|s| s.dolby_vision))),
        playlist: (order.delivery == Delivery::Hls).then(|| order.media.url.0.clone()),
        link, files: files(order), subtitles: own_files(order), waiting: false, answers: 0, closed: false, up_next: order.up_next,
        id: order.id.clone(), about: Arc::new(about), cast: None, asks_cast: false,
        subtitle_notice: None,
    };
    let before = film().replace(new);
    // A retiring film's handle belongs to Retirement, even across a deferred stop.
    if let Some(before) = before.filter(|f| !f.closed) {
        before.link.close();
    }
    CHANGED.notify_all();
}

/// New addresses for the film that plays, and for subtitles by the order's name of them: whoever
/// reads goes on from where it was.
pub fn renew(media: &Link, subtitles: &BTreeMap<String, Link>) {
    if let Some(film) = film().as_mut().filter(|f| !f.closed) {
        film.link.renew_film(media.url.0.clone(), headers(media), media.monitor_node);
        for (id, key) in &film.subtitles {
            if let Some(link) = subtitles.get(id) {
                film.files.retain(|(k, _)| k != key);
                film.files.push((key.clone(), link.clone()));
            }
        }
        film.answered();
    }
}

/// The confirmed device preference belongs only to the mounted player attempt.
pub fn autoplay(ps: &crate::route::PlaybackSession) -> Option<(crate::route::RouteStartAttempt, bool)> {
    if !on() || ps.finished { return None }
    let attempt = ps.attempt_view().attempt()?;
    let guard = film();
    let f = guard.as_ref().filter(|f| !f.closed && crate::route::playing_key_is(ps, &f.id))?;
    f.autoplay.filter(|(shown, _)| *shown == attempt)
}

/// A pending preference is neither confirmed nor permission to start another item.
pub fn hold_autoplay(order: &str) {
    if let Some(f) = film().as_mut().filter(|f| !f.closed && f.id == order) {
        f.autoplay = None;
        if let Some(next) = &mut f.up_next { next.auto = false; }
    }
}

/// Sleep and attention rules can still disallow an automatic start.
pub fn publish_autoplay(order: &str, state: Option<(crate::route::RouteStartAttempt, bool, bool)>) -> bool {
    let mut guard = film();
    let Some(f) = guard.as_mut().filter(|f| !f.closed && f.id == order) else { return false };
    let Some(next) = &mut f.up_next else { return false };
    let before = (f.autoplay, next.auto);
    f.autoplay = state.map(|(attempt, enabled, effective)| {
        next.auto = effective;
        (attempt, enabled)
    });
    before != (f.autoplay, next.auto)
}

/// When and how to offer the next episode. `None`: the player's own way.
pub fn up_next() -> Option<UpNext> {
    if !on() {
        return None;
    }
    film().as_ref()?.up_next
}

/// `None`: nothing loads. A film that plays and waits for data is not a start.
pub fn loading() -> Option<Loading> {
    if !on() {
        return None;
    }
    *LOADING.lock().unwrap_or_else(|e| e.into_inner())
}

/// True when that is news.
pub fn set_loading(now: Option<Loading>) -> bool {
    std::mem::replace(&mut *LOADING.lock().unwrap_or_else(|e| e.into_inner()), now) != now
}

/// `None`: this film is not Spool's.
pub fn about() -> Option<Arc<About>> {
    if !on() {
        return None;
    }
    Some(film().as_ref()?.about.clone())
}

/// The film's cast in billing order, `None` until it is there. Asks for nothing: see [`ask_cast`].
pub fn cast() -> Option<Arc<Vec<Person>>> {
    if !on() {
        return None;
    }
    film().as_ref()?.cast.clone()
}

/// For Info and the pause screen, once each time one opens: the web app reads the cast, and the logo
/// the order had none of, then and never before.
pub fn ask_cast() {
    if let Some(film) = film().as_mut().filter(|f| f.cast.is_none()) {
        film.asks_cast = true;
    }
}

/// Info asked since the last time.
pub fn wants_cast() -> bool {
    film().as_mut().is_some_and(|f| std::mem::take(&mut f.asks_cast))
}

/// The answer. The first one stays: its photos may be on the screen. So does the order's own logo.
pub fn set_cast(order_id: &str, people: Vec<spool_handoff::Person>, logo: Option<Link>) {
    let mut film = film();
    let Some(film) = film.as_mut().filter(|f| f.id == order_id && f.cast.is_none()) else { return };
    let cast = people.into_iter().enumerate().map(|(i, person)| {
        let photo = named(order_id, File::Person(i), person.photo).map(|(key, link)| {
            film.files.push((key.clone(), link));
            key
        });
        Person { name: person.name, role: person.role, photo: photo.unwrap_or_default() }
    }).collect();
    film.cast = Some(Arc::new(cast));
    if film.about.logo.is_empty() {
        if let Some((key, link)) = named(order_id, File::Logo, logo) {
            film.files.push((key.clone(), link));
            Arc::make_mut(&mut film.about).logo = key;
        }
    }
    film.asks_cast = false;
}

/// The server refused the film's address, and its reader needs a new one.
pub fn link_refused() -> bool {
    film().as_ref().is_some_and(|f| f.link.refused())
}

/// Whether a node decision is outstanding and whether this order needs reopening.
pub fn observe_link(paused: bool, can_ask: bool) -> (bool, bool) {
    film().as_ref().map_or((false, false), |f| f.link.observe(paused, can_ask))
}

/// The same for a subtitle's address. The film plays on without it.
pub fn subtitle_refused() -> bool {
    film().as_ref().is_some_and(|f| f.waiting)
}

/// The outgoing film only. A stop may need another frame before it retires the reader.
#[derive(Default)]
pub struct Retirement(Option<Arc<RenewableLink>>);

impl Retirement {
    /// Wake subtitle waiters before their join. The media reader must see its owner's
    /// queue abort before link closure, or FFmpeg interprets cancellation as a cut.
    pub fn stop(&mut self, retire: impl FnOnce() -> bool) -> bool {
        if self.0.is_none() {
            crate::player::secondary::end_order();
            if let Some(old) = film().as_mut().filter(|f| !f.closed) {
                old.closed = true;
                old.answered();
                self.0 = Some(old.link.clone());
            }
        }
        // Never hold FILM across the subtitle or demux join.
        if !retire() { return false }
        if let Some(link) = self.0.take() { link.close(); }
        true
    }
}

/// No new address will come for a subtitle. The film goes on.
pub fn give_up_subtitle() {
    if let Some(film) = film().as_mut() {
        film.answered();
    }
}

/// Shows `message` over the film for a few seconds.
pub fn say(message: String) {
    let now = Instant::now();
    *NOTICE.lock().unwrap_or_else(|e| e.into_inner()) = Some((message, now));
    // A sound warning may arrive just after the first picture. Give the
    // displaced explanation a full turn, without reviving an expired one.
    if let Some((_, since)) = film().as_mut().and_then(|f| f.subtitle_notice.as_mut()) {
        if now < *since + NOTICE_TIME { *since = now + NOTICE_TIME; }
    }
}

/// Cancel the explanation both before activation and while the order opens.
pub fn cancel_subtitle_notice(order: &mut Order) {
    // Loading uses the same two lines on one line. An unrelated loading
    // sequence from another sender is still its own.
    let paired = order.subtitle_notice.take().is_some_and(|text|
        order.loading.len() == 1 && order.loading[0] == text.replace('\n', " "));
    if let Some(current) = film().as_mut().filter(|f| f.id == order.id && !f.closed) {
        current.subtitle_notice = None;
        if paired && current.about.loading == order.loading {
            Arc::make_mut(&mut current.about).loading.clear();
        }
    }
    if paired { order.loading.clear(); }
}

/// Only the first picture starts the reading time. A new subtitle selection
/// or a terminal failure cancels it without disturbing a sound or error notice.
pub fn subtitle_notice(order: &str, message: Option<String>) {
    let notice = message.map(|text| {
        let now = Instant::now();
        let other = NOTICE.lock().unwrap_or_else(|e| e.into_inner());
        (text, other.as_ref().map_or(now, |(_, since)| now.max(*since + NOTICE_TIME)))
    });
    if let Some(current) = film().as_mut().filter(|f| f.id == order && !f.closed) {
        current.subtitle_notice = notice;
    }
}

pub fn notice() -> Option<String> {
    notice_at(Instant::now())
}

fn notice_at(now: Instant) -> Option<String> {
    if !on() {
        return None;
    }
    let visible = |(_, since): &&(String, Instant)| now >= *since && now < *since + NOTICE_TIME;
    if let Some((text, _)) = NOTICE.lock().unwrap_or_else(|e| e.into_inner()).as_ref().filter(visible) {
        return Some(text.clone());
    }
    let guard = film();
    let current = guard.as_ref().filter(|f| !f.closed)?;
    current.subtitle_notice.as_ref().filter(visible).map(|(text, _)| text.clone())
}

/// One of the film's small files, by [`key`]. Blocks, for a subtitle whose address the server
/// refuses until there is an answer to that.
pub fn read_file(key: &str) -> Option<Vec<u8>> {
    let find = |f: &Film| Some((f.files.iter().find(|(k, _)| k == key)?.1.clone(), f.answers));
    let (link, answers) = find(film().as_ref()?)?;
    let status = match fetch(&link.url.0, headers(&link), MAX_FILE) {
        Ok(bytes) => return Some(bytes),
        Err(status) => status,
    };
    crate::player::log(&format!("spool: a file of the film did not come: HTTP {status}"));
    if !matches!(status, 401 | 403 | 404 | 410) {
        return None;
    }
    let link = new_link(key, answers)?;
    fetch(&link.url.0, headers(&link), MAX_FILE)
        .map_err(|status| crate::player::log(&format!("spool: nor from its new address: HTTP {status}")))
        .ok()
}

/// Waits for an answer to the refusal of the subtitle `key`, unless there was one since `answers`.
fn new_link(key: &str, answers: u32) -> Option<Link> {
    let mut film = film();
    loop {
        // Another film has other keys, so this ends when it is replaced.
        let f = film.as_mut().filter(|f| !f.closed && f.subtitles.iter().any(|(_, k)| k == key))?;
        if f.answers != answers {
            return Some(f.files.iter().find(|(k, _)| k == key)?.1.clone());
        }
        f.waiting = true;
        film = CHANGED.wait(film).unwrap_or_else(|e| e.into_inner());
    }
}

/// Orders name their own addresses, and [`ParallelFactory::link`] ignores all others.
struct OrderOnly;
impl plx_net::range_io::UrlAuthorizer for OrderOnly {
    fn allows(_: &str) -> bool {
        false
    }
}

/// Only the demux transport sees the signed address. Its HTTP reader
/// confines all playlist requests and redirects to the original TLS origin.
pub fn playlist() -> Option<String> {
    film().as_ref().filter(|f| !f.closed)?.playlist.clone()
}

/// Snapshotted at worker creation. A closed film cannot lend its permission.
pub fn p7_open() -> (Option<(bool, bool)>, bool) {
    let guard = film();
    let Some(f) = guard.as_ref().filter(|f| !f.closed) else { return (None, false) };
    (f.p7, f.p7 == Some((true, true)) && f.p7_granted_at_open)
}

#[cfg(test)]
fn p7_choice() -> Option<(bool, bool)> { p7_open().0 }

struct PlaylistOnly;
impl plx_net::range_io::UrlAuthorizer for PlaylistOnly {
    fn allows(url: &str) -> bool {
        use plx_net::net::origin::Origin;
        let Some(master) = playlist() else { return false };
        let origin = |s: &str| Origin::parse_connection(s, 443);
        url.starts_with("https://") && origin(url).is_some_and(|o| Some(o) == origin(&master))
    }
}

/// What reads the film: its order's address and nothing else.
pub(crate) fn range_factory(config: Config) -> Arc<dyn plx_net::range_io::RangeFactory> {
    let link = film().as_ref().map(|f| f.link.clone()).unwrap_or_else(|| Arc::new(RenewableLink::new(String::new(), Vec::new())));
    if playlist().is_some() {
        return Arc::new(ParallelFactory::<PlaylistOnly> { config, plain: plx_net::range_io::AuthorizingRangeFactory::new(), link: Some(link) })
    }
    Arc::new(ParallelFactory::<OrderOnly> { config, plain: plx_net::range_io::AuthorizingRangeFactory::new(), link: Some(link) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn autoplay_is_bound_to_the_mounted_attempt_and_the_effective_rule() {
        use crate::{player::attempt_view::Backend, route::{PlaybackSession, RouteStartAttempt}};
        let _lock = plx_base::testlock::serial();
        let _on = OnForTest::new();
        let mut ps = PlaybackSession::IDLE;
        let attempt = RouteStartAttempt::fixture();
        ps.begin_attempt_view(attempt, Backend::Feed);
        crate::route::seed_queue_for_test(&mut ps, "one", vec![], None);
        let mut order = announced("one".into(), Default::default(), vec![]);
        order.up_next = Some(UpNext { auto: false, before_end_ms: 30_000 });
        open(&order);
        assert!(autoplay(&ps).is_none());
        assert!(!publish_autoplay("old", Some((attempt, true, true))));
        assert!(publish_autoplay("one", Some((attempt, true, false))));
        assert_eq!(autoplay(&ps), Some((attempt, true)));
        assert!(!up_next().unwrap().auto);
        assert!(publish_autoplay("one", Some((attempt, true, true))));
        assert!(up_next().unwrap().auto);
        ps.begin_attempt_view(RouteStartAttempt::fixture_n(2), Backend::Feed);
        assert!(autoplay(&ps).is_none());
        assert!(publish_autoplay("one", None));
    }

    #[test]
    fn each_file_of_an_order_has_a_name_that_tells_nothing() {
        let spool_handoff::Command::Play { order } = serde_json::from_str(include_str!("../../../../handoff/examples/order.json")).unwrap() else {
            panic!("the example plays something")
        };
        let files = files(&order);
        assert!(!files.is_empty());
        for (name, link) in &files {
            assert!(is_key(name) && !name.contains("http") && !name.contains(&link.url.0));
        }
        let names: std::collections::HashSet<_> = files.iter().map(|f| &f.0).collect();
        assert_eq!(names.len(), files.len());
    }

    #[test]
    fn p7load_choice_belongs_only_to_the_open_file() {
        let _serial = plx_base::testlock::serial();
        let _on = OnForTest::new();
        let spool_handoff::Command::Play { mut order } =
            serde_json::from_str(include_str!("../../../../handoff/examples/order.json")).unwrap()
        else { panic!("expected a play order") };
        for (local, enabled) in [(true, true), (true, false), (false, false), (false, true)] {
            order.local_p81 = local;
            order.settings.as_mut().unwrap().dolby_vision = enabled;
            open(&order);
            assert_eq!(p7_open(), (Some((local, enabled)), local && enabled));
            let mut retiring = Retirement::default();
            assert!(!retiring.stop(|| false));
            assert_eq!(p7_open(), (None, false));
            assert!(retiring.stop(|| true));
        }
        order.video.dolby_vision = None;
        order.local_p81 = true;
        open(&order);
        assert_eq!(p7_choice(), None);
        assert!(Retirement::default().stop(|| true));
        film().take();
    }

    #[test]
    fn the_viewers_settings_hold_until_the_next_order() {
        let _serial = plx_base::testlock::serial();
        let spool_handoff::Command::Play { order } = serde_json::from_str(include_str!("../../../../handoff/examples/order.json")).unwrap() else {
            panic!("the example plays something")
        };
        let settings = order.settings.clone().expect("the example has settings");
        follow(Some(settings.clone()));
        assert_eq!(skip_ns(true), None, "another flavour of the player keeps its own");
        let on = OnForTest::new();
        assert_eq!(skip_ns(true), Some(i64::from(settings.skip_forward_ms) * 1_000_000));
        assert_eq!(skip_ns(false), Some(i64::from(settings.skip_back_ms) * 1_000_000));
        assert_eq!(dolby_vision(), Some(settings.dolby_vision));
        assert_eq!(new_timing(), None, "Spool's own timing isn't news to it");
        crate::player::forget_subtitle_offset();
        assert_eq!(crate::player::subtitle_offset_ms(), i64::from(settings.subtitle_timing_ms));
        note_timing(750);
        assert_eq!((new_timing(), new_timing(), subtitle_timing_ms()), (Some(750), None, Some(750)));
        follow(None);
        assert_eq!((skip_ns(true), dolby_vision(), subtitle_timing_ms()), (None, None, None));
        crate::player::forget_subtitle_offset();
        assert_eq!(crate::player::subtitle_offset_ms(), 0);
        drop(on);
    }

    #[test]
    fn only_identical_visible_tracks_get_localized_numbers_in_file_order() {
        let spool_handoff::Command::Play { mut order } =
            serde_json::from_str(include_str!("../../../../handoff/examples/order.json")).unwrap()
        else { panic!("the example plays something") };
        let mut first = order.subtitles[1].clone();
        first.id = "private-z".into();
        first.name = "French".into();
        first.second = "Festival".into();
        first.detail = "SRT · Downloaded".into();
        let mut last = first.clone();
        last.id = "private-a".into();
        let mut distinct = first.clone();
        distinct.id = "private-b".into();
        distinct.detail = "ASS".into();
        order.subtitles = vec![first, distinct, last];
        let row = order.audio[0].row.clone();
        order.audio[1].row = row.clone();
        let about = about_of(&order);
        for (i, n) in [(0, 1), (2, 2)] {
            let shown = about.subtitle(10_001 + i as i64).unwrap();
            let number = plx_os::i18n::msg::widgets_tracks_track_ordinal(n);
            assert_eq!(shown.id, order.subtitles[i].id);
            assert_eq!(shown.name, "French");
            assert_eq!(shown.second, format!("{number} · Festival"));
            assert_eq!(shown.detail, "SRT · Downloaded");
            assert_eq!(order.subtitles[i].second, "Festival");
            assert_eq!(order.subtitles[i].detail, "SRT · Downloaded");
            let audio = about.sound(n).unwrap();
            assert_eq!(audio.id, order.audio[n as usize - 1].id);
            assert_eq!(audio.row, format!("{number} · {row}"));
        }
        assert_eq!(about.subtitle(10_002).unwrap().detail, "ASS");
        assert_eq!(about.subtitle(10_002).unwrap().second, "Festival");

        // The menu elides the tail of the second line. Keep the ordinal first,
        // even when a release is long or the file supplied no second line.
        for release in ["", "Festival international du film · version longue sous-titrée pour malentendants"] {
            for track in &mut order.subtitles { track.second = release.into(); }
            let about = about_of(&order);
            for (i, n) in [(0, 1), (2, 2)] {
                let shown = about.subtitle(10_001 + i).unwrap();
                let number = plx_os::i18n::msg::widgets_tracks_track_ordinal(n);
                let expected = if release.is_empty() { number.to_string() } else { format!("{number} · {release}") };
                assert_eq!(shown.second, expected);
                assert_eq!(shown.detail, "SRT · Downloaded");
            }
            assert_eq!(about.subtitle(10_002).unwrap().second, release);
        }
    }

    #[test]
    fn a_track_is_found_by_the_players_number_with_the_web_apps_words() {
        let spool_handoff::Command::Play { order } = serde_json::from_str(include_str!("../../../../handoff/examples/order.json")).unwrap() else {
            panic!("the example plays something")
        };
        let said = about_of(&order);
        assert_eq!([0, 1, 2, 3].map(|id| said.sound(id).map(|a| a.row.as_str())), [None, Some("English · TrueHD · 7.1 · Default"), Some(""), None]);
        let first = said.subtitle(10_001).unwrap();
        assert_eq!((first.name.as_str(), first.second.as_str(), first.detail.as_str()), ("English", "Signs & Songs", "PGS · Forced"));
        assert_eq!(said.subtitle(10_002).unwrap().name, "", "an older web app says nothing");
        assert!([i64::MIN, -1, 0, 1, 10_000, 10_003].iter().all(|&id| said.subtitle(id).is_none()), "off, and no track");
    }

    #[test]
    fn a_sound_warning_does_not_spend_the_subtitle_reading_time() {
        let _serial = plx_base::testlock::serial();
        let _on = OnForTest::new();
        open(&announced("one".into(), Title::default(), vec![]));
        for sound_first in [true, false] {
            if sound_first { say("Sound".into()); }
            subtitle_notice("one", Some("Unavailable".into()));
            if !sound_first { say("Sound".into()); }
            let start = NOTICE.lock().unwrap().as_ref().unwrap().1;
            let end = start + NOTICE_TIME;
            let samples = [end - Duration::from_millis(1), end, end + Duration::from_millis(5999), end + NOTICE_TIME].map(notice_at);
            *NOTICE.lock().unwrap() = None;
            subtitle_notice("one", None);
            assert_eq!(samples.each_ref().map(Option::as_deref), [Some("Sound"), Some("Unavailable"), Some("Unavailable"), None]);
        }
        Retirement::default().stop(|| true);
    }

    #[test]
    fn cancelling_before_picture_removes_only_the_associated_loading_words() {
        let _serial = plx_base::testlock::serial();
        let _on = OnForTest::new();
        for active in [false, true] {
            for related in [true, false] {
                let word = if related { "Unavailable. Off." } else { "Finding the film" };
                let mut order = announced("one".into(), Title::default(), vec![word.into()]);
                order.subtitle_notice = Some("Unavailable.\nOff.".into());
                if active { open(&order); }
                cancel_subtitle_notice(&mut order);
                if !active { open(&order); }
                assert!(order.subtitle_notice.is_none());
                assert_eq!(about().unwrap().loading.is_empty(), related, "already active: {active}");
                assert_eq!(about().unwrap().loading, order.loading);
                Retirement::default().stop(|| true);
            }
        }
    }

    #[test]
    fn lost_subtitle_explanation_belongs_to_one_open_film() {
        let _serial = plx_base::testlock::serial();
        let _on = OnForTest::new();
        let order = announced("one".into(), Title::default(), vec![]);
        open(&order);
        assert!(notice().is_none());
        subtitle_notice("other", Some("stale".into()));
        assert!(notice().is_none());
        subtitle_notice("one", Some("Unavailable".into()));
        let start = film().as_ref().unwrap().subtitle_notice.as_ref().unwrap().1;
        assert_eq!(notice_at(start + Duration::from_millis(5999)).as_deref(), Some("Unavailable"));
        assert!(notice_at(start + NOTICE_TIME).is_none());
        subtitle_notice("one", None);
        assert!(notice().is_none());
        subtitle_notice("one", Some("Unavailable".into()));
        open(&announced("two".into(), Title::default(), vec![]));
        assert!(notice().is_none());
        subtitle_notice("two", Some("Unavailable".into()));
        Retirement::default().stop(|| true);
        assert!(notice().is_none());
    }

    #[test]
    fn info_asks_for_the_cast_and_shows_what_the_order_says() {
        let _serial = plx_base::testlock::serial();
        let mut order: Order = serde_json::from_value(serde_json::json!({
            "id": "one", "media": {"url": "http://127.0.0.1:1/film"}, "delivery": "file", "video": {"codec": "h264"},
            "title": {"main": "A", "episode": "B", "code": "S2:E4", "logo": {"url": "http://127.0.0.1:1/logo"}},
            "audio": [{"id": "x", "ordinal": 0, "codec": "dts", "words": "DTS 5.1"}, {"id": "y", "ordinal": 1, "codec": "ac3"}],
            "words": {"picture": "4K"}
        })).unwrap();
        open(&order);
        assert!(about().is_none() && cast().is_none(), "another flavour of the player has none of it");
        let on = OnForTest::new();
        let said = about().unwrap();
        assert_eq!((said.words.picture.as_str(), said.episode.as_str(), said.code.as_str()), ("4K", "B", "S2:E4"));
        assert_eq!([0, 1, 2, 3].map(|id| said.audio_words(id)), ["", "DTS 5.1", "", ""]);
        let file = |key: &str| film().as_ref().unwrap().files.iter().find(|(k, _)| k == key).map(|(_, l)| l.url.0.clone());
        assert_eq!(file(&said.logo).as_deref(), Some("http://127.0.0.1:1/logo"));

        assert!(!wants_cast(), "not before Info opens");
        ask_cast();
        assert_eq!((wants_cast(), wants_cast()), (true, false));
        let people = |json| serde_json::from_value::<Vec<spool_handoff::Person>>(json).unwrap();
        let two = serde_json::json!([{"name": "P", "role": "Q", "photo": {"url": "http://127.0.0.1:1/p"}}, {"name": "R"}]);
        set_cast("another film", people(two.clone()), None);
        assert!(cast().is_none());
        ask_cast();
        let show = || Some(serde_json::from_value::<Link>(serde_json::json!({"url": "http://127.0.0.1:1/show"})).unwrap());
        set_cast("one", people(two), show());
        assert_eq!(file(&about().unwrap().logo).as_deref(), Some("http://127.0.0.1:1/logo"), "the order's own stays");
        assert!(!wants_cast(), "answered meanwhile");
        let shown = cast().unwrap();
        assert_eq!((shown.len(), shown[0].role.as_str(), shown[1].photo.as_str()), (2, "Q", ""));
        assert_eq!(file(&shown[0].photo).as_deref(), Some("http://127.0.0.1:1/p"));
        ask_cast();
        assert!(!wants_cast(), "it is there");

        order.id = "two".into();
        order.title.logo = None;
        open(&order);
        assert!(cast().is_none() && about().unwrap().logo.is_empty());
        set_cast("two", Vec::new(), show());
        assert_eq!(file(&about().unwrap().logo).as_deref(), Some("http://127.0.0.1:1/show"));
        *film() = None;
        drop(on);
    }

    /// The subtitle's reader waits, asks once, and reads from the new address. The film's is closed.
    #[test]
    fn a_refused_subtitle_waits_for_its_new_link() {
        let _serial = plx_base::testlock::serial();
        let order: Order = serde_json::from_value(serde_json::json!({
            "id": "one", "media": {"url": "http://127.0.0.1:1/film"}, "delivery": "file", "video": {"codec": "h264"},
            "title": {"main": "A"}, "audio": [], "subtitles": [{"id": "s", "codec": "subrip", "source": {"in": "link", "link": {"url": "http://127.0.0.1:1/old"}}}]
        })).unwrap();
        let link = |to: &str| Link { url: spool_handoff::Secret(to.into()), ..Default::default() };
        let key = key("one", File::Subtitle(0));
        let wait = |answer: &dyn Fn()| {
            open(&order);
            std::thread::scope(|s| {
                let reader = s.spawn(|| new_link(&key, 0));
                while !subtitle_refused() {
                    std::thread::yield_now();
                }
                answer();
                assert!(!subtitle_refused(), "asked once");
                reader.join().unwrap().map(|l| l.url.0)
            })
        };
        let new = BTreeMap::from([("s".to_owned(), link("new"))]);
        assert_eq!(wait(&|| renew(&link("film"), &new)).as_deref(), Some("new"));
        assert_eq!(wait(&|| { Retirement::default().stop(|| true); }), None);
        assert_eq!(wait(&|| open(&Order { id: "two".into(), ..order.clone() })), None);
        assert_eq!(new_link(&key, 0).map(|_| ()), None, "a file of a film that is gone");
        *film() = None;
    }
}
