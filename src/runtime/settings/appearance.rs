//! Captions use one effective scope for appearance and brightness. An
//! unavailable system caption bridge leaves both app controls in charge.
use super::*;

fn ink(hex: &Value, level: f64, opacity: f64) -> [f64; 4] {
    let css = style::dimmed_rgba(text(hex), level, opacity);
    let mut channels = css.trim_start_matches("rgba(").trim_end_matches(')').split(',')
        .map(|n| n.parse::<f64>().unwrap_or_default());
    std::array::from_fn(|i| channels.next().unwrap_or_default() / if i == 3 { 1.0 } else { 255.0 })
}

impl State {
    pub(super) fn device_captions(&self) -> bool {
        self.look_here || self.brightness.as_ref().is_some_and(|b| b["deviceOnly"] == true)
    }

    pub(super) fn preview(&self) -> Value {
        let a = &self.look;
        let size = match text(&a["fontSize"]) {
            "small" => 20, "large" => 28, "xlarge" => 32, "xxlarge" => 36, _ => 24,
        };
        let ranges = style::RANGES.into_iter().map(|(range, name)| {
            let percent = self.brightness.as_ref().and_then(|b| b["value"][range].as_f64());
            let level = percent.unwrap_or(100.0);
            let ground = if a["backgroundStyle"] == "box" {
                ink(&a["backgroundColor"], level, a["backgroundOpacity"].as_f64().unwrap_or(100.0))
            } else { [0.0; 4] };
            let line = if a["textOutline"] == true { ink(&a["textOutlineColor"], level, 100.0) }
                else if a["backgroundStyle"] == "outline" { [0.0,0.0,0.0,1.0] } else { [0.0; 4] };
            json!({"name":name, "percent":percent.map(|n| format!("{n}%")).unwrap_or_default(),
                "ink":ink(&a["fontColor"], level, a["textOpacity"].as_f64().unwrap_or(100.0)),
                "ground":ground, "line":line})
        }).collect::<Vec<_>>();
        json!({"size":size,"place":a["position"],"shadow":a["backgroundStyle"] == "shadow","ranges":ranges})
    }

    fn style_rows(&self) -> Vec<Row> {
        if !self.has(LOOK) { return vec![] }
        let a = &self.look;
        let picker = |key: &'static str, label: &str, title| Row::value(&format!("subtitle-appearance-{key}"),
            label, &style::choice_label(key, &a[key]), Action::ChooseStyle(key, title));
        let pills = |key: &'static str, label: &str| {
            let choices = style::appearance_choices(key, &a[key]).iter().map(|row| {
                let mut choice = Choice::from_row(row);
                if key == "fontSize" && !choice.label.ends_with('L') { choice.label.truncate(1); }
                choice
            }).collect();
            Row::pills(&format!("subtitle-appearance-{key}"), label, choices, &a[key], |v| Action::Style(key, v))
        };
        let here = self.device_captions();
        let mut rows = vec![
            Row::toggle("subtitle-device-only", "This device only", here, Action::CaptionScope(!here)),
            pills("fontSize", "Font Size"),
            picker("fontColor", "Font Color", "Font color"),
        ];
        if api::supports_text_opacity(self.server_revision()) {
            rows.push(picker("textOpacity", "Text Opacity", "Text opacity"));
        }
        rows.push(pills("backgroundStyle", "Background"));
        if a["backgroundStyle"] == "box" {
            rows.push(picker("backgroundOpacity", "Background Opacity", "Background opacity"));
            rows.push(picker("backgroundColor", "Background Color", "Background color"));
        }
        let outline = a["textOutline"] == true;
        rows.push(Row::toggle("subtitle-appearance-textOutline", "Text Outline", outline,
            Action::Style("textOutline", json!(!outline))));
        if outline || a["backgroundStyle"] == "outline" {
            rows.push(picker("textOutlineColor", "Outline Color", "Outline color"));
        }
        rows.push(pills("position", "Position"));
        if let Some(b) = &self.brightness {
            for (index, (key, name)) in style::RANGES.into_iter().enumerate() {
                rows.push(Row::value(&format!("subtitle-brightness-{key}"), &format!("{name} Brightness"),
                    &format!("{}%", b["value"][key]), Action::Brightness(key)).with("range", index));
            }
        }
        rows.push(Row::value("subtitle-appearance-reset", "Reset subtitle style", "", Action::Confirm(
            "Reset subtitle style?", "Replace your caption style with the default and set all brightness levels to 100%?",
            "Reset", Box::new(Action::ResetStyle))).with("danger", true));
        rows
    }
}

