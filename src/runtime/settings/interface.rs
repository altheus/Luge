use super::*;
use crate::localize::{self, Key, Language};

impl Editor {
    fn app_language_state<'a>(&self, state: &'a State) -> Option<(&'a Value, bool)> {
        if self.who.temporary() || text(&self.who.fields()["profileId"]).is_empty() {
            return None;
        }
        let field = state.field(APP_LANGUAGE)?;
        if !state.remote(APP_LANGUAGE) || !list(&field["allowed_scopes"]).iter().any(|scope| scope == "profile") {
            return None;
        }
        let device = state.sources.get(APP_LANGUAGE).is_some_and(|s| s == "profile_device");
        if device && !permits_device(field) { return None }
        let value = state.values.get(APP_LANGUAGE)?;
        (value.is_null() || value.as_str().is_some_and(|tag| {
            !tag.is_empty() && tag.len() <= 64 && tag.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
        })).then_some((value, device))
    }

    pub(super) fn app_language_row(&self, state: &State) -> Option<Row> {
        let (value, _) = self.app_language_state(state)?;
        let language = self.ui.language();
        let current = value.as_str().map(|tag| {
            Language::lookup(tag).map_or(tag, |selected| selected.word(Key::LugeAppLanguageName))
        }).unwrap_or_else(|| language.word(Key::LugeAppLanguageMatchDevice));
        Some(Row::value(APP_LANGUAGE, language.word(Key::LugeAppLanguage), current, Action::AppLanguagePicker))
    }

    pub(super) fn app_language_picker(&self) {
        let state = self.state.borrow();
        let Some((current, _)) = self.app_language_state(&state) else { return };
        let language = self.ui.language();
        let selected = current.as_str().and_then(Language::lookup);
        let mut rows = vec![(Choice::new(language.word(Key::LugeAppLanguageMatchDevice), Value::Null),
            current.is_null(), Action::SetAppLanguage(None))];
        rows.extend(localize::supported_languages().map(|option| {
            (Choice::new(option.word(Key::LugeAppLanguageName), json!(option.tag())),
                selected == Some(option), Action::SetAppLanguage(Some(option)))
        }));
        if let Some(tag) = current.as_str().filter(|_| selected.is_none()) {
            rows.insert(1, (Choice::new(tag, current.clone()), true, Action::Close));
        }
        drop(state);
        self.pick(language.word(Key::LugeAppLanguage), rows);
    }

    pub(super) fn set_app_language(&self, choice: Option<Language>) {
        let chosen = choice.map_or(Value::Null, |v| json!(v.tag()));
        let mut state = self.state.borrow_mut();
        let Some((current, device)) = self.app_language_state(&state) else { return };
        if state.saving.contains(APP_LANGUAGE) || (!device && current == &chosen) {
            drop(state);
            self.draw();
            return;
        }
        let revision = state.bump(APP_LANGUAGE);
        state.saving.insert(APP_LANGUAGE.into());
        state.error.clear();
        drop(state);
        self.draw();
        self.spawn(move |e| async move {
            let retired = || !e.current(APP_LANGUAGE, revision);
            let result = async {
                let id = e.ui.client().device_id()?;
                let profile = api::scoped_change(e.who.fields(), &id, APP_LANGUAGE, api::Scope::Profile, Some(&chosen));
                e.submit_until(profile, &retired).await?;
                if device && !retired() {
                    let clear = api::scoped_change(e.who.fields(), &id, APP_LANGUAGE, api::Scope::Device, None);
                    e.submit_until(clear, &retired).await?;
                }
                Ok::<_, Error>(())
            }.await;
            if retired() { return }
            if result.is_err() {
                e.state.borrow_mut().error = e.ui.language().word(Key::LugeAppLanguageSaveFailed).into();
            }
            e.reread(APP_LANGUAGE, revision, false).await;
            if !retired() {
                e.state.borrow_mut().saving.remove(APP_LANGUAGE);
                e.ui.load_resolution(&e.who);
                e.redraw();
            }
        });
    }
}

impl Editor {
    fn poster_setting<'a>(&self, state: &'a State) -> Option<(&'a Value, bool)> {
        if self.who.temporary() || text(&self.who.fields()["profileId"]).is_empty() {
            return None;
        }
        let field = state.field(CARD_PRESENTATION)?;
        if !state.remote(CARD_PRESENTATION)
            || !list(&field["allowed_scopes"]).iter().any(|scope| scope == "profile_client") {
            return None;
        }
        let device = state.overridden(CARD_PRESENTATION);
        if device && !permits_device(field) { return None }
        Some((state.values.get(CARD_PRESENTATION)?, device))
    }

    pub(super) fn poster_row(&self, state: &State) -> Option<Row> {
        use crate::{runtime::account::profile, view::PosterSize};
        let (current, _) = self.poster_setting(state)?;
        let source = state.sources.get(CARD_PRESENTATION).map(String::as_str);
        let value = json!(profile::poster_size(current, source, self.who.fields()["profileIsChild"] == true));
        let lang = self.ui.language();
        let choices = [
            (PosterSize::Compact, Key::LugePosterCompact),(PosterSize::Standard, Key::LugePosterStandard),
            (PosterSize::Large, Key::LugePosterLarge),
        ].into_iter().map(|(size, key)| Choice::new(lang.word(key),json!(size))).collect();
        Some(Row::pills(CARD_PRESENTATION,lang.word(Key::LugePosterSize),choices,&value, |value| {
            Action::PosterSize(serde_json::from_value(value).unwrap_or_default())
        }))
    }

    pub(super) fn set_poster_size(&self, size: crate::view::PosterSize) {
        let mut state = self.state.borrow_mut();
        let Some((_, device)) = self.poster_setting(&state) else { return };
        if state.saving.contains(CARD_PRESENTATION) { return }
        let revision = state.bump(CARD_PRESENTATION);
        state.saving.insert(CARD_PRESENTATION.into());
        state.error.clear();
        drop(state);
        self.draw();
        self.spawn(move |e| async move {
            let retired = || !e.current(CARD_PRESENTATION,revision);
            let result = async {
                let id = e.ui.client().device_id()?;
                let value = json!({"poster_size":size,"caption":"title_metadata"});
                let profile = api::scoped_change(e.who.fields(),&id,CARD_PRESENTATION,api::Scope::Client,Some(&value));
                e.submit_until(profile,&retired).await?;
                if device && !retired() {
                    let clear = api::scoped_change(e.who.fields(),&id,CARD_PRESENTATION,api::Scope::Device,None);
                    e.submit_until(clear,&retired).await?;
                }
                Ok::<_,Error>(())
            }.await;
            if retired() { return }
            if let Err(error) = result {
                e.state.borrow_mut().error = error.text("This change could not be saved.");
            }
            e.reread(CARD_PRESENTATION,revision,false).await;
            if retired() { return }
            e.state.borrow_mut().saving.remove(CARD_PRESENTATION);
            e.redraw();
        });
    }
}
