//! The phones the viewer allowed, by the id each one gives itself. Only on this television, where the web app keeps them too.
use super::wire::name;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const KEY: &str = "silo-webos-allowed-phones-v1";
const MOST: usize = 50;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
struct One { device_id: String, name: String, /** Milliseconds, as the web app writes it. */ allowed_at: f64 }
#[derive(Clone, Default)]
pub struct Allowed(Vec<One>);

impl Allowed {
    /// What doesn't read is left out, and the others stay.
    pub fn read(kept: Option<&str>) -> Allowed {
        let all: Vec<Value> = kept.and_then(|k| serde_json::from_str(k).ok()).unwrap_or_default();
        Allowed(all.into_iter().filter_map(|one| serde_json::from_value(one).ok()).filter(|one: &One| !one.device_id.is_empty()).collect())
    }
    pub(super) fn devices(&self) -> Vec<(String, String)> {
        self.0.iter().map(|one| (one.device_id.clone(), one.name.clone())).collect()
    }
    pub fn json(&self) -> String { serde_json::to_string(&self.0).unwrap_or_default() }
    pub fn has(&self, id: &str) -> bool { !id.is_empty() && self.0.iter().any(|one| one.device_id == id) }
    /// Return displaced devices so their live connections can be revoked too.
    pub fn add(&mut self, id: &str, called: &str, now: f64) -> Vec<String> {
        if id.trim().is_empty() { return vec![] }
        self.forget(id);
        let called = name(called, 120);
        self.0.push(One { device_id: id.into(), name: if called.is_empty() { "Phone".into() } else { called }, allowed_at: now });
        self.0.drain(..self.0.len().saturating_sub(MOST)).map(|one| one.device_id).collect()
    }
    pub fn forget(&mut self, id: &str) { self.0.retain(|one| one.device_id != id) }
}
