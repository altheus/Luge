//! Construct only rows the native build can act on. Rows omitted by the
//! original visibility filter have no handlers in the input table.
use super::*;

pub(super) const LAUNCHES: [(Launch, &str, &str); 4] = [
    (Launch::Automatic, "Automatic", "Reopen the last profile on this TV, even if it has a PIN."),
    (Launch::EveryTime, "Every Time", "Choose a profile each time you open Silo."),
    (Launch::AfterHour, "After 1 Hour", "Choose a profile after an hour away."),
    (Launch::AfterTwelveHours, "After 12 Hours", "Choose a profile after 12 hours away."),
];

pub(super) fn launch(ui: &Ui) -> (Launch, &'static str, &'static str) {
    let saved = Launch::read(&ui.saved().store.borrow());
    LAUNCHES.into_iter().find(|row| row.0 == saved).unwrap_or(LAUNCHES[0])
}

const PASSTHROUGH: [(&str, &str, &str); 4] = [
    ("auto", "Automatic", "Dolby Digital, DD+, TrueHD, Atmos, DTS-HD and DTS:X, whenever your receiver supports them."),
    ("dts_truehd", "Always, All Formats", "Try TrueHD, Atmos, DTS-HD and DTS:X up to 7.1, even if the receiver reports less."),
    ("dts", "Always DTS-HD and DTS:X", "Try DTS-HD and DTS:X up to 7.1, even if the receiver reports less. Decode TrueHD."),
    ("off", "Decode on TV", "The TV handles Dolby Digital, DD+ and DTS. TrueHD and DTS-HD may lose channels, Atmos or DTS:X."),
];

fn passthrough_name(mode: &str) -> &'static str {
    PASSTHROUGH.iter().find(|row| row.0 == mode).unwrap_or(&PASSTHROUGH[0]).1
}

impl Editor {
    fn passthrough_label(&self) -> &'static str {
        self.ui.language().caption(crate::localize::Key::PlayerHudAudioPassthrough, "Passthrough")
    }

    pub(super) fn choose_passthrough(&self) {
        let mode = local::local_force_audio_passthrough(&self.ui.saved().store.borrow());
        self.pick(self.passthrough_label(), PASSTHROUGH.into_iter().map(|(value, label, words)|
            (Choice::new(self.ui.language().setting("force-audio-passthrough", label), value).detail(words),
             value == mode, Action::Local("force-audio-passthrough", json!(value)))).collect());
    }

    pub(super) fn choose_profile7(&self) {
        let always = local::profile7_always(&self.ui.saved().store.borrow());
        self.pick("Dolby Vision Profile 7", [(false, "Automatic", "Use both layers when the TV confirms support."),
            (true, "Always", "Try both layers of a full enhancement layer (FEL) film even if TV support is unconfirmed.")].into_iter().map(|(value, label, words)|
            (Choice::new(self.ui.language().setting("dolby-vision-profile7", label), value).detail(words),
             value == always, Action::Local("dolby-vision-profile7", json!(value)))).collect());
    }
}

