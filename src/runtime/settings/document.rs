use super::*;

pub(super) struct Sheet {
    pub doc: Value,
    pub actions: Vec<Action>,
    pub back: Action,
    pub phone: bool,
    pub performance: bool,
    pub debug: bool,
}

impl Sheet {
    pub fn new(doc: Value, actions: Vec<Action>) -> Self {
        Self { doc, actions, back: Action::Close, phone: false, performance: false, debug: false }
    }
}

pub(super) struct Choice {
    pub label: String,
    pub value: Value,
    pub detail: String,
}

impl Choice {
    pub fn new(label: impl Into<String>, value: impl Into<Value>) -> Self {
        Self { label: label.into(), value: value.into(), detail: String::new() }
    }
    pub fn from_row(row: &Value) -> Self { Self::new(text(&row["label"]), row["value"].clone()) }
    pub fn detail(mut self, words: impl Into<String>) -> Self { self.detail = words.into(); self }
    pub fn matches(&self, v: &Value) -> bool {
        self.value == *v || (v.is_number() && self.value.as_f64() == v.as_f64())
    }
}

pub(super) struct Group {
    title: String,
    rows: Vec<Row>,
}

impl Group {
    pub fn new(title: impl Into<String>, rows: Vec<Row>) -> Self { Self { title: title.into(), rows } }
}

pub(super) struct Row {
    doc: Value,
    action: Option<Action>,
}

impl Row {
    pub fn plain(doc: Value) -> Self { Self { doc, action: None } }
    pub fn value(key: &str, label: &str, value: &str, action: Action) -> Self {
        Self { doc: json!({"key":key,"kind":"value","label":label,"value":value}), action: Some(action) }
    }
    pub fn toggle(key: &str, label: &str, on: bool, action: Action) -> Self {
        Self { doc: json!({"key":key,"kind":"toggle","label":label,"on":on}), action: Some(action) }
    }
    pub fn fixed(label: &str, value: &str) -> Self {
        Self::plain(json!({"key":"","kind":"static","label":label,"value":value}))
    }
    pub fn note(label: impl AsRef<str>) -> Self {
        Self::plain(json!({"key":"","kind":"note","label":label.as_ref()}))
    }
    pub fn with(mut self, key: &str, value: impl Into<Value>) -> Self {
        self.doc[key] = value.into();
        self
    }
    pub fn pills(key: &str, label: &str, choices: Vec<Choice>, value: &Value, next: impl FnOnce(Value) -> Action) -> Self {
        let at = choices.iter().position(|c| c.matches(value)).unwrap_or_default();
        let index = api::next_segment(at, choices.len());
        let action = (index != at).then(|| next(choices[index].value.clone()));
        let pills = choices.into_iter().map(|c| c.label).collect::<Vec<_>>();
        Self { doc: json!({"key":key,"kind":"pills","label":label,"pills":pills,"at":at}), action }
    }
}

const SECTIONS: [(&str, &str, &str); 7] = [
    ("general", "General", "Startup and languages"),
    ("appearance", "Appearance", "Home, title art and spoilers"),
    ("playback", "Playback", "Video, sound and episodes"),
    ("subtitles", "Subtitles", "Language and caption style"),
    ("account", "Account & Server", "Servers, accounts, and sign-in"),
    ("support", "Support & About", "Diagnostics, version, and legal"),
    ("advanced", "Playback", "Video, sound and episodes"),
];

impl Editor {
    pub(super) fn over(&self, sheet: Sheet) {
        if !self.visible() { return }
        self.sheet_revision.set(self.sheet_revision.get() + 1);
        self.state.borrow_mut().over = Some(sheet);
        self.draw();
    }

    pub(super) fn pick(&self, title: &str, rows: Vec<(Choice, bool, Action)>) {
        let (lines, actions): (Vec<_>, Vec<_>) = rows.into_iter().map(|(choice, on, action)| {
            // The current audio and video modes also need their explanation.
            let explain = matches!(&action, Action::Local("force-audio-passthrough" | "dolby-vision-profile7", _));
            let detail = if on && !explain { "" } else { &choice.detail };
            (json!({"label":choice.label,"detail":detail,"on":on}), action)
        }).unzip();
        self.over(Sheet::new(json!({"kind":"pick","title":title,"lines":lines}), actions));
    }

    pub(super) fn ask(&self, title: &str, words: &str, yes: &str, action: Action) {
        self.over(Sheet::new(json!({"kind":"ask","title":title,"text":words,
            "buttons":[{"label":self.ui.language().word(crate::localize::Key::CommonCancel),"danger":false},{"label":yes,"danger":true}]}), vec![Action::Close, action]));
    }

