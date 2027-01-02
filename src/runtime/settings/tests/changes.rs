use super::*;

fn overrides(app: &Rc<Settings>, keys: &[&str]) {
    for &key in keys { app.state.borrow_mut().sources.insert(key.into(), "profile_device".into()); }
    app.editor().unwrap().draw();
}

fn answer(f: &mut Fixture, id: u64) { f.answer(id, 204, Value::Null); }

#[test]
fn home_rows_follow_each_profile_without_changing_the_player_or_confirming_failed_saves() {
    let mode = "ui.next_up_mode";
    let latest = "ui.next_up_new_releases_first";
    let watched = "home.hide_watched_items";
    for (profile, prior, next, label) in [
        ("one","combined","separate","Separate row"), ("two","separate","combined","With Continue Watching")
    ] {
        let (mut f, app, services) = ready();
        if profile == "two" {
            switch(&f);
            app.owner.replace(Some(app.ui.session().unwrap()));
        }
        let editor = app.editor().unwrap();
        let who = app.ui.session().unwrap();
        services.browse.with_home_cache(&who, |cache| {
            cache.store(&app.ui.saved().store.borrow(), who.fields(), vec![json!({"id":"cw","items":[{"Id":"paused"}]})], 1);
        }).unwrap();
        let start = prior == "separate";
        for (key,value) in [(mode,json!(prior)),(latest,json!(start)),(watched,json!(start))] {
            let rev = editor.state.borrow().revision(key);
            editor.spawn(move |e| async move { e.reread(key,rev,true).await });
            let id = fetch(&mut f, "GET", &format!("/settings/values/effective?keys={key}")).0;
            f.answer(id,200,json!({"items":[{"key":key,"value":value,"source":"profile"}]}));
        }
        assert_eq!(row(&page(&app),latest)["on"],start);
        for (key,value) in [(mode,json!(next)),(latest,json!(!start)),(watched,json!(!start))] {
            ok(&app,key);
            if key == mode { choose(&app,label); }
            let (id, body) = fetch(&mut f,"PUT",&format!("/settings/values/{key}?scope=profile&profile_id={profile}"));
            assert_eq!(body,json!({"value":value}));
            if key == watched {
                f.answer(id,403,json!({}));
                assert_eq!(row(&page(&app),key)["on"],start);
                ok(&app,key);
                let retry = fetch(&mut f,"PUT",&format!("/settings/values/{key}?scope=profile&profile_id={profile}")).0;
                answer(&mut f,retry);
            } else { answer(&mut f,id); }
            assert_eq!(app.state.borrow().values[key],value);
        }
        assert!(services.browse.cached_home_rails(&who).is_none());
        for key in NEXT { assert_eq!(app.state.borrow().values[key],true); }
        assert!(f.io.take().is_none());
    }
}

#[test]
fn no_limit_is_a_value_but_use_profile_is_an_idempotent_delete() {
    let (mut f, app, _) = ready();
    app.state.borrow_mut().values[RATE] = json!(10000);
    app.state.borrow_mut().sources.insert(RATE.into(), "profile".into());
    app.editor().unwrap().draw();
    assert_eq!(row(&page(&app), RATE)["value"], "10 Mbps");
    ok(&app, RATE);
    choose(&app, "No limit");
    let (put, body) = fetch(&mut f, "PUT", "/settings/values/playback.max_bitrate_kbps?scope=profile_device&profile_id=one&device_id=test-tv");
    assert_eq!(body, json!({"value":null}));
    answer(&mut f, put);
    assert_eq!(row(&page(&app), RATE)["custom"], true);
    ok(&app, RATE);
    let picker = page(&app);
    let choices = list(&picker["over"]["lines"]);
    assert_eq!(choices[0]["on"], false);
    assert_eq!(choices[1]["on"], true);
    pick(&app, 0);
    let (delete, body) = fetch(&mut f, "DELETE", "/settings/values/playback.max_bitrate_kbps?scope=profile_device");
    assert!(body.is_null());
    f.answer(delete, 404, json!({}));
    let (get, _) = fetch(&mut f, "GET", "/settings/values/effective?keys=playback.max_bitrate_kbps");
    f.answer(get, 200, json!({"items":[{"key":RATE,"source":"profile","value":60000}]}));
    let doc = page(&app);
    assert_eq!(row(&doc, RATE)["custom"], false);
    assert_eq!(row(&doc, RATE)["value"], "60 Mbps");
}

#[test]
fn original_language_is_explicit_only_for_the_tv_override() {
    let (mut f, app, _) = ready();
    ok(&app, AUDIO);
    choose(&app, "Original language");
    let (id, body) = fetch(&mut f, "PUT", "/settings/values/playback.audio_language?scope=profile_device");
    assert_eq!(body["value"], "x-silo-original");
    answer(&mut f, id);
    assert!(app.state.borrow().overridden(AUDIO));
    assert!(f.io.take().is_none());
}

// A second reader should share a cached watch until a track choice is saved.
fn watch(f: &mut Fixture, app: &Settings, expected: &str, cached: bool) {
    let ui = app.ui.clone();
    let pending = f.launch(move |client| async move {
        crate::runtime::details::playback::get_watch_detail(
            &ui, &client.session().unwrap(), &json!({"Id":"movie"}), false,
        ).await
    });
    if cached {
        assert!(f.io.take().is_none());
    } else {
        let id = f.operation("watch").0;
        f.reply(id, json!({"ok":{"label":expected}}));
    }
    assert_eq!(pending.take().unwrap()["label"], expected);
}

