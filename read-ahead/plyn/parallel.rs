//! [`RangeReader`] over the `read-ahead` crate: the same questions `ff.rs` asks [`CurlSource`],
//! answered from several connections and a large buffer. A child of `curlio.rs`, so that teardown
//! reaches it through the same registry.
use super::*;
pub use read_ahead::Config;
use read_ahead::{Error, ReadAhead};
use std::time::{Duration, Instant};

/// How soon a blocked read notices teardown.
const SLICE: Duration = Duration::from_millis(50);

pub struct ParallelSource<A: UrlAuthorizer> {
    url: String,
    reader: ReadAhead,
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
        let source = ParallelSource { url, reader, reservation, failure: None, status: 206, policy: std::marker::PhantomData };
        // Like `CurlSource`, an open has succeeded once the server has answered with this range.
        while source.reader.size().is_none() {
            if source.aborted() {
                return Err(OpenErr::Aborted);
            }
            source.reader.wait(Instant::now() + SLICE).map_err(open_error)?;
        }
        Ok(source)
    }
    fn aborted(&self) -> bool {
        self.reservation.abort.as_ref().is_some_and(|a| a.is_set())
    }
}

impl<A: UrlAuthorizer> RangeReader for ParallelSource<A> {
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
        loop {
            if self.aborted() {
                return -1;
            }
            let slice = Instant::now() + SLICE;
            match self.reader.read(dst, Some(deadline.map_or(slice, |d| d.min(slice)))) {
                Ok(Some(n)) => return n as c_int,
                Ok(None) if deadline.is_some_and(|d| Instant::now() >= d) => return READ_DEADLINE,
                Ok(None) => {
                    if pacer.before_wait().is_err() {
                        return READ_STOPPED;
                    }
                }
                Err(e) => {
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
        if self.aborted() || to < 0 || to > self.size() || !A::allows(&self.url) {
            return false;
        }
        self.failure = None;
        self.reader.seek(to);
        true
    }
    fn reopen_until(&mut self, url: &str, _: Option<Instant>, _: &mut dyn Checkpoint) -> Result<(), OpenErr> {
        if self.aborted() {
            return Err(OpenErr::Aborted);
        }
        if !A::allows(url) {
            return Err(OpenErr::Local);
        }
        self.reader.renew(url);
        self.url = url.into();
        Ok(())
    }
    fn size(&self) -> i64 {
        self.reader.size().unwrap_or(-1)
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
        let config = Config { url: url.into(), ..self.config.clone() };
        match ParallelSource::<A>::open(config, at, reservation) {
            Ok(s) => Ok(Box::new(s)),
            Err(OpenErr::RangeIgnored) => self.plain.open_reserved(url, at, self.plain.reserve_open()?),
            Err(e) => Err(e),
        }
    }
    fn open_reserved_on_origin(&self, url: &str, origin: &Origin, reservation: OpenReservation,
        deadline: Option<Instant>, checkpoint: &mut dyn Checkpoint) -> Result<Box<dyn RangeReader>, OpenErr> {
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
        ParallelFactory { config, plain: AuthorizingRangeFactory::new() }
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
}
