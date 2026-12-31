//! [`RangeReader`] over the `read-ahead` crate: the same questions `ff.rs` asks [`CurlSource`],
//! answered from several connections and a large buffer. A child of `curlio.rs`, so that teardown
//! reaches it through the same registry.
use super::*;
pub use read_ahead::Config;
use read_ahead::{Error, ReadAhead};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// How soon a blocked read notices teardown.
const SLICE: Duration = Duration::from_millis(50);
/// Same bound as the app's outstanding link request, including the first replacement byte.
const NODE_WAIT: Duration = Duration::from_secs(60);

/// The address of one film and the headers it needs. Whoever gave them can give new ones while the
/// film plays, so a refused address only pauses the reader. Never printed: there is no `Debug`.
pub struct RenewableLink {
    state: Mutex<LinkState>,
    changed: Condvar,
}

#[derive(Clone)]
struct Address {
    url: String,
    headers: Vec<String>,
    version: u32,
    monitor: bool,
}

struct Watch {
    reader: Arc<ReadAhead>,
    generation: u32,
    // A transport retry also advances generation, but only Luge supplies a replacement.
    replaced: bool,
}

struct LinkState {
    current: Address,
    readers: Vec<Watch>,
    paused: bool,
    lost: Option<Instant>,
    reopen: bool,
    refused: bool,
    closed: bool,
}

impl RenewableLink {
    /// `headers` are whole lines. One that holds a line break is left out.
    pub fn new(url: String, headers: Vec<String>) -> Self {
        Self::for_film(url, headers, false)
    }
    pub fn for_film(url: String, headers: Vec<String>, monitor: bool) -> Self {
        let current = Address { url, headers: clean(headers), version: 0, monitor };
        let state = LinkState {
            current, readers: Vec::new(), paused: false, lost: None, reopen: false, refused: false, closed: false,
        };
        RenewableLink { state: Mutex::new(state), changed: Condvar::new() }
    }
    pub fn renew(&self, url: String, headers: Vec<String>) {
        self.renew_film(url, headers, false);
    }
    pub fn renew_film(&self, url: String, headers: Vec<String>, monitor: bool) {
        let mut st = self.lock();
        // A late node answer must never move a disarmed origin back to the node.
        if st.closed || st.reopen || monitor && !st.current.monitor { return }
        let headers = clean(headers);
        let old = &st.current;
        // A monitored reader retains its original request headers. Even identical
        // nonempty credentials cannot be carried to another server.
        if (old.monitor || !st.readers.is_empty()) && old.headers != headers
            || !headers.is_empty() && old.headers == headers && !read_ahead::same_origin(&old.url, &url)
        {
            st.reopen = true;
        } else {
            let monitor = old.monitor && monitor;
            let version = old.version.wrapping_add(1);
            for watch in &mut st.readers {
                watch.renew(&url, true);
                if !monitor { watch.reader.set_monitor_paused(true); }
            }
            st.current = Address { url, headers, version, monitor };
            st.refused = false;
            st.lost = None;
        }
        self.changed.notify_all();
    }

    /// The frame loop runs even before the first picture and while decoder queues are full.
    /// The link lock serializes observation, seek, renewal and reader removal.
    pub fn observe(&self, paused: bool, can_ask: bool) -> (bool, bool) {
        let mut st = self.lock();
        if st.closed { return (false, false) }
        if st.current.monitor && paused != st.paused {
            st.paused = paused;
            for watch in &st.readers { watch.reader.set_monitor_paused(paused); }
        }
        for watch in &st.readers {
            match watch.reader.wait(Instant::now()) {
                Err(e) if watch.rejects(&e) => {
                    st.reopen = true;
                    break;
                }
                Err(e) if expired(&e) => {
                    st.refused = true;
                    break;
                }
                _ => {}
            }
        }
        if can_ask && !paused && st.current.monitor && !st.refused && !st.reopen && st.lost.is_none()
            && st.readers.iter().any(|w| w.reader.suspect().is_some_and(|s| s.generation == w.generation))
        {
            st.lost = Some(Instant::now());
        }
        (st.lost.is_some(), st.reopen)
    }
    fn failed(&self) -> bool {
        let st = self.lock();
        st.reopen || st.closed || st.lost.is_some_and(|at| at.elapsed() >= NODE_WAIT)
    }
    /// No new address will come: whoever waits for one gives up.
    pub fn close(&self) {
        self.lock().closed = true;
        self.changed.notify_all();
    }
    /// The server refused the current address, and nothing newer has come yet.
    pub fn refused(&self) -> bool {
        let st = self.lock();
        st.refused || st.lost.is_some()
    }
    fn lock(&self) -> MutexGuard<'_, LinkState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn refuse(&self, version: u32) {
        let mut st = self.lock();
        st.refused |= st.current.version == version;
    }
    /// Waits for something newer than `version`, until `idle` says stop or nothing will come.
    fn wait_newer(&self, version: u32, idle: &mut dyn FnMut() -> bool) -> Result<(), Wait> {
        loop {
            let st = self.lock();
            if st.current.version != version {
                return Ok(());
            }
            if st.closed || st.reopen || st.lost.is_some_and(|at| at.elapsed() >= NODE_WAIT) {
                return Err(Wait::Closed);
            }
            drop(self.changed.wait_timeout(st, SLICE));
            if !idle() {
                return Err(Wait::Stopped);
            }
        }
    }
}

enum Wait {
    Closed,
    Stopped,
}

fn clean(headers: Vec<String>) -> Vec<String> {
    headers.into_iter().filter(|h| !h.contains(['\r', '\n', '\0'])).collect()
}

/// What an expired or ended link answers.
fn expired(e: &Error) -> bool {
    matches!(e, Error::Status(401 | 403 | 404 | 410))
}

