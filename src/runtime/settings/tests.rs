//! All accounts, phones, clocks and replies are synthetic. Drive the same
//! row keys, menus, core work queue and page decoder as the native host.
use super::*;
use crate::runtime::{
    client::fixture::{viewer, Fixture, HOME},
    transport::{Reply, Work},
    ui::Effect,
};

mod changes;
mod coverage;
mod devices;
mod performance;
mod privacy;
mod review;
mod video;
mod watch_together;

struct Services {
    entry: Entry,
    browse: Browse,
    details: Details,
    security: Cell<&'static str>,
    phones: RefCell<Vec<(String, String)>>,
    calls: RefCell<Vec<String>>,
    writable: Cell<bool>,
}

impl Host for Services {
    fn entry(&self) -> &Entry { &self.entry }
    fn browse(&self) -> &Browse { &self.browse }
    fn details(&self) -> &Details { &self.details }
    fn allowed_phones(&self) -> Vec<(String, String)> { self.phones.borrow().clone() }
    fn phone_security(&self) -> &'static str { self.security.get() }
    fn phone_code(&self) -> Vec<String> { vec!["101".into(), "010".into(), "101".into()] }
    fn phone_encryption(&self, action: &str) -> bool {
        self.calls.borrow_mut().push(action.to_owned());
        if !self.writable.get() { return false }
        self.security.set(if action == "disable" { "plain" } else { "sealed" });
        self.phones.borrow_mut().clear();
        true
    }
    fn forget_phone(&self, id: &str) -> bool {
        self.calls.borrow_mut().push(id.into());
        if !self.writable.get() { return false }
        self.phones.borrow_mut().retain(|p| p.0 != id);
        true
    }
}

fn contract() -> Value {
    serde_json::from_str(include_str!("../../../settings-contract.json")).unwrap()
}

fn setup(child: bool) -> (Fixture, Rc<Settings>, Rc<Services>) {
    let mut profile = viewer();
    profile["profileIsChild"] = child.into();
    setup_with(Fixture::writable(profile))
}

fn setup_with(f: Fixture) -> (Fixture, Rc<Settings>, Rc<Services>) {
    f.saved.store.borrow_mut().set("silo-webos-device-id".into(), "test-tv".into());
    let ui = Ui::fixture(&f);
    let services = Rc::new(Services {
        entry: Entry::new(ui.clone()), browse: Browse::new(ui.clone()), details: Details::new(ui.clone()),
        security: Cell::new("plain"), phones: RefCell::default(), calls: RefCell::default(), writable: Cell::new(true),
    });
    let settings = Settings::new(ui.clone(), services.clone());
    ui.begin_level("settings", "", 1, false);
    settings.on_show("settings");
    (f, settings, services)
}

// A settled editor without any pending discovery reads.
fn ready() -> (Fixture, Rc<Settings>, Rc<Services>) {
    let (f, app, services) = setup(false);
    app.owner.replace(Some(app.ui.session().unwrap()));
    app.visit.set(app.ui.visit());
    {
        let mut s = app.state.borrow_mut();
        s.contract = Some(contract());
        s.adult = true;
        s.brightness = Some(json!({"known":true,"deviceOnly":false,"value":{"sdr":70,"hdr":90,"dolbyVision":100}}));
        s.values = json!({(NEXT[0]):true, (NEXT[1]):true, (MODE):"auto", (LANGUAGE):"fr", (FORCED):true,
            (ART):true,(CREDITS):true, (IMAGES):true, (DESCRIPTIONS):true});
    }
    app.editor().unwrap().draw();
    (f, app, services)
}

fn page(app: &Settings) -> Value {
    let mut last = None;
    while let Some(effect) = app.ui.take() {
        if let Effect::Page(kind, id, doc) = effect {
            if kind != "settings" { continue }
            assert!(id.is_empty());
            assert!(crate::view::Message::read(&kind, id, &doc.to_string()).is_ok());
            last = Some(doc);
        }
    }
    last.expect("expected a settings page")
}

fn rows(doc: &Value) -> impl Iterator<Item = &Value> {
    list(&doc["sections"]).iter().flat_map(|s| list(&s["groups"])).flat_map(|g| list(&g["rows"]))
}

fn row<'a>(doc: &'a Value, key: &str) -> &'a Value {
    rows(doc).find(|r| r["key"] == key).unwrap_or_else(|| panic!("missing {key}"))
}

