//! A second tap can arrive before the first reply. Keep the last confirmed
//! value for that key until the newest successful revision is known.
use super::*;
use std::collections::BTreeSet;

#[derive(Clone)]
pub(super) enum Snapshot {
    Setting(Option<Value>, Option<String>),
    Appearance(Value, bool),
    Brightness(Value),
}

pub(super) struct Pending {
    confirmed: Snapshot,
    saved: bool,
    waiting: BTreeSet<u64>,
}

pub(super) struct Resolution {
    pub latest: bool,
    pub saved: bool,
}

impl State {
    pub(super) fn begin_edit(&mut self, key: &'static str, before: Snapshot) -> u64 {
        let mut batch = self.pending.remove(key).unwrap_or_else(|| Pending {
            confirmed: before, saved: false, waiting: BTreeSet::new(),
        });
        let revision = self.bump(key);
        batch.waiting.insert(revision);
        self.pending.insert(key, batch);
        self.saving.insert(key.into());
        revision
    }

    // Older replies can still establish the rollback value until a newer
    // edit succeeds. After that, even a shared renewal must not replay them.
    pub(super) fn confirmed_setting(&self, key: &str) -> Option<(Value, String)> {
        let Snapshot::Setting(Some(value),Some(source)) = &self.pending.get(key)?.confirmed else { return None };
        (!source.is_empty()).then(|| (value.clone(),source.clone()))
    }

    pub(super) fn awaiting(&self, key: &str, revision: u64) -> bool {
        self.pending.get(key).is_some_and(|batch| batch.waiting.contains(&revision))
    }

    pub(super) fn resolve(&mut self, key: &str, revision: u64, accepted: Option<Snapshot>) -> Option<Resolution> {
        let latest = self.revision(key);
        let batch = self.pending.get_mut(key)?;
        if !batch.waiting.remove(&revision) { return None }
        if let Some(snapshot) = accepted {
            batch.confirmed = snapshot;
            batch.saved = true;
            batch.waiting.retain(|&n| n > revision);
        }
        // Keep a newer choice visible while it is outstanding. If it failed
        // first, an older success can still establish the rollback value.
        if batch.waiting.contains(&latest) { return None }
        let confirmed = batch.confirmed.clone();
        let done = batch.waiting.is_empty();
        let saved = done && batch.saved;
        if done {
            self.saving.remove(key);
            self.bump(key);
        }
        match confirmed {
            Snapshot::Setting(value, source) => {
                if let Some(value) = value { self.values[key] = value; }
                else { self.values.as_object_mut().unwrap().remove(key); }
                if let Some(source) = source { self.sources.insert(key.into(), source); }
                else { self.sources.remove(key); }
            }
            Snapshot::Appearance(look, here) => {
                self.look = look;
                self.look_here = here;
            }
            Snapshot::Brightness(levels) => self.brightness = Some(levels),
        }
        Some(Resolution { latest: revision == latest, saved })
    }
}