#[test]
fn editing_and_removing_a_device_track_override_refreshes_live_preferences() {
    for (key, value) in [(LANGUAGE, json!("en")), (LANGUAGE, Value::Null), (MODE, json!("always")), (FORCED, json!(false))] {
        let (mut f, app, _) = ready();
        overrides(&app, &[key]);
        watch(&mut f, &app, "initial", false);
        watch(&mut f, &app, "initial", true);
        ok(&app, key);
        if key == LANGUAGE { choose(&app, if value.is_null() { "None" } else { "English" }); }
        let path = format!("/settings/values/{key}?scope=profile_device");
        let (id, body) = fetch(&mut f, "PUT", &path);
        assert_eq!(body, json!({"value":value}));
        answer(&mut f, id);
        let (prefs, _) = fetch(&mut f, "GET", "/settings/values/effective?keys=playback.subtitle_language&keys=playback.subtitle_mode");
        f.answer(prefs, 200, json!({"items":[]}));
        assert_eq!(app.state.borrow().values[key], value);
        watch(&mut f, &app, "edited", false);
        watch(&mut f, &app, "edited", true);
        ok(&app, "use-profile-subtitle-tracks");
        let (id, _) = fetch(&mut f, "DELETE", &path);
        answer(&mut f, id);
        let (read, _) = fetch(&mut f, "GET", &format!("/settings/values/effective?keys={key}"));
        let (prefs, _) = fetch(&mut f, "GET", "/settings/values/effective?keys=playback.subtitle_language&keys=playback.subtitle_mode");
        f.answer(prefs, 200, json!({"items":[]}));
        f.answer(read, 200, json!({"items":[]}));
        watch(&mut f, &app, "inherited", false);
        assert_eq!(app.state.borrow().sources[key], "");
        assert!(!app.state.borrow().overridden(key));
        assert!(!app.state.borrow().runs.contains_key("use-profile-subtitle-tracks"));
    }
}

#[test]
fn a_newer_choice_wins_over_late_failure_and_overlapping_read() {
    let (mut f, app, _) = ready();
    let editor = app.editor().unwrap();
    let before = app.state.borrow().writes.clone();
    ok(&app, CREDITS);
    let old = fetch(&mut f, "PUT", "/settings/values/playback.auto_skip_credits").0;
    ok(&app, CREDITS);
    let new = fetch(&mut f, "PUT", "/settings/values/playback.auto_skip_credits").0;
    answer(&mut f, new);
    f.answer(old, 503, json!({"message":"server detail"}));
    editor.take(&json!({(CREDITS):{"value":false,"source":"profile"}}), &before);
    let s = app.state.borrow();
    assert!(s.error.is_empty() && s.overridden(CREDITS));
    assert_eq!(s.values[CREDITS], true);
}

#[test]
fn next_episode_scope_reset_and_style_chains_stop_after_a_viewer_change() {
    for case in ["next","inherit","reset-style","scope","title","limit"] {
        for leave in ["switch", "forget", "pending", "pending-server", "pending-profile", "again", "out", "stay"] {
            let (mut f, app, _) = ready();
            let editor = app.editor().unwrap();
            match case {
                "next" => ok(&app, "next-episode"),
                "inherit" => {
                    overrides(&app, &NEXT);
                    ok(&app, "use-profile-next-episode");
                }
                "reset-style" => {
                    ok(&app, "subtitle-appearance-reset");
                    pick(&app, 1);
                }
                "scope" => ok(&app, "subtitle-device-only"),
                "title" => editor.title_art(false, false, true),
                _ => editor.reset_limit(),
            }
            f.tasks.drain();
            let (id, Work::Fetch { heads, .. }) = f.fetch() else { unreachable!() };
            assert!(heads.contains("x-profile-id: one") && f.io.take().is_none());
            while app.ui.take().is_some() {}
            match leave {
                "switch" | "pending" => {
                    if leave == "switch" { app.forget(); }
                    let mut next = viewer();
                    next["userId"] = "another".into();
                    f.replace(next);
                }
                "pending-server" => {
                    let mut next = viewer();
                    next["serverUrl"] = "https://other.test".into();
                    f.replace(next);
                }
                "pending-profile" => switch(&f),
                "forget" => app.forget(),
                "again" => {
                    app.forget();
                    app.ui.begin_page("settings", "");
                    app.on_show("settings");
                    app.owner.replace(Some(app.ui.session().unwrap()));
                    app.visit.set(app.ui.visit());
                }
                "out" => {
                    app.forget();
                    f.saved.store.borrow_mut().remove("silo-webos-active-server-v1");
                    assert!(f.saved.active().is_none());
                }
                _ => {}
            }
            answer(&mut f, id);
            if leave != "stay" {
                assert!(f.io.take().is_none() && app.ui.take().is_none(), "{case} {leave}");
                if case == "limit" { assert!(app.state.borrow().connection.data.is_null()); }
                continue;
            }
            if case == "inherit" {
                let read = fetch(&mut f, "GET", "/settings/values/effective?keys=playback.next_up_enabled").0;
                f.answer(read, 200, json!({"items":[]}));
            }
            let (method, path) = match case {
                "next" => ("PUT", "/settings/values/playback.auto_play_next?scope=profile_device"),
                "inherit" => ("DELETE", "/settings/values/playback.auto_play_next?scope=profile_device"),
                "reset-style" => ("PUT", "/settings/values/playback.subtitle_brightness?scope=profile&"),
                "scope" => ("PUT", "/settings/values/playback.subtitle_brightness?scope=profile_device"),
                "title" => ("DELETE", "/settings/values/ui.title_art?scope=profile&"),
                _ => ("GET", "/playback/connection"),
            };
            fetch(&mut f, method, path);
            assert!(f.io.take().is_none(), "{case}");
        }
    }
}

#[test]
fn sharing_is_one_transaction_and_a_refused_clear_restores_both_controls() {
    let (mut f, app, _) = ready();
    app.state.borrow_mut().sources.insert(ART.into(), "profile".into());
    app.editor().unwrap().draw();
    for success in [false, true] {
        ok(&app, "ui.title_art.all");
        ok(&app, ART);
        ok(&app, "ui.title_art.all");
        let (id, body) = fetch(&mut f, "PUT", "/settings/values/ui.title_art?scope=profile_device");
        assert_eq!(body["value"], true);
        assert!(f.io.take().is_none());
        answer(&mut f, id);
        let (clear, _) = fetch(&mut f, "DELETE", "/settings/values/ui.title_art?scope=profile&");
        ok(&app, ART);
        assert_eq!(row(&page(&app), ART)["caption"], "Saving title art…");
        if success {
            answer(&mut f, clear);
            let (read, _) = fetch(&mut f, "GET", "/settings/values/effective?keys=ui.title_art");
            f.answer(read, 200, json!({"items":[{"key":ART,"value":false,"source":"profile_device"}]}));
        } else { f.answer(clear, 503, json!({"message":"wire-only"})); }
        let doc = page(&app);
        assert_eq!(row(&doc, "ui.title_art.all")["on"], !success);
        assert_eq!(row(&doc, ART)["on"], !success);
        assert!(!doc.to_string().contains("wire-only"));
        assert!(!app.state.borrow().saving.contains(ART));
    }
}