fn ok(app: &Rc<Settings>, key: &str) {
    assert!(app.action("settingsOk", &[json!(key)]));
}

fn pick(app: &Rc<Settings>, i: usize) {
    assert!(app.action("settingsPick", &[i.into()]));
}

fn choose(app: &Rc<Settings>, label: &str) {
    let doc = page(app);
    let index = list(&doc["over"]["lines"]).iter().position(|v| v["label"] == label)
        .unwrap_or_else(|| panic!("missing choice {label}"));
    pick(app, index);
}

fn fetch(f: &mut Fixture, method: &str, path: &str) -> (u64, Value) {
    f.tasks.drain();
    let (id, Work::Fetch { method: sent, url, body, heads }) = f.fetch() else { unreachable!() };
    assert_eq!(sent, method);
    assert!(url.starts_with(&format!("{HOME}/api/v2{path}")), "unexpected path for {path}");
    if path.starts_with("/playback/") || path.starts_with("/settings/values/") {
        assert!(heads.contains("x-silo-device-id: test-tv"));
    }
    if path.starts_with("/settings/values/") { assert!(heads.contains("x-silo-client-family: tv")); }
    (id, if body.is_empty() { Value::Null } else { serde_json::from_str(&body).unwrap() })
}

fn switch(f: &Fixture) {
    let mut next = viewer();
    next["profileId"] = "two".into();
    next["profileToken"] = "profile-two".into();
    f.replace(next);
}

#[test]
fn same_sign_in_fields_cannot_carry_an_old_adult_check_to_a_new_login() {
    let (mut f, app, _) = setup(false);
    app.show();
    fetch(&mut f, "GET", "/account/me");
    let id = f.operation("profiles").0;
    let original = f.saved.edit(|reg, store| reg.selected_lifetime(store)).unwrap();
    let data = f.saved.active().unwrap();
    f.saved.edit(|reg, store| reg.save_session(store, &data, true, true, 200)).unwrap();
    let next = f.saved.edit(|reg, store| reg.selected_lifetime(store)).unwrap();
    assert!(!original.ptr_eq(&next));
    f.reply(id, json!({"ok":[{"id":"one","isChild":false}]}));
    assert!(!app.state.borrow().adult);
}

