use super::{labels::*, language::*, local::*, settings::*, style::*, subtitles::*, tracks::*};
use crate::store::Store;
use serde_json::{json, Value};

fn session() -> Value {
    json!({"serverUrl":"https://example.test","userId":"a","profileId":"home"})
}

fn body(request: &Value) -> Value {
    serde_json::from_str(request["body"].as_str().unwrap()).unwrap()
}

fn file() -> Value {
    json!({
        "file_id":8, "resolution":"2160p", "video_tracks":[{"dv_profile":7}], "codec_audio":"truehd",
        "audio_tracks":[
            {"index":4,"language":"deu","default":true,"codec":"dts","profile":"DTS-HD MA"},
            {"index":6,"language":"jpn","title":"Japanese TrueHD 7.1","codec":"truehd","channels":8}
        ],
        "subtitle_tracks":[
            {"index":10,"language":"en","codec":"hdmv_pgs_subtitle","title":"English SDH","hearing_impaired":true},
            {"index":13,"language":"de"},
            {"index":20,"language":"por_BR","codec":"subrip","external":true},
            {"index":26,"language":"fr","codec":"ass","external":true,"forced":true}
        ]
    })
}

fn watch() -> Value {
    json!({"content_id":"e","series_id":"s/1","effective_subtitle_language":"en",
        "effective_subtitle_mode":"always","versions":[file(),{"file_id":10,"resolution":"720p"}]})
}

// preferences.test.cjs and settings.test.cjs
fn parsed_settings(reply: &Value) -> Option<Value> {
    effective_rows(reply).into()
}

#[test]
fn malformed_effective_settings_preserve_last_successful_subtitle_defaults() {
    let mut viewers = Viewers::default();
    let viewer = viewers.viewer(&session()).unwrap();
    let detail = json!({"content_id":"e"});
    let saved = json!({"items":[
        {"key":"playback.subtitle_language","value":"de"},
        {"key":"playback.show_forced_subtitles","value":false}
    ]});
    let first = viewers.load(viewer).unwrap();
    viewers.loaded(first, parsed_settings(&saved).as_ref());
    let expected = json!({"preferredLanguage":"de","showForced":false,"mode":null});
    assert_eq!(viewers.context(viewer, &detail).unwrap(), expected);
    for bad in [
        json!({"items":{}}), json!({"items":false}), json!({"items":"bad"}),
        json!({"items":[{"key":"playback.subtitle_language","value":"fr"}, null]}),
        json!({"items":[{"key":42}]}), Value::Null, json!([]),
    ] {
        let refresh = viewers.load(viewer).unwrap();
        let rows = parsed_settings(&bad);
        viewers.loaded(refresh, rows.as_ref());
        assert_eq!(viewers.context(viewer, &detail).unwrap(), expected, "{bad}");
        assert!(rows.is_none(), "{bad}");
        assert_eq!(viewers.ready(viewer), Some(Ready::Cached));
    }
    for empty in [json!({}), json!({"items":null}), json!({"items":[]})] {
        assert_eq!(parsed_settings(&empty), Some(json!({})));
    }
    let clear = viewers.load(viewer).unwrap();
    viewers.loaded(clear, parsed_settings(&json!({"items":[]})).as_ref());
    assert_eq!(viewers.context(viewer, &detail).unwrap(),
        json!({"preferredLanguage":null,"showForced":true,"mode":null}));
}

#[test]
fn effective_requests_keep_tv_scope_encoding_order_and_absent_values() {
    let get = effective_request("d", &["playback.preferred_quality", "ui.title_art", "ui.title_art", "A +~"]);
    assert_eq!(get, json!({
        "path":"/settings/values/effective?keys=playback.preferred_quality&keys=ui.title_art&keys=A+%2B%7E",
        "headers":{"X-Silo-Client-Family":"tv","X-Silo-Device-Id":"d"}
    }));
    let rows = parsed_settings(&json!({"items":[
        {"key":"k","value":12}, {"key":"k","value":null,"source":"profile_device","suggested_values":["fr"]},
        {"key":"missing"}
    ]})).unwrap();
    assert_eq!(rows["k"], json!({"key":"k","value":null,"source":"profile_device","suggested_values":["fr"]}));
    assert!(rows["missing"].get("value").is_none());

    let mut who = session();
    who["profileId"] = json!("p /+é");
    let field = json!({"key":"a/b!","allowed_scopes":["profile_client","profile_device","profile"]});
    let put = setting_change(&who, "d", &field, Some(&json!("720p"))).unwrap();
    assert_eq!(put["path"], "/settings/values/a%2Fb!?scope=profile&profile_id=p+%2F%2B%C3%A9");
    assert_eq!(body(&put), json!({"value":"720p"}));
    assert_eq!(put["headers"], get["headers"]);
    assert!(setting_change(&who, "d", &json!({"allowed_scopes":[{"scope":"profile"}]}), None).is_err());
    let partial = json!({"key":"k","allowed_scopes":["profile_client","profile_device"]});
    assert_eq!(setting_change(&json!({}), "d", &partial, None).unwrap()["path"],
        "/settings/values/k?scope=profile_device&device_id=d");
}

