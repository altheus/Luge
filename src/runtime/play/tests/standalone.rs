use super::*;
use crate::runtime::library::cards::catalog_card;

fn film() -> Value {
    catalog_card(&json!({"type":"movie","content_id":"m","title":"Title","year":2020}))
}

const CONTINUATION: [&str; 3] = [
    "playback.next_up_enabled", "playback.auto_play_next", "playback.next_up_prompt_seconds",
];

fn settings(f: &mut Fixture) -> Vec<(u64, String)> {
    queued(f).into_iter().filter_map(|(id, work)| {
        let Work::Fetch { url, .. } = work else { return None };
        url.split_once("keys=").map(|(_, key)| (id, key.to_owned()))
    }).collect()
}

#[test]
fn film_completes_once_without_waiting_for_continuation_settings() {
    let (mut f, play, host, who) = setup();
    play.ui.begin_page("film","m");
    play.start_ready(who, film(), json!(0), json!({"fileId":"8","pinsVersion":true,"audioIndex":4}), watch());
    let reads = settings(&mut f);
    for (id, key) in &reads {
        if CONTINUATION.contains(&key.as_str()) { continue }
        assert!(!host.all("extras").iter().any(|e| e["extras"]["all"] == true));
        f.answer(*id, 200, json!({"items":[{"key":key,"value":null}]}));
    }
    let extras = host.all("extras");
    assert_eq!(extras.iter().filter(|e| e["extras"]["all"] == true).count(), 1);
    assert_eq!(extras.last().unwrap()["extras"], json!({"all":true}));
    assert_eq!(reads.len(), 7);
}

#[test]
fn ambiguous_cards_and_episodes_keep_continuation_reads() {
    // Calendar uses Movie for unknown types, even when there are no episode numbers.
    let calendar = json!({"Id":"m","Name":"Title","Type":"Movie","ProductionYear":2020,"UserData":{"Played":false}});
    let mut cases = vec![calendar, episode()];
    for (field, value) in [
        ("Type", Value::Null), ("Type", json!("Video")), ("Id", json!(" ")),
        ("SeriesId", json!("s")), ("SeriesName", json!("Series")),
        ("ParentIndexNumber", json!(0)), ("IndexNumber", json!(1)),
        ("IndexNumberEnd", json!(2)), ("SpannedEpisodes", json!([{"Id":"other"}])),
    ] {
        let mut item = film();
        item[field] = value;
        cases.push(item);
    }
    for item in cases {
        let (mut f, play, _, who) = setup();
        play.start_ready(who, item.clone(), json!(0), json!({}), watch());
        let reads = settings(&mut f);
        assert_eq!(reads.len(), 10, "{item}");
        for key in CONTINUATION { assert!(reads.iter().any(|(_, k)| k == key), "{item}"); }
    }
}

#[test]
fn film_replies_after_close_or_viewer_change_are_ignored() {
    for close in [true, false] {
        let (mut f, play, host, who) = setup();
        play.start_ready(who, film(), json!(0), json!({}), watch());
        let reads = settings(&mut f);
        assert_eq!(reads.len(), 7);
        if close { play.drop_play(false); } else { play.ui.forget(); }
        for (id, key) in reads {
            f.answer(id, 200, json!({"items":[{"key":key,"value":true}]}));
        }
        assert!(host.all("extras").is_empty());
    }
}

#[test]
fn room_and_shuffle_keep_their_own_movie_reads() {
    let (mut f, play, _, who) = setup();
    assert_eq!(play.room_start(who, film(), json!({}), watch(), 1, 0.0), Some(1));
    let keys: Vec<_> = settings(&mut f).into_iter().map(|(_, key)| key).collect();
    assert_eq!(keys, ["player.video_skip_back_seconds", "player.video_skip_forward_seconds",
        "playback.subtitle_appearance", "playback.subtitle_brightness"]);

    let (mut f, play, _, who) = setup();
    play.ui.begin_page("series", "s");
    let row = json!({"type":"episode","content_id":"e","series_id":"s"});
    let mut pick = crate::runtime::details::shuffle::fixture_pick(&json!({
        "id":"queue", "scope":{"kind":"series","id":"s"}, "current":row, "next":row
    }));
    pick.current = film();
    play.start_shuffle(who, pick, watch(), None);
    let reads = settings(&mut f);
    assert_eq!(reads.len(), 9);
    assert!(reads.iter().any(|(_, k)| k == "playback.auto_play_next"));
    assert!(reads.iter().any(|(_, k)| k == "playback.next_up_prompt_seconds"));
}

#[test]
fn film_keeps_the_same_settings_and_waits_for_uncached_markers() {
    let run = |item| {
        let (mut f, play, host, who) = setup();
        let mut detail = watch();
        detail["versions"][0].as_object_mut().unwrap().remove("marker_segments");
        play.start_ready(who, item, json!(0), json!({}), detail);
        let work = queued(&mut f);
        let markers = operation(&work, "markers");
        for (id, task) in work {
            let Work::Fetch { url, .. } = task else { continue };
            let key = url.split_once("keys=").unwrap().1;
            let value = match key {
                "playback.intro_skip_mode" => json!("ask"),
                "playback.auto_skip_credits" => json!(false),
                "playback.auto_skip_recap" => json!(true),
                "player.video_skip_back_seconds" => json!(10),
                "player.video_skip_forward_seconds" => json!(30),
                "playback.subtitle_appearance" => json!({"fontSize":"small"}),
                "playback.subtitle_brightness" => json!({"sdr":90,"hdr":70,"dolbyVision":60}),
                "playback.next_up_enabled" | "playback.auto_play_next" => json!(true),
                "playback.next_up_prompt_seconds" => json!(15),
                _ => panic!("unexpected setting {key}"),
            };
            f.answer(id, 200, json!({"items":[{"key":key,"value":value}]}));
        }
        assert!(!host.all("extras").iter().any(|e| e["extras"]["all"] == true));
        f.reply(markers, json!({"ok":[{"start":1}]}));
        host.all("extras").into_iter().map(|e| e["extras"].clone()).collect::<Vec<_>>()
    };
    let mut fallback = film();
    fallback.as_object_mut().unwrap().remove("SpannedEpisodes");
    let mut expected = run(fallback);
    assert!(expected.contains(&json!({"show_next":true,"plays_on":true})));
    assert!(expected.contains(&json!({"prompt":15})));
    expected.retain(|e| e.get("prompt").is_none() && e.get("plays_on").is_none());
    assert_eq!(expected.len(), 9);
    assert_eq!(expected[7], json!({"markers":[{"start":1}]}));
    assert_eq!(expected[8], json!({"all":true}));
    assert_eq!(run(film()), expected);
}
