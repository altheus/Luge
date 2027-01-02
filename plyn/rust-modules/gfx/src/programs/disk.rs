//! A reader holds one immutable generation. A writer publishes only the
//! active set by rename, so simultaneous launches never prune a live reader.
use plx_base::sha256::{ct_eq, hmac_sha256};
use std::ffi::CStr;
use std::fs::File;
use std::io::{self, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::{FileExt, MetadataExt};

pub type Key = [u8; 32];
pub const LIMIT: usize = 512 * 1024;
const SLOTS: usize = 48;
const ROW: usize = 40; // identity, offset, length
const HEAD: usize = ROW * SLOTS;
const MAX: usize = 8 * 1024 * 1024;
const PACK: &CStr = c"programs";
const LOADING: &CStr = c"loading";

/// Where a test can make this thread's next save run out of space.
#[cfg(test)]
#[derive(Clone, Copy, PartialEq, Debug)]
enum Step {
    Write,
    Sync,
    Rename,
}
#[cfg(test)]
thread_local!(static FULL_AT: std::cell::Cell<Option<Step>> = const { std::cell::Cell::new(None) });
#[cfg(test)]
fn space(step: Step) -> io::Result<()> {
    match FULL_AT.get() {
        Some(full) if full == step => Err(io::Error::from_raw_os_error(libc::ENOSPC)),
        _ => Ok(()),
    }
}

pub struct Disk {
    dir: File,
    key: Key,
    source: Option<File>,
    index: [u8; HEAD],
    loading: bool,
    recovery: bool,
}

fn open(dir: &File, name: &CStr, create: bool) -> io::Result<File> {
    let flags = if create {
        libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL
    } else {
        libc::O_RDONLY
    };
    // SAFETY: pinned directory and fixed child names. Only a new descriptor is adopted.
    let fd = unsafe {
        libc::openat(
            dir.as_raw_fd(),
            name.as_ptr(),
            flags | libc::O_NONBLOCK | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            0o600 as libc::c_uint,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let file = unsafe { File::from_raw_fd(fd) };
    let m = file.metadata()?;
    if !m.is_file()
        || m.nlink() != 1
        || m.uid() != unsafe { libc::geteuid() }
        || m.mode() & 0o077 != 0
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(file)
}

// The probe is absent when a dependent runs against the GL stubs.
// This crate's own tests still exercise the real on-disk implementation.
#[cfg(any(test, not(feature = "test-support")))]
impl Disk {
    pub fn private(path: &std::path::Path) -> io::Result<Self> {
        use std::fs::DirBuilder;
        use std::io::Read;
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};

        const SECRET: &CStr = c"auth";
        if let Err(e) = DirBuilder::new().mode(0o700).create(path) {
            if e.kind() != io::ErrorKind::AlreadyExists {
                return Err(e);
            }
        }
        let dir = File::options()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(path)?;
        let m = dir.metadata()?;
        if m.uid() != unsafe { libc::geteuid() } || m.mode() & 0o7777 != 0o700 {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let read_key = || -> io::Result<Option<Key>> {
            let mut secret = match open(&dir, SECRET, false) {
                Ok(file) => file,
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
                Err(e) => return Err(e),
            };
            // Only a private regular file that passed open's checks can
            // be a partial key from an earlier interrupted installation.
            let mut key = [0; 32];
            if secret.metadata()?.len() != key.len() as u64 {
                return Ok(None);
            }
            secret.read_exact(&mut key)?;
            Ok(Some(key))
        };
        let key = if let Some(key) = read_key()? {
            key
        } else {
            const TEMP: &CStr = c"auth-pending";
            let fd = dir.as_raw_fd();
            // The descriptor releases the lock on every early return.
            if unsafe { libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) } != 0 {
                return Err(io::Error::last_os_error());
            }
            // A concurrent first launch may have finished before we locked.
            let key = if let Some(key) = read_key()? {
                key
            } else {
                let mut key = [0; 32];
                File::open("/dev/urandom")?.read_exact(&mut key)?;
                unsafe { libc::unlinkat(fd, TEMP.as_ptr(), 0) };
                let publish = || -> io::Result<()> {
                    let mut file = open(&dir, TEMP, true)?;
                    file.write_all(&key)?;
                    file.sync_all()?;
                    if unsafe { libc::renameat(fd, TEMP.as_ptr(), fd, SECRET.as_ptr()) } != 0 {
                        return Err(io::Error::last_os_error());
                    }
                    Ok(())
                };
                if let Err(e) = publish() {
                    unsafe { libc::unlinkat(fd, TEMP.as_ptr(), 0) };
                    return Err(e);
                }
                key
            };
            if unsafe { libc::flock(fd, libc::LOCK_UN) } != 0 {
                return Err(io::Error::last_os_error());
            }
            key
        };
        Ok(Self {
            dir,
            key,
            source: None,
            index: [0; HEAD],
            loading: false,
            recovery: false,
        })
    }

    pub(super) fn snapshot(&mut self) {
        self.source = open(&self.dir, PACK, false).ok().filter(|f| {
            f.metadata().is_ok_and(|m| m.len() <= MAX as u64)
                && f.read_exact_at(&mut self.index, 0).is_ok()
        });
    }

    /// Take the same nonblocking lock as publication BEFORE reading the
    /// generation. A second launcher compiles without touching our marker.
    /// A killed process loses its lock but leaves the marker behind.
    pub fn guard(mut self) -> Option<Self> {
        let fd = self.dir.as_raw_fd();
        if unsafe { libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return None;
        }
        match open(&self.dir, LOADING, true) {
            Ok(_) => {
                self.loading = true;
                self.snapshot();
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                // Don't expose the suspect bytes, even if the driver reports
                // the same version. Only a fresh publication can clear this.
                self.recovery = true;
                unsafe {
                    libc::flock(fd, libc::LOCK_UN);
                }
            }
            Err(_) => return None,
        }
        Some(self)
    }
}

impl Disk {
    pub fn finish_loading(&mut self) {
        if self.loading {
            self.loading = false;
            self.source = None;
            let fd = self.dir.as_raw_fd();
            unsafe {
                libc::unlinkat(fd, LOADING.as_ptr(), 0);
                libc::flock(fd, libc::LOCK_UN);
            }
        }
    }

    pub fn count(&self) -> usize {
        self.index
            .chunks_exact(ROW)
            .filter(|r| r[36..] != [0; 4])
            .count()
    }

    pub fn read(&self, id: &Key) -> Option<(u32, Vec<u8>)> {
        let f = self.source.as_ref()?;
        let row = self.index.chunks_exact(ROW).find(|r| &r[..32] == id)?;
        let offset = u32::from_le_bytes(row[32..36].try_into().ok()?) as usize;
        let size = u32::from_le_bytes(row[36..].try_into().ok()?) as usize;
        if !(1..=LIMIT).contains(&size) || !(HEAD..=MAX - size - 36).contains(&offset) {
            return None;
        }
        // Authenticate the expected identity, format and exact bytes from
        // this read. No second read or mapped data reaches the driver.
        let mut bytes = vec![0; 32 + 4 + size];
        bytes[..32].copy_from_slice(id);
        f.read_exact_at(&mut bytes[32..], offset as u64).ok()?;
        let mut mac = [0; 32];
        f.read_exact_at(&mut mac, (offset + 4 + size) as u64).ok()?;
        if !ct_eq(&mac, &hmac_sha256(&self.key, &bytes)) {
            return None;
        }
        let format = u32::from_le_bytes(bytes[32..36].try_into().ok()?);
        bytes.drain(..36);
        Some((format, bytes))
    }

    pub fn save(self, entries: Vec<(Key, u32, Vec<u8>)>) -> io::Result<()> {
        if entries.is_empty() || entries.len() > SLOTS {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut data = vec![0; HEAD];
        for (i, (id, format, bytes)) in entries.into_iter().enumerate() {
            if !(1..=LIMIT).contains(&bytes.len()) || data.len() + 36 + bytes.len() > MAX {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            let at = data.len() as u32;
            let row = &mut data[i * ROW..][..ROW];
            row[..32].copy_from_slice(&id);
            row[32..36].copy_from_slice(&at.to_le_bytes());
            row[36..].copy_from_slice(&(bytes.len() as u32).to_le_bytes());
            let mut record = id.to_vec();
            record.extend(format.to_le_bytes());
            record.extend(bytes);
            data.extend_from_slice(&record[32..]);
            data.extend(hmac_sha256(&self.key, &record));
        }
        // Never block a competing writer. The lock also makes an orphaned
        // staging file safe to discard after an interrupted save.
        let fd = self.dir.as_raw_fd();
        let temp = c"pending";
        unsafe {
            if libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) != 0 {
                return Err(io::Error::last_os_error());
            }
            // An older writer must never publish reused binaries over a
            // crash observed since that writer finished its own startup.
            if !self.recovery
                && !matches!(open(&self.dir, LOADING, false),
                Err(e) if e.kind() == io::ErrorKind::NotFound)
            {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            libc::unlinkat(fd, temp.as_ptr(), 0);
        }
        let publish = || -> io::Result<()> {
            let mut file = open(&self.dir, temp, true)?;
            // A full disk leaves part of the pack behind.
            #[cfg(test)]
            space(Step::Write).inspect_err(|_| {
                let _ = file.write_all(&data[..data.len() / 2]);
            })?;
            file.write_all(&data)?;
            #[cfg(test)]
            space(Step::Sync)?;
            file.sync_all()?;
            #[cfg(test)]
            space(Step::Rename)?;
            if unsafe { libc::renameat(fd, temp.as_ptr(), fd, PACK.as_ptr()) } != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        };
        if let Err(e) = publish() {
            // Still under the lock: give the space back now.
            unsafe { libc::unlinkat(fd, temp.as_ptr(), 0) };
            return Err(e);
        }
        if self.recovery {
            unsafe {
                libc::unlinkat(fd, LOADING.as_ptr(), 0);
            }
        }
        Ok(())
    }
}

impl Drop for Disk {
    fn drop(&mut self) {
        self.finish_loading();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_keys_and_leftover_staging_files_recover_and_valid_programs_survive() {
        let path = std::env::temp_dir().join(format!("program-short-{}", std::process::id()));
        let secret = path.join("auth");
        let temp = path.join("auth-pending");
        let id = [1; 32];
        for len in [0, 31] {
            let original = Disk::private(&path).unwrap();
            original.save(vec![(id, 7, vec![1])]).unwrap();
            std::fs::write(&secret, vec![0; len]).unwrap();
            std::fs::write(&temp, [0; 7]).unwrap();
            let mut repaired = Disk::private(&path).unwrap();
            let key = repaired.key;
            assert_eq!(std::fs::read(&secret).unwrap(), key);
            assert!(!temp.exists());
            repaired.snapshot();
            assert!(repaired.read(&id).is_none());
            repaired.save(vec![(id, 8, vec![2])]).unwrap();
            let warm = Disk::private(&path).unwrap().guard().unwrap();
            assert_eq!(warm.key, key);
            assert_eq!(warm.read(&id), Some((8, vec![2])));
        }
        std::fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn unsafe_keys_are_not_replaced_and_busy_creation_is_nonblocking() {
        use std::fs;
        use std::os::unix::fs::{symlink, PermissionsExt};
        let path = std::env::temp_dir().join(format!("program-unsafe-{}", std::process::id()));
        let secret = path.join("auth");
        let other = path.join("other");
        let disk = Disk::private(&path).unwrap();
        fs::rename(&secret, &other).unwrap();
        fs::write(&other, []).unwrap();
        symlink(&other, &secret).unwrap();
        assert!(Disk::private(&path).is_err());
        assert!(secret.is_symlink());
        fs::remove_file(&secret).unwrap();
        fs::hard_link(&other, &secret).unwrap();
        assert!(Disk::private(&path).is_err());
        assert_eq!(fs::metadata(&secret).unwrap().nlink(), 2);
        fs::remove_file(&other).unwrap();
        fs::set_permissions(&secret, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(Disk::private(&path).is_err());
        assert_eq!(fs::metadata(&secret).unwrap().len(), 0);
        fs::remove_file(&secret).unwrap();
        let fifo = std::ffi::CString::new(secret.as_os_str().as_encoded_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        assert!(Disk::private(&path).is_err());
        fs::remove_file(&secret).unwrap();
        let held = disk.guard().unwrap();
        assert_eq!(
            Disk::private(&path).err().unwrap().kind(),
            io::ErrorKind::WouldBlock
        );
        assert!(!secret.exists());
        drop(held);
        Disk::private(&path).unwrap();
        fs::remove_dir_all(path).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn failed_key_write_leaves_the_next_launch_free_to_retry() {
        // Limit just the child process so write_all sees a real short
        // write followed by EFBIG without disturbing parallel tests.
        const CHILD: &str = "PLX_TEST_SHORT_AUTH";
        if let Some(path) = std::env::var_os(CHILD) {
            let limit = libc::rlimit {
                rlim_cur: 1,
                rlim_max: 1,
            };
            unsafe {
                assert_ne!(libc::signal(libc::SIGXFSZ, libc::SIG_IGN), libc::SIG_ERR);
                assert_eq!(libc::setrlimit(libc::RLIMIT_FSIZE, &limit), 0);
            }
            let err = Disk::private(std::path::Path::new(&path)).err().unwrap();
            assert_eq!(err.raw_os_error(), Some(libc::EFBIG));
            return;
        }
        let path = std::env::temp_dir().join(format!("program-write-{}", std::process::id()));
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .arg("failed_key_write_leaves_the_next_launch_free_to_retry")
            .env(CHILD, &path)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(path.is_dir());
        assert!(!path.join("auth").exists());
        assert!(!path.join("auth-pending").exists());
        Disk::private(&path).unwrap();
        assert_eq!(std::fs::metadata(path.join("auth")).unwrap().len(), 32);
        std::fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn crash_skips_restore_until_fresh_publication_and_concurrent_boot_cannot_clear_guard() {
        let path = std::env::temp_dir().join(format!("program-guard-{}", std::process::id()));
        let marker = path.join("loading");
        let open = || Disk::private(&path).unwrap();
        let id = [1; 32];
        open().save(vec![(id, 7, vec![1])]).unwrap();
        {
            let first = open().guard().unwrap();
            assert!(marker.exists());
            assert!(first.read(&id).is_some());
            assert!(open().guard().is_none());
            assert!(marker.exists());
        } // normal early return
        assert!(!marker.exists());
        let stale_writer = open();
        std::fs::write(&marker, []).unwrap();
        let mut recovery = open().guard().unwrap();
        assert!(recovery.read(&id).is_none());
        recovery.finish_loading();
        assert!(stale_writer.save(vec![(id, 7, vec![1])]).is_err());
        assert!(marker.exists());
        recovery.save(vec![(id, 7, vec![2])]).unwrap();
        assert!(!marker.exists());
        let mut warm = open().guard().unwrap();
        assert_eq!(warm.read(&id), Some((7, vec![2])));
        warm.finish_loading();
        assert!(!marker.exists());
        std::fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn a_save_that_runs_out_of_space_leaves_no_staging_and_keeps_the_last_pack() {
        let id = [1; 32];
        for step in [Step::Write, Step::Sync, Step::Rename] {
            let path = std::env::temp_dir().join(format!("program-full-{step:?}-{}", std::process::id()));
            let (pack, temp, marker) = (path.join("programs"), path.join("pending"), path.join("loading"));
            let open = || Disk::private(&path).unwrap();
            let fail = |disk: Disk| {
                FULL_AT.set(Some(step));
                let saved = disk.save(vec![(id, 8, vec![2; 4096])]);
                FULL_AT.set(None);
                assert_eq!(saved.unwrap_err().raw_os_error(), Some(libc::ENOSPC), "{step:?}");
                assert!(!temp.exists(), "{step:?} left its staging file");
            };
            open().save(vec![(id, 7, vec![1])]).unwrap();
            let good = std::fs::read(&pack).unwrap();

            // A save with no launch guard, then a warm launch after its loading.
            fail(open());
            let mut warm = open().guard().unwrap();
            warm.finish_loading();
            fail(warm);
            assert!(!marker.exists());
            assert_eq!(std::fs::read(&pack).unwrap(), good);
            let mut warm = open().guard().unwrap();
            assert_eq!(warm.read(&id), Some((7, vec![1])));
            warm.finish_loading();

            // Recovery stays pending until a save succeeds.
            std::fs::write(&marker, []).unwrap();
            fail(open().guard().unwrap());
            assert!(marker.exists());
            assert_eq!(std::fs::read(&pack).unwrap(), good);
            let recovery = open().guard().unwrap();
            assert!(recovery.read(&id).is_none());
            recovery.save(vec![(id, 9, vec![3])]).unwrap();
            assert!(!marker.exists() && !temp.exists());
            assert_eq!(open().guard().unwrap().read(&id), Some((9, vec![3])));
            std::fs::remove_dir_all(&path).unwrap();
        }
    }

    #[test]
    fn a_writer_without_the_lock_leaves_another_writers_staging_alone() {
        let path = std::env::temp_dir().join(format!("program-busy-{}", std::process::id()));
        let temp = path.join("pending");
        let late = Disk::private(&path).unwrap();
        let holder = Disk::private(&path).unwrap().guard().unwrap();
        std::fs::write(&temp, [5; 7]).unwrap();
        assert!(late.save(vec![([1; 32], 7, vec![1])]).is_err());
        assert_eq!(std::fs::read(&temp).unwrap(), [5; 7]);
        drop(holder);
        std::fs::remove_dir_all(path).unwrap();
    }
}
