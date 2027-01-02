use super::*;
use crate::runtime::{client::Request, library::segment, prefs::{language::server_language_tag, settings}};

impl Page {
    pub(super) fn offer_translation(&self, data: &Value) {
        let target = text(&data["pendingTranslationLanguage"]);
        if self.who.temporary() || data["item"]["Id"] != self.id || target.len() > 16
            || server_language_tag(target).is_empty() { return }
        let target = target.to_owned();
        let page = self.clone();
        self.ui().spawn(async move {
            if !page.current() { return }
            let Ok(info) = page.ui().client().get(&page.who, settings::METADATA_AI).await else { return };
            if !page.current() || !settings::metadata_ai_available(&info) { return }
            page.title.borrow_mut().translation = Some(target);
            if info["on_view"] == "auto" { page.translate(); }
        });
    }

    pub(super) fn translate(&self) {
        let Some(target) = self.title.borrow_mut().translation.take() else { return };
        let page = self.clone();
        self.ui().spawn(async move {
            if !page.current() { return }
            let path = format!("/catalog/items/{}/translate-description", segment(&page.id));
            let body = json!({"target_language":target});
            let request = Request::write("POST", path, Some(&body)).without_replay();
            let Ok(job) = page.ui().client().request(&page.who, request).await else { return };
            if !page.current() || job["content_id"] != page.id
                || server_language_tag(text(&job["target_language"])) != server_language_tag(&target)
                || !matches!(text(&job["status"]), "pending" | "running" | "completed") { return }

            // Job inspection is administrative. Re-read only this viewer's scoped
            // detail, never submit again or overwrite watch changes during the wait.
            let ui = page.ui();
            let Ok(caps) = ui.caps(&page.who) else { return };
            let scope = page.title.borrow().film.detail["LibraryId"].as_str().map(String::from);
            for delay in [1000, 2000, 4000, 8000, 15000, 30000] {
                if delay != 1000 || job["status"] != "completed" { ui.delay(delay).await; }
                if !page.current() { return }
                let logo_width = ui.library(&page.who).is_ok_and(|api| api.knows_logo_width());
                let Ok(data) = titles::get_title_details(ui.client(), &page.who, &caps,
                    &page.id, scope.as_deref(), titles::Place::Page { logo_width }).await else { return };
                if !page.current() || data["item"]["Id"] != page.id { return }
                if data["pendingTranslationLanguage"] == target { continue }
                if !data["pendingTranslationLanguage"].is_null() { return }
                let mut title = page.title.borrow_mut();
                if let Some(overview) = data["item"]["Overview"].as_str().filter(|s| !s.is_empty()) {
                    title.film.detail["Overview"] = overview.into();
                }
                if let Some(tagline) = data["extras"]["tagline"].as_str().filter(|s| !s.is_empty()) {
                    title.film.extras.get_or_insert_with(|| json!({}))["tagline"] = tagline.into();
                }
                drop(title);
                page.draw();
                return
            }
        });
    }
}
