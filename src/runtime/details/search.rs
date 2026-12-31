//! Search belongs to one visible original. Provider results never become
//! Watch ordinals. Start supplies the playable downloads in its v3 inventory.
use super::{list, options::file_id, playback, provider::{self, Results}, text, Page, Title, Value};
use crate::runtime::{account::profile::childs_app, prefs::{labels, language}};
use serde_json::json;
use std::rc::Rc;

#[derive(Clone)]
pub(super) struct Search {
    pub(super) page: Page,
    item: Rc<Value>,
    pub(super) file: String,
    version: String,
}

fn target(title: &Title) -> Option<&Value> {
    match &title.show {
        Some(show) => show.episode(show.on.as_deref()?),
        None => Some(&title.film.detail),
    }
}

impl Page {
    pub(super) fn can_find_subtitles(&self, watch: &Value, file: Option<&str>) -> bool {
        if self.who.temporary() || childs_app(self.who.fields()) { return false }
        let Some(file) = file else { return false };
        if !file.parse::<i64>().is_ok_and(|id| id > 0 && id.to_string() == file) { return false }
        target(&self.title.borrow()).is_some_and(|item| matches!(text(&item["Type"]), "Movie" | "Episode")
            && !text(&item["Id"]).is_empty() && item["Id"] == watch["content_id"])
    }

    pub(super) fn subtitle_menu(&self, visible: &Value, file: &str, stored: bool) {
        // A normal film option can redraw the same title before this press.
        // Take the current ticket only after checking the original shown.
        let mut page = self.clone();
        page.visit = self.ui().visit();
        let Some(search) = Search::new(page, visible, file) else {
            self.ui().close();
            self.ui().notice("This version changed. Reopen Playback Options.");
            return;
        };
        if stored { return search.stored(None) }
        if search.downloading() {
            search.message("Downloading", "A download for this version is already in progress.", Search::options);
            return;
        }
        let revision = search.message("Find subtitles", "Checking subtitle providers…", Search::options);
        self.ui().spawn(async move {
            if !search.pending(revision) { return }
            let answer = provider::available(search.page.ui().client(), &search.page.who).await;
            if !search.pending(revision) { return }
            match answer {
                Ok(true) => search.languages(),
                Ok(false) => { search.message("Find subtitles", "Subtitle search isn’t available on this server.", Search::options); }
                Err(_) => { search.message("Find subtitles", "Couldn’t check subtitle providers.", Search::options); }
            }
        });
    }
}

impl Search {
    pub(super) fn new(page: Page, visible: &Value, file: &str) -> Option<Self> {
        let title = page.title.borrow();
        let watch = title.film.watch.as_ref()?;
        if watch["readAt"] != visible["readAt"] || !page.can_find_subtitles(watch, Some(file)) { return None }
        let item = Rc::new(target(&title)?.clone());
        let cap = page.ui().resolution();
        let active = playback::select_playback_version(watch, &title.film.choices, cap)?;
        if file_id(active).as_deref() != Some(file) { return None }
        let version = labels::version_short_label(active);
        drop(title);
        Some(Self { page, item, file: file.into(), version })
    }

    fn current(&self) -> bool {
        if !self.page.current() { return false }
        let title = self.page.title.borrow();
        let Some(item) = target(&title) else { return false };
        let Some(watch) = &title.film.watch else { return false };
        item["Id"] == self.item["Id"] && item.get("LibraryId") == self.item.get("LibraryId")
            && watch["content_id"] == item["Id"] && item["Type"] == self.item["Type"]
            && playback::select_playback_version(watch, &title.film.choices, self.page.ui().resolution())
                .and_then(file_id).as_ref() == Some(&self.file)
    }

    pub(super) fn pending(&self, revision: u64) -> bool {
        if self.page.ui().current_panel() != revision { return false }
        if self.current() { return true }
        self.page.ui().close();
        false
    }

    // Keep the Options title so changing episodes retires the whole flow.
    // Every replacement gets its own revision, including the busy panels.
    pub(super) fn panel(&self, mut data: Value, act: impl Fn(&Self, Option<usize>) + 'static) -> u64 {
        data["title"] = "Playback Options".into();
        data["caption"] = self.page.ui().language()
            .caption(crate::localize::Key::DetailPlaybackOptions, "Playback Options").into();
        data["resetFocus"] = true.into();
        let search = self.clone();
        let run = Rc::new(move |row| {
            if search.current() { act(&search, row) } else { search.page.ui().close() }
        });
        let back = run.clone();
        self.page.ui().panel(data, move |row| run(Some(row)), Some(Rc::new(move || back(None))))
    }

    pub(super) fn message(&self, heading: &str, words: &str, back: fn(&Self)) -> u64 {
        let back_label = self.page.ui().language().caption(crate::localize::Key::CommonBack, "Back");
        self.panel(json!({"eyebrow":heading,"text":words,"lines":[{"label":back_label}]}),
            move |search, _| back(search))
    }

    pub(super) fn options(&self) { self.page.options(); }
    fn close(&self) { self.page.ui().close(); }