impl State {
    pub(super) fn inherit_row(&self, key: &str, keys: &[&'static str], label: &str) -> Option<Row> {
        let keys: Vec<_> = keys.iter().copied().filter(|k| self.layered(k) && self.overridden(k)).collect();
        (!keys.is_empty()).then(|| Row::value(key, label, "", Action::Inherit(keys)))
    }

    pub(super) fn plain(&self, key: &'static str, label: &str) -> Option<Row> {
        let field = self.field(key)?;
        let value = &self.values[key];
        match text(&field["value_schema"]["type"]) {
            "object" => None,
            "boolean" => Some(Row::toggle(key, label, value == true, Action::Save(key, json!(value != true)))),
            _ => Some(Row::value(key, label, &self.describe(key, value),
                Action::Choose(key, field["label"].as_str().unwrap_or(label).into()))),
        }
    }

    fn toggle(&self, key: &'static str, label: &str) -> Row {
        let on = self.value(key) == true;
        Row::toggle(key, label, on, Action::Save(key, json!(!on)))
    }

    fn chosen(&self, key: &'static str, label: &str, format: fn(&Value) -> String) -> Option<Row> {
        self.has(key).then(|| Row::value(key, label, &format(&self.value(key)), Action::Choose(key, label.into())))
    }

    fn enums(&self, key: &'static str, label: &str) -> Vec<Row> {
        if !self.has(key) { return vec![] }
        let current = self.value(key);
        let mut rows = vec![Row::pills(key, label, self.choices(key, &current, false), &current, |v| Action::Save(key, v))];
        rows.extend(self.inherit_row(&format!("use-profile-{key}"), &[key], "Use Profile Setting"));
        rows
    }

    fn video_skip_group(&self, language: crate::localize::Language) -> Group {
        use crate::localize::Key;
        let [back, forward] = VIDEO_SKIPS;
        let words = match self.video_skips {
            Check::Failed => Some(Key::CommonTryAgain),
            Check::Running => Some(Key::CommonLoading),
            Check::Read => None,
        };
        if let Some(words) = words.filter(|_| self.has(back) && self.has(forward)) {
            // The rows keep their keys, so the focus stays through a retry.
            let rows = [(back, "Skip Back"), (forward, "Skip Forward")].into_iter()
                .map(|(key, label)| Row::value(key, label, language.word(words), Action::RetrySkips)).collect();
            return Group::new("Video", rows)
        }
        self.skips("Video", back, forward, "A newer Silo server is needed to change video skips.")
    }

    fn skips(&self, title: &str, back: &'static str, forward: &'static str, missing: &str) -> Group {
        if !self.has(back) || !self.has(forward) { return Group::new(title, vec![Row::note(missing)]) }
        let rows = [(back, "Skip Back"), (forward, "Skip Forward")].into_iter().map(|(key, label)| {
            let value = self.value(key);
            let seconds = value.as_f64().map(|v| v.to_string()).unwrap_or_else(|| value.to_string());
            Row::value(key, label, &format!("{seconds} seconds"), Action::Choose(key, format!("{title} {label}")))
        }).collect();
        Group::new(title, rows)
    }
}

impl Editor {
    /// An adult, as checked on this visit, who may use Watch Together.
    pub(super) fn may_switch_rooms(&self, s: &State) -> bool { s.adult && crate::runtime::rooms::eligible(&self.who) }

    fn watch_together_row(&self, s: &State) -> Option<Row> {
        use crate::localize::Key;
        self.may_switch_rooms(s).then(|| {
            let language = self.ui.language();
            let label = language.word(Key::WatchPartyPickerWatchTogether);
            // The switch covers every profile on this TV.
            let named = format!("{label} · {}", language.word(Key::SettingsSubtitlesThisDeviceOnly));
            let on = crate::runtime::rooms::enabled(&self.ui.saved().store.borrow());
            let turn = Action::Local("watch-together", json!(!on));
            let turn = if !on { turn } else {
                Action::Confirm(label, language.word(Key::LugeRoomsSetting), language.word(Key::DetailActionOff), Box::new(turn))
            };
            Row::toggle("watch-together", &named, on, turn)
        })
    }

    pub(super) fn general(&self, s: &State) -> Vec<Group> {
        let mut languages: Vec<_> = self.app_language_row(s).into_iter().collect();
        languages.extend(s.metadata_rows());
        let mut groups = vec![
            Group::new("Startup", vec![Row::value("profile-launch", "Profile Selection", launch(&self.ui).1, Action::LaunchPicker)]),
            Group::new("Languages", languages),
            Group::new("Features", s.plain(BOOKS, "Audiobooks").into_iter().chain(self.watch_together_row(s)).collect()),
        ];
        groups.extend(self.held_group(s));
        groups
    }

    pub(super) fn launch_picker(&self) {
        let current = launch(&self.ui).0;
        self.pick("Profile Selection", LAUNCHES.into_iter().map(|(mode, label, detail)| {
            (Choice::new(self.ui.language().setting("profile-launch", label), Value::Null).detail(detail), current == mode, Action::SetLaunch(mode))
        }).collect());
    }

