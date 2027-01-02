//! Settings: the sections at the left, the rows of one at the right, and what lies over them: a list, a
//! question, a code to scan, a text. The look is Silo's on the Apple TV (`TVSettingsView.swift`), measured on the same
//! 1920x1080 grid, with its small print at 22 px, the least that stays sharp here. The rows are projected together, and optional features can be discovered on entry.
use crate::action::Action;
use crate::localize::{self, Key as Text, Language};
use crate::draw::*;
use crate::pages::{Did, Screen};
use crate::start::{squares, Tex};
use crate::view::{Button, Choice, Data, Kind, Over, Setting, Settings};
use crate::Key;
use plx_gfx::gfx;
use std::collections::HashMap;
use std::time::Instant;

// Only translate identifiers belonging to our controls. Keep the labels
// and values of library, profile and other data rows intact.
fn section_text(lang: Language, part: &crate::view::Section) -> (&str, &str) {
    let (label, blurb) = match part.id.as_str() {
        "general" => (Text::SettingsCategoryGeneral, Text::SettingsCategoryGeneralSubtitle),
        "appearance" => (Text::SettingsCategoryAppearance, Text::SettingsCategoryAppearanceSubtitle),
        "playback" | "advanced" => (Text::SettingsCategoryPlayback, Text::SettingsCategoryPlaybackSubtitle),
        "subtitles" => (Text::SettingsCategorySubtitles, Text::SettingsCategorySubtitlesSubtitle),
        "account" => (Text::SettingsCategoryAccountServer, Text::SettingsCategoryAccountServerSubtitle),
        "support" => (Text::SettingsCategorySupportAbout, Text::SettingsCategorySupportAboutSubtitle),
        _ => return (&part.label, &part.blurb),
    };
    (lang.caption(label, &part.label), lang.caption(blurb, &part.blurb))
}

fn heading_text<'a>(lang: Language, section: &str, title: &'a str) -> &'a str {
    let key = match (section, title) {
        ("general", "Startup") => Text::SettingsSectionStartup,
        ("general", "Languages") => Text::SettingsSectionLanguages,
        ("general", "Features") => Text::SettingsSectionFeatures,
        ("appearance", "Accessibility") => Text::WebSettingsAccessibilityTitle,
        ("appearance", "Home") => Text::NavHome,
        ("appearance", "Title Pages") => Text::SettingsSectionTitlePages,
        ("appearance", "Poster Badges") => Text::SettingsManifestUiCardOverlaysLabel,
        ("appearance", "Spoilers") => Text::SettingsSectionSpoilers,
        ("playback", "Video quality") => Text::SettingsPlaybackVideoQualitySection,
        ("playback", "Connection") => Text::SettingsSectionConnection,
        ("playback", "Audio & episodes") => Text::SettingsPlaybackAudioEpisodesSection,
        ("playback", "Picture & sound") => Text::LugePictureSound,
        ("advanced", "Audio") => Text::DetailAudio,
        ("advanced", "Details") => Text::DetailDetails,
        ("playback", "Reset") => Text::SettingsSectionReset,
        ("playback" | "advanced", "Video") => Text::SettingsSectionVideo,
        ("playback", "Audiobooks") => Text::SettingsSectionAudiobooks,
        ("subtitles", "Tracks") => Text::SettingsSectionTracks,
        ("subtitles", "While Watching") => Text::LugeWhileWatching,
        ("subtitles", "Appearance") => Text::SettingsCategoryAppearance,
        _ => return title,
    };
    lang.caption(key, title)
}

fn control_text(lang: Language, row: &Setting) -> &str {
    let key = match row.key.as_str() {
        "profile-launch" => Text::SettingsControlProfileSelection,
        "nav.show_audiobooks" => Text::SettingsGeneralAudiobooksTitle,
        "home-sections" => Text::SettingsHomeSectionsTitle,
        "ui.next_up_new_releases_first" => Text::SettingsManifestUiNextUpNewReleasesFirstLabel,
        "catalog.show_advisory_age" => Text::LugeBrowseShowAdvisoryAge,
        "ui.title_art" => Text::SettingsManifestUiTitleArtLabel,
        "ui.title_art.all" => Text::SettingsTitleArtApplyToAll,
        "catalog.hide_unwatched_episode_overviews" => Text::SettingsControlHideOverviews,
        "playback.preferred_quality" => Text::SettingsControlResolution,
        "playback.max_bitrate_kbps" => Text::SettingsControlBitrate,
        "playback.buffering_quality_mode" => Text::SettingsBufferingQualityTitle,
        "playback-connection-speed" => Text::SettingsConnectionSpeed,
        "playback.audio_language" => Text::SettingsControlAudioLanguage,
        "next-episode" => Text::SettingsPlaybackNextEpisode,
        "playback.next_up_prompt_seconds" => Text::SettingsNextUpTitle,
        "playback.intro_skip_mode" => Text::SettingsControlIntros,
        "playback.auto_skip_recap" => Text::SettingsManifestPlaybackAutoSkipRecapLabel,
        "playback.auto_skip_credits" => Text::SettingsControlCredits,
        "player.resume_rewind_seconds" => Text::SettingsResumeRewindTitle,
        "player.passout_threshold" => Text::SettingsStillWatchingTitle,
        "player.video_skip_back_seconds" => Text::SettingsControlSkipBack,
        "player.video_skip_forward_seconds" => Text::SettingsControlSkipForward,
        "player.audiobook_skip_back_seconds" => Text::SettingsControlSkipBack,
        "player.audiobook_skip_forward_seconds" => Text::SettingsControlSkipForward,
        "reset-playback" => Text::SettingsPlaybackResetForDevice,
        "playback-advanced-back" => Text::SettingsCategoryPlayback,
        "picture-output" => Text::LugePictureNow,
        "receiver-output" => Text::LugeSoundNow,
        "playback.subtitle_language" => Text::SettingsControlLanguage,
        "playback.subtitle_mode" => Text::SettingsControlBehavior,
        "playback.show_forced_subtitles" => Text::SettingsControlForced,
        "subtitles-after-skip-back" => Text::LugeAfterSkipBack,
        "subtitle-device-only" => Text::SettingsSubtitlesThisDeviceOnly,
        "subtitle-appearance-fontSize" => Text::SettingsSubtitlesFontSize,
        "subtitle-appearance-fontColor" => Text::SettingsSubtitlesFontColor,
        "subtitle-appearance-textOpacity" => Text::SettingsSubtitlesTextOpacity,
        "subtitle-appearance-backgroundStyle" => Text::SettingsSubtitlesBackground,
        "subtitle-appearance-backgroundColor" => Text::SettingsSubtitlesBackgroundColor,
        "subtitle-appearance-backgroundOpacity" => Text::SettingsSubtitlesBackgroundOpacity,
        "subtitle-appearance-textOutline" => Text::SettingsSubtitlesTextOutline,
        "subtitle-appearance-textOutlineColor" => Text::SettingsSubtitlesOutlineColor,
        "subtitle-appearance-position" => Text::SettingsSubtitlesPosition,
        "subtitle-appearance-reset" => Text::SettingsSubtitlesResetStyle,
        "subtitle-brightness-sdr" => Text::SettingsSubtitlesBrightnessSdr,
        "subtitle-brightness-hdr" => Text::SettingsSubtitlesBrightnessHdr,
        "subtitle-brightness-dolbyVision" => Text::SettingsSubtitlesBrightnessDolbyVision,
        "catalog.metadata_language" => Text::SettingsControlMetadataLanguage,
        "catalog.metadata_language_overrides" => Text::SettingsManifestCatalogMetadataLanguageOverridesLabel,
        "playback-advanced" => Text::LugePictureSound,
        _ => return &row.label,
    };
    lang.caption(key, &row.label)
}

const INK: Ink = rgb(244, 244, 247);
const DARK: Ink = rgb(6, 6, 8);
const RED: Ink = rgb(255, 69, 58);
const DEEP: Ink = rgb(210, 47, 63);
const GREEN: Ink = rgb(48, 209, 88);
/// The words beside the ones that matter.
const SOFT: Ink = faint(INK, 0.76);
const ICONS: [Icon; 6] = [Icon::General, Icon::Appearance, Icon::Playback, Icon::Subtitles, Icon::Servers, Icon::Support];
/// Playback's Advanced page comes after the six at the left.
const PLAYBACK: usize = 2;
const SUBTITLES: usize = 3;
/// The rail's stops: the account, the six, Sign Out.
const OUT: usize = 7;
/// Where the rows are seen.
const TOP: f32 = 140.0;
const FOOT: f32 = 956.0;
const LEFT: f32 = 632.0;
/// A row's height, and what it stands from the next.
const ROOM: f32 = 62.0;
const GAP: f32 = 8.0;
const HEADING: f32 = 61.0;
const INSET: f32 = 10.0;

