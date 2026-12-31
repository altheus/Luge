//! Build the whole menu against one Watch snapshot. An ordinal saved for
//! the server and an index sent to the player can be different numbers.
use super::{binding::Binding, list, playback::{self, audio}, text, Details, Page, Session, Title, Value};
use crate::runtime::prefs::{labels, settings, subtitles, tracks};
use crate::localize::Key as K;
use serde_json::json;
use std::rc::Rc;

enum Save {
    Audio(Option<(Value, i64)>),
    Subtitle(Option<Value>),
}

struct Pick {
    choices: Value,
    save: Option<Save>,
}

#[derive(Default)]
struct Menu {
    file: Option<String>,
    lines: Vec<Value>,
    picks: Vec<Option<Pick>>,
    search: Option<usize>,
    stored: Option<usize>,
    timing: Option<usize>,
    tools: Option<usize>,
}

impl Menu {
    fn section(&mut self, label: &str) {
        self.lines.push(json!({"label":label,"heading":true}));
        self.picks.push(None);
    }

    fn add(&mut self, label: &str, value: &str, on: bool, choices: Value, save: Option<Save>) -> &mut Value {
        self.lines.push(json!({"label":label,"value":value,"on":on,"round":true}));
        self.picks.push(Some(Pick { choices, save }));
        self.lines.last_mut().unwrap()
    }
}

// Watch can describe copies outside the viewer's visible navigation. Only
// the current profile's filtered library list can supply a display name.
fn source_library<'a>(file: &Value, visible: &'a [Value]) -> Option<&'a str> {
    let raw = &file["library_id"];
    let id = raw.as_u64().or_else(|| {
        let digits = raw.as_str()?.trim();
        if !digits.bytes().all(|b| b.is_ascii_digit()) { return None }
        digits.parse().ok()
    })?;
    if id == 0 { return None }
    let mut matching = visible.iter().filter(|row| row["id"].as_u64() == Some(id));
    let row = matching.next()?;
    if matching.next().is_some() || row["unnamed"] == true { return None }
    let name = row["name"].as_str()?.trim();
    // Keep ordinary right-to-left script and joining characters. A library
    // label must not change the direction of the adjacent version details.
    let unsafe_mark = |c: char| c.is_control() || matches!(c,
        '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    (!name.is_empty() && !name.chars().any(unsafe_mark)).then_some(name)
}

#[cfg(test)]
#[test]
fn library_names_require_a_valid_matching_id_and_an_actual_name() {
    let rows = json!([{"id":7,"name":"Library"},{"id":8,"name":"Library","unnamed":true}]);
    for raw in [json!(null), json!(""), json!(0), json!(-1), json!(7.5), json!("+7"), json!("7/8"), json!(8)] {
        assert_eq!(source_library(&json!({"library_id":raw,"library_name":"ignored"}), list(&rows)), None);
    }
    assert_eq!(source_library(&json!({"library_id":"7"}), list(&rows)), Some("Library"));
    let file = json!({"library_id":7});
    for mark in ['\u{061c}', '\u{200e}', '\u{200f}', '\u{202a}', '\u{202b}', '\u{202c}', '\u{202d}', '\u{202e}',
                 '\u{2066}', '\u{2067}', '\u{2068}', '\u{2069}', '\u{0007}', '\u{2028}', '\u{2029}'] {
        let rows = json!([{"id":7,"name":format!("Film{mark} 4K")}]);
        assert_eq!(source_library(&file, list(&rows)), None, "{mark:?}");
    }
    for name in ["أفلام 4K", "סרטים", "فیلم‌ها", "🎞️ Cinema"] {
        let rows = json!([{"id":7,"name":name}]);
        assert_eq!(source_library(&file, list(&rows)), Some(name));
    }
}

fn update(now: &Value, key: &str, value: Option<Value>) -> Value {
    let mut next = now.clone();
    if let Some(value) = value { next[key] = value; }
    else if let Some(map) = next.as_object_mut() { map.remove(key); }
    next
}

pub(super) fn file_id(file: &Value) -> Option<String> {
    match &file["file_id"] {
        Value::String(id) if !id.is_empty() => Some(id.clone()),
        Value::Number(id) => Some(id.to_string()),
        _ => None,
    }
}

