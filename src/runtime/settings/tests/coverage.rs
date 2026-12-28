use super::*;

#[test]
fn editor_reads_known_keys_once_and_only_resets_scoped_playback_fields() {
    let (_, app, _) = ready();
    let doc = page(&app);
    let s = app.state.borrow();
    let mut keys = HashSet::new();
    for &key in ALL {
        assert!(s.has(key) && !NEWER.contains(&key) && keys.insert(key), "{key}");
    }
    for key in PLAYBACK.iter().copied().chain([RETIRED_INTRO]) {
        assert!(key.starts_with("playback.") && !key.contains("subtitle"), "{key}");
        assert!(s.field(key).is_some_and(permits_device), "{key}");
    }
    for key in [AGE, "subtitle-match-device", "poster-size", "poster-device-only", "poster-profile"] {
        assert!(!rows(&doc).any(|r| r["key"] == key) && !s.runs.contains_key(key));
    }
    for key in ["subtitle-device-only", "subtitle-appearance-fontSize"] {
        assert!(rows(&doc).any(|r| r["key"] == key) && s.runs.contains_key(key));
    }
    let appearance = list(&doc["sections"]).iter().find(|r| r["id"] == "appearance").unwrap();
    assert!(!appearance.to_string().to_lowercase().contains("poster"));
}

#[test]
fn a_manifest_language_variant_is_selectable_once_and_keeps_the_saved_tag() {
    let (_, app, _) = ready();
    let mut s = app.state.borrow_mut();
    s.suggested.insert(AUDIO.into(), vec![json!("pt_BR"), json!("eng")]);
    let choices = s.choices(AUDIO, &json!("pt-BR"), true);
    assert_eq!(choices[0].value, "x-silo-original");
    let brazil: Vec<_> = choices.iter().filter(|c| c.label == "Brazilian Portuguese").collect();
    assert_eq!(brazil.len(), 1);
    assert_eq!(brazil[0].value, "pt-BR");

    s.contract = Some(json!({"definitions":[
        {"key":LANGUAGE,"suggested_options":"specific","unset_label":"Off","value_schema":{"type":"language_tag"}},
        {"key":PROMPT,"value_schema":{"type":"integer","minimum":0,"maximum":63}},
        {"key":FORCED,"value_schema":{"type":"boolean"}}],
        "option_sets":{"specific":{"options":[{"value":"fr"}]}}}));
    let subtitles = s.choices(LANGUAGE, &Value::Null, false);
    assert_eq!(subtitles.len(), 2);
    assert_eq!(subtitles[0].label, "Off");
    assert!(subtitles[0].value.is_null());
    assert_eq!(subtitles[1].value, "fr");
    assert_eq!(subtitles[1].label, "French");
    let switches = s.choices(FORCED, &Value::Null, false);
    assert_eq!(switches.into_iter().map(|c| c.value).collect::<Vec<_>>(), [json!(true), json!(false)]);
    let stops = s.choices(PROMPT, &json!(70), false);
    assert_eq!(stops[0].label, "Off");
    assert_eq!(stops.last().unwrap().value, 63);
}

#[test]
fn the_active_app_preview_dims_each_range_and_leaves_device_matching_saved() {
    let (mut f, app, _) = ready();
    local::set_subtitle_matches_device(&mut f.saved.store.borrow_mut(), Some("one"), true);
    {
        let mut s = app.state.borrow_mut();
        s.look = style::parse_appearance(&json!({"fontSize":"xxlarge","position":"top"}));
        s.brightness = Some(json!({"known":true,"deviceOnly":false,"value":{"sdr":50,"hdr":40,"dolbyVision":30}}));
    }
    app.editor().unwrap().draw();
    let doc = page(&app);
    let preview = &doc["preview"];
    assert_eq!(preview["size"], 36);
    assert_eq!(preview["place"], "top");
    for (i, channel) in [128.0, 102.0, 77.0].into_iter().enumerate() {
        assert_eq!(preview["ranges"][i]["ink"][0].as_f64(), Some(channel / 255.0));
    }
    ok(&app, "subtitle-match-device");
    f.tasks.drain();
    assert!(app.ui.take().is_none() && f.io.take().is_none());
    assert_eq!(f.saved.store.borrow().get("silo.subtitleMatchesDevice.one").as_deref(), Some("1"));
}

