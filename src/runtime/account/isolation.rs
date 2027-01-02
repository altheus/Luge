use super::{address, text, Error, Registry, Result};
use crate::store::Store;
use serde_json::Value;
use std::collections::BTreeSet;

pub(crate) const NAVIGATION_KEY: &str = "silo-webos-navigation-v1";
const ACCENTS: &str = "luge-profile-accent-v1";
const HISTORY: &str = "luge-recent-searches-v1|";

#[must_use]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Cleanup {
    StillSignedIn,
    // Apply to the same (server, user) in the in-memory Home cache.
    ForgetHomeRails,
}

// Store maps the logical prefix to its rollback spelling. Match the same
// three complete fields, leaving opaque or incomplete records untouched.
fn history_of(key: &str, server: &str, user: &str) -> bool {
    let Some(scope) = key.strip_prefix(HISTORY) else { return false };
    let mut fields = scope.split('|');
    fields.next().is_some_and(|url| address(url) == server)
        && fields.next() == Some(user)
        && fields.next().is_some_and(|id| !id.is_empty())
        && fields.next().is_none()
}

// V2 layouts belong to one account, including profiles no longer in
// the chooser. Only an exact three-string scope proves ownership.
fn home_layout_of(key: &str, server: &str, user: &str) -> bool {
    let Some(scope) = key.strip_prefix("luge-home-sections-v2|") else { return false };
    let Ok([url, owner, _]) = serde_json::from_str::<[String; 3]>(scope) else { return false };
    address(&url) == server && owner == user
}

fn device_caption_of(key: &str, server: &str, user: &str) -> bool {
    let Some(scope) = key.strip_prefix(crate::runtime::prefs::local::DEVICE_CAPTION_STYLE) else { return false };
    let Ok([url, owner, _]) = serde_json::from_str::<[String; 3]>(scope) else { return false };
    address(&url) == server && owner == user
}

// Existing account-scoped keys can protect an unselected profile after
// restart. Never use them to infer a deletion, login or active selection.
fn saved_profile(key: &str) -> Option<[String; 3]> {
    if let Some(scope) = key.strip_prefix(HISTORY) {
        let mut fields = scope.split('|');
        let tuple = [fields.next()?.into(), fields.next()?.into(), fields.next()?.into()];
        return fields.next().is_none().then_some(tuple);
    }
    let scope = key.strip_prefix("luge-home-sections-v2|")
        .or_else(|| key.strip_prefix("luge-upper-v1|"))?;
    serde_json::from_str(scope).ok()
}

// Installed keys use the original session URL. Match the complete mount
// and its separator, allowing only trailing slash variants of that mount.
fn after_server<'a>(scope: &'a str, server: &str) -> Option<&'a str> {
    scope.trim_start().strip_prefix(server)?.trim_start_matches('/').trim_start().strip_prefix('.')
}

fn browse_field(field: &str) -> bool {
    // Legacy per-profile keys (including the sign-out simulator's
    // movies record) and current per-library and media-kind records.
    if matches!(field, "sort" | "movies" | "series" | "all" | "state" | "preserve") {
        return true;
    }
    let Some((library, setting)) = field.rsplit_once('.') else { return false };
    if !matches!(setting, "state" | "preserve") {
        return false;
    }
    let library = match library.split_once('.') {
        Some((library, kind)) if kind.starts_with("type-") && kind.len() > 5 && !kind.contains('.') => library,
        Some(_) => return false,
        None => library,
    };
    !library.is_empty() && !library.contains('/')
}

fn browse_of(scope: &str, id: &str) -> bool {
    scope.strip_prefix(id).and_then(|s| s.strip_prefix('.')).is_some_and(browse_field)
}

// Browse uses dots between the mount, profile and library. A surviving
// mount can have a different split, even if its owner is currently on
// another profile or signed out. Check the original spelling, including
// the separator, before removing a locally matched key.
fn other_browse_mount(scope: &str, server: &str, rows: &[Value]) -> bool {
    rows.iter().filter_map(|row| text(row, "url")).map(address).any(|other| {
        if other.is_empty() || other == server { return false }
        let Some(rest) = after_server(scope, other) else { return false };
        rest.match_indices('.').any(|(i, _)| i > 0 && browse_field(&rest[i + 1..]))
    })
}

