//! Page themes stay on the core thread. Only the authenticated controller
//! can exchange a catalogue reference for playable audio.
use super::{Session, Ui};
use std::rc::{Rc, Weak};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ThemeMode {
    Once,
    Loop,
}

/// No URL or authentication header belongs in a page action.
pub(crate) struct ThemeRequest {
    pub who: Session,
    pub owner: String,
    pub theme: String,
    item: String,
    viewer: u64,
    generation: u64,
    visit: u64,
}

impl ThemeRequest {
    pub fn new(ui: &Ui, who: &Session, item: &str, owner: &str, theme: &str) -> Option<Self> {
        if [item, owner, theme].iter().any(|id| id.trim().is_empty() || id.len() > 512
            || matches!(*id, "." | "..") || id.chars().any(char::is_control)) {
            return None;
        }
        let request = Self {
            who: who.clone(), item: item.into(), owner: owner.into(), theme: theme.into(),
            viewer: ui.viewer(), visit: ui.visit(), generation: ui.theme_generation(),
        };
        request.current(ui).then_some(request)
    }

    /// Check again after each wait, before audio starts and before looping.
    pub fn current(&self, ui: &Ui) -> bool {
        ui.0.theme_foreground.get() && self.viewer == ui.viewer() && self.visit == ui.visit()
            && self.generation == ui.theme_generation()
            && ui.0.room_player.borrow().upgrade().is_none_or(|play| play.idle_generation().is_some())
            && (ui.at("film", &self.item) || ui.at("series", &self.item))
            && ui.client().check(&self.who).is_ok()
            && ui.session().is_ok_and(|live| live.same_page_scope(&self.who))
    }
}

/// The runtime owns the controller. A missing controller means unavailable.
pub(crate) trait ThemeMusic {
    fn available(&self) -> bool;
    /// None cancels pending work and stops any active theme.
    fn set_theme_music(&self, request: Option<ThemeRequest>);
    fn wait_for_film(&self) {}
    fn shutdown(&self) {}
}

impl Ui {
    pub fn bind_theme_music(&self, controller: &Rc<dyn ThemeMusic>) {
        self.set_theme_music(None);
        self.0.theme.replace(Some(Rc::downgrade(controller)));
    }

    fn theme_controller(&self) -> Option<Rc<dyn ThemeMusic>> {
        self.0.theme.borrow().as_ref().and_then(Weak::upgrade)
    }

    pub fn theme_music_available(&self) -> bool {
        self.theme_controller().is_some_and(|controller| controller.available())
    }

    #[cfg(not(feature = "player"))]
    pub async fn theme_music_supported(&self, _who: &Session) -> bool { false }

    pub fn set_theme_foreground(&self, visible: bool) {
        self.0.theme_foreground.set(visible);
        if !visible { self.set_theme_music(None); }
    }

    pub fn theme_generation(&self) -> u64 { self.0.theme_generation.get() }

    pub fn stop_theme_before_film(&self) {
        self.set_theme_music(None);
        if let Some(controller) = self.theme_controller() {
            controller.wait_for_film();
        }
    }

    pub fn shutdown_theme(&self) {
        if let Some(controller) = self.0.theme.take().and_then(|theme| theme.upgrade()) {
            controller.shutdown();
        }
    }

    pub fn set_theme_music(&self, request: Option<ThemeRequest>) {
        if request.is_none() {
            self.0.theme_generation.set(self.theme_generation().wrapping_add(1));
        }
        let Some(controller) = self.theme_controller() else { return };
        if let Some(request) = &request {
            if !request.current(self) || !controller.available() { return }
        }
        controller.set_theme_music(request);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::client::fixture::{viewer, Fixture};
    use std::cell::Cell;

    #[test]
    fn revisiting_a_title_cannot_play_an_earlier_theme() {
        struct Music(Rc<Cell<bool>>);
        impl ThemeMusic for Music {
            fn available(&self) -> bool { true }
            fn set_theme_music(&self, request: Option<ThemeRequest>) {
                self.0.set(request.is_some());
            }
        }
        let f = Fixture::new(viewer());
        let ui = Ui::fixture(&f);
        let who = ui.session().unwrap();
        assert!(!ui.theme_music_available());
        let active = Rc::new(Cell::new(false));
        let music: Rc<dyn ThemeMusic> = Rc::new(Music(active.clone()));
        ui.bind_theme_music(&music);
        ui.begin_page("film", "a");
        let request = || ThemeRequest::new(&ui, &who, "a", "owner", "theme").unwrap();
        let stale = request();
        ui.set_theme_music(Some(request()));
        assert!(active.get());
        ui.begin_page("film", "a");
        assert!(!active.get());
        ui.set_theme_music(Some(stale));
        assert!(!active.get());
        ui.set_theme_music(Some(request()));
        ui.forget();
        assert!(!active.get());
        drop(music);
        assert!(!ui.theme_music_available());
    }
}
