use super::{text, Page, Value};
use crate::runtime::ui::theme::ThemeRequest;

impl Page {
    pub(super) fn offer_theme(&self, data: &Value, generation: u64) {
        let ui = self.ui();
        if ui.theme_generation() != generation || !ui.theme_music_available()
            || data["item"]["Id"] != self.id {
            return;
        }
        let kind = text(&data["item"]["Type"]);
        if !matches!((self.kind, kind), ("film", "Movie") | ("series", "Series")) {
            return;
        }
        let themes = &data["extras"]["themes"];
        let owner = text(&themes["ownerId"]);
        let theme = text(&themes["themes"][0]["id"]);
        if let Some(request) = ThemeRequest::new(ui, &self.who, &self.id, owner, theme) {
            ui.set_theme_music(Some(request));
        }
    }
}
