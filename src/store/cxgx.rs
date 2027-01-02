//! Account storage for LG CX and GX televisions in Developer Mode.

#[derive(PartialEq, Eq)]
enum Model { CxGx, Other, Retry }

/// Require one complete LG response. An unfamiliar model is a valid
/// answer. An unavailable service is not evidence that this is another TV.
fn classify(reply: &str) -> Model {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Identity<'a> {
        return_value: bool,
        model_name: &'a str,
        sdk_version: &'a str,
    }
    let Ok(tv) = serde_json::from_str::<Identity>(reply) else { return Model::Retry };
    let mut version = tv.sdk_version.split('.');
    let major = version.next().unwrap_or_default();
    let number = |s: &str| s.parse::<u16>().is_ok_and(|n| n.to_string() == s);
    if !tv.return_value || !number(major) || major == "0" || !version.next().is_some_and(number)
        || !version.next().is_some_and(number) || version.next().is_some()
        || tv.model_name.trim().is_empty() || tv.model_name.chars().any(char::is_control)
    { return Model::Retry }
    let canonical = tv.model_name.trim().to_ascii_uppercase();
    let Some(model) = canonical.strip_prefix("OLED") else { return Model::Other };
    let Some((series, region)) = model.split_at_checked(4) else { return Model::Other };
    if !matches!(series, "48CX" | "55CX" | "65CX" | "77CX" | "55GX" | "65GX" | "77GX") {
        return Model::Other
    }
    if tv.model_name != canonical || !matches!(region.as_bytes(), [] | [b'1'..=b'9' | b'A'..=b'Z', b'A'..=b'Z', b'A'..=b'Z']) {
        return Model::Retry
    }
    if major == "5" { Model::CxGx } else { Model::Other }
}

#[cfg(test)]
mod tests;

mod files;
mod db;
#[cfg(test)]
pub(crate) mod fixture;

pub(super) use db::Vault;
use super::Store;
use std::{io, path::Path};

const VERIFY: &str = "luge-confirm-retained-child-pin-v1";

impl Store {
    pub(crate) fn pin_required(&self) -> bool { !self.provisional() && self.protected() && self.all.contains_key(VERIFY) }

    pub(crate) fn confirm_pin(&mut self, input: &str, now: u64) -> io::Result<bool> {
        use crate::runtime::cxgx_child::{self as child, Check, StartCheck};
        if !self.pin_required() || !child::pin_set(self) { return Err(io::ErrorKind::InvalidData.into()) }
        let result = match child::begin_check(self, input, now).map_err(|_| io::ErrorKind::Other)? {
            StartCheck::Done(result) => result,
            StartCheck::Derive(job) => job.run().finish_check(self).map_err(|_| io::ErrorKind::Other)?,
        };
        if result != Check::Passed { return Ok(false) }
        let mut next = self.all.clone();
        next.remove(VERIFY);
        if !self.commit(next) { return Err(io::ErrorKind::Other.into()) }
        Ok(true)
    }
}

pub(crate) enum Opening {
    #[cfg(test)]
    Fixture(Box<dyn FnOnce() -> Store + Send>),
    Database(std::path::PathBuf),
    Identify {
        media: std::path::PathBuf, seed: String,
        #[cfg(test)]
        probe: Option<Box<dyn FnMut() -> Option<String> + Send>>,
    },
}

impl Store {
    pub(crate) fn for_tv(media: &Path, id: &str, reply: Option<&str>, seed: &str) -> Self {
        if id == "io.github.altheus.luge" {
            let opening = match reply.map(classify).unwrap_or(Model::Retry) {
                Model::CxGx => Some(Opening::Database(media.into())),
                Model::Retry => Some(Opening::Identify { media: media.into(), seed: seed.into(), #[cfg(test)] probe: None }),
                Model::Other => None,
            };
            if opening.is_some() { return Self { opening, ..Default::default() } }
        }
        let mut store = Self::open_tv(media, id);
        if store.is_empty() { store.fill(seed); }
        store
    }
}
