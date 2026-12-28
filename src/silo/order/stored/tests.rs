use crate::silo::order::{page_inventory, Stored};
use serde_json::{json, Value};

const FILE: u64 = 9_007_199_254_740_993;
const ID: u64 = 9_007_199_254_740_997;

fn choice() -> Value {
    json!({"fileId":FILE.to_string(),"id":ID.to_string(),"language":"pt-BR","hearingImpaired":true})
}

fn file() -> Value { json!({"file_id":FILE.to_string(),"container":"mkv"}) }

fn link(index: i64, id: u64) -> String {
    format!("/stream/session-1/subtitles/{index}.vtt?file_id={FILE}&downloaded_subtitle_id={id}")
}

fn row(index: i64, id: u64) -> Value {
    json!({"source":"downloaded","stored_subtitle_id":id,"combined_index":index,
        "track_id":format!("file:{FILE}:subtitle:{index}"),"sync_key":format!("stored-{id}"),
        "label":"Same release","codec":"srt","language":"POR_br","hearing_impaired":true,
        "delivery":"sidecar","url":link(index,id)})
}

fn plan(rows: Value) -> Value {
    json!({"session_id":"session-1","effective_media_file_id":FILE,"subtitle":{"inventory":rows}})
}

fn resolve(row: Value) -> Option<i64> {
    Stored::parse(&choice()).unwrap().resolve(&plan(json!([row])), &file())
}

#[test]
fn exact_large_ids_follow_reordered_rows_without_publishing_identity() {
    let pick = Stored::parse(&choice()).unwrap();
    let first = plan(json!([row(0,ID - 1),row(1,ID)]));
    assert_eq!(pick.resolve(&first, &file()), Some(1));
    let mut next = plan(json!([row(1,ID - 1),row(0,ID)]));
    next["effective_media_file_id"] = FILE.to_string().into();
    let track = &mut next["subtitle"]["inventory"][1];
    track["stored_subtitle_id"] = ID.to_string().into();
    track.as_object_mut().unwrap().remove("sync_key");
    track["url"] = format!("/api/v2{}&st=opaque%2Btoken", link(0, ID)).into();
    assert_eq!(pick.resolve(&next, &json!({"file_id":FILE})), Some(0));
    for page in [first, next] {
        let visible = page_inventory(&page, &file());
        assert_eq!(visible.len(), 2);
        for track in visible {
            for name in ["stored_subtitle_id","track_id","sync_key","url"] {
                assert!(track.get(name).is_none());
            }
        }
    }
}

#[test]
fn private_choice_requires_the_exact_four_typed_fields() {
    for name in ["fileId", "id", "language", "hearingImpaired"] {
        let mut bad = choice();
        bad.as_object_mut().unwrap().remove(name);
        assert!(Stored::parse(&bad).is_none());
    }
    for (name, value) in [("id", json!(ID)), ("fileId", json!(FILE)), ("id", json!("0")),
        ("id", json!("01")), ("id", json!("18446744073709551616")), ("fileId", json!("+1")),
        ("id", json!(" 1")), ("language", json!("pt-")), ("language", json!("pt /br")),
        ("hearingImpaired", json!(1)), ("subtitleIndex", json!(2))] {
        let mut bad = choice();
        bad[name] = value;
        assert!(Stored::parse(&bad).is_none(), "{name}");
    }
}

#[test]
fn no_float_coercion_or_substitution_on_resume_or_replan() {
    let pick = Stored::parse(&choice()).unwrap();
    let original = plan(json!([row(0, ID)]));
    for other in [Value::Null, json!(FILE - 1), json!(9_007_199_254_740_992.0),
        json!(format!("0{FILE}")), json!("9e15")] {
        assert_eq!(pick.resolve(&original, &json!({"file_id":other})), None);
        let mut changed = original.clone();
        changed["effective_media_file_id"] = other;
        assert_eq!(pick.resolve(&changed, &file()), None);
    }
    for id in [Value::Null, json!(ID - 1), json!(9_007_199_254_740_996.0), json!(format!("0{ID}"))] {
        let mut bad = row(0, ID);
        bad["stored_subtitle_id"] = id;
        assert_eq!(resolve(bad), None);
    }
    let mut only_link = row(0, ID);
    only_link.as_object_mut().unwrap().remove("stored_subtitle_id");
    assert_eq!(resolve(only_link), None);
}

#[test]
fn aliases_keep_variant_and_sdh_exact_even_with_the_same_label() {
    for (wanted, sent, matches) in [("fr","fre",true), ("fr","fra",true), ("pt-BR","por_BR",true),
        ("pt-BR","pt-PT",false), ("pt-BR","pt",false), ("zh-Hant","zho-Hans",false),
        ("zh-Hant-HK","zh-Hant-TW",false), ("und","und",true), ("und","",false),
        ("mul","mis",false), ("","",true), ("","  ",false)] {
        let mut request = choice();
        request["language"] = wanted.into();
        let mut track = row(2, ID);
        if sent.is_empty() { track.as_object_mut().unwrap().remove("language"); }
        else { track["language"] = sent.into(); }
        let pick = Stored::parse(&request).unwrap();
        assert_eq!(pick.resolve(&plan(json!([track])), &file()), matches.then_some(2), "{wanted}/{sent}");
    }
    for field in ["hearing_impaired","language"] {
        let mut track = row(2, ID);
        track.as_object_mut().unwrap().remove(field);
        assert_eq!(resolve(track), None);
    }
}