/// A [`RenewableLink`] and the state of it `reader` was opened with.
struct Held {
    link: Arc<RenewableLink>,
    now: Address,
    watched: Option<Arc<ReadAhead>>,
    config: Config,
    size: i64,
}

impl Watch {
    fn rejects(&self, error: &Error) -> bool {
        self.replaced && matches!(error, Error::Changed | Error::NoRanges)
    }

    fn renew(&mut self, url: &str, replaced: bool) {
        self.reader.renew(url);
        self.replaced = replaced;
        self.generation = self.generation.wrapping_add(1);
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        if let Some(reader) = &self.watched {
            // The final reference and worker joins stay on the owning thread.
            self.link.lock().readers.retain(|w| !Arc::ptr_eq(&w.reader, reader));
        }
    }
}

impl Held {
    /// Opens the link at `at`, waiting for a new one each time the server refuses it.
    fn open(link: Arc<RenewableLink>, config: Config, at: i64, idle: &mut dyn FnMut() -> bool) -> Result<(Self, Arc<ReadAhead>), OpenErr> {
        loop {
            let now = link.lock().current.clone();
            if link.failed() { return Err(OpenErr::Aborted) }
            let config = Config { url: now.url.clone(), headers: now.headers.clone(), ..config.clone() };
            let open = if now.monitor { ReadAhead::open_monitored } else { ReadAhead::open };
            let reader = Arc::new(open(config.clone(), at).map_err(open_error)?);
            let mut held = Held { link: link.clone(), now, config, size: -1, watched: None };
            if held.now.monitor {
                let mut st = link.lock();
                if st.current.version != held.now.version { continue }
                reader.set_monitor_paused(st.paused);
                st.readers.push(Watch { reader: reader.clone(), generation: 0, replaced: false });
                held.watched = Some(reader.clone());
            }
            let answer = loop {
                if link.failed() { return Err(OpenErr::Aborted) }
                if held.watched.is_some() { held.keep_up(&reader); }
                if let Some(size) = reader.size() {
                    break Ok(size);
                }
                if !idle() {
                    return Err(OpenErr::Aborted);
                }
                if let Err(e) = reader.wait(Instant::now() + SLICE) {
                    break Err(e);
                }
            };
            match answer {
                Ok(size) => {
                    held.size = size;
                    return Ok((held, reader));
                }
                Err(e) if expired(&e) => {
                    link.refuse(held.now.version);
                    link.wait_newer(held.now.version, idle).map_err(|w| match w {
                        Wait::Closed => open_error(e),
                        Wait::Stopped => OpenErr::Aborted,
                    })?;
                }
                Err(e) => {
                    held.note_error(&e);
                    return Err(open_error(e));
                }
            }
        }
    }
    fn note_error(&self, e: &Error) {
        let Some(reader) = &self.watched else { return };
        let mut st = self.link.lock();
        // Renewal may have cleared an earlier error between read and notification.
        if st.readers.iter().any(|w| Arc::ptr_eq(&w.reader, reader) && w.rejects(e))
            && reader.wait(Instant::now()).as_ref().err() == Some(e)
        {
            st.reopen = true;
        }
    }
    /// Reports a refusal while there is still something buffered, and takes a new address at once.
    /// New headers have to wait for [`Held::replace`]: `reader` can't change them.
    fn keep_up(&mut self, reader: &ReadAhead) {
        let newer = {
            let st = self.link.lock();
            (st.current.version != self.now.version && st.current.headers == self.now.headers).then(|| st.current.clone())
        };
        if let Some(now) = newer {
            if self.watched.is_none() { reader.renew(&now.url); }
            self.now = now;
        } else if reader.wait(Instant::now()).is_err_and(|e| expired(&e)) {
            self.link.refuse(self.now.version);
        }
    }
    /// After a refusal with nothing left to read: waits for a new link. Returns a new reader when
    /// the old one can't carry on with it.
    fn replace(&mut self, reader: &ReadAhead, refusal: Error, idle: &mut dyn FnMut() -> bool) -> Result<Option<Arc<ReadAhead>>, OpenErr> {
        self.link.refuse(self.now.version);
        self.link.wait_newer(self.now.version, idle).map_err(|w| match w {
            Wait::Closed => open_error(refusal),
            Wait::Stopped => OpenErr::Aborted,
        })?;
        self.keep_up(reader);
        if self.now.version == self.link.lock().current.version {
            return Ok(None);
        }
        let (held, new) = Held::open(self.link.clone(), self.config.clone(), reader.position(), idle)?;
        if held.size != self.size {
            return Err(OpenErr::RangeIgnored);
        }
        *self = held;
        Ok(Some(new))
    }
}

const TIMEOUT: c_int = 13;
const INFO_RESPONSE_CODE: c_int = 0x20_0002;

struct Body {
    bytes: Vec<u8>,
    max: usize,
}

unsafe extern "C" fn collect(data: *const u8, size: usize, count: usize, body: *mut Body) -> usize {
    let (body, n) = (&mut *body, size * count);
    if body.bytes.len() + n > body.max {
        return 0;
    }
    body.bytes.extend_from_slice(std::slice::from_raw_parts(data, n));
    n
}

/// One small file of the film's, whole: a subtitle, a picture. `Err` is the server's status, 0 when
/// there was no complete answer. Blocks, for up to 30 s a hop.
pub fn fetch(url: &str, headers: Vec<String>, max: usize) -> Result<Vec<u8>, i32> {
    fetch_file(url, headers, max, None)
}

