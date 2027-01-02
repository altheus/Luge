use super::*;
use crate::http::Answer;

const ROOT: &str = "https://silo.test/base";

fn run(op: Value, send: super::super::SendRequest<'_>) -> Result<Value> {
    let mut input = json!({"access":"account", "profile":{"id":"p3", "token":"verified"}});
    input.as_object_mut().unwrap().extend(op.as_object().unwrap().clone());
    let super::super::Operation::Title(cmd) = serde_json::from_value(input).unwrap() else { panic!("wrong client") };
    Client { server: ROOT, send }.title(cmd)
}

fn exchange(op: Value, expected: (&str, &str, Value), status: u16, reply: Value) -> Result<Value> {
    let called = std::cell::Cell::new(false);
    let response = run(op, &|method, url, headers, body| {
        assert!(!called.replace(true), "more than one round trip");
        let (verb, path, value) = &expected;
        assert_eq!(method, *verb);
        assert!(url == format!("{ROOT}/api/v2{path}"));
        for header in ["Authorization: Bearer account", "X-Profile-Id: p3", "X-Profile-Token: verified"] {
            assert!(headers.lines().any(|h| h == header));
        }
        let watch = path.starts_with("/watch/");
        assert_eq!(headers.lines().any(|h| h == "X-Silo-Device-Id: my-tv"), watch);
        assert_eq!(headers.lines().any(|h| h == "Content-Type: application/json"), method == "PUT");
        if value.is_null() { assert!(body.is_empty()) }
        else { assert_eq!(serde_json::from_str::<Value>(body).unwrap(), *value) }
        Some(Answer { status, heads: vec![("Content-Type".into(), "application/json".into())],
            body: if status == 204 { vec![] } else { reply.to_string().into_bytes() } })
    });
    assert!(called.get());
    response
}

#[test]
fn the_catalog_item_includes_sorted_credits_series_target_and_unique_trailers_in_one_read() {
    let item = json!({
        "content_id":"a/b", "title":"Example", "play_content_id":"e1", "play_season_number":0,
        "cast":[{"name":"C","order":8},{"name":"A","person_id":19,"character":"Hero","photo_url":"/face/19"},
                {"name":"B","order":0,"photo_url":"https://art.test/b.jpg"}],
        "crew":[{"name":"D","job":"Director"}], "studios":["House"], "networks":["Sky"], "countries":["UK"],
        "original_language":"en", "show_status":"ended", "tagline":"Words",
        "extras":[{"content_id":"local1","kind":"Teaser","file_id":12,"duration_seconds":91,"still_url":"frame"},
                  {"content_id":"local1"},{"title":"Missing ID"}],
        "videos":[{"site":"YouTube","site_key":"a-B_1"},{"site":"youtube","site_key":"a-B_1"},
                  {"site":"Other","site_key":"a"},{"site":"YouTube","site_key":"../"}],
        "themes":{"owner_id":"show","items":[{"id":"one","more":3}]}
    });
    let details = exchange(json!({"op":"titleDetails","id":"a/b","library":"r/+&"}),
        ("GET","/catalog/items/a%2Fb?library_id=r%2F%2B%26", Value::Null), 200, item).ok().unwrap();
    let extra = &details["extras"];
    assert_eq!(details["item"]["title"], "Example");
    assert!(details["item"].get("cast").is_none());
    assert_eq!(extra["playTarget"], json!({"id":"e1","season":0}));
    assert_eq!(extra["cast"][0], json!({"name":"A","personId":"19","role":"Hero","photoUrl":"https://silo.test/base/face/19"}));
    assert_eq!(extra["cast"][1]["photoUrl"], "https://art.test/b.jpg");
    assert_eq!(extra["cast"][2]["name"], "C");
    assert_eq!(extra["crew"][0]["role"], "Director");
    assert_eq!(extra["originalLanguage"], "en");
    assert_eq!(extra["studios"], json!(["House"]));
    assert_eq!(extra["themes"],json!({"ownerId":"show","themes":[{"id":"one"}]}));
    assert_eq!(list(&extra["trailers"]).len(), 2);
    assert_eq!(extra["trailers"][0], json!({"title":"Teaser","key":"local:local1","contentId":"local1","kind":"local",
        "fileId":12,"durationSeconds":91,"thumbnail":"https://silo.test/base/frame"}));
    assert_eq!(extra["trailers"][1]["key"],"youtube:a-B_1");
}

