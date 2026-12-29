//! plx_base: the leaf layer of the PlxNative application core.
//!
//! The event log, file locations, the spawn discipline, the dlopen seam, the frame instruments and
//! the small leaf utilities every other layer calls. It names nothing outside itself (the
//! `base` layer of `ci/module-layers.ini` has `uses =` nothing), so it is also the crate the
//! rest of `rust-modules/src` is compiled against first and the only part a leaf edit rebuilds
//! on its own.
//!
//! `test-support` exposes the `cfg(test)` fixtures other layers' tests build on (`testlock`,
//! `testnet`, `storage_worker::drain_for_test`, ...) and keeps this crate's test-mode behaviour
//! (a disarmed watchdog, no SDL link in `diag::heartbeat`) when a dependent's tests build it.
//! The application crate enables it in `[dev-dependencies]` only, so no shipped build sees it.

/// Compile-time choices shared by the player and the layers below it.
pub mod flavor {
    /// Play only files ordered by the front end. The optimizer can discard
    /// code specific to the standalone application in this build.
    pub const SPOOL_ONLY: bool = cfg!(feature = "spool-only");
}
// Keep the existing public name for callers outside this workspace.
pub use flavor::SPOOL_ONLY;
pub mod eventlog; // THE event log: `eventlog::log` is the one sink every module writes through
pub mod choice; // `Choice<T>`: a value a platform publishes once, before the first read (`paths`' layout, `dynlib`'s library names)
/// Shared opt-in accessibility preference, updated by the active Luge viewer.
pub mod motion {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Instant;
    static STILL: AtomicBool = AtomicBool::new(false);
    pub fn reduced() -> bool { STILL.load(Ordering::Relaxed) }
    pub fn set_reduced(yes: bool) { STILL.store(yes, Ordering::Relaxed) }

    // One opted-in UI turn. Admitted directions are queued before dispatch.
    // Carry only the in-flight times, never keys or destinations. Consume
    // them in delivery order even when their millisecond ticks are equal.
    #[derive(Default)]
    struct Turn {
        pending: std::collections::VecDeque<(Instant, u32)>,
        delivering: Option<Instant>,
        committed: Option<Instant>,
        count: u32,
        invalid: bool,
    }
    thread_local! {
        static MOVES: std::cell::RefCell<Option<Turn>> = const { std::cell::RefCell::new(None) };
    }
    pub fn observe_moves(at: Instant, ms: u32) {
        MOVES.with(|slot| {
            let mut slot = slot.borrow_mut();
            let turn = slot.get_or_insert_with(Turn::default);
            if turn.invalid { return }
            if turn.pending.len() == 32 {
                turn.pending.clear();
                turn.invalid = true;
                return;
            }
            turn.pending.push_back((at, ms));
        });
    }
    pub fn delivering(ms: u32) {
        MOVES.with(|slot| if let Some(turn) = slot.borrow_mut().as_mut() {
            turn.delivering = turn.pending.pop_front().filter(|&(_, tick)| tick == ms).map(|(at, _)| at);
            turn.invalid |= turn.delivering.is_none();
        });
    }
    // A committed directional move precedes the next input. A blocked edge
    // consumes its delivery slot without replacing the committed receipt.
    pub fn moved() {
        MOVES.with(|slot| if let Some(turn) = slot.borrow_mut().as_mut() {
            turn.committed = turn.delivering.take();
            turn.count = turn.count.saturating_add(1);
        });
    }
    pub fn take_moves() -> (u32, Option<Instant>) {
        MOVES.with(|slot| {
            let Some(turn) = slot.take() else { return (0, None) };
            // Never estimate a time when dispatch diverges or overflows.
            let paired = !turn.invalid && turn.pending.is_empty();
            (turn.count, if paired { turn.committed } else { None })
        })
    }
}

pub mod fel; // whether a Profile 7 film keeps its enhancement layer
pub mod paths; // where the app's own files live — /proc/self/exe, not a hardcoded install prefix
pub mod process; // `exit_now`: the one way the app's own exits end the process (`_exit`, never libc `exit`, #1115)
pub mod step; // test-time Sans-IO scope, shared by every layer
pub mod clock; // `vclock_ms`/`vclock_us`: the one monotonic clock for stamps that are only differenced
pub mod task; // the one spawn: a refused thread is a return value, not a panic that kills the app
pub mod cbuf; // fixed NUL-terminated C-string buffer read/write
pub mod sha256; // SHA-256 / HMAC / PBKDF2, hand-written: the offline PIN verifier's hash
pub mod sha1;
pub mod b64; // standard base64 encode/decode
pub mod spki; // a PEM certificate -> its CURLOPT_PINNEDPUBLICKEY string
pub mod dynlib; // dlopen-by-SONAME-candidate: the libraries whose major moves between webOS releases
pub mod checkpoint; // the transport-neutral "may I keep waiting?" seam every blocking media wait consults
pub mod storage_worker; // a bounded FIFO for blocking persistence work
pub mod fontcov; // which codepoints a font file can draw, read from its cmap
pub mod surface; // what we are actually drawing into: drawable vs the 1920x1080 logical canvas
pub mod tile; // `Tile`: the shelf-tile trait the data layer implements and `ui` draws through
pub mod detail_parts; // `DetailPart`, `DetailParts`: the facts a details line under a poster carries, which the profile's setting keeps and the caption policy words
pub mod window; // `Window`: a stamp that is open for a span (the reachability memos, an expiring miss), so a layer holds a value and reads no clock
pub mod hold; // `HOLD_ROWS`, `clamp_hold`: the rows a paged store keeps, which the store and `ui::cards::HoldBand` both apply
pub mod devtrig; // the /tmp trigger PRIMITIVES (`flag`, `read`, `latched_flag!`, `no_wan`...)
pub mod diag; // the frame instruments (`heartbeat`, `spans`) and the zlib helper
#[cfg(any(test, feature = "test-support"))]
pub mod testheap; // the C heap's live bytes and a fresh process to measure in: the tests that pin how many copies of a buffer a path keeps
#[cfg(any(test, feature = "test-support"))]
pub mod testlock; // one lock for every test that touches a process-global
#[cfg(any(test, feature = "test-support"))]
pub mod testnet; // the accepts for a loopback test server: the one that fixes the socket's mode, and the bounded ones
#[cfg(any(test, feature = "test-support"))]
pub mod testscratch; // per-process scratch directories a test binary removes when it exits
#[cfg(any(test, feature = "test-support"))]
pub mod testrace; // N threads released by one barrier, joined with a deadline: the shared-state race test