#[test]
fn explicit_null_is_a_put_and_only_a_settings_delete_accepts_404() {
    let who = session();
    for key in ["playback.max_bitrate_kbps", "playback.subtitle_language"] {
        let put = scoped_change(&who, "a /+", key, Scope::Device, Some(&Value::Null));
        assert_eq!(put["path"], format!("/settings/values/{key}?scope=profile_device&profile_id=home&device_id=a+%2F%2B"));
        assert_eq!(put["method"], "PUT");
        assert_eq!(body(&put), json!({"value":null}));
        assert!(!change_succeeded(&put, 404));
        let clear = scoped_change(&who, "a /+", key, Scope::Device, None);
        assert_eq!(clear["path"], put["path"]);
        assert!(clear.get("body").is_none());
        assert_eq!(clear["method"], "DELETE");
        assert!(change_succeeded(&clear, 404));
        assert!(!change_succeeded(&clear, 403));
    }
    for (key, value) in KEYS.into_iter().zip([json!("en"), json!("always"), json!(false)]) {
        assert!(is_preference_key(key));
        let request = scoped_change(&who, "tv", key, Scope::Device, Some(&value));
        assert_eq!(body(&request)["value"], value);
        assert_eq!(scoped_change(&who, "tv", key, Scope::Device, None)["method"], "DELETE");
    }
    assert!(!is_preference_key("playback.audio_language"));
}

#[test]
fn account_capabilities_and_profile_overlay_take_only_their_own_fields() {
    assert_eq!(account_role(&json!({"role":"owner","user":{"role":"user"}})), "owner");
    assert_eq!(account_role(&json!({"role":"","user":{"role":"guest"}})), "guest");
    assert!(!metadata_ai_available(&json!({"state":"available"})));
    assert!(!metadata_ai_available(&json!({"state":"available","on_view":"off"})));
    let config = json!({"enabled":true});
    for source in ["profile", "profile_device", "default"] {
        let rows = json!({"ui.card_overlays_enabled":{"source":source,"value":false}});
        assert_eq!(card_overlay_settings(&rows, &config)["enabled"], source != "profile");
    }
    assert_eq!(card_overlay_settings(&json!({}), &json!({"enabled":false}))["enabled"], false);
}

#[test]
fn malformed_local_records_legacy_direct_play_and_concurrent_native_edits() {
    let mut store = Store::default();
    for raw in ["", "bad", "null", "[]", "false", "42"] {
        store.set(LOCAL_SETTINGS_STORAGE.into(), raw.into());
        assert_eq!(local_values(&store), json!({}));
        assert_eq!(local_direct_play(&store), "auto");
        assert_eq!(local_force_audio_passthrough(&store), "auto");
        assert!(local_subtitles_after_skip_back(&store));
    }
    let initial = json!({"player.direct_play_only":true,"player.force_audio_passthrough":"unknown","x":null});
    store.set(LOCAL_SETTINGS_STORAGE.into(), initial.to_string());
    assert_eq!(local_direct_play(&store), "only");
    assert_eq!(local_force_audio_passthrough(&store), "off");
    assert_eq!(read_local_setting(&store, "x"), Some(Value::Null));
    assert_eq!(read_local_setting(&store, "absent"), None);
    set_local_direct_play(&mut store, "prefer");
    let mut native = local_values(&store);
    native["player.audio_sync_ms"] = json!(31);
    store.set(LOCAL_SETTINGS_STORAGE.into(), native.to_string());
    set_local_subtitles_after_skip_back(&mut store, false);
    for mode in ["dts", "dts_truehd", "off", "auto"] {
        set_local_force_audio_passthrough(&mut store, mode);
        assert_eq!(local_force_audio_passthrough(&store), mode);
    }
    assert_eq!(local_direct_play(&store), "prefer");
    assert!(!local_subtitles_after_skip_back(&store));
    assert_eq!(local_values(&store)["player.audio_sync_ms"], 31);
    update_local(&mut store, [("x", Some(Value::Null)), ("player.direct_play", Some(Value::Null))]);
    assert_eq!(read_local_setting(&store, "x"), Some(Value::Null));
    assert_eq!(local_direct_play(&store), "only");
    update_local(&mut store, [("x", None)]);
    assert_eq!(read_local_setting(&store, "x"), None);
}