#[test]
fn headshots_use_the_drawn_width_only_on_servers_with_photo_sizing() {
    for (status, body, enabled) in [
        (404,json!({}),false),
        (200,json!({"state":"available","slot_width_params":{"poster":"poster_width"}}),false),
        (200,json!({"state":"available","slot_width_params":{"photo":"photo_width"}}),true),
    ] {
        let result=exchange(json!({"op":"photoWidths"}),("GET","/images/capabilities",Value::Null),status,body);
        assert_eq!(result.ok(),Some(Value::Bool(enabled)));
    }
    for (photo, library, url) in [
        ("page",Some("cat/+"),"/catalog/items/m2?library_id=cat%2F%2B&photo_width=200"),
        ("player",None,"/catalog/items/m2?photo_width=124"),
    ] {
        let result = exchange(json!({"op":"titleDetails","id":"m2","photo":photo,"library":library}),
            ("GET",url,Value::Null),200,json!({"id":"m2"}));
        assert!(result.is_ok());
    }
}

#[test]
fn detail_requests_the_home_logo_width_alongside_library_and_photo() {
    let operation = json!({"op":"titleDetails","id":"fixture","photo":"page","library":"scope","logoWidth":true});
    let url = "/catalog/items/fixture?library_id=scope&photo_width=200&logo_width=880";
    let result = exchange(operation, ("GET",url,Value::Null),200,
        json!({"id":"fixture","logo_url":"/fixture/logo/880"})).ok().unwrap();
    assert_eq!(result["item"]["logo_url"], "/fixture/logo/880");
}

#[test]
fn player_reads_use_the_same_advertised_logo_width() {
    let logo = "/fixture/logo/880%2B.webp?opaque=a%2Bb%2F";
    let operation = json!({"op":"titleDetails","id":"fixture","photo":"player","logoWidth":true});
    let path = "/catalog/items/fixture?photo_width=124&logo_width=880";
    let result = exchange(operation, ("GET",path,Value::Null), 200,
        json!({"id":"fixture","logo_url":logo})).ok().expect("a title response");
    assert_eq!(result["item"]["logo_url"], logo);
}

#[test]
fn similar_titles_request_the_same_logo_width() {
    let result = exchange(json!({"op":"similar","id":"fixture","logoWidth":true}),
        ("GET","/recommendations/similar/fixture?limit=12&logo_width=880",Value::Null),
        200,json!([{"content_id":"related","logo_url":"/fixture/logo/880"}])).ok().unwrap();
    assert_eq!(result[0]["logo_url"], "/fixture/logo/880");
}

#[test]
fn watch_keeps_the_device_and_library_and_every_playback_field_when_normalizing_durations() {
    let read = |reply| exchange(json!({"op":"watch","id":"x/y","device":"my-tv","library":"r/+&"}),
        ("GET","/watch/x%2Fy?library_id=r%2F%2B%26", Value::Null), 200, reply);
    let watch = read(json!({"versions":[
        {"file_id":1,"duration_seconds":10.25,"duration":2,"presentation_part_index":1,"marker_segments":[]},
        {"file_id":2,"duration":90}, {"file_id":3,"duration_seconds":0,"duration":55}],
        "user_data":{"position_seconds":11.2},"playback_variants":[{"files":[1,2]}]
    })).ok().unwrap();
    assert_eq!(watch["versions"][0]["duration"],10.25);
    assert_eq!(watch["versions"][1]["duration"],90);
    assert_eq!(watch["versions"][2]["duration"],0);
    assert_eq!(watch["versions"][0]["presentation_part_index"],1);
    assert_eq!(watch["versions"][0]["marker_segments"],json!([]));
    assert_eq!(watch["user_data"]["position_seconds"],11.2);
    assert_eq!(watch["playback_variants"][0]["files"],json!([1,2]));
    assert_eq!(read(json!({})).ok().unwrap()["versions"],json!([]));
    for malformed in [json!({"versions":true}),json!({"versions":[null]}),json!(false)] { assert!(read(malformed).is_err()); }
}

