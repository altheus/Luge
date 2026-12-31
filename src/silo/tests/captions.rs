use super::*;
mod paired;
mod preview;

// Simulate the handoff from the negotiated original to the pages and back.
fn prepared(choices: Value, actual: u64, tracks: Value) -> Trial {
    let mut t = Trial::new();
    t.open(1, json!({"choices":choices}));
    t.server();
    t.watch(1);
    let start = t.asked("/start");
    assert_eq!(start["body"]["file_id"], "8");
    let mut reply = plan("s1", actual, "/film");
    reply["playback_plan"]["subtitle"] = json!({"inventory":tracks});
    t.answer(&start, 200, reply);
    assert_eq!(t.pages.last().unwrap()["is"], "dress");
    t
}

fn start(t: &mut Trial, auto: i64) {
    t.tell(json!({"do":"dress", "n":1, "dress":{"title":{"main":"A"},"subtitle":auto}}));
    t.extras(1, json!({}));
}

#[test]
fn explicit_off_survives_another_original_on_the_first_start() {
    let tracks = json!([{"combined_index":0,"source":"embedded","codec":"pgs","language":"en","forced":true}]);
    for choices in [json!({"subtitleOff":true}), json!({"subtitleIndex":-1})] {
        let mut t = prepared(choices, 7, tracks.clone());
        start(&mut t, 0);
        assert!(!t.order().loading.iter().any(|line| line.contains("unavailable")));
        assert!(t.order().selected_subtitle.is_none());
    }
}

#[test]
fn an_alternate_original_cannot_replace_a_manual_choice_with_auto() {
    let tracks = json!([{"combined_index":0,"source":"embedded","codec":"pgs","language":"en","forced":true}]);
    let mut t = prepared(json!({"subtitleIndex":0}), 7, tracks.clone());
    start(&mut t, 0);
    assert!(t.order().selected_subtitle.is_none());
    assert_eq!(t.order().loading, ["Selected subtitle unavailable. Subtitles are off."]);
    assert_eq!(t.order().subtitle_notice.as_deref(), Some("Selected subtitle unavailable.\nSubtitles are off."));

    let mut auto = prepared(json!({}), 7, tracks);
    start(&mut auto, 0);
    assert_eq!(auto.order().selected_subtitle.as_deref(), Some("s0"));
    assert!(auto.order().loading.is_empty());
}

#[test]
fn unavailable_sidecars_do_not_displace_a_playable_track_or_receive_a_skip_back() {
    let mut t = prepared(json!({}), 8, json!([
        {"combined_index":0,"source":"external","codec":"srt","language":"en"},
        {"combined_index":1,"source":"external","codec":"pgs","url":"/s/1.sup","language":"en"},
        {"combined_index":2,"source":"embedded","codec":"ass","unplayable":true,"language":"en"},
        {"combined_index":3,"source":"embedded","codec":"pgs","language":"en","url":"/s/3.sup"}
    ]));
    let visible = &t.pages.last().unwrap()["inventory"];
    assert_eq!(crate::silo::list(visible).iter().map(|t| t["combined_index"].as_i64()).collect::<Vec<_>>(), [Some(3)]);
    start(&mut t, 3);
    let order = t.order();
    assert_eq!(order.subtitles.len(), 1);
    assert!(matches!(order.subtitles[0].source, spool_handoff::SubtitleSource::File { ordinal: 1 }));
    assert_eq!(order.selected_subtitle.as_deref(), Some("s3"));
    assert_eq!(order.settings.as_ref().unwrap().skip_back_subtitle.as_deref(), Some("s3"));
}

#[test]
fn the_player_gets_the_link_but_the_page_only_needs_display_and_ranking_fields() {
    let mut t = prepared(json!({}), 8, json!([
        {"combined_index":0,"source":"downloaded","codec":"srt","language":"fr",
         "url":"/s/0.srt?original=1","font_bundle_url":"/fonts","label":"French","hearing_impaired":true}
    ]));
    let visible = &t.pages.last().unwrap()["inventory"][0];
    assert!(visible.get("url").is_none() && visible.get("font_bundle_url").is_none());
    assert_eq!(visible["hearing_impaired"], true);
    assert_eq!(visible["label"], "French");
    start(&mut t, 0);
    assert_eq!(t.order().selected_subtitle.as_deref(), Some("s0"));
    assert!(matches!(t.order().subtitles[0].source, spool_handoff::SubtitleSource::Link { .. }));
}

