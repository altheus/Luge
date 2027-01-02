use super::*;
use crate::localize::Key;

impl Editor {
    pub(super) fn discover_theme(&self) {
        if self.who.temporary() || text(&self.who.fields()["profileId"]).is_empty()
            || self.state.borrow().theme_available.is_some() {
            return;
        }
        self.state.borrow_mut().theme_available = Some(false);
        self.spawn(|e| async move {
            if !e.visible() || !e.ui.theme_music_supported(&e.who).await || !e.visible() { return }
            let Ok(rows) = e.ui.effective(&e.who,&THEME).await else { return };
            if !e.visible() || THEME.iter().any(|key| !rows[*key]["value"].is_boolean()) { return }
            let mut state = e.state.borrow_mut();
            for key in THEME {
                state.values[key] = rows[key]["value"].clone();
                state.sources.insert(key.into(),text(&rows[key]["source"]).into());
            }
            state.theme_available = Some(true);
            drop(state);
            e.draw();
        });
    }

    fn theme_visible(&self, state: &State) -> bool {
        state.theme_available == Some(true) && !self.who.temporary()
            && THEME.iter().all(|key| state.values[*key].is_boolean()
                && state.remote(key) && state.field(key).is_some_and(permits_device))
    }

    pub(super) fn theme_rows(&self, state: &State) -> Vec<Row> {
        if !self.theme_visible(state) { return vec![] }
        let current = api::theme_music_mode(state.values[THEME[0]] == true,state.values[THEME[1]] == true);
        let lang = self.ui.language();
        let choices = [("off",Key::LugeThemeOff),("once",Key::LugeThemeOnce),("loop",Key::LugeThemeLoop)]
            .into_iter().map(|(value,key)| Choice::new(lang.word(key),value)).collect();
        let mut rows = vec![Row::pills("theme-music",lang.word(Key::LugeThemeTitle),choices,&json!(current),
            |value| Action::ThemeMode(Some(match text(&value) { "loop" => "loop", "once" => "once", _ => "off" })))];
        if THEME.iter().any(|key| state.overridden(key)) {
            rows.push(Row::value("theme-use-profile",lang.word(Key::SettingsProfileSettingsUseRow),"",Action::ThemeMode(None)));
        }
        rows
    }

    pub(super) fn set_theme_mode(&self, mode: Option<&'static str>) {
        let mut state = self.state.borrow_mut();
        if !self.theme_visible(&state) || THEME.iter().any(|key| state.saving.contains(*key)) { return }
        let writes: Vec<_> = if let Some(mode) = mode {
            let mut keys = api::theme_music_writes(mode,true);
            // Set repeat first when turning on, and stop first when turning off.
            if mode != "off" { keys.reverse(); }
            keys.into_iter().map(|(key,value)| (key,Some(json!(value)))).collect()
        } else {
            THEME.into_iter().filter(|key| state.overridden(key)).map(|key| (key,None)).collect()
        };
        if writes.is_empty() { return }
        let revisions = THEME.map(|key| {
            state.saving.insert(key.into());
            state.bump(key)
        });
        state.error.clear();
        drop(state);
        self.draw();
        self.spawn(move |e| async move {
            let retired = || THEME.into_iter().zip(revisions).any(|(key,revision)| !e.current(key,revision));
            let result = async {
                if !e.ui.theme_music_supported(&e.who).await { return Err(Error::Changed) }
                let device = e.ui.client().device_id()?;
                for (key,value) in writes {
                    if retired() { return Err(Error::Changed) }
                    let change = api::scoped_change(e.who.fields(),&device,key,api::Scope::Device,value.as_ref());
                    e.submit_until(change,&retired).await?;
                }
                Ok::<_,Error>(())
            }.await;
            if retired() { return }
            if result == Err(Error::Changed) {
                let mut state = e.state.borrow_mut();
                for key in THEME { state.saving.remove(key); }
                state.theme_available = Some(false);
                drop(state);
                e.redraw();
                return;
            }
            let effective = e.ui.effective(&e.who,&THEME).await;
            if retired() { return }
            let mut state = e.state.borrow_mut();
            for key in THEME { state.saving.remove(key); }
            if let Ok(rows) = effective {
                for key in THEME {
                    if let Some(value) = rows[key]["value"].as_bool() {
                        state.values[key] = value.into();
                        state.sources.insert(key.into(),text(&rows[key]["source"]).into());
                    }
                }
            }
            if result.is_err() { state.error = e.ui.language().word(Key::LugeThemeSaveRejected).into(); }
            drop(state);
            e.redraw();
        });
    }
}