impl Editor {
    pub(super) fn subtitles(&self, s: &State) -> Vec<Group> {
        let mut tracks = Vec::new();
        tracks.extend(s.plain(LANGUAGE, "Language"));
        if s.has(MODE) {
            tracks.push(Row::pills(MODE, "Behavior", s.choices(MODE, &s.values[MODE], false),
                &s.values[MODE], |v| Action::Save(MODE, v)));
        }
        tracks.extend(s.plain(FORCED, "Show Forced Subtitles"));
        if !self.who.temporary() && !text(&self.who.fields()["profileId"]).is_empty()
            && s.remote(FALLBACK) && s.values.get(FALLBACK).is_some()
            && s.field(FALLBACK).is_some_and(|field| list(&field["allowed_scopes"]).iter().any(|scope| scope == "profile")) {
            let lang = self.ui.language();
            let title = lang.word(crate::localize::Key::LugeSubtitleFallbackTitle);
            let current = if s.values[FALLBACK].is_null() {
                lang.word(crate::localize::Key::LugeSubtitleFallbackNone).into()
            } else { s.describe(FALLBACK, &s.values[FALLBACK]) };
            tracks.push(Row::value(FALLBACK,title,&current,Action::Choose(FALLBACK,title.into())));
        }
        tracks.extend(s.inherit_row("use-profile-subtitle-tracks", &[MODE, LANGUAGE, FORCED, FALLBACK], "Use Profile Track Settings"));
        let after = local::local_subtitles_after_skip_back(&self.ui.saved().store.borrow());
        vec![Group::new("Tracks", tracks), Group::new("While Watching", vec![
            Row::toggle("subtitles-after-skip-back", "Show After Skipping Back", after,
                Action::Local("subtitles-after-skip-back", json!(!after)))]),
            Group::new("Appearance", self.caption_style_rows(s))]
    }

    fn caption_style_rows(&self, state: &State) -> Vec<Row> {
        let mut rows = state.style_rows();
        if self.who.temporary() || rows.is_empty() || !self.ui.caption_font_family_available() { return rows }
        let current = &state.look["fontFamily"];
        let language = self.ui.language();
        use crate::localize::Key;
        let label = |tag: &Value| match text(tag) {
            "serif" => language.word(Key::LugeCaptionSerif),
            "monospace" => language.word(Key::LugeCaptionMono),
            _ => language.word(Key::LugeCaptionSans),
        };
        let choices = style::appearance_choices("fontFamily",current).iter()
            .filter(|option| self.caption_family_supported(&option["value"]))
            .map(|option| Choice::new(label(&option["value"]),option["value"].clone())).collect();
        rows.insert(2,Row::pills("subtitle-appearance-fontFamily",language.word(Key::LugeCaptionFamily),choices,
            current,|value| Action::Style("fontFamily",value)));
        rows
    }

    fn caption_family_supported(&self, value: &Value) -> bool {
        use spool_handoff::SubtitleFamily::*;
        let family = match text(value) {
            "sans-serif" => SansSerif, "serif" => Serif, "monospace" => Monospace, _ => return false,
        };
        self.ui.supports_caption_font_family(family)
    }

    pub(super) fn choose_style(&self, key: &'static str, title: &str) {
        let current = self.state.borrow().look[key].clone();
        let entries = style::appearance_choices(key, &current).iter().map(|v| {
            let c = Choice::from_row(v);
            (c, current == v["value"], Action::Style(key, v["value"].clone()))
        }).collect();
        self.pick(title, entries);
    }

    pub(super) fn choose_brightness(&self, key: &'static str) {
        let Some((_, name)) = style::RANGES.into_iter().find(|&(range, _)| range == key) else { return };
        let Some(current) = self.state.borrow().brightness.as_ref().and_then(|b| b["value"][key].as_f64()) else { return };
        let entries = style::brightness_choices(current).into_iter().map(|n| {
            (Choice::new(format!("{n}%"), n), f64::from(n) == current, Action::SetBrightness(key, n))
        }).collect();
        self.pick(&format!("{name} Brightness"), entries);
    }

    async fn write_look(&self, value: Option<&Value>, here: bool) -> Result<()> {
        let revision = self.state.borrow().server_revision();
        let change = api::appearance_change(self.who.fields(), &self.ui.client().device_id()?, value, revision, here);
        self.submit(change).await
    }

    async fn write_brightness(&self, value: Option<&Value>, here: bool) -> Result<()> {
        let change = api::brightness_change(self.who.fields(), &self.ui.client().device_id()?, value, here);
        self.submit(change).await
    }

    pub(super) fn change_style(&self, key: &str, value: Value) {
        if key == "fontFamily" && (self.who.temporary() || !self.ui.caption_font_family_available()
            || !self.caption_family_supported(&value)) {
            return;
        }
        let mut look = self.state.borrow().look.clone();
        look[key] = value;
        self.set_look(look, false);
    }

    pub(super) fn reset_style(&self) { self.set_look(style::default_appearance(), true); }