    fn groups(&self, s: &mut State, id: &str) -> Vec<Group> {
        match id {
            "account" => return self.accounts(s),
            "support" => return self.support(s),
            _ => {}
        }
        if s.contract.is_none() {
            let rows = if s.load_error.is_empty() { vec![Row::note("Loading…")] } else {
                vec![Row::note(&s.load_error), Row::value("settings-retry",
                    if s.retrying { "Loading…" } else { "Try Again" }, "", Action::Retry)]
            };
            return vec![Group::new("", rows)]
        }
        let mut groups = match id {
            "general" => self.general(s),
            "appearance" => self.appearance(s),
            "playback" => self.playback(s),
            "subtitles" => self.subtitles(s),
            "advanced" => self.advanced(s),
            _ => unreachable!(),
        };
        if !s.error.is_empty() { groups.insert(0, Group::new("", vec![Row::note(&s.error).with("danger", true)])); }
        groups
    }

    pub(super) fn draw(&self) {
        if !self.visible() { return }
        self.sync_video();
        self.render();
    }

    pub(super) fn playback_loaded(&self) {
        let language_changed = self.state.borrow().rendered_language != Some(self.ui.language());
        if self.sync_video() || language_changed { self.render(); }
    }

    // Startup can finish while this visit is hidden or a write is pending.
    // Reconcile on return and rollback too, before rebuilding toggle actions.
    fn sync_video(&self) -> bool {
        let active = self.ui.video_settings(&self.who);
        let mut s = self.state.borrow_mut();
        let mut changed = false;
        for (key, enabled) in [(HDR, active.hdr), (VISION, active.dolby_vision)] {
            if !s.saving.contains(key) && self.video_supported(&s, key) && s.value(key) != enabled {
                s.values[key] = enabled.into();
                changed = true;
            }
        }
        changed
    }

    fn render(&self) {
        let who = self.who.fields();
        let picture = self.host.browse().profile_picture(who);
        let name = text(&who["username"]);
        let avatar = picture.is_empty().then(|| who["profileAvatar"].as_str()).flatten();
        let initial = avatars::avatar_text(avatar, name);
        let active = self.ui.saved().selected().ok().flatten().unwrap_or_default();
        let account = list(&active["accounts"]).iter().find(|a| a["id"] == active["activeAccountId"])
            .map(|a| text(&a["username"])).unwrap_or_default();
        let mut s = self.state.borrow_mut();
        s.rendered_language = Some(self.ui.language());
        let mut runs = HashMap::new();
        let mut keys = Vec::new();
        let mut sections = Vec::new();
        for (id, label, blurb) in SECTIONS {
            let mut groups = vec![];
            for group in self.groups(&mut s, id) {
                let mut rows = vec![];
                for Row { mut doc, action } in group.rows {
                    let key = text(&doc["key"]).to_owned();
                    let custom = |k: &str| s.layered(k) && s.overridden(k);
                    doc["custom"] = if key == "next-episode" { NEXT.into_iter().any(custom) } else { custom(&key) }.into();
                    if !key.is_empty() {
                        if let Some(words) = self.caption(&s, &key) { doc["caption"] = words.into(); }
                        keys.push(key.clone());
                    }
                    if let Some(action) = action.filter(|_| doc["dim"] != true) { runs.insert(key, action); }
                    rows.push(doc);
                }
                if !rows.is_empty() { groups.push(json!({"title":group.title,"rows":rows})); }
            }
            sections.push(json!({"id":id,"label":label,"blurb":blurb,"groups":groups}));
        }
        s.runs = runs;
        let listed = keys.join(" ");
        let changed = s.listed != listed;
        if changed { s.listed.clone_from(&listed); }
        let lang = self.ui.language();
        let under = if s.role.eq_ignore_ascii_case("admin") {
            lang.caption(crate::localize::Key::SettingsAccountAdministrator, "Administrator")
        } else if !account.is_empty() && account != name { account }
        else { lang.caption(crate::localize::Key::SettingsAccountSignedIn, "Signed in") };
        if s.over.as_ref().is_some_and(|sheet| {
            (sheet.debug && (!self.debug_allowed(&s) || !self.ui.debug_active()))
                || (sheet.performance && !s.adult)
                || (sheet.phone && (!s.adult || self.host.phone_security() != "sealed"))
        }) {
            s.over = None;
        }
        let mut doc = json!({"limited":self.host.entry().family_limited(),"who":{"name":name,"under":under,"image":picture,"initial":initial},
            "version":format!("{} {}", app(), version()),"sections":sections,"over":s.over.as_ref().map(|o| &o.doc)});
        if s.has(LOOK) { doc["preview"] = s.preview(); }
        drop(s);
        if !self.visible() { return }
        if changed {
            // The simulator checks only the ordered opaque row keys.
            #[cfg(feature = "sim")]
            eprintln!("settings rows: {listed}");
        }
        self.ui.page("settings", "", doc);
    }
}

#[cfg(test)]
#[test]
fn measurement_commands_keep_the_same_focus_keys_while_labels_change() {
    for (running,data) in [(false,false),(true,false),(true,true),(false,true)] {
        let group = super::performance::group(running,data);
        let keys = group.rows.iter().map(|r| r.doc["key"].as_str().unwrap()).collect::<Vec<_>>();
        assert_eq!(keys,["diag-measure","diag-performance","diag-reset-performance"]);
        assert_eq!(group.rows[0].doc["label"],if running { "Stop Measurements" } else { "Start Measurements" });
        assert_eq!(group.rows[2].doc["dim"],!running && !data);
    }
}