#[test]
fn the_accepted_manual_pick_uses_the_same_private_projection() {
    let mut t = prepared(json!({}), 8, json!([
        {"combined_index":4,"source":"external","codec":"ass","language":"en","label":"Dialogue",
         "url":"/s/4.ass","sync_key":"private","font_bundle_url":"/fonts"}
    ]));
    start(&mut t, -1);
    t.picture();
    t.event(Event::Tracks { order_id:t.order().id.clone(), audio:Some("a0".into()), subtitle:Some("s4".into()), secondary_subtitle:None });
    let selected = &t.pages.iter().rev().find(|p| p["is"] == "subtitle").unwrap()["track"];
    assert_eq!(selected["combined_index"], 4);
    assert_eq!(selected["label"], "Dialogue");
    assert!(selected.get("url").is_none() && selected.get("sync_key").is_none() && selected.get("font_bundle_url").is_none());
}

#[test]
fn an_unavailable_selection_cannot_turn_a_player_echo_into_a_saved_off_choice() {
    let mut t = prepared(json!({"subtitleIndex":2}), 8, json!([
        {"combined_index":2,"source":"external","codec":"srt","language":"en"}
    ]));
    start(&mut t, -1);
    assert!(t.order().selected_subtitle.is_none());
    t.picture();
    t.event(Event::Tracks { order_id:t.order().id.clone(), audio:Some("a0".into()), subtitle:None, secondary_subtitle:None });
    assert!(t.pages.iter().all(|p| p["is"] != "subtitle"));
}

#[test]
fn ambiguous_indexes_are_not_selectable_and_cannot_shift_a_later_bitmap() {
    let mut t = prepared(json!({}), 8, json!([
        {"combined_index":0,"source":"embedded","codec":"ass"},
        {"combined_index":0,"source":"external","url":"/s/0.vtt"},
        {"combined_index":2,"source":"embedded","codec":"xsub"},
        {"combined_index":3,"source":"embedded","codec":"pgs"},
        {"combined_index":4.5,"source":"external","url":"/s/4.vtt"}
    ]));
    start(&mut t, 3);
    let order = t.order();
    assert_eq!(order.subtitles.len(), 1);
    assert!(matches!(order.subtitles[0].source, spool_handoff::SubtitleSource::File { ordinal: 2 }));
    assert_eq!(order.selected_subtitle.as_deref(), Some("s3"));
}

fn french(at: i64) -> Value {
    json!({"combined_index":at,"language":"fr","codec":"srt","url":"/fr.vtt","source":"downloaded","label":"Paris","stored_subtitle_id":40})
}

fn response(file: u64, tracks: Value) -> Value {
    let mut reply = plan("s2", file, "/other");
    reply["playback_plan"]["subtitle"] = json!({"inventory":tracks});
    reply
}

fn switch(t: &mut Trial, tracks: Value, auto: i64) {
    assert_eq!(t.tell(json!({"do":"command","name":"set_quality","value":"file-7"})),Value::Null);
    let stop = t.asked("/playback/s1");
    t.answer(&stop, 200, json!({}));
    let start = t.asked("/start");
    t.answer(&start, 200, response(7, tracks));
    t.tell(json!({"do":"dress","n":1,"dress":{"title":{"main":"B"},"subtitle":auto}}));
    assert_eq!(t.orders(), 2);
}

#[test]
fn a_new_original_uses_its_own_automatic_session_choice() {
    let mut t = prepared(json!({}), 8, json!([french(3)]));
    start(&mut t, 3);
    t.picture();
    switch(&mut t, json!([french(1)]), 1);
    assert_eq!(t.order().selected_subtitle.as_deref(), Some("s1"));
}

#[test]
fn turning_off_in_the_player_overrides_auto_on_the_next_original() {
    let mut t = prepared(json!({}), 8, json!([french(3)]));
    start(&mut t, 3);
    t.picture();
    t.event(Event::Tracks { order_id:t.order().id.clone(), audio:Some("a0".into()), subtitle:None, secondary_subtitle:None });
    switch(&mut t, json!([french(1)]), 1);
    assert!(t.order().selected_subtitle.is_none());
}

