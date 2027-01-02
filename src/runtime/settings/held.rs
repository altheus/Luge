use super::*;
use crate::localize::Key;

// Only ordinary one-request preferences can be held. Account, device and
// hardware changes, plus multi-write operations, keep their original flow.
pub(super) fn eligible(key: &str) -> bool {
    matches!(key, META | FALLBACK | LANGUAGE | MODE | FORCED) || HOME_ROWS.contains(&key)
}

pub(super) fn retryable(error: &Error) -> bool {
    *error == Error::Network || error.status().is_some_and(|status| matches!(status,408 | 429 | 500..=599))
}

#[derive(Clone)]
pub(super) struct Change {
    pub before: Value,
    pub source: String,
    pub intended: Value,
    pub request: Value,
    pub revision: u64,
}

impl Editor {
    pub(super) fn held_group(&self,state: &State) -> Option<Group> {
        if self.who.temporary() || state.held.is_empty() { return None }
        let lang = self.ui.language();
        let mut keys: Vec<_> = state.held.keys().copied().collect();
        keys.sort_unstable();
        let mut rows = vec![Row::note(lang.word(Key::LugeHeldBody))];
        rows.extend(keys.into_iter().filter_map(|key| {
            let field = state.field(key)?;
            let label = lang.setting(key,text(&field["label"]));
            Some(Row::value(&format!("held-{key}"),label,"",Action::HeldMenu(key)))
        }));
        Some(Group::new(lang.word(Key::LugeHeldTitle),rows))
    }

    pub(super) fn held_menu(&self,key: &'static str) {
        let state = self.state.borrow();
        let Some(change) = state.held.get(key) else { return };
        let revision = change.revision;
        let lang = self.ui.language();
        let title = state.field(key).map_or_else(|| lang.word(Key::LugeHeldTitle).to_owned(),
            |field| lang.setting(key,text(&field["label"])).to_owned());
        drop(state);
        self.pick(&title, vec![
            (Choice::new(lang.word(Key::LugeHeldRetry),Value::Null),false,Action::RetryHeld(key,revision)),
            (Choice::new(lang.word(Key::LugeHeldDiscard),Value::Null),false,Action::DiscardHeld(key,revision))
        ]);
    }

    pub(super) fn discard_held(&self,key: &'static str,revision: u64) {
        if !self.current(key,revision) { return }
        let mut state = self.state.borrow_mut();
        state.bump(key);
        state.error.clear();
        drop(state);
        self.redraw();
    }

    fn can_retry_held(&self, state: &State, key: &str, change: &Change) -> bool {
        let Some(field) = state.field(key).filter(|_| state.remote(key)) else { return false };
        let Some((_,tail)) = change.request["path"].as_str().and_then(|path| path.split_once("?scope=")) else { return false };
        let scope = tail.split('&').next().unwrap_or_default();
        if !matches!(scope,"profile" | "profile_device") || !list(&field["allowed_scopes"]).iter().any(|entry| entry == scope) {
            return false;
        }
        let Ok(device) = self.ui.client().device_id() else { return false };
        let scope = if scope == "profile_device" { api::Scope::Device } else { api::Scope::Profile };
        api::scoped_change(self.who.fields(),&device,key,scope,None)["path"] == change.request["path"]
    }

    pub(super) fn retry_held(&self,key: &'static str,revision: u64) {
        if !self.current(key,revision) || self.who.temporary() { return }
        let mut state = self.state.borrow_mut();
        let Some(change) = state.held.get(key).cloned() else { return };
        if !self.can_retry_held(&state,key,&change) || !state.saving.insert(key.into()) { return }
        drop(state);
        self.draw();
        self.spawn(move |e| async move {
            let retired = || !e.current(key,revision);
            let current = e.ui.effective(&e.who,&[key]).await;
            if retired() { return }
            if !e.visible() {
                e.state.borrow_mut().saving.remove(key);
                return;
            }

            // Compare value and scope. Even if a newer answer happens to
            // have the same value, changing its scope again needs a new edit.
            let result = match current {
                Ok(ref rows) if rows[key].get("value") == Some(&change.before)
                    && rows[key]["source"] == change.source
                    && e.can_retry_held(&e.state.borrow(),key,&change) => {
                    e.submit_change(change.request,&retired,false).await
                }
                Ok(ref rows) if rows[key].get("value") == Some(&change.intended) => Ok(()),
                Ok(_) => Err(Error::Changed),
                Err(error) => Err(error),
            };
            if retired() { return }
            let mut state = e.state.borrow_mut();
            state.saving.remove(key);
            match result {
                Ok(()) => {
                    state.held.remove(key);
                    state.error.clear();
                }
                Err(error) => {
                    state.error = if error == Error::Changed { e.ui.language().word(Key::LugeHeldTitle).into() }
                        else { error.text("This change could not be saved.") };
                }
            }
            drop(state);
            e.reread(key,revision,false).await;
            if !retired() { e.refresh(key); }
        });
    }
}
