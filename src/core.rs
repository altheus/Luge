//! The core thread owns all page and account state. The drawing thread
//! sends typed actions. Workers return network and PIN results by ticket.
use crate::{
    action::Action, http, phones::Out, remote::Remote,
    runtime::{Driver, Native, PinReply, PinWork, Reply, Work}, silo, store::Store, view::*,
};
use serde_json::{json, Value};
#[cfg(feature = "player")]
use plxnative_modules::host::ShelfKind;

#[cfg(feature = "player")]
pub(crate) type AutoplaySave = std::sync::Weak<std::sync::OnceLock<Option<&'static str>>>;

#[cfg(feature = "player")]
type ShelfOffer = std::sync::RwLock<Option<(String, Option<ShelfKind>, Option<(u64, Arc<str>)>, Option<(bool, bool, u64)>)>>;
use std::collections::BTreeMap;
use std::rc::Rc;
use spool_handoff::{Command, Event};
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const ASKERS: usize = 6;

#[cfg(any(test, feature = "tv"))]
mod unlock;

// A menu or keyboard can prevent starting a film, but the viewer check
// must run as soon as the pages own the screen, even under a modal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Availability {
    Hidden,
    Player,
    Pages { free: bool },
}

impl Availability {
    pub(crate) fn profile_visibility(self) -> Action {
        Action::two("profileVisibility", self != Self::Hidden, matches!(self, Self::Pages { .. }))
    }
}

enum In {
    Action(Action),
    #[cfg(any(test, feature = "tv"))]
    AfterSetup(crate::runtime::SetupVisibility),
    Show(Open, usize, bool),
    ShowTitle(Open, usize, Option<String>),
    Foreground(Availability, Option<Sender<()>>, u64),
    ShutdownTheme(Sender<()>),
    Event(Event),
    #[cfg(feature = "player")]
    ReaderStopped { final_close: bool },
    Group(Value),
    #[cfg(feature = "player")]
    Retry(Value),
    #[cfg(feature = "player")]
    SetAutoplay(String, bool, crate::core::AutoplaySave),
    #[cfg(feature = "player")]
    DismissNext(String),
    #[cfg(feature = "player")]
    Shelf(plxnative_modules::host::ShelfRequest, PendingWork),
    Fetched(Recipient, Option<http::Answer>),
    Silo(u64, Value, bool),
    Pin(u64, PinReply),
    Socket(crate::socket::Event),
    Phone(Value),
}

impl In {
    // Polls are uncounted. Shelf requests own a guard even if the inbox is discarded.
    fn counted(&self) -> bool {
        match self {
            Self::Silo(_, _, true) => false,
            #[cfg(feature = "player")]
            Self::Shelf(..) => false,
            _ => true,
        }
    }
}

// Directory requests and page requests have separate ticket spaces.
enum Recipient { Phone(i64), Page(u64) }

