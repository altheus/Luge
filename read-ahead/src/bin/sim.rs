//! Plays a made-up film against the test server and reports waits.
//!
//! The picture side is modelled on Plyn: a reader takes bytes into a 10 MiB queue, and playing
//! takes them out at the film's bitrate. `one` replaces the read-ahead with Plyn's present
//! download: one connection, nothing beyond that queue.
use read_ahead::{curl, plan, raw, Config, ReadAhead, Request, BLOCK};
use std::ffi::{c_char, c_void, CString};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

const QUEUE: i64 = 10 << 20;

fn word(i: i64) -> u64 {
    let mut x = (i as u64).wrapping_mul(0x9E3779B97F4A7C15);
    x ^= x >> 29;
    x = x.wrapping_mul(0xBF58476D1CE4E5B9);
    x ^ x >> 32
}
fn check(at: i64, b: &[u8]) {
    for (i, v) in b.iter().enumerate().step_by(61) {
        let o = at + i as i64;
        assert_eq!(*v, word(o / 8).to_le_bytes()[(o % 8) as usize], "wrong byte at {o}");
    }
}

/// Spider-Man's shape: 65 Mbit/s on average, scenes of 95, moments of 120.
fn film() -> Vec<plan::Point> {
    let mut byte = 5_000_000;
    (0..=7200)
        .map(|s| {
            let p = plan::Point { ms: s * 1000, byte };
            byte += match s % 180 { 60..=99 => 11_900_000, 100..=104 => 15_000_000, _ => 6_800_000 };
            p
        })
        .collect()
}

#[derive(Default)]
struct One { at: i64, got: i64, taken: i64, epoch: u64, stop: bool }
type OneShared = Arc<(Mutex<One>, Condvar)>;
struct OneCtx(OneShared, u64);
extern "C" fn one_body(d: *mut c_char, s: usize, n: usize, c: *mut c_void) -> usize {
    let c = unsafe { &*(c as *const OneCtx) };
    let (m, v) = &*c.0;
    let mut st = m.lock().unwrap();
    while !st.stop && st.epoch == c.1 && st.got - st.taken > QUEUE {
        st = v.wait(st).unwrap();
    }
    if st.stop || st.epoch != c.1 {
        return 0;
    }
    check(st.at + st.got, unsafe { std::slice::from_raw_parts(d as *const u8, s * n) });
    st.got += (s * n) as i64;
    s * n
}

enum Source { Many(Arc<ReadAhead>), One(OneShared) }

struct Player {
    source: Source,
    film: Vec<plan::Point>,
    /// Bytes read into the queue since the last jump.
    queue: Arc<(Mutex<(i64, i64, u64)>, Condvar)>,
    from: i64,
}