#[test]
fn spoiler_reveal_waits_for_confirmation_and_hiding_is_immediate() {
    let (mut f, app, _) = ready();
    let cards = app.ui.cards(&app.ui.session().unwrap()).unwrap();
    let sample = json!({"Id":"e","Type":"Episode","Overview":"story"});
    let visible = || cards.borrow().for_display(&sample)["Overview"] == "story";
    ok(&app, DESCRIPTIONS);
    ok(&app, DESCRIPTIONS);
    let (id, _) = fetch(&mut f, "PUT", "/settings/values/catalog.hide_unwatched_episode_overviews?scope=profile&");
    assert!(!visible() && f.io.take().is_none());
    answer(&mut f, id);
    assert!(visible());
    ok(&app, DESCRIPTIONS);
    assert!(!visible());
    let (id, _) = fetch(&mut f, "PUT", "/settings/values/catalog.hide_unwatched_episode_overviews");
    f.answer(id, 500, json!({}));
    assert!(visible());
}

#[test]
fn appearance_and_brightness_follow_each_others_scope_and_restore_failed_edits() {
    let (mut f, app, _) = ready();
    app.state.borrow_mut().brightness.as_mut().unwrap()["deviceOnly"] = true.into();
    ok(&app, "subtitle-appearance-fontSize");
    let (first, body) = fetch(&mut f, "PUT", "/settings/device/subtitle-appearance");
    assert_eq!(serde_json::from_str::<Value>(text(&body["value"])).unwrap()["fontSize"], "xlarge");
    ok(&app, "subtitle-appearance-fontSize");
    let second = fetch(&mut f, "PUT", "/settings/device/subtitle-appearance").0;
    answer(&mut f, second);
    f.answer(first, 500, json!({}));
    assert_eq!(page(&app)["preview"]["size"], 36);
    assert!(app.state.borrow().look_here);
    app.state.borrow_mut().brightness.as_mut().unwrap()["deviceOnly"] = false.into();
    ok(&app, "subtitle-brightness-sdr");
    choose(&app, "40%");
    let (id, body) = fetch(&mut f, "PUT", "/settings/values/playback.subtitle_brightness?scope=profile_device");
    assert_eq!(body["value"]["sdr"], 40);
    f.answer(id, 500, json!({}));
    assert_eq!(page(&app)["preview"]["ranges"][0]["percent"], "70%");
}

#[test]
fn reset_only_removes_playback_overrides_including_the_retired_intro_key() {
    let (mut f, app, _) = ready();
    let old = "playback.auto_skip_intro";
    ok(&app, "player.hdr_enabled");
    let id = fetch(&mut f, "PUT", "/settings/values/player.hdr_enabled").0;
    answer(&mut f, id);
    overrides(&app, &[old, RATE, MODE, "player.hdr_enabled"]);
    {
        let mut s = app.state.borrow_mut();
        let fields = s.contract.as_mut().unwrap()["definitions"].as_array_mut().unwrap();
        fields.retain(|d| [old, RATE, MODE, "player.hdr_enabled"].contains(&text(&d["key"])));
    }
    app.editor().unwrap().draw();
    ok(&app, "reset-playback");
    pick(&app, 1);
    let mut keys = vec![];
    for _ in 0..2 {
        f.tasks.drain();
        let (id, Work::Fetch { method, url, .. }) = f.fetch() else { unreachable!() };
        assert_eq!(method, "DELETE");
        assert!(url.contains("?scope=profile_device&"));
        keys.push(url.split('?').next().unwrap().rsplit('/').next().unwrap().to_string());
        answer(&mut f, id);
    }
    keys.sort();
    assert_eq!(keys, [old,RATE]);
    let read = fetch(&mut f, "GET", "/settings/values/effective?keys=nav.show_audiobooks").0;
    f.answer(read, 200, json!({"items":[{"key":MODE,"source":"profile_device","value":"always"}]}));
    assert!(app.state.borrow().overridden(MODE));
    assert!(!app.ui.video_settings(&app.ui.session().unwrap()).hdr);
    assert!(local::read_local_setting(&f.saved.store.borrow(), "player.hdr_enabled").is_none());
    assert!(rows(&page(&app)).any(|r| r["label"] == "Playback now follows your profile."));
}

#[test]
fn hardware_mirrors_only_acknowledged_values_and_never_uses_another_profile() {
    for key in ["player.hdr_enabled", "player.dolby_vision_enabled"] {
        let (mut f, app, _) = ready();
        let path = format!("/settings/values/{key}?scope=profile_device&profile_id=one&device_id=test-tv");
        let value = || {
            let video = app.ui.video_settings(&app.ui.session().unwrap());
            (video.hdr, video.dolby_vision)
        };
        ok(&app, key);
        let (id, body) = fetch(&mut f, "PUT", &path);
        assert_eq!(body, json!({"value":false}));
        assert_eq!(value(), (true, true));
        f.answer(id, 503, json!({}));
        assert_eq!(row(&page(&app), key)["on"], true);
        assert_eq!(value(), (true, true));

        ok(&app, key);
        let (id, _) = fetch(&mut f, "PUT", &path);
        answer(&mut f, id);
        assert_eq!(value(), (key != "player.hdr_enabled", key != "player.dolby_vision_enabled"));
        assert!(local::read_local_setting(&f.saved.store.borrow(), key).is_none());
        ok(&app, key);
        let (id, _) = fetch(&mut f, "PUT", &path);
        switch(&f);
        assert_eq!(value(), (true, true));
        let next = app.ui.session().unwrap();
        app.ui.accept_video_settings(&next, &json!({(key):false}));
        answer(&mut f, id);
        assert_eq!(value(), (key != "player.hdr_enabled", key != "player.dolby_vision_enabled"));
        assert!(local::read_local_setting(&f.saved.store.borrow(), key).is_none());
    }
}