#[test]
fn ambiguity_is_checked_before_and_after_order_filtering() {
    let pick = Stored::parse(&choice()).unwrap();
    for conflict in [row(3,ID), row(2,ID - 1), json!({"combined_index":2,"source":"embedded"}),
        json!({"source":"downloaded","stored_subtitle_id":ID,"unplayable":true}),
        json!({"source":"external","sync_key":format!("stored-{ID}")}),
        json!({"source":"embedded","track_id":format!("file:{FILE}:subtitle:2")})] {
        for rows in [json!([row(2,ID),conflict]), json!([conflict,row(2,ID)])] {
            assert_eq!(pick.resolve(&plan(rows), &file()), None);
        }
    }
    for (name, bad) in [("source",json!("external")), ("source",json!("embedded")),
        ("hearing_impaired",json!(false)), ("hearing_impaired",json!("true")),
        ("sync_key",json!("stored-7")), ("file_id",json!(8)), ("track_id",json!("file:8:subtitle:2")),
        ("unplayable",json!(true)), ("stream_index",json!(2)), ("delivery",json!("burn_in_only")),
        ("combined_index",json!("02")), ("combined_index",json!(-1)), ("combined_index",json!(2.5)), ("url",Value::Null)] {
        let mut bad_row = row(2, ID);
        bad_row[name] = bad;
        assert_eq!(resolve(bad_row), None, "{name}");
    }
}

#[test]
fn only_the_frozen_session_file_ordinal_and_stored_link_is_accepted() {
    let good = link(2, ID);
    for url in [link(3,ID), link(2,ID-1), good.replace("session-1","old-session"),
        good.replace(".vtt",".sup"), good.replace(&format!("file_id={FILE}"),"file_id=8"),
        good.replace(&format!("file_id={FILE}&"),""), good.replace(&format!("&downloaded_subtitle_id={ID}"),""),
        format!("{good}&file_id={FILE}"), format!("{good}&downloaded_subtitle_id=1"),
        format!("{good}&%66ile_id=8"), format!("{good}&external_subtitle_key=1"),
        format!("{good}&embedded_stream_index=2"), format!("{good}#fragment"), String::new()] {
        let mut track = row(2, ID);
        track["url"] = url.into();
        assert_eq!(resolve(track), None);
    }
    for ext in ["vtt","ass","srt"] {
        let mut track = row(2, ID);
        track["url"] = good.replace(".vtt", &format!(".{ext}")).into();
        if ext == "srt" { track["url"] = format!("{}&original=1", track["url"].as_str().unwrap()).into(); }
        assert_eq!(resolve(track), Some(2));
    }
}

#[test]
fn legacy_subdl_codes_match_only_the_authorized_language_variant() {
    for (wire, projected, wrong) in [
        ("BR_PT", "pt-BR", "pt-PT"), ("ZH_BG", "zh-Hant", "zh-Hans"),
    ] {
        let mut pick = choice();
        pick["language"] = projected.into();
        let mut raw = row(2, ID);
        raw["language"] = wire.into();
        let inventory = plan(json!([raw]));
        assert_eq!(Stored::parse(&pick).unwrap().resolve(&inventory, &file()), Some(2), "{wire}");
        pick["language"] = wrong.into();
        assert_eq!(Stored::parse(&pick).unwrap().resolve(&inventory, &file()), None);
    }
}

#[test]
fn padded_provider_codes_match_only_the_exact_download_and_variant() {
    for (wire, projected, wrong) in [
        ("  br_PT ", "pt-BR", "pt-PT"), ("\tZH_BG\u{a0}", "zh-Hant", "zh-Hans"),
        (" por_BR ", "pt-BR", "pt"), (" fra ", "fr", "de"),
    ] {
        let mut pick = choice();
        pick["language"] = projected.into();
        let wanted = Stored::parse(&pick).unwrap();
        let mut raw = row(2, ID);
        raw["language"] = wire.into();
        let inventory = plan(json!([raw]));
        assert_eq!(wanted.resolve(&inventory, &file()), Some(2), "{wire:?}");
        for (field, other) in [("language", json!(wrong)), ("hearingImpaired", json!(false)),
            ("id", json!((ID - 1).to_string())), ("language", json!("und"))] {
            let mut changed = pick.clone();
            changed[field] = other;
            assert_eq!(Stored::parse(&changed).unwrap().resolve(&inventory, &file()), None, "{field}");
        }
        pick["language"] = wire.into();
        assert!(Stored::parse(&pick).is_none(), "private choices must remain strict");
    }
    for bad in [" BR_ PT ", " BR_PT-extra ", " pt- BR ", " pt-BR\0 "] {
        let mut raw = row(2, ID);
        raw["language"] = bad.into();
        assert_eq!(resolve(raw), None);
    }
}
