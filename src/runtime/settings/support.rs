//! Diagnostics are local and opt-in. The issue form takes only a release
//! label and optional anonymous summary lines, never the diagnostic store.
use super::*;
use std::fmt::Write;

const PRIVACY: &str = "https://github.com/altheus/Luge#privacy-and-security";
const LOGGING: &str = "silo-webos-debug-logging";
const LOGS: &str = "silo-webos-debug-logs";
const SERVICES: [(&str, &str, &str); 6] = [
    ("TMDB", "Ratings and the titles and images shown in Requests.", "This product uses the TMDB API but is not endorsed or certified by TMDB."),
    ("IMDb", "Title ratings supplied by your server.", ""),
    ("Rotten Tomatoes", "Reviews and audience ratings supplied by your server.", ""),
    ("Common Sense Media & MDBList", "Age recommendations supplied by your server.", ""),
    ("OpenSubtitles, SubDL & Subsource", "Subtitle matches from your server.", ""),
    ("YouTube", "Trailer images and links to the YouTube app.", ""),
];

const LICENSES: [(&str, &str); 8] = [
    ("Luge for webOS", "Luge is free software under the GNU Affero General Public License and comes without warranty."),
    ("Silo Android and Silo Apple", "Copyright (C) 2026 Silo Media L.L.C. and contributors. Silo clients are distributed under the GNU Affero General Public License. Silo names and marks belong to their owners. TMDB logo from the Silo Apple credits, property of TMDB."),
    ("GNU Affero General Public License v3", include_str!("../../../notices/AGPL-3.0.txt")),
    ("Native player", "Płyń, modified for Luge. Copyright (c) 2026 Gleb Linnik and contributors. GPL-3.0-or-later. See LICENSING.md, LUGE-NOTICES.md, THIRD-PARTY-NOTICES.md and licenses/ in the package for the player, FFmpeg, libass and dovifelparse notices."),
    ("Luge native dependencies", "See licenses/Luge.txt in the package for additional Rust dependency notices."),
    ("Fonts", "Inter and Inter Bold including the launcher lettering. Copyright 2016 and 2020 The Inter Project Authors. Noto Kufi Arabic, Copyright 2019-2022 Google LLC. Noto Emoji, Copyright 2013-2026 Google LLC. Noto Sans Hebrew, Copyright 2024 The Noto Project Authors. See OFL-subtitle-fonts.txt for Arimo Bold and THIRD-PARTY-NOTICES.md for Noto subtitle faces."),
    ("SIL Open Font License 1.1", include_str!("../../../notices/OFL.txt")),
    ("Apache License 2.0", include_str!("../../../notices/Apache-2.0.txt")),
];

fn button(label: &str) -> Value { json!({"label":label,"danger":false}) }

fn form(value: &str) -> String {
    let mut out = String::new();
    for b in value.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.*".contains(&b) { out.push(char::from(b)); }
        else if b == b' ' { out.push('+'); }
        else { write!(out, "%{b:02X}").unwrap(); }
    }
    out
}

pub(super) fn report_url(release: &str, model: &str, lines: &[&str]) -> (String, bool) {
    let mut base = format!("https://github.com/altheus/Luge/issues/new?template=bug_report.yml&more=Luge+{}", form(release));
    if !model.is_empty() { base.push_str("&tv="); base.push_str(&form(model)); }
    let mut summary = lines.to_vec();
    while !summary.is_empty() {
        let link = format!("{base}&playback={}", form(&summary.join("\n")));
        if link.len() <= 2000 { return (link, true) }
        let index = summary.iter().position(|s| s.starts_with("Plan ") || s.starts_with("Event "))
            .unwrap_or(summary.len() - 1);
        summary.remove(index);
    }
    (base, false)
}

pub(super) fn retire_history(ui: &Ui) {
    let mut store = ui.saved().store.borrow_mut();
    store.remove(LOGGING);
    store.remove(LOGS);
}

impl Editor {
    pub(super) fn debug_allowed(&self, s: &State) -> bool {
        #[cfg(feature = "player")]
        { s.adult && s.primary && self.host.entry().unlocked() && self.ui.debug_owner(&self.who) }
        #[cfg(not(feature = "player"))]
        { let _ = s; false }
    }

    pub(super) fn support(&self, s: &State) -> Vec<Group> {
        let mut groups = vec![];
        if s.adult {
            groups.push(Group::new("Report a Problem", vec![
                Row::value("report-problem", "Report a Problem", "Show QR Code", Action::Report(true, 1))]));
            if self.debug_allowed(s) {
                use crate::localize::Key as K;
                let lang = self.ui.language();
                let enabled = self.ui.debug_active();
                let mut rows = vec![Row::toggle("diag-debug-logging", lang.caption(K::LugeDebugLabel, "Debug"), enabled, Action::Logging(!enabled))];
                if enabled {
                    rows.push(Row::value("diag-view-logs", lang.caption(K::LugeDebugTimings, "Playback timings"),
                        lang.caption(K::LugeDebugView, "View steps"), Action::Logs));
                    rows.push(Row::note(lang.caption(K::LugeDebugExpiry,
                        "On this TV for up to 24 hours. Leaving or closing Luge clears the readings.")));
                }
                groups.push(Group::new(lang.caption(K::LugeDebugGroup, "Local Debug Logs"), rows));
            }
        }
        groups.push(Group::new("About", vec![
            Row::fixed("App Version", version()),
            Row::value("acknowledgements", "Licences and credits", "", Action::Thanks(0)),
            Row::value("privacy-policy", "Privacy and security", "", Action::Privacy),
            Row::value("source-code", "Source code", "", Action::Source),
        ]));
        if s.adult {
            groups.push(performance::group(crate::perf::enabled(), crate::perf::has_data()));
        }
        groups
    }

