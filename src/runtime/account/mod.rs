//! Account storage for one runtime. Only the client exchanges credentials.
//! Never send registry projections or PIN work through the page dispatcher.
pub(crate) mod access;
pub(crate) mod avatars;
pub(crate) mod child;
mod isolation;
pub(crate) mod profile;
mod registry;

pub(crate) use isolation::Cleanup;
#[cfg(test)]
pub(crate) use isolation::NAVIGATION_KEY;
pub(crate) use registry::{Registry, Renewal, Selection, network_disabled};

use crate::store::Store;
use serde_json::Value;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Error {
    InvalidRegistry,
    InvalidIdentity,
    Temporary,
    Changed,
    Save,
    Random,
    InvalidPin,
    Locked,
}

type Result<T> = std::result::Result<T, Error>;

fn commit(store: &mut Store, changes: &[(&str, Option<String>)]) -> Result<()> {
    let edits: Vec<_> = changes.iter()
        .filter(|(key, value)| store.get(key).as_ref() != value.as_ref())
        .collect();
    if edits.is_empty() || store.commit_account(&serde_json::to_string(&edits).map_err(|_| Error::Save)?) {
        Ok(())
    } else {
        Err(Error::Save)
    }
}

fn address(url: &str) -> &str {
    url.trim().trim_end_matches('/')
}

fn text<'a>(object: &'a Value, key: &str) -> Option<&'a str> {
    object.get(key)?.as_str().filter(|value| !value.is_empty())
}

fn temporary(session: &Value) -> bool {
    !matches!(session.get("temporary"), None | Some(Value::Null) | Some(Value::Bool(false)))
}

fn remove(object: &mut Value, key: &str) -> Option<Value> {
    object.as_object_mut()?.remove(key)
}

#[cfg(test)]
mod tests;
