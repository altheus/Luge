use super::*;
use crate::runtime::details::shuffle::fixture_pick;

fn picks(next: &str) -> Value {
    let card = |id: &str| json!({"content_id":id,"type":"episode","series_id":"s","season_number":1,
        "episode_number":3,"series_title":"Series","title":"Episode","position_seconds":91});
    json!({"id":"test-1","scope":{"kind":"series","id":"s"},"current":card("e"),"next":card(next)})
}

#[test]
fn shuffle_zero_start_refresh_and_back_stop_are_run_scoped() {
    for how in ["back", "previous", "stop"] {
        let (mut f, play, host, who) = setup();
        play.ui.begin_page("series", "s");
        let mut detail = watch();
        detail["content_id"] = "e".into();
        detail["series_id"] = "s".into();
        play.start_shuffle(who, fixture_pick(&picks("other")), detail, Some(2));
        let opened = host.last("open");
        assert_eq!(opened["start"], 0);
        assert_eq!(opened["count"], 2);
        assert_eq!(opened["choices"], json!({}));
        assert_eq!(opened["shuffle"], true);
        let queue = queued(&mut f);
        assert!(!queue.iter().any(|(_, work)| matches!(work, Work::Silo { command, .. }
            if command["op"] == "episodes" || command["op"] == "seasons")));
        let id = queue.iter().find_map(|(id, work)| match work {
            Work::Fetch { method:"GET", url, .. } if url.ends_with("/shuffles/test-1") => Some(*id),
            _ => None,
        }).unwrap();
        f.answer(id, 200, picks("replacement"));
        let run = play.on().unwrap();
        assert!(run.previous.borrow().is_none());
        assert_eq!(run.next.borrow().as_ref().unwrap()["Id"], "replacement");
        play.event(&json!({"is":"over","n":1,"how":how,"at":12}));
        play.event(&json!({"is":"over","n":1,"how":"next"}));
        let after = queued(&mut f);
        let deletes = after.iter().filter(|(_, work)| matches!(work, Work::Fetch { method:"DELETE", url, .. }
            if url.ends_with("/shuffles/test-1"))).count();
        assert_eq!(deletes, usize::from(how == "stop"));
        assert_eq!(host.all("open").len(), 1);
        assert!(play.playing().is_none());
    }
}

#[test]
fn a_shuffle_uses_autoplay_independently_of_the_episode_card() {
    for auto in [true,false] {
        let (mut f,play,host,who) = setup();
        play.ui.begin_page("series","s");
        let mut detail = watch();
        detail["content_id"] = "e".into();
        detail["series_id"] = "s".into();
        play.start_shuffle(who,fixture_pick(&picks("other")),detail,None);
        for (id,work) in queued(&mut f) {
            let Work::Fetch {url,..} = work else {continue};
            let Some((_,key)) = url.split_once("keys=") else {continue};
            if matches!(key,"playback.auto_play_next" | "playback.next_up_enabled") {
                f.answer(id,200,json!({"items":[{"key":key,"value":key=="playback.auto_play_next" && auto}]}));
            }
        }
        assert!(host.all("extras").iter().any(|e| e["extras"]["plays_on"]==auto));
    }
}

#[test]
fn only_transient_shuffle_failures_keep_the_confirmed_next_item() {
    for (status,expected) in [(503,Some("other")),(403,None),(404,None),(200,None)] {
        let (mut f,play,_,who)=setup();
        play.ui.begin_page("series","s");
        let mut detail=watch();
        detail["content_id"]="e".into();
        detail["series_id"]="s".into();
        play.start_shuffle(who,fixture_pick(&picks("other")),detail,None);
        let mut wrong=picks("unrelated");
        wrong["scope"]["id"]="wrong".into();
        let requests=queued(&mut f);
        let id=requests.iter().find_map(|(id,work)| match work {
            Work::Fetch {url,..} if url.ends_with("/shuffles/test-1") => Some(*id),
            _ => None,
        }).unwrap();
        f.answer(id,status,wrong);
        let run=play.on().unwrap();
        assert_eq!(run.next.borrow().as_ref().and_then(|item| item["Id"].as_str()),expected,"{status}");
        assert!(run.previous.borrow().is_none());
    }
}

#[test]
fn manual_shuffle_binds_the_displayed_card_and_only_positive_counts_allow_replacement() {
    use super::super::shuffle::playback_advance;
    use crate::runtime::details::shuffle::Advance;
    for (status, shown) in [(200, "fresh"), (503, "cached")] {
        let (mut f, play, _, who) = setup();
        play.ui.begin_page("series", "s");
        let mut detail = watch();
        detail["content_id"] = "e".into();
        detail["series_id"] = "s".into();
        play.start_shuffle(who, fixture_pick(&picks("cached")), detail, None);
        let id = queued(&mut f).into_iter().find_map(|(id, work)| match work {
            Work::Fetch { url, .. } if url.ends_with("/shuffles/test-1") => Some(id),
            _ => None,
        }).unwrap();
        f.answer(id, status, picks("fresh"));
        let run = play.on().unwrap();
        let manual = json!({"count":0});
        assert_eq!(playback_advance(&manual, &run), Some(Advance::Confirmed(shown.into())));
        assert_eq!(playback_advance(&manual, &run), None);
        for bad in [json!({}), json!({"Id":" "}), json!({"Id":2})] {
            run.next.replace(Some(bad));
            assert_eq!(playback_advance(&manual, &run), None);
        }
        for bad in [json!({}), json!({"count":-1}), json!({"count":"1"})] {
            run.next.replace(Some(json!({"Id":"fresh"})));
            assert_eq!(playback_advance(&bad, &run), None);
        }
        run.next.replace(Some(json!({"Id":"fresh"})));
        assert_eq!(playback_advance(&json!({"count":2}), &run), Some(Advance::Automatic(2)));
    }
}
