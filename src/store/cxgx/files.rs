//! Read only a recoverable restriction from the original private location.
use std::ffi::CStr;
use std::fs::{File, Metadata};
use std::io::{self, ErrorKind, Read};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

const LIMIT: usize = 4 * 1024 * 1024;
const DIRECTORY: i32 = libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
// The sandbox can permit lookup of a known child without granting
// permission to list the parent. Never open a parent for writing.
#[cfg(target_os = "linux")]
const LOOKUP: i32 = DIRECTORY | libc::O_PATH;
#[cfg(not(target_os = "linux"))]
const LOOKUP: i32 = DIRECTORY;

fn child(dir: &File, name: &CStr, flags: i32) -> io::Result<File> {
    // SAFETY: the parent lives through openat. Names are fixed components
    // and each new descriptor has one owner.
    let fd = unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(),
        flags | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC, 0o600 as libc::c_uint) };
    if fd < 0 { return Err(io::Error::last_os_error()) }
    Ok(unsafe { File::from_raw_fd(fd) })
}

fn owned(m: &Metadata) -> bool { m.uid() == unsafe { libc::geteuid() } }
fn identity(m: &Metadata) -> (u64, u64) { (m.dev(), m.ino()) }

/// The two developer paths are subject to permission changes, even when
/// they look private at launch. Only the unrelated internal path can
/// contribute a restriction. No legacy record can grant access.
pub(super) fn internal_pin(media: &Path) -> io::Result<Option<std::collections::BTreeMap<String, String>>> {
    let root = File::options().read(true).custom_flags(LOOKUP).open(media)?;
    let internal = match child(&root, c"internal", LOOKUP) {
        Ok(dir) => dir,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    for dir in [&root, &internal] {
        let m = dir.metadata()?;
        if (!owned(&m) && m.uid() != 0) || m.mode() & 0o022 != 0 { return Ok(None) }
    }
    let name = c".io.github.altheus.luge-spool.json";
    let file = match child(&internal, name, libc::O_RDONLY) {
        Ok(file) => file,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let m = file.metadata()?;
    if !super::super::private_file(&m) { return Ok(None) }
    if m.len() > LIMIT as u64 { return Err(ErrorKind::InvalidData.into()) }
    let mut bytes = zeroize::Zeroizing::new(Vec::new());
    (&file).take(LIMIT as u64 + 1).read_to_end(&mut bytes)?;
    let after = child(&internal, name, libc::O_RDONLY)?.metadata()?;
    if !super::super::private_file(&after) || after.len() != m.len() || m.len() != bytes.len() as u64
        || identity(&after) != identity(&m) || (after.ctime(), after.ctime_nsec()) != (m.ctime(), m.ctime_nsec()) {
        return Err(ErrorKind::InvalidData.into());
    }
    Ok(crate::runtime::cxgx_child::retained_pin(&bytes))
}
