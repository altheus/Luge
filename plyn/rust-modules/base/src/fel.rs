//! Profile 7 capability and the current Feed pipeline's failure latch.
//! A negative capability is never permission to convert a film.
pub const PLUGIN: &str = "libgstdovifel.so";

#[cfg(all(
    target_arch = "arm",
    target_os = "linux",
    not(any(test, feature = "sim", feature = "test-support"))
))]
mod native {
    extern "C" {
        fn plx_fel_ready() -> std::ffi::c_int;
        fn plx_fel_failed() -> std::ffi::c_int;
        fn plx_fel_rearm();
        fn plx_fel_outcome() -> std::ffi::c_int;
        fn plx_fel_poll(epoch: u32, expired: std::ffi::c_int) -> std::ffi::c_int;
    }

    pub fn kept() -> bool {
        #[cfg(feature = "devtriggers")]
        {
            static DISABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
            if *DISABLED.get_or_init(|| crate::devtrig::flag("nofel")) {
                return false;
            }
        }
        // SAFETY: no borrowed arguments. The adapter serializes initialization
        // and rechecks the atomic failure latch on every query.
        matches!(unsafe { plx_fel_ready() }, 1 | 2)
    }

    pub fn progress(epoch: u32, expired: bool) -> super::Progress {
        // SAFETY: integer-only ABI. The observer checks ownership and
        // serializes drain, failure and timeout with the actual pad events.
        match unsafe { plx_fel_poll(epoch, i32::from(expired)) } {
            0 => super::Progress::Ready,
            1 => super::Progress::Draining,
            2 => super::Progress::Paired,
            _ => super::Progress::Failed,
        }
    }

    pub fn failed() -> bool {
        // SAFETY: argument-free atomic read in the linked Feed adapter.
        unsafe { plx_fel_failed() != 0 }
    }

    pub fn rearm() {
        // SAFETY: argument-free. The adapter takes its own lock.
        unsafe { plx_fel_rearm() }
    }

    pub fn outcome() -> super::Outcome {
        // SAFETY: argument-free atomic read in the linked Feed adapter.
        match unsafe { plx_fel_outcome() } {
            1 => super::Outcome::BothLayers,
            2 => super::Outcome::NoFullLayer,
            _ => super::Outcome::Unknown,
        }
    }
}

#[cfg(not(all(
    target_arch = "arm",
    target_os = "linux",
    not(any(test, feature = "sim", feature = "test-support"))
)))]
mod native {
    pub fn kept() -> bool {
        false
    }

    pub fn progress(_epoch: u32, _expired: bool) -> super::Progress {
        super::Progress::Ready
    }

    pub fn failed() -> bool {
        false
    }

    pub fn rearm() {}

    pub fn outcome() -> super::Outcome {
        super::Outcome::Unknown
    }
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum Progress { Ready, Paired, Draining, Failed }

/// What the last Profile 7 film was seen to use.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum Outcome { Unknown, BothLayers, NoFullLayer }

pub use native::{failed, outcome, progress, rearm};

use std::sync::atomic::{AtomicU8, Ordering};
static OBSERVATION: AtomicU8 = AtomicU8::new(0);

/// Only a real playback check can publish parser availability. Settings
/// must never call plx_fel_ready, which prepares and arms the native path.
pub fn kept() -> bool {
    let ok = native::kept();
    #[cfg(all(target_arch = "arm", target_os = "linux",
        not(any(test, feature = "sim", feature = "test-support"))))]
    OBSERVATION.store(if ok { 1 } else { 2 }, Ordering::Release);
    ok
}

pub fn observed() -> Option<bool> {
    match OBSERVATION.load(Ordering::Acquire) {
        1 => Some(!failed()),
        2 => Some(false),
        _ => None,
    }
}

#[cfg(test)]
#[test]
fn host_has_no_native_parser_or_failed_load() {
    assert_eq!(observed(),None);
    assert!(!kept());
    assert_eq!(observed(),None);
    assert!(!failed());
}
