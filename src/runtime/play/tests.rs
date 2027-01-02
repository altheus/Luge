mod standalone;
#[cfg(feature = "player")]
mod end;
mod p7_consent;
use super::*;
use crate::runtime::{
    client::fixture::{viewer, Fixture},
    transport::{Reply, Work},
    ui::Effect,
};

#[path = "../rooms/entry_tests.rs"]
mod room_tests;

struct Bridge {
    details_reads: Cell<usize>,
    details: Details,
    calls: RefCell<Vec<Value>>,
    snapshot: RefCell<Value>,
}

impl Bridge {
    fn record(&self, value: Value) { self.calls.borrow_mut().push(value); }
    fn all(&self, name: &str) -> Vec<Value> {
        self.calls.borrow().iter().filter(|v| v["do"] == name).cloned().collect()
    }
    fn last(&self, name: &str) -> Value { self.all(name).pop().expect("expected host call") }
}

impl Host for Bridge {
    #[cfg(feature = "player")]
    fn autoplay_current(&self, n: u64, order: &str) -> bool {
        matches!((n,order), (1,"order-a") | (2,"order-b") | (3,"order-c") | (4,"order-d"))
    }
    #[cfg(feature = "player")]
    fn shelf_current(&self, n: u64, order: &str) -> bool {
        matches!((n,order), (1,"order-a") | (2,"order-b") | (3,"order-c") | (4,"order-d"))
    }
    #[cfg(feature = "player")]
    fn shelf_origin(&self, n: u64, order: &str, at_ms: u64) -> Option<(String, String, f64)> {
        self.shelf_current(n, order).then(|| ("8".into(), String::new(), at_ms as f64 / 1000.0))
    }
    fn film(&self, message: Value) -> Value {
        let snapshot = message["do"] == "snapshot";
        self.record(message);
        if snapshot { self.snapshot.borrow().clone() } else { Value::Null }
    }
    fn account_headers(&self, who: &Session) -> client::Result<Value> {
        Ok(json!({"X-Profile-Id":who.fields()["profileId"]}))
    }
    fn details(&self) -> Details {
        self.details_reads.set(self.details_reads.get() + 1);
        self.details.clone()
    }
    fn opened(&self, n: u64, _: &Session, item_id: &str, snapshot: Value) {
        self.record(json!({"do":"opened","n":n,"item":item_id,"film":snapshot}));
    }
    fn closed(&self, n: u64, _: &Session) { self.record(json!({"do":"closed","n":n})); }
    fn stopped(&self, n: u64, _: &Session) { self.record(json!({"do":"stopped","n":n})); }
    fn left(&self, item: &Value, position: f64, watched: bool) {
        self.record(json!({"do":"left","id":item["Id"],"position":position,"watched":watched}));
    }
    fn outdate(&self, _: &Session) { self.record(json!({"do":"outdate"})); }
    fn settled(&self, ids: &[String]) { self.record(json!({"do":"settled","ids":ids})); }
    fn log(&self, words: &str) { self.record(json!({"do":"log","words":words})); }
}

fn setup() -> (Fixture, Rc<Play>, Rc<Bridge>, Session) {
    let f = Fixture::new(viewer());
    f.saved.store.borrow_mut().set("silo-webos-device-id".into(), "fixture".into());
    let ui = Ui::fixture(&f);
    let who = ui.session().unwrap();
    let host = Rc::new(Bridge {
        details_reads: Cell::new(0),
        details: Details::new(ui.clone()), calls: RefCell::default(),
        snapshot: RefCell::new(json!({"sessionId":"first","isLoading":true})),
    });
    let play = Play::new(ui, host.clone());
    (f, play, host, who)
}

fn movie() -> Value { json!({"Id":"m","Name":"Title","Type":"Movie","ProductionYear":2020}) }
fn episode() -> Value {
    json!({"Id":"e","Type":"Episode","Name":"Opening","SeriesName":"Series","LibraryId":"library",
        "ParentIndexNumber":2,"IndexNumber":3,"SeriesId":"s","Overview":"Ending",
        "PosterUrl":"/still","BackdropUrl":"/scene","BackdropThumbhash":"still"})
}
fn watch() -> Value {
    json!({"content_id":"m","user_data":{"position_seconds":90},"versions":[{
        "file_id":8,"codec_video":"hevc","container":"mkv","video_tracks":[{"dv_profile":7}],
        "resolution":"2160p","marker_segments":[],"audio_tracks":[
            {"index":4,"language":"en","codec":"truehd","channels":8},{"index":6,"codec":"dts"}]}]})
}

fn queued(f: &mut Fixture) -> Vec<(u64, Work)> {
    f.tasks.drain();
    std::iter::from_fn(|| f.io.take()).collect()
}

fn operation(queue: &[(u64, Work)], name: &str) -> u64 {
    queue.iter().find_map(|(id, work)| match work {
        Work::Silo { command, .. } if command["op"] == name => Some(*id),
        _ => None,
    }).expect("expected operation")
}

#[test]
fn ready_watch_is_the_one_opened_with_manual_original_audio_and_restart_zero() {
    let (mut f, play, host, who) = setup();
    play.ui.begin_page("film", "m");
    let choices = json!({"fileId":"8","pinsVersion":true,"audioIndex":4,"sleep":"end"});
    play.start_ready(who, movie(), json!(0), choices.clone(), watch());
    let calls = host.calls.borrow();
    assert_eq!(calls[0]["do"], "open");
    assert_eq!(calls[1]["do"], "snapshot");
    assert_eq!(calls[2]["do"], "opened");
    assert_eq!(calls[2]["film"]["isLoading"], true);
    assert_eq!(calls[0]["choices"], choices);
    assert_eq!(calls[0]["sleep"], "end");
    assert_eq!(calls[0]["start"], 0);
    assert_eq!(calls[0]["explicit"], false);
    assert_eq!(calls[0]["title"]["sub"], "2020");
    drop(calls);
    let mut keys = vec![];
    for (id, work) in queued(&mut f) {
        let Work::Fetch { url, .. } = work else { panic!("ready Watch and file markers must not be re-read") };
        let key = url.split_once("keys=").unwrap().1;
        keys.push(key.to_owned());
        match key {
            "playback.next_up_enabled" => f.answer(id, 200, json!({"items":[{"key":key,"value":true}]})),
            "playback.auto_play_next" => f.answer(id, 200, json!({"items":[{"key":key,"value":false}]})),
            "playback.next_up_prompt_seconds" => f.answer(id, 200, json!({"items":[{"key":key,"value":20}]})),
            _ => f.answer(id, 404, json!({})),
        }
    }
    assert_eq!(keys.len(), 10);
    assert_eq!(host.last("watch")["watch"], watch());
    let extras = host.all("extras");
    assert!(extras.iter().any(|e| e["extras"]["plays_on"] == false));
    assert!(extras.iter().any(|e| e["extras"]["prompt"] == 20));
    assert_eq!(extras.last().unwrap()["extras"], json!({"all":true}));
    assert!(play.ui.at("film", "m"));
}