    pub(super) fn appearance(&self, s: &State) -> Vec<Group> {
        let reduced = local::motion_reduced(&self.ui.saved().store.borrow());
        let mut home = vec![Row::plain(json!({"key":"home-sections","kind":"value",
            "label":"Home Sections","open":["arrange",""]}))];
        if !self.who.temporary() && !text(&self.who.fields()["profileId"]).is_empty() {
            for (key, label) in HOME_ROWS.into_iter().zip(["Next Up on Home", "Show new episodes first", "Hide watched items on Home"]) {
                let Some(field) = s.field(key) else { continue };
                if s.remote(key) && list(&field["allowed_scopes"]).iter().any(|scope| scope=="profile")
                    && (if key == HOME_ROWS[0] { matches!(s.values[key].as_str(), Some("combined" | "separate")) }
                        else { s.values[key].is_boolean() }) {
                    home.extend(s.plain(key, label));
                }
            }
        }
        if s.not_interested_available == Some(true) {
            let label = self.ui.language().word(crate::localize::Key::LugeBrowseNotInterestedTitle);
            home.push(Row::plain(json!({"key":"not-interested","kind":"value","label":label,
                "open":["grid","not-interested"]})));
        }
        let mut titles = vec![];
        if !self.who.temporary() && !text(&self.who.fields()["profileId"]).is_empty() && s.field(AGE).is_some_and(|field| field["value_schema"]["type"] == "boolean" && s.remote(AGE) && list(&field["allowed_scopes"]).iter().any(|scope| scope == "profile")) {
            titles.extend(s.plain(AGE, "Show Advisory Age"));
        }
        if s.has(ART) {
            let show = s.values[ART] != false;
            let all = s.sources.get(ART).is_some_and(|s| s == "profile");
            titles.push(Row::toggle(ART, "Show title art", show, Action::TitleArt(!show, all, all)));
            titles.push(Row::toggle("ui.title_art.all", "Apply to all devices", all, Action::TitleArt(show, !all, all)));
        }
        titles.extend(self.theme_rows(s));
        let spoilers = [(IMAGES, "Hide unwatched episode images"), (DESCRIPTIONS, "Hide unwatched episode descriptions")]
            .into_iter().filter(|(k,_)| s.has(k)).map(|(key, label)| {
                Row::toggle(key, label, s.values[key] == true, Action::Spoiler(key))
            }).collect();
        vec![
            Group::new("Home", home),
            Group::new("Accessibility", vec![Row::toggle("reduce-motion", "Reduce Motion", reduced,
                Action::Local("reduce-motion", json!(!reduced)))]),
            Group::new(self.ui.language().word(crate::localize::Key::LugeCards), self.poster_row(s).into_iter().collect()),
            Group::new("Title Pages", titles),
            Group::new("Poster Badges", s.badge_rows()),
            Group::new("Spoilers", spoilers),
        ]
    }