#[test]
fn a_manual_download_is_matched_against_the_new_session() {
    let en = json!({"combined_index":0,"language":"en","codec":"pgs","source":"embedded"});
    let mut t = prepared(json!({}), 8, json!([en,french(3)]));
    start(&mut t, 0);
    t.picture();
    t.event(Event::Tracks { order_id:t.order().id.clone(), audio:Some("a0".into()), subtitle:Some("s3".into()), secondary_subtitle:None });
    switch(&mut t, json!([en,french(2)]), 0);
    assert_eq!(t.order().selected_subtitle.as_deref(), Some("s2"));
}

#[test]
fn raw_sami_is_excluded_but_a_converted_webvtt_is_playable() {
    let mut t = prepared(json!({}), 8, json!([
        {"combined_index":0,"language":"fr","codec":"sami","source":"external","url":"/0.smi"},
        {"combined_index":1,"language":"fr","codec":"sami","source":"external","url":"/1.vtt"},
        french(2)
    ]));
    start(&mut t, 1);
    assert_eq!(t.order().subtitles.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["s1","s2"]);
    assert_eq!(t.order().subtitles[0].codec, "webvtt");
}

#[test]
fn a_renewal_never_attaches_a_different_language_to_a_mounted_link() {
    let en = json!({"combined_index":0,"language":"en","source":"downloaded","codec":"srt","url":"/en.vtt"});
    let mut t = prepared(json!({}), 8, json!([en,french(1)]));
    start(&mut t, 1);
    t.picture();
    t.wants(Want::NewLink, false);
    let refresh = t.asked("/replan");
    let mut reply = response(8, json!([french(0),{"combined_index":1,"language":"en","source":"downloaded","codec":"srt","url":"/en.vtt"}]));
    reply["playback_plan"]["session_id"] = "s1".into();
    t.answer(&refresh, 200, reply);
    assert!(!t.player.iter().any(|c| matches!(c, Command::Renew { .. })));
    t.tell(json!({"do":"dress","n":1,"dress":{"title":{"main":"B"},"subtitle":0}}));
    assert_eq!(t.orders(), 2);
    assert_eq!(t.order().selected_subtitle.as_deref(), Some("s0"));
}

fn from_preview(choices: Value, preview: Value, session: Value) -> Trial {
    let mut t = Trial::new();
    t.open(1, json!({"choices":choices}));
    t.server();
    let mut film = file(8, "2160p");
    film["subtitle_tracks"] = preview;
    t.tell(json!({"do":"watch","n":1,"watch":{"versions":[film]}}));
    let req = t.asked("/start");
    t.answer(&req, 200, response(8, session));
    start(&mut t, -1);
    t
}

#[test]
fn an_explicit_embedded_choice_survives_an_inserted_sidecar() {
    let t = from_preview(json!({"subtitleIndex":0}),
        json!([{"language":"en","codec":"pgs","index":6}]),
        json!([{"combined_index":0,"language":"fr","codec":"srt","source":"external","url":"/s.vtt"},
               {"combined_index":1,"language":"eng","codec":"hdmv_pgs_subtitle","source":"embedded","stream_index":6}]));
    assert_eq!(t.order().selected_subtitle.as_deref(), Some("s1"));
}

#[test]
fn a_missing_manual_choice_cannot_select_an_unrelated_replacement() {
    let mut t = from_preview(json!({"subtitleIndex":0}),
        json!([{"language":"fr","codec":"srt","external":true}]),
        json!([{"combined_index":0,"language":"en","codec":"srt","source":"external","url":"/s.vtt"}]));
    assert_eq!(t.order().loading, ["Selected subtitle unavailable. Subtitles are off."]);
    assert_eq!(t.order().subtitle_notice.as_deref(), Some("Selected subtitle unavailable.\nSubtitles are off."));
    assert!(!t.pages.iter().any(|v| v["is"] == "storedLost"));
    assert!(t.order().selected_subtitle.is_none());
    t.picture();
    t.wants(Want::NewLink, false);
    let req = t.asked("/replan");
    let mut reply = response(8, json!([french(1)]));
    reply["playback_plan"]["session_id"] = "s1".into();
    t.answer(&req, 200, reply);
    t.dress(1);
    assert_eq!(t.orders(), 2);
    assert!(t.order().selected_subtitle.is_none());
    assert!(t.order().loading.is_empty());
    assert!(t.order().subtitle_notice.is_none());
}