#[test]
fn discovery_projects_the_native_sections_only_after_required_reads() {
    let (mut f, app, _) = setup(false);
    let palette = json!({(format!("{HOME}|one")):"#abcdef"}).to_string();
    let hidden_values = [
        ("luge-screensaver-v1", "15"),
        ("luge-profile-accent-v1", palette.as_str()),
        ("silo.subtitleMatchesDevice.one", "1"),
    ];
    for (key, value) in hidden_values { f.saved.store.borrow_mut().set(key.into(), value.into()); }
    app.show();
    let first = page(&app);
    assert!(rows(&first).any(|r| r["label"] == "Loading…"));
    assert!(!rows(&first).any(|r| r["key"] == "report-problem"));
    let (role, _) = fetch(&mut f, "GET", "/account/me");
    let profiles = f.operation("profiles").0;
    let (schema, _) = fetch(&mut f, "GET", api::CONTRACT);
    let (values, _) = fetch(&mut f, "GET", "/settings/values/effective?keys=nav.show_audiobooks&keys=catalog.metadata_language");
    f.answer(values, 200, json!({"items":[{"key":ART,"value":false,"source":"profile_device"},
        {"key":"ui.theme_music_enabled","value":true,"source":"profile_device"},
        {"key":"ui.theme_music_loop","value":true,"source":"profile_device"},
        {"key":"player.hdr_enabled","value":false},{"key":LOOK,"value":{"fontSize":"medium"}}]}));
    f.reply(profiles, json!({"ok":[{"id":"one","isChild":false}]}));
    f.answer(role, 200, json!({"user":{"role":"Admin"}}));
    assert!(rows(&page(&app)).any(|r| r["label"] == "Loading…"));
    f.answer(schema, 200, contract());
    let (bright, _) = fetch(&mut f, "GET", "/settings/values/effective?keys=playback.subtitle_brightness");
    f.answer(bright, 200, json!({"items":[{"key":style::BRIGHTNESS_KEY,"value":{"sdr":43}}]}));
    while let Some((id, work)) = f.io.take() {
        let Work::Fetch { method:"GET", url, .. } = work else { panic!("unexpected discovery work") };
        if url.ends_with("/playback/capabilities") {
            f.answer(id, 200, json!({"features":["connection_speed_v1"],"bandwidth_probe_url":"/advertised"}));
        } else if url.ends_with("/playback/connection") {
            f.answer(id, 200, json!({"auto_budget_kbps":10000}));
        } else if url.ends_with(api::OVERLAY_CONFIG) {
            f.answer(id, 200, json!({"enabled":false}));
        } else { f.answer(id, 200, json!({"items":[]})); }
    }
    let doc = page(&app);
    assert_eq!(app.state.borrow().overlay_config.as_ref().unwrap()["enabled"], false);
    assert_eq!(doc["who"]["under"], "Administrator");
    assert_eq!(list(&doc["sections"]).iter().map(|one| text(&one["id"])).collect::<Vec<_>>(),
        ["general","appearance","playback","subtitles","account","support","advanced"]);
    assert_eq!(row(&doc, ART)["on"], false);
    assert_eq!(row(&doc, "home-sections")["open"], json!(["arrange",""]));
    assert_eq!(row(&doc, "report-problem")["value"], "Show QR Code");
    assert_eq!(row(&doc, "playback-connection-speed")["value"], "Test speed");
    assert_eq!(doc["preview"]["size"], 24);
    assert_eq!(doc["preview"]["ranges"][0]["percent"], "43%");
    let video = app.ui.video_settings(&app.ui.session().unwrap());
    assert!(!video.hdr && video.dolby_vision);
    assert_eq!(row(&doc, "player.hdr_enabled")["on"], false);
    assert!(local::read_local_setting(&f.saved.store.borrow(), "player.hdr_enabled").is_none());
    for hidden in ["screensaver","accent-colour","poster-size","ui.text_scale","theme-music","use-profile-theme-music",
        "subtitle-match-device", "subtitle-appearance-fontFamily", "player.native_player"] {
        assert!(!rows(&doc).any(|r| r["key"] == hidden));
        assert!(!app.state.borrow().runs.contains_key(hidden));
        ok(&app, hidden);
    }
    f.tasks.drain();
    assert!(app.ui.take().is_none() && f.io.take().is_none());
    for (key, value) in hidden_values { assert_eq!(f.saved.store.borrow().get(key).as_deref(), Some(value)); }
}

#[test]
fn refused_manifest_is_retryable_and_late_results_do_not_follow_the_viewer() {
    let (mut f, app, _) = setup(false);
    app.show();
    f.tasks.drain();
    let mut held = vec![];
    while let Some((id, work)) = f.io.take() {
        if matches!(&work, Work::Fetch { url, .. } if url.ends_with("/settings/contract")) {
            f.answer(id, 503, json!({"message":"wire-only"}));
        } else { held.push((id, work)); }
    }
    let doc = page(&app);
    assert_eq!(row(&doc, "settings-retry")["label"], "Try Again");
    assert!(!doc.to_string().contains("wire-only"));
    ok(&app, "settings-retry");
    ok(&app, "settings-retry");
    assert_eq!(row(&page(&app), "settings-retry")["label"], "Loading…");
    fetch(&mut f, "GET", api::CONTRACT);
    fetch(&mut f, "GET", "/settings/values/effective?");
    assert!(f.io.take().is_none());
    switch(&f);
    for (id, work) in held {
        match work {
            Work::Fetch { .. } => f.answer(id, 200, json!({"role":"Admin"})),
            Work::Silo { .. } => f.reply(id, json!({"ok":[{"id":"one","isChild":false}]})),
            _ => unreachable!(),
        }
    }
    assert!(app.ui.take().is_none());
}