#[test]
fn failed_flush_keeps_settings_for_retry_and_reopen() {
    let dir = std::env::temp_dir().join(format!("luge-prefs-retry-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let file = dir.join("prefs");
    let open = || Store::open(vec![file.clone()]);
    let mut store = open();
    set_local_direct_play(&mut store, "only");
    store.save();
    let block = dir.join("prefs.new");
    std::fs::create_dir(&block).unwrap();
    set_local_direct_play(&mut store, "prefer");
    set_reduce_motion(&mut store, true);
    store.save();
    assert_eq!(local_direct_play(&open()), "only");
    assert_eq!(local_direct_play(&store), "prefer");
    std::fs::remove_dir(block).unwrap();
    store.save();
    assert_eq!(local_direct_play(&open()), "prefer");
    assert!(motion_reduced(&open()));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn remote_device_answers_win_except_for_client_local_or_missing_definitions() {
    let hdr = "player.hdr_enabled";
    let rewind = "player.resume_rewind_seconds";
    let definitions = [
        json!({"key":hdr,"allowed_scopes":["profile_device"],"default_value":true}),
        json!({"key":rewind,"allowed_scopes":["client_local"],"default_value":7}),
        json!({"key":"local","persistence":"client_local","default_value":false}),
        json!({"key":"player.native_player","allowed_scopes":["profile_device"]}),
    ];
    let mut values = json!({});
    add_device_values(&mut values, &definitions, &json!({}), &[rewind, hdr, "local"]);
    assert_eq!(values[rewind], 7);
    assert_eq!(values[hdr], true);
    assert_eq!(values["local"], false);
    assert!(values.get("player.native_player").is_none());
    let stored = json!({"player.hdr_enabled":false,"player.resume_rewind_seconds":0,"player.force_dv_profile7":true});
    add_device_values(&mut values, &definitions, &stored, &[rewind,hdr]);
    assert_eq!(values[rewind], 0);
    assert_eq!(values[hdr], true);
    assert_eq!(values["player.force_dv_profile7"], true);
    add_device_values(&mut values, &[], &stored, &[hdr]);
    assert_eq!(values[hdr], false);
    assert_eq!(values["player.dv_profile7_hdr10_fallback"], false);
    assert_eq!(values["player.dolby_vision_enabled"], true);
}

#[test]
fn local_flags_saved_delays_and_profile_palettes_remain_isolated() {
    let mut store = Store::default();
    assert!(!audio_guidance_on());
    set_reduce_motion(&mut store, true);
    assert!(motion_reduced(&store));
    set_reduce_motion(&mut store, false);
    assert!(store.get("luge-reduce-motion-v1").is_none());
    assert_eq!(screensaver_minutes(&store), 5);
    for minutes in [2, 5, 10, 15, 30, 0] {
        set_screensaver_minutes(&mut store, minutes);
        assert_eq!(screensaver_minutes(&store), minutes);
    }
    set_screensaver_minutes(&mut store, 7);
    assert_eq!(screensaver_label(screensaver_minutes(&store)), "Off");
    // Existing profiles may still carry one of the original palette values.
    const ACCENT_PRESETS: [(&str, &str); 8] = [
        ("Teal", "#2dd4bf"), ("Blue", "#3b82f6"), ("Purple", "#a855f7"), ("Pink", "#ec4899"),
        ("Red", "#ef4444"), ("Orange", "#f97316"), ("Gold", "#eab308"), ("Green", "#22c55e"),
    ];
    for (_, colour) in ACCENT_PRESETS {
        set_profile_accent_choice(&mut store, "a", "palette", colour);
        assert_eq!(profile_accent_choice(&store, "a", Some("palette")), colour);
    }
    store.set("luge-accent-v1".into(), json!({"a":"#ABCdef"}).to_string());
    assert_eq!(cached_accent(&store,"a").as_deref(), Some("#abcdef"));
    set_profile_accent_choice(&mut store, "a", "p", "#ABCDEF");
    set_profile_accent_choice(&mut store, "a", "q", "none");
    set_profile_accent_choice(&mut store, "b", "p", "#123456");
    assert_eq!(profile_accent_choice(&store, "a", Some("p")), "#abcdef");
    // Exercise sign-out against the real stored palette and caption key.
    set_subtitle_matches_device(&mut store, Some("p"), true);
    let mut registry = crate::runtime::account::Registry::default();
    let cleanup = registry.forget_account_data(&mut store, "a", "viewer", &["p"]).unwrap();
    assert_eq!(cleanup, crate::runtime::account::Cleanup::ForgetHomeRails);
    assert!(store.get("silo.subtitleMatchesDevice.p").is_none());
    assert_eq!(screensaver_minutes(&store), 0);
    assert_eq!(profile_accent_choice(&store, "a", Some("p")), "server");
    assert_eq!(profile_accent_choice(&store, "a", Some("q")), "none");
    assert_eq!(profile_accent_choice(&store, "b", Some("p")), "#123456");
    set_profile_accent_choice(&mut store, "b", "p", "#abc");
    assert_eq!(profile_accent_choice(&store, "b", Some("p")), "server");
}

#[test]
fn original_language_distinguishes_profile_and_device_across_revisions() {
    for revision in [None, Some(8), Some(9), Some(34), Some(35)] {
        for device_override in [false, true] {
            let context = AudioLanguage { revision, unset_label:Some("Unset"), device_override };
            let modern = revision == Some(35);
            let tagged = revision != Some(8) && (!modern || device_override);
            let expected = if tagged { json!("x-silo-original") } else { Value::Null };
            for raw in ["original","OriginalLanguage"," X-SILO-ORIGINAL "] {
                assert_eq!(context.picker_value(&json!(raw)), expected);
                assert_eq!(context.special_label(&json!(raw)).as_deref(), Some("Original language"));
            }
            assert_eq!(context.special_label(&Value::Null).as_deref(), Some(if modern { "Original language" } else { "Unset" }));
            assert_eq!(context.picker_value(&Value::Null), if modern { expected } else { Value::Null });
            assert_eq!(context.picker_value(&json!("fr")), "fr");
            assert!(context.special_label(&json!("fr")).is_none());
        }
    }
    assert_eq!(AudioLanguage::default().lead_choices()[0]["label"], "No preference");
    let older = AudioLanguage { revision: Some(34), ..AudioLanguage::default() };
    assert_eq!(older.special_label(&Value::Null).as_deref(), Some("No preference"));
}

#[test]
fn settings_modes_preserve_legacy_switches_write_order_and_sleep() {
    for mode in ["autoplay", "ask", "off"] {
        let writes = next_episode_writes(mode, true);
        assert_eq!(writes[0].0, "playback.next_up_enabled");
        assert_eq!(writes[1].0, "playback.auto_play_next");
        assert_eq!(next_episode_mode(writes[0].1, writes[1].1, true), mode);
    }
    assert_eq!(next_episode_writes("ask", false), vec![("playback.auto_play_next", false)]);
    assert_eq!(next_episode_mode(false, true, false), "autoplay");
    for mode in ["off", "once", "loop"] {
        let writes = theme_music_writes(mode, true);
        assert_eq!(theme_music_mode(writes[0].1, writes[1].1), mode);
    }
    assert_eq!(theme_music_writes("once", false), vec![("ui.theme_music_enabled",true)]);
    assert_eq!(next_segment(3, 4), 0);
    assert_eq!(next_segment(1, 0), 0);
    assert_eq!(sleep_choice_label(None), "Off");
    assert_eq!(sleep_choice_label(Some(&json!("end"))), "When this episode ends");
    assert_eq!(sleep_choice_label(Some(&json!(SLEEP_MINUTES[3]))), "60 min");
}

#[test]
fn sparse_brightness_replaces_a_scope_and_never_changes_opacity() {
    assert_eq!(parse_brightness(&json!({"hdr":63})), json!({"hdr":63,"sdr":100,"dolbyVision":100}));
    let input = json!({"sdr":-1,"hdr":42.5,"dolbyVision":110});
    assert_eq!(parse_brightness(&json!(input.to_string())), json!({"sdr":10,"hdr":43,"dolbyVision":100}));
    assert!(is_default_brightness(&parse_brightness(&json!("bad"))));
    assert_eq!(brightness_choices(63.0), vec![100,90,80,70,63,60,50,40,30,20,10]);
    assert_eq!(brightness_choices(60.0).len(), 10);
    assert_eq!(dimmed_rgba("#ff00ff",50.0,65.0), "rgba(128,0,128,0.65)");
    assert_eq!(subtitle_brightness(None)["known"], false);
    let rows = json!({"playback.subtitle_brightness":{"source":"device","value":null}});
    let brightness = subtitle_brightness(Some(&rows));
    assert_eq!(brightness["known"], true);
    assert_eq!(brightness["deviceOnly"], true);
    assert!(is_default_brightness(&brightness["value"]));
    let clear = brightness_change(&session(),"d",None,true);
    assert_eq!(clear["path"], "/settings/values/playback.subtitle_brightness?scope=profile_device&profile_id=home&device_id=d");
}

#[test]
fn appearance_parsing_and_revision_belong_to_each_editor() {
    let source = json!({"fontSize":"xxlarge","fontFamily":" Avenir Next ","fontColor":"#FFEE00",
        "textOpacity":63,"textOutline":true,"position":"lower-third","backgroundOpacity":40,"unknown":7});
    let look = parse_appearance(&json!(source.to_string()));
    assert_eq!(look["fontFamily"], "Avenir Next");
    assert_eq!(look["fontColor"], "#ffee00");
    assert_eq!(look["position"], "lower-third");
    assert_eq!(look["backgroundOpacity"], 40);
    assert!(look.get("unknown").is_none());
    assert_eq!(parse_appearance(&json!({"textOutline":"no","fontSize":"x","fontColor":"red"})), default_appearance());
    assert_eq!(parse_appearance(&json!("bad"))["backgroundStyle"], "shadow");
    let low = parse_appearance(&json!({"textOpacity":0,"backgroundOpacity":-1}));
    assert_eq!(low["textOpacity"], 1);
    assert_eq!(low["backgroundOpacity"], 0);
    assert_eq!(choice_label("textOpacity",&json!(63)), "63%");
    assert_eq!(choice_label("fontSize",&json!("xxlarge")), "2XL");
    let steps = appearance_choices("textOpacity",&json!(63));
    assert_eq!(steps[12]["value"], 63);
    assert_eq!(steps.len(), 21);
    let old = appearance_change(&session(),"tv",Some(&look),Some(13),false);
    let new = appearance_change(&session(),"tv",Some(&look),Some(14),true);
    assert!(body(&old)["value"].get("textOpacity").is_none());
    assert_eq!(new["path"], "/settings/device/subtitle-appearance");
    assert_eq!(serde_json::from_str::<Value>(body(&new)["value"].as_str().unwrap()).unwrap(), look);
    assert_eq!(body(&appearance_change(&session(),"tv",Some(&look),None,false))["value"],look);
    assert_eq!(appearance_change(&session(),"tv",None,None,true)["method"],"DELETE");
}

// captions.test.cjs
#[test]
fn unavailable_bridge_preserves_saved_match_and_app_dimming() {
    let mut store = Store::default();
    set_subtitle_matches_device(&mut store, Some("p"), true);
    assert!(!subtitle_matches_device(&store, Some("p"), false));
    assert!(!subtitle_matches_device(&store, Some("q"), true));
    assert_eq!(store.get("silo.subtitleMatchesDevice.p").as_deref(), Some("1"));
    let levels = json!({"sdr":90,"hdr":70,"dolbyVision":60});
    let extras = caption_extras(&json!({"fontSize":"small"}),&levels,None);
    assert_eq!(extras["bright"], levels);
    assert_eq!(extras["look"]["fontSize"], "small");
    set_subtitle_matches_device(&mut store, None, false);
    assert_eq!(store.get("silo.subtitleMatchesDevice.").as_deref(), Some("0"));
}

#[test]
fn matching_device_handles_partial_and_denied_replies_without_app_dimming() {
    let mut store = Store::default();
    set_subtitle_matches_device(&mut store, Some("p"), true);
    assert!(subtitle_matches_device(&store, Some("p"), true));
    let base = default_appearance();
    assert_eq!(device_caption_request()["params"]["keys"].as_array().unwrap().len(), 6);
    let partial = json!({"settings":{"captionTextColor":"yellow","captionBgOpacity":"transparent"}});
    let merged = device_appearance(&base, &partial);
    assert_eq!(merged["fontSize"], base["fontSize"]);
    assert_eq!(merged["fontColor"], "#facc15");
    assert_eq!(merged["backgroundStyle"], "none");
    let denied = json!({"returnValue":false,"settings":{"captionTextColor":"yellow"}});
    assert_eq!(device_appearance(&base,&denied), base);
    let missing = caption_extras(&base,&Value::Null,Some(&Value::Null));
    assert_eq!(missing["look"],base);
    assert!(missing.get("bright").is_none());
    let reply = json!({"settings":{"captionSize":"large","captionTextColor":"yellow","captionBgOpacity":"transparent",
        "captionTextOpacity":"translucent","captionEdgeType":"raised"}});
    let extras = caption_extras(&base,&Value::Null,Some(&reply));
    assert_eq!(extras["look"]["fontSize"],"xlarge");
    assert_eq!(extras["look"]["fontColor"],"#facc15");
    assert_eq!(extras["look"]["textOpacity"],60);
    assert_eq!(extras["look"]["backgroundStyle"],"none");
    assert_eq!(extras["look"]["textOutline"],true);
    assert!(extras.get("bright").is_none());
}

// options.test.cjs
#[test]
fn aliases_dialects_and_server_tags_use_distinct_rules() {
    for (tag, name) in [
        ("fre","French"),("fra","French"),("por_BR","Brazilian Portuguese"),("pt-BR","Brazilian Portuguese"),
        ("chi_Hant","Traditional Chinese"),("en_IN","English (IN)"),("tl","Tagalog"),("yue","Cantonese"),
        ("und",""),("Undetermined",""),("eng_US","American English"),("klingon","Klingon"),("xyz","XYZ"),
    ] { assert_eq!(language_display_name(tag),name); }
    assert_eq!(language_name("und"),"und");
    assert_eq!(language_base(" GER_DE ").as_deref(),Some("de"));
    for tag in ["und","und-US","zxx","mis","mul","en-","eng-123456789","French","x","a-b","a b"] {
        assert_eq!(server_language_tag(tag),"");
    }
    for (raw, expected) in [(" por_BR ","por-br"),("X-test","x-test"),("i-klingon","i-klingon"),("FR","fr")] {
        assert_eq!(server_language_tag(raw),expected);
    }
}

#[test]
fn subtitle_and_sound_labels_filter_releases_keep_qualifiers_and_dont_change_tracks() {
    let file = file();
    assert_eq!(audio_choice_label(&file["audio_tracks"][0],0),"German · DTS-HD · Default");
    assert_eq!(audio_choice_label(&file["audio_tracks"][1],1),"Japanese · TrueHD · 7.1");
    assert_eq!(audio_choice_label(&json!({"language":"und","codec":null}),1),"Track 2");
    let audio = json!({"language":"eng","title":"English (ENG) Dolby True-HD 7.1 JOC","codec":"truehd",
        "layout":"7.1(side)","profile":"Atmos"});
    assert_eq!(audio_choice_label(&audio,0),"English · Atmos · TrueHD · 7.1");
    assert_eq!(audio["title"],"English (ENG) Dolby True-HD 7.1 JOC");
    let track = json!({"combined_index":2,"language":"eng","label":"English Signs Forced Closed Captions",
        "codec":"subrip","forced":true,"source":"downloaded","default":true});
    assert_eq!(inventory_labels(&track),json!({"name":"English","second":"Signs","flags":"Forced · SDH",
        "detail":"SRT · Forced · SDH · Default · Downloaded"}));
    assert_eq!(inventory_labels(&json!({"combined_index":2}))["name"],"Track 3");
    assert_eq!(subtitle_row_detail(&json!({"external":true,"codec":null,"language":"ga"})),"External");
    for title in ["path/movie.srt","Movie.1080p.WEB-DL","Title BluRay","Movie.x265"] {
        assert_eq!(subtitle_labels(&json!({"title":title,"language":"fr"}),0)["second"],"");
    }
    let raw = json!({"language":"fr","title":"Français · Commentaire","codec":"aac","channels":2});
    assert_eq!(audio_choice_label(&raw,0),"French · Français Commentaire · AAC · Stereo");
}

#[test]
fn format_labels_show_original_video_and_sound() {
    for (codec, profile, name) in [
        ("dca", "DTS:X", "DTS:X"), ("dts", "MA", "DTS-HD"), ("dts", "", "DTS"),
        ("true_hd", "", "TrueHD"), ("E-AC-3", "", "EAC3"), ("ec3","","EAC3"), ("ac3","","AC3"),
    ] { assert_eq!(audio_codec(codec,profile),name); }
    for (codec, name) in [
        ("hdmv_pgs_subtitle","PGS"), ("sup","PGS"), ("subrip","SRT"), ("dvd_subtitle","VobSub"),
        ("dvb_subtitle","DVB"), ("webvtt","WebVTT"), ("mov_text","TX3G"), ("ass","ASS")
    ] { assert_eq!(subtitle_format(codec),name); }
    assert_eq!(version_short_label(&file()),"4K · DV · TrueHD");
    assert_eq!(version_short_label(&json!({"file_id":12})),"File 12");
    assert_eq!(version_short_label(&json!({"codec_video":"h265","video_tracks":[{"hdr10_plus":true}]})), "HEVC · HDR10+");
    assert_eq!(version_short_label(&json!({"resolution":"UHD","video_tracks":[{"codec":"avc","color_transfer":"smpte2084"}]})), "4K · H264 · HDR");
}

#[test]
fn preview_and_dress_share_manual_audio_and_combined_subtitle_candidates() {
    let mut viewers = Viewers::default();
    let viewer = viewers.viewer(&session()).unwrap();
    let detail = watch();
    let file = &detail["versions"][0];
    let input = viewers.auto_input(viewer,&detail,file,Some(6)).unwrap();
    let context = viewers.context(viewer,&detail);
    assert_eq!(input,auto_subtitle_input(context,file,Some(6)).unwrap());
    assert_eq!(input["for"],json!({"preferredLanguage":"en","mode":"always","showForced":true,"audioLanguage":"jpn"}));
    assert_eq!(combined_subtitle_indexes(super::list(&file["subtitle_tracks"])),vec![2,3,0,1]);
    assert_eq!(input["tracks"][1]["unplayable"],true);
    assert_eq!(input["tracks"][0]["hearingImpaired"],true);
    assert!(input["tracks"][1].get("hearingImpaired").is_none());
    assert_eq!(input["tracks"][2]["source"],"external");
    let index = auto_subtitle_index(Some(&input),&json!(2));
    assert_eq!(index,Some(2));
    assert_eq!(auto_subtitle_index(Some(&input),&json!(3)),Some(-1));
    assert_eq!(auto_subtitle_index(Some(&input),&Value::Null),Some(-1));
    assert_eq!(auto_subtitle_index(None,&Value::Null),None);
    let summary = choice_summary(Some(file),&json!({"audioIndex":6}),index);
    assert_eq!(summary,json!({"version":"Auto · 4K · DV · TrueHD","audio":"Japanese · TrueHD · 7.1",
        "subtitles":"Auto · English · SDH"}));
    assert_eq!(choice_summary(Some(file),&json!({"subtitleIndex":0}),index)["subtitles"],"Brazilian Portuguese");
    assert_eq!(choice_summary(Some(file),&json!({}),Some(-1))["subtitles"],"Auto · None");
    assert_eq!(choice_summary(None,&json!({"subtitleOff":true}),None)["subtitles"],"Off");
}

#[test]
fn integral_float_audio_ids_match_manual_preview_and_effective_language() {
    let mut file = file();
    file["audio_tracks"][1]["index"] = json!(6.0);
    let original = file.clone();
    let context = json!({"preferredLanguage":"en","mode":"always","showForced":true});
    let input = auto_subtitle_input(Some(context), &file, Some(6)).unwrap();
    assert_eq!(input["for"]["audioLanguage"], "jpn");
    for audio in [json!(6), json!(6.0)] {
        let summary = choice_summary(Some(&file), &json!({"audioIndex":audio}), None);
        assert_eq!(summary["audio"], "Japanese · TrueHD · 7.1");
    }
    assert_eq!(file, original);
    file["effective_audio_track_index"] = json!(6.0);
    assert_eq!(start_audio_language(&file, None), Some(json!("jpn")));
    assert_eq!(audio_preference("s", &file["audio_tracks"][1], &json!(1.0))["index"], 1);
}

#[test]
fn malformed_audio_ids_never_alias_a_row_or_saturate_an_ordinal() {
    let mut file = file();
    let unsafe_id = 9_007_199_254_740_992_i64;
    for bad in [json!(1.5), json!("1"), json!(true), json!(-1), json!(unsafe_id), json!(1e30)] {
        file["audio_tracks"][1]["index"] = bad.clone();
        for id in [1, -1, unsafe_id] {
            assert_eq!(start_audio_language(&file, Some(id)), Some(json!("deu")), "{bad}");
            assert_eq!(choice_summary(Some(&file), &json!({"audioIndex":id}), None)["audio"], "Auto");
        }
        assert_eq!(audio_preference("s", &file["audio_tracks"][1], &bad)["index"], -1);
    }
    file["audio_tracks"][1]["index"] = Value::Null;
    assert_eq!(start_audio_language(&file, Some(1)), Some(json!("jpn")));
    file["audio_tracks"][1].as_object_mut().unwrap().remove("index");
    assert_eq!(start_audio_language(&file, Some(1)), Some(json!("jpn")));
}

#[test]
fn manual_language_beats_effective_language_and_unknown_tracks_keep_their_ids() {
    let mut file = file();
    assert_eq!(start_audio_language(&file,None),Some(json!("deu")));
    file["effective_audio_track_index"] = json!(6);
    assert_eq!(start_audio_language(&file,None),Some(json!("jpn")));
    file["effective_audio_language"] = json!(" fr ");
    assert_eq!(start_audio_language(&file,None),Some(json!("fr")));
    assert_eq!(start_audio_language(&file,Some(4)),Some(json!("deu")));
    file["audio_tracks"] = json!([{},{"language":null}]);
    assert_eq!(start_audio_language(&file,Some(0)),None);
    assert_eq!(start_audio_language(&file,Some(1)),Some(Value::Null));
    let external = json!({"index":17,"external":true,"codec":null,"language":"ga"});
    let tracks = [external.clone(),json!({"index":17}),external];
    assert_eq!(combined_subtitle_indexes(&tracks),vec![0,2,1]);
    let rows = catalog_auto_subtitle_candidates(&tracks);
    assert_eq!(rows[0]["unplayable"],false);
    assert_eq!(rows[0].get("codec"),Some(&Value::Null));
    assert!(rows[1].get("codec").is_none());
    assert_eq!(rows[1]["unplayable"],true);
    assert_eq!(rows[2]["selectionIndex"],1);
}

#[test]
fn explicit_picks_keep_probe_signatures_and_omit_forced_profile_overrides() {
    let track = json!({"language":" por_BR ","external":true,"embedded_title":" Signs ","title":"  ","codec":" srt "});
    let choice = catalog_choice(Some(&track),0);
    assert_eq!(choice,json!({
        "subtitle_language":"por-br","subtitle_track_index":0,"subtitle_mode":"always",
        "track_signature":{"language":"por_BR","source":"external","label":"Signs","codec":"srt",
            "forced":false,"hearing_impaired":false}
    }));
    let unknown = catalog_choice(Some(&json!({"language":"Unknown language","codec":null})),-5);
    assert_eq!(unknown["subtitle_language"],"");
    assert_eq!(unknown["track_signature"]["language"],"Unknown language");
    assert!(unknown["track_signature"].get("codec").is_none());
    assert_eq!(unknown["subtitle_track_index"],0);
    assert_eq!(inventory_choice(Some(&json!({"combined_index":2,"label":null})))["track_signature"],json!({"label":null}));
    assert_eq!(catalog_choice(None,7),json!({"subtitle_track_index":-1,"subtitle_mode":"off","subtitle_language":""}));
    let audio = &file()["audio_tracks"][1];
    let save = audio_preference("s/1",audio,&json!(1));
    assert_eq!(save["index"],1);
    assert_eq!(save["track"]["index"],6);
    assert_eq!(audio_preference("s/1",audio,&json!(1.5))["index"],-1);
    let choices = json!({"fileId":8,"audioIndex":6,"subtitleIndex":0,"subtitleOff":false,"sleep":30});
    assert_eq!(change_version(&choices,Some(&json!(10))),json!({"fileId":10,"sleep":30,"subtitleOff":false}));
}

#[test]
fn ordered_writes_restore_last_success_and_only_newer_watch_reads_can_replace_it() {
    let mut state = Viewers::default();
    let viewer = state.viewer(&session()).unwrap();
    let mut detail = watch();
    let choice = inventory_choice(Some(&json!({"combined_index":7,"source":"embedded","language":"fr",
        "label":"Signs","forced":true,"codec":"ass","hearing_impaired":false})));
    let write = state.remember(viewer,"s/1",Some(choice.clone())).unwrap();
    assert_eq!(write.request["path"],"/subtitle-prefs/s%2F1");
    assert_eq!(body(&write.request),choice);
    assert_eq!(state.profile_language(viewer,&detail).as_deref(),Some("fr"));
    assert!(state.remember(viewer,"s/1",None).is_none());
    assert!(state.context(viewer,&detail).is_none());
    let delete = state.completed(write.clone(),Some(25.0)).unwrap();
    assert_eq!(delete.request["method"],"DELETE");
    assert!(delete.request.get("body").is_none());
    assert!(!change_succeeded(&delete.request, 404));
    assert!(state.completed(write,Some(28.0)).is_none());
    assert!(state.completed(delete,None).is_none());
    detail["readAt"] = json!(25);
    assert_eq!(state.profile_language(viewer,&detail).as_deref(),Some("fr"));
    assert_eq!(state.context(viewer,&detail).unwrap()["signature"]["label"],"Signs");
    detail["readAt"] = json!(26);
    assert_eq!(state.profile_language(viewer,&detail).as_deref(),Some("en"));

    let off = state.remember(viewer,"s/1",Some(inventory_choice(None))).unwrap();
    assert_eq!(body(&off.request),json!({"subtitle_language":"","subtitle_track_index":-1,"subtitle_mode":"off"}));
    assert_eq!(state.context(viewer,&detail).unwrap()["mode"],"off");
    assert!(state.remember(viewer,"s/1",None).is_none());
    state.forget();
    let next = state.viewer(&session()).unwrap();
    assert!(state.completed(off,Some(29.0)).is_none());
    assert!(state.remember(viewer,"s/1",None).is_none());
    assert_eq!(state.profile_language(next,&detail).as_deref(),Some("en"));
}

#[test]
fn auto_clears_the_entire_stale_series_context_and_failure_still_releases_queue() {
    let mut state = Viewers::default();
    let viewer = state.viewer(&session()).unwrap();
    let read = state.load(viewer).unwrap();
    state.loaded(read,Some(&json!({"playback.subtitle_language":{"value":"de"},
        "playback.subtitle_mode":{"value":"auto"},"playback.show_forced_subtitles":{"value":false}})));
    let mut detail = watch();
    detail["effective_subtitle_track_signature"] = json!({"label":"old"});
    detail["effective_show_forced_subtitles"] = json!(true);
    let first = state.remember(viewer,"s/1",Some(catalog_choice(None,-1))).unwrap();
    assert!(state.context(viewer,&detail).unwrap().get("signature").is_none());
    assert!(state.remember(viewer,"s/1",None).is_none());
    let delete = state.completed(first,None).unwrap();
    state.completed(delete,Some(3.0));
    assert_eq!(state.context(viewer,&detail).unwrap(), json!({"preferredLanguage":"de","mode":"auto","showForced":false}));
    detail["readAt"] = json!(4);
    assert_eq!(state.context(viewer,&detail).unwrap()["signature"]["label"],"old");
}

#[test]
fn settings_read_order_failure_forget_and_blank_watch_language() {
    let mut state = Viewers::default();
    let viewer = state.viewer(&session()).unwrap();
    let detail = json!({"content_id":"e"});
    assert!(state.context(viewer,&detail).is_none());
    let Some(Ready::Load(old)) = state.ready(viewer) else { panic!("expected first load") };
    assert_eq!(state.ready(viewer),Some(Ready::Wait(old)));
    assert_eq!(READY_TIMEOUT_MS,1000);
    let new = state.load(viewer).unwrap();
    let values = |lang: &str| json!({"playback.subtitle_language":{"value":lang}});
    state.loaded(new,Some(&values(" de ")));
    state.loaded(old,Some(&values("fr")));
    let refresh = state.load(viewer).unwrap();
    state.loaded(refresh,None);
    assert_eq!(state.ready(viewer),Some(Ready::Cached));
    assert_eq!(state.profile_language(viewer,&detail).as_deref(),Some("de"));
    let blank = json!({"effective_subtitle_language":" "});
    assert_eq!(state.profile_language(viewer,&blank),None);
    assert_eq!(state.context(viewer,&blank).unwrap()["preferredLanguage"],"");
    assert_eq!(state.context(viewer,&json!({"effective_subtitle_language":null})).unwrap()["preferredLanguage"],"de");
    let late = state.load(viewer).unwrap();
    state.forget();
    let next = state.viewer(&session()).unwrap();
    state.loaded(late,Some(&values("pt")));
    assert!(state.context(next,&detail).is_none());
    let read = state.load(next).unwrap();
    state.loaded(read,Some(&values("  ")));
    assert_eq!(state.context(next,&detail).unwrap()["preferredLanguage"],Value::Null);
}

#[test]
fn profiles_and_identical_temporary_sessions_have_independent_lanes() {
    let mut state = Viewers::default();
    let local = state.viewer(&session()).unwrap();
    assert_eq!(state.viewer(&session()),Some(local));
    let choice = catalog_choice(Some(&json!({"language":"fr"})),0);
    let detail = watch();
    let _write = state.remember(local,"s/1",Some(choice)).unwrap();
    for key in ["serverUrl","userId","profileId"] {
        let mut other = session();
        other[key] = json!("other");
        let viewer = state.viewer(&other).unwrap();
        assert_eq!(state.profile_language(viewer,&detail).as_deref(),Some("en"));
    }
    let mut loan = session();
    loan["temporary"] = json!({});
    let a = state.viewer(&loan).unwrap();
    let b = state.viewer(&loan).unwrap();
    assert_ne!(a,b);
    let read = state.load(a).unwrap();
    state.loaded(read,Some(&json!({"playback.subtitle_language":{"value":"it"}})));
    assert!(matches!(state.ready(a),Some(Ready::Load(_))));
    assert_eq!(state.profile_language(a,&json!({})).as_deref(),Some("it"));
    assert_eq!(state.profile_language(b,&json!({})),None);
    assert_eq!(state.profile_language(local,&detail).as_deref(),Some("fr"));
    state.end_loan(a);
    assert!(state.ready(a).is_none());
}

// playback.test.cjs
#[test]
fn late_resolution_does_not_cap_another_viewer_or_change_original_tracks() {
    let mut quality = Resolution::default();
    let old = quality.begin();
    quality.forget();
    let rows = json!({"playback.preferred_quality":{"value":"1080p"}});
    quality.loaded(old,Some(&rows));
    assert_eq!(quality.cap(),2160);
    quality.loaded(quality.begin(),Some(&rows));
    assert_eq!(quality.cap(),1080);
    quality.loaded(quality.begin(),None);
    assert_eq!(quality.cap(),1080);
    quality.forget();
    assert_eq!(quality.cap(),2160);
    assert_eq!(preferred_resolution(&json!("up to 4320P")),2160);
    assert_eq!(preferred_resolution(&json!("720p")),720);
    let mut detail = watch();
    detail["user_data"] = json!({"last_file_id":10});
    let request = version_input(&detail,&json!({"fileId":8}),quality.cap()).unwrap();
    assert_eq!(request["watch"]["user_data"]["last_file_id"],10);
    assert_eq!(request["choices"]["fileId"],8);
    assert!(request["watch"]["versions"][0].get("audio_tracks").is_none());
    let source = selected_version(&detail,&json!("8")).unwrap();
    assert!(std::ptr::eq(source,&detail["versions"][0]));
    assert_eq!(source["audio_tracks"][0]["codec"],"dts");
    assert_eq!(source["audio_tracks"][1]["codec"],"truehd");
    assert!(version_input(&json!({"versions":[]}),&json!({}),2160).is_none());
}

#[test]
fn the_packaged_manifest_keeps_local_defaults_and_remote_mirrors_distinct() {
    let contract: Value = serde_json::from_str(include_str!("../../../settings-contract.json")).unwrap();
    let definitions = contract["definitions"].as_array().unwrap();
    let rewind = "player.resume_rewind_seconds";
    let hdr = "player.hdr_enabled";
    let mut resolved = json!({});
    add_device_values(&mut resolved, definitions, &json!({}), &[rewind, hdr]);
    assert_eq!(resolved[rewind], 7);
    assert_eq!(resolved[hdr], true);
    let local = json!({(rewind):0, (hdr):false, "player.force_dv_profile7":true});
    add_device_values(&mut resolved, definitions, &local, &[rewind, hdr]);
    assert_eq!(resolved[rewind], 0);
    assert_eq!(resolved[hdr], true);
    assert_eq!(resolved["player.force_dv_profile7"], true);
    let mut offline = json!({});
    add_device_values(&mut offline, &[], &local, &[hdr]);
    assert_eq!(offline[hdr], false);
}

#[test]
fn only_the_matching_profile_on_a_capable_bridge_uses_device_appearance() {
    let mut store = Store::default();
    set_subtitle_matches_device(&mut store, Some("p"), true);
    let look = json!({"fontSize":"small"});
    let levels = json!({"sdr":90, "hdr":70, "dolbyVision":60});
    let reply = json!({"settings":{"captionSize":"large"}});
    for (profile, available, use_device) in [("p", false, false), ("q", true, false), ("p", true, true)] {
        let matches = subtitle_matches_device(&store, Some(profile), available);
        assert_eq!(matches, use_device);
        let extras = caption_extras(&look, &levels, matches.then_some(&reply));
        assert_eq!(extras["look"]["fontSize"], if use_device { "xlarge" } else { "small" });
        assert_eq!(extras.get("bright"), (!use_device).then_some(&levels));
    }
    assert_eq!(store.get("silo.subtitleMatchesDevice.p").as_deref(), Some("1"));
}

#[test]
fn change_version_drops_stored_subtitle_identity_even_outside_the_details_menu() {
    let choices = json!({"fileId":"42","audioIndex":6,"subtitleIndex":3,"sleep":30,"subtitleOff":false,
        "storedSubtitle":{"fileId":"42","id":"9007199254740993","language":"en","hearingImpaired":false}});
    assert_eq!(change_version(&choices, None), json!({"sleep":30,"subtitleOff":false}));
    assert_eq!(change_version(&choices, Some(&json!("10"))),
        json!({"sleep":30,"fileId":"10","subtitleOff":false}));
}

#[test]
fn subtitle_delivery_filters_without_renumbering_original_tracks() {
    let tracks = json!([
        {"codec":"unsupported"}, {"codec":"sup","external":true},
        {"codec":"pgs"}, {"codec":"ass"}, {"codec":"srt","external":true},
        {"codec":"dvbsub"}, {"codec":"vobsub"}, {"codec":"webvtt","unplayable":true},
        {"codec":"ass","delivery":"burn_in_only"}, {"codec":"ssa","external":true}
    ]);
    let rows = catalog_auto_subtitle_candidates(tracks.as_array().unwrap());
    assert_eq!(rows.iter().map(|r| r["selectionIndex"].as_i64().unwrap()).collect::<Vec<_>>(),
        [3,0,4,5,1,6,7,8,9,2]);
    assert_eq!(rows.iter().filter(|r| r["unplayable"] == false)
        .map(|r| r["selectionIndex"].as_i64().unwrap()).collect::<Vec<_>>(), [4,5,1,6,7,2]);
}
