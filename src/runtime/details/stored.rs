//! Stored rows are file-scoped, not Watch ordinals. Only an explicit pick
//! reaches the private start choices. Nothing here writes a preference.
use super::{binding::Binding, options::file_id, playback, provider::stored::{self as provider, Inventory, Track},
    search::Search, text, Details, Page, Session, Title, Value};
use crate::runtime::prefs::language;
use serde_json::json;

pub(super) fn choice(file: &str, track: &Track) -> Value {
    json!({"fileId":file,"id":track.id,"language":track.language,"hearingImpaired":track.hearing_impaired})
}

pub(super) fn summary(choices: &Value) -> Option<String> {
    let pick = choices.get("storedSubtitle")?;
    let name = language::language_display_name(text(&pick["language"]));
    let name = if name.is_empty() { "Unknown language" } else { &name };
    let flag = if pick["hearingImpaired"] == true { " · SDH" } else { "" };
    Some(format!("{name}{flag}"))
}

pub(super) const LOSS: &str = "Stored track unavailable. Captions are off.";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Status {
    None,
    Started(u64),
    Lost,
}

fn off(choices: &mut Value) {
    choices.as_object_mut().unwrap().remove("storedSubtitle");
    choices["subtitleOff"] = true.into();
}

// Watch reads validate every supplied content ID. A legacy reply without
// one still supports ordinary Play, but cannot verify a stored selection.
pub(super) fn retire_changed(watch: &Value, choices: &mut Value, cap: u32) -> bool {
    let Some(pick) = choices.get("storedSubtitle") else { return false };
    let file = playback::select_playback_version(watch, choices, cap).and_then(file_id);
    if !text(&watch["content_id"]).is_empty() && file.is_some()
        && file.as_deref() == pick["fileId"].as_str() { return false }
    off(choices);
    true
}

impl Title {
    // The preview and Play can join the same Watch. Only the exact automatic
    // stored-to-Off change may pass the existing visit and play-ticket guards.
    pub(super) fn retired_while_waiting(&self, pressed: &Value) -> bool {
        if self.stored != Status::Lost || !pressed["storedSubtitle"].is_object() { return false }
        let mut retired = pressed.clone();
        off(&mut retired);
        self.film.choices == retired
    }
}

impl Page {
    pub(super) fn check_stored(&self, watch: &Value) -> bool {
        let mut title = self.title.borrow_mut();
        if !retire_changed(watch, &mut title.film.choices, self.ui().resolution()) { return false }
        title.stored = Status::Lost;
        self.ui().notice(LOSS);
        true
    }

    pub(super) fn refresh_options(&self) {
        // Only replace the root menu. Search and download panels share its title.
        if self.title.borrow().options_revision == Some(self.ui().current_panel()) { self.options(); }
    }
}

impl Details {
    // The job result is a stored ID, never a playback-plan ordinal.
    pub(in crate::runtime) async fn caption_result(&self, who: &Session, file: &str, id: &str)
        -> crate::runtime::client::Result<Value> {
        use crate::runtime::client::Error;
        if who.temporary() || crate::runtime::account::profile::childs_app(who.fields()) { return Err(Error::Changed) }
        let inventory = provider::list(self.ui.client(), who, file).await?;
        let rows = inventory.rows(self.ui.client(), who, file)?;
        rows.iter().find(|r| r.id == id).map(|r| choice(file, r)).ok_or(Error::Changed)
    }

    // The caller verifies the active local run. A new pick (even the same
    // row), library, episode or title visit retires this page's handoff.
    pub(crate) fn stored_track_unavailable(&self, who: &Session, item: &Value, pick: &Value) -> bool {
        if who.temporary() || !pick.is_object() || self.ui.client().check(who).is_err() { return false }
        let (kind, id) = self.ui.open();
        let kind = match kind.as_str() { "film" => "film", "series" => "series", _ => return false };
        let Some(title) = self.record(kind, &id) else { return false };
        let page = Page { owner: self.clone(), kind, id, who: who.clone(), visit: self.ui.visit(), title };
        let Some((live, choices)) = page.target(text(&item["Id"])) else { return false };
        if live.get("LibraryId") != item.get("LibraryId") || live["Type"] != item["Type"]
            || live["SeriesId"] != item["SeriesId"] || choices["storedSubtitle"] != *pick { return false }
        {
            let mut title = page.title.borrow_mut();
            if !title.owner.same_page_scope(who) || title.stored != Status::Started(page.visit) { return false }
            let Some(watch) = &title.film.watch else { return false };
            if watch["content_id"] != item["Id"] || playback::select_playback_version(watch, &choices,
                self.ui.resolution()).and_then(file_id).as_deref() != pick["fileId"].as_str() { return false }
            off(&mut title.film.choices);
            title.stored = Status::Lost;
        }
        page.draw();
        page.refresh_options();
        true
    }
}