    fn languages(&self) {
        // Use the same shipped option set as Settings, including variants.
        let contract: Value = serde_json::from_str(include_str!("../../../settings-contract.json")).unwrap_or_default();
        let mut tags: Vec<_> = list(&contract["option_sets"]["playback_subtitle_languages"]["options"])
            .iter().map(|row| text(&row["value"]).to_owned()).collect();
        let title = self.page.title.borrow();
        let preferred = title.film.watch.as_ref()
            .and_then(|watch| self.page.owner.profile_subtitle_language(&self.page.who, watch))
            .map(|code| language::server_language_tag(&code)).filter(|tag| !tag.is_empty());
        drop(title);
        if let Some(tag) = preferred {
            tags.retain(|other| !other.eq_ignore_ascii_case(&tag));
            tags.insert(0, tag);
        }
        let lines: Vec<_> = tags.iter().map(|tag| json!({"label":language::language_name(tag),"more":true})).collect();
        self.panel(json!({"eyebrow":"Find subtitles","text":format!("Choose a language for {}.", self.version),
            "lines":lines}), move |search, row| {
            if let Some(tag) = row.and_then(|i| tags.get(i)) { search.query(tag.clone()); }
            else { search.options(); }
        });
    }

    fn query(&self, tag: String) {
        let revision = self.message("Find subtitles", "Searching for subtitles…", Self::languages);
        let search = self.clone();
        self.page.ui().spawn(async move {
            if !search.pending(revision) { return }
            let answer = provider::search(search.page.ui().client(), &search.page.who, &search.file, &[tag]).await;
            if !search.pending(revision) { return }
            match answer {
                Ok(results) => search.results(Rc::new(results), 0),
                Err(_) => { search.message("Search failed", "Couldn’t search for subtitles.", Self::languages); }
            }
        });
    }

    fn results(&self, results: Rc<Results>, at: usize) {
        let words = match (results.items.is_empty(), results.warnings) {
            (true, true) => "No matches returned. Some providers couldn’t finish the search.",
            (true, false) => "No matching subtitles found.",
            (false, true) => "Partial results. Some providers couldn’t finish the search.",
            (false, false) => "Choose a subtitle to review.",
        };
        if results.items.is_empty() {
            self.message("Find subtitles", words, Self::languages);
            return;
        }
        let lines: Vec<_> = results.items.iter().map(|hit|
            json!({"label":hit.label(),"under":hit.detail(),"more":true})).collect();
        self.panel(json!({"eyebrow":"Find subtitles","text":words,"lines":lines,"at":at}), move |search, row| {
            if let Some(i) = row { search.confirm(results.clone(), i); } else { search.languages(); }
        });
    }

    fn confirm(&self, results: Rc<Results>, at: usize) {
        let hit = &results.items[at];
        self.panel(json!({"eyebrow":"Download subtitles?","at":0,
            "text":format!("Save for everyone who can play this version on Silo? {}", self.version),
            "lines":[{"label":"Cancel"},{"label":"Download","under":format!("{} · {}", hit.detail(), hit.label())}]}),
            move |search, row| {
                if row == Some(1) { search.download(results.items[at].clone()); }
                else { search.results(results.clone(), at); }
            });
    }

    fn downloading(&self) -> bool {
        self.page.owner.pages.borrow().downloads.iter()
            .any(|(who, file)| who.same_page_scope(&self.page.who) && file == &self.file)
    }

    fn download(&self, hit: provider::Hit) {
        if self.downloading() { return }
        let revision = self.message("Downloading", "Back closes this panel. A sent request can still finish.", Self::close);
        let search = self.clone();
        self.page.ui().spawn(async move {
            if !search.pending(revision) { return }
            let page = &search.page;
            let cache = &page.owner.pages;
            cache.borrow_mut().downloads.push((page.who.clone(), search.file.clone()));
            let saved = provider::download(page.ui().client(), &page.who, &search.file, &hit).await;
            cache.borrow_mut().downloads.retain(|(who, file)|
                !who.same_page_scope(&page.who) || file != &search.file);
            if !search.pending(revision) { return }
            let Ok(id) = saved else {
                search.message("Download unconfirmed",
                    "Check Subtitles during playback before trying again.", Self::options);
                return;
            };
            search.refresh(id).await;
        });
    }

    async fn refresh(&self, id: String) {
        let page = &self.page;
        let revision = self.message("Subtitles saved", "Refreshing playback options…", Self::close);
        let previous = page.title.borrow().film.watch.as_ref().and_then(|watch| watch["readAt"].as_f64());
        let fresh = if let Some(previous) = previous {
            page.ui().watches().refresh_after_download(page.ui(), &page.who, &self.item, previous,
                || self.pending(revision)).await
        } else { None };
        if !self.pending(revision) { return }
        let Some(watch) = fresh else {
            self.message("Subtitles saved", "Couldn’t refresh. Reopen this title and check Subtitles during playback.", Self::close);
            return;
        };
        let cap = page.ui().resolution();
        let change = page.title.borrow().track_notice(&watch, cap);
        {
            let mut title = page.title.borrow_mut();
            if playback::select_playback_version(&watch, &title.film.choices, cap)
                .and_then(file_id).as_ref() == Some(&self.file) {
                title.film.choices = title.choices_for(Some(&watch), cap);
            }
        }
        page.preview(watch);
        if !self.current() {
            page.ui().close();
            page.ui().notice("Subtitles saved for the earlier version. Check Playback Options.");
            return;
        }
        let words = match change {
            Some(reason) => format!("{reason} Choose a stored track now or open Subtitles during playback."),
            None => "Choose a stored track now or open Subtitles during playback.".into(),
        };
        self.saved(id, &words);
    }
}
