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

impl Registry {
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
        // Inspect every matching row before deleting anything. An older
        // signed-out alias may precede a newly authenticated live owner.
        for row in self.all(store)? {
            let same = text(&row, "url").map(address) == Some(server);
            for account in row["accounts"].as_array().into_iter().flatten() {
                // Legacy Home keys have no user field. A different account
                // can own this profile even when another profile is selected.
                if same && text(account, "userId") != Some(user) { shared_mount = true; }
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
            let sections = key.strip_prefix("silo-webos-home-sections.")
                .and_then(|scope| after_server(scope, server));
            let browse = key.strip_prefix("silo.browsePrefs.")
                .and_then(|scope| after_server(scope, server));
            if home_layout_of(&key, server, user) || history_of(&key, server, user)
                || (!shared_mount && sections.is_some_and(|id| local.contains(id)))
                || browse.is_some_and(|scope| local.iter().any(|id| {
                    browse_of(scope, id)
                }) && !surviving.iter().any(|id| browse_of(scope, id))) {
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
                && text(&route, "profileId").is_some_and(|id| local.contains(id))
                && route.get("userId").map_or(true, |owner| owner.as_str() == Some(user)) {
                store.remove(NAVIGATION_KEY);
            }
        }
        Ok(Cleanup::ForgetHomeRails)
    }
}

fn parsed(store: &Store, key: &str) -> Option<Value> {
    serde_json::from_str(&store.get(key)?).ok()
}