impl Player {
    fn new(kind: &str, url: &str, ca: &str, at: i64, mem: usize, film: Vec<plan::Point>) -> Self {
        let queue = Arc::new((Mutex::new((0i64, 0i64, 0u64)), Condvar::new()));
        let source = if kind == "one" {
            let sh: OneShared = Arc::new((Mutex::new(One { at, ..Default::default() }), Condvar::new()));
            let (s2, url, ca) = (sh.clone(), url.to_string(), ca.to_string());
            std::thread::spawn(move || loop {
                let (at, epoch) = {
                    let st = s2.0.lock().unwrap();
                    if st.stop { return }
                    (st.at + st.got, st.epoch)
                };
                let c = curl().unwrap();
                let ctx = OneCtx(s2.clone(), epoch);
                unsafe {
                    let e = (c.easy_init)();
                    let l = c.prepare(e, &Request { url: &url, user_agent: "sim", ca_file: Some(&ca), headers: &[] });
                    (c.setopt)(e, raw::RANGE, CString::new(format!("{at}-")).unwrap().as_ptr());
                    (c.setopt)(e, raw::WRITEFUNCTION, one_body as extern "C" fn(*mut c_char, usize, usize, *mut c_void) -> usize);
                    (c.setopt)(e, raw::WRITEDATA, &ctx as *const OneCtx as *const c_void);
                    (c.easy_perform)(e);
                    (c.easy_cleanup)(e);
                    (c.slist_free)(l);
                }
            });
            Source::One(sh)
        } else {
            let mut cfg = Config::new(url);
            cfg.ca_file = Some(ca.into());
            cfg.memory = mem;
            let ra = Arc::new(ReadAhead::open(cfg, at).unwrap());
            let (r, q) = (ra.clone(), queue.clone());
            std::thread::spawn(move || {
                let mut buf = vec![0u8; 256 << 10];
                loop {
                    let mut st = q.0.lock().unwrap();
                    while st.0 - st.1 > QUEUE { st = q.1.wait(st).unwrap() }
                    if st.2 == u64::MAX { return }
                    let epoch = st.2;
                    let at = r.position();
                    drop(st);
                    let n = r.read(&mut buf, Some(Instant::now() + Duration::from_millis(20))).expect("read");
                    let mut st = q.0.lock().unwrap();
                    if let (Some(n), true) = (n, st.2 == epoch) { check(at, &buf[..n]); st.0 += n as i64 }
                }
            });
            Source::Many(ra)
        };
        Player { source, film, queue, from: at }
    }
    /// Bytes here since the last jump, in the queue or behind it.
    fn have(&self) -> i64 {
        match &self.source {
            Source::One(s) => s.0.lock().unwrap().got,
            Source::Many(r) => { let q = self.queue.0.lock().unwrap().0; q + r.stats().ready }
        }
    }
    fn take(&self, upto: i64) {
        match &self.source {
            Source::One(s) => { s.0.lock().unwrap().taken = upto; s.1.notify_all() }
            Source::Many(_) => { self.queue.0.lock().unwrap().1 = upto; self.queue.1.notify_all() }
        }
    }
    fn jump(&mut self, to: i64) {
        self.from = to;
        match &self.source {
            Source::One(s) => { let mut st = s.0.lock().unwrap(); *st = One { at: to, epoch: st.epoch + 1, ..Default::default() }; s.1.notify_all() }
            Source::Many(r) => { let mut q = self.queue.0.lock().unwrap(); q.0 = 0; q.1 = 0; q.2 += 1; r.seek(to); self.queue.1.notify_all() }
        }
    }
    /// Waits until ready to play from `ms`. `ahead` says whether to look along the film first.
    fn ready(&self, ms: i64, ahead: bool, floor: i64) -> f64 {
        let t = Instant::now();
        loop {
            let floor_bytes = plan::byte_at(&self.film, ms + floor) - self.from;
            let mut need = floor_bytes;
            if let (Source::Many(r), true) = (&self.source, ahead) {
                let s = r.stats();
                if s.rate > 0 { need = need.max(plan::start(&self.film, ms, s.rate, r.capacity(), floor).bytes) }
            }
            // Plyn's queue holds no more than this, so a longer wait would never end.
            if let Source::One(s) = &self.source { need = need.min(s.0.lock().unwrap().taken + QUEUE) }
            if self.have() >= need { return t.elapsed().as_secs_f64() }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    /// Plays `secs` of film from `ms`; returns stalls and seconds spent in them.
    fn play(&self, ms: i64, secs: i64) -> (u32, f64, f64) {
        let (mut at, mut stalls, mut lost, mut low) = (ms as f64, 0, 0.0, f64::MAX);
        let mut last = Instant::now();
        while at < (ms + secs * 1000) as f64 {
            std::thread::sleep(Duration::from_millis(10));
            let used = plan::byte_at(&self.film, at as i64 + 40) - self.from;
            if self.have() < used {
                stalls += 1;
                lost += self.ready(at as i64, matches!(self.source, Source::Many(_)), 1000);
                last = Instant::now();
                continue;
            }
            self.take(used);
            at += last.elapsed().as_secs_f64() * 1000.0;
            last = Instant::now();
            if at > (ms + 10_000) as f64 { low = low.min(plan::held_ms(&self.film, self.from + used, self.from + self.have()) as f64 / 1000.0) }
        }
        (stalls, lost, low)
    }
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (kind, url, ca, test) = (&a[1], &a[2], &a[3], &a[4]);
    let mem = a.get(5).and_then(|m| m.parse::<usize>().ok()).unwrap_or(96) << 20;
    let film = film();
    let begin = |s: i64| plan::byte_at(&film, s * 1000);
    match test.as_str() {
        // Start 20 seconds before a heavy scene and play through it and on.
        "film" => {
            let p = Player::new(kind, url, ca, begin(40), mem, film.clone());
            let start = p.ready(40_000, true, 1000);
            let secs = a.get(6).and_then(|s| s.parse().ok()).unwrap_or(90);
            let (n, lost, low) = p.play(40_000, secs);
            println!("{kind:4} start {start:.2} s, {n} stalls, {lost:.1} s waiting, least held after 10 s: {low:.1} s of film");
            if let Source::Many(r) = &p.source { println!("     {:?}", r.stats()) }
        }
        "skip" => {
            let mut p = Player::new(kind, url, ca, begin(40), mem, film.clone());
            p.ready(40_000, true, 1000);
            p.play(40_000, 5);
            let mut t = Vec::new();
            for to in [1000, 2500, 1210, 4000, 3000, 5000] {
                p.jump(begin(to));
                t.push(p.ready(to * 1000, false, 1000));
                p.play(to * 1000, 3);
            }
            println!("{kind:4} skips {:.2?} s", t);
        }
        // Read a stretch as fast as it comes.
        "speed" => {
            let mut c = Config::new(url);
            c.ca_file = Some(ca.into());
            let r = ReadAhead::open(c, 0).unwrap();
            let (t, mut got, mut buf) = (Instant::now(), 0i64, vec![0u8; 1 << 20]);
            while got < mem as i64 { let n = r.read(&mut buf, None).unwrap().unwrap(); check(got, &buf[..n]); got += n as i64 }
            println!("{:.0} Mbit/s with {} {:?}", got as f64 * 8e-6 / t.elapsed().as_secs_f64(), curl().unwrap().version, r.stats());
        }
        _ => panic!("film, skip or speed; block {BLOCK}"),
    }
}