// Only the existing exact rollback key can be matched on a later run.
// Store no URLs, profile IDs, layout contents or deletion targets. Bind each
// fingerprint to its own mount even if a damaged list moves between mounts.
pub(super) fn fingerprint(fields: &[&str]) -> String {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    for field in fields {
        hash.update((field.len() as u64).to_be_bytes());
        hash.update(field.as_bytes());
    }
    data_encoding::HEXLOWER.encode(&hash.finalize())
}

fn legacy_profile<'a>(key: &'a str, server: &str) -> Option<&'a str> {
    // A dotted suffix could instead be part of a neighboring mount.
    let (url, id) = key.strip_prefix("silo-webos-home-sections.")?.rsplit_once('.')?;
    (address(url) == server && !id.trim().is_empty() && !id.contains('/')
        && !id.chars().any(char::is_control)).then_some(id)
}

impl Registry {
    fn legacy(store: &mut Store, server: &str, profile_ids: &[&str], rows: &[Value],
              shared_mount: bool) -> Result<()> {
        // Each departure supplies only its own profile list. Keep the
        // exact existing keys until no other account shares this mount.
        // Never feed deferred IDs to browse, history or device cleanup.
        let marker = format!("luge-home-deferred-v1|{}", fingerprint(&[server]));
        let previous = store.get(&marker).and_then(|raw| serde_json::from_str::<BTreeSet<String>>(&raw).ok())
            .unwrap_or_default();
        let mut pending = BTreeSet::new();
        for key in store.keys() {
            if let Some(id) = legacy_profile(&key, server) {
                // M.extra.p can mean M / extra.p or M.extra / p. Even
                // an expired or unselected neighbor can own the latter.
                let scope = key.strip_prefix("silo-webos-home-sections.").ok_or(Error::InvalidIdentity)?;
                if rows.iter().filter_map(|row| text(row, "url")).map(address).any(|other|
                    !other.is_empty() && other != server && after_server(scope, other)
                        .is_some_and(|suffix| !suffix.is_empty() && !suffix.contains('/'))) {
                    continue;
                }
                let proof = fingerprint(&[server, &key]);
                if previous.contains(&proof) || profile_ids.contains(&id) {
                    if shared_mount { pending.insert(proof); } else { store.remove(&key); }
                }
            }
        }
        if pending.is_empty() {
            store.remove(&marker);
        } else {
            store.set(marker, serde_json::to_string(&pending).map_err(|_| Error::Save)?);
        }
        Ok(())
    }

    pub(crate) fn owns_account(&mut self, store: &Store, url: &str, user: &str) -> Result<bool> {
        Ok(self.all(store)?.iter().any(|row| text(row, "url").map(address) == Some(address(url))
            && row["accounts"].as_array().into_iter().flatten().any(|a| text(a, "userId") == Some(user))))
    }

    // Called only for a proven slot departure inside the registry commit.
    // A surviving alias retains all data. Keep evidence for its last exit
    // without treating a late network response as a fresh departure.
    pub(super) fn stage_departure(&mut self, store: &mut Store, url: &str, user: &str,
                                  ids: &[&str]) -> Result<()> {
        if self.owns_account(store, url, user)? {
            let rows = self.all(store)?;
            return Self::legacy(store, address(url), ids, &rows, true);
        }
        let _ = self.forget_account_data(store, url, user, ids)?;
        Ok(())
    }

    // A removed slot may have a surviving alias without a live grant.
    // The local registry, including expired accounts, still owns its data.
    pub(crate) fn cleanup_departure(&mut self, store: &mut Store, url: &str, user: &str,
                                    ids: &[&str]) -> Result<Cleanup> {
        if self.owns_account(store, url, user)? {
            return Ok(Cleanup::StillSignedIn);
        }
        let result = self.forget_account_data(store, url, user, ids)?;
        // Only additional evidence received after local sign-out arrives here.
        store.save();
        Ok(result)
    }