#[test]
fn manifest_keeps_typed_choices_language_aliases_and_bounded_numeric_stops() {
    let s = State { contract: Some(json!({"revision":35,"definitions":[
        {"key":PROMPT,"unit":"seconds","value_schema":{"type":"integer","minimum":0,"maximum":63}},
        {"key":FORCED,"value_schema":{"type":"boolean"}},
        {"key":MODE,"value_schema":{"type":"enum","values":[{"value":1,"deprecated":true},{"value":2,"label":"Now"}]}},
        {"key":AUDIO,"suggested_options":"languages","value_schema":{"type":"language_tag"}}],
        "option_sets":{"languages":{"options":[{"value":"original"},{"value":"fr"},{"value":"en_US"}]}}})),
        suggested: HashMap::from([(AUDIO.into(),vec![json!("de"),json!("en-US")])]), ..State::fresh() };
    let choices = s.choices(PROMPT, &json!(17), false);
    assert_eq!(choices.iter().map(|c| &c.value).collect::<Vec<_>>(), list(&json!([0,10,17,20,30,40,50,60,63])).iter().collect::<Vec<_>>());
    assert_eq!(choices[1].label, "10 seconds");
    assert_eq!(s.choices(FORCED, &Value::Null, false)[0].value, true);
    assert_eq!(s.choices(MODE, &Value::Null, false)[0].value, 2);
    let values = s.choices(AUDIO, &json!("en-US"), true).into_iter().map(|c| c.value).collect::<Vec<_>>();
    assert_eq!(json!(values), json!(["x-silo-original","fr","en-US","de"]));
    assert_eq!(s.choices(AUDIO, &Value::Null, false)[0].value, Value::Null);
}

#[test]
fn local_controls_and_custom_shortcuts_survive_a_fresh_editor() {
    let (mut f, app, _) = ready();
    for (key, n, label) in [(REWIND,12,"12s"),(PASSOUT,17,"17")] {
        app.state.borrow_mut().values[key] = n.into();
        ok(&app, key);
        let doc = page(&app);
        let lines = list(&doc["over"]["lines"]);
        assert_eq!(lines.iter().filter(|v| v["on"] == true).count(), 1);
        assert!(lines.iter().any(|v| v["label"] == label && v["on"] == true));
        pick(&app, 0);
        f.tasks.drain();
        assert_eq!(local::read_local_setting(&f.saved.store.borrow(), key), Some(json!(0)));
    }
    ok(&app, "profile-launch");
    choose(&app, "After 1 Hour");
    ok(&app, "reduce-motion");
    ok(&app, "missing-episodes");
    ok(&app, "subtitles-after-skip-back");
    assert!(!app.state.borrow().runs.contains_key("direct-play"));
    ok(&app, "force-audio-passthrough");
    choose(&app, "Always DTS-HD and DTS:X");
    app.forget();
    let store = f.saved.store.borrow();
    assert_eq!(Launch::read(&store), Launch::AfterHour);
    assert!(local::motion_reduced(&store) && catalog::show_missing_episodes(&store));
    assert!(!local::local_subtitles_after_skip_back(&store));
    assert_eq!(local::local_force_audio_passthrough(&store), "dts");
    let stored: Value = serde_json::from_str(&store.get("silo-webos-local-settings").unwrap()).unwrap();
    assert!(stored.get("player.direct_play").is_none());
    assert_eq!(stored["player.force_audio_passthrough"], "dts");
    assert_eq!(stored["player.subtitles_after_skip_back"], false);
    assert!(f.io.take().is_none());
}

#[test]
fn poster_badges_wait_for_one_read_then_repaint_current_home_once() {
    let (mut f, app, services) = setup(false);
    let who = app.ui.session().unwrap();
    let seed = |name: &str| {
        services.browse.with_home_cache(&who, |cache| {
            let item = json!({"Id":"m","Type":"Movie","Name":name,"Resolution":"2160p"});
            cache.store(&app.ui.saved().store.borrow(), who.fields(),
                vec![json!({"id":"films","title":"Films","items":[item,item]})], 1);
        }).unwrap();
    };
    let frames = || {
        let mut frames = vec![];
        while let Some(effect) = app.ui.take() {
            if let Effect::Page(kind, id, data) = effect {
                if kind == "rails" && id == "home" { frames.push(data["rows"][0]["cards"].clone()); }
            }
        }
        frames
    };
    seed("First");
    app.ui.begin_page("rails","home");
    assert!(services.browse.show("rails","home"));
    f.tasks.drain();
    let first = frames();
    assert_eq!(first.len(), 1);
    assert_eq!(first[0][0]["title"], "First");
    assert!(first[0][0].get("mediaBadge").is_none());
    let mut reads = vec![];
    while let Some((id, work)) = f.io.take() {
        if matches!(work, Work::Fetch { url, .. } if url.contains(api::OVERLAY_KEY)) { reads.push(id); }
    }
    assert_eq!(reads.len(), 1);
    seed("Latest");
    f.answer(reads[0], 200, json!({"items":[{"key":api::OVERLAY_KEY,"source":"profile","value":true}]}));
    let config = fetch(&mut f, "GET", api::OVERLAY_CONFIG).0;
    f.answer(config, 200, json!({"enabled":false}));
    let painted = frames();
    assert_eq!(painted.len(), 1);
    assert_eq!(painted[0][0]["title"], "Latest");
    let mark = &painted[0][1]["mediaBadge"][0];
    assert_eq!(mark["label"], "4K");
    assert_eq!(mark["preset"], "square");
    assert_eq!(mark["style"]["size"], 0.75);
    assert!(f.io.take().is_none());
}