impl Title {
    // A track number belongs to the copy visible in the menu, even on Auto.
    // Keep that identity on this level, outside the native choices object.
    pub(super) fn choices_for(&self, watch: Option<&Value>, cap: u32) -> Value {
        let mut choices = self.film.choices.clone();
        if let (Some(watch), Some(bound)) = (watch, self.track_file.as_ref()) {
            let file = playback::select_playback_version(watch, &choices, cap);
            if let Some(file) = file.filter(|f| file_id(f).as_ref() == Some(&bound.file)) {
                bound.apply(watch, file, &mut choices);
            } else if let Some(map) = choices.as_object_mut() {
                map.remove("audioIndex");
                map.remove("subtitleIndex");
            }
        }
        if let Some(watch) = watch { super::stored::retire_changed(watch, &mut choices, cap); }
        choices
    }
}

fn menu(page: &Page, watch: &Value, now: &Value, cap: u32, series: bool, state: Option<&str>) -> Menu {
    let lang = page.ui().language();
    let auto = lang.caption(K::OptionsAuto, "Auto");
    let active = playback::select_playback_version(watch, now, cap);
    let mut menu = Menu { file: active.and_then(file_id), ..Menu::default() };
    let editions = playback::playback_editions(watch, cap);
    let different = editions.first().is_some_and(|first| editions.iter()
        .any(|cut| text(&cut["label"]).to_lowercase() != text(&first["label"]).to_lowercase()));
    let cleared = update(now, "storedSubtitle", None);
    let unpin = update(&tracks::change_version(now, None), "pinsVersion", None);
    // Keep Auto reachable if a previously pinned file disappeared. The
    // fallback here identifies a menu section only, never a playback file.
    let section = active.or_else(|| playback::select_playback_version(watch, &unpin, cap));
    let cut = section.and_then(|file|
        editions.iter().find(|e| list(&e["fileIds"]).contains(&file["file_id"])));
    if different {
        menu.section(lang.caption(K::DetailEdition, "EDITION"));
        for edition in &editions {
            let best = edition.get("auto").map(labels::version_short_label).unwrap_or_default();
            let next = update(&unpin, "editionId", Some(edition["id"].clone()));
            menu.add(text(&edition["label"]), &best, cut.is_some_and(|c| c["id"] == edition["id"]), next, None);
        }
    }
    // A hidden edition heading does not make later discs startable.
    let files = if different {
        cut.map(|e| list(&e["versions"]).iter().collect::<Vec<_>>()).unwrap_or_default()
    } else {
        editions.iter().flat_map(|e| list(&e["versions"])).collect()
    };
    if files.len() > 1 || now["pinsVersion"] == true {
        let visible = page.ui().library(&page.who).ok().and_then(|library|
            library.viewer_libraries()?.ready()?.ok());
        menu.section(lang.caption(K::DetailVersion, "VERSION"));
        menu.add(auto, "Choose for this TV", now["fileId"].is_null(), unpin, None);
        for file in files {
            let rate = crate::silo::file_rate(file)
                .map(|kbps| format!("{:.1} Mbps", kbps / 1_000.0)).unwrap_or_default();
            let mut next = tracks::change_version(now, Some(&file["file_id"]));
            next["pinsVersion"] = true.into();
            let line = menu.add(&labels::version_short_label(file), &rate, file["file_id"] == now["fileId"], next, None);
            if let Some(name) = visible.as_ref().and_then(|rows| source_library(file, list(rows))) {
                line["under"] = name.into();
            }
        }
    }

    menu.section(lang.caption(K::OptionsTabAudio, "AUDIO"));
    let reset = if series { "Reset series audio" } else { "Reset movie audio" };
    let automatic = now["audioIndex"].is_null();
    menu.add(auto, if automatic { state.unwrap_or(reset) } else { reset },
        automatic && state.is_none(), update(now, "audioIndex", None), Some(Save::Audio(None)));
    let file = active.unwrap_or(&Value::Null);
    for (row, id, track) in super::binding::selectable_audio(file) {
        let selected = now["audioIndex"].as_f64() == Some(id as f64);
        let name = labels::audio_labels(track, row);
        let detail = text(&name["detail"]);
        let saved = selected && state.is_none();
        menu.add(text(&name["name"]), if selected { state.unwrap_or(detail) } else { detail }, saved,
            update(now, "audioIndex", Some(id.into())), (!saved).then(|| Save::Audio(Some((track.clone(), row as i64)))));
    }

    menu.section(lang.caption(K::OptionsTabSubtitles, "SUBTITLES"));
    let off = now["subtitleOff"] == true;
    let subtitle = |off: bool, id: Option<i64>| {
        let mut next = update(&cleared, "subtitleIndex", id.map(Value::from));
        next["subtitleOff"] = off.into();
        next
    };
    menu.add(auto, "Use subtitle settings", !off && now["subtitleIndex"].is_null() && now["storedSubtitle"].is_null(),
        subtitle(false, None), Some(Save::Subtitle(None)));
    menu.add(lang.caption(K::OptionsOff, "Off"), "", off, subtitle(true, None),
        Some(Save::Subtitle(Some(subtitles::catalog_choice(None, -1)))));
    let items = list(&file["subtitle_tracks"]);
    for (row, id) in tracks::combined_subtitle_indexes(items).into_iter().enumerate() {
        let track = &items[row];
        if tracks::catalog_subtitle_unplayable(track) { continue }
        let name = labels::subtitle_labels(track, row);
        menu.add(text(&name["name"]), &labels::subtitle_row_detail(track),
            !off && now["subtitleIndex"] == id, subtitle(false, Some(id)),
            Some(Save::Subtitle(Some(subtitles::catalog_choice(Some(track), id)))));
    }

    if page.can_find_subtitles(watch, menu.file.as_deref()) {
        menu.stored = Some(menu.lines.len());
        let selected = super::stored::summary(now);
        menu.lines.push(json!({"label":"Stored subtitles","more":true,"round":true,
            "on":selected.is_some(),"under":selected.unwrap_or_default()}));
        menu.picks.push(None);
        if now["storedSubtitle"].is_object() {
            menu.timing = Some(menu.lines.len());
            menu.lines.push(json!({"label":"Stored subtitle timing","more":true}));
            menu.picks.push(None);
        }
        menu.search = Some(menu.lines.len());
        menu.lines.push(json!({"label":lang.caption(K::SubtitleSearchFind, "Find subtitles"),"more":true}));
        menu.picks.push(None);
        menu.tools = Some(menu.lines.len());
        menu.lines.push(json!({"label":lang.caption(K::WebSubtitlesMenuToolsLabel, "Subtitle tools"),"more":true}));
        menu.picks.push(None);
    }

    menu.section(lang.caption(K::PlayerSleepTimerPickerTitle, "SLEEP TIMER"));
    let mut sleep = |choice: Option<Value>| {
        let label = settings::sleep_choice_label(choice.as_ref());
        let on = now.get("sleep") == choice.as_ref();
        let shown = if choice.is_none() { lang.caption(K::OptionsOff, &label) } else { &label };
        menu.add(shown, "", on, update(now, "sleep", choice), None);
    };
    sleep(None);
    for minutes in settings::SLEEP_MINUTES { sleep(Some(minutes.into())); }
    if !text(&watch["series_id"]).is_empty() { sleep(Some("end".into())); }
    menu
}