enum Ask {
    Fetch { id: Recipient, method: &'static str, url: String, heads: String, body: String },
    Silo { id: u64, server: String, command: Value, poll: bool },
    Pin(u64, PinWork),
}

/// Never produce a PIN salt or a phone credential from a partial read.
pub fn random(count: usize) -> Option<String> {
    random_with(count, |bytes| getrandom::fill(bytes).ok())
}
fn random_with(count: usize, fill: impl FnOnce(&mut [u8]) -> Option<()>) -> Option<String> {
    if count > 1024 { return None }
    let mut bytes = vec![0; count];
    fill(&mut bytes)?;
    Some(bytes.iter().map(|b| format!("{b:02x}")).collect())
}
/// The time zone's name, "Europe/London": what TZ says, else where the television's clock file leads. Empty: neither says.
pub(crate) fn zone(said: Option<String>, mut file: std::path::PathBuf) -> String {
    let named = |s: &str| s.contains('/') && !s.starts_with('/');
    if let Some(s) = said.map(|s| s.trim_start_matches(':').to_string()).filter(|s| named(s)) { return s }
    for _ in 0..8 {
        if let Some((_, name)) = file.to_string_lossy().split_once("/zoneinfo/") { return name.trim_start_matches("posix/").into() }
        let Ok(to) = std::fs::read_link(&file) else { break };
        file = file.parent().map_or(to.clone(), |d| d.join(&to));
    }
    String::new()
}
/// Encode on the core thread, away from drawing. The player already uses this encoder.
/// A link that cannot fit still has the address and manual code on the page.
pub(crate) fn qr(text: &str) -> Vec<String> {
    use qrcodegen::{QrCode, QrCodeEcc};
    if text.is_empty() || text.len() > 7089 { return vec![] }
    let Ok(code) = QrCode::encode_text(text, QrCodeEcc::Medium) else { return vec![] };
    (0..code.size()).map(|y| (0..code.size()).map(|x| if code.get_module(x, y) { '1' } else { '0' }).collect()).collect()
}

#[derive(Clone)]
pub struct Core {
    tx: Sender<In>,
    #[cfg(feature = "player")]
    shelf_order: std::sync::Weak<ShelfOffer>,
    pub prompt: crate::prompt::Prompt,
}

/// Messages to the engine that aren't handled yet and requests without an answer.
static OPEN: AtomicUsize = AtomicUsize::new(0);
/// The engine has done all it was told, down to the last answer.
pub fn settled() -> bool { OPEN.load(SeqCst) == 0 }

impl Core {
    #[cfg(test)]
    pub(crate) fn fixture() -> Self {
        Self { tx: mpsc::channel().0, prompt: Default::default(),
            #[cfg(feature = "player")] shelf_order: Default::default() }
    }

    /// `store`: what the browser would hold in localStorage.
    /// `orders`: what it tells the player.
    pub fn start(mut store: Store, out: Sender<Message>, orders: Sender<Command>) -> Core {
        let (tx, rx) = mpsc::channel();
        let answers = tx.clone();
        let prompt = crate::prompt::Prompt::default();
        let shown = prompt.clone();
        #[cfg(feature = "player")]
        let published: Arc<ShelfOffer> = Arc::default();
        #[cfg(feature = "player")]
        let shelf_order = Arc::downgrade(&published);
        // The player may ask before the thread runs. Only restore preferences
        // after the active store and any required PIN check are ready.
        #[cfg(any(test, feature = "tv"))]
        let opening = store.opening.take();
        #[cfg(any(test, feature = "tv"))]
        if opening.is_none() { prepare(&mut store); }
        #[cfg(not(any(test, feature = "tv")))]
        prepare(&mut store);
        std::thread::Builder::new().name("core".into()).stack_size(1 << 20).spawn(move || {
            #[cfg(any(test, feature = "tv"))]
            let initial = if let Some(opening) = opening {
                let Some((loaded, events)) = startup(opening, &out, &rx) else { return };
                store = loaded;
                events
            } else { Vec::new() };
            #[cfg(not(any(test, feature = "tv")))]
            let initial = Vec::new();
            run(store, rx, initial, answers, out, orders, shown, #[cfg(feature = "player")] published)
        }).expect("the core's thread");
        Core { tx, prompt, #[cfg(feature = "player")] shelf_order }
    }
    pub(crate) fn shutdown_theme(&self) {
        let (done, wait) = mpsc::channel();
        enqueue(&self.tx, In::ShutdownTheme(done));
        let _ = wait.recv();
    }

    pub fn begin(&self) { self.action(Action::new("begin")); }

    pub fn start_action(&self, revision: u64, what: &str, with: Option<&str>) {
        let mut action = Action::two("startAction", revision, what);
        if let Some(value) = with { action.args.push(value.into()); }
        self.action(action);
    }
    pub fn action(&self, action: Action) { enqueue(&self.tx, In::Action(action)); }
    pub fn show(&self, open: &Open, depth: usize, returning: bool) {
        enqueue(&self.tx, In::Show(open.clone(), depth, returning));
    }
    pub fn show_title(&self, open: &Open, depth: usize, library: Option<String>) {
        enqueue(&self.tx, In::ShowTitle(open.clone(), depth, library));
    }
    pub fn event(&self, event: &Event) { enqueue(&self.tx, In::Event(event.clone())); }
    #[cfg(feature = "player")]
    pub(crate) fn reader_stopped(&self, final_close: bool) { enqueue(&self.tx, In::ReaderStopped { final_close }); }
    #[cfg(feature = "player")]
    pub fn foreground(&self, state: Availability, reply: Option<Sender<()>>) {
        let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        enqueue(&self.tx, In::Foreground(state, reply, at.as_millis() as u64));
    }
    #[cfg(feature = "player")]
    pub(crate) fn autoplay(&self, order: &str) -> Option<(bool, bool, u64)> {
        let owner = self.shelf_order.upgrade()?;
        let current = owner.try_read().ok()?;
        let (id, _, _, state) = current.as_ref()?;
        (id == order).then_some(*state).flatten()
    }
    #[cfg(feature = "player")]
    pub(crate) fn set_autoplay(&self, order: &str, enabled: bool, reply: crate::core::AutoplaySave) {
        enqueue(&self.tx, In::SetAutoplay(order.to_owned(), enabled, reply));
    }
    #[cfg(feature = "player")]
    pub(crate) fn dismiss_next(&self, order: &str) {
        enqueue(&self.tx, In::DismissNext(order.to_owned()));
    }
    #[cfg(feature = "player")]
    pub(crate) fn shelf_available(&self, order: &str) -> Option<ShelfKind> {
        // Drawing never waits on Core. Its last publisher disappearing also revokes the offer.
        let owner = self.shelf_order.upgrade()?;
        let current = owner.try_read().ok()?;
        let (id, kind, _, _) = current.as_ref()?;
        (id == order).then_some((*kind)?)
    }
    #[cfg(feature = "player")]
    pub(crate) fn return_offer(&self, order: &str) -> Option<(u64, Arc<str>)> {
        let owner = self.shelf_order.upgrade()?;
        let current = owner.try_read().ok()?;
        let (id, _, offer, _) = current.as_ref()?;
        (id == order).then(|| offer.clone()).flatten()
    }
    #[cfg(feature = "player")]
    pub(crate) fn shelf(&self, request: plxnative_modules::host::ShelfRequest) -> bool {
        self.tx.send(In::Shelf(request, PendingWork::new())).is_ok()
    }
    #[cfg(feature = "player")]
    pub fn retry(&self, offer: &plxnative_modules::host::Recovery) {
        enqueue(&self.tx, In::Retry(json!({"do":"retry", "n":offer.run,
            "order":offer.order, "generation":offer.generation})));
    }
    #[cfg(feature = "player")]
    pub fn group_press(&self, order: &str, press: Command) {
        let (name, seconds) = match press {
            Command::Pause => ("pause", None),
            Command::Resume => ("play", None),
            Command::Seek { to_ms } => ("seek", Some(to_ms as f64 / 1000.0)),
            _ => return,
        };
        enqueue(&self.tx, In::Group(json!({"order":order, "name":name, "seconds":seconds})));
    }
}

#[cfg(any(test, feature = "tv"))]
fn startup(opening: crate::store::cxgx::Opening, out: &Sender<Message>, rx: &Receiver<In>) -> Option<(Store, Vec<In>)> {
    let mut history = crate::runtime::SetupVisibility::default();
    let mut store = unlock::open(opening, out, rx, &mut history)?;
    prepare(&mut store);
    // Setup actions expire, but the latest visibility change still
    // owns the return decision. Run it after a fresh begin and
    // before newer events, using the ordinary settle/reply path.
    let mut foreground = None;
    while let Ok(event) = rx.try_recv() {
        if event.counted() { OPEN.fetch_sub(1, SeqCst); }
        if let In::Foreground(state, _, at) = &event {
            history.note(*state, *at);
            foreground = Some(event);
        }
    }
    let mut initial = vec![In::AfterSetup(history)];
    initial.extend(foreground);
    OPEN.fetch_add(initial.len(), SeqCst);
    Some((store, initial))
}

fn prepare(store: &mut Store) {
    follow(store.get(SETTINGS).as_deref());
    still(store.get(STILL).as_deref());
    store.observe(preference);
}

// Keep shutdown pending through reader retirement or delivery of a shelf request.
struct PendingWork;
impl PendingWork {
    fn new() -> Self { OPEN.fetch_add(1, SeqCst); Self }
}
impl Drop for PendingWork {
    fn drop(&mut self) { OPEN.fetch_sub(1, SeqCst); }
}

fn enqueue<T>(tx: &Sender<T>, event: T) {
    OPEN.fetch_add(1, SeqCst);
    if tx.send(event).is_err() { OPEN.fetch_sub(1, SeqCst); }
}

fn askers(answers: Sender<In>) -> Sender<Ask> {
    let (tx, rx) = mpsc::channel::<Ask>();
    let rx = Arc::new(Mutex::new(rx));
    for n in 0..ASKERS {
        let (rx, answers) = (rx.clone(), answers.clone());
        let work = move || loop {
            let next = rx.lock().unwrap().recv();
            let Ok(a) = next else { return };
            let result = match a {
                Ask::Fetch { id, method, url, heads, body } => In::Fetched(id, http::ask(method, &url, &heads, &body)),
                Ask::Silo { id, server, command, poll } => {
                    let answer = silo::run(&server, &command.to_string());
                    In::Silo(id, serde_json::from_str(&answer).unwrap_or_default(), poll)
                }
                Ask::Pin(id, work) => In::Pin(id, work.run()),
            };
            if answers.send(result).is_err() { return }
        };
        std::thread::Builder::new().name(format!("ask{n}")).stack_size(256 << 10).spawn(work).expect("an asker's thread");
    }
    tx
}

fn preference(key: &str, value: Option<&str>) {
    match key {
        STILL => still(value),
        SETTINGS => follow(value),
        _ => {}
    }
}

/// Reduce Motion on this television.
const STILL: &str = "luge-reduce-motion-v1";
fn still(value: Option<&str>) {
    let reduced = value == Some("1");
    crate::draw::set_reduced(reduced);
    plx_base::motion::set_reduced(reduced);
}

/// Force Audio Passthrough. The empty value means it has never been chosen.
static PASSTHROUGH: Mutex<String> = Mutex::new(String::new());
pub(crate) const SETTINGS: &str = "silo-webos-local-settings";
fn follow(settings: Option<&str>) {
    let all: serde_json::Value = settings.and_then(|s| serde_json::from_str(s).ok()).unwrap_or_default();
    *PASSTHROUGH.lock().unwrap() = all["player.force_audio_passthrough"].as_str().unwrap_or_default().into();
    #[cfg(feature = "player")]
    {
        use plxnative_modules::host::Passthrough::{Dts, DtsTrueHd};
        let choice = passthrough();
        plx_os::tv::receiver::insist(matches!(choice, Dts | DtsTrueHd), choice == DtsTrueHd);
    }
}
#[cfg(feature = "player")]
pub fn passthrough() -> plxnative_modules::host::Passthrough {
    use plxnative_modules::host::Passthrough::*;
    match PASSTHROUGH.lock().unwrap().as_str() { "" | "auto" => Auto, "dts" => Dts, "dts_truehd" => DtsTrueHd, _ => Off }
}

struct Loop {
    native: Native,
    driver: Driver,
    ask: Sender<Ask>,
    events: Sender<In>,
    pages: Sender<Message>,
    orders: Sender<Command>,
    timers: BTreeMap<(Instant, u64), ()>,
    socket: crate::socket::Socket,
    remote: Option<Remote>,
    retiring: Option<PendingWork>,
    #[cfg(feature = "player")]
    shelf_order: Arc<ShelfOffer>,
}

fn send_player_command(orders: &Sender<Command>, command: Command, stop_page_audio: impl FnOnce()) {
    if matches!(command, Command::Opening { .. } | Command::Play { .. } | Command::PlaySaved { .. }) {
        stop_page_audio();
    }
    let _ = orders.send(command);
}

impl Loop {
    fn schedule(&mut self, id: u64, work: Work) {
        let ask = match work {
            Work::Fetch { method, url, heads, body } =>
                Ask::Fetch { id: Recipient::Page(id), method, url, heads, body },
            Work::Silo { server, command, poll } => Ask::Silo { id, server, command, poll },
            Work::Timer(wait) => {
                self.timers.insert((Instant::now() + wait, id), ());
                return
            }
            Work::Pin(pin) => Ask::Pin(id, pin),
        };
        // A presence wait never holds the app open. Stops and acks do.
        if matches!(ask, Ask::Silo { poll: true, .. }) { let _ = self.ask.send(ask); }
        else { enqueue(&self.ask, ask); }
    }

    fn from_film(&mut self, output: silo::Out) {
        let store = &self.native.store;
        match output {
            silo::Out::Group(order) => { let _ = self.pages.send(Message::Group(order)); }
            silo::Out::Player(command) => {
                send_player_command(&self.orders, command, || self.driver.stop_page_audio_for_film());
            }
            #[cfg(feature = "player")]
            silo::Out::Page(message) if message["is"] == "recovery" => {
                let _ = self.pages.send(Message::Recovery(message));
            }
            silo::Out::Page(message) => self.driver.film(&message),
            silo::Out::Socket(order) => {
                let tx = self.events.clone();
                self.socket.order(order, Arc::new(move |event| enqueue(&tx, In::Socket(event))));
            }
            silo::Out::Keep(key, Some(value)) => store.borrow_mut().set(key.into(), value),
            silo::Out::Keep(key, None) => store.borrow_mut().remove(key),
            silo::Out::Setting(key, value) => {
                let mut all = store.borrow().get(SETTINGS).and_then(|s| serde_json::from_str(&s).ok())
                    .filter(Value::is_object).unwrap_or_else(|| json!({}));
                all[key] = value;
                store.borrow_mut().set(SETTINGS.into(), all.to_string());
            }
            silo::Out::Log(words) => self.driver.film(&json!({"is":"log","words":words})),
        }
    }

    fn from_phone(&mut self, output: Out) {
        match output {
            Out::Core(message) => self.driver.wire(&message),
            Out::Remote(order) => {
                if self.remote.is_none() {
                    let events = self.events.clone();
                    match Remote::start(Box::new(move |event| enqueue(&events, In::Phone(event)))) {
                        Ok(remote) => self.remote = Some(remote),
                        Err(error) => crate::say(&format!("remote: {error}")),
                    }
                }
                if let Some(remote) = &self.remote {
                    let key = if order["do"] == "start" { self.native.phones.borrow().pairing().cloned() } else { None };
                    remote.instruct(order, key)
                }
            }
            Out::Ask { id, method, url, token, body } => {
                let sign = if token.is_empty() { token } else { format!("\nAuthorization: Bearer {token}") };
                let heads = format!("Accept: application/json\nContent-Type: application/json{sign}");
                enqueue(&self.ask, Ask::Fetch { id: Recipient::Phone(id), method, url, heads, body });
            }
        }
    }

    fn settle(&mut self) {
        self.settle_work();
        #[cfg(feature = "player")]
        {
            // Publish only after all ready work has settled, including changes to viewer and run.
            let store = self.native.store.borrow();
            let blocked = store.fenced();
            #[cfg(any(test, feature = "tv"))]
            let blocked = blocked || store.pin_required();
            drop(store);
            let films = self.native.films.borrow();
            let offer = films.play.as_ref().filter(|_| !blocked).and_then(|p| {
                let id = p.order_id.as_str();
                let kind = self.driver.shelf_available(id);
                let back = self.driver.return_offer(id);
                let auto = p.order.as_ref().and_then(|o| {
                    let rule = o.up_next?;
                    let revision = o.sleep?.revision;
                    self.driver.autoplay(id).map(|enabled| (enabled, rule.auto, revision))
                });
                (kind.is_some() || back.is_some() || auto.is_some()).then_some((id, kind, back, auto))
            });
            if self.shelf_order.read().is_ok_and(|current|
                current.as_ref().map(|(id, kind, back, auto)| (id.as_str(), *kind, back.as_ref(), *auto)) !=
                offer.as_ref().map(|(id, kind, back, auto)| (*id, *kind, back.as_ref(), *auto))) {
                *self.shelf_order.write().unwrap() = offer.map(|(id, kind, back, auto)| (id.to_owned(), kind, back, auto));
            }
        }
    }

    fn settle_work(&mut self) {
        loop {
            self.driver.drain();
            // The refresh that just completed may be the sole working login.
            self.native.store.borrow_mut().save();
            if self.native.store.borrow().fenced() { return }
            #[cfg(any(test, feature = "tv"))]
            if self.native.store.borrow().pin_required() { return }
            while let Some((id, work)) = self.driver.io.take() { self.schedule(id, work); }
            let film = self.native.films.borrow_mut().desk.out.pop_front();
            if let Some(output) = film {
                self.from_film(output);
                continue
            }
            let requests = self.native.phones.borrow_mut().orders();
            if requests.is_empty() { break }
            for output in requests { self.from_phone(output); }
        }
        // Cover the short gap before the native receipt or its timeout.
        // Release only after the resulting HTTP work has been dispatched.
        if self.native.films.borrow().desk.waiting_for_reader() {
            self.retiring.get_or_insert_with(PendingWork::new);
        } else {
            self.retiring = None;
        }
    }

    fn receive(&mut self, event: In, at: Instant) -> Option<PendingWork> {
        let clock = self.native.clock();
        let films = &self.native.films;
        let io = &self.driver.io;
        match event {
            In::Action(action) => self.driver.action(action),
            #[cfg(any(test, feature = "tv"))]
            In::AfterSetup(history) => self.driver.after_setup(history),
            In::ShowTitle(open, depth, library) => self.driver.show_title(&open, depth, library),
            In::Show(open, depth, returning) => self.driver.show(&open, depth, returning),
            In::ShutdownTheme(done) => {
                self.driver.shutdown_theme();
                let _ = done.send(());
            }
            In::Foreground(state, _, when) => {
                let visible = state != Availability::Hidden;
                films.borrow_mut().foreground(clock, visible, matches!(state, Availability::Pages { free: true }));
                let mut action = state.profile_visibility();
                action.args.insert(1, when.into());
                self.driver.action(action);
                if visible { self.driver.foreground(); } else { self.driver.background(); }
            }
            #[cfg(feature = "player")]
            In::SetAutoplay(order, enabled, reply) => self.driver.set_autoplay(order, enabled, reply),
            #[cfg(feature = "player")]
            In::DismissNext(order) => films.borrow_mut().dismiss_next(&order),
            #[cfg(feature = "player")]
            In::Shelf(request, pending) => {
                self.driver.shelf(request);
                return Some(pending)
            }
            #[cfg(feature = "player")]
            In::Retry(intent) => { self.native.film(intent); }
            In::Group(press) => films.borrow_mut().group_press(clock, &press),
            In::Event(event) => films.borrow_mut().event(clock, &event),
            #[cfg(feature = "player")]
            In::ReaderStopped { final_close } => {
                let mut films = films.borrow_mut();
                if final_close { films.desk.readers_gone(); } else { films.desk.reader_stopped(); }
                films.tick(clock);
            }
            In::Socket(event) => films.borrow_mut().socket(clock, event.key, &event.news),
            In::Phone(message) => self.native.phones.borrow_mut().heard(message, at),
            In::Fetched(Recipient::Phone(id), answer) => {
                let (status, body) = answer.map_or((0, vec![]), |a| (a.status, a.body));
                self.native.phones.borrow_mut().answered(id, status, &body, at);
            }
            In::Fetched(Recipient::Page(id), answer) => io.deliver(id, Reply::Http(answer.map(Rc::new))),
            In::Silo(id, data, _) => io.deliver(id, Reply::Native(Rc::new(data))),
            In::Pin(id, result) => io.deliver(id, Reply::Pin(Rc::new(result))),
        }
        None
    }

    fn listen(&mut self, rx: &Receiver<In>, mut initial: impl Iterator<Item = In>) {
        let mut busy = Duration::ZERO;
        self.settle();
        loop {
            if self.native.store.borrow().fenced() { return }
            #[cfg(any(test, feature = "tv"))]
            if self.native.store.borrow().pin_required() {
                if !unlock::confirm(&mut self.native.store.borrow_mut(), &self.pages, rx) { return }
                self.driver.action(Action::new("begin"));
                self.settle();
                continue;
            }
            let film = self.native.films.borrow().next().map(|ms| self.native.began + Duration::from_millis(ms));
            let next = self.timers.keys().next().map(|k| k.0).into_iter()
                .chain(self.native.phones.borrow().next()).chain(film).min();
            let got = match (initial.next(), next) {
                (Some(event), _) => Ok(event),
                (None, Some(at)) => rx.recv_timeout(at.saturating_duration_since(Instant::now())),
                (None, None) => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            let at = Instant::now();
            match got {
                Ok(event) => {
                    let counted = event.counted();
                    let reply = match &event {
                        In::Foreground(_, reply, _) => reply.clone(),
                        _ => None,
                    };
                    let _pending = self.receive(event, at);
                    self.settle();
                    // The chooser's waiting screen must already be in the page queue.
                    if let Some(reply) = reply { let _ = reply.send(()); }
                    if counted { OPEN.fetch_sub(1, SeqCst); }
                }
                Err(RecvTimeoutError::Timeout) => {
                    self.native.phones.borrow_mut().tick(at);
                    if film.is_some_and(|due| due <= at) {
                        self.native.films.borrow_mut().tick(self.native.clock());
                    }
                    self.settle();
                    while self.timers.keys().next().is_some_and(|(due, _)| *due <= at) {
                        if self.native.store.borrow().fenced() { return }
                        #[cfg(any(test, feature = "tv"))]
                        if self.native.store.borrow().pin_required() { break }
                        let ((_, id), _) = self.timers.pop_first().unwrap();
                        self.driver.io.deliver(id, Reply::Elapsed);
                        self.settle();
                    }
                }
                Err(RecvTimeoutError::Disconnected) => return,
            }
            busy += at.elapsed();
            crate::STATS.core(busy);
        }
    }
}

fn run(store: Store, rx: Receiver<In>, initial: Vec<In>, events: Sender<In>, pages: Sender<Message>, orders: Sender<Command>, prompt: crate::prompt::Prompt,
    #[cfg(feature = "player")] shelf_order: Arc<ShelfOffer>) {
    let native = Native::new(store, prompt);
    #[cfg(feature = "player")]
    native.films.borrow_mut().desk.use_reader_receipts();
    let driver = Driver::new(native.clone(), pages.clone());
    let mut running = Loop {
        native, driver, ask: askers(events.clone()), events, pages, orders,
        #[cfg(feature = "player")] shelf_order,
        timers: BTreeMap::new(), socket: Default::default(), remote: None, retiring: None,
    };
    let mut initial = initial.into_iter();
    running.listen(&rx, &mut initial);
    #[cfg(any(test, feature = "tv"))]
    if running.native.store.borrow().fenced() {
        let _ = running.orders.send(Command::Stop);
        let out = running.pages.clone();
        let recovery = running.native.store.borrow().recovery_restart();
        drop(running);
        // A fenced begin stops the driver before the retained return.
        // Only the recovery page may acknowledge that request.
        unlock::recover(&out, &rx, recovery, initial);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn theme_release_completes_before_the_film_command_is_visible() {
        let (orders, player) = std::sync::mpsc::channel();
        let mut events = Vec::new();
        super::send_player_command(&orders, super::Command::Opening {
            order_id: "synthetic".into(), title: Default::default(), loading: Vec::new(),
            wash: None, reduce_motion: false,
        }, || {
            assert!(player.try_recv().is_err());
            events.push("theme device release returned");
        });
        assert!(matches!(player.try_recv(), Ok(super::Command::Opening { .. })));
        events.push("film opening command received");
        assert_eq!(events, ["theme device release returned", "film opening command received"]);
        println!("{}", events.join(" -> "));
    }

    use super::*;
    #[test]
    fn script_home_marker_waits_for_real_cards_and_fires_once() {
        use crate::start::{Kind, Step};
        let now = Instant::now();
        let mut app = crate::pages::App::new(Core::fixture());
        let mut reported = false;
        app.take(Message::Start(Step { kind: Kind::None, ..Default::default() }), now);
        app.take(Message::Page(("rails".into(), "home".into()), Data::Rails(Rails::default())), now);
        assert!(!app.mark_home(&mut reported));
        app.take(Message::read("rails", "home".into(),
            r#"{"rows":[{"title":"Films","wide":false,"cards":[{"id":"a","open":["film","a"],"title":"A","meta":"","progress":0,"watched":false}]}]}"#).unwrap(), now);
        app.take(Message::Start(Step { kind: Kind::Profiles, over: true, ..Default::default() }), now);
        assert!(!app.mark_home(&mut reported));
        app.take(Message::Start(Step { kind: Kind::None, ..Default::default() }), now);
        assert!(app.mark_home(&mut reported));
        assert!(!app.mark_home(&mut reported));
    }

    #[test]
    fn only_populated_uncovered_home_is_visible() {
        use crate::start::{Kind, Step};
        let mut app = crate::pages::App::new(Core::fixture());
        let now = Instant::now();
        let home: Open = ("rails".into(), "home".into());
        let clear = || Message::Start(Step { kind: Kind::None, ..Default::default() });
        let rails = |id: &str| Message::read("rails", id.into(),
            r#"{"rows":[{"title":"","wide":false,"cards":[{"id":"","open":["film",""],"title":"","meta":"","progress":0,"watched":false}]}]}"#).unwrap();
        app.take(clear(), now);
        assert!(!app.home_visible());
        app.take(Message::Failed(home.clone(), "failed".into()), now);
        assert!(!app.home_visible());
        app.take(Message::Page(home.clone(), Data::Rails(Rails::default())), now);
        assert!(!app.home_visible());
        app.take(rails("home"), now);
        assert!(app.home_visible());
        for kind in [Kind::Profiles, Kind::Code, Kind::Pin] {
            app.take(Message::Start(Step { kind, over: true, ..Default::default() }), now);
            assert!(app.there() && !app.home_visible());
            app.take(clear(), now);
        }
        app.take(Message::read("panel", String::new(),
            r#"{"revision":1,"reset":false,"eyebrow":"","title":"","text":"","at":0,"lines":[]}"#).unwrap(), now);
        assert!(!app.home_visible());
        app.take(Message::Panel(None), now);
        assert!(app.home_visible());
        app.leave = true;
        assert!(!app.home_visible());
        app.leave = false;
        app.take(Message::Lead(home, ("rails".into(), "movies".into())), now);
        app.take(rails("movies"), now);
        assert!(app.there() && !app.home_visible());
    }

    #[test]
    fn search_focus_leaves_home_uncovered_but_a_menu_does_not() {
        use crate::{Key, start::{Kind, Step}};
        let mut app = crate::pages::App::new(Core::fixture());
        let now = Instant::now();
        app.take(Message::Start(Step { kind: Kind::None, ..Default::default() }), now);
        app.take(Message::read("bar", String::new(), r#"{
            "items":[{"label":"","icon":""},{"label":"Home","icon":"","show":["rails","home"]},
                     {"label":"Movies","icon":"","more":[{"label":"Browse","icon":""}]}],
            "menu":[[{"label":"Settings","icon":""}]],"name":"","under":"","initial":""}"#).unwrap(), now);
        assert!(app.key(Key::Up, now));
        assert!(app.key(Key::Left, now));
        app.take(Message::read("rails", "home".into(),
            r#"{"rows":[{"title":"","wide":false,"cards":[{"id":"c","open":["film","c"],"title":"","meta":"","progress":0,"watched":false}]}]}"#).unwrap(), now);
        assert!(app.home_visible(), "Search has no dropdown");
        assert!(app.key(Key::Right, now));
        assert!(app.home_visible());
        assert!(app.key(Key::Right, now));
        assert!(!app.home_visible());
        assert!(app.key(Key::Right, now));
        assert!(app.home_visible());
        assert!(app.key(Key::Ok, now));
        assert!(!app.home_visible());
    }

    #[test]
    fn no_partial_random_value_reaches_the_pin_or_remote() {
        assert!(random_with(32, |bytes| { bytes[0] = 1; None }).is_none());
        assert!(random_with(1025, |_| panic!("too long")).is_none());
        assert_eq!(random_with(2, |bytes| { bytes.copy_from_slice(&[0x01, 0xab]); Some(()) }).as_deref(), Some("01ab"));
        assert_eq!(random(32).unwrap().len(), 64);
    }

    #[test]
    fn a_code_has_three_finders_and_an_oversize_link_can_still_be_typed() {
        let rows = qr("https://silo.test/link?code=example");
        let n = rows.len();
        assert!(n >= 21 && rows.iter().all(|row| row.len() == n));
        for (x, y) in [(0, 0), (n - 7, 0), (0, n - 7)] {
            assert_eq!(&rows[y][x..x + 7], "1111111");
            assert_eq!(&rows[y + 3][x..x + 7], "1011101");
        }
        assert!(qr(&"x".repeat(4_000)).is_empty());
        assert!(qr("").is_empty());
    }

    #[cfg(feature = "player")]
    #[test]
    fn the_player_follows_force_audio_passthrough() {
        use plxnative_modules::host::Passthrough::*;
        let kept = |word: &str| format!(r#"{{"player.hdr_enabled":true,"player.force_audio_passthrough":"{word}"}}"#);
        for (word, is) in [("off", Off), ("auto", Auto), ("dts", Dts), ("dts_truehd", DtsTrueHd), ("nonsense", Off)] {
            follow(Some(&kept(word)));
            assert_eq!(passthrough(), is, "{word}");
        }
        for never in [None, Some("{}"), Some("nonsense")] {
            follow(never);
            assert_eq!(passthrough(), Auto);
        }
    }
    #[test]
    fn the_time_zone_is_found_through_any_number_of_links() {
        let dir = std::env::temp_dir().join(format!("zone{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let link = |to: &str, name: &str| { let _ = std::fs::remove_file(dir.join(name)); std::os::unix::fs::symlink(to, dir.join(name)).unwrap() };
        link("/usr/share/zoneinfo/Europe/London", "kept");
        link("kept", "localtime");
        assert_eq!(zone(None, dir.join("localtime")), "Europe/London");
        assert_eq!(zone(Some(":Asia/Tokyo".into()), dir.join("localtime")), "Asia/Tokyo");
        assert_eq!(zone(Some("BST-1".into()), dir.join("none")), "");
        std::fs::remove_dir_all(dir).unwrap();
    }
}

/// Dispatch renderer input through the real loop with no background workers.
#[cfg(test)]
pub(crate) struct TestLoop(Loop, Receiver<In>);

#[cfg(test)]
impl TestLoop {
    pub(crate) fn new(native: Native, driver: Driver) -> (Self, Core) {
        let (events, rx) = mpsc::channel();
        let core = Core { tx: events.clone(), ..Core::fixture() };
        let running = Loop {
            native, driver, events, ask: mpsc::channel().0, pages: mpsc::channel().0,
            orders: mpsc::channel().0, timers: BTreeMap::new(), socket: Default::default(),
            remote: None, retiring: None,
            #[cfg(feature = "player")] shelf_order: Default::default(),
        };
        (Self(running, rx), core)
    }

    pub(crate) fn dispatch(&mut self) -> &mut Driver {
        let event = self.1.try_recv().expect("expected renderer input");
        if event.counted() { OPEN.fetch_sub(1, SeqCst); }
        self.0.receive(event, Instant::now());
        &mut self.0.driver
    }
}

#[cfg(all(test, feature = "player"))]
pub(crate) fn recording_core() -> (Core, impl Fn() -> Vec<Action>, Receiver<(Availability, Sender<()>)>) {
    let (answers, pending) = mpsc::channel();
    let (tx, rx) = mpsc::channel();
    (Core { tx, ..Core::fixture() }, move || {
        rx.try_iter().filter_map(|event| {
            if event.counted() { OPEN.fetch_sub(1, SeqCst); }
            if let In::Foreground(state, Some(reply), _) = &event { answers.send((*state, reply.clone())).unwrap(); }
            if let In::Action(action) = event { Some(action) } else { None }
        }).collect()
    }, pending)
}