    pub(crate) fn forget_account_data(&mut self, store: &mut Store, url: &str, user: &str,
                                       profile_ids: &[&str]) -> Result<Cleanup> {
        let server = address(url);
        if server.is_empty() || user.is_empty() {
            return Err(Error::InvalidIdentity);
        }
        let mut local: BTreeSet<_> = profile_ids.iter().copied().filter(|s| !s.is_empty()).collect();
        let mut global = local.clone();
        let mut surviving = BTreeSet::new();
        let mut shared_mount = false;
        let mut owners = BTreeSet::new();
        // Inspect every matching row before deleting anything. An older
        // signed-out alias may precede a newly authenticated live owner.
        let rows = self.all(store)?;
        for row in &rows {
            let same = text(row, "url").map(address) == Some(server);
            for account in row["accounts"].as_array().into_iter().flatten() {
                // Legacy Home keys have no user field. A different account
                // can own this profile even when another profile is selected.
                if same && text(account, "userId") != Some(user) { shared_mount = true; }
                // A signed-out slot can remain on disk. Its own saved keys
                // cannot protect the departing profile from its cleanup.
                if !same || text(account, "userId") != Some(user) {
                    if let (Some(url), Some(owner)) = (text(row, "url"), text(account, "userId")) {
                        owners.insert((address(url).to_owned(), owner.to_owned()));
                    }
                    if let Some(ids) = self.known_profiles(row, account) {
                        for id in ids {
                            global.remove(id.as_str());
                            if same {
                                local.remove(id.as_str());
                                surviving.insert(id.clone());
                            }
                        }
                    }
                }
                let Some(session) = account.get("session") else { continue };
                if same && text(session, "userId") == Some(user) {
                    return Ok(Cleanup::StillSignedIn);
                }
                if let Some(id) = text(session, "profileId") {
                    global.remove(id);
                    if same {
                        local.remove(id);
                        surviving.insert(id.to_owned());
                    }
                }
            }
        }

        for key in store.keys() {
            let Some([url, owner, id]) = saved_profile(&key) else { continue };
            let mount = address(&url);
            if id.is_empty() || !owners.contains(&(mount.to_owned(), owner)) { continue }
            global.remove(id.as_str());
            if mount == server {
                local.remove(id.as_str());
                surviving.insert(id);
            }
        }

        Self::legacy(store, server, profile_ids, &rows, shared_mount)?;
        for key in store.keys() {
            let browse = key.strip_prefix("silo.browsePrefs.").is_some_and(|scope| {
                let Some(rest) = after_server(scope, server) else { return false };
                local.iter().any(|id| browse_of(rest, id))
                    && !surviving.iter().any(|id| browse_of(rest, id))
                    && !other_browse_mount(scope, server, &rows)
            });
            if home_layout_of(&key, server, user) || history_of(&key, server, user)
                || device_caption_of(&key, server, user) || browse {
                store.remove(&key);
            }
        }
        for id in global {
            store.remove(&format!("silo.subtitleMatchesDevice.{id}"));
        }
        if let Some(Value::Object(mut saved)) = parsed(store, ACCENTS) {
            let count = saved.len();
            saved.retain(|scope, _| !scope.split_once('|').is_some_and(|(url, id)| {
                address(url) == server && local.contains(id)
            }));
            if saved.len() != count {
                store.set(ACCENTS.into(), Value::Object(saved).to_string());
            }
        }
        if let Some(route) = parsed(store, NAVIGATION_KEY) {
            if text(&route, "serverUrl").map(address) == Some(server)
                && text(&route, "profileId").is_some_and(|id| match route.get("userId") {
                    Some(owner) => owner.as_str() == Some(user),
                    None => local.contains(id),
                }) {
                store.remove(NAVIGATION_KEY);
            }
        }
        Ok(Cleanup::ForgetHomeRails)
    }
}

fn parsed(store: &Store, key: &str) -> Option<Value> {
    serde_json::from_str(&store.get(key)?).ok()
}