#[test]
fn advisory_changes_reach_the_catalog_only_after_acknowledgement() {
    let (mut f, app, _) = ready();
    assert!(app.state.borrow().runs.contains_key(AGE));
    let cards = app.ui.cards(&app.ui.session().unwrap()).unwrap();
    for status in [503, 204] {
        ok(&app, AGE);
        let id = fetch(&mut f, "PUT", "/settings/values/catalog.show_advisory_age").0;
        assert!(!cards.borrow().display.advisory_age);
        f.answer(id, status, json!({}));
        assert_eq!(cards.borrow().display.advisory_age, status == 204);
    }
}

#[test]
fn confirmed_multi_track_reset_deletes_only_overrides_in_editor_order() {
    let (mut f, app, _) = ready();
    overrides(&app, &[LANGUAGE, MODE]);
    ok(&app, "use-profile-subtitle-tracks");
    for key in [MODE, LANGUAGE] {
        let id = fetch(&mut f, "DELETE", &format!("/settings/values/{key}?scope=profile_device")).0;
        answer(&mut f, id);
        let read = fetch(&mut f, "GET", &format!("/settings/values/effective?keys={key}")).0;
        let reload = fetch(&mut f, "GET", "/settings/values/effective?keys=playback.subtitle_language&keys=").0;
        f.answer(reload, 200, json!({"items":[]}));
        f.answer(read, 200, json!({"items":[]}));
    }
    assert!(f.io.take().is_none());
    assert!(!app.state.borrow().runs.contains_key("use-profile-subtitle-tracks"));
}

#[test]
fn a_rejected_first_title_art_write_never_clears_the_profile() {
    let (mut f, app, _) = ready();
    {
        let mut s = app.state.borrow_mut();
        s.sources.insert(ART.into(), "profile".into());
        s.values[ART] = false.into();
    }
    app.editor().unwrap().draw();
    ok(&app, "ui.title_art.all");
    let (id, body) = fetch(&mut f, "PUT", "/settings/values/ui.title_art?scope=profile_device");
    assert_eq!(body["value"], false);
    f.answer(id, 503, Value::Null);
    let doc = page(&app);
    assert_eq!(row(&doc, ART)["on"], false);
    assert_eq!(row(&doc, "ui.title_art.all")["on"], true);
    assert!(!app.state.borrow().error.is_empty() && f.io.take().is_none());
    ok(&app, "ui.title_art.all");
    let (retry, _) = fetch(&mut f, "PUT", "/settings/values/ui.title_art?scope=profile_device");
    answer(&mut f, retry);
    fetch(&mut f, "DELETE", "/settings/values/ui.title_art?scope=profile&");
}

#[test]
fn stopping_sharing_elsewhere_restores_this_tvs_independent_title_art() {
    let (mut f, app, _) = ready();
    let editor = app.editor().unwrap();
    let read = "/settings/values/effective?keys=ui.title_art";
    let response = |source: &str, value: bool| json!({"items":[{"key":ART,"value":value,"source":source}]});
    let read_device = |fixture: &mut Fixture| {
        let e = editor.clone();
        let rev = app.state.borrow().revision(ART);
        let done = fixture.launch(move |_| async move { e.reread(ART, rev, true).await });
        let id = fetch(fixture, "GET", read).0;
        fixture.answer(id, 200, response("profile_device", false));
        done.take();
        let doc = page(&app);
        assert_eq!(row(&doc, ART)["on"], false);
        assert_eq!(row(&doc, "ui.title_art.all")["on"], false);
    };
    read_device(&mut f);
    for (key, show) in [("ui.title_art.all", false), (ART, true)] {
        ok(&app, key);
        let (id, body) = fetch(&mut f, "PUT", "/settings/values/ui.title_art?scope=profile&");
        assert_eq!(body["value"], show);
        answer(&mut f, id);
        let id = fetch(&mut f, "GET", read).0;
        f.answer(id, 200, response("profile", show));
        let doc = page(&app);
        assert_eq!(row(&doc, ART)["on"], show);
        assert_eq!(row(&doc, "ui.title_art.all")["on"], true);
        assert!(f.io.take().is_none());
    }
    // Another television removes the shared setting.
    read_device(&mut f);
}

#[test]
fn rotating_credentials_between_next_episode_writes_keeps_both_with_one_profile() {
    let (mut f, app, _) = ready();
    let path = "/settings/values/playback.next_up_enabled?scope=profile_device&profile_id=one&device_id=test-tv";
    app.editor().unwrap().next_episode("off");
    let (first, body) = fetch(&mut f, "PUT", path);
    assert_eq!(body, json!({"value":false}));
    f.answer(first, 401, Value::Null);
    let renew = f.operation("renew").0;
    f.reply(renew, json!({"ok":{"accessToken":"renewed","refreshToken":"replacement"}}));
    let (retry, again) = fetch(&mut f, "PUT", path);
    assert_eq!(again, body);
    answer(&mut f, retry);
    let (second, body) = fetch(&mut f, "PUT",
        "/settings/values/playback.auto_play_next?scope=profile_device&profile_id=one&device_id=test-tv");
    assert_eq!(body, json!({"value":false}));
    answer(&mut f, second);
    assert!(f.io.take().is_none());
    let s = app.state.borrow();
    assert!(NEXT.iter().all(|key| s.values[*key] == false && s.overridden(key)));
}

#[test]
fn refused_writes_cannot_replace_the_new_viewers_values_or_preview() {
    for case in ["metadata", "next", "brightness", "style"] {
        let (mut f, app, _) = ready();
        let editor = app.editor().unwrap();
        match case {
            "metadata" => editor.save(META, json!("de")),
            "next" => editor.next_episode("off"),
            "brightness" => editor.set_brightness("sdr", 10),
            _ => ok(&app, "subtitle-appearance-fontSize"),
        }
        f.tasks.drain();
        let id = f.fetch().0;
        app.forget();
        switch(&f);
        app.ui.begin_page("settings", "");
        app.on_show("settings");
        app.owner.replace(Some(app.ui.session().unwrap()));
        app.visit.set(app.ui.visit());
        {
            let mut s = app.state.borrow_mut();
            s.contract = Some(contract());
            s.values = json!({(NEXT[0]):false, (META):"fr"});
            s.look["fontSize"] = "small".into();
            s.brightness = Some(json!({"value":{"sdr":35}}));
        }
        app.editor().unwrap().draw();
        let before = page(&app);
        assert_eq!(before["preview"]["size"], 20);
        f.answer(id, 503, Value::Null);
        let s = app.state.borrow();
        assert_eq!(s.values[META], "fr");
        assert_eq!(s.values[NEXT[0]], false);
        assert_eq!(s.preview(), before["preview"]);
        assert!(s.error.is_empty() && f.io.take().is_none() && app.ui.take().is_none(), "{case}");
    }
}