struct Transfer<'a> {
    reservation: &'a OpenReservation,
    deadline: Option<Instant>,
    held: &'a RenewableLink,
}
impl Transfer<'_> {
    fn cancelled(&self) -> bool {
        self.reservation.abort.as_ref().is_some_and(|a| a.is_set()) || self.held.failed()
            || self.deadline.is_some_and(|limit| Instant::now() >= limit)
    }
}

/// A retired subtitle must not delay the next one behind a stalled read.
/// Keep the token borrowed for the synchronous transfer and all redirects.
pub fn fetch_selected(url: &str, headers: Vec<String>, max: usize, cancelled: &AtomicBool) -> Result<Vec<u8>, i32> {
    fetch_file(url, headers, max, Some(&Control::Selection(cancelled)))
}

enum Control<'a> {
    Film(&'a Transfer<'a>),
    Selection(&'a AtomicBool),
}

impl Control<'_> {
    fn cancelled(&self) -> bool {
        match self {
            Self::Film(t) => t.cancelled(),
            Self::Selection(flag) => flag.load(Ordering::Acquire),
        }
    }
}

unsafe extern "C" fn transfer_progress(state: *const Control<'_>, _: i64, _: i64, _: i64, _: i64) -> c_int {
    c_int::from((*state).cancelled())
}

fn fetch_file(url: &str, headers: Vec<String>, max: usize, transfer: Option<&Control<'_>>) -> Result<Vec<u8>, i32> {
    use read_ahead::raw;
    let curl = read_ahead::curl().ok_or(0)?;
    let headers = clean(headers);
    let user_agent = crate::net::user_agent().unwrap_or("Mozilla/5.0");
    let mut to = url.to_string();
    for _ in 0..=read_ahead::HOPS {
        if transfer.is_some_and(Control::cancelled) { return Err(0) }
        let mut body = Body { bytes: Vec::new(), max };
        let mut status: std::os::raw::c_long = 0;
        // Headers can hold a login: only the server it belongs to gets them.
        let headers = if read_ahead::same_origin(url, &to) { &headers[..] } else { &[] };
        let (rc, next) = unsafe {
            let easy = (curl.easy_init)();
            if easy.is_null() {
                return Err(0);
            }
            let list = curl.prepare(easy, &read_ahead::Request { url: &to, user_agent, ca_file: None, headers });
            (curl.setopt)(easy, TIMEOUT, 30 as std::os::raw::c_long);
            (curl.setopt)(easy, raw::WRITEFUNCTION, collect as unsafe extern "C" fn(*const u8, usize, usize, *mut Body) -> usize);
            (curl.setopt)(easy, raw::WRITEDATA, &mut body as *mut Body);
            if let Some(state) = transfer {
                // CURLOPT_XFERINFODATA, CURLOPT_XFERINFOFUNCTION, CURLOPT_NOPROGRESS.
                (curl.setopt)(easy, 10057, state as *const Control);
                (curl.setopt)(easy, 20219, transfer_progress as unsafe extern "C" fn(*const Control, i64, i64, i64, i64) -> c_int);
                (curl.setopt)(easy, 43, 0 as std::os::raw::c_long);
            }
            let rc = (curl.easy_perform)(easy);
            (curl.getinfo)(easy, INFO_RESPONSE_CODE, &mut status as *mut std::os::raw::c_long);
            let next = curl.redirect(easy, &to);
            (curl.easy_cleanup)(easy);
            (curl.slist_free)(list);
            (rc, next)
        };
        if let Some(next) = next {
            if transfer.is_some() && !read_ahead::same_origin(url, &next) { return Err(0) }
            to = next;
            continue;
        }
        return match status {
            200 if rc == 0 => Ok(body.bytes),
            200 => Err(0),
            s => Err(s as i32),
        };
    }
    Err(0)
}

pub struct ParallelSource<A: UrlAuthorizer> {
    seeking: bool,
    url: String,
    held: Option<Held>,
    reader: Arc<ReadAhead>,
    reservation: OpenReservation,
    failure: Option<BodyFailure>,
    status: c_int,
    policy: std::marker::PhantomData<A>,
}

pub struct ParallelFactory<A: UrlAuthorizer> {
    /// Everything but the address: certificates, headers, memory.
    pub config: Config,
    /// Serves what this source can't: servers without ranges, and HLS, which pins an origin.
    pub plain: AuthorizingRangeFactory<A>,
    /// Read this and nothing else, whatever address the player asks for.
    pub link: Option<Arc<RenewableLink>>,
}

fn open_error(e: Error) -> OpenErr {
    match e {
        Error::Status(s) => OpenErr::Status(s),
        Error::NoRanges | Error::Changed => OpenErr::RangeIgnored,
        Error::Connect(rc) => OpenErr::Transport(rc),
        Error::Silent => OpenErr::Transport(CURLE_OPERATION_TIMEDOUT),
        Error::NoCurl => OpenErr::Unavailable,
    }
}

impl<A: UrlAuthorizer> ParallelSource<A> {
    fn open(config: Config, at: i64, reservation: OpenReservation) -> Result<Self, OpenErr> {
        if !A::allows(&config.url) {
            return Err(OpenErr::Local);
        }
        let url = config.url.clone();
        let reader = ReadAhead::open(config, at).map_err(open_error)?;
        let source = ParallelSource { seeking: false, url, held: None, reader: Arc::new(reader), reservation, failure: None, status: 206, policy: std::marker::PhantomData };
        // Like `CurlSource`, an open has succeeded once the server has answered with this range.
        while source.reader.size().is_none() {
            if source.aborted() {
                return Err(OpenErr::Aborted);
            }
            source.reader.wait(Instant::now() + SLICE).map_err(open_error)?;
        }
        Ok(source)
    }
    fn open_link(link: Arc<RenewableLink>, config: Config, at: i64, reservation: OpenReservation) -> Result<Self, OpenErr> {
        let abort = reservation.abort.clone();
        let (held, reader) = Held::open(link, config, at, &mut || !abort.as_ref().is_some_and(|a| a.is_set()))?;
        Ok(ParallelSource { seeking: false, url: String::new(), held: Some(held), reader, reservation, failure: None, status: 206, policy: std::marker::PhantomData })
    }
    fn aborted(&self) -> bool {
        self.reservation.abort.as_ref().is_some_and(|a| a.is_set())
    }
}

