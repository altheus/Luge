//! **Films ordered by Spool's web app**: the switch that makes this process a player and nothing
//! else, and the addresses of the film that plays.
//!
//! Addresses and headers stay in here. The rest of the player names the film
//! [`FILM_URL`] and its other files by [`key`], so neither can reach a log or a screen.
use plx_net::range_io::parallel::{fetch, Config, ParallelFactory, RenewableLink};
pub use spool_handoff::{Audio, DolbyVision, Layer, Subtitle, SubtitleSource};
use spool_handoff::{Delivery, Link, Order, Settings, SubtitleLook, Title, UpNext, Video, Words};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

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
    playlist: Option<String>,
    link: Arc<RenewableLink>,
    files: Vec<(String, Link)>,
    /// The order's name of each subtitle with a file of its own, and its [`key`].
    subtitles: Vec<(String, String)>,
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
}

/// What the web app says about the film, ready to show. A field it left out is empty.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct About {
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

pub fn about_of(order: &Order) -> About {
    let picture = |file, link: &Option<Link>| named(&order.id, file, link.clone()).map(|(key, _)| key).unwrap_or_default();
    About {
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
        audio: order.audio.clone(),
        subtitles: order.subtitles.clone(),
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
        id, title, loading, media: Link::default(), delivery: Delivery::File, container: String::new(), bitrate_kbps: 0, duration_ms: None, start_ms: 0,
        video: Video::default(), audio: Vec::new(), selected_audio: None, subtitles: Vec::new(), selected_subtitle: None, chapters: Vec::new(),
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
    let link = Arc::new(RenewableLink::for_film(order.media.url.0.clone(), headers(&order.media), order.media.monitor_node));
    let mut about = about_of(order);
    // The order of a title that was announced: its screen goes on.
    if let Some(before) = film().as_ref().filter(|f| f.id == order.id) {
        about.wash = before.about.wash.clone();
    }
    let new = Film {
        playlist: (order.delivery == Delivery::Hls).then(|| order.media.url.0.clone()),
        link, files: files(order), subtitles: own_files(order), waiting: false, answers: 0, closed: false, up_next: order.up_next,
        id: order.id.clone(), about: Arc::new(about), cast: None, asks_cast: false,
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
    *NOTICE.lock().unwrap_or_else(|e| e.into_inner()) = Some((message, Instant::now()));
}

pub fn notice() -> Option<String> {
    if !on() {
        return None;
    }
    let notice = NOTICE.lock().unwrap_or_else(|e| e.into_inner());
    notice.as_ref().filter(|(_, since)| since.elapsed() < NOTICE_TIME).map(|(text, _)| text.clone())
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