#[test]
fn a_new_address_for_an_unchanged_track_is_still_renewed_in_place() {
    let mut t = prepared(json!({}), 8, json!([french(0)]));
    start(&mut t, 0);
    t.picture();
    t.wants(Want::NewLink, false);
    let req = t.asked("/replan");
    let mut track = french(0);
    track["url"] = "/new.vtt".into();
    let mut reply = response(8, json!([track]));
    reply["playback_plan"]["session_id"] = "s1".into();
    t.answer(&req, 200, reply);
    assert_eq!(t.orders(), 1);
    assert!(t.player.iter().any(|c| matches!(c, Command::Renew { subtitles, .. } if subtitles["s0"].url.0.ends_with("/new.vtt"))));
}
// Catalog sidecar titles can be withheld. The first is unnamed in Watch and
// labelled by language in the session. Later rows are explicitly numbered.
#[test]
fn the_first_unnamed_external_choice_is_distinct_from_the_numbered_one() {
    for index in 0..2 {
        let t = from_preview(json!({"subtitleIndex":index}),
            json!([{"language":"en","codec":"srt","external":true},
                   {"language":"en","codec":"srt","external":true,"title":"en 2"}]),
            json!([{"combined_index":0,"language":"en","codec":"srt","label":"en","source":"external","url":"/first.vtt"},
                   {"combined_index":1,"language":"en","codec":"srt","label":"en 2","source":"external","url":"/second.vtt"}]));
        assert_eq!(t.order().selected_subtitle, Some(format!("s{index}")));
    }
}

fn external(at: i64, key: &str) -> Value {
    json!({"combined_index":at,"language":"en","source":"external","codec":"srt",
           "label":"English","sync_key":key,"url":format!("/sidecar/{at}.vtt")})
}

#[test]
fn same_label_different_sidecar_keeps_the_chosen_one_after_renewal() {
    let mut t = prepared(json!({}), 8, json!([external(0,"first"), external(1,"second")]));
    start(&mut t, 0);
    t.picture();
    t.event(Event::Tracks { order_id:t.order().id.clone(), audio:Some("a0".into()), subtitle:Some("s1".into()), secondary_subtitle:None });
    assert!(t.pages.last().unwrap()["track"].get("sync_key").is_none());
    t.wants(Want::NewLink, false);
    let req = t.asked("/replan");
    let mut reply = response(8, json!([external(0,"second"), external(1,"first")]));
    reply["playback_plan"]["session_id"] = "s1".into();
    t.answer(&req, 200, reply);
    assert!(!t.player.iter().any(|c| matches!(c, Command::Renew { .. })));
    t.dress(1);
    assert_eq!(t.order().selected_subtitle.as_deref(), Some("s0"));
}

fn stored(at: i64, id: u64) -> Value {
    let mut row = french(at);
    row["stored_subtitle_id"] = id.into();
    row
}

#[test]
fn a_new_original_anchors_the_manual_pick_to_its_own_stored_row() {
    let mut t = prepared(json!({}), 8, json!([stored(0,40)]));
    start(&mut t, -1);
    t.picture();
    t.event(Event::Tracks { order_id:t.order().id.clone(), audio:Some("a0".into()), subtitle:Some("s0".into()), secondary_subtitle:None });
    switch(&mut t, json!([stored(0,41),stored(1,42)]), -1);
    assert_eq!(t.order().selected_subtitle.as_deref(), Some("s0"));
    t.picture();
    t.wants(Want::NewLink, false);
    let req = t.asked("/replan");
    t.answer(&req, 200, response(7, json!([stored(0,42),stored(1,41)])));
    t.dress(1);
    assert_eq!(t.order().selected_subtitle.as_deref(), Some("s1"));
}

