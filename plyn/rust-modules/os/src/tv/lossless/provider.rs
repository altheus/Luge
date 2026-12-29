//! This is an adapter to the original, unmodified Native Jelly HBR distribution.
//! Do not turn it into a general download or command interface.
use super::{Action, Problem, Request, ResultOf};
use plx_base::{b64, sha256::sha256};
use serde_json::Value;

const SOURCE: &str = "https://raw.githubusercontent.com/sostk/native-jelly/dd309e3a1c4d4c85a3b2687594dc05c16f402a24/companion/hbr/earc_route/";
const MODULE: Component = Component {
    path: "out/earc_route-4.4.ko",
    length: 15_240,
    digest: "f0795a347d5a504bf999b01e6df00a31f3c1d7a66f5cfcb3bab8379bc3ee064d",
};
const LOADER: Component = Component {
    path: "earc-route-load.sh",
    length: 14_452,
    digest: "709777ec9a690b58cea9b0273101503dc94aa3498ba94c8eb72f0bbf37355df9",
};

struct Component {
    path: &'static str,
    length: usize,
    digest: &'static str,
}

impl Component {
    fn fetch(&self, get: &dyn Fn(&str, usize) -> Option<Vec<u8>>) -> ResultOf<String> {
        let bytes = get(&format!("{SOURCE}{}", self.path), self.length).ok_or(Problem::Download)?;
        let digest: String = sha256(&bytes).iter().map(|b| format!("{b:02x}")).collect();
        if bytes.len() != self.length || digest != self.digest { return Err(Problem::Integrity); }
        Ok(b64::encode(&bytes))
    }
}

#[derive(Default)]
pub(super) struct Kit { module: String, loader: String }

impl Kit {
    pub(super) fn download(get: &dyn Fn(&str, usize) -> Option<Vec<u8>>,
        permitted: &dyn Fn() -> bool) -> ResultOf<Self> {
        let module = MODULE.fetch(get)?;
        if !permitted() { return Err(Problem::Cancelled); }
        Ok(Self { module, loader: LOADER.fetch(get)? })
    }
}

/// Monotonic time is shared by processes in the same boot. Homebrew Channel
/// can finish a queued command after the client has stopped waiting for it.
#[derive(Clone, Copy)]
pub(super) struct Generation(u64, u32);

pub(super) fn generation() -> ResultOf<Generation> {
    #[cfg(unix)]
    {
        let mut stamp = libc::timespec { tv_sec: 0, tv_nsec: 0 };
        // SAFETY: the OS writes to the valid timespec passed by this thread.
        if unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut stamp) } == 0
            && stamp.tv_sec >= 0 && (0..1_000_000_000).contains(&stamp.tv_nsec) {
            return Ok(Generation(stamp.tv_sec as u64, stamp.tv_nsec as u32));
        }
    }
    Err(Problem::Unavailable)
}

/// Payloads are base64 of exactly two pinned byte strings. No writable file in
/// the application directory, remote input or user-entered text is executed.
pub(super) fn request(action: Action, kit: Option<Kit>, generation: Generation) -> Request {
    let verb = match action {
        Action::Enable => "enable",
        Action::Repair => "repair",
        Action::Remove => "remove",
    };
    build(verb, kit, generation)
}

pub(super) fn confirm(generation: Generation) -> Request {
    build("confirm", None, generation)
}

fn build(verb: &'static str, kit: Option<Kit>, Generation(sec,ns): Generation) -> Request {
    let kit = kit.unwrap_or_default();
    let module_hash = MODULE.digest;
    let loader_hash = LOADER.digest;
    #[cfg(unix)]
    // SAFETY: geteuid has no preconditions. /proc/self metadata may instead
    // report the owner of the process directory after a credential change.
    let uid = unsafe { libc::geteuid() }.to_string();
    #[cfg(not(unix))]
    let uid = "";
    let script = include_str!("provider.sh");
    Request(super::Kind::Approved(format!(
        "operation={verb}\nsec={sec}\nns={ns}\napp_uid={uid}\nmodule_hash={module_hash}\nloader_hash={loader_hash}\nmodule_data='{}'\nloader_data='{}'\n{script}",
        kit.module, kit.loader
    )))
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Reply { Ready, Fetch, Removed, Approved }

pub(super) fn reply(raw: &str) -> ResultOf<Reply> {
    let value: Value = serde_json::from_str(raw).map_err(|_| Problem::Unconfirmed)?;
    if value["returnValue"] != true {
        return Err(if value["errorText"] == "Service does not exist: org.webosbrew.hbchannel.service." {
            Problem::Unavailable
        } else { Problem::Unconfirmed })
    }
    if value.get("errorCode").is_some() || ["error", "stderrString", "stderrBytes"].into_iter()
        .any(|k| !value[k].is_null() && value[k] != "") {
        return Err(Problem::Unconfirmed);
    }
    match value["stdoutString"].as_str() {
        Some("LUGE_READY") => Ok(Reply::Ready),
        Some("LUGE_APPROVED") => Ok(Reply::Approved),
        Some("LUGE_FETCH") => Ok(Reply::Fetch),
        Some("LUGE_REMOVED") => Ok(Reply::Removed),
        Some("LUGE_ROOT") => Err(Problem::NoRoot),
        Some("LUGE_PROVIDER") => Err(Problem::OtherProvider),
        Some("LUGE_ACCESS") => Err(Problem::Access),
        Some("LUGE_VERIFY") => Err(Problem::Integrity),
        Some("LUGE_SYSTEM") => Err(Problem::Unsupported),
        Some("LUGE_BUSY") => Err(Problem::Busy),
        Some("LUGE_APPROVAL") => Err(Problem::Consent),
        _ => Err(Problem::Unconfirmed),
    }
}