impl Details {
    // A recommendation can contain another copy of this movie. A new
    // preference supersedes the older file-specific override on Back.
    pub(crate) fn clear_audio_overrides(&self, who: &Session, key: &str) {
        let pages = self.pages.borrow();
        for level in pages.levels.values().chain(pages.recent.iter()) {
            let mut title = level.title.borrow_mut();
            if !title.owner.same_page_scope(who) { continue }
            let film = &title.film;
            if audio::key(&film.detail) != key { continue }
            if let Some(fields) = title.film.choices.as_object_mut() { fields.remove("audioIndex"); }
            if title.film.choices["subtitleIndex"].is_null() { title.track_file = None; }
        }
    }

    // Only the visible matching record may redraw. Never reopen a closed
    // panel or revive a Play ticket cancelled by navigation.
    pub(crate) fn audio_finished(&self, who: &Session, key: &str) {
        if self.ui.client().check(who).is_err() { return }
        let status = self.ui.watches().audio_status(who, key);
        if matches!(status, Some(audio::Status::Saving(_))) { return }
        let (kind, id) = self.ui.open();
        let kind = match kind.as_str() { "film" => "film", "series" => "series", _ => return };
        let Some(title) = self.record(kind, &id) else { return };
        {
            let record = title.borrow();
            if !record.owner.same_page_scope(who) || record.film.watch.is_none()
                || audio::key(&record.film.detail) != key { return }
        }
        let page = Page { owner: self.clone(), kind, id, who: who.clone(), visit: self.ui.visit(), title };
        page.draw();
        page.refresh_options();
        if status.is_some() { self.ui.notice(audio::FAILED); }
    }
}