#[test]
fn pending_explanation_survives_startup_network_retry() {
    let mut t = prepared(json!({"subtitleIndex":0}), 7, json!([]));
    start(&mut t, -1);
    let first = t.order().id.clone();
    let notice = t.order().subtitle_notice.clone();
    assert!(notice.is_some());
    t.fails(Failure::Network);
    let request = t.asked("/replan");
    t.answer(&request, 200, plan("s1", 7, "/renewed"));
    t.dress(1);
    assert_ne!(t.order().id, first);
    assert_eq!(t.order().subtitle_notice, notice);
    // A picture from the superseded decoder cannot spend the notice.
    t.event(Event::Started { order_id:first, at_ms:0, took:Default::default() });
    assert_eq!(t.tell(json!({"do":"command","name":"select_audio_track","trackId":1})), Value::Null);
    assert_eq!(t.orders(), 3);
    assert_eq!(t.order().subtitle_notice, notice);
}

#[test]
fn pending_explanation_survives_audio_only_but_not_explicit_off() {
    for cancel in [false, true] {
        let mut t = prepared(json!({"subtitleIndex":0}), 7, json!([]));
        start(&mut t, -1);
        assert!(t.order().subtitle_notice.is_some());
        if cancel {
            assert_eq!(t.tell(json!({"do":"command","name":"select_subtitle_track","trackId":-1})), Value::Null);
            assert!(matches!(t.player.last(), Some(Command::Tracks { order_id, audio:None, subtitle:None, secondary_subtitle:None }) if *order_id == t.order().id));
        }
        assert_eq!(t.tell(json!({"do":"command","name":"select_audio_track","trackId":1})), Value::Null);
        assert_eq!(t.orders(), 2);
        assert_eq!(t.order().subtitle_notice.is_some(), !cancel);
    }
}

#[test]
fn a_manual_pick_lost_during_renewal_is_explained_once_and_can_return() {
    let mut t = prepared(json!({}), 8, json!([french(0)]));
    start(&mut t, -1);
    t.picture();
    t.event(Event::Tracks { order_id:t.order().id.clone(), audio:Some("a0".into()), subtitle:Some("s0".into()), secondary_subtitle:None });
    let saves = t.pages.iter().filter(|v| v["is"]=="subtitle").count();
    for (n, tracks) in [json!([]), json!([external(0,"other")]), json!([french(1)])].into_iter().enumerate() {
        t.wants(Want::NewLink, false);
        let req = t.asked("/replan");
        let mut reply = response(8, tracks);
        reply["playback_plan"]["session_id"] = "s1".into();
        t.answer(&req, 200, reply);
        t.dress(1);
        assert_eq!(t.order().selected_subtitle.as_deref(), (n==2).then_some("s1"));
        assert_eq!(t.order().subtitle_notice.is_some(), n==0);
        t.picture();
        t.event(Event::Tracks { order_id:t.order().id.clone(), audio:Some("a0".into()), subtitle:t.order().selected_subtitle.clone(), secondary_subtitle:None });
        assert_eq!(t.pages.iter().filter(|v| v["is"]=="subtitle").count(), saves);
    }
}

#[test]
fn phone_off_cancels_a_manual_subtitle_while_it_is_missing() {
    let mut t = prepared(json!({}), 8, json!([french(0)]));
    start(&mut t, -1);
    t.picture();
    t.event(Event::Tracks { order_id:t.order().id.clone(), audio:Some("a0".into()), subtitle:Some("s0".into()), secondary_subtitle:None });
    for tracks in [json!([]), json!([french(0)])] {
        t.wants(Want::NewLink, false);
        let req = t.asked("/replan");
        let mut reply = response(8, tracks);
        reply["playback_plan"]["session_id"] = "s1".into();
        t.answer(&req, 200, reply);
        t.dress(1);
        assert!(t.order().selected_subtitle.is_none(), "Off must survive the track returning");
        t.picture();
        assert_eq!(t.tell(json!({"do":"command","name":"select_subtitle_track","trackId":-1})), Value::Null);
    }
}

fn pinned_download(index: i64, id: u64) -> Value {
    let mut row = stored(index, id);
    row["hearing_impaired"] = false.into();
    row["url"] = format!("/stream/s1/subtitles/{index}.vtt?file_id=8&downloaded_subtitle_id={id}").into();
    row
}

fn downloaded_choice() -> Value {
    json!({"fileId":"8","id":"40","language":"fr","hearingImpaired":false})
}

