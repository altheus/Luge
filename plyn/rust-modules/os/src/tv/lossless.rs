//! Luge's optional, per-TV lossless audio provider. There is no boot hook.
//! Only the local settings / Play consent controller calls this worker.
use super::{receiver, sound};
use plx_base::paths;
use serde_json::Value;
use std::path::Path;
use std::sync::Mutex;

mod provider;
mod verification;
pub use verification::{Approval, Viewing};
pub(super) use verification::{can_check, check_now};
#[cfg(test)]
mod tests;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    /// Fresh, explicit approval at the television.
    Enable,
    /// Requires both local approval and a receipt from an earlier Enable.
    Repair,
    /// Revokes repair before touching any provider files.
    Remove,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Problem {
    Cancelled,
    Busy,
    Unsupported,
    Receiver,
    Unavailable,
    NoRoot,
    OtherProvider,
    Unconfirmed,
    Download,
    Integrity,
    Access,
    Consent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome { Existing, Ready, Removed }

/// The only webOS boundary. Nothing outside this module can construct a command.
pub struct Request(Kind);
enum Kind { Television, CheckRoot, Status, Approved(String) }
impl Request {
    pub fn command(&self) -> Option<&str> {
        match &self.0 {
            Kind::Approved(body) => Some(body),
            Kind::Status => Some(verification::STATUS),
            _ => None,
        }
    }
    pub fn status_only(&self) -> bool { matches!(self.0, Kind::Status) }
    pub fn checks_root(&self) -> bool { matches!(self.0, Kind::CheckRoot) }
}

fn installed(dir: &Path, id: &str) -> bool {
    id == paths::SPOOL_APP_ID && id == "io.github.altheus.luge"
        && matches!(dir.to_str(),
            Some("/media/developer/apps/usr/palm/applications/io.github.altheus.luge" |
                 "/media/cryptofs/apps/usr/palm/applications/io.github.altheus.luge"))
}

fn supported(info: &str, kernel: &str) -> bool {
    let Ok(tv) = serde_json::from_str::<Value>(info) else { return false };
    let Some(model) = tv["modelName"].as_str() else { return false };
    let suffix = ["OLED48C1", "OLED55C1", "OLED65C1", "OLED77C1", "OLED83C1"]
        .iter().find_map(|s| model.strip_prefix(s));
    tv["returnValue"] == true && tv["firmwareVersion"] == "03.53.45"
        && tv["sdkVersion"].as_str().is_some_and(|s| {
            let mut fields = s.split('.');
            fields.next() == Some("6") && (2..=3).contains(&s.split('.').count())
                && fields.all(|x| !x.is_empty() && x.bytes().all(|b| b.is_ascii_digit()))
        })
        && suffix.is_some_and(|s| (s.is_empty() || s.len() == 3)
            && s.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()))
        && kernel.trim() == "4.4.84"
}

type ResultOf<T> = Result<T, Problem>;

/// These functions run on the installer thread. Never poll a service from a UI frame.
struct Environment<'a> {
    known: &'a dyn Fn() -> ResultOf<bool>,
    link: &'a dyn Fn() -> receiver::Link,
    // A provider confirmation covers hidden settings only. The public
    // app must still validate the device and open it for itself.
    access: &'a dyn Fn(bool) -> bool,
    call: &'a dyn Fn(&Request) -> ResultOf<String>,
    download: &'a dyn Fn(&str, usize) -> Option<Vec<u8>>,
    permitted: &'a dyn Fn() -> bool,
}

