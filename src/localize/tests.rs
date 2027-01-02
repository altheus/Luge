use super::*;

#[test]
fn the_viewer_choice_wins_then_the_screen_language_then_english() {
    for (chosen, tv, expected) in [
        (Some("de-DE"),Some("fr-CA"), "de"),
        (Some("en"),Some("fr-CA"), "en"),
        (Some("eo"),Some("fr-CA"), "fr"),
        (Some("invalid/locale"),Some("fr-CA"), "fr"),
        (None,Some("ja_JP.UTF-8"),"ja"),
        (None,None,"en"),
        (None,Some("C"),"en"),
        (Some("en-"),Some("de"),"de"),
        (Some("zh-Hant-CN"),None,"zh-Hant"),
        (Some("zh-SG"),None,"zh-Hans"),
        (Some("zh-TW"),None,"zh-Hant"),
        (Some("zh-HK"),None,"zh-Hant"),
        (Some("zh-Hans-HK"),None,"zh-Hans"),
        (Some("pt-br"),None,"pt-BR"),
        (Some("pt_PT"),None,"pt-PT"),
        (Some("es-419"),Some("es"),"es"),
        (Some("ar-EG"),None,"ar"),
        (Some("he-IL"),None,"he"),
    ] {
        assert_eq!(Language::resolve(chosen,tv).tag(), expected, "{chosen:?} {tv:?}");
    }
}

#[test]
fn null_and_unknown_settings_inherit_without_borrowing_media_preferences() {
    use serde_json::json;
    let rows = json!({
        "playback.audio_language":{"value":"en"},
        "subtitles.preferred_language":{"value":"fr"},
        "metadata.language":{"value":"ja"},
        "ui.app_language":{"value":"de-DE","source":"profile"}
    });
    let before=rows.clone();
    assert_eq!(preference(&rows).unwrap().tag(), "de");
    assert_eq!(rows,before);
    for value in [json!(null), json!(""), json!("xx-QA"), json!([]), json!("es\n"), json!(42)] {
        let rows=json!({"ui.app_language":{"value":value},"playback.audio_language":{"value":"es"}});
        assert_eq!(preference(&rows),None);
    }
    assert_eq!(preference(&json!({"audio":{"value":"en"}})),None);
}

#[test]
fn errors_in_one_translation_leave_other_keys_and_user_values_alone() {
    assert_eq!(fallback("", "Home"),"Home");
    assert_eq!(fallback("Accueil","Home"),"Accueil");
    let de=Language::resolve(Some("de"),None);
    assert_eq!(de.word(Key::NavSearch),"Suchen");
    assert_eq!(de.word(Key::NavSettings),"Einstellungen");
    assert_eq!(de.sign_in("München {server}").matches("München {server}").count(),1);
    assert!(Language::resolve(Some("ar"),None).rtl());
    assert!(Language::resolve(Some("he"),None).rtl());
    assert!(!de.rtl());
}

#[test]
fn the_catalogues_own_episode_forms_are_chosen_by_locale() {
    for (tag,n,out) in [("en",1,"1 episode"),("en",0,"0 episodes"),("fr",0,"0 épisode"),
                         ("pl",2,"2 odcinki"),("pl",12,"12 odcinków"),("ru",21,"21 серия"),
                         ("ja",3,"3話"),("ar",2,"حلقتان"),("he",1,"פרק אחד")] {
        assert_eq!(Language::resolve(Some(tag),None).episodes(n),out,"{tag} {n}");
    }
}

#[test]
fn every_shipped_locale_has_working_rules_and_templates() {
    for &(tag, rtl) in &LANGUAGES {
        let language = Language::lookup(tag).unwrap();
        assert_eq!(language.tag(), tag);
        let show = language.caption(Key::DetailGoToSeries, "Go to Series");
        assert!(!show.trim().is_empty());
        assert_eq!(show == "Go to Series", tag == "en", "{tag}");
        assert_eq!(language.rtl(), rtl);
        assert_eq!(language.sign_in("Pod {server}").matches("Pod {server}").count(), 1);
        assert!(language.season(42).contains("42"));
        for n in [0,1,2,3,5,11,21,100,101,1000000,u64::MAX] {
            let text = language.episodes(n);
            assert!(!text.is_empty() && !text.contains(['{','}']), "{tag} {n} {text}");
        }
    }
    assert_eq!(Language::lookup("pt-PT").unwrap().plural(0),5);
    assert_eq!(Language::lookup("pt-BR").unwrap().plural(0),1);
    for bad in ["en/A", "en.UTF-8", "en@a", "de\n", "fr\0", "", "en-", "en--US", "zh-中文"] {
        assert_eq!(Language::lookup(bad), None, "{bad:?}");
    }
}


#[test]
fn missing_episode_count_uses_cardinal_forms_and_the_requested_locale() {
    let lang = Language::lookup("ar").unwrap();
    assert_eq!(lang.missing_episodes(1), "حلقة مفقودة واحدة");
    assert_eq!(lang.missing_episodes(4), "4 حلقات مفقودة");
    assert_eq!(Language::lookup("de").unwrap().missing_episodes(4), "4 fehlende Folgen");
    for &(tag, _) in LANGUAGES.iter() {
        let label = Language::lookup(tag).unwrap().missing_episodes(6);
        assert!(!label.is_empty());
        assert!(!label.contains("{count"));
    }
}
