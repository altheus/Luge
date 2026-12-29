//! Only a still-installed viewer can read or update retained preferences.
use super::{Play, Run};
use crate::upper::Preferences;
use serde_json::Value;

impl Play {
    fn upper_key(&self, run: &Run) -> Option<String> {
        // current checks the active run, viewer generation and installed
        // login, including the saved account, profile and proof.
        if run.who.temporary() || !self.current(run) { return None }
        let fields = run.who.fields();
        let server = run.who.server().trim().trim_end_matches('/');
        let owner = [server, fields["userId"].as_str()?, fields["profileId"].as_str()?];
        if owner.iter().any(|id| id.trim().is_empty() || id.chars().any(char::is_control)) { return None }
        Some(format!("luge-upper-v1|{}", serde_json::to_string(&owner).ok()?))
    }

    pub(super) fn upper_seed(&self, run: &Run) -> Value {
        let raw = self.upper_key(run).and_then(|key| self.ui.saved().store.borrow().get(&key));
        serde_json::to_value(Preferences::read(raw)).unwrap_or_else(|_| serde_json::json!({}))
    }

    pub(super) fn upper_edit(&self, run: &Run, message: &Value) {
        if message["n"].as_u64() != Some(run.n) { return }
        let Some(key) = self.upper_key(run) else { return };
        let mut store = self.ui.saved().store.borrow_mut();
        let mut prefs = Preferences::read(store.get(&key));
        if prefs.edit(message).is_none() { return }
        // Core::settle flushes this Store, retaining dirty data on failure.
        if prefs.style.is_none() && prefs.offsets_ms.is_empty() {
            store.remove(&key);
        } else if let Ok(raw) = serde_json::to_string(&prefs) {
            store.set(key, raw);
        }
    }
}