#[test]
fn poster_badges_refresh_with_profile_precedence_and_reject_retired_replies() {
    let (mut f, app, _) = ready();
    let who = app.ui.session().unwrap();
    let cards = app.ui.cards(&who).unwrap();
    let visible = || cards.borrow_mut().card(&json!({"Id":"m","Type":"Movie","Name":"Title",
        "Resolution":"1080p"}), false, false).unwrap().get("mediaBadge").is_some();
    let read = |f: &mut Fixture| {
        app.ui.read_card_badges(&who, true, |_| {});
        fetch(f, "GET", "/settings/values/effective?keys=ui.card_overlays_enabled").0
    };
    let rows = |source: &str, value: bool| json!({"items":[{"key":api::OVERLAY_KEY,"source":source,"value":value}]});
    assert!(!visible());
    let first = read(&mut f);
    f.answer(first, 200, rows("device", false));
    let config = fetch(&mut f, "GET", api::OVERLAY_CONFIG).0;
    f.answer(config, 200, json!({"enabled":true}));
    assert!(visible());
    let old = read(&mut f);
    assert!(!visible());
    f.answer(old, 200, json!({"items":[]}));
    let late = fetch(&mut f, "GET", api::OVERLAY_CONFIG).0;
    let newer = read(&mut f);
    f.answer(newer, 200, rows("profile", false));
    f.answer(late, 200, json!({"enabled":true}));
    assert!(!visible());
    assert!(f.io.take().is_none());
    for (status, body) in [(200,json!({})), (200,json!({"enabled":"yes"})), (503,json!({})), (200,json!({"enabled":false}))] {
        let id = read(&mut f);
        f.answer(id, 200, rows("device", true));
        let config = fetch(&mut f, "GET", api::OVERLAY_CONFIG).0;
        f.answer(config, status, body);
        assert!(!visible());
    }
    let retired = read(&mut f);
    app.ui.begin_page("grid","search");
    f.answer(retired, 200, rows("profile", true));
    assert!(!visible());
    let old_viewer = read(&mut f);
    switch(&f);
    f.answer(old_viewer, 200, rows("profile", true));
    let next = app.ui.cards(&app.ui.session().unwrap()).unwrap();
    assert!(!Rc::ptr_eq(&cards, &next));
    assert!(next.borrow_mut().card(&json!({"Id":"m","Type":"Movie","Resolution":"4K"}), false, false)
        .unwrap().get("mediaBadge").is_none());
}

#[test]
fn metadata_without_ai_saves_profile_language_and_preserves_other_exceptions() {
    let (mut f, app, _) = ready();
    assert_eq!(row(&page(&app), META)["label"], "Metadata Language");
    ok(&app, META);
    choose(&app, "French");
    let (id, body) = fetch(&mut f, "PUT", "/settings/values/catalog.metadata_language?scope=profile&");
    assert_eq!(body, json!({"value":"fr"}));
    f.answer(id, 204, Value::Null);
    app.state.borrow_mut().values[EXCEPTIONS] = json!({"it":"zh-Hant"});
    app.editor().unwrap().draw();
    ok(&app, EXCEPTIONS);
    choose(&app, "German");
    choose(&app, "Original Language");
    let (_, body) = fetch(&mut f, "PUT", "/settings/values/catalog.metadata_language_overrides?scope=profile&");
    assert_eq!(body, json!({"value":{"it":"zh-Hant","de":"x-silo-original"}}));
}