#[test]
fn phone_controls_follow_the_current_native_session_and_keep_the_last_sample() {
    let (_f, play, host, who) = setup();
    let remote = json!({"id":"destination","attempt":"one","paused":true});
    play.start_remote(who, movie(), json!({"seek":8.5}), json!({"fileId":8}), remote.clone());
    let open = host.last("open");
    assert_eq!(open["remote"], remote);
    assert_eq!(open["explicit"], true);
    assert_eq!(open["start"], 8.5);
    host.snapshot.replace(Value::Null);
    assert_eq!(play.snapshot().unwrap()["sessionId"], "first");
    assert_eq!(play.command(&json!({"sessionId":"old","name":"stop"})).unwrap_err(), "Playback changed.");
    assert!(host.all("command").is_empty());
    play.command(&json!({"sessionId":"first","name":"pause","n":999,"do":"drop"})).unwrap();
    assert_eq!(host.last("command")["n"], 1);
    play.drop_play(true);
    assert!(play.playing().is_some());
    play.drop_play(false);
    play.drop_play(false);
    assert!(play.command(&json!({"name":"pause"})).is_err());
    assert_eq!(host.all("drop").len(), 1);
    assert_eq!(host.all("closed").len(), 1);
}

#[test]
fn close_cancels_pending_watch_extras_and_cast_without_launching_another_read() {
    let (mut f, play, host, who) = setup();
    play.start(who.clone(), movie(), Value::Null, json!({}));
    assert!(host.last("open").get("start").is_none());
    play.event(&json!({"is":"cast","order":"first","n":1}));
    let pending = queued(&mut f);
    let reading = operation(&pending, "watch");
    play.drop_play(false);
    play.start(who, movie(), json!(0), json!({}));
    play.drop_play(false);
    f.reply(reading, json!({"ok":watch()}));
    for (id, work) in pending {
        if matches!(work, Work::Fetch { .. }) { f.answer(id, 200, json!({"items":[]})); }
    }
    assert!(f.io.take().is_none());
    for name in ["watch", "extras", "cast"] { assert!(host.all(name).is_empty()); }
    assert_eq!(host.all("open").len(), 2);
}

#[test]
fn stale_viewer_cannot_open_or_publish_settlement_to_a_replacement() {
    let (mut f, play, host, who) = setup();
    play.start(who.clone(), episode(), json!(0), json!({}));
    play.event(&json!({"is":"over","how":"back","n":1,"at":85.5}));
    assert_eq!(host.last("left")["position"], 85.5);
    assert!(host.all("settled").is_empty());
    play.ui.forget();
    play.forget();
    play.start(who, movie(), json!(0), json!({}));
    play.event(&json!({"is":"stopped","n":1}));
    assert!(queued(&mut f).is_empty());
    assert_eq!(host.all("open").len(), 1);
    assert!(host.all("settled").is_empty());
    assert_eq!(host.all("stopped").len(), 1);
}

