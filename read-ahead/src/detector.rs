use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SuspectReason {
    Connection,
    Silence,
    Gateway,
}

/// Evidence for the current link only. Generation starts at zero and advances on every renew.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Suspect {
    pub generation: u32,
    pub reason: SuspectReason,
}

const SECOND: Duration = Duration::from_secs(1);

#[derive(Default)]
pub(super) struct Detector {
    epoch: u64,
    paused: bool,
    active: usize,
    quiet: Option<Instant>,
    probe: Option<Instant>,
    retry_fresh: bool,
    failure: Option<Instant>,
    gateway: bool,
    reason: Option<SuspectReason>,
}

impl Detector {
    fn reset(&mut self, paused: bool) {
        *self = Self { epoch: self.epoch + 1, paused, ..Self::default() };
    }

    pub(super) fn start(&mut self, now: Instant) -> (u64, bool) {
        self.active += 1;
        if !self.paused {
            self.quiet.get_or_insert(now);
        }
        (self.epoch, self.retry_fresh)
    }

    pub(super) fn invalidate(&mut self) { self.reset(self.paused); }

    pub(super) fn progress(&mut self, now: Instant) {
        self.quiet = (self.active > 0 && !self.paused).then_some(now);
        self.probe = None;
        self.failure = None;
        self.retry_fresh = false;
        self.gateway = false;
        self.reason = None;
    }

    pub(super) fn probe_ended(&mut self, now: Instant) {
        // A failed probe is not a byte. Preserve independent failure evidence
        // and require a new observation before reporting silence.
        self.probe = None;
        self.quiet = Some(now);
    }

    pub(super) fn bytes(&mut self, job: &Job, now: Instant) {
        if self.current(job) {
            self.progress(now);
        }
    }

    pub(super) fn current(&self, job: &Job) -> bool {
        job.watch.is_some_and(|(epoch, _)| epoch == self.epoch) && !self.paused
    }

    pub(super) fn finish(&mut self, job: &Job, result: Option<i32>, status: i32, now: Instant) {
        if !job.watch.is_some_and(|(epoch, _)| epoch == self.epoch) {
            return;
        }
        self.active -= 1;
        if self.paused {
            return;
        }
        if self.active == 0 {
            self.quiet = None;
            self.probe = None;
        }
        if matches!(status, 401 | 403 | 404 | 410) {
            self.reset(false);
            return;
        }
        if matches!(status, 502..=504) {
            if self.gateway {
                self.reason = Some(SuspectReason::Gateway);
            }
            self.gateway = true;
        } else {
            self.gateway = false;
        }
        // CURLE_COULDNT_CONNECT necessarily tried a connection. A send/receive
        // failure on a pooled socket is only a reason to try a fresh one.
        if matches!(result, Some(7 | 55 | 56)) && matches!(status, 0 | 206) {
            self.retry_fresh = true;
            if result == Some(7) || job.watch.is_some_and(|(_, fresh)| fresh) {
                let first = *self.failure.get_or_insert(now);
                if now.duration_since(first) >= SECOND {
                    self.reason = Some(SuspectReason::Connection);
                }
            }
        }
    }

    fn signal(&self, now: Instant) -> Option<SuspectReason> {
        self.reason.or_else(|| {
            let quiet = self.quiet?;
            let probe = self.probe?;
            (now.duration_since(quiet) >= SECOND * 5 && now.duration_since(probe) >= SECOND)
                .then_some(SuspectReason::Silence)
        })
    }
}

impl State {
    // Use the spare worker for one fresh range. Never reserve a slot or
    // displace real work. Warm traffic alone is not evidence of demand.
    pub(super) fn probe(&mut self, now: Instant) -> Option<Job> {
        let d = self.detector.as_mut()?;
        if self.error.is_some() || d.probe.is_some() || d.reason.is_some()
            || now.duration_since(d.quiet?) < SECOND {
            return None;
        }
        d.probe = Some(now);
        Some(Job {
            slot: usize::MAX, from: self.pos, to: self.pos,
            url: self.landed.clone().unwrap_or_else(|| self.url.clone()),
            home: self.url.clone(), etag: self.etag.clone(), renewals: self.renewals,
            watch: Some((d.epoch, true)), probe: Some(now),
        })
    }