#[test]
fn badge_editor_preserves_unrendered_keys_and_rolls_back_rejected_changes() {
    let (mut f, app, _) = ready();
    let original = json!({"version":2,"preset":"band","order":["hdr","resolution"],
        "style":{"shadow":true},"items":{"resolution":{"enabled":true,"position":"bottom-left"},
        "studio":{"enabled":false,"position":"right-edge"}}});
    {
        let mut s = app.state.borrow_mut();
        s.overlay_config = Some(json!({"enabled":true,"defaults":original}));
        s.values[api::OVERLAY_KEY] = Value::Null;
        s.values[api::OVERLAYS] = Value::Null;
    }
    app.editor().unwrap().draw();
    assert_eq!(row(&page(&app),api::OVERLAY_KEY)["on"], true);
    ok(&app,api::OVERLAYS);
    choose(&app,"Resolution");
    let (id, body) = fetch(&mut f, "PUT", "/settings/values/ui.card_overlays?scope=profile&");
    let mut expected = original;
    expected["items"]["resolution"]["enabled"] = false.into();
    assert_eq!(body, json!({"value":expected}));
    f.answer(id, 403, json!({}));
    assert!(app.state.borrow().values[api::OVERLAYS].is_null());
    ok(&app,api::OVERLAY_KEY);
    let (id, body) = fetch(&mut f, "PUT", "/settings/values/ui.card_overlays_enabled?scope=profile&");
    assert_eq!(body,json!({"value":false}));
    f.answer(id,204,Value::Null);
    assert_eq!(row(&page(&app),api::OVERLAY_KEY)["on"],false);
}

#[test]
fn badge_config_decodes_admin_json_and_prefers_saved_profile_items() {
    let (mut f, app, _) = ready();
    let who = app.ui.session().unwrap();
    for profile in [false,true] {
        app.ui.read_card_badges(&who,true,|_| {});
        let id = fetch(&mut f,"GET","/settings/values/effective?keys=ui.card_overlays_enabled&keys=ui.card_overlays").0;
        f.answer(id,200,json!({"items":[{"key":api::OVERLAYS,"source":if profile {"profile"} else {"default"},
            "value":{"items":{"hdr":{"enabled":false}}}}]}));
        let config = fetch(&mut f,"GET",api::OVERLAY_CONFIG).0;
        let defaults = json!({"items":{"resolution":{"enabled":false},"hdr":{"enabled":true}}});
        f.answer(config,200,json!({"enabled":true,"defaults":defaults.to_string()}));
        let item = json!({"Id":"m","Type":"Movie","Resolution":"2160p","OverlaySummary":{"hdr":"HDR10"}});
        let card = app.ui.cards(&who).unwrap().borrow_mut().card(&item,false,false).unwrap();
        assert_eq!(card["mediaBadge"], if profile {"4K"} else {"HDR10"});
    }
}

#[test]
fn language_exception_heading_keeps_the_source_language_first() {
    let (_, app, _) = ready();
    app.state.borrow_mut().values[EXCEPTIONS] = json!({});
    app.editor().unwrap().draw();
    ok(&app, EXCEPTIONS);
    choose(&app, "German");
    assert_eq!(page(&app)["over"]["title"], "German titles");
}

#[test]
fn badge_size_changes_only_one_field_of_the_profile() {
    let (mut f,app,_) = ready();
    let mut expected = json!({"version":2,"preset":"square","order":["resolution_hdr_audio"],
        "items":{"resolution_hdr_audio":{"position":"top-left","enabled":true,"accentColor":"#336699"}},
        "style":{"shape":"pill","background":"#00000000","fontWeight":"regular"}});
    {
        let mut s = app.state.borrow_mut();
        s.contract.as_mut().unwrap()["revision"] = 39.into();
        s.overlay_config = Some(json!({"enabled":true}));
        s.values[api::OVERLAYS] = expected.clone();
    }
    app.editor().unwrap().draw();
    ok(&app,"badge-size");
    choose(&app,"75%");
    let (id,body) = fetch(&mut f,"PUT","/settings/values/ui.card_overlays?scope=profile&");
    expected["style"]["size"] = json!(0.75);
    assert_eq!(body,json!({"value":expected}));
    f.answer(id,204,Value::Null);
    assert_eq!(app.state.borrow().values[api::OVERLAYS],expected);
}