#[test]
fn a_refused_override_preserves_missing_and_explicit_null_values_and_sources() {
    for present in [false, true] {
        let (mut f, app, _) = ready();
        if present {
            let mut s = app.state.borrow_mut();
            s.values[RATE] = Value::Null;
            s.sources.insert(RATE.into(), "profile".into());
        }
        app.editor().unwrap().save(RATE, json!(60000));
        let id = fetch(&mut f, "PUT", "/settings/values/playback.max_bitrate_kbps?scope=profile_device").0;
        f.answer(id, 403, Value::Null);
        let doc = page(&app);
        let s = app.state.borrow();
        assert_eq!(s.values.get(RATE), present.then_some(&Value::Null));
        assert_eq!(s.sources.get(RATE).map(String::as_str), present.then_some("profile"));
        assert!(!s.error.is_empty() && !s.saving.contains(RATE));
        assert_eq!(row(&doc, RATE)["custom"], false);
    }
}

#[test]
fn a_new_next_episode_mode_supersedes_a_late_failure_without_running_the_old_second_write() {
    let (mut f, app, _) = ready();
    let editor = app.editor().unwrap();
    let path = "/settings/values/playback.next_up_enabled?scope=profile_device";
    editor.next_episode("off");
    let (late, body) = fetch(&mut f, "PUT", path);
    assert_eq!(body["value"], false);
    editor.next_episode("autoplay");
    let (new, body) = fetch(&mut f, "PUT", path);
    assert_eq!(body["value"], true);
    answer(&mut f, new);
    let (second, body) = fetch(&mut f, "PUT", "/settings/values/playback.auto_play_next?scope=profile_device");
    assert_eq!(body["value"], true);
    answer(&mut f, second);
    page(&app);
    f.answer(late, 503, Value::Null);
    let s = app.state.borrow();
    assert!(s.error.is_empty() && f.io.take().is_none() && app.ui.take().is_none());
    for key in NEXT {
        assert_eq!(s.values[key], true);
        assert_eq!(s.sources[key], "profile_device");
    }
}

#[test]
fn subtitle_size_and_scope_roll_back_to_the_last_confirmed_appearance_in_either_reply_order() {
    for scope_first in [false, true] {
        for size_ok in [false, true] {
            for scope_ok in [false, true] {
                let (mut f, app, _) = ready();
                let original = page(&app);
                assert_eq!(original["preview"]["size"], 28);
                assert_eq!(row(&original, "subtitle-device-only")["on"], false);
                ok(&app, "subtitle-appearance-fontSize");
                let (size, profile) = fetch(&mut f, "PUT", "/settings/values/playback.subtitle_appearance?scope=profile&");
                assert_eq!(profile["value"]["fontSize"], "xlarge");
                let chosen = page(&app);
                assert_eq!(chosen["preview"]["size"], 32);
                ok(&app, "subtitle-device-only");
                let (scope, device) = fetch(&mut f, "PUT", "/settings/device/subtitle-appearance");
                assert_eq!(serde_json::from_str::<Value>(text(&device["value"])).unwrap(), profile["value"]);
                let mut replies = [(size, size_ok), (scope, scope_ok)];
                if scope_first { replies.reverse(); }
                for (id, success) in replies {
                    f.answer(id, if success { 204 } else { 503 }, Value::Null);
                }
                if scope_ok {
                    let id = fetch(&mut f, "PUT", "/settings/values/playback.subtitle_brightness?scope=profile_device").0;
                    answer(&mut f, id);
                }
                let after = page(&app);
                let confirmed = if size_ok || scope_ok { chosen } else { original };
                assert_eq!(after["preview"], confirmed["preview"]);
                assert_eq!(row(&after, "subtitle-device-only")["on"], scope_ok);
                assert_eq!(app.state.borrow().look_here, scope_ok);
                assert!(!app.state.borrow().saving.contains(LOOK));
                assert!(f.io.take().is_none());
            }
        }
    }
}

#[test]
fn subtitle_brightness_and_scope_keep_the_last_confirmed_levels_in_either_reply_order() {
    for device_first in [false, true] {
        for profile_ok in [false, true] {
            for device_ok in [false, true] {
                let (mut f, app, _) = ready();
                let original = page(&app);
                assert_eq!(row(&original, "subtitle-brightness-sdr")["value"], "70%");
                ok(&app, "subtitle-brightness-sdr");
                choose(&app, "40%");
                let (profile, body) = fetch(&mut f, "PUT", "/settings/values/playback.subtitle_brightness?scope=profile&");
                assert_eq!(body["value"], json!({"sdr":40,"hdr":90,"dolbyVision":100}));
                let chosen = page(&app);
                assert_eq!(chosen["preview"]["ranges"][0]["percent"], "40%");

                ok(&app, "subtitle-device-only");
                let appearance = fetch(&mut f, "PUT", "/settings/device/subtitle-appearance").0;
                answer(&mut f, appearance);
                let (device, copy) = fetch(&mut f, "PUT", "/settings/values/playback.subtitle_brightness?scope=profile_device");
                assert_eq!(copy, body);
                let mut replies = [(profile, profile_ok), (device, device_ok)];
                if device_first { replies.reverse(); }
                for (id, success) in replies {
                    f.answer(id, if success { 204 } else { 503 }, Value::Null);
                }

                let after = page(&app);
                let confirmed = if profile_ok || device_ok { chosen } else { original };
                assert_eq!(after["preview"], confirmed["preview"],
                    "device_first={device_first} profile_ok={profile_ok} device_ok={device_ok}");
                assert_eq!(row(&after, "subtitle-brightness-sdr")["value"],
                    row(&confirmed, "subtitle-brightness-sdr")["value"]);
                // Appearance saved independently, even when brightness stayed on the profile.
                assert_eq!(row(&after, "subtitle-device-only")["on"], true);
                let s = app.state.borrow();
                assert!(s.look_here);
                assert_eq!(s.brightness.as_ref().unwrap()["deviceOnly"], device_ok);
                assert!(!s.saving.contains(style::BRIGHTNESS_KEY));
                assert!(f.io.take().is_none());
            }
        }
    }
}

