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
}

impl Cards {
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
            let enabled = async {
                let rows = ui.effective(&who, &[settings::OVERLAY_KEY]).await.ok()?;
                if !current() { return None }
                let row = &rows[settings::OVERLAY_KEY];
                // A profile boolean is authoritative even when config is unavailable.
                // The helper's missing-config default is unsafe for an unknown reply.
                let config = if row["source"] == "profile" && row["value"].is_boolean() {
                    Value::Null
                } else {
                    let config = ui.client().get(&who, settings::OVERLAY_CONFIG).await.ok()?;
                    config["enabled"].as_bool()?;
                    config
                };
                settings::card_overlay_settings(&rows, &config)["enabled"].as_bool()
            }.await.unwrap_or(false);
            if !current() { return }
            cards.borrow_mut().badges.enabled = enabled;
            done(enabled);
        });
    }
}