#[test]
fn tv_badge_defaults_are_read_only_and_shared_with_the_editor() {
    let (mut f,app,_) = ready();
    let who = app.ui.session().unwrap();
    let config = json!({"enabled":true});
    {
        let mut s = app.state.borrow_mut();
        s.contract.as_mut().unwrap()["revision"] = 39.into();
        s.overlay_config = Some(config.clone());
        s.values[api::OVERLAYS] = Value::Null;
    }
    app.editor().unwrap().draw();
    let doc = page(&app);
    assert_eq!(row(&doc,"badge-preset")["value"],"Square");
    assert_eq!(row(&doc,"badge-size")["value"],"75%");
    assert_eq!(row(&doc,"badge-weight")["value"],"Regular");
    assert!(app.state.borrow().values[api::OVERLAYS].is_null());

    app.ui.read_card_badges(&who,true,|_| {});
    let prefs = fetch(&mut f,"GET","/settings/values/effective?keys=ui.card_overlays_enabled").0;
    f.answer(prefs,200,json!({"items":[]}));
    let read = fetch(&mut f,"GET",api::OVERLAY_CONFIG).0;
    f.answer(read,200,config);
    let cards = app.ui.cards(&who).unwrap();
    let title = "The Further Misadventures of Cliff Booth — Extended Edition";
    let mut item = json!({"Id":"m","Name":title,"Type":"Movie","Resolution":"2160p",
        "OverlaySummary":{"hdr":"DV","audio":"Atmos","audio_channels":"7.1","release_type":"REMUX"},
        "RtCritic":94,"RtAudience":87,"ImdbRating":7.1,"TmdbRating":7.6,"RuntimeMinutes":155});
    let card = cards.borrow_mut().card(&item,false,false).unwrap();
    assert_eq!(card["title"],title);
    let marks = card["mediaBadge"].as_array().unwrap();
    assert_eq!(marks.len(),3);
    for (mark,(label,position)) in marks.iter().zip([
        ("4K DV Atmos","top-left"),("7.1","top-left"),("RT 94%","bottom-right")
    ]) {
        assert_eq!(mark["label"],label);
        assert_eq!(mark["position"],position);
        assert_eq!(mark["style"]["size"],0.75);
        assert_eq!(mark["style"]["background"],"#00000000");
        assert_eq!(mark["style"]["fontWeight"],"regular");
        assert_eq!(mark["style"]["uppercase"],false);
        assert_eq!(mark["style"]["shadow"],true);
    }
    item["RtCritic"] = Value::Null;
    let card = cards.borrow_mut().card(&item,false,false).unwrap();
    assert_eq!(card["mediaBadge"].as_array().unwrap().len(),2);
    // A viewer can remove the score where it covers printed poster text.
    let mut layout = json!({"version":2,"preset":"minimal","order":["resolution","rating_rt"],
        "items":{"rating_rt":{"enabled":false},"audio":{"enabled":false},"hdr":{"enabled":false},
            "release_type":{"enabled":false}}});
    item["RtCritic"] = json!(94);
    for show in [false,true] {
        layout["items"]["rating_rt"]["enabled"] = json!(show);
        app.ui.read_card_badges(&who,true,|_| {});
        let prefs = fetch(&mut f,"GET","/settings/values/effective?keys=ui.card_overlays_enabled").0;
        f.answer(prefs,200,json!({"items":[{"key":api::OVERLAYS,"source":"profile","value":layout}]}));
        let read = fetch(&mut f,"GET",api::OVERLAY_CONFIG).0;
        f.answer(read,200,json!({"enabled":true}));
        let card = cards.borrow_mut().card(&item,false,false).unwrap();
        let marks = card["mediaBadge"].as_array().unwrap();
        assert_eq!(marks[0]["preset"],"minimal");
        assert_eq!(marks.len(),if show { 2 } else { 1 });
        assert_eq!(card["title"],title);
    }
    assert!(f.io.take().is_none());
}

fn tv_badges(rev: u64) -> (Fixture, Rc<Settings>) {
    let (f, app, _) = ready();
    {
        let mut s = app.state.borrow_mut();
        s.contract.as_mut().unwrap()["revision"] = rev.into();
        s.overlay_config = Some(json!({"enabled":true}));
        s.values[api::OVERLAYS] = Value::Null;
    }
    app.editor().unwrap().draw();
    (f,app)
}

#[test]
fn tv_badge_edit_needs_consent_before_copying_the_layout_to_a_profile() {
    let (mut f,app) = tv_badges(39);
    for accept in [false,true] {
        ok(&app,"badge-size");
        choose(&app,"100%");
        let doc = page(&app);
        assert_eq!(doc["over"]["kind"], "ask");
        assert!(text(&doc["over"]["text"]).contains("other devices"));
        assert_eq!(doc["over"]["buttons"][0]["label"],"Cancel");
        f.tasks.drain();
        assert!(f.io.take().is_none());
        assert!(app.state.borrow().values[api::OVERLAYS].is_null());
        pick(&app,usize::from(accept));
        if !accept {
            assert_eq!(row(&page(&app),"badge-size")["value"],"75%");
            f.tasks.drain();
            assert!(f.io.take().is_none());
        }
    }
    let (id,body) = fetch(&mut f,"PUT","/settings/values/ui.card_overlays?scope=profile&");
    let mut expected = api::tv_badge_defaults();
    expected["style"]["size"] = json!(1.0);
    assert_eq!(body["value"],expected);
    f.answer(id,204,Value::Null);
    assert_eq!(app.state.borrow().values[api::OVERLAYS],expected);
}

