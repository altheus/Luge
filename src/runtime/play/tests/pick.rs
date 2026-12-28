// Browse, Details and Play share the same Ui, as in the live host. Hold
// the movie Watch across the direct phone/device call or leave it queued.
use super::*;
use crate::runtime::{browse::Browse, client::fixture::as_loan};

fn card(id: &str) -> Value {
    json!({"type":"movie","content_id":id,"title":id,"runtime":90,"genres":["Drama"]})
}

fn click(f: &mut Fixture, browse: &Browse, index: usize) {
    assert!(browse.action("pickDo", &[json!(index)]));
    f.tasks.drain();
}

fn title(play: &Play) -> Value {
    let mut last = None;
    while let Some(effect) = play.ui.take() {
        match effect {
            Effect::Page(kind, _, data) if kind == "pick" => last = Some(data["title"].clone()),
            Effect::Play(..) | Effect::PlayReady(..) | Effect::Failed(..) |
            Effect::Notice(..) => panic!("unexpected result while browsing"),
            _ => {}
        }
    }
    last.expect("expected a Pick page")
}

fn deck(f: &mut Fixture, play: &Play) -> (Browse, u64) {
    deck_with(f, play, card("b"))
}

fn deck_with(f: &mut Fixture, play: &Play, second: Value) -> (Browse, u64) {
    let browse = Browse::new(play.ui.clone());
    browse.on_show("pick");
    play.ui.begin_page("pick", "");
    assert!(browse.show("pick", ""));
    f.tasks.drain();
    let capabilities = f.fetch().0;
    f.answer(capabilities, 200, json!({}));
    click(f, &browse, 0);
    let suggestions = f.fetch().0;
    f.answer(suggestions, 200, json!({"items":[card("a"),second]}));
    click(f, &browse, 1);
    assert_eq!(title(play), "a");
    let (more, Work::Fetch { url, .. }) = f.fetch() else { unreachable!() };
    assert!(url.contains("/recommendations/watch-tonight/cards?"));
    click(f, &browse, 1);
    assert_eq!(title(play), "b");
    (browse, more)
}

fn pending(f: &mut Fixture, browse: &Browse) -> u64 {
    click(f, browse, 0);
    let (watch, command) = f.operation("watch");
    assert_eq!(command["id"], "b");
    let (detail, command) = f.operation("catalogItem");
    assert_eq!(command["id"], "b");
    f.reply(detail, json!({"ok":card("b")}));
    watch
}

fn answer(f: &mut Fixture, id: u64, at: i64) {
    let mut data = watch();
    data["content_id"] = "b".into();
    data["user_data"]["position_seconds"] = at.into();
    f.reply(id, json!({"ok":data}));
}

fn no_pick(play: &Play) {
    assert!(play.ui.at("pick", ""));
    while let Some(effect) = play.ui.take() {
        assert!(!matches!(effect, Effect::Play(..) | Effect::PlayReady(..) |
            Effect::Failed(..) | Effect::Notice(..)), "retired Pick published a result");
    }
}

fn accept_pick(play: &Rc<Play>, at: i64) {
    let mut count = 0;
    while let Some(effect) = play.ui.take() {
        match effect {
            Effect::PlayReady(who, item, start, choices, data) => {
                assert!(!who.temporary());
                assert_eq!(item["Id"], "b");
                assert_eq!(start.as_f64(), Some(at as f64));
                assert_eq!(data["user_data"]["position_seconds"], at);
                assert_eq!(data["versions"], watch()["versions"]);
                play.start_ready(who, item, start, choices, data);
                count += 1;
            }
            Effect::Play(who, item, start, choices) => {
                assert!(!who.temporary());
                assert_eq!(item["Id"], "b");
                assert_eq!(start.as_f64(), Some(at as f64));
                play.start(who, item, start, choices);
                count += 1;
            }
            Effect::Failed(..) | Effect::Notice(..) => panic!("Pick did not start"),
            _ => {}
        }
    }
    assert_eq!(count, 1);
}

