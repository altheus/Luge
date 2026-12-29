//! An app sandbox can hide the driver's live parameters. The only other
//! acceptable evidence is a current read through the previously approved
//! Homebrew Channel. This query cannot install, repair or change a setting.
use super::{provider, Kind, Request};
use std::sync::{Arc, Mutex, Weak};

/// Held only by the controller after confirmed setup and durable approval.
pub struct Approval(Arc<()>);
/// Held only by a local viewing. Closing the film retires the check.
pub struct Viewing { _life: Arc<()> }

struct Scope { grant: Weak<()>, viewing: Weak<()> }
static ACTIVE: Mutex<Option<Scope>> = Mutex::new(None);

impl Approval {
    pub(super) fn confirmed() -> Self { Self(Arc::new(())) }
    pub fn viewing(&self) -> Viewing {
        let life = Arc::new(());
        *ACTIVE.lock().unwrap_or_else(|e| e.into_inner()) = Some(Scope {
            grant: Arc::downgrade(&self.0), viewing: Arc::downgrade(&life),
        });
        Viewing { _life: life }
    }
}

fn current() -> Option<Weak<()>> {
    let slot = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
    let active = slot.as_ref()?;
    (active.viewing.strong_count() > 0 && active.grant.strong_count() > 0)
        .then(|| active.viewing.clone())
}

pub(in crate::tv) fn can_check() -> bool { current().is_some() }

fn verify(read: impl FnOnce(&Request) -> super::ResultOf<String>) -> bool {
    let Some(token) = current() else { return false };
    let Ok(body) = read(&Request(Kind::Status)) else { return false };
    provider::reply(&body) == Ok(provider::Reply::Ready)
        && current().is_some_and(|now| now.ptr_eq(&token))
}

pub(in crate::tv) fn check_now() -> bool {
    verify(super::super::services().sound.lossless)
}

// The device identity is checked again on the opened file in sound.rs.
// Restore Plus has a fixed ARC type. The optional module publishes it.
pub(super) const STATUS: &str = r#"set -eu
PATH=/usr/bin:/bin:/usr/sbin:/sbin
export PATH
p=/sys/module/earc_route/parameters
receipt=/var/lib/webosbrew/luge-lossless/consent
[ "$(id -u)" = 0 ] && [ "$(uname -r)" = 4.4.84 ] && [ "$(uname -m)" = aarch64 ] &&
[ -f "$receipt" ] && [ ! -L "$receipt" ] && [ "$(stat -c '%u:%a:%h' "$receipt")" = 0:600:1 ] &&
[ "$(cat "$receipt")" = luge-hbr-v1 ] &&
[ "$(cat "$p/enabled")" = 1 ] && [ "$(cat "$p/es_rate")" = 192000 ] &&
[ "$(cat "$p/es_ch")" = 8 ] && [ "$(cat "$p/es_out")" = 1 ] &&
{ [ ! -e "$p/arc_type" ] || [ "$(cat "$p/arc_type")" = 6 ]; } &&
printf LUGE_READY"#;

#[cfg(test)]
mod tests {
    use super::*;
    fn ready() -> super::super::ResultOf<String> {
        Ok(r#"{"returnValue":true,"stdoutString":"LUGE_READY"}"#.into())
    }

    #[test]
    fn only_a_current_owner_and_a_matching_open_viewing_can_accept_a_read() {
        let owner = Approval::confirmed();
        assert!(!verify(|_| panic!("no local viewing")));
        let film = owner.viewing();
        assert!(verify(|r| { assert_eq!(r.command(),Some(STATUS)); ready() }));
        for invalid in [r#"{"returnValue":false,"stdoutString":"LUGE_READY"}"#,
            r#"{"returnValue":true,"stdoutString":"LUGE_PROVIDER"}"#, "", "null"] {
            assert!(!verify(|_| Ok(invalid.into())));
        }
        assert!(!verify(|_| { drop(film); ready() }));
        let _film = owner.viewing();
        assert!(!verify(|_| { drop(owner); ready() }));
        assert!(!verify(|_| panic!("owner left")));
    }
}