    fn set_look(&self, look: Value, reset: bool) {
        let (rev, here, brightness) = {
            let mut s = self.state.borrow_mut();
            let old = std::mem::replace(&mut s.look, look.clone());
            let before = Snapshot::Appearance(old, s.look_here);
            (s.begin_edit(LOOK, before), s.device_captions(), s.revision(style::BRIGHTNESS_KEY))
        };
        self.redraw();
        self.spawn(move |e| async move {
            let result = e.write_look(Some(&look), here).await;
            if !e.live() { return }
            let reset_brightness = {
                let mut s = e.state.borrow_mut();
                let accepted = result.is_ok().then_some(Snapshot::Appearance(look, here));
                let Some(resolved) = s.resolve(LOOK, rev, accepted) else { return };
                if !resolved.latest { false }
                else if let Err(error) = result {
                    s.error = error.text(if reset { "The previous subtitle style is still in use." }
                        else { "The subtitle style could not be saved." });
                    false
                } else {
                    reset && s.revision(style::BRIGHTNESS_KEY) == brightness
                        && s.brightness.as_ref().is_some_and(|b| !style::is_default_brightness(&b["value"]))
                }
            };
            if reset_brightness { e.levels(style::parse_brightness(&Value::Null)); }
            else { e.redraw(); }
        });
    }

    pub(super) fn set_brightness(&self, key: &str, n: u8) {
        let Some(mut levels) = self.state.borrow().brightness.as_ref().map(|b| b["value"].clone()) else { return };
        levels[key] = n.into();
        self.levels(levels);
    }

    fn levels(&self, levels: Value) {
        let key = style::BRIGHTNESS_KEY;
        let (chosen, rev, here) = {
            let mut s = self.state.borrow_mut();
            let here = s.device_captions();
            let Some(old) = s.brightness.as_mut() else { return };
            let previous = old.clone();
            old["value"] = levels.clone();
            old["deviceOnly"] = here.into();
            let chosen = Snapshot::Brightness(old.clone());
            (chosen, s.begin_edit(key, Snapshot::Brightness(previous)), here)
        };
        self.redraw();
        self.spawn(move |e| async move {
            let result = e.write_brightness(Some(&levels), here).await;
            if !e.live() { return }
            let mut s = e.state.borrow_mut();
            let Some(resolved) = s.resolve(key, rev, result.is_ok().then_some(chosen)) else { return };
            if resolved.latest && result.is_err() { s.error = "Subtitle brightness was not saved.".into(); }
            drop(s);
            if !resolved.latest || result.is_err() { e.redraw(); }
        });
    }

    pub(super) fn caption_scope(&self, here: bool) {
        let key = style::BRIGHTNESS_KEY;
        let (change, look, rev, brightness_rev) = {
            let mut s = self.state.borrow_mut();
            let change = s.look_here != here;
            let look = s.look.clone();
            // The scope write carries the entire style, including any edits
            // still awaiting confirmation. Share their rollback history.
            let rev = if change {
                let before = Snapshot::Appearance(look.clone(), s.look_here);
                s.look_here = here;
                s.begin_edit(LOOK, before)
            } else { s.revision(LOOK) };
            (change, look, rev, s.revision(key))
        };
        self.draw();
        self.spawn(move |e| async move {
            if change {
                let result = async {
                    e.write_look(here.then_some(&look), true).await?;
                    if here { return Ok(look) }
                    if !e.current(LOOK, rev) { return Err(Error::Changed) }
                    let read = e.ui.effective(&e.who, &[LOOK]).await?;
                    Ok(style::parse_appearance(&read[LOOK]["value"]))
                }.await;
                if !e.live() { return }
                let mut s = e.state.borrow_mut();
                let accepted = result.as_ref().ok().map(|look| Snapshot::Appearance(look.clone(), here));
                let Some(resolved) = s.resolve(LOOK, rev, accepted) else { return };
                if resolved.latest {
                    if let Err(error) = &result { s.error = error.text("Couldn't change subtitle scope."); }
                }
                if !resolved.latest || result.is_err() {
                    drop(s);
                    e.redraw();
                    return;
                }
            } else if !e.current(LOOK, rev) { return }
            let levels = {
                let s = e.state.borrow();
                if s.revision(key) == brightness_rev {
                    s.brightness.clone().filter(|b| b["deviceOnly"] != here)
                } else { None }
            };
            if let Some(mut levels) = levels {
                // The copied levels may still be awaiting a profile write.
                // Keep both replies in the same brightness edit history.
                let rev = e.state.borrow_mut().begin_edit(key, Snapshot::Brightness(levels.clone()));
                let result = e.write_brightness(here.then_some(&levels["value"]), true).await;
                let accepted = if result.is_err() {
                    None
                } else if here {
                    levels["deviceOnly"] = true.into();
                    Some(Snapshot::Brightness(levels))
                } else if e.current(key, rev) {
                    let read = e.ui.effective(&e.who, &[key]).await;
                    Some(Snapshot::Brightness(api::subtitle_brightness(read.as_ref().ok())))
                } else { None };
                if !e.live() { return }
                let mut s = e.state.borrow_mut();
                let Some(resolved) = s.resolve(key, rev, accepted) else { return };
                if resolved.latest && result.is_err() { s.error = "Subtitle brightness was not saved.".into(); }
            }
            e.redraw();
        });
    }
}