impl Page {
    pub(super) fn options(&self) {
        let (watch, episode) = {
            let title = self.title.borrow();
            let Some(watch) = title.film.watch.as_ref() else { return };
            (Rc::new(watch.clone()), title.show.as_ref().and_then(|s| s.on.clone()))
        };
        self.owner.cancel_pending();
        if self.check_stored(&watch) { self.draw(); }
        self.options_for(watch, episode);
    }

    fn options_for(&self, watch: Rc<Value>, episode: Option<String>) {
        let cap = self.ui().resolution();
        let now = self.title.borrow().choices_for(Some(&watch), cap);
        let key = audio::key(&self.title.borrow().film.detail).to_owned();
        let status = self.ui().watches().audio_label(&self.who, &key);
        let series = episode.is_some() || self.title.borrow().film.detail["Type"] == "Episode";
        let Menu { file, lines, picks, search, stored, timing, tools } = menu(self, &watch, &now, cap, series, status);
        let page = self.clone();
        let words = if self.title.borrow().stored == super::stored::Status::Lost { super::stored::LOSS } else { "" };
        let caption = self.ui().language().caption(K::DetailPlaybackOptions, "Playback Options");
        let revision = self.ui().panel(json!({"title":"Playback Options","caption":caption,"text":words,"lines":lines}), move |i| {
            // Film redraws call again() and therefore advance the page ticket.
            // Retain the panel only for this exact title record and episode.
            if !page.same_title() || page.title.borrow().show.as_ref().and_then(|s| s.on.as_ref()) != episode.as_ref() {
                return;
            }
            if tools == Some(i) {
                if let Some(file) = &file { page.subtitle_tools(&watch, file); }
                return;
            }
            if timing == Some(i) {
                if let Some(file) = &file { page.timing(&watch, file, &now["storedSubtitle"]); }
                return;
            }
            if search == Some(i) || stored == Some(i) {
                if let Some(file) = &file { page.subtitle_menu(&watch, file, stored == Some(i)); }
                return;
            }
            let Some(Some(pick)) = picks.get(i) else { return };
            let matches_catalog = || {
                let title = page.title.borrow();
                let item = match &title.show {
                    Some(show) => episode.as_deref().and_then(|id| show.episode(id)),
                    None => Some(&title.film.detail),
                };
                title.film.detail["Id"] == page.id && item.is_some_and(|item|
                    audio::key(item) == key && audio::matches_watch(item, &watch))
            };
            match &pick.save {
                // Older Watch replies without either identity support only
                // a local manual track. Never manufacture a preference ID.
                Some(Save::Audio(Some(_))) if watch["content_id"].is_null() && watch["series_id"].is_null() => {}
                Some(Save::Audio(choice)) => {
                    if !matches_catalog() {
                        page.ui().notice(audio::FAILED);
                        return;
                    }
                    let (owner, who, id) = (page.owner.clone(), page.who.clone(), key.clone());
                    owner.clear_audio_overrides(&who, &id);
                    let done = page.ui().watches().write_audio(page.ui(), &who, &id, choice.clone());
                    page.ui().spawn(async move {
                        let _ = done.wait().await;
                        owner.audio_finished(&who, &id);
                    });
                }
                Some(Save::Subtitle(choice)) if matches_catalog() =>
                    page.owner.remember(&page.who, &key, choice.clone()),
                _ => {}
            }
            page.owner.cancel_start();
            {
                let mut title = page.title.borrow_mut();
                let choices = &pick.choices;
                if matches!(&pick.save, Some(Save::Subtitle(_)))
                    || title.film.choices.get("storedSubtitle") != choices.get("storedSubtitle") {
                    title.stored = super::stored::Status::None;
                }
                title.track_file = Binding::from_menu(&watch, file.as_deref(), choices);
                title.film.choices = choices.clone();
            }
            if page.kind == "film" { page.ui().again(); } else { page.draw(); }
            page.options_for(watch.clone(), episode.clone());
        }, None);
        self.title.borrow_mut().options_revision = Some(revision);
    }
}