#[test]
fn a_rejected_style_restores_the_preview_and_device_brightness_uses_the_style_scope() {
    let (mut f, app, _) = ready();
    app.state.borrow_mut().look_here = true;
    app.editor().unwrap().draw();
    let preview = page(&app)["preview"].clone();
    ok(&app, "subtitle-appearance-fontSize");
    let id = fetch(&mut f, "PUT", "/settings/device/subtitle-appearance").0;
    assert_ne!(page(&app)["preview"], preview);
    f.answer(id, 503, Value::Null);
    assert_eq!(page(&app)["preview"], preview);
    ok(&app, "subtitle-brightness-sdr");
    choose(&app, "50%");
    let (put, body) = fetch(&mut f, "PUT", "/settings/values/playback.subtitle_brightness?scope=profile_device");
    assert_eq!(body["value"], json!({"sdr":50,"hdr":90,"dolbyVision":100}));
    f.answer(put, 204, Value::Null);
    assert_eq!(app.state.borrow().brightness.as_ref().unwrap()["deviceOnly"], true);
    assert_eq!(page(&app)["preview"]["ranges"][0]["percent"], "50%");
}

#[test]
fn about_and_source_help_describe_the_same_local_release() {
    let (_, app, _) = ready();
    let doc = page(&app);
    assert_eq!(doc["version"], format!("{} {}", crate::APP.trim(), version()));
    assert!(rows(&doc).any(|r| r["label"] == "App Version" && r["value"] == version()));
    assert!(!rows(&doc).any(|r| r["label"] == "Based on"));
    let caption = text(&row(&doc, "source-code")["caption"]);
    assert!(caption == "Matching source and build instructions" && !caption.contains("code to open") && !caption.contains("phone"));
    ok(&app, "source-code");
    let source = page(&app);
    assert_eq!(source["over"]["kind"], "read");
    assert!(source["over"]["parts"].to_string().contains("https://github.com/altheus/Luge"));
    app.action("settingsClose", &[]);
    ok(&app, "acknowledgements");
    let doc = page(&app);
    let license = text(&doc["over"]["text"]);
    assert!(license.contains("GNU Affero General Public License") && !license.contains("siros-webos"));
    assert!(list(&doc["over"]["parts"]).iter().any(|part|
        part[0] == "TMDB" && text(&part[2]).contains("not endorsed")));
}

#[test]
fn report_preserves_version_fields_and_trims_encoded_events_before_capabilities() {
    let (url, kept) = support::report_url("1.2.3 beta (build 7, abc)", "TV & OS", &[]);
    assert!(!kept);
    assert_eq!(url, concat!("https://github.com/altheus/Luge/issues/new?template=bug_report.yml",
        "&more=Luge+1.2.3+beta+%28build+7%2C+abc%29&tv=TV+%26+OS"));
    let plan = format!("Plan {}", "x".repeat(2000));
    let input = ["HDR", plan.as_str(), "Event now"];
    let (url, kept) = support::report_url("1", "", &input);
    assert!(kept && url.ends_with("&playback=HDR%0AEvent+now"));
    let tail = "é".repeat(500);
    let (url, kept) = support::report_url("1", "", &["HDR", &tail]);
    assert!(kept && url.ends_with("&playback=HDR"));
    let (url, kept) = support::report_url("1", "", &[&tail]);
    assert!(!kept && !url.contains("&playback="));
}

// Each effective read starts with a fresh client. The synthetic server
// recognises the owner only by the outgoing request, never by test inputs.
#[derive(Default)]
struct Quality {
    profile: Option<Value>,
    tv: Option<Value>,
}