impl Environment<'_> {
    fn check(&self, action: Action) -> ResultOf<()> {
        if !(self.permitted)() { return Err(Problem::Cancelled); }
        if action != Action::Remove && !(self.link)().ready() { return Err(Problem::Receiver); }
        if !(self.permitted)() { return Err(Problem::Cancelled); }
        Ok(())
    }

    fn send(&self, request: Request) -> ResultOf<provider::Reply> {
        if !(self.permitted)() { return Err(Problem::Cancelled); }
        let response = (self.call)(&request)?;
        if !(self.permitted)() { return Err(Problem::Cancelled); }
        provider::reply(&response)
    }

    fn perform(&self, action: Action) -> ResultOf<Outcome> {
        use provider::Reply;
        self.check(action)?;
        let generation = provider::generation()?;
        if action == Action::Remove {
            // Withdrawal is local and immediate. Receipt-only cleanup may still
            // run after the TV firmware changed or the receiver was unplugged.
            return match self.send(provider::request(action, None, generation))? {
                Reply::Removed => Ok(Outcome::Removed),
                _ => Err(Problem::Unconfirmed),
            }
        }
        if (self.access)(false) {
            return if (self.permitted)() { Ok(Outcome::Existing) } else { Err(Problem::Cancelled) };
        }
        if !(self.known)()? { return Err(Problem::Unsupported); }
        self.check(action)?;
        let mut reply = self.send(provider::request(action, None, generation))?;
        if reply == Reply::Fetch {
            // No component crosses the privileged boundary until both hashes match.
            self.check(action)?;
            let kit = provider::Kit::download(self.download, self.permitted)?;
            self.check(action)?;
            // From here the service may already have staged components. Its
            // failure must not discard the local pending-cleanup receipt.
            reply = self.send(provider::request(action, Some(kit), generation))
                .map_err(|_| Problem::Unconfirmed)?;
        }
        if reply != Reply::Ready { return Err(Problem::Unconfirmed); }
        self.check(action).map_err(|_| Problem::Unconfirmed)?;
        if !(self.access)(true) { return Err(Problem::Access); }
        if action == Action::Enable {
            // No reusable grant until the public app has proved it can open
            // the device. A lost reply leaves cleanup pending at the caller.
            if self.send(provider::confirm(generation)).map_err(|_| Problem::Unconfirmed)? != Reply::Approved {
                return Err(Problem::Unconfirmed)
            }
        }
        self.check(action).map_err(|_| Problem::Unconfirmed)?;
        if !(self.access)(true) { return Err(Problem::Access); }
        if !(self.permitted)() { return Err(Problem::Cancelled); }
        Ok(Outcome::Ready)
    }
}

// Homebrew Channel publishes checkRoot independently of exec. Never execute
// a shell command to discover support, even after an earlier approval.
fn prerequisites(kernel: &str, call: impl Fn(&Request) -> ResultOf<String>) -> ResultOf<()> {
    if kernel.trim() != "4.4.84" || !supported(&call(&Request(Kind::Television))?, kernel) {
        return Err(Problem::Unsupported)
    }
    let response = call(&Request(Kind::CheckRoot))?;
    let reply: Value = serde_json::from_str(&response).map_err(|_| Problem::Unavailable)?;
    if reply.get("errorCode").is_some() || reply.get("errorText").is_some() {
        return Err(Problem::Unavailable)
    }
    match reply["returnValue"].as_bool() {
        Some(true) => Ok(()),
        Some(false) => Err(Problem::NoRoot),
        None => Err(Problem::Unavailable),
    }
}

/// Read-only system and Homebrew Channel status. Worker thread only.
pub fn prerequisites_now() -> Result<(), Problem> {
    if !cfg!(all(target_os = "linux", target_arch = "arm"))
        || !installed(paths::app_dir(), paths::app_id()) || super::device::info().major != 6 {
        return Err(Problem::Unsupported)
    }
    let kernel = std::fs::read_to_string("/proc/sys/kernel/osrelease").map_err(|_| Problem::Unsupported)?;
    prerequisites(&kernel, super::services().sound.lossless)
}

/// One operation at a time across page and session changes. A timed-out service
/// call may still be running, so the provider also takes its own exclusive lock.
pub fn run(action: Action, permitted: impl Fn() -> bool,
    download: impl Fn(&str, usize) -> Option<Vec<u8>>) -> ResultOf<(Outcome, Option<Approval>)> {
    static RUNNING: Mutex<()> = Mutex::new(());
    let _guard = RUNNING.try_lock().map_err(|_| Problem::Busy)?;
    if !installed(paths::app_dir(), paths::app_id()) || !cfg!(all(target_os = "linux", target_arch = "arm")) {
        return Err(Problem::Unsupported)
    }
    let call = super::services().sound.lossless;
    let known = || prerequisites_now().map(|_| true);
    let link = || {
        if sound::current_offer().supports_hbr() && sound::kadp_feed_available() { receiver::read() }
        else { receiver::Link::default() }
    };
    let result = Environment {
        known: &known, link: &link, access: &sound::access_with_confirmation,
        call: &call, download: &download, permitted: &permitted,
    }.perform(action);
    receiver::refresh();
    result.map(|outcome| (outcome, (outcome == Outcome::Ready).then(Approval::confirmed)))
}