impl<A: UrlAuthorizer> RangeReader for ParallelSource<A> {
    fn set_seeking(&mut self, seeking: bool) {
        self.seeking = seeking;
        self.reader.set_seeking(seeking);
    }
    fn body_receipt(&mut self) -> crate::stream::BodyReceipt {
        let ahead = self.reader.stats().ready;
        crate::stream::BodyReceipt { ahead, finished: self.reader.position() + ahead >= self.size(), stepped: false }
    }
    fn body_complete(&self) -> bool {
        self.reader.position() >= self.size()
    }
    /// Plyn calls this while its queues are full, to keep the socket moving. The workers do that.
    fn drain_available(&mut self, _: &mut [u8]) -> c_int {
        if self.aborted() { -1 } else { 0 }
    }
    fn read_until(&mut self, dst: &mut [u8], deadline: Option<Instant>, checkpoint: &mut dyn Checkpoint) -> c_int {
        let mut pacer = Pacer::new(checkpoint);
        let mut decision = None;
        loop {
            if self.aborted() {
                return -1;
            }
            if let Some(held) = &mut self.held {
                if held.link.failed() { return -1 }
                held.keep_up(&self.reader);
            }
            let slice = Instant::now() + SLICE;
            // Keep returning buffered bytes. With an empty buffer, wait in
            // interruptible slices for the outstanding node decision.
            if decision.is_none() {
                decision = self.held.as_ref().and_then(|h| h.link.lock().lost);
            }
            let waiting = decision.is_some_and(|at| at.elapsed() < NODE_WAIT);
            let until = if waiting { slice } else { deadline.map_or(slice, |d| d.min(slice)) };
            match self.reader.read(dst, Some(until)) {
                Ok(Some(n)) => return n as c_int,
                Ok(None) if !waiting && deadline.is_some_and(|d| Instant::now() >= d) => return READ_DEADLINE,
                Ok(None) => {
                    if pacer.before_wait().is_err() {
                        return READ_STOPPED;
                    }
                }
                // Waits past `deadline`: the reader isn't stuck, it has been told to ask for a link.
                Err(e) if self.held.is_some() && expired(&e) => {
                    let (abort, mut stopped) = (self.reservation.abort.clone(), false);
                    let mut idle = || {
                        stopped = stopped || pacer.before_wait().is_err();
                        !stopped && !abort.as_ref().is_some_and(|a| a.is_set())
                    };
                    let held = self.held.as_mut().expect("checked above");
                    match held.replace(&self.reader, e, &mut idle) {
                        Ok(Some(new)) => {
                            if self.seeking { new.set_seeking(true) }
                            self.reader = new;
                        }
                        Ok(None) => {}
                        Err(_) if stopped => return READ_STOPPED,
                        // The owner aborts its queues before signalling this reservation.
                        // Neither cancellation nor closing a refused link is a curl timeout.
                        Err(OpenErr::Aborted) if abort.as_ref().is_some_and(|a| a.is_set()) => return -1,
                        Err(OpenErr::Status(s)) if held.link.lock().closed => {
                            self.status = s;
                            return -1;
                        }
                        Err(e) => {
                            if let OpenErr::Status(s) = e {
                                self.status = s;
                            }
                            self.failure = Some(BodyFailure { rc: CURLE_OPERATION_TIMEDOUT, bytes: self.reader.stats().downloaded, age_ms: 0, reopen_failed: true });
                            return -1;
                        }
                    }
                }
                Err(e) => {
                    if let Some(held) = &self.held { held.note_error(&e); }
                    if let Error::Status(s) = e {
                        self.status = s;
                    }
                    self.failure = Some(BodyFailure { rc: if let Error::Connect(rc) = e { rc } else { CURLE_OPERATION_TIMEDOUT }, bytes: self.reader.stats().downloaded, age_ms: 0, reopen_failed: false });
                    return -1;
                }
            }
        }
    }
    fn seek(&mut self, to: i64) -> bool {
        if self.aborted() || to < 0 || to > self.size() || !(self.held.is_some() || A::allows(&self.url)) {
            return false;
        }
        self.failure = None;
        let _guard = self.held.as_ref().filter(|h| h.watched.is_some()).map(|h| h.link.lock());
        self.reader.seek(to);
        true
    }
    fn reopen_until(&mut self, url: &str, _: Option<Instant>, _: &mut dyn Checkpoint) -> Result<(), OpenErr> {
        if self.aborted() {
            return Err(OpenErr::Aborted);
        }
        if let Some(held) = &self.held {
            if held.link.failed() { return Err(OpenErr::Aborted) }
            if held.watched.is_some() {
                let mut st = held.link.lock();
                if st.lost.is_none() && st.current.version == held.now.version {
                    if let Some(w) = st.readers.iter_mut().find(|w| Arc::ptr_eq(&w.reader, &self.reader)) {
                        w.renew(&held.now.url, false);
                    }
                }
            } else {
                self.reader.renew(&held.now.url);
            }
            return Ok(());
        }
        if !A::allows(url) {
            return Err(OpenErr::Local);
        }
        self.reader.renew(url);
        self.url = url.into();
        Ok(())
    }
    fn size(&self) -> i64 {
        self.held.as_ref().map(|h| h.size).or(self.reader.size()).unwrap_or(-1)
    }
    fn status(&self) -> c_int {
        self.status
    }
    fn body_failure(&self) -> Option<BodyFailure> {
        self.failure
    }
    fn note_reopen_unsent(&mut self, _: i64) {
        if let Some(f) = &mut self.failure {
            f.reopen_failed = true;
        }
    }
    fn abort(&self) {
        if let Some(a) = &self.reservation.abort {
            a.signal();
        }
    }
}