    pub(super) fn playback(&self, s: &State) -> Vec<Group> {
        let c = &s.connection;
        let mut quality = Vec::new();
        quality.extend(s.chosen(QUALITY, "Resolution", resolution));
        quality.extend(s.chosen(RATE, "Maximum Bitrate", bitrate));
        quality.extend(s.enums(BUFFER, "Lower quality when buffering"));
        let limited = c.data["learned_limit"].is_object();
        let never = s.value(BUFFER) == "never";
        if limited && (!s.has(BUFFER) || !never) {
            quality.push(Row::value("playback-learned-limit", &c.limit(&self.ui), "Reset", Action::ResetLimit));
        }
        if c.reset_failed { quality.push(Row::note("The speed limit is still in effect.")); }
        let mut connection = vec![];
        if c.shown {
            let action = if c.testing { "Testing..." } else if c.can_test { "Test speed" } else { "" };
            connection.push(Row::value("playback-connection-speed", "Connection speed", action, Action::TestSpeed));
            connection.push(Row::note(c.words(self.ui.now())));
            if !c.message.is_empty() { connection.push(Row::note(&c.message)); }
            if c.data["auto_budget_kbps"].as_f64().is_some_and(|n| n != 0.0) && !(limited && (!s.has(BUFFER) || never)) {
                connection.push(Row::note(c.budget()));
            }
        }
        let mut episodes = vec![];
        if s.has(AUDIO) {
            episodes.push(Row::value(AUDIO, "Audio Language", &s.describe(AUDIO, &s.value(AUDIO)),
                Action::Choose(AUDIO, "Audio Language".into())));
        }
        let can_disable = s.has(NEXT[0]);
        let mode = api::next_episode_mode(s.value(NEXT[0]) != false, s.value(NEXT[1]) == true, can_disable);
        let mut modes = vec![Choice::new("Auto-play", "autoplay"), Choice::new("Ask", "ask")];
        if can_disable { modes.push(Choice::new("Off", "off")); }
        episodes.push(Row::pills("next-episode", "Next episode", modes, &json!(mode), |value| {
            Action::Next(match text(&value) { "off" => "off", "ask" => "ask", _ => "autoplay" })
        }));
        episodes.extend(s.inherit_row("use-profile-next-episode", &NEXT, "Use Profile Setting"));
        if mode != "off" { episodes.extend(s.chosen(PROMPT, "Show Next Up", next_label)); }
        episodes.extend(s.enums(INTRO, "Skip Intros"));
        if s.has(RECAP) {
            episodes.push(s.toggle(RECAP, "Auto-skip recaps"));
            episodes.extend(s.inherit_row("use-profile-playback.auto_skip_recap", &[RECAP], "Use Profile Setting"));
        }
        episodes.push(s.toggle(CREDITS, "Skip Credits"));
        episodes.extend(s.inherit_row("use-profile-auto-skip-credits", &[CREDITS], "Use Profile Setting"));
        for (key, label) in [(REWIND, "Rewind on Resume"), (PASSOUT, "Still Watching Prompt")] {
            episodes.push(Row::value(key, label, &local_label(key, &s.value(key)), Action::Choose(key, label.into())));
        }
        let missing = catalog::show_missing_episodes(&self.ui.saved().store.borrow());
        episodes.push(Row::toggle("missing-episodes", "Show Missing Episodes", missing,
            Action::Local("missing-episodes", json!(!missing))));
        let mut reset = vec![];
        if PLAYBACK.iter().any(|key| s.layered(key) && s.overridden(key)) {
            reset.push(Row::value("reset-playback", "Reset playback for this device", "", Action::Confirm(
                "Reset playback for this device?", "Use the profile’s playback choices on this TV? Your subtitle and hardware settings will stay in place.",
                "Reset", Box::new(Action::ResetPlayback))).with("danger", true));
        }
        if !s.reset_notice.is_empty() { reset.push(Row::note(&s.reset_notice)); }
        vec![
            Group::new("Video quality", quality),
            Group::new("Connection", connection),
            Group::new("Audio & episodes", episodes),
            s.video_skip_group(self.ui.language()),
            s.skips("Audiobooks", "player.audiobook_skip_back_seconds", "player.audiobook_skip_forward_seconds",
                "This server cannot sync audiobook skips across devices."),
            Group::new("Picture & sound", vec![Row::plain(json!({"key":"playback-advanced","kind":"value","label":"Picture & Sound","leads":"advanced"}))]),
            Group::new("Reset", reset),
        ]
    }

    pub(super) fn advanced(&self, s: &State) -> Vec<Group> {
        let back = Row::plain(json!({"key":"playback-advanced-back","kind":"value","label":"Playback","leads":"playback"}));
        // Each choice sits under the one it depends on, then what it leads to now.
        let (hdr, vision) = (self.video_supported(s, HDR), self.video_supported(s, VISION));
        let hdr_on = !hdr || s.value(HDR) == true;
        let vision_on = hdr_on && (!vision || s.value(VISION) == true);
        let mut video = vec![];
        if hdr { video.push(s.toggle(HDR, "HDR")); }
        if vision { video.push(s.toggle(VISION, "Dolby Vision").with("dim", !hdr_on)); }
        #[cfg(feature = "player")]
        {
            let always = local::profile7_always(&self.ui.saved().store.borrow());
            video.push(Row::value("dolby-vision-profile7", "Dolby Vision Profile 7", if always { "Always" } else { "Automatic" },
                Action::Profile7).with("dim", !vision_on));
        }
        video.push(Row::value("picture-output", "Picture now",
            &self.ui.language().picture_status(crate::runtime::picture::label(self.ui.video_settings(&self.who))), Action::Picture));
        let mode = local::local_force_audio_passthrough(&self.ui.saved().store.borrow());
        #[cfg_attr(not(feature = "player"), allow(unused_mut))]
        let mut audio = vec![Row::value("force-audio-passthrough", self.passthrough_label(), passthrough_name(mode), Action::Passthrough)];
        #[cfg(feature = "player")]
        self.audio_rows(s, &mut audio);
        #[cfg_attr(not(feature = "player"), allow(unused_mut))]
        let mut details = vec![Row::value("signal-info", "Signal Information", "Video and motion".into(), Action::Signal)];
        #[cfg(feature = "player")]
        details.push(self.fel_row());
        vec![Group::new("", vec![back]), Group::new("Video", video), Group::new("Audio", audio), Group::new("Details", details)]
    }
}