impl Search {
    // The receipt can move focus. It must never choose a track, even when
    // the same download was already present or the list is reordered.
    pub(super) fn saved(&self, id: String, words: &str) {
        self.panel(json!({"eyebrow":"Subtitles saved","text":words,
            "lines":[{"label":"Stored subtitles","more":true},{"label":"Back"}]}),
            move |menu, row| {
                if row == Some(0) { menu.stored(Some(id.clone())); }
                else { menu.options(); }
            });
    }

    pub(super) fn same_read(&self, stamp: f64) -> bool {
        let title = self.page.title.borrow();
        title.film.watch.as_ref().is_some_and(|watch| watch["readAt"].as_f64() == Some(stamp)
            && self.page.can_find_subtitles(watch, Some(&self.file)))
    }

    pub(super) fn stored(&self, focus: Option<String>) {
        let stamp = self.page.title.borrow().film.watch.as_ref().and_then(|watch| watch["readAt"].as_f64());
        let Some(stamp) = stamp else { self.page.ui().close(); return };
        let revision = self.message("Stored subtitles", "Loading subtitles…", Self::options);
        let menu = self.clone();
        self.page.ui().spawn(async move {
            let current = || {
                if !menu.pending(revision) { return false }
                if menu.same_read(stamp) { return true }
                menu.page.ui().close();
                false
            };
            if !current() { return }
            let answer = provider::list(menu.page.ui().client(), &menu.page.who, &menu.file).await;
            if !current() { return }
            match answer {
                Ok(inventory) => menu.show_stored(inventory, stamp, focus),
                Err(_) => {
                    menu.message("Stored subtitles", "Couldn’t load subtitles for this version.", Self::options);
                }
            }
        });
    }

    fn show_stored(&self, inventory: Inventory, stamp: f64, focus: Option<String>) {
        let page = &self.page;
        let Ok(rows) = inventory.rows(page.ui().client(), &page.who, &self.file) else {
            page.ui().close();
            return;
        };
        let active = page.title.borrow().film.choices.get("storedSubtitle").cloned();
        let selected = active.as_ref().and_then(|pick| rows.iter().position(|row| choice(&self.file, row) == *pick));
        let saved = focus.as_ref().and_then(|id| rows.iter().position(|row| row.id == *id));
        let mut lines: Vec<_> = rows.iter().enumerate().map(|(i, row)| json!({
            "label":row.label,"under":row.detail,"on":selected == Some(i),"round":true
        })).collect();
        let refresh = lines.len();
        lines.push(json!({"label":"Refresh"}));
        let (words, at) = if focus.is_some() && saved.is_none() {
            ("The downloaded track isn’t listed yet. Refresh to check again.", refresh)
        } else if active.is_some() && selected.is_none() {
            ("The selected track changed. Choose a track for this version.", saved.unwrap_or(refresh))
        } else if rows.is_empty() {
            ("No stored subtitles for this version.", refresh)
        } else {
            ("Choose a track for this version. Your subtitle settings won’t change.", saved.or(selected).unwrap_or(0))
        };
        self.panel(json!({"eyebrow":"Stored subtitles","text":words,"lines":lines,"at":at}),
            move |menu, row| {
                if !menu.same_read(stamp) { menu.page.ui().close(); return }
                match row {
                    None => menu.options(),
                    Some(i) if i == refresh => menu.stored(focus.clone()),
                    Some(i) => menu.select_stored(&inventory, i),
                }
            });
    }

    fn select_stored(&self, inventory: &Inventory, index: usize) {
        let page = &self.page;
        let Some(track) = inventory.rows(page.ui().client(), &page.who, &self.file).ok()
            .and_then(|rows| rows.get(index)) else {
            page.ui().close();
            return;
        };
        {
            let mut title = page.title.borrow_mut();
            let Some(watch) = title.film.watch.as_ref() else { return };
            let mut choices = title.choices_for(Some(watch), page.ui().resolution());
            choices.as_object_mut().unwrap().remove("subtitleIndex");
            choices["subtitleOff"] = false.into();
            choices["storedSubtitle"] = choice(&self.file, track);
            title.track_file = Binding::from_menu(watch, Some(&self.file), &choices);
            title.stored = Status::None;
            title.film.choices = choices;
        }
        page.draw();
        page.options();
    }
}