impl<A: UrlAuthorizer + Send + Sync + 'static> RangeFactory for ParallelFactory<A> {
    fn serves_plain_http(&self) -> bool {
        true
    }
    fn reserve_open(&self) -> Result<OpenReservation, OpenErr> {
        self.plain.reserve_open()
    }
    fn open_reserved(&self, url: &str, at: i64, reservation: OpenReservation) -> Result<Box<dyn RangeReader>, OpenErr> {
        if let Some(link) = &self.link {
            return Ok(Box::new(ParallelSource::<A>::open_link(link.clone(), self.config.clone(), at, reservation)?));
        }
        let config = Config { url: url.into(), ..self.config.clone() };
        match ParallelSource::<A>::open(config, at, reservation) {
            Ok(s) => Ok(Box::new(s)),
            Err(OpenErr::RangeIgnored) => self.plain.open_reserved(url, at, self.plain.reserve_open()?),
            Err(e) => Err(e),
        }
    }
    fn open_reserved_on_origin(&self, url: &str, origin: &Origin, reservation: OpenReservation,
        deadline: Option<Instant>, checkpoint: &mut dyn Checkpoint) -> Result<Box<dyn RangeReader>, OpenErr> {
        if let Some(link) = &self.link {
            // Ordered HLS has no byte-range contract. Use the same sealed film
            // transport as sidecars, scoped to this order and its TLS origin.
            if !origin.is_tls() || !A::allows(url) || !read_ahead::same_origin(&link.lock().current.url, url)
                || !read_ahead::same_origin(&origin.base(), url) { return Err(OpenErr::Local) }
            let transfer = Transfer { reservation: &reservation, deadline, held: link };
            if transfer.cancelled() { return Err(OpenErr::Aborted) }
            let limit = if url.split('?').next().unwrap_or("").ends_with(".m3u8") { 1 << 20 } else { 16 << 20 };
            let data = fetch_file(url, Vec::new(), limit, Some(&Control::Film(&transfer)));
            if transfer.cancelled() { return Err(OpenErr::Aborted) }
            let bytes = data.map_err(|s| if s > 0 { OpenErr::Status(s) } else { OpenErr::Local })?;
            return Ok(Box::new(Segment { bytes, at: 0, reservation }))
        }
        self.plain.open_reserved_on_origin(url, origin, reservation, deadline, checkpoint)
    }
}

/// Needs the film server `read-ahead/test/run.sh` starts.
#[cfg(test)]
mod tests {
    use super::*;
    struct Any;
    impl UrlAuthorizer for Any {
        fn allows(url: &str) -> bool {
            !url.contains("forbidden")
        }
    }
    fn factory() -> ParallelFactory<Any> {
        assert!(crate::net::global_init());
        boot();
        let config = Config { ca_file: std::env::var("CERT").ok(), ..Config::new("") };
        ParallelFactory { config, plain: AuthorizingRangeFactory::new(), link: None }
    }

    #[test]
    #[ignore = "needs the film server read-ahead/test/run.sh starts"]
    fn plyn_reads_seeks_and_tears_down_through_its_own_interface() {
        let f = factory();
        let open = |path: &str, at| f.open_reserved(&format!("https://localhost:8443{path}"), at, f.reserve_open().unwrap());
        let mut r = open("/film", 0).ok().expect("opens");
        assert_eq!((r.size(), r.status()), (60_000_000_000, 206));
        let mut buf = vec![0; 65_536];
        assert!(r.read_until(&mut buf, None, &mut NoCheckpoint) > 0);
        assert!(r.seek(30_000_000_000));
        let mut got = 0;
        while got < 50 << 20 {
            let n = r.read_until(&mut buf, None, &mut NoCheckpoint);
            assert!(n > 0);
            got += n;
        }
        assert!(r.seek(r.size()));
        assert_eq!(r.read_until(&mut buf, None, &mut NoCheckpoint), 0, "the end, not an error");
        // The registry the player's teardown uses reaches this source too.
        abort_active();
        assert_eq!(r.read_until(&mut buf, None, &mut NoCheckpoint), -1);
        assert!(!r.seek(0));
        drop(r);
        assert!(matches!(open("/forbidden", 0), Err(OpenErr::Local)));
    }

    const LEN: usize = 12 << 20;
    fn byte(at: usize) -> u8 {
        (at / 251) as u8 ^ at as u8
    }