    pub(super) fn probing(&self, job: &Job) -> bool {
        self.detector.as_ref().is_some_and(|d| d.current(job) && d.probe == job.probe && d.probe.is_some())
    }
}

impl ReadAhead {
    /// Opt in to fresh connection checks. Ordinary open never probes.
    pub fn open_monitored(config: Config, at: i64) -> Result<Self, Error> {
        Self::open_inner(config, at, true)
    }

    /// Suppress observations across a playback pause. This does not pause I/O.
    pub fn set_monitor_paused(&self, paused: bool) {
        if let Some(d) = &mut self.shared.lock().detector {
            if d.paused != paused {
                // Keep counting live jobs so resume can observe a request
                // that was already open when playback paused.
                d.paused = paused;
                d.progress(Instant::now());
            }
        }
    }

    /// Nonblocking snapshot. Retry later on contention. Never consumes a signal.
    pub fn suspect(&self) -> Option<Suspect> {
        self.suspect_at(Instant::now())
    }

    fn suspect_at(&self, now: Instant) -> Option<Suspect> {
        let st = self.shared.state.try_lock().ok()?;
        if st.closed || st.error.is_some() || (st.size >= 0 && st.pos >= st.size) {
            return None;
        }
        Some(Suspect { generation: st.renewals, reason: st.detector.as_ref()?.signal(now)? })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use SuspectReason::*;

    fn reader(monitored: bool) -> ReadAhead {
        let mut config = Config::new("");
        config.connections = 2;
        config.behind = 0;
        config.memory = 4 * BLOCK;
        let (r, _) = ReadAhead::allocate(config, 0, monitored);
        let mut st = r.shared.lock();
        st.size = (8 * BLOCK) as i64;
        drop(st);
        r
    }

    fn pick(r: &ReadAhead, now: Instant) -> Job {
        r.shared.lock().pick(0, false, &r.shared.config, now).unwrap()
    }

    fn end(r: &ReadAhead, job: &Job, code: i32, status: i32, now: Instant) {
        settle(&mut r.shared.lock(), job, Some(code), status, None, None, now);
    }

    fn body(r: &ReadAhead, job: &Job) -> usize {
        let now = Instant::now();
        let mut t = Transfer {
            shared: &r.shared, id: 0, job, status: 206, range: Some((job.from, (8 * BLOCK) as i64)),
            etag: None, checked: false, verdict: None, last: now, started: now,
        };
        on_body(&mut 42, 1, 1, &mut t as *mut Transfer as *mut c_void)
    }

    #[test]
    fn retries_use_real_backoff_and_require_fresh_spaced_failures() {
        for code in [7, 55, 56] {
            let r = reader(true);
            let start = Instant::now();
            let mut now = start;
            for i in 0..6 {
                let job = pick(&r, now);
                assert_eq!(job.watch.unwrap().1, i != 0);
                end(&r, &job, code, 0, now);
                if i < 5 {
                    assert_eq!(r.suspect(), None);
                    now = r.shared.lock().slots[job.slot].retry_at;
                }
            }
            assert_eq!(now - start, Duration::from_millis(1500));
            let expected = Some(Suspect { generation: 0, reason: Connection });
            assert_eq!(r.suspect(), expected);
            assert_eq!(r.suspect(), expected);
            assert_eq!(r.stats().retries, 6);
        }
    }

    #[test]
    fn fresh_silence_only_while_active() {
        let r = reader(true);
        let now = Instant::now();
        let later = now + 5 * SECOND;
        assert!(r.shared.lock().probe(later).is_none());
        let job = pick(&r, now);
        assert_eq!(r.suspect_at(later), None);
        let probe = r.shared.lock().probe(now + SECOND).unwrap();
        assert_eq!(probe.watch, Some((0, true)));
        assert!(r.shared.lock().probe(later).is_none());
        assert_eq!(r.suspect_at(later - Duration::from_millis(1)), None);
        assert_eq!(r.suspect_at(later).unwrap().reason, Silence);
        assert_eq!(body(&r, &probe), 0);
        assert_eq!(r.stats().downloaded, 0);
        assert_eq!(r.suspect_at(later), None);
        end(&r, &job, 28, 0, later);
        assert!(r.shared.lock().probe(later + 5 * SECOND).is_none());
    }

    #[test]
    fn concurrent_progress_clears_all_evidence_and_delivers_bytes() {
        let r = reader(true);
        let now = Instant::now();
        r.shared.lock().wide = true;
        let first = pick(&r, now);
        let second = r.shared.lock().pick(1, false, &r.shared.config, now).unwrap();
        end(&r, &second, 7, 0, now);
        r.shared.lock().probe(now + SECOND).unwrap();
        assert_eq!(body(&r, &first), 1);
        assert_eq!(r.suspect_at(now + 6 * SECOND), None);
        let mut byte = [0];
        assert_eq!(r.read(&mut byte, Some(now)), Ok(Some(1)));
        assert_eq!(byte, [42]);
        end(&r, &first, 7, 206, now + 2 * SECOND);
        assert_eq!(r.suspect(), None);
    }

    #[test]
    fn status_sequence_and_renewal() {
        let r = reader(true);
        let mut now = Instant::now();
        for status in [502, 500, 503, 504] {
            assert_eq!(r.suspect(), None);
            end(&r, &pick(&r, now), 0, status, now);
            now += SECOND;
        }
        assert_eq!(r.suspect().unwrap().reason, Gateway);
        let old = pick(&r, now);
        r.shared.lock().etag = Some("\"one\"".into());
        r.renew("");
        end(&r, &old, 0, 503, now);
        for i in 1..=2 {
            assert_eq!(r.suspect(), None);
            now += 2 * SECOND;
            end(&r, &pick(&r, now), 0, 502, now);
            if i == 2 {
                assert_eq!(r.suspect(), Some(Suspect { generation: 1, reason: Gateway }));
            }
        }
    }

    #[test]
    fn expired_links_keep_the_existing_error() {
        for status in [401, 403, 404, 410] {
            let r = reader(true);
            let now = Instant::now();
            end(&r, &pick(&r, now), 0, 502, now);
            end(&r, &pick(&r, now), 0, status, now);
            assert_eq!(r.suspect_at(now + 60 * SECOND), None);
            assert_eq!(r.wait(now), Err(Error::Status(status)));
        }
    }

    #[test]
    fn pause_seek_renew_and_contention() {
        let r = reader(true);
        let now = Instant::now();
        let job = pick(&r, now);
        let stale = r.shared.lock().probe(now + SECOND).unwrap();
        r.set_monitor_paused(true);
        assert_eq!(r.suspect_at(now + 10 * SECOND), None);
        r.set_monitor_paused(false);
        r.shared.lock().probe(now + 2 * SECOND).unwrap();
        assert_eq!(r.suspect_at(now + 6 * SECOND).unwrap().reason, Silence);
        r.seek((5 * BLOCK) as i64);
        end(&r, &job, 7, 0, now);
        let next = pick(&r, now);
        r.shared.lock().probe(now + SECOND).unwrap();
        assert_eq!(body(&r, &stale), 0);
        assert_eq!(r.suspect_at(now + 5 * SECOND).unwrap().reason, Silence);
        let lock = r.shared.lock();
        assert_eq!(r.suspect_at(now + 5 * SECOND), None);
        drop(lock);
        r.shared.lock().etag = Some("\"one\"".into());
        r.renew("");
        end(&r, &next, 7, 0, now);
        assert_eq!(r.suspect_at(now + 10 * SECOND), None);
    }

    #[test]
    fn held_window_and_seek_cannot_inherit_failures() {
        let r = reader(true);
        let now = Instant::now();
        let old = pick(&r, now);
        r.seek((4 * BLOCK) as i64);
        end(&r, &old, 7, 0, now);
        let mut st = r.shared.lock();
        st.wide = true;
        for i in 0..4 {
            let job = st.pick(0, false, &r.shared.config, now).unwrap();
            st.slots[job.slot].filled = BLOCK;
            st.detector.as_mut().unwrap().bytes(&job, now);
            settle(&mut st, &job, Some(0), 206, None, None, now);
            assert_eq!(job.from, ((4 + i) * BLOCK) as i64);
        }
        assert!(st.pick(0, false, &r.shared.config, now).is_none());
        assert!(st.probe(now + 60 * SECOND).is_none());
        drop(st);
        assert!(r.stats().ready >= r.capacity());
        assert_eq!(r.suspect_at(now + 60 * SECOND), None);
    }

    #[test]
    fn refusal_spacing_and_byte_reset() {
        for (elapsed, expected) in [(999, false), (1000, true)] {
            let r = reader(true);
            let now = Instant::now();
            end(&r, &pick(&r, now), 7, 0, now);
            let later = now + Duration::from_millis(elapsed);
            end(&r, &pick(&r, later), 7, 0, later);
            assert_eq!(r.suspect().is_some(), expected);
            let retry = pick(&r, later + SECOND);
            assert_eq!(body(&r, &retry), 1);
            assert_eq!(r.suspect(), None);
        }
    }

    #[test]
    fn renewal_same_url_rejects_late_body_and_settlement() {
        let r = reader(true);
        let now = Instant::now();
        r.shared.lock().etag = Some("\"one\"".into());
        let job = pick(&r, now);
        r.shared.lock().slots[job.slot].fails = 4;
        r.renew("");
        r.renew("");
        let mut t = Transfer {
            shared: &r.shared, id: 0, job: &job, status: 206, range: None,
            etag: None, checked: true, verdict: None, last: now, started: now,
        };
        assert_eq!(on_body(&mut 42, 1, 1, &mut t as *mut Transfer as *mut c_void), 0);
        // Simulate renewal between the unlocked copy and its publication.
        assert_eq!(publish(&t, 1, now), 0);
        end(&r, &job, 7, 0, now + 10 * SECOND);
        let st = r.shared.lock();
        assert_eq!(st.active, 0);
        assert_eq!(st.slots[job.slot].fails, 0);
        assert_eq!(st.stats, Stats { requests: 1, ..Stats::default() });
        assert!(st.error.is_none());
        assert_eq!(st.renewals, 2);
        drop(st);
        assert_eq!(pick(&r, Instant::now()).from, 0);
    }

    #[test]
    fn renewal_requires_strong_identity_only_when_monitored_and_established() {
        for tag in [None, Some("W/\"weak\""), Some("\"broken"), Some("\"a\" \"b\"")] {
            let r = reader(true);
            r.shared.lock().etag = tag.map(str::to_owned);
            r.renew("");
            assert_eq!(r.wait(Instant::now()), Err(Error::Changed));
        }
        let r = reader(false);
        let job = pick(&r, Instant::now());
        r.renew("");
        assert_eq!(body(&r, &job), 1);
        assert_eq!(r.stats().ready, 1);
    }

    #[test]
    fn renewal_in_flight_before_first_byte_and_after_seek() {
        let r = reader(true);
        r.shared.lock().size = -1;
        let old = pick(&r, Instant::now());
        r.renew("");
        assert_eq!(body(&r, &old), 0);
        assert_eq!(r.size(), None);
        end(&r, &old, 0, 403, Instant::now());
        let current = pick(&r, Instant::now());
        r.seek((5 * BLOCK) as i64);
        r.renew("");
        end(&r, &current, 7, 0, Instant::now());
        assert_eq!(r.shared.lock().active, 0);
        assert_eq!(r.stats().retries, 0);
    }

    #[test]
    fn default_reader_does_not_observe_or_probe() {
        let r = reader(false);
        let now = Instant::now();
        for _ in 0..2 {
            let job = pick(&r, now);
            assert_eq!(job.watch, None);
            assert!(r.shared.lock().probe(now + SECOND).is_none());
            end(&r, &job, 0, 502, now);
        }
        assert_eq!(r.suspect(), None);
    }
}

// Exercise the actual worker loop and dynamically loaded curl inside the
// network-disabled test container. Only an ephemeral loopback socket is used.
#[cfg(test)]
mod workers {
    use super::*;
    use std::net::{Ipv4Addr, TcpListener, TcpStream};