#[test]
fn advisory_control_requires_a_boolean_profile_server_definition() {
    let (_, app, _) = ready();
    let _ = page(&app);
    assert!(app.state.borrow().field(AGE).is_some());
    app.editor().unwrap().draw();
    assert!(rows(&page(&app)).any(|r| r["key"] == AGE && r["on"] == false));
    for variant in [json!(null), json!({"key":AGE,"value_schema":{"type":"string"},"allowed_scopes":["profile"]}),
        json!({"key":AGE,"value_schema":{"type":"boolean"},"allowed_scopes":["device"]})] {
        let mut s = app.state.borrow_mut();
        let definitions = s.contract.as_mut().unwrap()["definitions"].as_array_mut().unwrap();
        definitions.retain(|d| d["key"] != AGE);
        if !variant.is_null() { definitions.push(variant); }
        drop(s);
        app.editor().unwrap().draw();
        assert!(!rows(&page(&app)).any(|r| r["key"] == AGE));
    }
}

#[test]
fn app_language_waits_for_projection_and_saves_match_device_as_profile_null() {
    let (mut f, app, _) = ready();
    assert!(rows(&page(&app)).all(|row| row["key"] != APP_LANGUAGE));
    {
        let mut state = app.state.borrow_mut();
        state.contract.as_mut().unwrap()["definitions"].as_array_mut().unwrap().retain(|field| field["key"] != APP_LANGUAGE);
        state.contract.as_mut().unwrap()["definitions"].as_array_mut().unwrap().push(json!({
            "key":APP_LANGUAGE, "allowed_scopes":["profile","profile_device"], "persistence":"server"
        }));
    }
    app.editor().unwrap().draw();
    assert!(rows(&page(&app)).all(|row| row["key"] != APP_LANGUAGE));
    {
        let mut state = app.state.borrow_mut();
        state.values[APP_LANGUAGE] = json!("de");
        state.sources.insert(APP_LANGUAGE.into(),"profile_device".into());
    }
    app.editor().unwrap().draw();
    let general = page(&app);
    assert_eq!(row(&general, APP_LANGUAGE)["value"], "Deutsch");
    ok(&app, APP_LANGUAGE);
    let picker = page(&app);
    let lines = list(&picker["over"]["lines"]);
    assert_eq!(lines.len(), 40);
    assert!(lines.iter().any(|line| line["label"] == "Deutsch" && line["on"] == true));
    if let Some(folder) = std::env::var_os("LUGE_CAPTURE_SETTINGS") {
        let folder = std::path::PathBuf::from(folder);
        std::fs::write(folder.join("app-language-runtime.json"), general.to_string()).unwrap();
        std::fs::write(folder.join("app-language-picker-runtime.json"), picker.to_string()).unwrap();
    }
    pick(&app, 0);
    let (put, body) = fetch(&mut f, "PUT", "/settings/values/ui.app_language?scope=profile&profile_id=one");
    assert_eq!(body, json!({"value":null}));
    f.answer(put, 200, json!({}));
    let clear = fetch(&mut f, "DELETE", "/settings/values/ui.app_language?scope=profile_device&profile_id=one&device_id=test-tv").0;
    f.answer(clear, 204, Value::Null);
    let read = fetch(&mut f, "GET", "/settings/values/effective?keys=ui.app_language").0;
    f.answer(read, 200, json!({"items":[{"key":APP_LANGUAGE,"value":null,"source":"profile"}]}));
    assert_eq!(app.state.borrow().values[APP_LANGUAGE], Value::Null);
    assert!(!app.state.borrow().saving.contains(APP_LANGUAGE));
}

#[test]
fn fallback_picker_is_gated_and_uses_the_confirmed_profile() {
    let (mut f, app, _) = ready();
    assert!(rows(&page(&app)).all(|row| row["key"] != FALLBACK));
    let editor = app.editor().unwrap();
    {
        let mut state = app.state.borrow_mut();
        state.contract.as_mut().unwrap()["definitions"].as_array_mut().unwrap().push(json!({
            "key":FALLBACK,"persistence":"remote","allowed_scopes":["profile","profile_device"],
            "value_schema":{"type":"language_tag","nullable":true},"suggested_options":"playback_subtitle_languages"
        }));
        state.values[FALLBACK] = Value::Null;
    }
    editor.draw();
    let general = page(&app);
    assert_eq!(row(&general,FALLBACK)["value"],"None");
    ok(&app,FALLBACK);
    let picker = page(&app);
    assert_eq!(picker["over"]["title"],"Fallback subtitle language");
    let french = list(&picker["over"]["lines"]).iter().position(|line| line["label"] == "French").unwrap();
    if let Some(folder) = std::env::var_os("LUGE_CAPTURE_SETTINGS") {
        let folder = std::path::PathBuf::from(folder);
        std::fs::write(folder.join("subtitle-fallback-runtime.json"),general.to_string()).unwrap();
        std::fs::write(folder.join("subtitle-fallback-picker-runtime.json"),picker.to_string()).unwrap();
    }
    pick(&app,french);
    let (id, body) = fetch(&mut f,"PUT","/settings/values/playback.subtitle_fallback_language?scope=profile&profile_id=one");
    assert_eq!(body["value"],"fr");
    f.answer(id,200,json!({}));
    assert_eq!(app.state.borrow().values[FALLBACK],"fr");
}