#[test]
fn phone_device_and_unconditional_drop_retire_delayed_and_queued_pick_starts() {
    for replacement in ["phone", "returned", "device", "drop"] {
        for queued_first in [false, true] {
            let (mut f, play, host, who) = setup();
            let (browse, _) = deck(&mut f, &play);
            let held = pending(&mut f, &browse);
            if queued_first { answer(&mut f, held, 75); }
            match replacement {
                "phone" | "returned" => {
                    let guest = f.client.loan(as_loan(viewer()), Rc::new(|| {})).unwrap();
                    play.start(guest.clone(), movie(), Value::Null, json!({}));
                    assert!(play.playing().unwrap().same_login(&guest));
                    if replacement == "returned" {
                        guest.end_loan();
                        play.drop_loan(&guest);
                        assert!(play.playing().is_none());
                    }
                }
                "device" => {
                    play.start_remote(who, movie(), json!({"seek":42}), json!({}),
                        json!({"id":"device","attempt":"one","paused":false}));
                    assert_eq!(host.last("open")["remote"]["id"], "device");
                }
                _ => play.drop_play(false),
            }
            if !queued_first { answer(&mut f, held, 75); }
            no_pick(&play);
            assert_eq!(host.all("open").len(), if replacement == "drop" { 0 } else { 1 });
            assert_eq!(play.playing().is_some(), matches!(replacement, "phone" | "device"));
            click(&mut f, &browse, 3);
            assert_eq!(title(&play), "a");
            click(&mut f, &browse, 1);
            assert_eq!(title(&play), "b");
        }
    }
}

#[test]
fn rejected_loan_and_borrowed_only_drop_leave_the_local_pick_intact() {
    for queued_first in [false, true] {
        let (mut f, play, host, _) = setup();
        let (browse, _) = deck(&mut f, &play);
        let held = pending(&mut f, &browse);
        if queued_first { answer(&mut f, held, 81); }
        let refused = f.client.loan(as_loan(viewer()), Rc::new(|| {})).unwrap();
        refused.end_loan();
        play.start(refused, movie(), Value::Null, json!({}));
        play.drop_play(true);
        assert!(host.all("open").is_empty());
        if !queued_first { answer(&mut f, held, 81); }
        accept_pick(&play, 81);
        assert!(queued(&mut f).iter().all(|(_, work)| !matches!(work,
            Work::Silo { command, .. } if command["op"] == "watch")));
        assert_eq!(host.last("watch")["watch"]["user_data"]["position_seconds"], 81);
        assert_eq!(host.last("open")["item"], "b");
    }
}

#[test]
fn an_old_pick_cannot_block_a_new_press_or_publish_a_late_failure() {
    let (mut f, play, host, _) = setup();
    let (browse, _) = deck(&mut f, &play);
    let old = pending(&mut f, &browse);
    play.drop_play(false);
    let fresh = pending(&mut f, &browse);
    f.reply(old, json!({"error":{"network":true}}));
    no_pick(&play);
    answer(&mut f, fresh, 94);
    // Expiry between enqueue and dispatch cannot pair this position with
    // another Watch, even for the same movie.
    play.ui.watches().invalidate(Some("b"));
    accept_pick(&play, 94);
    assert_eq!(host.all("open").len(), 1);
    assert!(queued(&mut f).iter().all(|(_, work)| !matches!(work,
        Work::Silo { command, .. } if command["op"] == "watch")));
    assert_eq!(host.last("watch")["watch"]["user_data"]["position_seconds"], 94);
}

#[test]
fn another_suggestion_still_completes_when_a_device_starts() {
    let (mut f, play, host, who) = setup();
    let (browse, more) = deck(&mut f, &play);
    click(&mut f, &browse, 1);
    assert_eq!(title(&play), "b");
    play.start_remote(who, movie(), json!({"seek":42}), json!({}),
        json!({"id":"device","attempt":"one","paused":false}));
    f.answer(more, 200, json!({"items":[card("c")]}));
    assert_eq!(title(&play), "c");
    assert_eq!(host.last("open")["item"], "m");
    click(&mut f, &browse, 3);
    assert_eq!(title(&play), "b");
}

#[test]
fn cancelled_series_lookup_cannot_start_a_later_episode_read() {
    let (mut f, play, _, _) = setup();
    let mut series = card("b");
    series["type"] = "series".into();
    let (browse, _) = deck_with(&mut f, &play, series);
    click(&mut f, &browse, 0);
    let detail = f.operation("catalogItem").0;
    let seasons = f.operation("seasons").0;
    play.drop_play(false);
    f.reply(detail, json!({"ok":{"type":"series","content_id":"b","title":"b"}}));
    f.reply(seasons, json!({"ok":[{"season_number":1}]}));
    assert!(f.io.take().is_none(), "retired Pick started an episode lookup");
    no_pick(&play);
}