#[test]
fn original_before_picture_keeps_committed_caption_or_off_on_node_retry() {
    for off in [false, true] {
        let mut t = Trial::new();
        let choices = if off { json!({"subtitleOff":true}) } else {
            json!({"storedSubtitle":downloaded_choice(),"subtitleIndex":1})
        };
        t.open(1, json!({"choices":choices}));
        t.server();
        t.watch(1);
        let ask = t.asked("/start");
        let answer = |url: &str, first, second| {
            let mut reply = plan("s1", 8, url);
            reply["playback_plan"]["subtitle"] = json!({"inventory":[
                pinned_download(0, first), pinned_download(1, second)
            ]});
            reply
        };
        t.answer(&ask, 200, answer("https://node.test/f", 41, 40));
        start(&mut t, 0);
        let old = t.order().id.clone();
        assert_eq!(t.order().selected_subtitle.as_deref(), (!off).then_some("s1"));
        // No picture or Tracks echo. The main server swaps the download rows.
        t.fails(Failure::Media);
        let retry = t.asked("/replan");
        assert_eq!(retry["body"]["quality_preference"], "original");
        t.answer(&retry, 200, answer("/main", 40, 41));
        t.tell(json!({"do":"dress","n":1,"dress":{"title":{"main":"A"},"subtitle":1}}));
        assert_eq!(t.orders(), 2);
        assert_ne!(t.order().id, old);
        assert_eq!(t.order().selected_subtitle.as_deref(), (!off).then_some("s0"));
        assert!(t.quiet("/start") && t.quiet("/replan"));
    }
}

#[test]
fn stored_pick_follows_identity_on_reorder_and_stays_off_after_loss() {
    let mut t = prepared(json!({"storedSubtitle":downloaded_choice(),"subtitleIndex":0}), 8,
        json!([pinned_download(0,41),pinned_download(1,40)]));
    start(&mut t, 0);
    assert_eq!(t.order().selected_subtitle.as_deref(), Some("s1"));
    for (id, expected) in [(40,Some("s0")), (42,None), (40,None)] {
        t.picture();
        t.wants(Want::NewLink, false);
        let req = t.asked("/replan");
        let mut reply = response(8, json!([pinned_download(0,id),pinned_download(1,41)]));
        reply["playback_plan"]["session_id"] = "s1".into();
        t.answer(&req, 200, reply);
        t.dress(1);
        assert_eq!(t.order().selected_subtitle.as_deref(), expected);
    }
    let lost: Vec<_> = t.pages.iter().filter(|v| v["is"]=="storedLost").collect();
    assert_eq!(lost.len(), 1);
    assert_eq!(lost[0]["pick"], downloaded_choice());
    assert!(!t.pages.iter().any(|v| v["is"]=="subtitle"));
}

#[test]
fn stored_pick_must_revalidate_link_even_on_fast_renewal() {
    let mut t = prepared(json!({"storedSubtitle":downloaded_choice()}), 8, json!([pinned_download(0,40)]));
    start(&mut t, 0);
    t.picture();
    t.wants(Want::NewLink, false);
    let req = t.asked("/replan");
    let mut reply = response(8, json!([stored(0,40)]));
    reply["playback_plan"]["session_id"] = "s1".into();
    t.answer(&req, 200, reply);
    assert!(!t.player.iter().any(|c| matches!(c, Command::Renew { .. })));
    t.dress(1);
    assert!(t.order().selected_subtitle.is_none());
}

#[test]
fn stored_pick_respects_off_and_never_follows_a_different_original() {
    for mut choices in [json!({"subtitleOff":true}),json!({"subtitleIndex":-1})] {
        choices["storedSubtitle"] = downloaded_choice();
        let mut t = prepared(choices, 8, json!([pinned_download(0,40)]));
        start(&mut t, 0);
        assert!(t.order().selected_subtitle.is_none());
        assert!(!t.pages.iter().any(|v| v["is"]=="storedLost"));
    }
    let mut t = prepared(json!({"storedSubtitle":downloaded_choice()}), 8, json!([pinned_download(0,40)]));
    start(&mut t, 0);
    t.picture();
    switch(&mut t, json!([pinned_download(0,40)]), 0);
    assert!(t.order().selected_subtitle.is_none());
    assert!(t.pages.iter().any(|v| v["is"]=="storedLost"));
    assert_eq!(t.order().loading, ["Downloaded subtitle unavailable. Subtitles are off."]);
    assert_eq!(t.order().subtitle_notice.as_deref(), Some("Downloaded subtitle unavailable.\nSubtitles are off."));
}