#[test]
fn markers_are_optional_only_when_missing_and_related_items_omit_the_current_title() {
    for status in [200,401,403,404,500] {
        let reply = exchange(json!({"op":"markers","id":"a/b"}),("GET","/markers/items/a%2Fb", Value::Null),status,json!({"segments":[]}));
        match status {
            200 => assert!(reply.ok().unwrap()["segments"].is_array()),
            404 => assert!(reply.ok().unwrap().is_null()),
            _ => assert_eq!(reply.err().unwrap().status,status),
        }
    }
    let related = |got| exchange(json!({"op":"similar","id":"1"}),("GET","/recommendations/similar/1?limit=12",Value::Null),200,got);
    let rows = json!([{"id":1},{"content_id":"2"},{},{"content_id":"1"}]);
    for reply in [rows.clone(),json!({"items":rows})] {
        assert_eq!(related(reply).ok().unwrap(),json!([{"content_id":"2"}]));
    }
    assert!(related(json!("not a list")).is_err());
}

#[test]
fn half_star_ratings_and_removal_use_the_viewer_and_accept_empty_replies() {
    for (rating, verb, body) in [(0.0,"DELETE",Value::Null),(7.7,"PUT",json!({"rating":8})),(11.0,"PUT",json!({"rating":10}))] {
        assert!(exchange(json!({"op":"rateTitle","id":"m/x","rating":rating}),(verb,"/ratings/m%2Fx",body),204,Value::Null).is_ok());
    }
}

#[test]
fn audio_matches_the_catalog_track_across_episodes_without_inventing_a_language() {
    let track = json!({"title":" Dub ","channels":6,"language":" pt_BR ","layout":"5.1","codec":"dts","default":true,"index":12});
    let expected = json!({"audio_track_index":0,"audio_language":"pt-br","track_signature":{
        "title":"Dub","language":"pt_BR","channels":6,"layout":"5.1","codec":"dts"}});
    assert!(exchange(json!({"op":"seriesAudio","id":"s/1","track":track,"index":0}),
        ("PUT","/audio-prefs/s%2F1",expected),204,Value::Null).is_ok());
    for name in ["undetermined","und","MUL","mis","zxx","English","pt-","en/uk"] {
        let data = audio(1,&json!({"language":name}));
        assert_eq!(data["audio_language"],"");
        assert_eq!(data["track_signature"]["language"],name);
    }
    assert_eq!(audio(-1,&json!({"channels":0})),json!({"audio_track_index":-1,"audio_language":""}));
}

#[test]
fn bad_headers_ids_and_preferences_never_make_an_http_request() {
    for op in [
        json!({"op":"watch","id":"m","device":"a\rb"}),
        json!({"op":"watch","id":"..","device":"tv"}),
        json!({"op":"markers","id":"m","profile":{"id":"bad\nprofile"}}),
        json!({"op":"similar","id":"."}),
        json!({"op":"seriesAudio","id":"s","track":{},"index":-2}),
        json!({"op":"rateTitle","id":"","rating":7}),
    ] { assert!(run(op, &|_,_,_,_| panic!("sent invalid request")).is_err()); }
}

#[test]
fn audio_auto_deletes_only_the_viewers_encoded_preference_and_propagates_refusal() {
    for status in [204, 403, 503] {
        let result = exchange(json!({"op":"clearSeriesAudio","id":"s/1"}),
            ("DELETE","/audio-prefs/s%2F1",Value::Null),status,Value::Null);
        assert_eq!(result.is_ok(), status == 204);
    }
    assert!(run(json!({"op":"clearSeriesAudio","id":".."}), &|_,_,_,_| panic!("sent invalid request")).is_err());
}
