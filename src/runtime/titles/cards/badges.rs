//! Read only for a page with usable metadata, or an explicit Settings refresh.
//! Cards already belongs to one viewer. A visit can have several repaints.
use super::{Cards, Session, Value};
use crate::runtime::{prefs::settings, ui::Ui};
use std::rc::Rc;

#[derive(Default)]
pub(super) struct Badges {
    visit: Option<u64>,
    revision: u64,
    pub(super) enabled: bool,
    pub(super) wanted: bool,
    requested: bool,
    pub(super) document: Value,
    pub(super) custom: Value,
    pub(super) definitions: Value,
    pub(super) images: std::collections::HashMap<String, String>,
}

impl Cards {
    pub(crate) fn invalidate_badges(&mut self) {
        let revision = self.badges.revision + 1;
        self.badges = Badges { revision, visit: self.badges.visit, ..Badges::default() };
    }
    pub(crate) fn begin_badge_page(&mut self, visit: u64) {
        if self.badges.visit != Some(visit) {
            self.badges = Badges { visit: Some(visit), ..Badges::default() };
        }
    }
}

impl Ui {
    pub(crate) fn read_card_badges(&self, who: &Session, refresh: bool, done: impl FnOnce(bool) + 'static) {
        let Ok(cards) = self.cards(who) else { return };
        let (viewer, visit) = (self.viewer(), self.visit());
        let revision = {
            let mut cards = cards.borrow_mut();
            cards.begin_badge_page(visit);
            let state = &mut cards.badges;
            if !refresh && (!state.wanted || state.requested) { return }
            state.requested = true;
            state.enabled = false;
            state.revision += 1;
            state.revision
        };
        let (ui, who) = (self.clone(), who.clone());
        self.spawn(async move {
            let current = || ui.viewer() == viewer && ui.visit() == visit
                && ui.client().check(&who).is_ok()
                && ui.cards(&who).is_ok_and(|active| Rc::ptr_eq(&active, &cards))
                && cards.borrow().badges.revision == revision;
            if !current() { return }
            let prefs = ui.badge_preferences(&who, &current, false).await;
            if !current() { return }
            let enabled = if let Some((rows, config)) = prefs {
                let mut cards = cards.borrow_mut();
                let state = &mut cards.badges;
                let profile = |key: &str| {
                    let row = &rows[key];
                    (row["source"] == "profile" && row["value"].is_object()).then(|| row["value"].clone())
                };
                state.document = profile(settings::OVERLAYS)
                    .or_else(|| config["defaults"].is_object().then(|| config["defaults"].clone()))
                    .unwrap_or_else(settings::tv_badge_defaults);
                state.custom = profile(settings::CUSTOM).unwrap_or_default();
                state.definitions = config["custom_overlays"].clone();
                // Only use references listed by the signed-in server. Never follow
                // arbitrary image URLs from a profile or the configuration.
                state.images = config["images"].as_array().into_iter().flatten().take(256)
                    .filter_map(|image| {
                        let name = image["ref"].as_str()?;
                        let hash = name.strip_suffix(".webp")?;
                        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) { return None }
                        let url = super::server_image_url(&who, &format!("/api/v2/overlay-images/{name}"));
                        (!url.is_empty()).then(|| (name.to_owned(), url))
                    }).collect();
                state.enabled = settings::card_overlay_settings(&rows, &config)["enabled"] == true;
                state.enabled
            } else { false };
            done(enabled);
        });
    }
}

impl Ui {
    pub(crate) async fn badge_preferences(&self, who: &Session, current: &dyn Fn() -> bool,
        editing: bool) -> Option<(Value, Value)> {
        use settings::{OVERLAY_KEY, OVERLAYS, CUSTOM};
        let keys = [OVERLAY_KEY, OVERLAYS, CUSTOM];
        let mut count = keys.len();
        let rows = loop {
            if !current() { return None }
            match self.effective(who, &keys[..count]).await {
                Ok(rows) => break rows,
                Err(err) if count > 1 && matches!(err.status(), Some(400 | 404 | 422)) => count -= 1,
                Err(_) => return None,
            }
        };
        if !current() { return None }
        let row = &rows[OVERLAY_KEY];
        let explicit = (row["source"] == "profile").then(|| row["value"].as_bool()).flatten();
        if !editing && explicit == Some(false) { return Some((rows, Value::Null)) }
        let mut config = self.client().get(who, settings::OVERLAY_CONFIG).await.unwrap_or_default();
        // Silo wraps the administrator document as JSON text, unlike profile values.
        if let Some(raw) = config["defaults"].as_str() {
            if let Ok(doc) = serde_json::from_str::<Value>(raw) { config["defaults"] = doc; }
        }
        if explicit.is_none() && !config["enabled"].is_boolean() { return None }
        Some((rows, config))
    }
}