#[test]
fn poster_size_saves_a_tv_family_preference_and_projects_the_readback() {
    let (mut f, app, _) = ready();
    {
        let mut state = app.state.borrow_mut();
        state.values[CARD_PRESENTATION] = json!({"poster_size":"standard","caption":"title_metadata"});
        state.sources.insert(CARD_PRESENTATION.into(),"profile_client".into());
    }
    app.editor().unwrap().draw();
    let appearance = page(&app);
    let poster = row(&appearance,CARD_PRESENTATION);
    assert_eq!(poster["at"],1);
    if let Some(folder) = std::env::var_os("LUGE_CAPTURE_SETTINGS") {
        let path = std::path::PathBuf::from(folder).join("poster-size-runtime.json");
        std::fs::write(path,appearance.to_string()).unwrap();
    }
    ok(&app,CARD_PRESENTATION);
    let (id, body) = fetch(&mut f,"PUT","/settings/values/ui.card_presentation?scope=profile_client&profile_id=one");
    assert_eq!(body["value"],json!({"poster_size":"large","caption":"title_metadata"}));
    f.answer(id,200,json!({}));
    let read = fetch(&mut f,"GET","/settings/values/effective?keys=ui.card_presentation").0;
    f.answer(read,200,json!({"items":[{"key":CARD_PRESENTATION,"value":body["value"],"source":"profile_client"}]}));
    let cards = app.ui.cards(&app.ui.session().unwrap()).unwrap();
    assert_eq!(cards.borrow().poster_size,crate::view::PosterSize::Large);
}

#[test]
fn explicit_held_retry_reads_the_original_viewer_scope_before_one_write() {
    for changed in [false,true] {
        let (mut f, app, _) = ready();
        {
            let mut state = app.state.borrow_mut();
            state.values[META] = json!("en");
            state.sources.insert(META.into(),"profile".into());
        }
        app.editor().unwrap().save(META,json!("fr"));
        let id = fetch(&mut f,"PUT","/settings/values/catalog.metadata_language?scope=profile&profile_id=one").0;
        f.io.deliver(id,Reply::Http(None));
        f.tasks.drain();
        let held = page(&app);
        assert!(rows(&held).any(|row| row["key"] == "held-catalog.metadata_language"));
        ok(&app,"held-catalog.metadata_language");
        let menu = page(&app);
        assert_eq!(menu["over"]["lines"][0]["label"],"Try Again");
        if let Some(folder) = std::env::var_os("LUGE_CAPTURE_SETTINGS") {
            let folder = std::path::PathBuf::from(folder);
            std::fs::write(folder.join("held-preference-runtime.json"),held.to_string()).unwrap();
            std::fs::write(folder.join("held-preference-menu-runtime.json"),menu.to_string()).unwrap();
        }
        pick(&app,0);
        let id = fetch(&mut f,"GET","/settings/values/effective?keys=catalog.metadata_language").0;
        let old = if changed { "de" } else { "en" };
        f.answer(id,200,json!({"items":[{"key":META,"value":old,"source":"profile"}]}));
        if !changed {
            let (id, body) = fetch(&mut f,"PUT","/settings/values/catalog.metadata_language?scope=profile&profile_id=one");
            assert_eq!(body["value"],"fr");
            f.answer(id,200,json!({}));
        }
        let id = fetch(&mut f,"GET","/settings/values/effective?keys=catalog.metadata_language").0;
        f.answer(id,200,json!({"items":[{"key":META,"value":if changed {"de"} else {"fr"},"source":"profile"}]}));
        assert_eq!(app.state.borrow().held.contains_key(META),changed);
        if changed {
            ok(&app,"held-catalog.metadata_language");
            choose(&app,"Discard Held Change");
        }
        assert!(!app.state.borrow().held.contains_key(META));
        assert!(f.io.take().is_none());
    }
}

#[test]
fn held_preference_action_cannot_follow_a_profile_switch() {
    let (mut f, app, _) = ready();
    {
        let mut state = app.state.borrow_mut();
        state.values[META] = json!("en");
        state.sources.insert(META.into(),"profile".into());
    }
    app.editor().unwrap().save(META,json!("fr"));
    let id = fetch(&mut f,"PUT","/settings/values/catalog.metadata_language?scope=profile&profile_id=one").0;
    f.io.deliver(id,Reply::Http(None));
    f.tasks.drain();
    ok(&app,"held-catalog.metadata_language");
    assert_eq!(page(&app)["over"]["lines"][0]["label"],"Try Again");
    switch(&f);
    pick(&app,0);
    f.tasks.drain();
    assert!(f.io.take().is_none());
}

#[cfg(feature = "player")]
#[test]
fn theme_controls_require_supported_delivery_and_confirmed_device_preferences() {
    struct Silent;
    impl crate::runtime::ui::theme::ThemeMusic for Silent {
        fn available(&self) -> bool { true }
        fn set_theme_music(&self, _: Option<crate::runtime::ui::theme::ThemeRequest>) {}
    }

    let (mut f, app, _) = ready();
    let editor = app.editor().unwrap();
    assert!(rows(&page(&app)).all(|row| row["key"] != "theme-music"));
    let controller: Rc<dyn crate::runtime::ui::theme::ThemeMusic> = Rc::new(Silent);
    app.ui.bind_theme_music(&controller);
    editor.discover_theme();
    let id = fetch(&mut f,"GET","/catalog/themes/capabilities").0;
    let caps = json!({"state":"available","allowed":true,"delivery":"local_direct_play"});
    f.answer(id,200,caps.clone());
    let keys = "/settings/values/effective?keys=ui.theme_music_enabled&keys=ui.theme_music_loop";
    let reported = |enabled,repeat| json!({"items":[{"key":THEME[0],"value":enabled,"source":"profile_device"},
        {"key":THEME[1],"value":repeat,"source":"profile_device"}]});
    let id = fetch(&mut f,"GET",keys).0;
    f.answer(id,200,reported(false,false));
    let frame = page(&app);
    let theme = row(&frame,"theme-music");
    assert_eq!(theme["label"],"Theme music");
    if let Some(folder) = std::env::var_os("LUGE_CAPTURE_SETTINGS") {
        std::fs::write(std::path::PathBuf::from(folder).join("theme-music-runtime.json"),frame.to_string()).unwrap();
    }

    editor.set_theme_mode(Some("loop"));
    let id = fetch(&mut f,"GET","/catalog/themes/capabilities").0;
    f.answer(id,200,caps.clone());
    for key in [THEME[1],THEME[0]] {
        let path = format!("/settings/values/{key}?scope=profile_device&profile_id=one");
        let (id,body) = fetch(&mut f,"PUT",&path);
        assert_eq!(body["value"],true);
        f.answer(id,200,json!({}));
    }
    let id = fetch(&mut f,"GET",keys).0;
    f.answer(id,200,reported(true,true));
    assert!(THEME.iter().all(|key| app.state.borrow().values[*key] == true));
    assert_eq!(row(&page(&app),"theme-use-profile")["label"],"Use Profile Setting");
    ok(&app,"theme-use-profile");
    let id = fetch(&mut f,"GET","/catalog/themes/capabilities").0;
    f.answer(id,200,caps);
    for key in THEME {
        let path = format!("/settings/values/{key}?scope=profile_device&profile_id=one");
        let (id,body) = fetch(&mut f,"DELETE",&path);
        assert!(body.is_null());
        f.answer(id,204,Value::Null);
    }
    let id = fetch(&mut f,"GET",keys).0;
    f.answer(id,200,json!({"items":[{"key":THEME[0],"value":true,"source":"profile"},
        {"key":THEME[1],"value":false,"source":"profile"}]}));
    assert_eq!(row(&page(&app),"theme-music")["at"],1);
    assert!(f.io.take().is_none());
}