    /// `/old` until `gone`, `/new` always, `/keyed` with its header, `/other` a different file.
    fn serve(gone: Arc<std::sync::atomic::AtomicBool>) -> u16 {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || for stream in listener.incoming() {
            let gone = gone.clone();
            std::thread::spawn(move || {
                let (mut stream, mut head, mut one) = (stream.unwrap(), Vec::new(), [0]);
                while !head.ends_with(b"\r\n\r\n") {
                    if stream.read(&mut one).unwrap_or(0) == 0 { return; }
                    head.push(one[0]);
                }
                let head = String::from_utf8(head).unwrap();
                let retagged = head.starts_with("GET /retagged");
                let open = retagged || head.starts_with("GET /new") || head.starts_with("GET /other")
                    || (head.starts_with("GET /old") && !gone.load(Ordering::Acquire))
                    || (head.starts_with("GET /keyed") && head.contains("X-Key: secret\r\n"));
                if head.starts_with("GET /gateway") {
                    let _ = stream.write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    return;
                }
                if !open {
                    let _ = stream.write_all(b"HTTP/1.1 410 Gone\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    return;
                }
                let tag = if retagged { "b" } else { "a" };
                let len = if head.starts_with("GET /other") { LEN / 2 } else { LEN };
                let range = head.lines().find_map(|l| l.strip_prefix("Range: bytes=")).unwrap();
                let (from, to) = range.split_once('-').unwrap();
                let from: usize = from.parse().unwrap();
                let to = to.parse().unwrap_or(len - 1).min(len - 1);
                let _ = write!(stream, "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {from}-{to}/{len}\r\nETag: \"{tag}\"\r\nConnection: close\r\n\r\n", to + 1 - from);
                let mask = if retagged || head.starts_with("GET /other") { 0xff } else { 0 };
                let _ = stream.write_all(&(from..=to).map(|i| byte(i) ^ mask).collect::<Vec<_>>());
            });
        });
        port
    }

    fn node_config() -> Config {
        Config { memory: 4 << 20, behind: 0, connections: 2, ..Config::new("") }
    }

    #[test]
    fn monitored_startup_waits_for_one_decision_and_disarms_on_origin() {
        let base = format!("http://127.0.0.1:{}/", serve(Arc::new(false.into())));
        let link = Arc::new(RenewableLink::for_film(format!("{base}gateway"), vec![], true));
        let end = Instant::now() + Duration::from_secs(8);
        let opening = std::thread::spawn({
            let link = link.clone();
            move || Held::open(link, node_config(), 0, &mut || Instant::now() < end)
        });
        while !link.observe(false, true).0 {
            assert!(Instant::now() < end);
            std::thread::sleep(Duration::from_millis(10));
        }
        let since = link.lock().lost;
        assert!(link.refused() && link.observe(false, true).0);
        assert_eq!(link.lock().lost, since);
        link.renew_film(format!("{base}new"), vec![], false);
        let (held, reader) = opening.join().unwrap().ok().unwrap();
        assert_eq!(held.size, LEN as i64);
        assert_eq!(link.observe(false, true), (false, false));
        link.renew_film(format!("{base}gateway"), vec![], true);
        assert_eq!(link.lock().current.version, 1);
        assert_eq!(link.lock().readers[0].generation, 1);
        assert!(!link.lock().current.monitor);
        drop((held, reader));
        assert!(link.lock().readers.is_empty());
    }