#[test]
fn returning_an_older_loan_cannot_cancel_a_later_pick() {
    let (mut f, play, host, _) = setup();
    let (browse, _) = deck(&mut f, &play);
    let guest = f.client.loan(as_loan(viewer()), Rc::new(|| {})).unwrap();
    play.start(guest.clone(), movie(), Value::Null, json!({}));
    queued(&mut f);
    let id = pending(&mut f, &browse);
    guest.end_loan();
    play.drop_loan(&guest);
    answer(&mut f, id, 76);
    accept_pick(&play, 76);
    assert_eq!(host.last("open")["item"], "b");
    assert!(!play.playing().unwrap().temporary());
    play.drop_loan(&guest);
    assert_eq!(host.all("drop").len(), 1);
    assert!(play.playing().is_some());
}

// Exercise both orders of the Details hook around begin_level. Browse
// always retires the old page read before the new visit is installed.
fn redraw(f: &mut Fixture, play: &Play, browse: &Browse, details_after: bool) {
    assert!(matches!(play.ui.take(), Some(Effect::Show(kind, id)) if kind == "pick" && id.is_empty()));
    browse.on_show("pick");
    if !details_after { play.host.details().on_show("pick"); }
    play.ui.begin_level("pick", "", 1, true);
    if details_after { play.host.details().on_show("pick"); }
    assert!(browse.show("pick", ""));
    f.tasks.drain();
}

#[test]
fn earlier_film_exit_and_settlement_redraw_the_same_pick_without_losing_its_start() {
    for details_after in [false, true] {
        for queued_first in [false, true] {
            let (mut f, play, host, who) = setup();
            play.start_ready(who, movie(), json!(0), json!({}), watch());
            queued(&mut f);
            let (browse, _) = deck(&mut f, &play);
            let id = pending(&mut f, &browse);
            play.event(&json!({"is":"over","how":"back","n":1,"at":46}));
            redraw(&mut f, &play, &browse, details_after);
            assert_eq!(title(&play), "b");
            play.event(&json!({"is":"stopped","n":1}));
            if queued_first { answer(&mut f, id, 63); }
            redraw(&mut f, &play, &browse, details_after);
            if !queued_first { answer(&mut f, id, 63); }
            accept_pick(&play, 63);
            assert_eq!(host.all("open").len(), 2);
            assert_eq!(host.last("open")["item"], "b");
        }
    }
}

#[test]
fn returning_to_pick_or_pushing_an_identical_level_never_revives_play() {
    for back in [true, false] {
        for queued_first in [false, true] {
            let (mut f, play, host, _) = setup();
            let (browse, _) = deck(&mut f, &play);
            let held = pending(&mut f, &browse);
            if queued_first { answer(&mut f, held, 75); }
            if back {
                browse.on_show("rails");
                play.ui.begin_level("rails", "home", 2, false);
                host.details.on_show("rails");
            }
            browse.on_show("pick");
            play.ui.begin_level("pick", "", 1, back);
            host.details.on_show("pick");
            assert!(browse.show("pick", ""));
            f.tasks.drain();
            if !queued_first { answer(&mut f, held, 75); }
            assert_eq!(title(&play), "b");
            no_pick(&play);
        }
    }
}

#[test]
fn previous_during_episode_resolution_cannot_force_a_watch_for_the_old_series() {
    let (mut f, play, _, _) = setup();
    let mut series = card("b");
    series["type"] = "series".into();
    let (browse, _) = deck_with(&mut f, &play, series);
    click(&mut f, &browse, 0);
    let detail = f.operation("catalogItem").0;
    let seasons = f.operation("seasons").0;
    f.reply(detail, json!({"ok":{"type":"series","content_id":"b","title":"b"}}));
    f.reply(seasons, json!({"ok":[{"season_number":1}]}));
    let episodes = f.operation("episodes").0;
    click(&mut f, &browse, 3);
    assert_eq!(title(&play), "a");
    f.reply(episodes, json!({"ok":[{"content_id":"e","season_number":1,"episode_number":1}]}));
    assert!(f.io.take().is_none(), "obsolete episode forced a Watch");
    no_pick(&play);
}

#[test]
fn a_phone_start_also_silences_a_delayed_pick_error() {
    let (mut f, play, host, who) = setup();
    let (browse, _) = deck(&mut f, &play);
    let held = pending(&mut f, &browse);
    play.start(who, movie(), json!({"seek":48}), json!({}));
    f.reply(held, json!({"error":{"network":true}}));
    no_pick(&play);
    assert_eq!(host.last("open")["item"], "m");
}
