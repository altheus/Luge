//! Never change the process time zone. Unknown broadcaster zones use the
//! catalogue's original wall day, as on a host without a named-zone database.
use super::Ui;
use std::time::{SystemTime, UNIX_EPOCH};

impl Ui {
    pub fn now(&self) -> u64 {
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64
    }

    pub fn zone(&self) -> String {
        let local = crate::core::zone(std::env::var("TZ").ok(), "/etc/localtime".into());
        if !local.is_empty() { return local }
        match local_minutes((self.now() / 1000) as i64) {
            Some(m) if m != 0 && m % 60 == 0 => format!("Etc/GMT{:+}", -m / 60),
            _ => "UTC".into(),
        }
    }

    pub fn zone_offset(&self, zone: Option<&str>, unix_seconds: i64) -> Option<i32> {
        match zone {
            None => local_minutes(unix_seconds),
            Some("UTC" | "Etc/UTC" | "GMT" | "Etc/GMT") => Some(0),
            Some(name) if name == self.zone() => local_minutes(unix_seconds),
            Some(_) => None,
        }
    }
}

fn local_minutes(unix_seconds: i64) -> Option<i32> {
    let at = libc::time_t::try_from(unix_seconds).ok()?;
    let mut tm = std::mem::MaybeUninit::<libc::tm>::uninit();
    // SAFETY: localtime_r writes to the supplied tm. Both pointers are valid
    // and tm is read only after the C library has reported success.
    unsafe {
        if libc::localtime_r(&at, tm.as_mut_ptr()).is_null() { return None }
        i32::try_from(tm.assume_init().tm_gmtoff / 60).ok()
    }
}