    #[test]
    fn monitored_pause_expiry_and_buffered_loss_are_distinct() {
        let base = format!("http://127.0.0.1:{}/", serve(Arc::new(false.into())));
        let link = Arc::new(RenewableLink::for_film(format!("{base}new"), vec![], true));
        let end = Instant::now() + Duration::from_secs(8);
        let (_held, reader) = Held::open(link.clone(), node_config(), 0, &mut || Instant::now() < end).ok().unwrap();
        assert_eq!(link.observe(true, true), (false, false));
        link.renew_film(format!("{base}gateway"), vec![], true);
        while reader.stats().retries < 2 {
            assert!(Instant::now() < end);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(link.observe(true, true), (false, false));
        while reader.suspect().is_none() {
            assert_eq!(link.observe(false, false), (false, false));
            assert!(Instant::now() < end);
            std::thread::sleep(Duration::from_millis(10));
        }
        while !link.observe(false, true).0 { assert!(Instant::now() < end); }
        assert!(reader.stats().ready > 0);
        let mut first = [0; 1];
        assert_eq!(reader.read(&mut first, Some(end)), Ok(Some(1)));
        assert_eq!(first[0], byte(0));
        link.renew_film(format!("{base}expired"), vec![], false);
        while !link.refused() {
            assert_eq!(link.observe(false, true), (false, false));
            assert!(Instant::now() < end);
            std::thread::sleep(Duration::from_millis(10));
        }
        link.renew_film(format!("{base}new"), vec![], false);
        assert!(!link.refused());
    }

    #[test]
    fn monitored_empty_read_waits_past_its_deadline_for_matching_origin() {
        let base = format!("http://127.0.0.1:{}/", serve(Arc::new(false.into())));
        let link = Arc::new(RenewableLink::for_film(format!("{base}new"), vec![], true));
        let mut source = ParallelSource::<Any>::open_link(link.clone(), node_config(), 0, OpenReservation::private().unwrap()).ok().unwrap();
        link.renew_film(format!("{base}gateway"), vec![], true);
        let end = Instant::now() + Duration::from_secs(8);
        while !link.observe(false, true).0 {
            assert!(Instant::now() < end);
            std::thread::sleep(Duration::from_millis(10));
        }
        let ready = source.body_receipt().ahead as usize;
        assert!(ready > 0);
        let mut buffer = vec![0; ready];
        let mut pos = 0;
        while pos < ready {
            let n = source.read_until(&mut buffer[pos..], Some(end), &mut NoCheckpoint);
            assert!(n > 0);
            pos += n as usize;
        }
        let renew = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            link.renew_film(format!("{base}new"), vec![], false);
        });
        let mut one = [0];
        assert_eq!(source.read_until(&mut one, Some(Instant::now()), &mut NoCheckpoint), 1);
        assert_eq!(one[0], byte(ready));
        renew.join().unwrap();
    }

    #[test]
    fn only_a_replacement_can_reject_the_reader_and_transport_errors_never_do() {
        let base = format!("http://127.0.0.1:{}/", serve(Arc::new(false.into())));
        let link = Arc::new(RenewableLink::for_film(format!("{base}new"), vec![], true));
        let end = Instant::now() + Duration::from_secs(8);
        let (mut held, reader) = Held::open(link.clone(), node_config(), 0, &mut || Instant::now() < end).ok().unwrap();
        held.note_error(&Error::Changed);
        assert!(!link.failed());
        link.renew_film(format!("{base}new"), vec![], false);
        held.keep_up(&reader);
        assert!(link.lock().readers[0].rejects(&Error::NoRanges));
        for error in [Error::Connect(7), Error::Silent, Error::Status(403), Error::NoCurl] {
            assert!(!link.lock().readers[0].rejects(&error));
            held.note_error(&error);
            assert_eq!(link.observe(false, true), (false, false));
            assert!(!link.failed());
        }
        let mut st = link.lock();
        st.readers[0].renew(&held.now.url, false);
        assert!(!st.readers[0].rejects(&Error::Changed));
    }

    #[test]
    fn monitored_buffer_reports_a_changed_file_before_another_read() {
        let base = format!("http://127.0.0.1:{}/", serve(Arc::new(false.into())));
        let link = Arc::new(RenewableLink::for_film(format!("{base}new"), vec![], true));
        let end = Instant::now() + Duration::from_secs(8);
        let (_held, reader) = Held::open(link.clone(), node_config(), 0, &mut || Instant::now() < end).ok().unwrap();
        assert!(reader.stats().ready > 0);
        link.renew_film(format!("{base}other"), vec![], false);
        while !link.observe(false, true).1 {
            assert!(Instant::now() < end);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(link.failed());
        assert_eq!(reader.position(), 0);
    }

    #[test]
    fn monitored_renewal_rejects_changed_headers_or_cross_origin_credentials() {
        for (next, headers) in [("https://node.test/b", vec![]), ("https://origin.test/b", vec!["X-Test: one".into()])] {
            let link = RenewableLink::for_film("https://node.test/a".into(), vec!["X-Test: one".into()], true);
            link.renew_film(next.into(), headers, false);
            assert_eq!(link.observe(false, true), (false, true));
            assert_eq!(link.lock().current.version, 0);
        }
        let link = RenewableLink::for_film("https://node.test/a".into(), vec![], true);
        link.lock().lost = Some(Instant::now() - Duration::from_secs(61));
        assert!(link.failed());
        link.close();
        link.renew_film("https://origin.test/b".into(), vec![], false);
        assert_eq!(link.lock().current.version, 0);
    }

    fn linked(link: &Arc<RenewableLink>) -> ParallelFactory<Any> {
        let mut f = factory();
        // Room for a few blocks only, so a refusal is met with most of the file still to come.
        f.config = Config { memory: 4 << 20, behind: 0, connections: 2, ..f.config };
        f.link = Some(link.clone());
        f
    }

    fn read_to(r: &mut dyn RangeReader, at: &mut usize, end: usize) {
        let mut buf = vec![0; 65_536];
        while *at < end {
            let n = r.read_until(&mut buf, Some(Instant::now() + Duration::from_secs(20)), &mut NoCheckpoint);
            assert!(n > 0, "{n} at {at}");
            assert!(buf[..n as usize].iter().enumerate().all(|(i, b)| *b == byte(*at + i)));
            *at += n as usize;
        }
    }

    #[test]
    fn a_refused_link_pauses_the_reader_until_a_new_one_comes() {
        for (path, headers) in [("new", vec![]), ("keyed", vec!["X-Key: secret".to_string()])] {
            let gone = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let base = format!("http://127.0.0.1:{}/", serve(gone.clone()));
            let link = Arc::new(RenewableLink::new(format!("{base}old"), vec![]));
            let f = linked(&link);
            let mut r = f.open_reserved("http://spool.invalid/", 0, OpenReservation::private().unwrap()).ok().expect("opens");
            assert_eq!(r.size(), LEN as i64);
            let mut at = 0;
            read_to(&mut *r, &mut at, 1 << 20);
            gone.store(true, Ordering::Release);
            let renewer = std::thread::spawn({
                let link = link.clone();
                move || {
                    while !link.refused() { std::thread::sleep(Duration::from_millis(5)); }
                    std::thread::sleep(Duration::from_millis(200));
                    link.renew(format!("{base}{path}"), headers);
                }
            });
            read_to(&mut *r, &mut at, LEN);
            renewer.join().unwrap();
            assert!(!link.refused());
            assert!(r.seek(5) && r.size() == LEN as i64);
            read_to(&mut *r, &mut { 5 }, 100_000);
        }
    }

    #[test]
    fn a_link_refused_at_the_start_waits_too_and_gives_up_when_none_will_come() {
        let base = format!("http://127.0.0.1:{}/", serve(Arc::new(true.into())));
        let link = Arc::new(RenewableLink::new(format!("{base}old"), vec!["X: a\r\nY: b".into()]));
        assert!(link.lock().current.headers.is_empty(), "no second header through the first");
        let f = linked(&link);
        let answer = |next: Option<&str>| {
            let (link, next) = (link.clone(), next.map(|n| format!("{base}{n}")));
            std::thread::spawn(move || {
                while !link.refused() { std::thread::sleep(Duration::from_millis(5)); }
                match next {
                    Some(url) => link.renew(url, vec![]),
                    None => link.close(),
                }
            })
        };
        let t = answer(Some("new"));
        let mut r = f.open_reserved("", 9, OpenReservation::private().unwrap()).ok().expect("opens");
        read_to(&mut *r, &mut { 9 }, 100_000);
        t.join().unwrap();
        link.renew(format!("{base}old"), vec![]);
        let t = answer(None);
        assert!(matches!(f.open_reserved("", 0, OpenReservation::private().unwrap()), Err(OpenErr::Status(410))));
        t.join().unwrap();
    }

    #[test]
    fn retiring_a_caption_interrupts_a_stalled_file_without_waiting_for_timeout() {
        use std::{io::Read, net::TcpListener, sync::mpsc::channel};
        let _factory = factory();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/subtitles", listener.local_addr().unwrap());
        let stop = AtomicBool::new(true);
        assert_eq!(fetch_selected(&url, Vec::new(), 128, &stop), Err(0));
        stop.store(false, Ordering::Release);
        std::thread::scope(|scope| {
            let (started, wait) = channel();
            let (release, hold) = channel();
            scope.spawn(move || {
                let (mut socket, _) = listener.accept().unwrap();
                socket.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                assert!(socket.read(&mut [0; 128]).unwrap() > 0);
                started.send(()).unwrap();
                // Keep the connection open until the caller has actually returned.
                let _ = hold.recv_timeout(Duration::from_secs(10));
            });
            let (complete, done) = channel();
            let token = &stop;
            scope.spawn(move || { let _ = complete.send(fetch_selected(&url, Vec::new(), 128, token)); });
            wait.recv_timeout(Duration::from_secs(5)).unwrap();
            stop.store(true, Ordering::Release);
            let result = done.recv_timeout(Duration::from_secs(5));
            let _ = release.send(());
            assert_eq!(result, Ok(Err(0)));
        });
    }

    /// Two servers: the first sends everything on to the second, which reports what it was sent.
    #[test]
    fn a_login_is_not_taken_along_to_another_server() {
        use std::io::{Read, Write};
        let heads = Arc::new(Mutex::new(Vec::<(bool, String)>::new()));
        let listen = |second: Option<u16>| {
            let (heads, l) = (heads.clone(), std::net::TcpListener::bind("127.0.0.1:0").unwrap());
            let port = l.local_addr().unwrap().port();
            std::thread::spawn(move || for stream in l.incoming() {
                let heads = heads.clone();
                std::thread::spawn(move || {
                    let (mut stream, mut head, mut one) = (stream.unwrap(), Vec::new(), [0]);
                    while !head.ends_with(b"\r\n\r\n") {
                        if stream.read(&mut one).unwrap_or(0) == 0 { return; }
                        head.push(one[0]);
                    }
                    let head = String::from_utf8(head).unwrap();
                    let range = head.lines().find_map(|l| l.strip_prefix("Range: bytes=")).map(str::to_string);
                    heads.lock().unwrap().push((second.is_some(), head));
                    if let Some(to) = second {
                        let _ = write!(stream, "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:{to}/x\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    } else if let Some((from, to)) = range.as_deref().and_then(|r| r.split_once('-')) {
                        let from: usize = from.parse().unwrap();
                        let to = to.parse().unwrap_or(LEN - 1).min(LEN - 1);
                        let _ = write!(stream, "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {from}-{to}/{LEN}\r\nConnection: close\r\n\r\n", to + 1 - from);
                        let _ = stream.write_all(&(from..=to).map(byte).collect::<Vec<_>>());
                    } else {
                        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
                    }
                });
            });
            port
        };
        let f = factory();
        let first = listen(Some(listen(None)));
        let url = format!("http://127.0.0.1:{first}/film");
        let login = vec!["Authorization: Bearer secret".to_string(), "X-Key: secret".into()];
        assert_eq!(fetch(&url, login.clone(), 100), Ok(b"ok".to_vec()));
        let mut f = f;
        f.link = Some(Arc::new(RenewableLink::new(url, login)));
        let mut r = f.open_reserved("", 0, OpenReservation::private().unwrap()).ok().expect("opens");
        read_to(&mut *r, &mut 0, LEN);
        drop(r);
        let heads = heads.lock().unwrap();
        let (home, away): (Vec<_>, Vec<_>) = heads.iter().partition(|(first, _)| *first);
        assert!(home.len() >= 2 && home.iter().all(|(_, h)| h.matches("secret").count() == 2));
        assert!(away.len() >= 2 && away.iter().all(|(_, h)| !h.contains("secret")));
    }
}

/// One bounded, fully received Silo playlist or MPEG-TS segment.
struct Segment { bytes: Vec<u8>, at: usize, reservation: OpenReservation }

impl RangeReader for Segment {
    fn body_receipt(&mut self) -> crate::stream::BodyReceipt {
        crate::stream::BodyReceipt { ahead: self.size() - self.at as i64, finished: true, stepped: false }
    }
    fn body_complete(&self) -> bool { self.at == self.bytes.len() }
    fn drain_available(&mut self, _: &mut [u8]) -> c_int { 0 }
    fn read_until(&mut self, dst: &mut [u8], _: Option<Instant>, _: &mut dyn Checkpoint) -> c_int {
        if self.reservation.abort.as_ref().is_some_and(|a| a.is_set()) { return -1 }
        let n = dst.len().min(self.bytes.len() - self.at);
        dst[..n].copy_from_slice(&self.bytes[self.at..self.at+n]);
        self.at += n;
        n as c_int
    }
    fn seek(&mut self, to: i64) -> bool {
        if !(0..=self.size()).contains(&to) { return false }
        self.at = to as usize;
        true
    }
    fn reopen_until(&mut self, _: &str, _: Option<Instant>, _: &mut dyn Checkpoint) -> Result<(), OpenErr> {
        Err(OpenErr::Local)
    }
    fn size(&self) -> i64 { self.bytes.len() as i64 }
    fn status(&self) -> c_int { 200 }
    fn body_failure(&self) -> Option<BodyFailure> { None }
    fn note_reopen_unsent(&mut self, _: i64) {}
    fn abort(&self) { if let Some(a) = &self.reservation.abort { a.signal(); } }
}