    fn open() -> (TcpListener, ReadAhead) {
        let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        socket.set_nonblocking(true).unwrap();
        let mut config = Config::new(&format!("http://{}/", socket.local_addr().unwrap()));
        config.connections = 1;
        config.behind = 0;
        config.memory = 3 * BLOCK;
        (socket, ReadAhead::open_monitored(config, 0).unwrap())
    }

    fn until<T>(limit: Instant, mut f: impl FnMut() -> Option<T>) -> T {
        loop {
            if let Some(value) = f() {
                return value;
            }
            assert!(Instant::now() < limit, "worker deadline");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn accept(socket: &TcpListener, limit: Instant) -> TcpStream {
        let mut stream = until(limit, || socket.accept().ok()).0;
        stream.set_read_timeout(Some(SECOND)).unwrap();
        let mut buf = [0; 2048];
        let mut n = 0;
        while !buf[..n].ends_with(b"\r\n\r\n") {
            let got = stream.read(&mut buf[n..]).unwrap();
            assert!(got > 0);
            n += got;
        }
        stream
    }

    #[test]
    fn gateway_without_consuming_the_error_body() {
        let (socket, reader) = open();
        let limit = Instant::now() + 2 * SECOND;
        for _ in 0..2 {
            accept(&socket, limit).write_all(
                b"HTTP/1.1 503 Busy\r\nContent-Length: 1\r\nConnection: close\r\n\r\nx"
            ).unwrap();
        }
        assert_eq!(until(limit, || reader.suspect()).reason, SuspectReason::Gateway);
        assert_eq!(reader.stats().downloaded, 0);
    }

    #[test]
    fn refusal_after_one_real_byte_keeps_the_reader_alive() {
        let (socket, reader) = open();
        let mut stream = accept(&socket, Instant::now() + SECOND);
        drop(socket);
        let start = Instant::now();
        stream.write_all(
            b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-1/2\r\nContent-Length: 2\r\nConnection: close\r\n\r\nx"
        ).unwrap();
        drop(stream);
        let mut byte = [0];
        assert_eq!(reader.read(&mut byte, Some(start + SECOND)), Ok(Some(1)));
        assert_eq!(byte, [b'x']);
        let signal = until(start + 3 * SECOND, || reader.suspect());
        assert_eq!(signal.reason, SuspectReason::Connection);
        eprintln!("connection after {} ms", start.elapsed().as_millis());
        assert!(start.elapsed() >= SECOND);
        assert_eq!(reader.read(&mut byte, Some(Instant::now())), Ok(None));
    }

    #[test]
    fn renewal_interrupts_silent_range_and_probe_and_preserves_held_data() {
        let (socket, reader) = open();
        let mut first = accept(&socket, Instant::now() + SECOND);
        first.write_all(b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-3/4\r\nETag: \"one\"\r\nContent-Length: 4\r\n\r\nab").unwrap();
        until(Instant::now() + SECOND, || (reader.stats().ready == 2).then_some(()));
        let mut probe = accept(&socket, Instant::now() + 2 * SECOND);
        let start = Instant::now();
        let url = reader.shared.config.url.clone();
        reader.renew(&url);
        let mut replacement = accept(&socket, start + SECOND);
        for stream in [&mut first, &mut probe] {
            stream.set_read_timeout(Some(SECOND)).unwrap();
            assert_eq!(stream.read(&mut [0]).unwrap(), 0);
        }
        eprintln!("silent range and probe closed in {} ms", start.elapsed().as_millis());
        assert!(start.elapsed() < SECOND);
        assert_eq!(reader.stats().ready, 2);
        replacement.write_all(b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 2-3/4\r\nETag: \"one\"\r\nContent-Length: 2\r\n\r\ncd").unwrap();
        until(start + 2 * SECOND, || (reader.stats().ready == 4).then_some(()));
        let mut bytes = [0; 4];
        assert_eq!(reader.read(&mut bytes, Some(Instant::now())), Ok(Some(4)));
        assert_eq!(&bytes, b"abcd");
        assert_eq!(reader.stats().retries, 0);
    }

    #[test]
    fn renewal_twice_switches_origin_and_discards_the_intermediate_request() {
        let (socket, reader) = open();
        let other = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        other.set_nonblocking(true).unwrap();
        let limit = Instant::now() + 2 * SECOND;
        let mut first = accept(&socket, limit);
        first.write_all(b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-1/2\r\nETag: \"one\"\r\nContent-Length: 2\r\n\r\na").unwrap();
        until(limit, || (reader.stats().ready == 1).then_some(()));
        let next = format!("http://{}/", other.local_addr().unwrap());
        reader.renew(&next);
        let mut intermediate = accept(&other, limit);
        reader.renew(&next);
        let mut final_stream = accept(&other, limit);
        assert_eq!(intermediate.read(&mut [0]).unwrap(), 0);
        final_stream.write_all(b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 1-1/2\r\nETag: \"one\"\r\nContent-Length: 1\r\n\r\nb").unwrap();
        until(limit, || (reader.stats().ready == 2).then_some(()));
        let mut bytes = [0; 2];
        assert_eq!(reader.read(&mut bytes, Some(limit)), Ok(Some(2)));
        assert_eq!(&bytes, b"ab");
        assert_eq!(reader.shared.lock().renewals, 2);
        assert_eq!(reader.stats().retries, 0);
    }

    #[test]
    fn renewal_rejects_changed_or_missing_identity_without_mixing() {
        for (size, tag) in [(3, "\"two\""), (4, "\"one\""), (3, "W/\"one\""), (3, "")] {
            let (socket, reader) = open();
            let limit = Instant::now() + SECOND;
            let mut first = accept(&socket, limit);
            first.write_all(b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-2/3\r\nETag: \"one\"\r\nContent-Length: 3\r\n\r\na").unwrap();
            until(limit, || (reader.stats().ready == 1).then_some(()));
            reader.renew(&reader.shared.config.url);
            let mut replacement = accept(&socket, limit);
            write!(replacement, "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 1-2/{size}\r\nETag: {tag}\r\nContent-Length: 2\r\n\r\nbc").unwrap();
            let mut bytes = [0; 3];
            assert_eq!(reader.read(&mut bytes, Some(limit)), Ok(Some(1)));
            assert_eq!(bytes[0], b'a');
            assert_eq!(reader.read(&mut bytes, Some(limit)), Err(Error::Changed));
            assert_eq!(reader.stats().downloaded, 1);
        }
    }

    #[test]
    fn silence_requires_a_second_socket() {
        let start = Instant::now();
        let (socket, reader) = open();
        let first = accept(&socket, start + SECOND);
        let fresh = accept(&socket, start + 3 * SECOND);
        let signal = until(start + 6 * SECOND, || reader.suspect());
        assert_eq!(signal.reason, SuspectReason::Silence);
        eprintln!("silence after {} ms", start.elapsed().as_millis());
        assert!(start.elapsed() >= 5 * SECOND);
        assert_eq!(reader.stats().requests, 1);
        assert_eq!(reader.stats().dropped, 0);
        reader.set_monitor_paused(true);
        assert_eq!(reader.suspect(), None);
        drop((first, fresh));
    }
}