#[test]
fn stored_pick_manual_override_follows_the_new_row_across_renewal() {
    check_manual_override(pinned_download);
}

#[test]
fn stored_pick_manual_override_follows_decimal_ids_without_sync_keys() {
    check_manual_override(|index, id| {
        let mut row = pinned_download(index, id);
        row["stored_subtitle_id"] = id.to_string().into();
        row.as_object_mut().unwrap().remove("sync_key");
        row
    });
}

fn check_manual_override(download: impl Fn(i64, u64) -> Value) {
    let mut t = prepared(json!({"storedSubtitle":downloaded_choice()}), 8,
        json!([download(0,40),download(1,41)]));
    start(&mut t, -1);
    t.picture();
    t.event(Event::Tracks { order_id:t.order().id.clone(), audio:Some("a0".into()), subtitle:Some("s1".into()), secondary_subtitle:None });
    t.wants(Want::NewLink, false);
    let req = t.asked("/replan");
    let mut reply = response(8, json!([download(0,41),download(1,40)]));
    reply["playback_plan"]["session_id"] = "s1".into();
    t.answer(&req, 200, reply);
    assert!(!t.player.iter().any(|c| matches!(c, Command::Renew { .. })),
        "renewing in place would replace the selected download at s1");
    t.dress(1);
    assert_eq!(t.order().selected_subtitle.as_deref(), Some("s0"));
    assert_eq!(t.pages.iter().filter(|v| v["is"]=="subtitle").count(), 1);
    assert!(!t.pages.iter().any(|v| v["is"]=="storedLost"));
}

#[test]
fn stored_pick_rollback_uses_the_new_inventory_of_the_original_file() {
    let mut t = prepared(json!({"storedSubtitle":downloaded_choice()}), 8, json!([pinned_download(0,40)]));
    start(&mut t, -1);
    t.picture();
    let req = switch_to(&mut t, 7, "s1");
    t.answer(&req, 200, json!({"outcome":"terminal","terminal":{"reason":"no"}}));
    let back = t.asked("/start");
    let rows = [pinned_download(0,41),pinned_download(1,40)].map(|mut row| {
        row["url"] = row["url"].as_str().unwrap().replace("/s1/", "/s2/").into();
        row
    });
    t.answer(&back, 200, response(8, json!(rows)));
    t.dress(1);
    assert_eq!(t.order().selected_subtitle.as_deref(), Some("s1"));
    assert!(!t.pages.iter().any(|v| v["is"]=="subtitle" || v["is"]=="storedLost"));
}

#[test]
fn stored_pick_node_recovery_requires_the_original_file() {
    for file in [8,7] {
        let mut t = Trial::new();
        t.open(1, json!({"choices":{"storedSubtitle":downloaded_choice()}}));
        t.server();
        t.watch(1);
        let req = t.asked("/start");
        let mut first = plan("s1", 8, "https://node.test/f");
        first["playback_plan"]["subtitle"] = json!({"inventory":[pinned_download(0,40)]});
        t.answer(&req, 200, first);
        start(&mut t, -1);
        assert_eq!(t.order().selected_subtitle.as_deref(), Some("s0"));
        t.fails(Failure::Media);
        let req = t.asked("/replan");
        let mut reply = plan("s1", file, "/f");
        reply["playback_plan"]["subtitle"] = json!({"inventory":[pinned_download(0,41),pinned_download(1,40)]});
        let before = t.pages.len();
        t.answer(&req, 200, reply);
        if file == 8 {
            t.dress(1);
            assert_eq!(t.order().selected_subtitle.as_deref(), Some("s1"));
        } else {
            assert!(t.films.play.is_none() && t.orders() == 1);
            assert!(!t.pages[before..].iter().any(|p| p["is"] == "dress"));
        }
        assert!(!t.pages.iter().any(|p| p["is"] == "storedLost"));
        assert!(!t.pages.iter().any(|p| p["is"]=="subtitle"));
    }
}