    pub(super) fn logging(&self, enabled: bool) {
        if enabled {
            if !self.visible() || !self.debug_allowed(&self.state.borrow()) {
                self.ui.end_debug();
                return;
            }
            self.ui.start_debug(&self.who);
        } else {
            self.ui.end_debug();
        }
        self.draw();
    }

    pub(super) fn logs(&self) {
        if !self.visible() || !self.debug_allowed(&self.state.borrow()) {
            self.ui.end_debug();
            return;
        }
        let Some(snapshot) = self.ui.debug_snapshot() else { return };
        let mut words = String::new();
        for (label, value) in snapshot.report() {
            let _ = writeln!(words, "{label}  {value}");
        }
        let title = self.ui.language().caption(crate::localize::Key::LugeDebugTimings, "Playback timings");
        let mut sheet = Sheet::new(json!({"kind":"read","title":title,"parts":[["",words,""]],
            "buttons":[button("Close")]}), vec![Action::Close]);
        sheet.debug = true;
        self.over(sheet);
    }

    pub(super) fn privacy(&self) {
        self.over(Sheet::new(json!({"kind":"code","title":"Privacy and security",
            "text":"Scan to read about privacy and security in Luge.","note":"","address":PRIVACY,
            "wide":false,"qr":self.ui.qr(PRIVACY),"buttons":[button("Done")],"at":0}), vec![Action::Close]));
    }

    pub(super) fn report(&self, details: bool, at: usize) {
        if !self.state.borrow().adult { return }
        // This build has no vetted playback summary or model provider.
        let (url, kept) = report_url(version(), "", &[]);
        let mut buttons = vec![];
        let mut actions = vec![];
        let toggle = kept || !details;
        if toggle {
            buttons.push(button(if details { "Leave Out Playback Details" } else { "Include Playback Details" }));
            actions.push(Action::Report(!details, 0));
        }
        buttons.push(button("Done"));
        actions.push(Action::Close);
        let suffix = if kept { " and playback statistics without titles or server details. GitHub receives these when you open the form" } else { "" };
        self.over(Sheet::new(json!({"kind":"code","title":"Report a Problem","address":"","wide":url.len() > 600,
            "text":"Open the form on your phone. Check the Luge version and review the report.",
            "note":format!("The form includes {} {}{suffix}.", app(), version()),"qr":self.ui.qr(&url),
            "buttons":buttons,"at":if toggle { at } else { 0 }}), actions));
    }

    pub(super) fn signal_information(&self) {
        self.over(Sheet::new(json!({"kind":"read","title":"Signal Information","parts":[
            ["During playback","Open More and turn on Signal Information in the native video player. Turn it off there when you finish.",""],
            ["Video","Compare the file’s frame rate with the stream and the LG decoder. Unknown means there is no current reading.",""],
            ["Motion","OSD timing estimates the graphics layer rate. A 5:5 match allows five ticks per frame. It cannot confirm panel refresh or frame repeats.",""]],
            "buttons":[button("Done")]}), vec![Action::Close]));
    }

    pub(super) fn picture_output(&self) {
        use crate::runtime::picture;
        let saved = self.ui.video_settings(&self.who);
        self.over(Sheet::new(json!({"kind":"read","title":"Picture output","parts":[
            ["HDR",picture::hdr_help(saved),""],
            ["Dolby Vision",picture::dv_help(saved),""]],
            "buttons":[button("Done")]}), vec![Action::Close]));
    }

    pub(super) fn source(&self) {
        self.over(Sheet::new(json!({"kind":"read","title":"Source code","parts":[
            [app(),"https://github.com/altheus/Luge",""],
            ["Licences and credits","Luge is a Silo client for LG webOS TVs, built on Plyn.",""]],
            "buttons":[button("Done")]}), vec![Action::Close]));
    }

    pub(super) fn thanks(&self, at: usize) {
        self.over(Sheet::new(json!({"kind":"thanks","title":"Licences and credits","parts":SERVICES,
            "note":format!("These names and logos belong to their owners. {} is not affiliated with or endorsed by them.", app()),
            "text":format!("{} is free software under the GNU Affero General Public License.", app()),
            "buttons":[button("Done"),button("Open Source Licenses")],"at":at}), vec![Action::Close, Action::Licenses]));
    }

    pub(super) fn licenses(&self) {
        let mut sheet = Sheet::new(json!({"kind":"read","title":"Open Source Licenses",
            "parts":LICENSES.map(|(title, words)| [title, words, ""]),"buttons":[]}), vec![]);
        sheet.back = Action::Thanks(1);
        self.over(sheet);
    }
}