#[test]
fn neighbouring_season_is_warm_and_uses_its_own_choices_then_settles_once() {
    let (mut f, play, host, who) = setup();
    play.start_ready(who, episode(), json!(55), json!({"sleep":15,"fileId":8}), watch());
    let open = host.last("open");
    assert_eq!(open["title"]["sub"], "S2 E3 · Opening");
    assert_eq!(open["title"]["code"], "S2:E3");
    for key in ["overview", "poster", "backdrop"] { assert_eq!(open["title"][key], ""); }
    assert!(open.get("wash").is_none());
    for (id, work) in queued(&mut f) {
        if let Work::Silo { command, .. } = work {
            assert_eq!(command["op"], "episodes");
            assert_eq!(command["library"], "library");
            f.reply(id, json!({"ok":[{"season_number":2,"episode_number":2,"content_id":"previous"}]}));
        }
    }
    let (id, _) = f.operation("seasons");
    f.reply(id, json!({"ok":[{"season_number":5},{"season_number":3}]}));
    let (id, command) = f.operation("episodes");
    assert_eq!(command["season"], 3);
    f.reply(id, json!({"ok":[{"season_number":3,"episode_number":1,"content_id":"next","title":"Next"}]}));
    assert!(host.all("extras").iter().any(|e| e["extras"]["next"]["name"] == "Next"));
    play.event(&json!({"is":"over","how":"next","n":1,"count":3}));
    let next = host.last("open");
    assert_eq!(next["item"], "next");
    assert_eq!(next["count"], 3);
    assert_eq!(next["start"], 0);
    assert_eq!(next["choices"], json!({}));
    assert_eq!(next["goes_on"], true);
    assert!(host.all("left").is_empty());
    play.event(&json!({"is":"over","how":"back","n":1,"at":90}));
    play.event(&json!({"is":"stopped","n":1}));
    assert!(play.playing().is_some());
    assert!(play.action("__film", &[json!(r#"{"is":"over","how":"ended","n":2,"at":77}"#)]));
    assert_eq!(host.last("left")["watched"], true);
    play.event(&json!({"is":"stopped","n":2}));
    play.event(&json!({"is":"stopped","n":2}));
    assert_eq!(host.all("settled"), [json!({"do":"settled","ids":["next","s"]})]);
}

#[test]
fn loan_can_only_finish_its_own_late_start_after_return() {
    let (mut f, play, host, who) = setup();
    let mut guest = viewer();
    guest["profileId"] = "guest".into();
    guest["accessToken"] = "synthetic-guest".into();
    let loan = f.client.loan(crate::runtime::client::fixture::as_loan(guest), Rc::new(|| {})).unwrap();
    play.start(loan.clone(), movie(), json!(0), json!({}));
    play.event(&json!({"is":"ask","id":9,"n":1,"method":"POST","path":"/playback/start","body":"{}"}));
    let pending = queued(&mut f);
    let id = pending.iter().find_map(|(id, work)| match work {
        Work::Fetch { url, heads, .. } if url.ends_with("/playback/start") => {
            assert!(heads.contains("Bearer synthetic-guest"));
            Some(*id)
        }
        _ => None,
    }).unwrap();
    play.drop_play(true);
    loan.end_loan();
    play.start(who, movie(), json!(0), json!({}));
    play.event(&json!({"is":"over","n":1,"how":"back","at":27,"notice":"old"}));
    f.answer(id, 200, json!({"outcome":"playable","playback_plan":{"session_id":"late","url":"private"}}));
    let answer = host.last("answer");
    assert_eq!(answer["id"], 9);
    assert_eq!(answer["heads"], json!({}));
    let body: Value = serde_json::from_str(text(&answer["body"])).unwrap();
    assert_eq!(body["playback_plan"], json!({"session_id":"late"}));
    assert!(host.all("stopped").is_empty());
    assert!(host.all("left").is_empty());
    assert!(play.ui.take().is_none());
    queued(&mut f);
    let stop = json!({"is":"ask","n":1,"id":10,"method":"DELETE","path":"/playback/late",
        "body":json!({"stop_id":"receipt"}).to_string()});
    play.event(&stop);
    f.tasks.drain();
    let (id, Work::Fetch { heads, method, body, .. }) = f.fetch() else { panic!("expected stop") };
    assert_eq!(method, "DELETE");
    assert_eq!(body, text(&stop["body"]));
    assert!(heads.contains("x-profile-id: guest") && heads.contains("Bearer synthetic-guest"));
    f.answer(id, 204, Value::Null);
    assert_eq!(host.last("answer")["status"], 204);
    play.event(&json!({"is":"stopped","n":1}));
    play.event(&stop);
    assert!(queued(&mut f).is_empty());
    assert_eq!(host.all("stopped").len(), 1);
    assert!(!play.playing().unwrap().temporary());
}

#[test]
fn loan_exit_and_failed_open_never_write_local_progress() {
    let (mut f, play, host, who) = setup();
    let loan = f.client.loan(crate::runtime::client::fixture::as_loan(viewer()), Rc::new(|| {})).unwrap();
    play.start(loan, movie(), json!(0), json!({}));
    play.event(&json!({"is":"over","n":1,"how":"ended","at":95,"notice":"Stopped"}));
    play.event(&json!({"is":"stopped","n":1}));
    assert!(matches!(play.ui.take(), Some(Effect::Notice(words)) if words == "Stopped"));
    play.start_ready(who, movie(), json!(0), json!({"fileId":8,"pinsVersion":true}), watch());
    f.tasks.drain();
    play.event(&json!({"is":"over","n":2,"how":"cannot"}));
    assert!(matches!(play.ui.take(), Some(Effect::Notice(words)) if words.contains("mkv, hevc, truehd 8 channels")));
    for name in ["left","outdate","settled"] { assert!(host.all(name).is_empty()); }
}

#[test]
fn native_answer_preserves_backoff_and_queued_starts_are_cancelled_before_dispatch() {
    let (mut f, play, host, who) = setup();
    play.start_ready(who, movie(), json!(0), json!({}), watch());
    queued(&mut f);
    let ask = json!({"is":"ask","n":1,"id":1,"method":"POST","path":"/playback/start","body":"{}"});
    play.event(&ask);
    f.tasks.drain();
    let (id, _) = f.fetch();
    f.io.deliver(id, Reply::Http(Some(Rc::new(crate::http::Answer {
        status:429, heads:vec![("rETRY-After".into()," 3 ".into())], body:b"busy".to_vec(),
    }))));
    f.tasks.drain();
    assert_eq!(host.last("answer"), json!({"do":"answer","id":1,"status":429,"wait":"3","body":"busy",
        "heads":{"X-Profile-Id":"one"}}));
    let mut later = ask;
    later["id"] = 2.into();
    play.event(&later);
    play.drop_play(false);
    assert!(queued(&mut f).is_empty());
    assert_eq!(host.last("answer")["status"], 0);
}

#[test]
fn phone_uses_cached_portrait_then_refreshes_only_the_current_series() {
    for (url, safe) in [("https://art.test/season",true), ("https://art.test/x?st=bad",false)] {
        let (mut f, play, _host, who) = setup();
        let mut item = episode();
        item["EpisodePosterUrl"] = url.into();
        play.start_ready(who, item, json!(0), json!({}), watch());
        queued(&mut f);
        assert_eq!(play.snapshot().unwrap()["posterUrl"].as_str(), safe.then_some(url));
        f.tasks.drain();
        let (id, command) = f.operation("catalogItem");
        assert_eq!(command["id"], "s");
        f.reply(id, json!({"ok":{"type":"series","content_id":"s","poster_url":"https://art.test/fresh"}}));
        assert_eq!(play.snapshot().unwrap()["posterUrl"], "https://art.test/fresh");
        play.ui.forget();
        assert!(play.snapshot().is_none());
    }
}

#[test]
fn series_poster_is_lazy_and_never_uses_an_episode_still_or_a_retired_snapshot() {
    let (mut f, play, host, who) = setup();
    play.start_ready(who.clone(), episode(), json!(0), json!({}), watch());
    queued(&mut f);
    assert!(play.snapshot().unwrap().get("posterUrl").is_none());
    assert!(play.snapshot().unwrap().get("overview").is_none());
    f.tasks.drain();
    let (id, command) = f.operation("catalogItem");
    assert_eq!(command["id"], "s");
    assert_eq!(command["library"], "library");
    assert!(f.io.take().is_none());
    f.reply(id, json!({"ok":{"type":"series","content_id":"s","poster_url":"https://art.test/a","overview":" Show "}}));
    let snapshot = play.snapshot().unwrap();
    assert_eq!(snapshot["posterUrl"], "https://art.test/a");
    assert_eq!(snapshot["overview"], "Show");
    play.ui.cards(&who).unwrap().borrow_mut().protect_episodes(true, false);
    assert_eq!(play.snapshot().unwrap()["overview"], "Ending");
    let before = host.all("snapshot").len();
    play.ui.forget();
    assert!(play.snapshot().is_none());
    assert_eq!(host.all("snapshot").len(), before);
}

#[test]
fn cast_shares_reads_per_play_falls_back_to_series_and_rejects_late_answers() {
    let (mut f, play, host, who) = setup();
    play.start_ready(who.clone(), episode(), json!(0), json!({}), watch());
    queued(&mut f);
    for order in ["a","b"] { play.event(&json!({"is":"cast","n":1,"order":order})); }
    f.tasks.drain();
    let (id, _) = f.operation("photoWidths");
    f.reply(id, json!({"ok":true}));
    let (id, own) = f.operation("titleDetails");
    assert_eq!(own["photo"], "player");
    assert_eq!(own["id"], "e");
    assert_eq!(own["library"], "library");
    assert!(f.io.take().is_none());
    f.reply(id, json!({"ok":{"item":{"type":"episode","content_id":"e","logo_url":"https://art.test/logo"}}}));
    let (id, series) = f.operation("titleDetails");
    assert_eq!(series["id"], "s");
    assert_eq!(series["library"], "library");
    assert_eq!(series["photo"], "player");
    let people = (0..60).map(|i| json!({"name":i.to_string(),"role":"B","photoUrl":"https://art.test/c"}))
        .collect::<Vec<_>>();
    f.reply(id, json!({"ok":{"item":{"type":"series","content_id":"s"},"extras":{"cast":people}}}));
    let cast = host.all("cast");
    assert_eq!(cast.len(), 2);
    assert_ne!(cast[0]["order"], cast[1]["order"]);
    assert_eq!(cast[0]["logo"], "https://art.test/logo");
    assert_eq!(list(&cast[0]["people"]).len(), 30);
    assert_eq!(cast[0]["people"][0]["photo"], "https://art.test/c");
    for (i, person) in list(&cast[0]["people"]).iter().enumerate() {
        assert_eq!(person["name"], i.to_string());
    }
    play.start_ready(who, movie(), json!(0), json!({}), watch());
    play.event(&json!({"is":"cast","n":2,"order":"new"}));
    let id = operation(&queued(&mut f), "titleDetails");
    f.reply(id, json!({"error":{"network":true}}));
    play.event(&json!({"is":"cast","n":2,"order":"retry"}));
    let id = operation(&queued(&mut f), "titleDetails");
    play.drop_play(false);
    f.reply(id, json!({"ok":{"item":{"type":"movie","content_id":"m"},"extras":{"cast":people}}}));
    assert_eq!(host.all("cast").len(), 2);
}

#[test]
fn dress_waits_for_preferences_and_keeps_native_inventory_indices() {
    let (mut f, play, host, who) = setup();
    play.start_ready(who, movie(), json!(0), json!({}), watch());
    queued(&mut f);
    play.event(&json!({"is":"dress","n":1,"file":"8","sound":4,
        "inventory":[{"combined_index":42,"codec":"subrip","language":"en","hearing_impaired":true}]}));
    let pending = queued(&mut f);
    assert!(host.all("dress").is_empty());
    let timer = pending.iter().find_map(|(id, work)| match work {
        Work::Timer(wait) if wait.as_millis() == 1000 => Some(*id),
        _ => None,
    }).unwrap();
    f.io.deliver(timer, Reply::Elapsed);
    f.tasks.drain();
    let message = host.last("dress");
    let dress = &message["dress"];
    assert_eq!(list(&dress["sounds"]).len(), 2);
    assert!(!text(&dress["files"]["8"]).is_empty());
    assert!(text(&dress["subtitles"]["42"]["detail"]).contains("SDH"));
    assert!(dress["subtitles"]["42"].get("flags").is_none());
}

#[test]
fn previous_reports_the_current_place_and_keeps_the_episode_page_in_focus() {
    let (mut f, play, host, who) = setup();
    play.ui.begin_page("series", "s");
    play.start_ready(who, episode(), json!(0), json!({}), watch());
    for (id, work) in queued(&mut f) {
        if let Work::Silo { command, .. } = work {
            assert_eq!(command["op"], "episodes");
            f.reply(id, json!({"ok":[{"season_number":2,"episode_number":1,"content_id":"e1"},
                {"season_number":2,"episode_number":2,"content_id":"e2"},
                {"season_number":2,"episode_number":4,"content_id":"e4"}]}));
        }
    }
    play.event(&json!({"is":"over","n":1,"how":"previous","count":8,"at":71}));
    assert_eq!(host.last("left")["position"].as_f64(), Some(71.0));
    assert_eq!(host.last("open")["item"], "e2");
    assert_eq!(host.last("open")["count"], 0);
    assert_eq!(host.last("open")["goes_on"], true);
    assert!(matches!(play.ui.take(), Some(Effect::Show(kind,id)) if kind == "series" && id == "s"));
    play.event(&json!({"is":"stopped","n":1}));
    assert_eq!(host.last("settled")["ids"], json!(["e","s"]));
    assert!(play.playing().is_some());
}

#[test]
fn legacy_markers_and_explicit_track_picks_use_the_current_watch_series() {
    let (mut f, play, host, who) = setup();
    let mut detail = watch();
    detail["series_id"] = "show".into();
    detail["versions"][0].as_object_mut().unwrap().remove("marker_segments");
    let item = json!({"Id":"m","Type":"Episode","SeriesId":"show","Name":"Opening"});
    play.start_ready(who, item, json!(0), json!({}), detail);
    let id = operation(&queued(&mut f), "markers");
    f.reply(id, json!({"ok":[{"start":1}]}));
    assert_eq!(host.last("extras")["extras"]["markers"], json!([{"start":1}]));
    play.event(&json!({"is":"sound","n":1,"track":{"language":"en","codec":"truehd"},"index":4}));
    play.event(&json!({"is":"subtitle","n":1,"track":null}));
    let writes = queued(&mut f);
    assert_eq!(writes.len(), 2);
    for (id, work) in writes {
        match work {
            Work::Silo { command, .. } => {
                assert_eq!(command["op"], "seriesAudio");
                assert_eq!(command["id"], "show");
                assert_eq!(command["index"], 4);
                assert_eq!(command["track"]["codec"], "truehd");
                f.reply(id, json!({"ok":{}}));
            }
            Work::Fetch { method, url, body, .. } => {
                assert_eq!(method, "PUT");
                assert!(url.ends_with("/subtitle-prefs/show"));
                let pick: Value = serde_json::from_str(&body).unwrap();
                assert_eq!(pick["subtitle_mode"], "off");
                f.answer(id, 204, Value::Null);
            }
            _ => panic!("unexpected write"),
        }
    }
    play.drop_play(false);
    play.event(&json!({"is":"sound","n":1,"track":{},"index":6}));
    assert!(queued(&mut f).is_empty());
}

mod review;

mod parity;
mod shuffle;

mod pick;

#[test]
fn audio_review_live_pick_rejects_another_series_or_movie_watch() {
    for (item, content, series) in [
        (movie(), "m", "s"), (episode(), "e", "other"), (episode(), "wrong", "s"),
    ] {
        let (mut f, play, _, who) = setup();
        let mut detail = watch();
        detail["content_id"] = content.into();
        detail["series_id"] = series.into();
        play.start_ready(who, item, json!(0), json!({}), detail);
        queued(&mut f);
        play.event(&json!({"is":"sound","n":1,"track":{"codec":"dts"},"index":6}));
        assert!(queued(&mut f).is_empty(), "saved audio from a different title");
    }
}

// Route the real Phone command and its receipt through the live Play
// controller. The fake native host records any command that got through.
struct NextControl(Rc<Play>, Rc<Bridge>);

impl crate::runtime::phone::Host for NextControl {
    fn phones(&self, order: Value) { self.1.record(order); }
    fn playing(&self) -> Option<Session> { self.0.playing() }
    fn snapshot(&self) -> Option<Value> { self.0.snapshot() }
    fn command(&self, command: &Value) -> Result<(), String> { self.0.command(command) }
    fn phone_ready(&self, _: u64) -> bool { unreachable!() }
    fn film(&self, _: Value) -> Value { unreachable!() }
    fn request_pin(&self, _: &str, _: Rc<dyn Fn(bool)>) -> Option<u64> { unreachable!() }
    fn withdraw_pin(&self, _: u64) { unreachable!() }
    fn start(&self, _: Session, _: Value, _: Value, _: Value) { unreachable!() }
    fn start_remote(&self, _: Session, _: Value, _: Value, _: Value, _: Value) { unreachable!() }
    fn drop_play(&self, _: bool) { unreachable!() }
    fn end_loan(&self, _: &Session) { unreachable!() }
    fn drop_loan(&self, _: &Session) { unreachable!() }
}

fn next_with_audio_change(failed: bool, contextual: bool) {
    let (mut f, play, host, who) = setup();
    let mut detail = watch();
    detail["content_id"] = "e".into();
    detail["series_id"] = "s".into();
    play.start_ready(who.clone(), episode(), json!(0), json!({}), detail);
    for (id, work) in queued(&mut f) {
        if let Work::Silo { command, .. } = work {
            assert_eq!(command["op"], "episodes");
            f.reply(id, json!({"ok":[{"season_number":2,"episode_number":2,"content_id":"before"},
                {"season_number":2,"episode_number":4,"content_id":"after","title":"Next"}]}));
        }
    }
    assert!(host.all("extras").iter().any(|e| e["extras"]["next"]["name"] == "Next"));
    let phone = crate::runtime::phone::Phone::new(play.ui.clone(), Rc::new(NextControl(play.clone(), host.clone())));
    let snapshot = json!({"sessionId":"first","isPlaying":true,"hasNextEpisode":true,
        "contextActions":[{"id":"7","name":"play_next"}]});
    host.snapshot.replace(snapshot.clone());
    phone.opened(1, &who, "e", snapshot);
    play.event(&json!({"is":"sound","n":1,"track":{"codec":"dts"},"index":6}));
    let put = operation(&queued(&mut f), "seriesAudio");
    if failed { f.reply(put, json!({"error":{"status":503}})); }
    let next = if contextual { json!({"name":"context_action","value":"7","sessionId":"first"}) }
        else { json!({"name":"play_next","sessionId":"first"}) };
    phone.wire(&json!({"do":"command","n":41,"command":next}));
    let receipt = host.last("did");
    assert_eq!(receipt["n"], 41);
    assert_eq!(receipt["code"], "command_failed");
    assert!(text(&receipt["message"]).to_lowercase().contains("audio"));
    assert!(host.all("command").is_empty() && host.all("closed").is_empty());
    assert_eq!(play.snapshot().unwrap()["sessionId"], "first");
    host.snapshot.borrow_mut()["contextActions"] = json!([{"id":"8","name":"skip_intro"}]);
    play.command(&json!({"name":"context_action","value":"8"})).unwrap();
    play.command(&json!({"name":"pause"})).unwrap();
    assert_eq!(host.all("command").len(), 2);
    if !failed {
        f.reply(put, json!({"ok":null}));
        phone.wire(&json!({"do":"command","n":42,"command":{"name":"play_next","sessionId":"first"}}));
        assert_eq!(host.last("did"), json!({"do":"did","n":42}));
        assert_eq!(host.last("command")["name"], "play_next");
    }
}

#[test]
fn audio_blocker_phone_next_declines_pending_and_failed_saves_before_native_advance() {
    for failed in [false, true] { next_with_audio_change(failed, false); }
}

#[test]
fn audio_blocker_phone_context_next_refuses_without_disabling_skip_or_pause() {
    for failed in [false, true] { next_with_audio_change(failed, true); }
}

mod captions;
mod upper_viewer;

#[test]
fn stored_pick_is_local_to_a_verified_watch() {
    for route in ["ordinary","remote","wrong","local"] {
        let (_f, play, host, who) = setup();
        let choices = json!({"fileId":"8","subtitleIndex":3,"storedSubtitle":{
            "fileId":"8","id":"40","language":"fr","hearingImpaired":false}});
        match route {
            "ordinary" => play.start(who, movie(), json!(0), choices),
            "remote" => play.start_remote(who, movie(), json!({"seek":8.5}), choices, json!({"attempt":"x"})),
            _ => {
                let mut detail = watch();
                if route=="wrong" { detail["content_id"]="another".into(); }
                play.start_ready(who, movie(), json!(0), choices, detail);
            }
        }
        let sent = host.last("open");
        assert_eq!(sent["choices"].get("storedSubtitle").is_some(), route=="local", "{route}");
        assert_eq!(sent["choices"]["subtitleIndex"],3);
        if route=="wrong" { assert_eq!(sent["choices"]["subtitleOff"],true); }
    }
}

#[test]
fn stored_pick_loss_reaches_details_only_for_the_current_run_viewer_and_choice() {
    let (_f, play, host, who) = setup();
    let pick = json!({"fileId":"8","id":"40","language":"fr","hearingImpaired":false});
    for _ in 0..2 {
        play.start_ready(who.clone(), movie(), json!(0), json!({"storedSubtitle":pick}), watch());
    }
    let before = host.details_reads.get();
    play.event(&json!({"is":"storedLost","n":1,"pick":pick}));
    play.event(&json!({"is":"storedLost","n":2,"pick":{"id":"99"}}));
    assert_eq!(host.details_reads.get(), before);
    play.event(&json!({"is":"storedLost","n":2,"pick":pick}));
    assert_eq!(host.details_reads.get(), before + 1);
    play.ui.forget();
    let after = host.details_reads.get();
    play.event(&json!({"is":"storedLost","n":2,"pick":pick}));
    assert_eq!(host.details_reads.get(), after);
}

#[test]
fn subtitle_identity_live_never_saves_to_another_series() {
    for (item, content, series) in [
        (movie(), "m", "s"), (episode(), "e", "other"), (episode(), "wrong", "s"),
    ] {
        let (mut f, play, _, who) = setup();
        let mut detail = watch();
        detail["content_id"] = content.into();
        detail["series_id"] = series.into();
        play.start_ready(who, item, json!(0), json!({}), detail);
        queued(&mut f);
        play.event(&json!({"is":"subtitle","n":1,"track":null}));
        assert!(queued(&mut f).is_empty(), "saved subtitles from a different title");
    }
}

#[test]
fn decoded_retry_drops_the_old_copy_number_and_returns_only_the_play_reference() {
    let (_f,play,host,who)=setup();
    play.ui.begin_page("film","m");
    play.start_ready(who,movie(),json!(0),json!({"subtitleIndex":0}),watch());
    let n=host.last("open")["n"].clone();
    play.event(&json!({"is":"over","n":n,"how":"back","at":53.5,"offerLocalAudio":"7",
        "sound":6,"audioMix":["dts"],"captionFrom":n}));
    let again=host.last("open");
    assert_eq!(again["captionFrom"],n);
    assert_eq!(again["choices"]["fileId"],"7");
    assert!(again["choices"].get("subtitleIndex").is_none());
    assert_eq!(again["choices"]["subtitleOff"],true);
}

#[test]
fn passthrough_refusal_plays_on_decoded_without_changing_settings() {
    for p81 in [false, true] {
        let (f, play, host, who) = setup();
        super::local::set_local_force_audio_passthrough(&mut f.saved.store.borrow_mut(), "dts");
        play.ui.begin_page("film", "m");
        play.start_ready(who.clone(), movie(), json!(0), json!({"fileId":"8","subtitleIndex":2}), watch());
        let n = host.last("open")["n"].clone();
        play.event(&json!({"is":"over","n":n,"how":"back","at":53.5,"offerLocalAudio":"8","sound":6,"audioMix":["dts"],"localP81":p81,"recoveryUsed":true}));
        assert_eq!(host.all("open").len(), 2, "no question first");
        {
            let again = host.last("open");
            assert!(again.get("convert").is_none());
            assert_eq!(again.get("localP81").is_some(), p81);
            assert_eq!(again["recoveryUsed"], true);
            assert_eq!(again["localAudio"], "8");
            assert_eq!(again["audioMix"], json!(["dts"]));
            assert_eq!(again["start"], 53.5);
            assert_eq!(again["choices"]["fileId"], "8");
            assert_eq!(again["choices"]["pinsVersion"], true);
            assert_eq!(again["choices"]["audioIndex"], 6);
            assert_eq!(again["choices"]["subtitleIndex"], 2);
        }
        assert_eq!(super::local::local_force_audio_passthrough(&f.saved.store.borrow()), "dts");
        play.start_ready(who, movie(), json!(0), json!({}), watch());
        assert!(host.last("open").get("localAudio").is_none());
    }
}

#[test]
fn conversion_is_opt_in_and_does_not_change_the_next_play() {
    for accept in [false, true] {
        let (_f, play, host, who) = setup();
        play.ui.begin_page("film", "m");
        play.start_ready(who.clone(), movie(), json!(0), json!({}), watch());
        let n = host.last("open")["n"].clone();
        play.event(&json!({"is":"over","n":n,"how":"cannot","at":12,"offerConversion":"8"}));
        assert_eq!(host.all("open").len(), 1);
        play.ui.choose(play.ui.current_panel(), usize::from(accept));
        assert_eq!(host.all("open").len(), 1 + usize::from(accept));
        if accept {
            let again = host.last("open");
            assert_eq!(again["convert"], true);
            assert_eq!(again["start"], 12);
            assert_eq!(again["choices"]["fileId"], "8");
        }
        play.start_ready(who, movie(), json!(0), json!({}), watch());
        assert!(host.last("open").get("convert").is_none());
    }
}

#[test]
fn conversion_never_transplants_track_numbers_between_files() {
    for original in [json!("7"), json!(8), json!("8")] {
        let (_f, play, host, who) = setup();
        play.ui.begin_page("film", "m");
        let choices = json!({"fileId":original,"audioIndex":3,"subtitleIndex":2});
        play.start_ready(who, movie(), json!(0), choices, watch());
        let n = host.last("open")["n"].clone();
        play.event(&json!({"is":"over","n":n,"how":"cannot","at":12,"offerConversion":"8"}));
        play.ui.choose(play.ui.current_panel(), 1);
        let again = host.last("open");
        let choices = &again["choices"];
        assert_eq!(choices["fileId"], "8");
        if original == "7" {
            assert!(choices.get("audioIndex").is_none());
            assert!(choices.get("subtitleIndex").is_none());
            assert_eq!(choices["subtitleOff"], true);
        } else {
            assert_eq!(choices["audioIndex"], 3);
            assert_eq!(choices["subtitleIndex"], 2);
        }
    }
}

#[test]
fn conversion_keeps_a_verified_stored_pick_only_on_its_own_file() {
    for file in ["8", "7"] {
        let (_f, play, host, who) = setup();
        play.ui.begin_page("film", "m");
        let pick = json!({"fileId":"8","id":"40","language":"fr","hearingImpaired":false});
        play.start_ready(who, movie(), json!(0), json!({"fileId":"8","storedSubtitle":pick}), watch());
        let n = host.last("open")["n"].clone();
        play.event(&json!({"is":"over","n":n,"how":"cannot","at":12,"offerConversion":file}));
        play.ui.choose(play.ui.current_panel(), 1);
        let again = host.last("open");
        let choices = &again["choices"];
        if file == "8" {
            assert_eq!(choices["storedSubtitle"], pick);
        } else {
            assert!(choices.get("storedSubtitle").is_none());
            assert_eq!(choices["subtitleOff"], true);
        }
    }
}

mod audio_round;

#[test]
fn next_up_requires_known_settings_except_on_a_proven_legacy_server() {
    for (enabled, auto, revision, expected) in [
        (None, Some(true), 33, false), (Some(true), None, 33, false),
        (None, Some(true), 32, true), (None, Some(false), 32, false),
        (None, Some(true), 0, false), (Some(true), Some(true), 33, true),
        (Some(false), Some(true), 33, false), (Some(true), Some(false), 33, false),
    ] {
        let (mut f, play, host, who) = setup();
        play.ui.begin_page("film","m");
        play.start_ready(who, movie(), json!(0), json!({}), watch());
        for (id, work) in queued(&mut f) {
            let Work::Fetch { url, .. } = work else { continue };
            let Some((_,key)) = url.split_once("keys=") else { continue };
            let value = match key {
                "playback.next_up_enabled" => enabled,
                "playback.auto_play_next" => auto,
                _ => continue,
            };
            if let Some(value) = value {
                f.answer(id,200,json!({"items":[{"key":key,"value":value}]}));
            } else { f.answer(id,503,json!({})); }
        }
        for (id, work) in queued(&mut f) {
            if matches!(work,Work::Fetch { url,.. } if url.ends_with("/settings/contract")) {
                f.answer(id,200,json!({"revision":revision}));
            }
        }
        let extras = host.all("extras");
        let answer = extras.iter().find_map(|e| e["extras"]["plays_on"].as_bool());
        assert_eq!(answer,Some(expected),"{enabled:?} {auto:?} {revision}");
        let visible = extras.iter().find_map(|e| e["extras"]["show_next"].as_bool());
        assert_eq!(visible, Some(enabled.unwrap_or(revision == 32)));
    }
}

#[test]
fn only_the_matching_automatic_relaunch_inherits_pause() {
    for key in ["offerLocalAudio","offerConversion","offerP81"] {
        for paused in [false,true] {
            let (_f,play,host,who)=setup();
            play.ui.begin_page("film","m");
            play.start_ready(who,movie(),json!(0),json!({}),watch());
            assert!(host.last("open").get("retryPaused").is_none());
            let n=host.last("open")["n"].clone();
            let mut over=json!({"is":"over","n":n,"how":"back","at":47.123,"retryPaused":paused,
                "autoConvert":key=="offerConversion","sound":0,"audioMix":["ac3"],"p81Mix":["ac3"],"conversionMix":["ac3"]});
            over[key]="8".into();
            play.event(&over);
            play.event(&over);
            assert_eq!(host.all("open").len(),2);
            let next=host.last("open");
            assert_eq!(next["retryPaused"]==true,paused,"{key}");
            assert_eq!(next["start"],47.123);
            assert_eq!(next["choices"]["fileId"],"8");
        }
    }
}

#[test]
fn live_off_replaces_opening_choices_and_a_retry_cannot_follow_a_viewer() {
    for leave in [false,true] {
        let (_f,play,host,who)=setup();
        play.ui.begin_page("film","m");
        play.start_ready(who,movie(),json!(0),json!({"subtitleIndex":0,"storedSubtitle":{"fileId":"7"}}),watch());
        let n=host.last("open")["n"].clone();
        if leave { play.ui.forget(); }
        play.event(&json!({"is":"over","n":n,"how":"back","at":53.5,"offerLocalAudio":"7",
            "sound":6,"audioMix":["dts"],"captionOff":true}));
        assert_eq!(host.all("open").len(),if leave {1} else {2});
        if !leave {
            let again=host.last("open");
            assert!(again.get("captionFrom").is_none());
            assert!(again["choices"].get("subtitleIndex").is_none());
            assert!(again["choices"].get("storedSubtitle").is_none());
            assert_eq!(again["choices"]["subtitleOff"],true);
        }
    }
}

#[test]
fn quality_follow_confirmed_conversion_only_carries_its_own_resolved_mix() {
    for accept in [false,true] {
        let (_f,play,host,who)=setup();
        play.ui.begin_page("film","m");
        play.start_ready(who,movie(),json!(0),json!({}),watch());
        let n=host.last("open")["n"].clone();
        let mix=json!(["truehd","Atmos",8]);
        play.event(&json!({"is":"over","n":n,"how":"cannot","at":12,
            "offerConversion":"8","sound":9,"conversionMix":mix}));
        assert_eq!(host.all("open").len(),1);
        play.ui.choose(play.ui.current_panel(),usize::from(accept));
        assert_eq!(host.all("open").len(),1+usize::from(accept));
        if accept {
            let again=host.last("open");
            assert_eq!(again["convert"],true);
            assert_eq!(again["choices"]["fileId"],"8");
            assert_eq!(again["choices"]["audioIndex"],9);
            assert_eq!(again["conversionMix"],mix);
        }
    }
}

#[test]
fn automatic_conversion_opens_once_and_cannot_replay_a_stale_event() {
    let (_f,play,host,who)=setup();
    play.ui.begin_page("film","m");
    play.start_ready(who,movie(),json!(0),json!({}),watch());
    let n=host.last("open")["n"].clone();
    let msg=json!({"is":"over","n":n,"how":"cannot","at":67.123,"offerConversion":"8",
        "autoConvert":true,"sound":9,"conversionMix":["flac",6]});
    play.event(&msg);
    play.event(&msg);
    assert_eq!(host.all("open").len(),2);
    let next=host.last("open");
    assert_eq!(next["convert"],true);
    assert_eq!(next["recoveryUsed"],true);
    assert_eq!(next["start"],67.123);
    assert_eq!(next["choices"]["fileId"],"8");
    assert_eq!(next["choices"]["audioIndex"],9);
    assert_eq!(next["conversionMix"],msg["conversionMix"]);
}

/// Exercise the same launch, track preference and transport paths as the page.
pub(crate) fn recovery_launch(room: bool, paused: bool, guest: bool, detail: Value) -> [Value; 3] {
    let (mut f, play, host, who) = setup();
    let who = if guest {
        let mut fields = viewer();
        fields["profileId"] = "guest".into();
        f.client.loan(crate::runtime::client::fixture::as_loan(fields), Rc::new(|| {})).unwrap()
    } else { who };
    let choices = json!({"fileId":detail["versions"][0]["file_id"],"pinsVersion":true,"audioIndex":1});
    if room {
        let n = play.room_start(who, movie(), choices, detail, 4, 23.5).unwrap();
        play.room_command(n, if paused { "pause" } else { "play" }, 0.0);
    } else {
        play.start_ready(who, movie(), json!({"seek":143.5}), choices, detail);
        play.command(&json!({"name":if paused { "pause" } else { "play" }})).unwrap();
    }
    f.tasks.drain();
    [host.last("open"), host.last("watch"), host.last(if room { "roomApply" } else { "command" })]
}

pub(crate) fn bookmark_page(detail: Value, start: Value, choices: Value) -> impl FnMut(&Value) -> [Value; 2] {
    saving_page(detail, start, choices, None)
}

pub(crate) fn saving_page(detail: Value, start: Value, choices: Value, failed: Option<bool>) -> impl FnMut(&Value) -> [Value; 2] {
    let (mut f, play, host, who) = setup();
    let mut item = movie();
    item["RunTimeTicks"] = json!(60_000_000_000u64);
    play.ui.cards(&who).unwrap().borrow_mut().card(&item, false, false).unwrap();
    play.ui.begin_page("film", "m");
    host.details.on_show("film");
    assert!(host.details.show("film", "m"));
    let id = operation(&queued(&mut f), "watch");
    f.reply(id, json!({"ok":detail}));
    let read = host.details.film("m").unwrap().watch.unwrap();
    play.start_ready(who.clone(), item, start, choices, read);
    let mut saving = None;
    move |event| {
        if let Some(failed) = failed.filter(|_| !event.is_null() && saving.is_none()) {
            play.event(&json!({"is":"sound","n":1,"index":0,"ordinal":0,"track":detail["versions"][0]["audio_tracks"][0]}));
            let id = operation(&queued(&mut f), "seriesAudio");
            if failed { f.reply(id, json!({"error":{"status":503}})); }
            saving = Some(if failed { "Not saved" } else { "Saving…" });
            assert_eq!(play.ui.watches().audio_label(&who, "m"), saving);
            let run = play.on().unwrap();
            let choice = json!({"fileId":"8","audioIndex":0,"pinsVersion":true});
            play.start(who.clone(), movie(), json!(0), choice.clone());
            play.open(run.who.clone(), movie(), json!(0), json!({}), Launch { goes_on:true, played:1, ..Launch::default() });
            play.start_remote(who.clone(), movie(), json!(0), choice, json!({"attempt":"move"}));
            assert_eq!(host.all("open").len(), 1);
        }
        if !event.is_null() { play.event(event); }
        if saving.is_some() {
            assert_eq!(host.all("open").len(), 2, "bound retry blocked");
            for (_, work) in queued(&mut f) {
                match work {
                    Work::Silo { command, .. } => assert!(!matches!(text(&command["op"]),
                        "seriesAudio" | "clearSeriesAudio" | "watch"), "{command}"),
                    Work::Fetch { url, .. } => assert!(!url.contains("/audio-prefs/")),
                    _ => {}
                }
            }
            assert_eq!(play.ui.watches().audio_label(&who, "m"), saving);
            assert_ne!(host.last("watch")["audioUnavailable"], true);
        }
        assert!(!queued(&mut f).iter().any(|(_, work)| matches!(work,
            Work::Silo { command, .. } if command["op"] == "watch")), "expected a cached Watch");
        if play.playing().is_some() {
            let open = host.last("open");
            let watch = host.last("watch");
            assert_eq!(open["n"], watch["n"]);
            [open, watch]
        } else {
            let watch = host.details.film("m").unwrap().watch.unwrap();
            [host.all("left").last().map_or(Value::Null, |v| v["position"].clone()),
                watch["user_data"]["position_seconds"].clone()]
        }
    }
}

pub(in crate::runtime) fn room_fixture() -> (Ui, Rc<Play>, Session) {
    let (_f, play, _, who) = setup();
    (play.ui.clone(), play, who)
}

#[test]
fn bookmark_stall_accepted_conversion_is_scoped_to_the_originating_run() {
    for stale in [true, false] {
        let (_f, play, host, who) = setup();
        play.ui.begin_page("film", "m");
        play.start_ready(who.clone(), movie(), json!(0), json!({}), watch());
        let n = host.last("open")["n"].clone();
        play.event(&json!({"is":"over","n":n,"how":"cannot","at":83,"retryBookmark":90.5,"offerConversion":"8"}));
        let panel = play.ui.current_panel();
        if stale { play.start_ready(who, episode(), json!(0), json!({}), watch()); }
        play.ui.choose(panel, 1);
        assert_eq!(host.all("open").len(), 2);
        let next = host.last("open");
        if stale { assert!(next.get("retryBookmark").is_none()); }
        else { assert_eq!(next["retryBookmark"], 90.5); }
    }
}

pub(crate) fn borrowed_launch(guest: bool, detail: Value) -> [Value; 2] {
    let (mut f, play, host, who) = setup();
    let choices = json!({"fileId":"8","pinsVersion":true,"audioIndex":0});
    if guest {
        let mut fields = viewer();
        fields["profileId"] = "guest".into();
        let loan = f.client.loan(crate::runtime::client::fixture::as_loan(fields), Rc::new(|| {})).unwrap();
        play.start_ready(loan, movie(), json!(90), choices, detail);
    } else {
        play.start_remote(who, movie(), json!(83), choices,
            json!({"attempt":"11111111-2222-4333-8444-555555555555"}));
        let id = operation(&queued(&mut f), "watch");
        f.reply(id, json!({"ok":detail}));
    }
    f.tasks.drain();
    [host.last("open"), host.last("watch")]
}

#[cfg(feature = "player")]
mod shelf;

#[test]
fn whole_class_blank_watch_heading() {
    let (_f, play, _host, who) = setup();
    let item = json!({"Id":"e","Type":"Episode","Name":"Episode","SeriesName":"Known"});
    let title = play.title(&who,&item,&json!({"title":" ","series_title":" "})).unwrap();
    assert_eq!(title["main"],"Known");
    assert_eq!(title["name"],"Episode");
}
