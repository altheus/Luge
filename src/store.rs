//! What a browser would keep in localStorage: one file of this program's own, which only it can read (it holds the sign-in's
//! refresh token). Written whole beside the old one and put in its place, so a power cut leaves one of the two.
use std::collections::BTreeMap;
use std::io::{self, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::fs::File;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;

#[cfg(any(test, feature = "tv"))]
pub(crate) mod cxgx;

/// A successful rename followed by a failed directory sync is already
/// visible to a new process. It cannot safely be treated as a rejected edit.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Save { Durable, VisibleUnconfirmed, Rejected }

#[derive(Default)]
pub struct Store {
    all: BTreeMap<String, String>,
    #[cfg(any(test, feature = "tv"))]
    vault: Option<cxgx::Vault>,
    #[cfg(any(test, feature = "tv"))]
    pub(crate) opening: Option<cxgx::Opening>,
    /// Try the permitted locations until the first read or successful save.
    /// From then on keep one authority for sign-in and phone revocations.
    places: Vec<PathBuf>,
    private: Option<PrivateDir>,
    /// An absent store at this launch, never persisted. An unreadable or
    /// conflicting store does not establish that this is the first visit.
    pub(crate) first_visit: bool,
    restart_required: bool,
    changed: bool,
    reported_failure: bool,
    observer: Option<fn(&str, Option<&str>)>,
}

const REGISTRY: &str = "silo-webos-servers-v1";
// Only this disk key stays shared with older releases so Clear History
// and sign-out work in either direction. Pages use the current name.
const DISK_HISTORY: &str = "hopper-recent-searches-v1|";
const HISTORY: &str = "luge-recent-searches-v1|";

fn history_owner(key: &str) -> Option<(&str, &str)> {
    let mut fields = key.strip_prefix(HISTORY)?.split('|');
    let (server, user, profile) = (fields.next()?, fields.next()?, fields.next()?);
    if server.is_empty() || user.is_empty() || profile.is_empty() || fields.next().is_some() { return None }
    Some((server.trim().trim_end_matches('/'), user))
}

// Compare registry snapshots inside the same commit, including accounts
// without a current session. A pending sign-out must not clear a survivor.
fn forget_removed(before: &str, after: &str, values: &mut BTreeMap<String, String>) {
    fn owners(json: &str) -> Option<std::collections::BTreeSet<(String, String)>> {
        let rows: Vec<serde_json::Value> = serde_json::from_str(json).ok()?;
        let mut owners = std::collections::BTreeSet::new();
        for row in rows {
            let Some(url) = row["url"].as_str() else { continue };
            let Some(accounts) = row["accounts"].as_array() else { continue };
            for account in accounts {
                if let Some(user) = account["userId"].as_str() {
                    owners.insert((url.trim().trim_end_matches('/').to_owned(), user.to_owned()));
                }
            }
        }
        Some(owners)
    }
    let (Some(old), Some(new)) = (owners(before), owners(after)) else { return };
    let removed: Vec<_> = old.difference(&new).collect();
    if removed.is_empty() { return }
    values.retain(|key, _| {
        if let Some((url, user)) = history_owner(key) {
            return !removed.iter().any(|(server, id)| server == url && id == user);
        }
        // Both keys contain an exact [mount, user, profile] tuple.
        // Removal retires every profile, even for an expired login.
        let Some(scope) = key.strip_prefix("luge-home-sections-v2|")
            .or_else(|| key.strip_prefix("luge-upper-v1|")) else { return true };
        let Ok([url, owner, _]) = serde_json::from_str::<[String; 3]>(scope) else { return true };
        let mount = url.trim().trim_end_matches('/');
        mount.is_empty() || owner.is_empty() || !removed.iter().any(|(server, user)| server == mount && user == &owner)
    });
}

// Keep the opened directory alive. A replacement at its public name
// must never redirect a read, chmod, temporary write or rename.
struct PrivateDir {
    name: PathBuf,
    handle: std::fs::File,
}

fn private_file(m: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    m.is_file() && m.uid() == unsafe { libc::geteuid() } && m.nlink() == 1 && m.mode() & 0o077 == 0
}

impl PrivateDir {
    #[cfg(any(test, feature = "tv"))]
    fn open(name: PathBuf) -> std::io::Result<Self> {
        use std::os::unix::fs::DirBuilderExt;
        match std::fs::DirBuilder::new().mode(0o700).create(&name) {
            Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => return Err(e),
            _ => {}
        }
        let handle = std::fs::OpenOptions::new().read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW).open(&name)?;
        let dir = Self { name, handle };
        dir.secure()?;
        Ok(dir)
    }

    fn file(&self) -> PathBuf { self.name.join("spool.json") }

    fn read(&self) -> io::Result<File> {
        // SAFETY: the directory is live, the name is a constant and a
        // successful openat returns a new descriptor owned by this File.
        let fd = unsafe { libc::openat(self.handle.as_raw_fd(), c"spool.json".as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC) };
        if fd < 0 { return Err(io::Error::last_os_error()) }
        let file = unsafe { File::from_raw_fd(fd) };
        if !private_file(&file.metadata()?) { return Err(io::ErrorKind::PermissionDenied.into()) }
        Ok(file)
    }

    fn replace(&self, text: &str) -> io::Result<()> {
        self.secure()?;
        match self.read() {
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        let dir = self.handle.as_raw_fd();
        let temp = c"spool.json.new".as_ptr();
        // SAFETY: both names are fixed, NUL-terminated children of the
        // retained directory. O_EXCL creates a fresh, owned descriptor.
        unsafe { libc::unlinkat(dir, temp, 0); }
        let fd = unsafe { libc::openat(dir, temp, libc::O_WRONLY | libc::O_CREAT |
            libc::O_EXCL | libc::O_CLOEXEC, 0o600 as libc::c_uint) };
        if fd < 0 { return Err(io::Error::last_os_error()) }
        let mut file = unsafe { File::from_raw_fd(fd) };
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        self.secure()?;
        if unsafe { libc::renameat(dir, temp, dir, c"spool.json".as_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    fn secure(&self) -> std::io::Result<()> {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let m = self.handle.metadata()?;
        let named = std::fs::symlink_metadata(&self.name)?;
        if m.uid() != unsafe { libc::geteuid() } || (m.dev(), m.ino()) != (named.dev(), named.ino()) {
            return Err(std::io::ErrorKind::PermissionDenied.into());
        }
        self.handle.set_permissions(std::fs::Permissions::from_mode(0o700))?;
        if self.handle.metadata()?.mode() & 0o7777 != 0o700 {
            return Err(std::io::ErrorKind::PermissionDenied.into());
        }
        Ok(())
    }
}

impl Store {
    pub(crate) fn protected(&self) -> bool {
        #[cfg(any(test, feature = "tv"))]
        { return self.vault.is_some() }
        #[cfg(not(any(test, feature = "tv")))]
        false
    }

    pub(crate) fn provisional(&self) -> bool {
        #[cfg(any(test, feature = "tv"))]
        { return self.vault.as_ref().is_some_and(cxgx::Vault::provisional) }
        #[cfg(not(any(test, feature = "tv")))]
        false
    }

    pub(crate) fn require_restart(&mut self) {
        self.restart_required = true;
        self.places.clear();
    }

    pub(crate) fn recovery_restart(&self) -> bool { self.restart_required }

    pub(crate) fn fenced(&self) -> bool {
        if self.restart_required { return true; }
        #[cfg(any(test, feature = "tv"))]
        { return self.vault.as_ref().is_some_and(|v| v.failed) }
        #[cfg(not(any(test, feature = "tv")))]
        false
    }

    // Metuant (Luge #1) found that on Developer Mode TVs only the temp
    // subdirectory may be writable. Keep both historical locations first.
    #[cfg(any(test, feature = "tv"))]
    pub fn open_tv(media: &std::path::Path, id: &str) -> Store {
        let developer = media.join("developer");
        let mut places = vec![developer.join(format!("{id}-spool.json")),
                              media.join(format!("internal/.{id}-spool.json"))];
        let mut found = None;
        let mut damaged = false;
        for path in &places {
            match File::options().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                // An inaccessible file may contain a newer revocation.
                // Only a fully read, malformed snapshot can be skipped.
                Ok(file) if file.metadata().is_ok_and(|m| m.is_file()) => {
                    let Ok(text) = io::read_to_string(file) else { return Self::unavailable() };
                    let Ok(all) = serde_json::from_str(&text) else { damaged = true; continue };
                    if found.is_some() { return Self::unavailable() }
                    found = Some((path.clone(), all));
                }
                _ => return Self::unavailable(),
            }
        }
        let name = developer.join("temp").join(format!("{id}-spool"));
        let missing = || matches!(std::fs::symlink_metadata(&name), Err(e) if e.kind() == io::ErrorKind::NotFound);
        // Never pick a winner among competing snapshots. A stale copy
        // could silently restore a signed-out account or a revoked phone.
        let mut private = None;
        if !missing() || (found.is_none() && !damaged) {
            match PrivateDir::open(name.clone()) {
                Ok(dir) => {
                    match dir.read() {
                        Ok(file) if found.is_none() && !damaged => {
                            let Ok(all) = serde_json::from_reader(file) else { return Self::unavailable() };
                            found = Some((dir.file(), all));
                        }
                        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                        _ => return Self::unavailable(),
                    }
                    places.push(dir.file());
                    private = Some(dir);
                }
                Err(_) if missing() => {}
                Err(_) => return Self::unavailable(),
            }
        }
        let first_visit = found.is_none() && !damaged;
        let all = match found {
            Some((path, all)) => { places = vec![path]; all }
            None if damaged => return Self::unavailable(),
            None => BTreeMap::new(),
        };
        let mut store = Store { all, places, private, first_visit, ..Self::default() };
        store.upgrade_preferences();
        store
    }

    fn unavailable() -> Store {
        crate::say("store: account storage unavailable or conflicting, saving disabled");
        Self::default()
    }

    /// The first of `places` with a file that can be read. Nothing there: empty.
    pub fn open(mut places: Vec<PathBuf>) -> Store {
        let found = places.iter().enumerate().find_map(|(n, p)| Some((n, serde_json::from_str(&std::fs::read_to_string(p).ok()?).ok()?)));
        let first_visit = found.is_none() && !places.is_empty() && places.iter().all(|p| {
            matches!(std::fs::symlink_metadata(p), Err(e) if e.kind() == io::ErrorKind::NotFound)
        });
        let all = found.map(|(n, all)| { let first = places.remove(n); places = vec![first]; all }).unwrap_or_default();
        let mut store = Store { all, places, first_visit, ..Self::default() };
        store.upgrade_preferences();
        store
    }
    fn upgrade_preferences(&mut self) {
        let previous = DISK_HISTORY.split_once('-').unwrap().0;
        for field in ["accent-v1", "profile-accent-v1", "reduce-motion-v1",
                      "screensaver-v1", "show-missing-episodes-v1"] {
            if let Some(value) = self.all.remove(&format!("{previous}-{field}")) {
                self.all.entry(format!("luge-{field}")).or_insert(value);
                self.changed = true;
            }
        }
        // Normalize only complete server/user/profile records. A newer
        // value wins conflicts. Write back once if duplicate slots existed.
        let mut histories = Vec::new();
        for key in self.all.keys() {
            if history_owner(key).is_some() { self.changed = true; }
            if let Some(scope) = key.strip_prefix(DISK_HISTORY) {
                let current = format!("{HISTORY}{scope}");
                if history_owner(&current).is_some() { histories.push((key.clone(), current)); }
            }
        }
        for (old, new) in histories {
            if let Some(value) = self.all.remove(&old) { self.all.entry(new).or_insert(value); }
        }
    }

    #[cfg(any(test, feature = "tv"))]
    pub fn is_empty(&self) -> bool { self.all.is_empty() }
    pub fn get(&self, key: &str) -> Option<String> { self.all.get(key).cloned() }
    pub fn keys(&self) -> Vec<String> { self.all.keys().cloned().collect() }
    pub fn observe(&mut self, update: fn(&str, Option<&str>)) { self.observer = Some(update); }
    pub fn set(&mut self, key: String, value: String) {
        if self.all.get(&key) == Some(&value) { return }
        if let Some(update) = self.observer { update(&key, Some(&value)); }
        self.all.insert(key, value);
        self.changed = true;
    }
    pub fn remove(&mut self, key: &str) {
        if self.all.remove(key).is_some() {
            if let Some(update) = self.observer { update(key, None); }
            self.changed = true;
        }
    }
    #[cfg(any(test, feature = "tv"))]
    pub fn fill(&mut self, json: &str) { if let Ok(all) = serde_json::from_str(json) { self.all = all; self.upgrade_preferences(); self.changed = true } }

    /// The page can commit only its own account keys. Never accept a whole
    /// replacement snapshot from JS, which cannot see native phone records.
    pub fn commit_account(&mut self, json: &str) -> bool {
        self.commit_account_with(json, |_| true)
    }

    // The page still supplies only the allowlisted edits below. Native
    // removal can retire profile data on a detached, observer-free copy.
    pub(crate) fn commit_account_with(&mut self, json: &str, prepare: impl FnOnce(&mut Store) -> bool) -> bool {
        self.account_edits(json, prepare, false)
    }

    // Only the verified Silo sign-in path may create a missing document.
    pub(crate) fn first_login(&mut self, json: &str) -> bool {
        self.provisional() && self.account_edits(json, |_| true, true)
    }

    fn account_edits(&mut self, json: &str, prepare: impl FnOnce(&mut Store) -> bool, fresh: bool) -> bool {
        let Ok(changes) = serde_json::from_str::<Vec<(String, Option<String>)>>(json) else { return false };
        if changes.is_empty() { return false }
        let mut next = self.all.clone();
        for (key, value) in changes {
            if !matches!(key.as_str(), "silo-webos-servers-v1" | "silo-webos-active-server-v1" |
                "silo-webos-child-held-v1" | "silo-webos-child-pin-v1" | "silo-webos-child-pin-tries-v1") { return false }
            if let Some(value) = value { next.insert(key, value); } else { next.remove(&key); }
        }
        if let Some(old) = self.all.get(REGISTRY) {
            let new = next.get(REGISTRY).map(String::as_str).unwrap_or("[]");
            if old != new { forget_removed(old, &new.to_owned(), &mut next); }
        }
        let mut candidate = Store { all: next, ..Store::default() };
        if !prepare(&mut candidate) { return false }
        #[cfg(any(test, feature = "tv"))]
        if self.provisional() {
            if fresh {
                let vault = self.vault.as_mut().unwrap();
                if vault.first_login(&mut candidate.all).is_err() { vault.failed = true; return false }
                let Ok(text) = self.payload(&candidate.all) else { return false };
                if self.vault.as_mut().unwrap().save(&text, true) != Save::Durable { return false }
                self.changed = false;
            } else {
                // Before sign-in only the server picker can stage account
                // changes. No credentials or lock edits can enter this path.
                let Some(rows) = candidate.all.get(REGISTRY)
                    .and_then(|v| serde_json::from_str::<Vec<serde_json::Value>>(v).ok()) else { return false };
                if !rows.iter().all(|row| row["accounts"].as_array().is_some_and(Vec::is_empty))
                    || candidate.all.keys().any(|k| k.starts_with("silo-webos-child-")) { return false }
            }
            self.all = candidate.all;
            return true
        }
        if fresh { return false }
        self.commit(candidate.all)
    }

    /// A phone can keep the old key until this succeeds. Commit revocation
    /// and the new mode together to the file the next launch will read.
    pub fn replace_phone_access(&mut self, key: &str, value: Option<&str>, approvals: &str) -> bool {
        let mut next = self.all.clone();
        if let Some(value) = value { next.insert(key.into(), value.into()); } else { next.remove(key); }
        next.remove(approvals);
        self.commit(next)
    }

    pub fn save_approvals(&mut self, key: &str, value: String) -> bool {
        let mut next = self.all.clone();
        next.insert(key.into(), value);
        self.commit(next)
    }

    fn payload(&self, values: &BTreeMap<String, String>) -> serde_json::Result<String> {
        use std::borrow::Cow;
        let disk: BTreeMap<_, _> = values.iter().map(|(key, value)| {
            let name = if history_owner(key).is_some() {
                Cow::Owned(format!("{DISK_HISTORY}{}", &key[HISTORY.len()..]))
            } else {
                Cow::Borrowed(key.as_str())
            };
            (name, value)
        }).collect();
        serde_json::to_string(&disk)
    }

    fn commit(&mut self, next: BTreeMap<String, String>) -> bool {
        let Ok(payload) = self.payload(&next) else { return false };
        if !self.persist(&payload) {
            crate::say("store: account or phone change could not be saved");
            return false;
        }
        self.all = next;
        true
    }

    fn persist(&mut self, text: &str) -> bool {
        if self.restart_required { return false; }
        self.persist_with(text, File::sync_all) == Save::Durable
    }

    fn persist_with(&mut self, text: &str, sync: impl FnOnce(&File) -> io::Result<()>) -> Save {
        #[cfg(any(test, feature = "tv"))]
        if let Some(vault) = &mut self.vault {
            let result = vault.save(text, false);
            if result == Save::Durable { self.changed = false; }
            return result;
        }
        for place in &self.places {
            let legacy_parent;
            let parent = if let Some(dir) = self.private.as_ref().filter(|d| d.file() == *place) {
                if dir.replace(text).is_err() { continue }
                &dir.handle
            } else {
                let Some(path) = place.parent() else { continue };
                let Ok(parent) = File::open(if path.as_os_str().is_empty() { std::path::Path::new(".") } else { path }) else { continue };
                if write(place, text).is_err() { continue }
                // The rename is visible. A sync failure must never send a
                // subsequent write to a second file or retry a stale snapshot.
                legacy_parent = parent;
                &legacy_parent
            };
            if sync(parent).is_err() {
                self.places.clear();
                crate::say("store: cannot confirm account save, restart required");
                return Save::VisibleUnconfirmed;
            }
            self.places = vec![place.clone()];
            self.changed = false;
            self.reported_failure = false;
            return Save::Durable;
        }
        Save::Rejected
    }

    /// Keep failed writes dirty so the next save can retry without a new edit.
    pub fn save(&mut self) {
        if self.restart_required || !self.changed || self.provisional() || (self.places.is_empty() && !self.protected()) || self.fenced() { return }
        let Ok(text) = self.payload(&self.all) else { return };
        if self.persist(&text) { return }
        if !self.fenced() && !self.reported_failure {
            crate::say("store: failed to save changes, will retry");
            self.reported_failure = true;
        }
    }
}

fn write(to: &PathBuf, text: &str) -> std::io::Result<()> {
    let mut beside = to.clone().into_os_string();
    beside.push(".new");
    let _ = std::fs::remove_file(&beside);
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&beside)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    std::fs::rename(&beside, to)
}

#[cfg(test)]
mod tests {
    #[test]
    fn rc2_enabler_ordinary_saves_leave_earlier_audio_configuration_untouched() {
        let dir = std::env::temp_dir().join(format!("luge-audio-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let file = dir.join("spool.json");
        let mut store = Store { places: vec![file.clone()], ..Store::default() };
        let key = "luge-lossless-consent-v1";
        for prior in ["cleanup", "approved", "later"] {
            store.set(key.into(), prior.into());
            assert!(store.save_approvals("other".into(), "ok".into()));
            let saved = serde_json::from_slice::<serde_json::Value>(&std::fs::read(&file).unwrap()).unwrap();
            assert_eq!(saved[key], prior);
            assert_eq!(saved["other"], "ok");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn launch_brand_requires_an_absent_store() {
        let media = std::env::temp_dir().join(format!("luge-first-{}", std::process::id()));
        std::fs::create_dir_all(media.join("developer/temp")).unwrap();
        std::fs::create_dir(media.join("internal")).unwrap();
        let file = media.join("developer/test-spool.json");
        let open = || Store::open_tv(&media, "test");
        assert!(open().first_visit);
        assert!(Store::open(vec![file.clone()]).first_visit);
        for text in ["{}", "damaged"] {
            std::fs::write(&file, text).unwrap();
            assert!(!open().first_visit);
            assert!(!Store::open(vec![file.clone()]).first_visit);
        }
        std::fs::write(&file, "{}").unwrap();
        std::fs::write(media.join("internal/.test-spool.json"), "{}").unwrap();
        assert!(!open().first_visit);
        std::fs::remove_dir_all(media).unwrap();
    }

    #[test]
    fn old_account_in_a_partial_or_competing_file_cannot_reopen_after_recovery() {
        let media = std::env::temp_dir().join(format!("luge-moved-{}",std::process::id()));
        std::fs::create_dir_all(media.join("developer/temp")).unwrap();
        std::fs::create_dir(media.join("internal")).unwrap();
        let open = || Store::open_tv(&media,"test");
        let retired = serde_json::json!([{"id":"a","url":"https://old.test","accounts":[{"userId":"old"}]}]);
        let old = serde_json::json!([{"id":"a","url":"https://old.test","accounts":[{"userId":"old","session":{"refreshToken":"synthetic"}}]}]);
        let document = |rows:&serde_json::Value| serde_json::json!({(REGISTRY):rows.to_string()}).to_string();
        std::fs::write(media.join("developer/test-spool.json"),document(&retired)).unwrap();
        std::fs::write(media.join("developer/test-spool.json.new"),document(&old)).unwrap();
        assert!(open().get(REGISTRY)==Some(retired.to_string()));
        std::fs::write(media.join("internal/.test-spool.json"),document(&old)).unwrap();
        assert!(open().get(REGISTRY).is_none());
        std::fs::remove_dir_all(media).unwrap();
    }

    #[test]
    fn mixed_legacy_files_and_competing_snapshots() {
        let media = std::env::temp_dir().join(format!("luge-mixed-{}", std::process::id()));
        let dir = media.join("developer/temp/test-spool");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir(media.join("internal")).unwrap();
        let first = media.join("developer/test-spool.json");
        let second = media.join("internal/.test-spool.json");
        let fallback = dir.join("spool.json");
        let open = || Store::open_tv(&media, "test");
        let edit = serde_json::json!([[REGISTRY, "after"]]).to_string();
        std::fs::write(&first, "broken").unwrap();
        std::fs::write(&second, serde_json::json!({(REGISTRY): "before"}).to_string()).unwrap();
        let mut store = open();
        assert_eq!(store.get(REGISTRY).as_deref(), Some("before"));
        assert!(store.commit_account(&edit));
        assert_eq!(open().get(REGISTRY).as_deref(), Some("after"));
        assert_eq!(std::fs::read_to_string(&first).unwrap(), "broken");
        write(&first, "{}").unwrap();
        assert!(!open().commit_account(&edit));
        std::fs::remove_file(first).unwrap();
        write(&fallback, "{}").unwrap();
        let mut conflict = open();
        assert!(conflict.is_empty());
        assert!(!conflict.commit_account(&edit));
        assert!(!conflict.replace_phone_access("pair", None, "allowed"));
        assert_eq!(std::fs::read_to_string(&fallback).unwrap(), "{}");
        std::fs::remove_dir_all(media).unwrap();
    }
    #[test]
    fn developer_mode_under_unprivileged_uid() {
        if unsafe { libc::geteuid() } == 0 { return }
        let media = std::env::temp_dir().join(format!("luge-modes-{}", std::process::id()));
        let developer = media.join("developer");
        let internal = media.join("internal");
        let dir = developer.join("temp/test-spool");
        let file = dir.join("spool.json");
        std::fs::create_dir_all(developer.join("temp")).unwrap();
        std::fs::create_dir(&internal).unwrap();
        let first = developer.join("test-spool.json");
        let second = internal.join(".test-spool.json");
        write(&first, "{}").unwrap();
        write(&second, &serde_json::json!({(REGISTRY): "stale"}).to_string()).unwrap();
        std::fs::set_permissions(&first, std::fs::Permissions::from_mode(0)).unwrap();
        let mut locked = Store::open_tv(&media, "test");
        assert!(locked.get(REGISTRY).is_none());
        assert!(!locked.replace_phone_access("pair", None, "allowed"));
        std::fs::remove_file(first).unwrap();
        std::fs::remove_file(second).unwrap();
        for path in [&developer, &internal] {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o555)).unwrap();
        }
        let edit = serde_json::json!([[REGISTRY, "fixture"]]).to_string();
        let open = || Store::open_tv(&media, "test");
        assert!(open().commit_account(&edit));
        assert_eq!(open().get(REGISTRY).as_deref(), Some("fixture"));
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(!open().commit_account(&edit));
        std::fs::remove_file(&file).unwrap();
        std::os::unix::fs::symlink(media.join("target"), &file).unwrap();
        assert!(!open().commit_account(&edit));
        assert!(file.is_symlink());
        for path in [&developer, &internal] {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        std::fs::remove_dir_all(media).unwrap();
    }
    #[test]
    fn developer_mode_restart_preserves_account_and_signout() {
        let media = std::env::temp_dir().join(format!("luge-gx-{}", std::process::id()));
        let developer = media.join("developer");
        let internal = media.join("internal");
        let dir = developer.join("temp/test-spool");
        let file = dir.join("spool.json");
        std::fs::create_dir_all(developer.join("temp")).unwrap();
        std::fs::create_dir(&internal).unwrap();
        let first = developer.join("test-spool.json.new");
        let second = internal.join(".test-spool.json.new");
        for block in [&first, &second] { std::fs::create_dir(block).unwrap(); }
        let open = || Store::open_tv(&media, "test");
        let mut store = open();
        store.fill(r#"{"theme":"dark"}"#);
        let edit = serde_json::json!([[REGISTRY, "fixture"]]).to_string();
        assert!(store.commit_account(&edit));
        drop(store);
        assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o775)).unwrap();
        for block in [&first, &second] { std::fs::remove_dir(block).unwrap(); }
        let mut again = open();
        assert_eq!(dir.metadata().unwrap().permissions().mode() & 0o777, 0o700);
        assert_eq!(again.get(REGISTRY).as_deref(), Some("fixture"));
        assert_eq!(again.get("theme").as_deref(), Some("dark"));
        let logout = serde_json::json!([[REGISTRY, null]]).to_string();
        let blocked = dir.join("spool.json.new");
        std::fs::create_dir(&blocked).unwrap();
        assert!(!again.commit_account(&logout));
        assert_eq!(open().get(REGISTRY).as_deref(), Some("fixture"));
        std::fs::remove_dir(blocked).unwrap();
        assert!(again.commit_account(&logout));
        assert!(open().get(REGISTRY).is_none());
        assert!(!developer.join("test-spool.json").exists());
        assert!(!internal.join(".test-spool.json").exists());
        std::fs::rename(&dir, developer.join("moved")).unwrap();
        std::os::unix::fs::symlink(&internal, &dir).unwrap();
        assert!(!again.commit_account(&edit));
        assert!(!open().commit_account(&edit));
        assert!(!internal.join("spool.json").exists());
        std::fs::remove_dir_all(media).unwrap();
    }

    #[test]
    fn existing_tv_accounts_stay_in_place_and_damaged_data_is_preserved() {
        let media = std::env::temp_dir().join(format!("luge-old-{}", std::process::id()));
        std::fs::create_dir_all(media.join("developer/temp")).unwrap();
        std::fs::create_dir(media.join("internal")).unwrap();
        for path in [media.join("developer/test-spool.json"), media.join("internal/.test-spool.json")] {
            let open = || Store::open_tv(&media, "test");
            let edit = serde_json::json!([[REGISTRY, "after"]]).to_string();
            std::fs::write(&path, "broken").unwrap();
            assert!(!open().commit_account(&edit));
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "broken");
            std::fs::write(&path, serde_json::json!({(REGISTRY): "before"}).to_string()).unwrap();
            let mut store = open();
            assert_eq!(store.get(REGISTRY).as_deref(), Some("before"));
            assert!(store.commit_account(&edit));
            assert_eq!(open().get(REGISTRY).as_deref(), Some("after"));
            std::fs::remove_file(path).unwrap();
        }
        assert!(!media.join("developer/temp/test-spool").exists());
        std::fs::remove_dir_all(media).unwrap();
    }
    #[test]
    fn first_account_commit_uses_the_first_writable_location() {
        let dir = std::env::temp_dir().join(format!("luge-first-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let paths = vec![dir.join("missing/a"), dir.join("b")];
        let mut store = Store::open(paths.clone());
        assert!(store.commit_account(&serde_json::json!([[REGISTRY, "fixture"]]).to_string()));
        assert_eq!(Store::open(paths).get(REGISTRY).as_deref(), Some("fixture"));
        std::fs::remove_dir_all(dir).unwrap();
    }
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    #[test]
    fn unrelated_incomplete_account_does_not_prevent_history_cleanup() {
        let row = serde_json::json!({"url":"https://other.test","accounts":[{"id":"expired"}]});
        let old = serde_json::json!([row, {"url":"https://silo.test","accounts":[{"userId":"one"}]}]);
        let key = "luge-recent-searches-v1|https://silo.test|one|p";
        let other = "luge-recent-searches-v1|https://other.test|two|p";
        let mut values = BTreeMap::from([(key.into(), "[]".into()), (other.into(), "[]".into())]);
        forget_removed(&old.to_string(), &serde_json::json!([row]).to_string(), &mut values);
        assert!(!values.contains_key(key));
        assert!(values.contains_key(other));
    }

    #[test]
    fn upper_preferences_follow_exact_account_removal_only() {
        let registry = |accounts: &[&str]| serde_json::json!([{
            "url":"https://silo.test/apps./", "accounts":accounts.iter().map(|user|
                serde_json::json!({"userId":user})).collect::<Vec<_>>(),
        }]).to_string();
        let key = |mount, user, profile| format!("luge-upper-v1|{}", serde_json::json!([mount,user,profile]));
        let first = key("https://silo.test/apps.", "a.b", "c");
        let second = key("https://silo.test/apps./", "a.b", "d");
        let other_user = key("https://silo.test/apps.", "a", "b.c");
        let other_mount = key("https://silo.test/apps", "a.b", "c");
        let mut values: BTreeMap<_,_> = [&first, &second, &other_user, &other_mount].into_iter()
            .map(|s| (s.to_string(), "prefs".to_owned())).collect();
        forget_removed(&registry(&["a.b","a"]), &registry(&["a"]), &mut values);
        assert_eq!(values.len(), 2);
        assert!(values.contains_key(&other_user) && values.contains_key(&other_mount));
    }

    #[test]
    fn a_previous_release_can_clear_a_new_search_after_restart() {
        let dir = std::env::temp_dir().join(format!("luge-new-history-rollback-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let file = dir.join("prefs");
        let suffix = "recent-searches-v1|https://silo.test|one|p";
        let current = format!("luge-{suffix}");
        let mut store = Store::open(vec![file.clone()]);
        store.set(current.clone(), "[]".into());
        store.save();
        let mut older: BTreeMap<String, String> = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        let disk_key = format!("{DISK_HISTORY}https://silo.test|one|p");
        assert_eq!(older.len(), 1);
        assert!(older.remove(&disk_key).is_some());
        std::fs::write(&file, serde_json::to_string(&older).unwrap()).unwrap();
        assert!(Store::open(vec![file]).get(&current).is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn dropping_an_expired_account_or_server_commits_search_removal_too() {
        let dir = std::env::temp_dir().join(format!("luge-private-history-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let file = dir.join("prefs");
        let open = || Store::open(vec![file.clone()]);
        let mut store = open();
        let registry = "silo-webos-servers-v1";
        let record = |users: &[&str]| serde_json::json!([{"url":"https://silo.test/",
            "accounts":users.iter().map(|user| serde_json::json!({"userId":user})).collect::<Vec<_>>()}]).to_string();
        let edit = |rows| serde_json::json!([[registry,rows]]).to_string();
        let first = "luge-recent-searches-v1|https://silo.test|one|p";
        let second = "luge-recent-searches-v1|https://silo.test/|two|p";
        let other = "luge-recent-searches-v1|https://other.test|one|p";
        store.set(registry.into(), record(&["one", "two"]));
        for key in [first, second, other] { store.set(key.into(), "[]".into()); }
        store.save();
        let blocked = dir.join("prefs.new");
        std::fs::create_dir(&blocked).unwrap();
        assert!(!store.commit_account(&edit(record(&["two"]))));
        assert!(store.get(first).is_some() && open().get(first).is_some());
        std::fs::remove_dir(blocked).unwrap();
        assert!(store.commit_account(&edit(record(&["two"]))));
        let mut store = open();
        assert!(store.get(first).is_none());
        assert!(store.get(second).is_some());
        assert!(store.commit_account(&edit("[]".to_string())));
        let mut store = open();
        assert!(store.get(second).is_none());
        assert!(store.get(other).is_some());
        assert!(store.commit_account(&edit(record(&["one", "two"]))));
        assert!(open().get(first).is_none() && open().get(second).is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_previous_release_clearing_migrated_history_cannot_leave_a_shadow_copy() {
        let dir = std::env::temp_dir().join(format!("luge-history-rollback-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let file = dir.join("prefs");
        let old = DISK_HISTORY.split_once('-').unwrap().0;
        let suffix = "recent-searches-v1|https://silo.test|one|p";
        let former = format!("{old}-{suffix}");
        let current = format!("luge-{suffix}");
        let open = || Store::open(vec![file.clone()]);
        let mut original = BTreeMap::new();
        original.insert(former.clone(), "[]".to_string());
        original.insert(current.clone(), "[1]".to_string());
        std::fs::write(&file, serde_json::to_string(&original).unwrap()).unwrap();
        let mut store = open();
        assert_eq!(store.get(&current).as_deref(), Some("[1]"));
        store.set(current.clone(), "[2]".into());
        store.save();
        let mut older: BTreeMap<String, String> = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        older.remove(&former);
        std::fs::write(&file, serde_json::to_string(&older).unwrap()).unwrap();
        assert!(open().get(&current).is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn preferences_upgrade_is_scoped_atomic_and_does_not_restore_forgotten_history() {
        let dir = std::env::temp_dir().join(format!("luge-upgrade-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let file = dir.join("prefs");
        let prefix = DISK_HISTORY.split_once('-').unwrap().0;
        let history = "recent-searches-v1|https://silo.test|one|p";
        let other = "recent-searches-v1|https://silo.test|two|p";
        let fields = ["accent-v1", "profile-accent-v1", "reduce-motion-v1", "screensaver-v1",
                      "show-missing-episodes-v1", history, other];
        let untouched = ["vendor-accent-v1", "silo-webos-servers-v1", crate::phones::SECRET, crate::phones::KEY];
        let mut original = BTreeMap::new();
        for key in fields { original.insert(format!("{prefix}-{key}"), key); }
        for key in untouched { original.insert(key.to_owned(), "keep"); }
        for key in ["accent-v1|extra", "recent-searches-v1|a||p", "recent-searches-v1|s|u|p|more", "unknown"] {
            original.insert(format!("{prefix}-{key}"), "keep");
        }
        original.insert("luge-accent-v1".to_owned(), "newer");
        std::fs::write(&file, serde_json::to_string(&original).unwrap()).unwrap();
        let open = || Store::open(vec![file.clone()]);
        let mut store = open();
        for field in fields {
            assert_eq!(store.get(&format!("luge-{field}")).as_deref(), Some(if field == "accent-v1" { "newer" } else { field }));
            assert!(store.get(&format!("{prefix}-{field}")).is_none());
        }
        let blocked = dir.join("prefs.new");
        std::fs::create_dir(&blocked).unwrap();
        store.save();
        assert!(store.changed);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), serde_json::to_string(&original).unwrap());
        std::fs::remove_dir(&blocked).unwrap();
        let mut retry = open();
        retry.save();
        assert!(!open().changed);
        retry.remove(&format!("luge-{history}"));
        retry.remove("luge-accent-v1");
        retry.save();
        let final_store = open();
        assert!(final_store.get(&format!("luge-{history}")).is_none());
        assert!(final_store.get("luge-accent-v1").is_none());
        assert_eq!(final_store.get(&format!("luge-{other}")).as_deref(), Some(other));
        for (key, _) in original.iter().filter(|(_, v)| **v == "keep") {
            assert_eq!(final_store.get(key).as_deref(), Some("keep"));
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn renewal_commits_the_pending_036_upgrade_after_a_refused_save() {
        use serde_json::json;
        let dir = std::env::temp_dir().join(format!("luge-upgrade-renew-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let file = dir.join("prefs");
        let blocked = dir.join("prefs.new");
        let open = || Store::open(vec![file.clone()]);
        let url = "https://silo.test";
        let account = |user: &str, profile: &str, child: bool| json!({
            "id": format!("local-{user}"), "userId": user, "username": user, "lastUsedAt": 1,
            "session": {"serverUrl": url, "userId": user, "username": user, "accessToken": "",
                "refreshToken": format!("fixture-{user}"), "profileId": profile,
                "profileToken": format!("proof-{user}"), "profileMetadataLoaded": true, "profileIsChild": child}
        });
        let mut rows = json!([{"id":"home", "url":url, "name":"Home", "lastUsedAt":1,
            "activeAccountId":"local-one", "accounts":[account("one","p",true), account("two","q",false)]}]);
        let mut original: BTreeMap<String, String> = BTreeMap::from([
            ("silo-webos-servers-v1".into(), rows.to_string()),
            ("silo-webos-active-server-v1".into(), "home".into()),
            ("silo-webos-child-held-v1".into(), json!({"serverUrl":url,"userId":"one"}).to_string()),
            ("silo-webos-child-pin-v1".into(), json!({"iterations":100000,"salt":"fixture","hash":"fixture"}).to_string()),
            ("silo-webos-child-pin-tries-v1".into(), json!({"count":5,"at":1000}).to_string()),
            (crate::phones::KEY.into(), json!([{"deviceId":"fake","name":"Phone","allowedAt":1}]).to_string()),
            (crate::phones::SECRET.into(), "sealed-fixture".into()),
            ("future-setting".into(), "keep".into()),
        ]);
        let previous = DISK_HISTORY.split_once('-').unwrap().0;
        let settings = [
            ("accent-v1", json!({"https://silo.test":"#abcdef"}).to_string()),
            ("profile-accent-v1", json!({"https://silo.test|p":"none","https://silo.test|q":"#123456"}).to_string()),
            ("reduce-motion-v1", "1".into()), ("screensaver-v1", "0".into()),
            ("show-missing-episodes-v1", "1".into()),
        ];
        let histories = [("one|p", "first"), ("one|q", "sibling"), ("two|q", "second")];
        for (field, value) in &settings { original.insert(format!("{previous}-{field}"), value.clone()); }
        for (owner, query) in histories {
            original.insert(format!("{previous}-recent-searches-v1|{url}|{owner}"), json!([query]).to_string());
        }
        let bytes = serde_json::to_vec(&original).unwrap();
        std::fs::write(&file, &bytes).unwrap();
        let mut store = open();

        // Both the first automatic save and the first renewal are refused.
        std::fs::create_dir(&blocked).unwrap();
        store.save();
        rows[0]["accounts"][0]["session"]["refreshToken"] = json!("fixture-rotated");
        let renewal = json!([["silo-webos-servers-v1", rows.to_string()]]).to_string();
        assert!(!store.commit_account(&renewal));
        assert!(std::fs::read(&file).unwrap() == bytes);
        assert!(store.changed && store.all == open().all);
        assert!(store.all.get(REGISTRY) == original.get(REGISTRY));
        for (field, value) in &settings {
            assert!(store.all.get(&format!("luge-{field}")) == Some(value), "missing {field}");
        }

        // A retry can win the race with the next automatic save. Inspect the
        // actual disk names before reopening can normalize a bad write.
        std::fs::remove_dir(&blocked).unwrap();
        assert!(store.commit_account(&renewal));
        let mut expected = original;
        expected.insert("silo-webos-servers-v1".into(), rows.to_string());
        for (field, value) in settings {
            expected.remove(&format!("{previous}-{field}"));
            expected.insert(format!("luge-{field}"), value);
        }
        let disk: BTreeMap<String, String> = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert!(disk == expected, "renewal changed unrelated records or wrote the wrong disk keys");
        let restart = open();
        assert!(!restart.changed && restart.all == store.all);
        assert!(restart.get(REGISTRY) == Some(rows.to_string()));
        for (owner, query) in histories {
            assert!(restart.get(&format!("luge-recent-searches-v1|{url}|{owner}")) == Some(json!([query]).to_string()));
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn child_owner_follows_the_account_transaction_even_after_restart() {
        let dir = std::env::temp_dir().join(format!("luge-child-save-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let file = dir.join("prefs");
        let held = "silo-webos-child-held-v1";
        let edit = serde_json::json!([[REGISTRY, "updated"], [held, "selected"]]).to_string();
        let mut store = Store::open(vec![file.clone()]);
        let blocked = dir.join("prefs.new");
        std::fs::create_dir(&blocked).unwrap();
        assert!(!store.commit_account(&edit));
        assert!(store.get(held).is_none() && store.get(REGISTRY).is_none());
        std::fs::remove_dir(&blocked).unwrap();
        assert!(store.commit_account(&edit));
        let again = Store::open(vec![file]);
        assert_eq!(again.get(held).as_deref(), Some("selected"));
        assert_eq!(again.get(REGISTRY).as_deref(), Some("updated"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn account_commit_needs_a_durable_write_and_rejects_native_keys() {
        let dir = std::env::temp_dir().join(format!("luge-account-commit-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let file = dir.join("prefs");
        let blocked = dir.join("prefs.new");
        let chosen = "silo-webos-active-server-v1";
        let registry = "silo-webos-servers-v1";
        let mut store = Store::open(vec![file.clone()]);
        store.set(chosen.into(), "old".into());
        store.set(registry.into(), "old-rows".into());
        store.save();
        let edits = serde_json::json!([[registry, "new-rows"], [chosen, null]]).to_string();
        std::fs::create_dir(&blocked).unwrap();
        assert!(!store.commit_account(&edits));
        assert_eq!(store.get(chosen).as_deref(), Some("old"));
        assert_eq!(store.get(registry).as_deref(), Some("old-rows"));
        std::fs::remove_dir(&blocked).unwrap();
        for private in [crate::phones::SECRET, crate::phones::KEY] {
            assert!(!store.commit_account(&serde_json::json!([[chosen, null], [private, "bad"]]).to_string()));
        }
        store.save();
        let restart = Store::open(vec![file.clone()]);
        assert_eq!(restart.get(chosen).as_deref(), Some("old"));
        assert_eq!(restart.get(registry).as_deref(), Some("old-rows"));
        assert!(store.commit_account(&edits));
        let done = Store::open(vec![file]);
        assert!(done.get(chosen).is_none());
        assert_eq!(done.get(registry).as_deref(), Some("new-rows"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn interrupted_account_change_keeps_the_last_complete_v1_store() {
        let dir = std::env::temp_dir().join(format!("luge-account-restart-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let file = dir.join("prefs");
        let beside = dir.join("prefs.new");
        let registry = "silo-webos-servers-v1";
        let active = "silo-webos-active-server-v1";
        let account = serde_json::json!({"id":"local","userId":"viewer","extension":true,
            "session":{"profileId":"default","profileIsChild":true,"serverUrl":"https://silo.test",
                       "userId":"viewer","accessToken":"","refreshToken":"fixture"}});
        let rows = serde_json::json!([{"id":"server","url":"https://silo.test",
            "accounts":[account],"activeAccountId":"local"}]).to_string();
        let mut store = Store::open(vec![file.clone()]);
        store.set(registry.into(), rows.clone());
        store.set(active.into(), "server".into());
        store.set("future-setting".into(), "unchanged".into());
        store.set(crate::phones::KEY.into(), "[]".into());
        store.set(crate::phones::SECRET.into(), "fixture".into());
        store.save();
        // Simulate process death before rename. Opening the app must ignore
        // the partial replacement, even if it is independently valid JSON.
        std::fs::write(&beside, "{}").unwrap();
        let mut reopened = Store::open(vec![file.clone()]);
        assert!(reopened.get(registry).as_deref() == Some(rows.as_str()));
        assert_eq!(reopened.get(active).as_deref(), Some("server"));
        reopened.set(registry.into(), "[]".into());
        reopened.remove(active);
        reopened.save();
        let again = Store::open(vec![file]);
        assert!(again.get(active).is_none());
        assert!(again.get(registry).as_deref() == Some("[]"));
        assert_eq!(again.get("future-setting").as_deref(), Some("unchanged"));
        assert!(again.get(crate::phones::KEY).as_deref() == Some("[]"));
        assert!(again.get(crate::phones::SECRET).as_deref() == Some("fixture"));
        assert!(!beside.exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_failed_save_is_retried_without_another_edit() {
        let dir = std::env::temp_dir().join(format!("luge-store-retry-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let file = dir.join("prefs");
        let blocked = dir.join("prefs.new");
        let mut store = Store::open(vec![file.clone()]);
        store.set("pref".into(), "dark".into());
        std::fs::create_dir(&blocked).unwrap();
        store.save();
        assert!(!file.exists());
        std::fs::remove_dir(&blocked).unwrap();
        store.save();
        assert_eq!(Store::open(vec![file]).get("pref").as_deref(), Some("dark"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_failed_save_cannot_move_a_phone_reset_to_a_shadow_copy() {
        let dir = std::env::temp_dir().join(format!("luge-store-owner-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let first = dir.join("first.json");
        let other = dir.join("other.json");
        let places = vec![first.clone(), other.clone()];
        let mut store = Store::open(places.clone());
        store.set("allowed".into(), "one".into());
        store.save();
        // A directory in the temporary file's place blocks writing even as root.
        let blocked = dir.join("first.json.new");
        std::fs::create_dir(&blocked).unwrap();
        store.set("pref".into(), "a".into());
        store.save();
        assert!(!store.replace_phone_access("pair", Some("new"), "allowed"));
        assert!(!other.exists());
        assert_eq!(store.get("allowed").as_deref(), Some("one"));
        let mut again = Store::open(places.clone());
        again.set("pref".into(), "b".into());
        again.save();
        assert!(!again.replace_phone_access("pair", Some("new"), "allowed"));
        assert!(!other.exists());
        std::fs::remove_dir(blocked).unwrap();
        assert!(again.replace_phone_access("pair", Some("new"), "allowed"));
        assert!(Store::open(places).get("allowed").is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn it_is_there_again_next_time_and_nobody_else_can_read_it() {
        let dir = std::env::temp_dir().join(format!("spool-store-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let places = vec![dir.join("not/there.json"), dir.join("a.json")];
        let mut s = Store::open(places.clone());
        assert!(s.is_empty());
        s.set("k".into(), "v".into());
        s.save();
        assert_eq!(std::fs::metadata(&places[1]).unwrap().permissions().mode() & 0o777, 0o600);
        let mut s = Store::open(places.clone());
        assert_eq!(s.get("k").as_deref(), Some("v"));
        s.remove("k");
        s.save();
        assert!(Store::open(places).is_empty() && !dir.join("a.json.new").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