#[test]
fn held_preference_retry_does_nothing_after_sign_out() {
    let (mut f, app, _) = ready();
    {
        let mut state = app.state.borrow_mut();
        state.values[META] = json!("en");
        state.sources.insert(META.into(),"profile".into());
    }
    app.editor().unwrap().save(META,json!("fr"));
    let id = fetch(&mut f,"PUT","/settings/values/catalog.metadata_language?scope=profile&profile_id=one").0;
    f.io.deliver(id,Reply::Http(None));
    f.tasks.drain();
    ok(&app,"held-catalog.metadata_language");
    assert_eq!(page(&app)["over"]["lines"][0]["label"],"Try Again");
    f.saved.edit(|reg,store| reg.remove_account(store,HOME,Some("reader"))).unwrap();
    assert!(f.saved.active().is_none());
    pick(&app,0);
    f.tasks.drain();
    assert!(f.io.take().is_none());
}

const BACK: &str = "player.video_skip_back_seconds";
const FORWARD: &str = "player.video_skip_forward_seconds";
const SKIP_READ: &str = "/settings/values/effective?keys=player.video_skip_back_seconds&keys=player.video_skip_forward_seconds";

const AUDIOBOOK: [&str; 2] = ["player.audiobook_skip_back_seconds", "player.audiobook_skip_forward_seconds"];

// Audiobook rows keep showing what they had, with their picker, whatever the video check does.
fn audiobooks_unchanged(app: &Rc<Settings>, doc: &Value) {
    assert_eq!(AUDIOBOOK.map(|key| text(&row(doc, key)["value"]).to_owned()), ["20 seconds", "60 seconds"]);
    ok(app, AUDIOBOOK[0]);
    assert_eq!(page(app)["over"]["kind"], "pick");
    assert!(app.action("settingsClose", &[]));
}

// A later visit whose values read fails after the contract is already known.
fn failed_skip_check() -> (Fixture, Rc<Settings>, Rc<Services>) {
    let (mut f, app, services) = ready();
    {
        let mut s = app.state.borrow_mut();
        s.values[BACK] = json!(10);
        for (key, seconds) in AUDIOBOOK.into_iter().zip([20, 60]) { s.values[key] = json!(seconds); }
    }
    app.editor().unwrap().load();
    f.tasks.drain();
    let mut open = vec![];
    while let Some((id, work)) = f.io.take() { open.push((id, work)); }
    for (id, work) in open {
        let Work::Fetch { url, .. } = work else { panic!("unexpected work") };
        if url.ends_with(api::CONTRACT) { f.answer(id, 200, contract()); }
        else { f.answer(id, 503, Value::Null); }
    }
    f.tasks.drain();
    assert!(f.io.take().is_none());
    (f, app, services)
}

fn skips(rows_of: &Value) -> [String; 2] {
    [BACK, FORWARD].map(|key| text(&row(rows_of, key)["value"]).to_owned())
}

fn answer_skips(f: &mut Fixture, id: u64) {
    f.answer(id, 200, json!({"items":[
        {"key":BACK,"value":15,"source":"profile"},{"key":FORWARD,"value":45,"source":"profile"}]}));
}

#[test]
fn a_failed_skip_check_retries_only_those_values_once() {
    let (mut f, app, _) = failed_skip_check();
    let doc = page(&app);
    assert_eq!(skips(&doc), ["Try again", "Try again"]);
    audiobooks_unchanged(&app, &doc);
    let loading = app.ui.language().word(crate::localize::Key::CommonLoading);
    assert!(f.io.take().is_none(), "nothing is asked until the viewer does");
    app.state.borrow_mut().values[META] = json!("fr");
    for fail in [true, false] {
        ok(&app, FORWARD);
        ok(&app, FORWARD);
        ok(&app, BACK);
        let doc = page(&app);
        assert_eq!(skips(&doc), [loading, loading]);
        audiobooks_unchanged(&app, &doc);
        let (id, body) = fetch(&mut f, "GET", SKIP_READ);
        assert!(body.is_null());
        assert!(f.io.take().is_none(), "one read at a time");
        if fail {
            f.answer(id, 503, Value::Null);
            f.tasks.drain();
            assert_eq!(skips(&page(&app)), ["Try again", "Try again"]);
        } else {
            answer_skips(&mut f, id);
            f.tasks.drain();
            assert_eq!(skips(&page(&app)), ["15 seconds", "45 seconds"]);
        }
        assert!(f.io.take().is_none(), "no write or follow-up");
    }
    assert_eq!(app.state.borrow().values[META], "fr");
}

#[test]
fn a_stale_skip_reply_is_dropped() {
    // Another profile, or a newer full read, owns the page by the time it lands.
    for newer_read in [false, true] {
        let (mut f, app, _) = failed_skip_check();
        ok(&app, BACK);
        let id = fetch(&mut f, "GET", SKIP_READ).0;
        if newer_read {
            app.editor().unwrap().load();
            f.tasks.drain();
            while f.io.take().is_some() {}
        } else { switch(&f); }
        answer_skips(&mut f, id);
        f.tasks.drain();
        assert_eq!(app.state.borrow().values[BACK], 10, "newer read {newer_read}");
        assert!(app.state.borrow().values.get(FORWARD).is_none());
        assert!(f.io.take().is_none());
    }
}