impl Quality {
    fn read(&self, session: Value) -> Value {
        let mut f = Fixture::new(session);
        f.saved.store.borrow_mut().set("silo-webos-device-id".into(), "test-tv".into());
        let ui = Ui::fixture(&f);
        let pending = f.launch(move |client| async move {
            ui.effective(&client.session().unwrap(), &[QUALITY, ART]).await
        });
        let (id, Work::Fetch { method, url, heads, .. }) = f.fetch() else { unreachable!() };
        assert_eq!(method, "GET");
        let (server, query) = url.split_once("/api/v2/settings/values/effective?").unwrap();
        assert_eq!(query, "keys=playback.preferred_quality&keys=ui.title_art");
        let sent = |line: &str| heads.lines().any(|h| h == line);
        assert!(sent("x-silo-device-id: test-tv") && sent("x-silo-client-family: tv"));
        let owner = server == HOME && sent("authorization: Bearer initial") && sent("x-profile-id: one");
        let (value, source) = match (&self.tv, &self.profile) {
            (Some(tv), _) if owner => (tv.clone(), "profile_device"),
            (_, Some(profile)) if owner => (profile.clone(), "profile"),
            _ => (json!("auto"), "default"),
        };
        f.answer(id, 200, json!({"items":[{"key":QUALITY,"value":value,"source":source}]}));
        pending.take().unwrap()[QUALITY].clone()
    }

    fn write(&mut self, f: &mut Fixture, editor: &Editor, device: bool, value: Option<&Value>, status: u16) {
        let who = editor.who.fields();
        let change = if device {
            api::scoped_change(who, "test-tv", QUALITY, api::Scope::Device, value)
        } else {
            let state = editor.state.borrow();
            api::setting_change(who, "test-tv", state.field(QUALITY).unwrap(), value).unwrap()
        };
        let e = editor.clone();
        let pending = f.launch(move |_| async move { e.submit(change).await });
        let (id, Work::Fetch { url, method, heads, body }) = f.fetch() else { unreachable!() };
        assert!(heads.lines().any(|h| h == "authorization: Bearer initial"));
        for header in ["x-profile-id: one", "x-silo-device-id: test-tv", "x-silo-client-family: tv"] {
            assert!(heads.lines().any(|h| h == header));
        }
        let query = if device { "scope=profile_device&profile_id=one&device_id=test-tv" }
            else { "scope=profile&profile_id=one" };
        assert_eq!(url, format!("{HOME}/api/v2/settings/values/{QUALITY}?{query}"));
        let target = if device { &mut self.tv } else { &mut self.profile };
        if let Some(value) = value {
            assert_eq!(method, "PUT");
            let wire: Value = serde_json::from_str(&body).unwrap();
            assert_eq!(wire["value"], *value);
            *target = Some(wire["value"].clone());
        } else {
            assert_eq!(method, "DELETE");
            assert!(body.is_empty());
            if status == 204 { assert!(target.take().is_some()); }
            if status == 404 { assert!(target.is_none()); }
        }
        f.answer(id, status, Value::Null);
        let result = pending.take();
        if status == 403 { assert!(result.unwrap_err().answered(403)); }
        else { result.unwrap(); }
    }
}

#[test]
fn quality_survives_client_restart_and_stays_with_its_server_account_and_profile() {
    let (mut f, app, _) = ready();
    let editor = app.editor().unwrap();
    let mut service = Quality::default();
    assert_eq!(service.read(viewer())["source"], "default");
    service.write(&mut f, &editor, false, Some(&json!("720p")), 204);
    service.write(&mut f, &editor, true, Some(&json!("1080p")), 204);
    assert_eq!(service.read(viewer())["value"], "1080p");
    for (field, different) in [("userId", "another"), ("profileId", "two"), ("serverUrl", "https://other.test")] {
        let mut other = viewer();
        other[field] = different.into();
        if field == "userId" { other["accessToken"] = "another-account".into(); }
        if field == "profileId" { other["profileToken"] = "another-profile".into(); }
        assert_eq!(service.read(other)["value"], "auto", "{field}");
    }
    service.write(&mut f, &editor, true, None, 204);
    let inherited = service.read(viewer());
    assert_eq!(inherited["source"], "profile");
    assert_eq!(inherited["value"], "720p");
    service.write(&mut f, &editor, false, None, 403);
    assert_eq!(service.read(viewer())["value"], "720p");
    service.write(&mut f, &editor, false, None, 204);
    service.write(&mut f, &editor, false, None, 404);
    assert_eq!(service.read(viewer())["source"], "default");
}