#[test]
fn tv_badge_legacy_contract_preserves_square_size_and_splits_the_combined_item() {
    let (mut f,app) = tv_badges(25);
    let doc = page(&app);
    assert_eq!(row(&doc,"badge-preset")["value"],"Square");
    assert_eq!(row(&doc,"badge-size")["value"],"75%");
    ok(&app,"badge-size");
    choose(&app,"95%");
    assert_eq!(page(&app)["over"]["kind"],"ask");
    pick(&app,1);
    let (_,body) = fetch(&mut f,"PUT","/settings/values/ui.card_overlays?scope=profile&");
    let doc = &body["value"];
    assert_eq!(doc["preset"],"square");
    assert_eq!(doc["style"]["size"],0.95);
    assert!(!doc.to_string().contains("resolution_hdr_audio"));
    assert!(api::badge_on(doc,"resolution_hdr") && api::badge_on(doc,"audio"));
    assert!(api::badge_on(doc,"audio_channels"));
}

#[test]
fn tv_badge_switching_presets_resets_inherited_paint_but_retains_size() {
    let (mut f,app) = tv_badges(39);
    ok(&app,"badge-preset");
    choose(&app,"Vibrant");
    assert_eq!(page(&app)["over"]["kind"],"ask");
    pick(&app,1);
    let (_,body) = fetch(&mut f,"PUT","/settings/values/ui.card_overlays?scope=profile&");
    let doc = &body["value"];
    assert_eq!(doc["preset"], "vibrant");
    assert_eq!(doc["style"], json!({"size":0.75}));
    assert_eq!(doc["items"], api::tv_badge_defaults()["items"]);
}

#[test]
fn tv_badge_request_status_is_visible_when_no_layout_is_set() {
    let (mut f,app) = tv_badges(39);
    let who = app.ui.session().unwrap();
    app.ui.read_card_badges(&who,true,|_| {});
    let prefs = fetch(&mut f,"GET","/settings/values/effective?keys=ui.card_overlays_enabled").0;
    f.answer(prefs,200,json!({"items":[]}));
    let read = fetch(&mut f,"GET",api::OVERLAY_CONFIG).0;
    f.answer(read,200,json!({"enabled":true}));
    let cards = app.ui.cards(&who).unwrap();
    let item = json!({"Id":"request:17","Name":"Sunrise","Type":"Movie","RequestStatus":"Pending"});
    let card = cards.borrow_mut().card(&item,false,false).unwrap();
    assert_eq!(card["mediaBadge"][0]["label"],"Pending");
    assert_eq!(card["mediaBadge"][0]["position"],"top-left");
}

#[test]
fn restricted_settings_keep_preferences_but_no_sign_out_or_accounts() {
    for kind in ["child","unknown","adult","first"] { for pin in [false,true] {
        let mut v=viewer();
        if kind=="child" { v["profileIsChild"]=true.into(); }
        if kind=="unknown" || kind=="first" { v.as_object_mut().unwrap().remove("profileIsChild"); }
        if kind=="first" { for k in ["profileId","profileToken"] {v.as_object_mut().unwrap().remove(k);} }
        let (f, app, _) = setup_with(Fixture::writable(v));
        if pin { f.saved.store.borrow_mut().set("silo-webos-child-pin-v1".into(),"set".into()); }
        app.show();
        let doc=page(&app);
        let limited = !pin && matches!(kind,"child"|"unknown");
        assert_eq!(doc["limited"],limited,"{kind} {pin}");
        assert_eq!(rows(&doc).any(|r| r["key"]=="change-account"),!limited);
        assert!(doc["sections"][0]["groups"].is_array());
        if limited {
            assert!(!rows(&doc).any(|r| r["key"]=="change-server" || text(&r["key"]).starts_with("account-")));
            app.action("settingsSignOut",&[]);
            assert!(app.state.borrow().over.is_none());
        }
    }}
}