#[derive(Clone, Copy, PartialEq, Debug)]
enum At { Rail(usize), /** A row, by its number in the section. */ Pane(usize) }
enum Part<'a> { Head(&'a str), Row(usize, &'a Setting), Note(&'a Setting, Vec<String>) }

/// Where the pointer is: the rail, a row, a choice or button of what lies over the page.
const RAIL: u8 = 0;
const ROW: u8 = 1;
const OVER: u8 = 2;

pub struct Page {
    data: Settings,
    focus: Vec<(At, Move)>,
    shade: Move,
    switches: HashMap<String, Move>,
    section: usize,
    at: At,
    slide: Move,
    range: usize,
    top: Option<Top>,
    /// The pointer chose the row: nothing moves under it.
    pointed: bool,
}

fn knob_x(on: bool) -> f32 { if on { 34.0 } else { 4.0 } }
// One spring sample drives both parts. Bound overshoot to the track's padding.
fn switch(x: f32, focused: bool, a: f32) -> (f32, Ink) {
    let x = x.clamp(knob_x(false), knob_x(true));
    let t = (x - knob_x(false)) / (knob_x(true) - knob_x(false));
    let off = if focused { [0.0, 0.0, 0.0, 0.26] } else { white(0.18 * a) };
    let on = faint(GREEN, a);
    (x.round(), std::array::from_fn(|i| off[i] * (1.0 - t) + on[i] * t))
}
fn stops(row: &Setting) -> bool { !row.dim && !matches!(row.kind, Kind::Static | Kind::Note) }
impl Page {
    pub fn new(data: Settings) -> Page {
        let top = data.over.as_ref().map(Top::new);
        Page { data, focus: vec![(At::Rail(1), Move::at(1.0))], shade: Move::at(0.0), switches: HashMap::new(),
            section: 0, at: At::Rail(1), slide: Move::at(0.0), range: 0, top, pointed: false }
    }
    fn rows(&self) -> impl DoubleEndedIterator<Item = &Setting> { self.data.sections[self.section].groups.iter().flat_map(|g| &g.rows) }
    fn row(&self) -> Option<&Setting> { match self.at { At::Pane(n) => self.rows().nth(n), At::Rail(_) => None } }
    fn next(&self, from: usize) -> Option<usize> { self.rows().enumerate().skip(from).find(|r| stops(r.1)).map(|r| r.0) }
    fn before(&self, to: usize) -> Option<usize> { self.rows().enumerate().take(to).filter(|r| stops(r.1)).last().map(|r| r.0) }
    fn docked(&self) -> bool { self.section == SUBTITLES && self.data.preview.is_some() }
    fn wide(&self) -> f32 { if self.docked() { 734.0 } else { 1080.0 } }
    /// Everything of the section with its place, before it slides, and where it all ends.
    fn parts(&self) -> (Vec<(f32, Part<'_>)>, f32) {
        let (mut out, mut y, mut n) = (vec![], TOP + INSET, 0);
        for (g, group) in self.data.sections[self.section].groups.iter().enumerate() {
            if g > 0 { y += if group.title.is_empty() { 24.0 } else { GAP } }
            if !group.title.is_empty() { out.push((y + 22.0, Part::Head(&group.title))); y += HEADING }
            for (r, row) in group.rows.iter().enumerate() {
                if r > 0 { y += GAP }
                if row.kind == Kind::Note {
                    let lines = wrap(&row.label, self.wide() - 48.0, face(22, 400), 12);
                    let h = lines.len() as f32 * 30.0;
                    out.push((y + 4.0, Part::Note(row, lines)));
                    y += 4.0 + h;
                } else { out.push((y, Part::Row(n, row))); y += ROOM }
                n += 1;
            }
        }
        (out, y)
    }
    /// The row with the focus stays clear of both edges, as far as there is something to slide.
    fn wanted(&self) -> f32 {
        let (parts, end) = self.parts();
        let most = (end + INSET - FOOT).max(0.0);
        if self.pointed { return self.slide.to.min(most) }
        let At::Pane(at) = self.at else { return self.slide.to.min(most) };
        let Some(y) = parts.iter().find_map(|(y, p)| matches!(p, Part::Row(n, _) if *n == at).then_some(*y)) else { return 0.0 };
        // Keep the following row in view even across a heading. Otherwise the top
        // of a destructive action can peek out just above the caption.
        let margin = INSET + ROOM + GAP + HEADING;
        self.slide.to.clamp(y + ROOM + margin - FOOT, y - TOP - margin).clamp(0.0, most).round()
    }
    fn go(&mut self, at: usize, now: Instant) -> Did {
        self.focus(At::Pane(at), now);
        if let Some(range) = self.row().and_then(|r| r.range) { self.range = range }
        self.slide.go(self.wanted(), 180, now);
        Did::Moved
    }
    fn focus(&mut self, at: At, now: Instant) {
        self.at = at;
        self.focus.retain(|(id, m)| *id == at || m.to != 0.0 || m.moving(now));
        if !self.focus.iter().any(|(id, _)| *id == at) {
            self.focus.push((at, Move::at(0.0)));
        }
        for (id, m) in &mut self.focus { m.go(if *id == at { 1.0 } else { 0.0 }, 120, now) }
    }
    fn lift(&self, at: At, now: Instant) -> f32 {
        self.focus.iter().find(|(id, _)| *id == at).map_or(0.0, |(_, m)| m.sample(now, self.at == at))
    }
    fn show(&mut self, section: usize, now: Instant) {
        if self.section == section { return }
        self.section = section;
        self.slide = Move::at(0.0);
        self.focus.retain(|(id, _)| matches!(id, At::Rail(_)));
        self.switches.clear();
        // Give the new pane its own reveal, starting from the displayed shade.
        // No previous section content is retained.
        let shade = if self.shade.moving(now) { self.shade.now(now) } else { 0.36 };
        self.shade = Move::at(shade);
        self.shade.go(0.0, 200, now);
    }
    fn rail(&mut self, to: usize, now: Instant) -> Did {
        self.focus(At::Rail(to), now);
        let entering = (1..OUT).contains(&to) && self.section != to - 1;
        if entering {
            self.show(to - 1, now);
            if self.data.sections[self.section].id == "appearance" {
                return Did::Call(Action::new("settingsAppearance"))
            }
        }
        Did::Moved
    }
    fn stop(&self) -> usize { if self.section >= ICONS.len() { PLAYBACK + 1 } else { self.section + 1 } }
}
impl Screen for Page {
    fn surface(&self) -> crate::perf::Surface { crate::perf::Surface::Settings }
    fn barred(&self) -> bool { false }
    fn key(&mut self, key: Key, now: Instant) -> Did {
        self.pointed &= key == Key::Ok;
        if let Some(top) = &mut self.top { return top.key(self.data.over.as_ref().unwrap(), key, now) }
        // OK is a discrete action here. Compress the focused platter immediately
        // and restore its lift without moving its label or pointer target.
        if key == Key::Ok && matches!(self.at, At::Pane(_) | At::Rail(0 | OUT)) {
            if let Some((_, lift)) = self.focus.iter_mut().find(|(id, _)| *id == self.at) {
                *lift = Move::at(0.0);
                lift.go(1.0, 120, now);
            }
        }
        match (self.at, key) {
            (_, Key::Back) if self.section >= ICONS.len() => self.lead("playback", now),
            (_, Key::Back) => Did::Nothing,
            (At::Rail(n), Key::Up) if n > 0 => self.rail(n - 1, now),
            (At::Rail(n), Key::Down) if n < OUT - usize::from(self.data.limited) => self.rail(n + 1, now),
            (At::Rail(0), Key::Ok) => Did::Call(Action::new("switchProfile")),
            (At::Rail(OUT), Key::Ok) if !self.data.limited => Did::Call(Action::new("settingsSignOut")),
            (At::Rail(_), Key::Right | Key::Ok) => match self.next(0) { Some(n) => self.go(n, now), None => Did::Nothing },
            (At::Pane(_), Key::Left) => { self.focus(At::Rail(self.stop()), now); Did::Moved }
            (At::Pane(n), Key::Up) => self.before(n).map_or(Did::Nothing, |n| self.go(n, now)),
            (At::Pane(n), Key::Down) => self.next(n + 1).map_or(Did::Nothing, |n| self.go(n, now)),
            (At::Pane(_), Key::Ok) => {
                let Some(row) = self.row() else { return Did::Nothing };
                if let Some(open) = &row.open { return Did::Open(open.clone()) }
                if let Some(leads) = row.leads.clone() { return self.lead(&leads, now) }
                Did::Call(Action::one("settingsOk", row.key.as_str()))
            }
            _ => Did::Nothing,
        }
    }
    /// The sections only answer a press: one passes over them on the way to the rows.
    fn point(&mut self, (part, n): Spot, press: bool, now: Instant) -> Did {
        if let Some(top) = &mut self.top { if part == OVER { top.on = n; return Did::Moved } return Did::Nothing }
        match part {
            RAIL if self.data.limited && n == OUT => return Did::Nothing,
            RAIL if press || n == 0 || n == OUT => { self.pointed = true; self.rail(n, now) }
            ROW if self.rows().nth(n).is_some_and(stops) => { self.pointed = true; self.go(n, now) }
            _ => Did::Nothing,
        }
    }
    fn moving(&self, now: Instant) -> bool { self.slide.moving(now) || self.shade.moving(now)
        || self.focus.iter().any(|(_, m)| m.moving(now))
        || self.switches.values().any(|m| m.moving(now))
        || self.top.as_ref().is_some_and(|t| t.slide.moving(now)) }
    fn renew_front(&mut self, data: Data, now: Instant) -> Did {
        let owner = self.surface();
        if crate::perf::ticket() == 0 {
            self.renew(data, now);
            return Did::Nothing;
        }
        let row = self.row().map(|r| r.key.clone());
        let over = self.data.over.as_ref().map(|o| title(o).to_owned());
        let at = self.top.as_ref().map(|t| t.on);
        self.renew(data, now);
        if self.row().map(|r| &r.key) != row.as_ref()
            || self.data.over.as_ref().map(title) != over.as_deref()
            || self.top.as_ref().map(|t| t.on) != at {
            crate::perf::target_replaced(owner);
        }
        Did::Nothing
    }
    fn renew(&mut self, data: Data, now: Instant) {
        let Data::Settings(data) = data else { return };
        let was = self.row().map(|r| r.key.clone());
        self.top = match (&data.over, self.top.take()) {
            (Some(new), Some(mut top)) if self.data.over.as_ref().is_some_and(|old| title(old) == title(new)) => { top.renew(new, now); Some(top) }
            (Some(new), _) => Some(Top::new(new)),
            (None, _) => None,
        };
        let section = self.section.min(data.sections.len() - 1);
        if section == self.section {
            let mut active = HashMap::new();
            for row in data.sections[section].groups.iter().flat_map(|g| &g.rows).filter(|r| r.kind == Kind::Toggle) {
                let Some(old) = self.rows().find(|r| r.kind == Kind::Toggle && r.key == row.key) else { continue };
                let mut knob = self.switches.get(&row.key).copied().unwrap_or_else(|| Move::at(knob_x(old.on)));
                if knob.to != knob_x(row.on) { knob.go_spring(knob_x(row.on), 220, 0.82, now) }
                if knob.moving(now) { active.insert(row.key.clone(), knob); }
            }
            self.switches = active;
        }
        self.data = *data;
        if self.data.limited && self.at == At::Rail(OUT) { self.rail(OUT - 1,now); }
        self.show(section, now);
        if let (At::Pane(n), Some(key)) = (self.at, was) {
            // Its row, or where that one went, the one above.
            let to = self.rows().position(|r| r.key == key && stops(r)).or(self.before(n)).or(self.next(0));
            match to { Some(n) => { self.go(n, now); } None => self.focus(At::Rail(self.stop()), now) }
        } else { self.slide.go(self.wanted(), 180, now) }
    }
    fn draw(&mut self, ui: &mut Ui) {
        let away = ui.away || self.top.is_some();
        let ground = ui.art.settings(ui.now);
        if ground.is_none_or(|p| p.shown < 1.0) { fill(0.0, 0.0, 1920.0, 1080.0, 0.0, DARK) }
        if let Some(p) = ground { picture(p, 0.0, 0.0, p.w, p.h, 0.0, p.shown) }
        self.draw_rail(ui, away);
        if !away && matches!(self.at, At::Pane(_)) { expect_cue() }
        self.draw_pane(ui, away);
        let shade = self.shade.decorative(ui.now);
        if shade > 0.0 { fill(600.0, 0.0, 1320.0, if ui.notice { FOOT } else { 1080.0 }, 0.0, faint(DARK, shade)) }
        if let (Some(top), Some(over)) = (&mut self.top, &self.data.over) {
            fill(0.0, 0.0, 1920.0, 1080.0, 0.0, [0.0, 0.0, 0.0, 0.88]);
            no_spots();
            foreground();
            top.draw(ui, over);
        }
    }
}
impl Page {
    /// Into Playback's Advanced page and out of it, onto the row that led there.
    fn lead(&mut self, to: &str, now: Instant) -> Did {
        let into = to == "advanced";
        self.show(if into { self.data.sections.len() - 1 } else { PLAYBACK }, now);
        let at = if into { None } else { self.rows().position(|r| r.leads.is_some()) };
        match at.or(self.next(0)) { Some(n) => self.go(n, now), None => self.rail(PLAYBACK + 1, now) }
    }
    fn draw_rail(&self, ui: &mut Ui, away: bool) {
        let now = ui.now;
        let on = |n| !away && self.at == At::Rail(n);
        let ground = |n: usize, y: f32, h: f32| {
            spot(88.0, y, 472.0, h, (RAIL, n));
            let lift = if away { 0.0 } else { self.lift(At::Rail(n), now) };
            if on(n) { platter(88.0, y, 472.0, h, 3.0, lift, if n == OUT { RED } else { INK }) }
            else if n > 0 && n < OUT && self.stop() == n { framed(88.0, y, 472.0, h, 14.0, 1.0, 0.14, 0.095) }
            if !on(n) && lift > 0.0 { fill(88.0, y, 472.0, h, 14.0, white(0.15 * lift)) }
            if on(n) && n != OUT { DARK } else { INK }
        };
        let lang = localize::active();
        put(&cut(lang.caption(Text::NavSettings, "Settings"), 437.0, face(48, 700)), 108.0, 58.0, face(48, 700), INK);
        let who = &self.data.who;
        let ink = ground(0, 132.0, 90.0);
        let url = who.image.as_deref().unwrap_or("");
        let got = ui.art.get(url, 62, 62, crate::pictures::Fit::Cover, ui.now);
        if got.is_none_or(|p| p.shown < 1.0) {
            fill(108.0, 146.0, 62.0, 62.0, 31.0, rgb(58, 58, 60));
            if url.is_empty() || ui.art.failed(url, 62, 62, crate::pictures::Fit::Cover) { centred(&who.initial, 139.0, 162.0, face(24, 700), white(1.0)) }
        }
        if let Some(p) = got { picture(p, 108.0, 146.0, 62.0, 62.0, 31.0, p.shown) }
        put(&cut(&who.name, 320.0, face(27, 600)), 186.0, 147.0, face(27, 600), ink);
        put(&cut(&who.under, 320.0, face(22, 400)), 186.0, 180.0, face(22, 400), faint(ink, 0.62));
        ui.icon(Icon::Next, 518.0, 165.0, 24, 24, faint(ink, 0.5));
        for (n, icon) in ICONS.into_iter().enumerate() {
            let (y, part) = (240.0 + 91.0 * n as f32, &self.data.sections[n]);
            let ink = ground(n + 1, y, 86.0);
            ui.icon(icon, 110.0, y + 29.0, 28, 28, ink);
            let (label, blurb) = section_text(lang, part);
            put(&cut(label, 385.0, face(24, 500)), 155.0, y + 13.0, face(24, 500), ink);
            put(&cut(blurb, 385.0, face(22, 400)), 155.0, y + 45.0, face(22, 400), faint(ink, 0.62));
        }
        if !self.data.limited {
        ground(OUT, 916.0, 62.0);
        let ink = if on(OUT) { white(1.0) } else { RED };
        ui.icon(Icon::Leave, 110.0, 933.0, 28, 28, ink);
        put(&cut(lang.caption(Text::SettingsAccountsSignOut, "Sign Out"), 385.0, face(24, 500)), 155.0, 932.0, face(24, 500), ink);
        }
        put(&cut(&self.data.version, 432.0, face(22, 400)), 108.0, 996.0, face(22, 400), faint(INK, 0.5));
    }
    fn draw_pane(&self, ui: &mut Ui, away: bool) {
        let section = &self.data.sections[self.section];
        framed(LEFT, 55.0, 62.0, 62.0, 16.0, 1.0, 0.12, 0.08);
        ui.icon(ICONS[self.stop() - 1], LEFT + 15.0, 70.0, 32, 32, INK);
        let lang = localize::active();
        let (heading, blurb) = section_text(lang, section);
        put(&cut(heading, self.wide() - 80.0, face(40, 700)), LEFT + 80.0, 46.0, face(40, 700), INK);
        put(&cut(blurb, self.wide() - 80.0, face(22, 400)), LEFT + 80.0, 97.0, face(22, 400), SOFT);
        // What has the focus stands out to the sides.
        clip(LEFT - 26.0, TOP, self.wide() + 52.0, FOOT - TOP);
        let by = self.slide.sample(ui.now, matches!(self.at, At::Pane(_))).round();
        // During a slide the clip follows the motion. At rest leave only complete
        // lines, controls and their pointer targets between the two fixed bars.
        let visible = |y: f32, h: f32| by != self.slide.to || (y >= TOP && y + h <= FOOT);
        for (y, part) in self.parts().0 {
            let y = y - by;
            if !(TOP - 700.0..FOOT + 30.0).contains(&y) { continue }
            match part {
                Part::Head(words) => if visible(y, HEADING - 22.0 + ROOM) {
                    let words = heading_text(lang, &section.id, words).to_uppercase();
                    let extra = words.chars().count() as f32;
                    spaced(&cut(&words, self.wide() - 48.0 - extra, face(22, 600)), LEFT + 24.0, y, face(22, 600), SOFT, 1.0)
                },
                Part::Note(row, lines) => for (n, line) in lines.iter().enumerate() {
                    let line_y = y + n as f32 * 30.0;
                    if visible(line_y, 30.0) { put(line, LEFT + 24.0, line_y + 1.0, face(22, 400), if row.danger { rgb(255, 138, 128) } else { SOFT }); }
                },
                Part::Row(n, row) => if y > TOP - ROOM && visible(y, ROOM) {
                    if stops(row) { spot(LEFT, y, self.wide(), ROOM, (ROW, n)) }
                    let lift = if away { 0.0 } else { self.lift(At::Pane(n), ui.now) };
                    let focused = !away && self.at == At::Pane(n);
                    if focused { cue(LEFT, y, self.wide(), ROOM, TOP, FOOT) }
                    self.draw_row(ui, row, y, focused, lift)
                },
            }
        }
        unclip();
        if self.docked() { self.draw_dock(ui) }
        // The notice temporarily replaces the caption in the same space.
        if ui.notice { return }
        // The words about the row with the focus, in the middle of their bar.
        let w = if self.docked() { 1182.0 } else { 1080.0 };
        framed(LEFT, 970.0, w, 76.0, 14.0, 1.0, 0.06, 0.035);
        let words = self.row().map(|r| match r.key.as_str() {
            "playback-advanced-back" => lang.caption(Text::LugeBackPlayback, &r.caption),
            _ => &r.caption,
        }).filter(|c| !c.is_empty()).unwrap_or(blurb);
        let lines = wrap(words, w - 48.0, face(22, 400), 2);
        let y = 1008.0 - 14.0 * lines.len() as f32;
        for (n, line) in lines.iter().enumerate() { put(line, LEFT + 24.0, y + 28.0 * n as f32, face(22, 400), SOFT); }
    }
    fn draw_row(&self, ui: &mut Ui, row: &Setting, y: f32, on: bool, lift: f32) {
        let lang = localize::active();
        let label = control_text(lang, row);
        let custom = lang.caption(Text::SettingsPlaybackCustomBadge, "Custom");
        let (w, a) = (self.wide(), if row.dim { 0.45 } else { 1.0 });
        if on { platter(LEFT, y, w, ROOM, 6.0, lift, INK) } else if row.kind == Kind::Static { framed(LEFT, y, w, ROOM, 14.0, 1.0, 0.065, 0.03) } else { framed(LEFT, y, w, ROOM, 14.0, 1.0, 0.068 * a, 0.045 * a) }
        if !on && lift > 0.0 { fill(LEFT, y, w, ROOM, 14.0, white(0.15 * lift)) }
        let ink = match (row.danger, on) { (true, true) => DEEP, (true, false) => RED, (false, true) => DARK, _ => INK };
        let mut end = LEFT + w - 24.0;
        match row.kind {
            Kind::Toggle => {
                end -= 64.0;
                let sample = self.switches.get(&row.key).map_or(knob_x(row.on), |m| m.decorative(ui.now));
                let (x, tint) = switch(sample, on, a);
                fill(end, y + 14.0, 64.0, 34.0, 17.0, tint);
                fill(end + x, y + 18.0, 26.0, 26.0, 13.0, white(a));
            }
            Kind::Pills => {
                let f = |n| face(22, if n == row.at { 600 } else { 500 });
                let pills = row.pills.iter().map(|p| lang.setting(&row.key, p));
                let wides: Vec<f32> = pills.clone().enumerate().map(|(n, p)| wide(p, f(n)).ceil() + 28.0).collect();
                let all = wides.iter().sum::<f32>() + 4.0 * (wides.len() as f32 - 1.0) + 8.0;
                end -= all;
                if on { fill(end, y + 9.0, all, 44.0, 11.0, [0.0, 0.0, 0.0, 0.11]) } else { outline(end, y + 9.0, all, 44.0, 11.0, 1.0, white(0.08), [0.0, 0.0, 0.0, 0.36]) }
                let mut x = end + 4.0;
                for (n, (pill, w)) in pills.zip(wides).enumerate() {
                    if n == row.at { fill(x, y + 13.0, w, 36.0, 8.0, if on { DARK } else { white(0.2) }) }
                    put(pill, x + 14.0, y + 17.0, f(n), match (n == row.at, on) { (true, _) => INK, (_, true) => faint(DARK, 0.72), _ => faint(INK, 0.68) });
                    x += w + 4.0;
                }
            }
            _ => {
                if row.kind == Kind::Value { ui.icon(Icon::Next, end - 18.0, y + 19.0, 24, 24, faint(ink, 0.5 * a)); end -= 28.0 }
                if !row.value.is_empty() {
                    // The name comes first; a long value gives way.
                    let value = lang.setting(&row.key, &row.value);
                    let words = cut(value, (w - 180.0 - wide(label, face(24, 500))).max(160.0), face(24, 400));
                    end -= wide(&words, face(24, 400)).ceil();
                    put(&words, end, y + 16.0, face(24, 400), faint(ink, 0.68 * a));
                }
            }
        }
        let badge = if row.custom { wide(custom, face(22, 500)).ceil() + 20.0 } else { 0.0 };
        let room = end - 24.0 - (LEFT + 24.0) - if row.custom { badge + 14.0 } else { 0.0 };
        let x = LEFT + 24.0 + put(&cut(label, room.max(0.0), face(24, 500)), LEFT + 24.0, y + 16.0, face(24, 500), faint(ink, a)).ceil();
        if row.custom {
            fill(x + 14.0, y + 15.0, badge, 32.0, 16.0, if on { faint(DARK, 0.12) } else { white(0.09) });
            put(custom, x + 24.0, y + 17.0, face(22, 500), faint(ink, 0.72));
        }
    }
    /// How subtitles will look, on a picture as bright as the range the last row was about.
    fn draw_dock(&self, ui: &mut Ui) {
        let Some(p) = &self.data.preview else { return };
        let Some(now) = p.ranges.get(self.range).or(p.ranges.first()) else { return };
        framed(1414.0, 176.0, 400.0, 282.0, 14.0, 1.0, 0.068, 0.045);
        let mut x = 1433.0;
        for one in &p.ranges {
            let on = one.name == now.name;
            let f = face(22, if on { 600 } else { 400 });
            let w = wide(&one.name, f).ceil() + 20.0;
            fill(x, 195.0, w, 32.0, 9.0, white(if on { 0.18 } else { 0.08 }));
            put(&one.name, x + 10.0, 198.0, f, if on { INK } else { white(0.62) });
            x += w + 6.0;
        }
        put(&now.percent, 1795.0 - wide(&now.percent, face(22, 600)).round(), 198.0, face(22, 600), white(0.62));
        let (x, y, h) = (1433.0, 241.0, 198.0);
        ui.icon(Icon::Dusk, x, y, 362, 198, white(1.0));
        let px = match p.size { ..=20 => 22, 21..=24 => 24, 25..=28 => 27, 29..=32 => 32, _ => 36 };
        let f = face(px, 400);
        let step = (px as f32 * 1.3).round();
        let sample = localize::active().caption(Text::SettingsSubtitlesPreview, "Subtitles will look like this");
        let lines = wrap(sample, 322.0, f, 3);
        let high = lines.len() as f32 * step + 4.0;
        let top = match p.place.as_str() { "top" => y + 12.0, "lower-third" => y + h - 44.0 - high, _ => y + h - 14.0 - high };
        if now.ground[3] > 0.0 {
            let w = if lines.len() > 1 { 338.0 } else { wide(&lines[0], f).ceil() + 16.0 };
            fill((x + 181.0 - w / 2.0).round(), top, w, high, 4.0, now.ground);
        }
        for (n, line) in lines.iter().enumerate() {
            let ty = top + 2.0 + n as f32 * step + ((step - 1.21 * px as f32) / 2.0).round();
            let at = |dx: f32, dy: f32, ink: Ink| centred(line, x + 181.0 + dx, ty + dy, f, ink);
            if p.shadow { for d in [1.0, 2.0, 3.0] { at(0.0, d, [0.0, 0.0, 0.0, 0.45]) } }
            if now.line[3] > 0.0 { for (dx, dy) in [(-1.0, -1.0), (0.0, -1.0), (1.0, -1.0), (-1.0, 0.0), (1.0, 0.0), (-1.0, 1.0), (0.0, 1.0), (1.0, 1.0)] { at(dx, dy, now.line) } }
            at(0.0, 0.0, now.ink);
        }
    }
}

fn title(over: &Over) -> &str { match over { Over::Pick { title, .. } | Over::Ask { title, .. } | Over::Code { title, .. } | Over::Thanks { title, .. } | Over::Read { title, .. } => title } }
fn answers(over: &Over) -> &[Button] { match over { Over::Pick { .. } => &[], Over::Ask { buttons, .. } | Over::Code { buttons, .. } | Over::Thanks { buttons, .. } | Over::Read { buttons, .. } => buttons } }

/// What lies over the page: which of its choices or buttons has the focus, and how far its text is moved up.
struct Top { on: usize, slide: Move, qr: Option<(Vec<String>, Tex)>, /** A long text in lines, each with its place. */ text: Vec<(f32, bool, String)>, tall: f32 }
fn reader_line(y: f32, top: f32, bottom: f32) -> bool {
    y >= top + 22.0 && y + 51.0 <= bottom
}

const STEP: f32 = 360.0;
impl Top {
    fn new(over: &Over) -> Top {
        let on = match over {
            Over::Pick { lines, .. } => lines.iter().position(|l| l.on).unwrap_or(0),
            Over::Code { at, .. } | Over::Thanks { at, .. } => *at,
            _ => 0,
        };
        let mut top = Top { on, slide: Move::at(0.0), qr: None, text: vec![], tall: 0.0 };
        top.slide = Move::at(top.wanted(over));
        top
    }
    fn renew(&mut self, over: &Over, now: Instant) {
        let count = match over { Over::Pick { lines, .. } => lines.len(), _ => answers(over).len() };
        self.on = self.on.min(count.saturating_sub(1));
        self.text.clear();
        if let Over::Pick { .. } = over { self.slide.go(self.wanted(over), 180, now) }
    }
    fn wanted(&self, over: &Over) -> f32 {
        let Over::Pick { lines, .. } = over else { return self.slide.to };
        let (list, high) = places(lines);
        let Some((y, line)) = list.get(self.on) else { return 0.0 };
        let room = high.min(MOST);
        self.slide.to.clamp((y + line.1 + 10.0 - room).min(*y), (y - 10.0).max(0.0)).clamp(0.0, high - room)
    }
    fn key(&mut self, over: &Over, key: Key, now: Instant) -> Did {
        let count = match over { Over::Pick { lines, .. } => lines.len(), _ => answers(over).len() };
        let reading = matches!(over, Over::Read { .. });
        let by: i32 = match (over, key) {
            (_, Key::Back) => return Did::Call(Action::new("settingsClose")),
            (_, Key::Ok) if count == 0 => return Did::Call(Action::new("settingsClose")),
            (_, Key::Ok) => return Did::Call(Action::one("settingsPick", self.on)),
            (_, Key::Up | Key::Down) if reading => {
                let to = (self.slide.to + if key == Key::Up { -STEP } else { STEP }).clamp(0.0, self.tall);
                if to == self.slide.to { return Did::Nothing }
                self.slide.go(to, 180, now);
                return Did::Scrolled;
            }
            (Over::Pick { .. } | Over::Code { .. }, Key::Up) => -1,
            (Over::Pick { .. } | Over::Code { .. }, Key::Down) => 1,
            (Over::Ask { .. } | Over::Thanks { .. } | Over::Read { .. }, Key::Left) => -1,
            (Over::Ask { .. } | Over::Thanks { .. } | Over::Read { .. }, Key::Right) => 1,
            _ => 0,
        };
        let to = self.on as i32 + by;
        if by == 0 || to < 0 || to as usize >= count { return Did::Nothing }
        self.on = to as usize;
        if !reading { self.slide.go(self.wanted(over), 180, now) }
        Did::Moved
    }
    fn draw(&mut self, ui: &mut Ui, over: &Over) {
        match over {
            Over::Pick { title, lines } => self.pick(ui, title, lines),
            Over::Ask { title, text, buttons } => {
                let lines = wrap(text, 686.0, face(24, 400), 8);
                let h = 240.0 + 34.0 * lines.len() as f32;
                let y = panel(580.0, 760.0, h);
                put(&cut(title, 686.0, face(40, 700)), 617.0, y + 37.0, face(40, 700), TEXT);
                for (n, line) in lines.iter().enumerate() { put(line, 617.0, y + 105.0 + 34.0 * n as f32, face(24, 400), SOFT); }
                self.buttons(buttons, 617.0, y + h - 91.0);
            }
            Over::Code { .. } => self.code(over),
            Over::Thanks { title, parts, note, text, buttons, .. } => {
                let y = panel(300.0, 1320.0, 816.0);
                put(title, 337.0, y + 37.0, face(40, 700), TEXT);
                spaced("SERVICES", 337.0, y + 119.0, face(22, 600), white(0.62), 2.0);
                let mut tops = [y + 154.0; 2];
                for (n, (name, words, more)) in parts.iter().enumerate() {
                    let (x, side) = (if n % 2 == 0 { 337.0 } else { 980.0 }, n % 2);
                    // A row begins under the taller of the two before it.
                    if side == 0 { let low = tops[0].max(tops[1]); tops = [low; 2] }
                    let mut at = tops[side];
                    put(name, x, at, face(24, 600), TEXT);
                    if name == "TMDB" { ui.icon(Icon::Tmdb, x + 96.0, at + 5.0, 139, 18, white(1.0)); }
                    at += 33.0;
                    for line in wrap(words, 603.0, face(22, 400), 4) { put(&line, x, at, face(22, 400), white(0.72)); at += 30.0 }
                    if !more.is_empty() { at += 4.0; for line in wrap(more, 603.0, face(22, 400), 4) { put(&line, x, at, face(22, 400), white(0.5)); at += 30.0 } }
                    tops[side] = at + 15.0;
                }
                put(note, 337.0, y + 517.0, face(22, 400), white(0.5));
                spaced("OPEN SOURCE", 337.0, y + 557.0, face(22, 600), white(0.62), 2.0);
                for (n, line) in wrap(text, 1246.0, face(22, 400), 3).iter().enumerate() { put(line, 337.0, y + 593.0 + 30.0 * n as f32, face(22, 400), white(0.72)); }
                self.buttons(buttons, 337.0, y + 725.0);
            }
            Over::Read { title, parts, buttons } => self.read(ui, title, parts, buttons),
        }
    }
    fn buttons(&self, buttons: &[Button], mut x: f32, y: f32) {
        for (n, b) in buttons.iter().enumerate() { let w = pill(b, x, y, n == self.on); spot(x, y, w, 54.0, (OVER, n)); x += w + 16.0 }
    }
    fn pick(&self, ui: &mut Ui, title: &str, lines: &[Choice]) {
        let (list, high) = places(lines);
        let room = high.min(MOST);
        let y = panel(580.0, 760.0, room + 178.0);
        let lang = localize::active();
        let close = lang.caption(Text::SettingsPickerBackToClose, "Back to close");
        let close_font = face(22, 500);
        let close_w = (wide(close, close_font) + 72.0).ceil().clamp(200.0, 340.0);
        let left = 1310.0 - close_w;
        put(&cut(title, left - 640.0, face(40, 700)), 610.0, y + 27.0, face(40, 700), INK);
        let choose = lang.caption(Text::SettingsPickerChooseOption, "Choose an option");
        let hint = if high <= room { choose.to_owned() }
            else if lang.tag() == "en" { format!("{choose}  ·  {} of {}", self.on + 1, lines.len()) }
            else { format!("{choose}  ·  {}/{}", self.on + 1, lines.len()) };
        put(&hint, 610.0, y + 79.0, face(22, 400), SOFT);
        fill(left, y + 32.0, close_w, 44.0, 22.0, white(0.06));
        ui.icon(Icon::Undo, left + 16.0, y + 43.0, 22, 22, SOFT);
        put(&cut(close, close_w - 62.0, close_font), left + 46.0, y + 41.0, close_font, SOFT);
        fill(610.0, y + 125.0, 700.0, 1.0, 0.0, white(0.08));
        let from = y + 148.0;
        expect_cue();
        clip(581.0, from - 18.0, 758.0, room + 36.0);
        for (n, ((top, (detail, h)), line)) in list.iter().zip(lines).enumerate() {
            let (y, on) = (from + top - self.slide.px(ui.now), n == self.on);
            if y > from + room + 20.0 || y + h < from - 20.0 { continue }
            if !self.slide.moving(ui.now) && (y < from || y + h > from + room) { continue }
            if on { cue(610.0, y, 700.0, *h, from - 18.0, from + room + 18.0) }
            spot(610.0, y, 700.0, *h, (OVER, n));
            if on { platter(610.0, y, 700.0, *h, 4.0, 1.0, INK) } else { framed(610.0, y, 700.0, *h, 14.0, 1.0, 0.068, 0.045) }
            let ink = if on { DARK } else { INK };
            let mut x = 634.0;
            if let Some(ground) = &line.swatch {
                let (ground, down) = (colour(ground), y + ((h - 28.0) / 2.0).round());
                if on {
                    fill(x, down, 28.0, 28.0, 14.0, rgb(146, 146, 148));
                    fill(x + 2.0, down + 2.0, 24.0, 24.0, 12.0, if ground[3] > 0.0 { ground } else { INK });
                } else { outline(x, down, 28.0, 28.0, 14.0, 2.0, white(0.35), ground) }
                x += 44.0;
            }
            let end = if line.on { ui.icon(Icon::Ticked, 1258.0, y + ((h - 28.0) / 2.0).round(), 28, 28, GREEN); 1234.0 } else { 1286.0 };
            let f = face(27, if line.on { 600 } else { 400 });
            put(&cut(&line.label, end - x, f), x, y + 15.0, f, ink);
            for (n, words) in detail.iter().enumerate() { put(words, x, y + 50.0 + 27.0 * n as f32, face(22, 400), faint(ink, 0.72)); }
        }
        unclip();
    }
    fn code(&mut self, over: &Over) {
        let Over::Code { title, text, note, address, wide: broad, qr, buttons, .. } = over else { return };
        let (room, side) = if *broad { (778.0, 560.0) } else { (620.0, 320.0) };
        let (text, note) = (wrap(text, 620.0, face(27, 400), 6), wrap(note, 620.0, face(27, 400), 8));
        let address = breaks(address, if *broad { room } else { 686.0 });
        let words = 50.0 + 16.0 + 36.0 * text.len() as f32
            + if note.is_empty() { 0.0 } else { 16.0 + 36.0 * note.len() as f32 }
            + if address.is_empty() { 0.0 } else { 16.0 + 29.0 * address.len() as f32 }
            + 94.0 * buttons.len() as f32;
        let h = if *broad { words.max(side) } else { words + 16.0 + side } + 74.0;
        let (x, w) = if *broad { (220.0, 1480.0) } else { (580.0, 760.0) };
        let y = panel(x, w, h);
        let left = x + 37.0 + 580.0 + 48.0;
        let write = |words: &str, y: f32, f: i32, ink: Ink| if *broad { put(words, left, y, f, ink); } else { centred(words, 960.0, y, f, ink) };
        let mut at = if *broad { y + ((h - words) / 2.0).round() } else { y + 37.0 };
        write(title, at, face(40, 700), TEXT);
        at += 66.0;
        for line in &text { write(line, at + 1.0, face(27, 400), white(0.7)); at += 36.0 }
        let (qx, qy) = if *broad { (x + 37.0, y + ((h - side) / 2.0).round()) } else { at += 16.0 + side; (800.0, at - side) };
        fill(qx, qy, side, side, 8.0, white(1.0));
        if !self.qr.as_ref().is_some_and(|q| q.0 == *qr) { self.qr = (!qr.is_empty()).then(|| (qr.clone(), squares(qr, side as usize))) }
        if let Some((_, tex)) = &self.qr { let in_ = ((side - tex.1) / 2.0).floor(); gfx::draw_tex(tex.0, qx + in_, qy + in_, tex.1, tex.1, 0.0, white(1.0).as_ptr()) }
        if !address.is_empty() { at += 16.0; for line in &address { write(line, at, face(24, 500), TEXT); at += 29.0 } }
        if !note.is_empty() { at += 16.0; for line in &note { write(line, at + 1.0, face(27, 400), white(0.7)); at += 36.0 } }
        for (n, b) in buttons.iter().enumerate() {
            at += 40.0;
            let w = broad_pill(b);
            let x = if *broad { left } else { (960.0 - w / 2.0).round() };
            spot(x, at, w, 54.0, (OVER, n));
            pill(b, x, at, n == self.on);
            at += 54.0;
        }
    }
    /// A text longer than its box: Up and Down move it.
    fn read(&mut self, ui: &mut Ui, title: &str, parts: &[(String, String, String)], buttons: &[Button]) {
        let log = !buttons.is_empty();
        let (x, w, h) = if log { (360.0, 1200.0, 907.0) } else { fill(0.0, 0.0, 1920.0, 1080.0, 0.0, [0.0, 0.0, 0.0, 0.6]); (365.0, 1190.0, 778.0) };
        let y = ((1080.0 - h) / 2.0_f32).floor();
        let (inner, room) = if log { (x + 55.0, 1090.0) } else { (x + 64.0, 1062.0) };
        let (first, last) = if log { (y + 117.0, y + h - 115.0) } else { (y, y + h) };
        if self.text.is_empty() {
            let mut at = if log { 0.0 } else { 119.0 };
            for (n, (name, words, _)) in parts.iter().enumerate() {
                if n > 0 { at += 28.0 }
                if !name.is_empty() { self.text.push((at, true, name.clone())); at += 43.0 }
                for line in words.trim_end().split('\n') {
                    for part in wrap(line, room, face(22, 400), usize::MAX) { self.text.push((at, false, part)); at += 33.0 }
                    if line.trim().is_empty() { at += 33.0 }
                }
            }
            self.tall = (at + if log { 0.0 } else { 51.0 } - (last - first)).max(0.0).ceil();
            if log { self.slide = Move::at(self.tall) } else { self.slide = Move::at(self.slide.to.min(self.tall)) }
        }
        let by = self.slide.px(ui.now);
        if log {
            panel(x, w, h);
            put(title, x + 37.0, y + 37.0, face(40, 700), TEXT);
            fill(x + 37.0, first - 18.0, w - 74.0, last - first + 36.0, 12.0, white(0.06));
        } else { outline(x, y, w, h, 20.0, 1.0, rgb(35, 36, 38), rgb(16, 17, 19)) }
        clip(x, first, w, last - first);
        if !log && by <= 24.0 { put(title, inner, y + 51.0 - by, face(32, 600), TEXT); }
        let from = self.text.partition_point(|l| l.0 - by < -40.0);
        for (at, head, words) in self.text[from..].iter().take_while(|l| l.0 - by < last - first) {
            if !log && !reader_line(first + at - by,first,last) { continue }
            put(words, inner, first + at - by, face(if *head { 24 } else { 22 }, if *head { 600 } else { 400 }), if *head { TEXT } else { faint(TEXT, 0.8) });
        }
        unclip();
        if !log && self.tall > 0.0 {
            let track = h - 48.0;
            let thumb = (track * h / (h + self.tall)).max(32.0);
            let start = y + 24.0 + (track - thumb) * (by / self.tall).clamp(0.0,1.0);
            fill(x + w - 24.0, start, 4.0, thumb, 2.0, white(0.35));
        }
        self.buttons(buttons, x + 37.0, y + h - 78.0);
    }
}
/// The room of a picker's list.
/// Room for the profile default and all five resolutions with two lines of explanation each.
const MOST: f32 = 64.0 + 5.0 * (10.0 + 120.0);
type Place = (f32, (Vec<String>, f32));
/// Each choice's place and height with its smaller lines, and the height of all.
fn places(lines: &[Choice]) -> (Vec<Place>, f32) {
    let mut y = 0.0;
    let list = lines.iter().map(|l| {
        let detail = if l.detail.is_empty() { vec![] } else { wrap(&l.detail, 580.0, face(22, 400), 3) };
        let h = if detail.is_empty() { 64.0 } else { 66.0 + 27.0 * detail.len() as f32 };
        let at = y;
        y += h + 10.0;
        (at, (detail, h))
    }).collect();
    (list, (y - 10.0).max(0.0))
}
/// "#rrggbb", or nothing.
fn colour(hex: &str) -> Ink {
    match hex.strip_prefix('#').filter(|h| h.len() == 6).and_then(|h| u32::from_str_radix(h, 16).ok()) { Some(v) => rgb((v >> 16) as u8, (v >> 8) as u8, v as u8), None => white(0.0) }
}
/// An address has no spaces to break at: after its hyphens, or where the line ends.
fn breaks(word: &str, room: f32) -> Vec<String> {
    let whole = wrap(word, room, face(24, 500), 4);
    if whole.iter().all(|l| !l.ends_with('…')) { return whole }
    let (mut lines, mut line) = (vec![], String::new());
    for c in word.chars() {
        line.push(c);
        if wide(&line, face(24, 500)) > room { line.pop(); lines.push(std::mem::replace(&mut line, c.to_string())) }
    }
    if !line.is_empty() { lines.push(line) }
    lines
}
fn panel(x: f32, w: f32, h: f32) -> f32 {
    let y = ((1080.0 - h) / 2.0).round();
    gfx::draw_shadow(x, y + 22.0, w, h, 30.0, 48.0, 22.0, 30.0, [0.0, 0.0, 0.0, 0.58].as_ptr());
    outline(x, y, w, h, 30.0, 1.0, rgb(54, 56, 60), rgb(21, 23, 28));
    y
}
/// What has the focus: light, a little wider than at rest, over its own shadow.
fn platter(x: f32, y: f32, w: f32, h: f32, more: f32, lift: f32, ink: Ink) {
    let more = (more * lift).round();
    let (x, y, w, h) = (x - more, y - 1.0, w + 2.0 * more, h + 2.0);
    gfx::draw_shadow(x, y + 9.0, w, h, 14.0, 22.0, 9.0, 14.0, [0.0, 0.0, 0.0, 0.55 * lift].as_ptr());
    fill(x, y, w, h, 14.0, ink);
}
fn broad_pill(b: &Button) -> f32 { wide(&b.label, face(24, 600)).ceil() + 56.0 }
/// A dialog's button.
fn pill(b: &Button, x: f32, y: f32, on: bool) -> f32 {
    let w = broad_pill(b);
    let ink = match (b.danger, on) { (true, false) => RED, (true, true) => white(1.0), (_, true) => DARK, _ => INK };
    if on { fill(x, y, w, 54.0, 27.0, if b.danger { RED } else { INK }) } else { framed(x, y, w, 54.0, 27.0, 1.0, 0.1, 0.07) }
    put(&b.label, x + 28.0, y + 12.0, face(24, 600), ink);
    w
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::{Account, Group, Section};
    fn row(key: &str, kind: Kind) -> Setting { Setting { key: key.into(), kind, label: key.into(), ..Default::default() } }
    fn lead(key: &str, to: &str) -> Setting { Setting { leads: Some(to.into()), ..row(key, Kind::Value) } }
    #[test]
    fn playback_status_and_caption_names_are_local_controls() {
        let lang = Language::resolve_for_test("de");
        for (key, label, name) in [
            ("picture-output", "Picture now", "Aktuelles Bild"),
            ("receiver-output", "Sound now", "Aktueller Ton"),
            ("playback.subtitle_language", "Language", "Sprache"),
            ("subtitle-appearance-fontSize", "Font Size", "Schriftgröße"),
        ] {
            let mut r = row(key, Kind::Value);
            r.label = label.into();
            assert_eq!(control_text(lang, &r), name);
            assert_eq!(control_text(Language::resolve_for_test("en"), &r), label);
            r.key = "other-control".into();
            assert_eq!(control_text(lang, &r), label);
        }
    }
    #[test]
    fn picture_and_sound_is_named_the_same_way_in_playback_and_its_entry() {
        let mut link = lead("playback-advanced", "advanced");
        link.label = "Picture & Sound".into();
        let de = Language::resolve_for_test("de");
        assert_eq!(control_text(de, &link), "Bild und Ton");
        assert_eq!(heading_text(de, "playback", "Picture & sound"), "Bild und Ton");
        assert_eq!(control_text(Language::resolve_for_test("en"), &link), "Picture & Sound");
        let ja = Language::resolve_for_test("ja");
        assert_eq!(heading_text(ja, "advanced", "Video"), "ビデオ");
        assert_eq!(heading_text(ja, "advanced", "Audio"), "音声");
        assert_eq!(heading_text(ja, "advanced", "Details"), "詳細");
        for lang in crate::localize::available_for_test() {
            if lang.tag() != "en" {
                assert_eq!(control_text(lang, &link), heading_text(lang, "playback", "Picture & sound"));
            }
        }
        link.key = "switch-account:44".into();
        assert_eq!(control_text(de, &link), "Picture & Sound");
        assert_eq!(heading_text(ja, "account", "Audio"), "Audio");
    }

    #[test]
    fn only_settings_controls_and_known_categories_are_localized() {
        let lang = Language::resolve_for_test("de");
        let s = data();
        let mut general = s.sections[0].clone();
        general.label = "General".into();
        general.blurb = "Startup and languages".into();
        assert_eq!(section_text(lang, &general), (lang.word(Text::SettingsCategoryGeneral), lang.word(Text::SettingsCategoryGeneralSubtitle)));
        assert_eq!(section_text(Language::resolve_for_test("en"), &general), ("General", "Startup and languages"));
        let legacy: Section = serde_json::from_str(r#"{"label":"General","blurb":"Startup and languages","groups":[]}"#).unwrap();
        assert_eq!(section_text(lang, &legacy), ("General", "Startup and languages"));
        assert_eq!(heading_text(lang, "account", "Home"), "Home");
        assert_eq!(heading_text(lang, "appearance", "Home"), lang.word(Text::NavHome));
        let mut r = row("playback.audio_language", Kind::Value);
        r.label = "Audio Language".into();
        r.value = "Deutsch (Haus)".into();
        assert_eq!(control_text(lang, &r), lang.word(Text::SettingsControlAudioLanguage));
        assert_eq!(r.value, "Deutsch (Haus)");
        r.key = "switch-account:44".into();
        assert_eq!(control_text(lang, &r), "Audio Language");
        for choice in crate::localize::available_for_test() {
            for section in &s.sections {
                assert!(!section_text(choice, section).0.is_empty());
            }
        }
    }

    fn data() -> Settings {
        let part = |id: &str, rows: Vec<Setting>| Section { id: id.into(), label: id.into(), blurb: String::new(), groups: vec![Group { title: String::new(), rows }] };
        Settings {
            limited:false, who: Account { name: "a".into(), under: String::new(), image: None, initial: "A".into() }, version: String::new(), preview: None, over: None,
            sections: vec![
                part("general", vec![row("g0", Kind::Static), row("g1", Kind::Value), Setting { dim: true, ..row("g2", Kind::Value) }, row("g3", Kind::Toggle)]), part("appearance", vec![row("a", Kind::Pills)]),
                part("playback", vec![row("p", Kind::Toggle), lead("more", "advanced")]), part("subtitles", vec![]), part("account", vec![]), part("support", vec![]),
                part("advanced", vec![lead("less", "playback"), row("x", Kind::Toggle)]),
            ],
        }
    }
    #[test]
    fn focus_reverses_without_resetting_and_section_input_is_live() {
        let (mut p, t) = (Page::new(data()), Instant::now());
        let at = |ms| t + std::time::Duration::from_millis(ms);
        assert_eq!(p.key(Key::Down, t), Did::Call(Action::new("settingsAppearance")));
        assert_eq!(p.section, 1);
        assert!(p.focus.iter().any(|(_, m)| m.moving(at(119))));
        assert!(!p.focus.iter().any(|(_, m)| m.moving(at(120))));
        let lift = p.lift(At::Rail(1), at(40));
        let shade = p.shade.now(at(40));
        assert!(lift > 0.0 && lift < 1.0 && shade > 0.0);
        assert_eq!(p.key(Key::Up, at(40)), Did::Moved);
        assert_eq!(p.lift(At::Rail(1), at(40)), lift);
        assert_eq!(p.shade.now(at(40)), shade);
        assert_eq!(p.lift(At::Rail(1), at(160)), 1.0);
        assert_eq!(p.section, 0);
        assert!(p.shade.now(at(200)) > 0.0);
        assert!(p.moving(at(239)));
        assert!(!p.moving(at(240)));
        assert_eq!(p.shade.now(at(240)), 0.0);
    }

    #[test]
    fn press_restores_the_same_platter_without_delaying_the_action() {
        let (mut p, t) = (Page::new(data()), Instant::now());
        p.key(Key::Right, t);
        let press = t + std::time::Duration::from_millis(150);
        assert_eq!(p.lift(p.at, press), 1.0);
        assert_eq!(p.key(Key::Ok, press), Did::Call(Action::one("settingsOk", "g1")));
        assert_eq!(p.at, At::Pane(1));
        assert_eq!(p.lift(p.at, press), 0.0);
        assert_eq!(p.lift(p.at, press + std::time::Duration::from_millis(120)), 1.0);
    }

    #[test]
    fn track_and_knob_share_progress_and_bound_overshoot() {
        assert_eq!(switch(3.0, true, 1.0), (4.0, [0.0, 0.0, 0.0, 0.26]));
        assert_eq!(switch(4.0, false, 0.45), (4.0, white(0.18 * 0.45)));
        assert_eq!(switch(35.0, false, 0.45), (34.0, faint(GREEN, 0.45)));
        let (x, ink) = switch(19.0, true, 1.0);
        assert_eq!(x, 19.0);
        assert_eq!(ink[1], GREEN[1] * 0.5);
        assert_eq!(ink[3], 0.63);
    }

    #[test]
    fn toggle_tracks_its_key_through_insertion_and_reversal() {
        let (mut p, t) = (Page::new(data()), Instant::now());
        let mut next = data();
        let rows = &mut next.sections[0].groups[0].rows;
        rows[3].on = true;
        rows.insert(0, row("new", Kind::Toggle));
        p.renew(Data::Settings(Box::new(next)), t);
        let mid = t + std::time::Duration::from_millis(55);
        let (x, tint) = switch(p.switches["g3"].now(mid), true, 1.0);
        assert!(x > 4.0 && x < 34.0 && x.fract() == 0.0);
        assert!(!p.switches.contains_key("new"));
        p.renew(Data::Settings(Box::new(data())), mid);
        assert_eq!(switch(p.switches["g3"].now(mid), true, 1.0), (x, tint));
        let settled = mid + std::time::Duration::from_secs(2);
        assert_eq!(p.switches["g3"].now(settled), 4.0);
        assert!(!p.moving(settled));
        p.key(Key::Down, settled);
        assert!(p.switches.is_empty());
    }

    #[test]
    fn long_sections_show_the_whole_focused_row_and_its_neighbours_on_whole_pixels() {
        let mut settings = data();
        settings.sections[PLAYBACK].groups = (0..10).map(|g| Group {
            title: format!("Group {g}"),
            rows: (0..3).map(|r| row(&format!("{g}-{r}"), Kind::Value)).collect(),
        }).collect();
        let (mut p, now) = (Page::new(settings), Instant::now());
        p.show(PLAYBACK, now);
        for at in (0..30).chain((0..30).rev()) {
            p.go(at, now);
            let by = p.slide.to;
            assert_eq!(by.fract(), 0.0);
            for (y, part) in p.parts().0 {
                if matches!(part, Part::Row(n, _) if n.abs_diff(at) <= 1) {
                    assert!(y - by >= TOP && y - by + ROOM <= FOOT, "row at {} with focus on {at}", y - by);
                }
            }
        }
        assert_eq!(p.slide.to, 0.0);
    }


    #[test]
    fn a_long_information_page_shows_complete_lines_when_scrolled() {
        let top = 151.0;
        let bottom = 929.0;
        assert!(!reader_line(149.0,top,bottom));
        assert!(!reader_line(152.0,top,bottom));
        assert!(reader_line(182.0,top,bottom));
        assert!(reader_line(871.0,top,bottom));
        assert!(!reader_line(903.0,top,bottom));
        assert!(!reader_line(924.0,top,bottom));
        // Even a single step overlaps enough to read a line clipped at either end.
        for n in 0..1800 {
            assert!((0..=4).any(|i| reader_line(top+119.0+n as f32-i as f32*STEP,top,bottom)));
        }
    }

    #[test]
    fn a_reader_scroll_changes_the_offset_without_moving_focus() {
        let now = Instant::now();
        let over = Over::Read { title: "Test".into(), parts: vec![], buttons: vec![] };
        let mut top = Top::new(&over);
        top.tall = 100.0;
        assert_eq!(top.key(&over, Key::Down, now), Did::Scrolled);
        assert_eq!(top.slide.to, 100.0);
        assert_eq!(top.key(&over, Key::Down, now), Did::Nothing);
        assert_eq!(top.key(&over, Key::Up, now), Did::Scrolled);
        assert_eq!(top.on, 0);
    }

    #[test]
    fn a_long_chooser_keeps_each_choice_whole_in_both_directions() {
        let lines = (0..24).map(|i| Choice {
            label: format!("Choice {i}"), detail: String::new(), swatch: None, on: i == 23,
        }).collect();
        let over = Over::Pick { title: "Language".into(), lines };
        let mut top = Top::new(&over);
        assert_eq!(top.on, 23);
        let now = Instant::now();
        for at in (0..23).rev().chain(1..24) {
            let key = if at < top.on { Key::Up } else { Key::Down };
            assert_eq!(top.key(&over, key, now), Did::Moved);
            assert_eq!(top.on, at);
            let y = at as f32 * 74.0 - top.slide.to;
            assert!(y >= 0.0 && y + 64.0 <= MOST && y.fract() == 0.0, "choice {at} at {y}");
        }
    }
    #[test]
    fn restricted_rail_removes_stale_sign_out_focus_and_pointer_target() {
        let (mut p, now) = (Page::new(data()), Instant::now());
        p.rail(OUT, now);
        let mut restricted = data();
        restricted.limited = true;
        p.renew(Data::Settings(Box::new(restricted)), now);
        assert_eq!(p.at, At::Rail(OUT - 1));
        assert_eq!(p.key(Key::Down, now), Did::Nothing);
        for press in [false,true] {
            assert_eq!(p.point((RAIL,OUT),press,now), Did::Nothing);
        }
        p.rail(0,now);
        assert_eq!(p.key(Key::Ok,now),Did::Call(Action::new("switchProfile")));
    }

    #[test]
    fn account_buttons_send_no_row_key() {
        let (mut p, now) = (Page::new(data()), Instant::now());
        p.rail(0, now);
        assert_eq!(p.key(Key::Ok, now), Did::Call(Action::new("switchProfile")));
        p.rail(OUT, now);
        assert_eq!(p.key(Key::Ok, now), Did::Call(Action::new("settingsSignOut")));
    }

    #[test]
    fn the_rail_shows_its_sections_and_only_ok_changes_a_value() {
        let (mut p, now) = (Page::new(data()), Instant::now());
        assert_eq!(p.key(Key::Right, now), Did::Moved);
        assert_eq!(p.at, At::Pane(1), "words take no focus");
        assert_eq!(p.key(Key::Right, now), Did::Nothing);
        assert_eq!(p.key(Key::Ok, now), Did::Call(Action::one("settingsOk", "g1")));
        assert_eq!(p.key(Key::Down, now), Did::Moved);
        assert_eq!(p.at, At::Pane(3), "nor does a row that can't be used");
        assert_eq!(p.key(Key::Down, now), Did::Nothing);
        p.key(Key::Left, now);
        assert_eq!(p.at, At::Rail(1));
        p.key(Key::Down, now);
        assert_eq!((p.section, p.at), (1, At::Rail(2)));
        assert_eq!(p.key(Key::Back, now), Did::Nothing);
    }
    #[test]
    fn advanced_goes_back_to_the_row_that_led_there() {
        let (mut p, now) = (Page::new(data()), Instant::now());
        p.key(Key::Down, now); p.key(Key::Down, now); p.key(Key::Right, now); p.key(Key::Down, now);
        assert_eq!(p.key(Key::Ok, now), Did::Moved);
        assert_eq!((p.section, p.at), (6, At::Pane(0)));
        assert_eq!(p.key(Key::Back, now), Did::Moved);
        assert_eq!((p.section, p.at), (2, At::Pane(1)));
    }
    #[test]
    fn a_row_that_goes_leaves_the_focus_above_it() {
        let (mut p, now) = (Page::new(data()), Instant::now());
        p.key(Key::Right, now); p.key(Key::Down, now);
        let mut news = data();
        news.sections[0].groups[0].rows.pop();
        p.renew(Data::Settings(Box::new(news)), now);
        assert_eq!(p.at, At::Pane(1));
    }
    #[test]
    fn a_question_starts_on_the_answer_that_changes_nothing() {
        let (mut p, now) = (Page::new(data()), Instant::now());
        p.key(Key::Right, now);
        let b = |label: &str, danger| Button { label: label.into(), danger };
        p.renew(Data::Settings(Box::new(Settings { over: Some(Over::Ask { title: "Reset?".into(), text: String::new(), buttons: vec![b("Cancel", false), b("Reset", true)] }), ..data() })), now);
        assert_eq!(p.key(Key::Ok, now), Did::Call(Action::one("settingsPick", 0)));
        assert_eq!(p.key(Key::Right, now), Did::Moved);
        assert_eq!(p.key(Key::Ok, now), Did::Call(Action::one("settingsPick", 1)));
        assert_eq!(p.key(Key::Back, now), Did::Call(Action::new("settingsClose")));
        p.renew(Data::Settings(Box::new(data())), now);
        assert_eq!(p.at, At::Pane(1));
    }
}
