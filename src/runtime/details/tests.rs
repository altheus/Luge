use super::*;
use crate::runtime::{
    catalog::browse::set_show_missing_episodes,
    client::fixture::{viewer, Fixture, HOME},
    transport::{Reply, Work},
    ui::Effect,
};

fn setup(child: bool) -> (Fixture, Details) {
    let mut session = viewer();
    session["profileIsChild"] = child.into();
    let f = Fixture::new(session);
    f.saved.store.borrow_mut().set("silo-webos-device-id".into(), "fixture".into());
    let pages = Details::new(Ui::fixture(&f));
    (f, pages)
}

fn begin(pages: &Details, kind: &str, id: &str) {
    pages.ui.begin_page(kind, id);
    pages.on_show(kind);
}

fn last_page(pages: &Details, kind: &str) -> Value {
    let mut last = None;
    while let Some(effect) = pages.ui.take() {
        match effect {
            Effect::Page(k, id, value) if k == kind => {
                if kind != "panel" {
                    assert!(crate::view::Message::read(kind, id, &value.to_string()).is_ok());
                }
                last = Some(value);
            }
            Effect::Failed(..) => panic!("unexpected page failure"),
            Effect::Play(..) | Effect::PlayReady(..) => panic!("unexpected playback while drawing a page"),
            _ => {}
        }
    }
    last.expect("expected a page")
}

fn play(pages: &Details) -> (Value, Value, Value) {
    while let Some(effect) = pages.ui.take() {
        match effect {
            Effect::PlayReady(who, item, at, choices, watch) => {
                assert!(!who.temporary());
                assert!(watch.is_object());
                return (item, at, choices);
            }
            Effect::Play(who, item, at, choices) => {
                assert!(!who.temporary());
                assert_eq!(item["Type"], "Extra", "a title must carry its resolved Watch");
                return (item, at, choices);
            }
            _ => {}
        }
    }
    panic!("expected Play")
}

fn ready(pages: &Details) -> (Value, Value, Value, Value) {
    while let Some(effect) = pages.ui.take() {
        match effect {
            Effect::PlayReady(who, item, at, choices, watch) => {
                assert!(who.same_login(&pages.ui.session().unwrap()));
                assert!(watch["readAt"].is_number());
                return (item, at, choices, watch);
            }
            Effect::Play(..) => panic!("lost the resolved Watch"),
            _ => {}
        }
    }
    panic!("expected PlayReady")
}

fn restart_watch(f: &mut Fixture, pages: &Details, expected: &str) {
    f.tasks.drain();
    while let Some(effect) = pages.ui.take() {
        assert!(!matches!(effect, Effect::Play(..) | Effect::PlayReady(..)), "restart beat Watch");
    }
    let mut read = None;
    while let Some((id, work)) = f.io.take() {
        match work {
            Work::Timer(delay) => assert_eq!(delay.as_millis(), 250),
            Work::Silo { command, .. } => {
                assert_eq!(command["op"], "watch");
                assert_eq!(command["id"], expected);
                assert!(read.replace(id).is_none());
            }
            _ => panic!("unexpected restart request"),
        }
    }
    reply(f, read.expect("fresh episode Watch"), fixture_watch_for(expected));
}

fn reply(f: &mut Fixture, id: u64, value: Value) { f.reply(id, json!({"ok":value})); }

fn fixture_watch() -> Value { fixture_watch_for("e") }

fn fixture_watch_for(id: &str) -> Value {
    json!({"series_id":"s/1", "content_id":id, "effective_subtitle_mode":"always",
        "effective_subtitle_language":"en",
        "versions":[{"file_id":8,"resolution":"2160p","video_tracks":[{"dv_profile":7}],
            "codec_audio":"truehd","audio_tracks":[
                {"index":4,"language":"deu","default":true,"codec":"dts","profile":"DTS-HD MA"},
                {"index":6,"language":"jpn","codec":"truehd","channels":8}],
            "subtitle_tracks":[
                {"index":10,"language":"en","codec":"hdmv_pgs_subtitle","title":"English SDH","hearing_impaired":true},
                {"index":13,"language":"de"},
                {"index":20,"language":"por_BR","codec":"subrip","external":true},
                {"index":26,"language":"fr","codec":"ass","external":true,"forced":true}]},
            {"file_id":10,"resolution":"720p"}]})
}

// Resolve independent, optional page requests in whatever order the runtime
// polls them. Hold Watch back for stale replies and immediate Play.
fn film_visit(f: &mut Fixture, pages: &Details, library: Option<&str>) -> u64 {
    begin(pages, "grid", "search");
    let who = pages.ui.session().unwrap();
    let mut item = json!({"Id":"m","Name":"Title","Type":"Movie","RunTimeTicks":1200000000});
    if let Some(id) = library { item["LibraryId"] = id.into(); }
    pages.ui.cards(&who).unwrap().borrow_mut().card(&item, false, false).unwrap();
    begin(pages, "film", "m");
    assert!(pages.show("film", "m"));
    pending_film_watch(f, library)
}

fn pending_film_watch(f: &mut Fixture, library: Option<&str>) -> u64 {
    f.tasks.drain();
    let mut held = None;
    let mut detail = false;
    while let Some((id, work)) = f.io.take() {
        let Work::Silo { command, .. } = work else { panic!("expected title read") };
        match text(&command["op"]) {
            "watch" => {
                assert_eq!(command["library"].as_str(), library);
                assert_eq!(command["device"], "fixture");
                assert!(held.replace(id).is_none());
            }
            "titleDetails" => {
                detail = true;
                assert_eq!(command["library"].as_str(), library);
                reply(f, id, json!({"item":{"type":"movie","content_id":"m","title":"Title","user_rating":2},
                    "extras":{"tagline":"A tagline","crew":[{"role":" Director ","name":"One"},
                        {"role":"director","name":"Two"},{"role":"director","name":"Three"}],
                        "cast":[{"personId":"a","name":"A","role":"Hero"}],
                        "trailers":[{"kind":"youtube","title":"Online","youtubeKey":"demo"},
                            {"kind":"local","title":"Clip","contentId":"extra","durationSeconds":91}]}}));
            }
            "similar" => reply(f, id, json!([{"content_id":"r","type":"movie","title":"Related"}])),
            "photoWidths" | "personalLists" | "membership" => reply(f, id, json!(false)),
            _ => panic!("unexpected film operation"),
        }
    }
    assert!(detail);
    held.unwrap()
}

fn pick(pages: &Details, label: &str, occurrence: usize) {
    let panel = last_page(pages, "panel");
    let index = list(&panel["lines"]).iter().enumerate()
        .filter(|(_, row)| row["label"] == label).nth(occurrence).unwrap().0;
    pages.ui.choose(pages.ui.current_panel(), index);
}

#[test]
fn franchise_is_profile_scoped_and_a_retired_read_cannot_publish() {
    for stale in [false, true] {
        let (mut f, pages) = setup(false);
        let who = pages.ui.session().unwrap();
        let library = pages.ui.library(&who).unwrap();
        let pending = Shared::default();
        library.bind_libraries(pending.clone());
        let _watch = film_visit(&mut f, &pages, Some("7"));
        assert!(last_page(&pages, "film")["franchise"].is_null());
        pending.finish(Ok(json!([{"id":7,"boxSetsEnabled":true}])));
        f.tasks.drain();
        let (n, Work::Fetch { method, url, heads, body }) = f.fetch() else { unreachable!() };
        assert_eq!(method, "GET");
        assert!(body.is_empty() && heads.lines().any(|h| h == "x-profile-id: one"));
        assert_eq!(url, format!("{HOME}/api/v2/catalog/items/m/box-set?library_id=7"));
        if stale { library.bind_libraries(Shared::default()); }
        f.answer(n, 200, json!({"box_set":{"id":"55","library_id":"7","title":"Story","movie_count":2,
            "items":[{"content_id":"b","type":"movie","title":"Other"},
                     {"content_id":"m","type":"movie","title":"Title"}]}}));
        let page = last_page(&pages, "film");
        let cards = pages.ui.cards(&who).unwrap();
        assert_eq!(cards.borrow().item("b", Some("7")).unwrap().is_some(), !stale);
        if stale {
            assert!(page["franchise"].is_null());
        } else {
            assert_eq!(page["franchise"]["cards"][0]["open"], json!(["film","b"]));
            assert_eq!(page["franchise"]["cards"][1]["meta"], "This film");
            assert_eq!(page["similar"]["title"], "Related Movies");
        }
    }
}

#[test]
fn film_reopens_with_fresh_progress_and_play_shares_it_despite_an_older_answer() {
    let (mut f, pages) = setup(false);
    let old = film_visit(&mut f, &pages, None);
    let fresh = film_visit(&mut f, &pages, None);
    let film = pages.film("m").unwrap();
    assert!(film.watch.is_none());
    let read = pages.ui.watches().begin(&pages.ui, &pages.ui.session().unwrap(), &film.detail, false).unwrap();
    let playing = f.launch(move |_| async move { read.wait().await });
    assert!(playing.pending() && f.io.take().is_none());
    reply(&mut f, fresh, json!({"versions":[],"user_data":{"position_seconds":62}}));
    assert_eq!(playing.take().unwrap()["user_data"]["position_seconds"], 62);
    let page = last_page(&pages, "film");
    assert_eq!(page["resume"], true);
    assert_eq!(page["left"]["text"], "58s left");
    assert_eq!(page["credit"], "Directed by One, Two");
    assert_eq!(page["tagline"], "A tagline");
    assert_eq!(page["cast"][0]["id"], "a");
    assert_eq!(page["similar"]["title"], "Related Movies");
    assert_eq!(page["trailers"][1]["length"], "2m");
    reply(&mut f, old, json!({"versions":[],"user_data":{"position_seconds":14}}));
    assert!(pages.ui.take().is_none());
    for (restart, expected) in [(false, 62.0), (true, 0.0)] {
        assert!(pages.action("play", &[json!("m"), json!(restart)]));
        f.tasks.drain();
        assert_eq!(play(&pages).1.as_f64(), Some(expected));
    }
    pages.left(&film.detail, 87.0, false);
    assert_eq!(pages.film("m").unwrap().watch.unwrap()["user_data"]["position_seconds"].as_f64(), Some(87.0));
    pages.left(&film.detail, 0.0, true);
    assert!(episodes::is_watched(&pages.film("m").unwrap().detail));
}

#[test]
fn identical_file_labels_keep_the_exact_number_only_in_the_same_library() {
    let (mut f, pages) = setup(false);
    for library in [None, Some("4"), None, Some("1"), Some("4")] {
        let request = film_visit(&mut f, &pages, library);
        assert_eq!(pages.film("m").unwrap().choices, json!({}));
        let files = |a: i32, b: i32| json!({"versions":[{"file_id":a,"resolution":"2160p"},
            {"file_id":b,"resolution":"2160p"}]});
        reply(&mut f, request, files(41, 42));
        pages.action("options", &[json!("m")]);
        pick(&pages, "4K", 1);
        assert_eq!(pages.film("m").unwrap().choices["fileId"], 42);
        pages.ui.close();
        let request = film_visit(&mut f, &pages, library);
        reply(&mut f, request, files(42, 41));
        pages.action("play", &[json!("m"), json!(false)]);
        f.tasks.drain();
        let (item, _, choices) = play(&pages);
        assert_eq!(item["LibraryId"].as_str(), library);
        assert_eq!(choices["fileId"], 42);
    }
}

#[test]
fn stale_watch_failures_and_loans_cannot_displace_the_current_read() {
    let (mut f, pages) = setup(false);
    let ui = &pages.ui;
    let who = ui.session().unwrap();
    let reads = ui.watches();
    let item = json!({"Id":"a|b"});
    let other = json!({"Id":"a|b","LibraryId":"4/+"});
    let unrelated = json!({"Id":"b"});
    let old = reads.begin(ui, &who, &item, false).unwrap();
    let fresh = reads.begin(ui, &who, &item, true).unwrap();
    assert!(!old.same(&fresh));
    f.tasks.drain();
    let first = f.operation("watch").0;
    let second = f.operation("watch").0;
    f.reply(first, json!({"error":{"network":true}}));
    reply(&mut f, second, fixture_watch_for("a|b"));
    assert!(fresh.same(&reads.begin(ui, &who, &item, false).unwrap()));
    let loan = f.client.loan(crate::runtime::client::fixture::as_loan(viewer()), Rc::new(|| {})).unwrap();
    let one = reads.begin(ui, &loan, &item, false).unwrap();
    assert!(!one.same(&reads.begin(ui, &loan, &item, false).unwrap()));
    pages.end_loan(&loan);
    loan.end_loan();
    assert!(fresh.same(&reads.begin(ui, &who, &item, false).unwrap()));
    let scoped = reads.begin(ui, &who, &other, false).unwrap();
    assert!(!scoped.same(&fresh));
    let safe = reads.begin(ui, &who, &unrelated, false).unwrap();
    pages.invalidate_watch(Some("a|b"));
    assert!(!scoped.same(&reads.begin(ui, &who, &other, false).unwrap()));
    assert!(!fresh.same(&reads.begin(ui, &who, &item, false).unwrap()));
    assert!(safe.same(&reads.begin(ui, &who, &unrelated, false).unwrap()));
    pages.forget();
    assert!(!safe.same(&reads.begin(ui, &who, &unrelated, false).unwrap()));
}

#[test]
fn card_play_reloads_the_device_and_merges_only_movies_preserving_zero() {
    let (mut f, pages) = setup(false);
    for (kind, position, files) in [("Movie", 0, true), ("Episode", 120, true), ("Episode", 0, false)] {
        let ui = pages.ui.clone();
        let item = json!({"Id":"x","Type":kind,"Name":"Card","LibraryId":"4","RunTimeTicks":9000000000_i64,
            "UserData":{"PlaybackPositionTicks":550000000}});
        let read = f.launch(move |client| async move {
            playback::watch_start(&ui, &client.session().unwrap(), &item).await
        });
        let (id, command) = f.operation("watch");
        assert_eq!(command["library"], "4");
        if kind == "Movie" {
            let (detail, command) = f.operation("catalogItem");
            assert_eq!(command["library"], "4");
            reply(&mut f, detail, json!({"content_id":"x","type":"movie","title":"Title"}));
        }
        let versions = if files { json!([{"file_id":1}]) } else { json!([]) };
        reply(&mut f, id, json!({"versions":versions, "user_data":{"position_seconds":position}}));
        let result = read.take().unwrap();
        if files {
            let (item, at, ..) = result.unwrap();
            assert_eq!(item["Name"], if kind == "Movie" { "Title" } else { "Card" });
            assert_eq!(item["UserData"]["PlaybackPositionTicks"], 550000000);
            assert_eq!(at.as_f64(), Some(position as f64));
        } else { assert!(result.is_none()); }
        assert!(f.io.take().is_none());
    }
}

#[test]
fn selection_uses_original_tracks_resolution_and_only_startable_parts() {
    let mut watch = fixture_watch();
    assert_eq!(playback::select_playback_version(&watch, &json!({}), 1080).unwrap()["file_id"], 10);
    let file = playback::select_playback_version(&watch, &json!({"fileId":8}), 1080).unwrap();
    assert!(std::ptr::eq(file, &watch["versions"][0]));
    assert_eq!(file["video_tracks"][0]["dv_profile"], 7);
    assert_eq!(file["audio_tracks"][0]["codec"], "dts");
    assert_eq!(file["audio_tracks"][1]["codec"], "truehd");
    watch["playback_variants"] = json!([{"edition_key":"long", "parts":[
        {"part_index":1,"versions":[{"file_id":10}]},{"part_index":0,"versions":[{"file_id":8}]}]}]);
    let editions = playback::playback_editions(&watch, 2160);
    assert_eq!(editions[0]["fileIds"], json!([8,10]));
    assert_eq!(editions[0]["versions"], json!([watch["versions"][0]]));
    assert_eq!(editions[0]["auto"]["file_id"], 8);
}

#[test]
fn sleep_menu_off_clears_the_timer_and_episode_end_is_only_for_series() {
    for series in [false, true] {
        let (mut f, pages) = setup(false);
        let id = film_visit(&mut f, &pages, None);
        let mut watch = fixture_watch_for("m");
        if !series { watch.as_object_mut().unwrap().remove("series_id"); }
        reply(&mut f, id, watch);
        pages.action("options", &[json!("m")]);
        let panel = last_page(&pages, "panel");
        let rows = list(&panel["lines"]);
        let off = rows.iter().position(|r| r["label"] == "SLEEP TIMER").unwrap() + 1;
        let mut labels = vec!["Off", "15 min", "30 min", "45 min", "60 min", "90 min"];
        if series { labels.push("When this episode ends"); }
        assert_eq!(rows[off..].iter().map(|r| text(&r["label"])).collect::<Vec<_>>(), labels);
        assert_eq!(rows[off]["tick"], 2);
        pages.ui.choose(pages.ui.current_panel(), off + 4);
        assert_eq!(pages.film("m").unwrap().choices["sleep"], 60);
        let changed = last_page(&pages, "panel");
        assert_eq!(changed["lines"][off + 4]["tick"], 2);
        pages.ui.choose(pages.ui.current_panel(), off);
        assert!(pages.film("m").unwrap().choices.get("sleep").is_none());
        let cleared = last_page(&pages,"panel");
        assert_eq!(cleared["lines"][off]["tick"],2);
        assert!(list(&cleared["lines"])[off+1..].iter().all(|row| row["tick"] != 2));
    }
}

#[test]
fn options_keep_host_ids_save_ordinals_and_drop_only_the_file_specific_overrides() {
    let (mut f, pages) = setup(false);
    let id = film_visit(&mut f, &pages, None);
    let mut watch = fixture_watch();
    watch["content_id"] = "m".into();
    pages.record("film", "m").unwrap().borrow_mut().film.detail =
        json!({"Id":"m","Type":"Episode","SeriesId":"s/1","Name":"Title"});
    reply(&mut f, id, watch);
    let who = pages.ui.session().unwrap();
    let summary = pages.choice_summary(&who, &fixture_watch_for("m"), &json!({"audioIndex":6}));
    assert_eq!(summary["version"], "Auto · 4K · DV · TrueHD");
    assert_eq!(summary["audio"], "Japanese · TrueHD · 7.1");
    assert_eq!(summary["subtitles"], "Auto · English · SDH");
    pages.action("options", &[json!("m")]);
    let panel = last_page(&pages, "panel");
    let rows = list(&panel["lines"]);
    let german = rows.iter().filter(|row| row["label"] == "German").collect::<Vec<_>>();
    assert_eq!(german.len(), 1, "unknown embedded subtitle must be skipped");
    assert!(text(&german[0]["value"]).contains("DTS-HD"));
    let sleep = rows.iter().position(|row| row["label"] == "30 min").unwrap();
    pages.ui.choose(pages.ui.current_panel(), sleep);
    pick(&pages, "Japanese", 0);
    f.tasks.drain();
    let (audio, args) = f.operation("seriesAudio");
    assert_eq!(args["index"], 1);
    assert_eq!(args["id"], "s/1");
    assert_eq!(pages.film("m").unwrap().choices["audioIndex"], 6);
    reply(&mut f, audio, Value::Null);
    pick(&pages, "Brazilian Portuguese", 0);
    assert_eq!(pages.film("m").unwrap().choices["subtitleIndex"], 0);
    f.tasks.drain();
    let (write, Work::Fetch { method, url, body, .. }) = f.fetch() else { unreachable!() };
    assert_eq!(method, "PUT");
    assert!(url.ends_with("/subtitle-prefs/s%2F1"));
    let body: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(body["subtitle_language"], "por-br");
    assert_eq!(body["track_signature"]["source"], "external");
    assert!(body.get("show_forced_subtitles").is_none());
    pick(&pages, "720p", 0);
    let choices = pages.film("m").unwrap().choices;
    assert_eq!(choices, json!({"sleep":30,"subtitleOff":false,"fileId":10,"pinsVersion":true}));
    pick(&pages, "When this episode ends", 0);
    f.answer(write, 503, Value::Null);
    assert_eq!(pages.film("m").unwrap().choices["sleep"], "end");
}

#[test]
fn series_preserves_rail_order_spanning_episodes_and_shields_every_unwatched_still() {
    let (mut f, pages) = setup(false);
    set_show_missing_episodes(&mut f.saved.store.borrow_mut(), true);
    let who = pages.ui.session().unwrap();
    let series = json!({"Id":"s","LibraryId":"4","Type":"Series","Name":"Title","PosterUrl":"/safe"});
    pages.ui.cards(&who).unwrap().borrow_mut().card(&series, false, false).unwrap();
    begin(&pages, "series", "s");
    pages.show("series", "s");
    f.tasks.drain();
    let mut timer = None;
    let mut first = None;
    while let Some((id, work)) = f.io.take() {
        let command = match work {
            Work::Silo { command, .. } => command,
            Work::Timer(wait) => {
                match wait.as_millis() {
                    250 => timer = Some(id),
                    300 => {}
                    _ => panic!("unexpected timer"),
                }
                continue;
            }
            _ => panic!("unexpected transport"),
        };
        match text(&command["op"]) {
            "photoWidths" | "personalLists" | "membership" => reply(&mut f, id, json!(false)),
            "similar" => reply(&mut f, id, json!([])),
            "titleDetails" => reply(&mut f, id, json!({
                "item":{"content_id":"s","title":"Series","type":"series","play_content_id":"e2"},
                "extras":{"cast":[{"name":"Star"}],"studios":["Studio"]}
            })),
            "seasons" => {
                assert_eq!(command["library"], "4");
                reply(&mut f, id, json!([{"id":"one","season_number":1},{"id":"two","season_number":2}]));
            }
            "episodes" => {
                assert_eq!(command["library"], "4");
                if command["season"] == 1 { first = Some(id); }
                else {
                    reply(&mut f, id, json!([{"content_id":"e2","season_number":2,"episode_number":5,
                        "episode_number_end":6,"title":"Double","overview":"secret","runtime":60,
                        "still_url":"/still","spanned_episodes":[{"content_id":"also","episode_number":6,"title":"Second part","overview":"Second twist"}]}]));
                    reply(&mut f, first.take().unwrap(), json!([{"content_id":"e1","season_number":1,
                        "episode_number":1,"title":"Pilot","runtime":50,"user_data":{"position_seconds":90}}]));
                }
            }
            "unavailableEpisodesCapability" => reply(&mut f, id, json!(true)),
            "unavailableEpisodes" => {
                if command["id"] == "one" { reply(&mut f, id, json!([])); }
                else {
                    let mut gaps: Vec<_> = (1..=4).map(|n| json!({"content_id":format!("missing{n}"),
                        "episode_number":n,"season_number":2,"still_url":"/missing","air_date":"2001-01-01"})).collect();
                    gaps.push(json!({"content_id":"future","episode_number":7,"season_number":2,
                        "air_date":"2099-01-01","still_url":"/future","title":"Next"}));
                    reply(&mut f, id, json!(gaps));
                }
            }
            _ => panic!("unexpected series request"),
        }
    }
    let data = last_page(&pages, "series");
    assert_eq!(data["series"]["season"], 1);
    assert_eq!(data["series"]["started"], true);
    assert_eq!(data["series"]["seasons"][0]["label"], "Season 1");
    assert_eq!(data["series"]["seasons"][0]["episodes"][0]["play"], "Resume S1:E1");
    let season = &data["series"]["seasons"][1];
    assert_eq!(season["at"], 1);
    let rows = &season["episodes"];
    assert_eq!(rows[0]["title"], "4 missing episodes");
    assert_eq!(rows[0]["request_season"],"two");
    assert!(rows[2]["request_season"].is_null());
    assert_eq!(rows[0]["meta"], "E1–E4 · Expand");
    assert_eq!(rows[1]["title"], "S02E05–E06 · Double");
    assert_eq!(rows[1]["meta"], "1h");
    assert_eq!(rows[1]["overview"], "Double");
    assert_eq!(rows[1]["spans"][1],json!({"id":"also","number":6,"overview":"Second part"}));
    assert_eq!(rows[2]["badge"], "Upcoming");
    for row in list(rows) { assert_eq!(row["image"], format!("{HOME}/safe")); }
    assert!(text(&data["credit"]).contains("Starring Star"));
    assert_eq!(pages.series_extras("s").unwrap()["studios"], json!(["Studio"]));

    let run = rows[0]["gap_run"].clone();
    pages.action("toggleGap", &[json!("s"),run.clone()]);
    let expanded = last_page(&pages,"series");
    let opened = list(&expanded["series"]["seasons"][1]["episodes"]);
    let missing: Vec<_> = opened.iter().filter(|row| row["badge"] == "Missing").collect();
    assert_eq!(missing.len(), 6);
    for row in missing {
        assert_eq!(row["id"], "");
        assert_eq!(row["play"], "");
        assert_eq!(row["overview"], "");
    }
    pages.action("toggleGap", &[json!("s"),run]);
    assert_eq!(last_page(&pages,"series")["series"]["seasons"][1]["episodes"], *rows);
    if let Some(folder) = std::env::var_os("LUGE_CAPTURE_GAPS") {
        let folder = std::path::PathBuf::from(folder);
        std::fs::write(folder.join("folded-runtime.json"),data.to_string()).unwrap();
        std::fs::write(folder.join("expanded-runtime.json"),expanded.to_string()).unwrap();
    }

    f.io.deliver(timer.unwrap(), Reply::Elapsed);
    f.tasks.drain();
    let (old, watch) = f.operation("watch");
    assert_eq!(watch["id"], "e2");
    assert_eq!(watch["library"], "4");
    pages.action("seriesOn", &[json!("e1")]);
    f.tasks.drain();
    let (id, Work::Timer(wait)) = f.io.take().unwrap() else { panic!("expected timer") };
    assert_eq!(wait.as_millis(), 250);
    reply(&mut f, old, fixture_watch_for("e2"));
    assert_eq!(last_page(&pages, "series")["options"], false);
    f.io.deliver(id, Reply::Elapsed);
    f.tasks.drain();
    let (fresh, watch) = f.operation("watch");
    assert_eq!(watch["id"], "e1");
    reply(&mut f, fresh, fixture_watch_for("e1"));
    assert_eq!(last_page(&pages, "series")["options"], true);
    pages.action("seriesOptions", &[json!("s")]);
    pick(&pages, "When this episode ends", 0);
    pages.ui.close();
    pages.action("playEpisode", &[json!("e1"), json!(false)]);
    f.tasks.drain();
    let (item, at, choices) = play(&pages);
    assert_eq!(at.as_f64(), Some(90.0));
    assert_eq!(choices["sleep"], "end");
    assert_eq!(item["LibraryId"], "4");
    pages.left(&item, 0.0, true);
    pages.action("playEpisode", &[json!("e1"), json!(false)]);
    f.tasks.drain();
    let (after, command) = f.operation("watch");
    assert_eq!(command["id"], "e1");
    reply(&mut f, after, json!({"versions":[{"file_id":8}],"user_data":{"position_seconds":0}}));
    assert_eq!(play(&pages).1.as_f64(), Some(0.0));
    pages.action("seriesMore", &[json!("s")]);
    pick(&pages, "Mark Season 1 Unwatched", 0);
    f.tasks.drain();
    let (_, args) = f.operation("setWatched");
    assert_eq!(args["id"], "one");
    assert_eq!(args["enabled"], false);
}

#[test]
fn child_trailer_index_uses_the_same_filtered_list_as_the_page() {
    let (mut f, pages) = setup(true);
    film_visit(&mut f, &pages, None);
    let data = last_page(&pages, "film");
    assert_eq!(data["trailers"], json!([{"title":"Clip","image":"","length":"2m"}]));
    pages.action("trailer", &[json!("m"), json!(1)]);
    assert!(pages.ui.take().is_none());
    pages.action("trailer", &[json!("m"), json!(0)]);
    let (item, at, _) = play(&pages);
    assert_eq!(item, json!({"Id":"extra","Name":"Clip","Type":"Extra"}));
    assert_eq!(at, 0);
}

#[test]
fn ratings_back_clear_and_watchlist_failure_use_original_title_and_revision() {
    let (mut f, pages) = setup(false);
    film_visit(&mut f, &pages, None);
    pages.action("more", &[json!("m")]);
    pick(&pages, "Rate", 0);
    let sheet = last_page(&pages, "panel");
    assert_eq!(sheet["at"], 8);
    assert_eq!(sheet["lines"][8]["label"], "1 star");
    assert_eq!(sheet["lines"][9]["label"], "0.5 stars");
    pages.ui.panel_back(pages.ui.current_panel());
    pick(&pages, "Rate", 0);
    pick(&pages, "Remove my rating", 0);
    f.tasks.drain();
    let (id, args) = f.operation("rateTitle");
    assert_eq!(args["rating"].as_f64(), Some(0.0));
    reply(&mut f, id, Value::Null);
    assert!(pages.film("m").unwrap().detail.get("UserRating").is_none());
    while pages.ui.take().is_some() {}
    pages.action("watchlist", &[json!("m"), json!(true)]);
    pages.action("watchlist", &[json!("m"), json!(false)]);
    f.tasks.drain();
    let old = f.operation("setMembership").0;
    let fresh = f.operation("setMembership").0;
    f.reply(old, json!({"error":{"network":true}}));
    assert!(pages.ui.take().is_none());
    assert!(!pages.film("m").unwrap().listed);
    f.reply(fresh, json!({"error":{"network":true}}));
    assert!(pages.film("m").unwrap().listed);
    assert!(matches!(pages.ui.take(), Some(Effect::Notice(s)) if s.starts_with("Couldn't change your watchlist.")));
}

#[test]
fn failed_seasons_can_retry_in_the_same_series_visit() {
    let (mut f, pages) = setup(false);
    begin(&pages, "series", "s");
    pages.show("series", "s");
    let visit = pages.ui.visit();
    let season_read = |f: &mut Fixture| {
        f.tasks.drain();
        std::iter::from_fn(|| f.io.take()).find_map(|(id, work)| match work {
            Work::Silo { command, .. } if command["op"] == "seasons" => Some((id, command)),
            _ => None,
        }).expect("expected seasons read")
    };
    let (first, _) = season_read(&mut f);
    f.reply(first, json!({"error":{"network":true}}));
    let effects: Vec<_> = std::iter::from_fn(|| pages.ui.take()).collect();
    assert!(effects.into_iter().any(|effect| matches!(effect,
        Effect::Page(kind, _, data) if kind == "series" && data["series"]["seasons_failed"] == true)));
    assert!(pages.action("seriesRetry", &[json!("s")]));
    let (retry, command) = season_read(&mut f);
    assert_eq!(command["id"], "s");
    assert_eq!(pages.ui.visit(), visit);
    reply(&mut f, retry, json!([]));
    assert_eq!(last_page(&pages,"series")["series"]["seasons_failed"], false);
}

#[test]
fn late_series_error_is_silent_and_old_title_actions_cannot_reach_a_new_viewer() {
    let (mut f, pages) = setup(false);
    begin(&pages, "series", "s");
    pages.show("series", "s");
    f.tasks.drain();
    let mut seasons = None;
    while let Some((id, work)) = f.io.take() {
        if let Work::Silo { command, .. } = work {
            if command["op"] == "seasons" { seasons = Some(id); }
        }
    }
    last_page(&pages, "series");
    begin(&pages, "grid", "other");
    f.reply(seasons.unwrap(), json!({"error":{"network":true}}));
    assert!(pages.ui.take().is_none());
    pages.ui.forget();
    pages.forget();
    pages.action("seriesList", &[json!("s"), json!(true)]);
    f.tasks.drain();
    assert!(f.io.take().is_none());
    assert!(pages.record("series", "s").is_none());
}

#[test]
fn older_defaults_cannot_win_and_ready_shares_the_inflight_read() {
    let (mut f, pages) = setup(false);
    let load = |f: &mut Fixture| {
        let details = pages.clone();
        f.launch(move |client| async move { details.load_subtitle_preferences(&client.session().unwrap()).await })
    };
    let before = load(&mut f);
    let first = f.fetch().0;
    let after = load(&mut f);
    let second = f.fetch().0;
    let details = pages.clone();
    let ready = f.launch(move |client| async move {
        details.subtitle_preferences_ready(&client.session().unwrap(), None).await
    });
    let (_, Work::Timer(duration)) = f.io.take().unwrap() else { panic!("expected readiness deadline") };
    assert_eq!(duration.as_millis(), 1000);
    let settings = |language: &str| json!({"items":[{"key":"playback.subtitle_language","value":language}]});
    f.answer(second, 200, settings("de"));
    assert!(!after.pending() && !ready.pending());
    f.answer(first, 200, settings("fr"));
    assert!(!before.pending());
    let who = pages.ui.session().unwrap();
    assert_eq!(pages.profile_subtitle_language(&who, &json!({})).as_deref(), Some("de"));
    let loan = f.client.loan(crate::runtime::client::fixture::as_loan(viewer()), Rc::new(|| {})).unwrap();
    assert_eq!(pages.profile_subtitle_language(&loan, &json!({})), None);
    pages.end_loan(&loan);
    loan.end_loan();
    assert_eq!(pages.profile_subtitle_language(&who, &json!({})).as_deref(), Some("de"));
}

#[test]
fn auto_writes_wait_for_the_prior_pick_and_a_failed_clear_restores_it() {
    let (mut f, pages) = setup(false);
    let who = pages.ui.session().unwrap();
    let watch = fixture_watch();
    pages.save_subtitle_preference(&who, "s/1", Some(&json!({"language":"fr","combined_index":7,
        "source":"embedded","label":"Signs","forced":true})));
    pages.remember(&who, "s/1", None);
    f.tasks.drain();
    let (put, Work::Fetch { method, .. }) = f.fetch() else { unreachable!() };
    assert_eq!(method, "PUT");
    assert!(f.io.take().is_none());
    f.answer(put, 204, Value::Null);
    let (delete, Work::Fetch { method, .. }) = f.fetch() else { unreachable!() };
    assert_eq!(method, "DELETE");
    f.answer(delete, 503, Value::Null);
    assert_eq!(pages.profile_subtitle_language(&who, &watch).as_deref(), Some("fr"));
    pages.save_subtitle_preference(&who, "s/1", None);
    assert_eq!(pages.auto_subtitle_index(&who, &watch, &watch["versions"][0], None), Some(-1));
    pages.remember(&who, "s/1", None);
    f.tasks.drain();
    let put = f.fetch().0;
    pages.ui.forget();
    pages.forget();
    f.answer(put, 204, Value::Null);
    assert!(f.io.take().is_none());
}

#[test]
fn refreshed_unclassified_art_never_inherits_a_safe_flag_from_a_different_picture() {
    let (mut f, pages) = setup(false);
    let who = pages.ui.session().unwrap();
    let cards = pages.ui.cards(&who).unwrap();
    let item = json!({"Id":"e","Type":"Episode","Name":"Title","PosterUrl":"/safe-poster",
        "PosterIsEpisodeStill":false,"BackdropUrl":"/safe","BackdropIsEpisodeStill":false});
    cards.borrow_mut().card(&item, false, false).unwrap();
    begin(&pages, "film", "e");
    pages.show("film", "e");
    assert_eq!(last_page(&pages, "film")["backdrop"], format!("{HOME}/safe"));
    f.tasks.drain();
    while let Some((id, work)) = f.io.take() {
        let Work::Silo { command, .. } = work else { panic!("expected native operation") };
        match text(&command["op"]) {
            "photoWidths" => reply(&mut f, id, json!(false)),
            "titleDetails" => reply(&mut f, id, json!({"item":{"type":"episode","content_id":"e",
                "title":"Title","still_url":"/spoiler","overview":"Twist"}})),
            _ => {}
        }
    }
    let display = last_page(&pages, "film");
    assert_eq!(display["backdrop"], "");
    assert_eq!(display["overview"], "");
    let raw = pages.film("e").unwrap().detail;
    assert_eq!(raw["BackdropUrl"], "/spoiler");
    assert_eq!(raw["Overview"], "Twist");
    assert!(cards.borrow().for_display(&raw).get("PosterUrl").is_none());
}

#[test]
fn replacing_a_profile_without_reusing_its_login_hides_all_prior_page_handles() {
    let (mut f, pages) = setup(false);
    let held = film_visit(&mut f, &pages, None);
    last_page(&pages, "film");
    let mut switched = viewer();
    switched["profileId"] = "other".into();
    f.replace(switched);
    reply(&mut f, held, fixture_watch_for("m"));
    assert!(pages.film("m").is_none());
    pages.action("play", &[json!("m"), json!(false)]);
    pages.action("more", &[json!("m")]);
    assert!(pages.ui.take().is_none());
}

#[test]
fn multi_part_resume_is_measured_across_the_whole_movie() {
    let item = json!({"RunTimeTicks":600000000});
    let watch = json!({"user_data":{"position_seconds":90},"versions":[
        {"file_id":1,"duration":60,"presentation_kind":"multipart_movie","presentation_group_key":"group",
            "presentation_part_index":1,"presentation_part_total":2},
        {"file_id":2,"duration":60,"presentation_kind":"multipart_movie","presentation_group_key":"group",
            "presentation_part_index":2,"presentation_part_total":2}
    ]});
    let start = playback::title_start(&item, Some(&watch), &json!({}), 2160);
    assert_eq!(start["duration"].as_f64(), Some(120.0));
    assert_eq!(start["startPosition"].as_f64(), Some(90.0));
    assert_eq!(start["canResume"], true);
}

#[test]
fn edition_change_keeps_off_and_sleep_without_old_file_ids() {
    let (mut f, pages) = setup(false);
    let id = film_visit(&mut f, &pages, None);
    let mut watch = fixture_watch_for("m");
    watch["versions"][1]["edition_key"] = "extended_cut".into();
    reply(&mut f, id, watch);
    pages.action("options", &[json!("m")]);
    pick(&pages, "30 min", 0);
    pick(&pages, "Off", 0);
    pick(&pages, "Extended Cut", 0);
    assert_eq!(pages.film("m").unwrap().choices,
        json!({"editionId":"extended_cut","subtitleOff":true,"sleep":30}));
    let panel = last_page(&pages, "panel");
    assert!(list(&panel["lines"]).iter().all(|line| line["label"] != "Japanese"));
    pages.ui.close();
}

#[test]
fn mandatory_season_failure_is_sanitized_while_optional_title_failures_leave_the_card() {
    let (mut f, pages) = setup(false);
    begin(&pages, "series", "s");
    pages.show("series", "s");
    last_page(&pages, "series");
    f.tasks.drain();
    while let Some((id, work)) = f.io.take() {
        let Work::Silo { command, .. } = work else { panic!("expected native operation") };
        if command["op"] == "seasons" {
            f.reply(id, json!({"error":{"status":503,"message":"never render this response"}}));
        } else {
            f.reply(id, json!({"error":{"network":true}}));
        }
    }
    assert!(matches!(pages.ui.take(), Some(Effect::Page(kind, id, data))
        if kind == "series" && id == "s" && data["series"]["seasons_failed"] == true));
    assert!(matches!(pages.ui.take(), Some(Effect::Failed(kind, id, words))
        if kind == "series" && id == "s" && words.starts_with("This page couldn't be loaded.")
            && !words.contains("never render")));
    assert!(pages.ui.take().is_none());
}

mod review;
mod collections;
mod shuffle;

mod recheck;

mod parity;

mod search;
mod processing;
mod stored;

#[test]
fn gap_offers_only_the_scoped_season_body_and_never_plays() {
    let (mut f,pages) = setup(false);
    pages.prime_missing_season(&mut f);
    assert!(pages.action("seasonRequest",&[json!("s"),json!("two/a")]));
    f.tasks.drain();
    let (id,Work::Fetch {url,..}) = f.fetch() else { unreachable!() };
    assert!(url.ends_with("/catalog/items/two%2Fa/request-state?library_id=4"),"{url}");
    let body = json!({"catalog_season_id":"two/a","media_type":"series","tmdb_id":8,"tvdb_id":44,
        "imdb_id":"tt456","title":"Eight","year":2024,"seasons":[2]});
    f.answer(id,200,json!({"state":"requestable","season_number":2,"request":body}));
    let panel = last_page(&pages,"panel");
    assert_eq!(panel["lines"][0]["label"],"Request Season 2");
    pages.ui.choose(pages.ui.current_panel(),0);
    f.tasks.drain();
    let (req,Work::Fetch {url,method,body:sent,..}) = f.fetch() else { unreachable!() };
    assert!(url.ends_with("/requests") && method=="POST");
    assert_eq!(serde_json::from_str::<Value>(&sent).unwrap(),body);
    f.answer(req,409,json!({}));
    assert!(f.io.take().is_none());
    for state in [json!({"state":"none","season_number":2}),
        json!({"state":"requestable","season_number":2,"request":{"catalog_season_id":"two/a","media_type":"series","tmdb_id":8,"title":"Eight","seasons":[3]}}),
        json!({"state":"requested","season_number":2,"requested_by_viewer":true})] {
        pages.action("seasonRequest",&[json!("s"),json!("two/a")]);
        f.tasks.drain();
        let req = f.fetch().0;
        f.answer(req,200,state);
        assert_eq!(pages.ui.current_panel(),0);
        assert!(f.io.take().is_none());
    }
    for following in [true,false] {
        pages.action("seasonRequest",&[json!("s"),json!("two/a")]);
        f.tasks.drain();
        let req = f.fetch().0;
        f.answer(req,200,json!({"state":"requested","season_number":2,"tmdb_id":8,
            "requested_by_viewer":false,"following":following}));
        let caps = f.fetch().0;
        f.answer(caps,200,json!({"requests_enabled":true,"allowed":true,"state":"available","follow_supported":true}));
        assert!(text(&last_page(&pages,"panel")["title"]).contains("Requested"));
        pages.ui.choose(pages.ui.current_panel(),0);
        f.tasks.drain();
        let (req,Work::Fetch {url,method,..}) = f.fetch() else { unreachable!() };
        assert!(url.ends_with("/requests/follows/series/8?catalog_season_id=two%2Fa"));
        assert_eq!(method,if following { "DELETE" } else { "PUT" });
        f.answer(req,204,Value::Null);
    }
    pages.action("seasonRequest",&[json!("s"),json!("two/a")]);
    f.tasks.drain();
    let late = f.fetch().0;
    pages.ui.close();
    f.answer(late,200,json!({"state":"requestable","season_number":2,"request":body}));
    assert_eq!(pages.ui.current_panel(),0);
    set_show_missing_episodes(&mut f.saved.store.borrow_mut(),false);
    pages.action("seasonRequest",&[json!("s"),json!("two/a")]);
    f.tasks.drain();
    assert!(f.io.take().is_none());
    review::no_play(&pages);
}

#[test]
fn translation_uses_detail_target_once_and_refreshes_only_the_same_visit() {
    for mode in ["off", "button", "auto", "stale"] {
        let (mut f, pages) = setup(false);
        film_visit(&mut f, &pages, Some("7"));
        let page = Page { owner: pages.clone(), kind:"film", id:"m".into(),
            who:pages.ui.session().unwrap(), visit:pages.ui.visit(), title:pages.record("film","m").unwrap() };
        page.offer_translation(&json!({"item":{"Id":"m"},"pendingTranslationLanguage":"de"}));
        f.tasks.drain();
        let (id, Work::Fetch { url, .. }) = f.fetch() else { unreachable!() };
        assert!(url.ends_with("/capabilities/metadata-ai"));
        f.answer(id, 200, json!({"state":"available","on_view":if mode=="stale" {"auto"} else {mode}}));
        if mode == "off" {
            assert!(page.title.borrow().translation.is_none() && f.io.take().is_none());
            continue
        }
        if mode == "button" {
            assert!(f.io.take().is_none());
            page.more_with(&Value::Null);
            pick(&pages, "Translate description to German", 0);
            f.tasks.drain();
        }
        let (id, Work::Fetch { method, url, body, .. }) = f.fetch() else { unreachable!() };
        assert_eq!(method, "POST");
        assert!(url.ends_with("/catalog/items/m/translate-description"));
        assert_eq!(serde_json::from_str::<Value>(&body).unwrap(), json!({"target_language":"de"}));
        f.answer(id, 202, json!({"content_id":"m","target_language":"de","status":"pending"}));
        let (timer, Work::Timer(_)) = f.io.take().unwrap() else { panic!() };
        if mode == "stale" { begin(&pages, "grid", "other"); }
        f.io.deliver(timer, Reply::Elapsed);
        f.tasks.drain();
        if mode == "stale" { assert!(f.io.take().is_none()); continue }
        let (id, args) = f.operation("titleDetails");
        assert_eq!(args["library"], "7");
        reply(&mut f, id, json!({"item":{"type":"movie","content_id":"m","title":"Title","overview":"Inhalt"}}));
        assert_eq!(last_page(&pages,"film")["overview"], "Inhalt");
        assert!(f.io.take().is_none());
    }
}

impl Details {
    pub(crate) fn prime_missing_season(&self, f: &mut Fixture) {
        let pages = self;
        set_show_missing_episodes(&mut f.saved.store.borrow_mut(),true);
        review::series(f,pages,false,true);
        let title = pages.record("series","s").unwrap();
        {
            let mut title = title.borrow_mut();
            let show = title.show.as_mut().unwrap();
            show.seasons = vec![json!({"Id":"two/a","IndexNumber":2,"LibraryId":"4"}),json!({"Id":"three","IndexNumber":3})];
            show.away.insert(2,vec![json!({"IndexNumber":1,"ParentIndexNumber":2,"AirDate":"2001-01-01"})]);
        }
        pages.action("seriesOn",&[json!("")]);
    }
}

#[test]
fn movie_favorite_and_inline_rating_use_only_the_visible_title() {
    let (mut f, pages) = setup(false);
    film_visit(&mut f, &pages, None);
    pages.action("more", &[json!("m")]);
    pick(&pages, "Add to Favorites", 0);
    f.tasks.drain();
    let (write, args) = f.operation("setMembership");
    assert_eq!((&args["list"], &args["id"], &args["enabled"]), (&json!("favorites"), &json!("m"), &json!(true)));
    f.reply(write, json!({"error":{"network":true}}));
    pages.action("more", &[json!("m")]);
    pick(&pages, "Add to Favorites", 0);
    f.tasks.drain();
    let (write, _) = f.operation("setMembership");
    reply(&mut f, write, Value::Null);
    pages.action("more", &[json!("m")]);
    pick(&pages, "Remove from Favorites", 0);
    f.tasks.drain();
    let (write, args) = f.operation("setMembership");
    assert_eq!(args["enabled"], false);
    reply(&mut f, write, Value::Null);
    pages.action("inlineRating", &[json!("other"),json!(4)]);
    pages.action("inlineRating", &[json!("m"),json!(11)]);
    f.tasks.drain();
    assert!(f.io.take().is_none());
    pages.action("inlineRating", &[json!("m"),json!(7)]);
    f.tasks.drain();
    let (id, args) = f.operation("rateTitle");
    assert_eq!(args["rating"], 7.0);
    reply(&mut f, id, Value::Null);
    assert_eq!(pages.film("m").unwrap().detail["UserRating"], 7);
}

#[test]
fn calendar_anchor_is_single_visit_scoped_and_accepts_specials() {
    for stale in [false, true] {
        let (mut f, pages) = setup(false);
        begin(&pages, "calendar", "");
        let who = pages.ui.session().unwrap();
        let card = json!({"Type":"Episode","Id":"e","Name":"Extra","SeriesId":"s",
            "ParentIndexNumber":0,"LibraryId":"9"});
        let projected = pages.ui.cards(&who).unwrap().borrow_mut().card(&card, false, false).unwrap();
        assert_eq!(projected["episode"], true);
        assert!(pages.action("openEpisode", &[json!("e"),json!("9")]));
        assert_eq!(last_page(&pages,"go"), json!(["series","s"]));
        if stale { begin(&pages,"grid","search"); }
        begin(&pages,"series","s");
        pages.show("series","s");
        let record = pages.record("series","s").unwrap();
        {
            let title = record.borrow();
            let show = title.show.as_ref().unwrap();
            assert_eq!(show.requested.as_deref(), (!stale).then_some("e"));
            assert_eq!(show.season, (!stale).then_some(0));
        }
        f.tasks.drain();
        let mut requests = Vec::new();
        while let Some((_, work)) = f.io.take() {
            if let Work::Silo { command, .. } = work {
                if command["op"] == "seasons" { requests.push(command); }
            }
        }
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0]["library"].as_str(), (!stale).then_some("9"));
    }
}

#[test]
fn episode_and_season_holds_send_distinct_targets_and_ignore_stale_selections() {
    for (action, target) in [("episodeMenu","e"),("seasonMenu","season")] {
        for stale in [false,true] {
            let (mut f, pages) = setup(false);
            begin(&pages, "series", "s");
            pages.show("series","s");
            f.tasks.drain();
            while f.io.take().is_some() {}
            let title = pages.record("series","s").unwrap();
            {
                let mut title = title.borrow_mut();
                let show = title.show.as_mut().unwrap();
                show.seasons = vec![json!({"IndexNumber":0,"Id":"season"})];
                show.episodes = vec![(0,vec![json!({"Id":"e","Type":"Episode","ParentIndexNumber":0,
                    "Name":"Extra","UserData":{"Played":false}})])];
            }
            assert!(pages.action(action, &[json!("s"),json!("e")]));
            let panel = last_page(&pages,"panel");
            assert_eq!(panel["lines"][0]["label"], "Mark as Watched");
            if stale { begin(&pages,"grid","search"); }
            pages.ui.choose(pages.ui.current_panel(),0);
            f.tasks.drain();
            let mut ids = vec![];
            while let Some((_, Work::Silo { command,.. })) = f.io.take() {
                if command["op"] == "setWatched" { ids.push(command["id"].clone()); }
            }
            assert_eq!(ids, if stale { vec![] } else { vec![json!(target)] });
        }
    }
}

#[test]
fn explicit_episode_beats_server_suggestion_once_even_when_already_watched() {
    let (mut f, pages) = setup(false);
    begin(&pages, "rails", "home");
    let who = pages.ui.session().unwrap();
    let item = json!({"Id":"e2","Type":"Episode","SeriesId":"s","ParentIndexNumber":2,"LibraryId":"north"});
    pages.ui.cards(&who).unwrap().borrow_mut().card(&item, true, true).unwrap();
    pages.action("openEpisode", &[json!("e2"),json!("north")]);
    assert_eq!(last_page(&pages,"go"),json!(["series","s"]));
    begin(&pages,"series","s");
    pages.show("series","s");
    f.tasks.drain();
    while let Some((id, work)) = f.io.take() {
        let Work::Silo { command,.. } = work else { continue };
        match text(&command["op"]) {
            "photoWidths" | "personalLists" | "membership" | "unavailableEpisodesCapability" => reply(&mut f, id, json!(false)),
            "similar" => reply(&mut f, id, json!([])),
            "titleDetails" => reply(&mut f, id, json!({"item":{"content_id":"s","type":"series","title":"Series","play_content_id":"e1"}})),
            "seasons" => reply(&mut f, id, json!([{"id":"one","season_number":1},{"id":"two","season_number":2}])),
            "episodes" => {
                assert_eq!(command["library"], "north");
                let rows = if command["season"] == 1 { json!([{"content_id":"e1","season_number":1,"episode_number":1}]) }
                    else { json!([{"content_id":"other","season_number":2,"episode_number":1},
                        {"content_id":"e2","season_number":2,"episode_number":2,"user_data":{"played":true}}]) };
                reply(&mut f, id, rows);
            }
            _ => panic!("unexpected operation"),
        }
    }
    let frame = last_page(&pages,"series");
    assert_eq!(frame["series"]["season"],1);
    assert_eq!(frame["series"]["seasons"][1]["at"],1);
    assert_eq!(frame["series"]["focus_episode"],true);
    pages.action("seriesOn", &[json!("other")]);
    assert_eq!(last_page(&pages,"series")["series"]["seasons"][1]["at"],0);
}

#[test]
fn retry_from_an_episode_only_lifts_protection_for_a_confirmed_current_viewer() {
    let (mut f,pages) = setup(false);
    begin(&pages,"series","s");
    pages.show("series","s");
    f.tasks.drain();
    while f.io.take().is_some() {}
    let title = pages.record("series","s").unwrap();
    let episode = json!({"Id":"e","Type":"Episode","ParentIndexNumber":1,
        "Name":"Pilot","Overview":"The twist","UserData":{"Played":false}});
    title.borrow_mut().show.as_mut().unwrap().episodes = vec![(1, vec![episode.clone()])];
    let who = pages.ui.session().unwrap();
    let cards = pages.ui.cards(&who).unwrap();
    assert!(cards.borrow().for_display(&episode)["Overview"].is_null());
    for confirmed in [false,true] {
        pages.action("episodeMenu", &[json!("s"),json!("e")]);
        let panel = last_page(&pages,"panel");
        assert_eq!(panel["lines"][1]["label"],"Retry spoiler settings");
        if let Some(folder) = std::env::var_os("LUGE_CAPTURE_HOLDS") {
            let path = std::path::PathBuf::from(folder).join("spoilers-retry-runtime.json");
            std::fs::write(path,panel.to_string()).unwrap();
        }
        pages.ui.choose(pages.ui.current_panel(),1);
        f.tasks.drain();
        let (ticket,Work::Fetch {method,url,..}) = f.fetch() else { unreachable!() };
        assert_eq!(method,"GET");
        assert!(url.contains("catalog.hide_unwatched_episode_images"));
        assert!(url.contains("catalog.hide_unwatched_episode_overviews"));
        let [images, descriptions] = titles::cards::EPISODE_SPOILERS;
        f.answer(ticket,200,if confirmed {
            json!({"items":[{"key":images,"value":true},{"key":descriptions,"value":false}]})
        } else { json!({"items":[{"key":descriptions,"value":false}]}) });
        assert_eq!(cards.borrow().for_display(&episode)["Overview"].as_str(), confirmed.then_some("The twist"));
    }
    pages.action("episodeMenu", &[json!("s"),json!("e")]);
    assert_eq!(last_page(&pages,"panel")["lines"].as_array().unwrap().len(),1);
}

#[test]
fn late_episode_membership_and_denials_do_not_replace_back_or_write_a_different_profile() {
    for leave in [false, true] {
        let (mut f, pages) = setup(true);
        begin(&pages, "series", "s");
        pages.show("series","s");
        f.tasks.drain();
        let mut capability = None;
        while let Some((id, work)) = f.io.take() {
            if matches!(work, Work::Silo { ref command,.. } if command["op"] == "personalLists") {
                capability = Some(id);
            }
        }
        let title = pages.record("series","s").unwrap();
        title.borrow_mut().show.as_mut().unwrap().episodes = vec![(1, vec![json!({
            "Id":"e","Type":"Episode","ParentIndexNumber":1,"Name":"Pilot","UserData":{"Played":false}
        })])];
        pages.action("episodeMenu", &[json!("s"),json!("e")]);
        let revision = pages.ui.current_panel();
        let actions = last_page(&pages,"panel");
        assert_eq!(actions["lines"].as_array().unwrap().len(),2);
        assert_eq!(actions["lines"][1]["label"],"Retry spoiler settings");
        f.tasks.drain();
        if leave { pages.ui.panel_back(revision); }
        reply(&mut f, capability.unwrap(), json!(false));
        while let Some((id, work)) = f.io.take() {
            let Work::Silo { command,.. } = work else { continue };
            assert_eq!(command["op"], "membership");
            assert_eq!(command["modern"], false);
            f.reply(id, json!({"error":{"status":403}}));
        }
        assert_eq!(pages.ui.current_panel(), if leave { 0 } else { revision });
        assert!(f.io.take().is_none());
    }
}

#[test]
fn series_failure_keeps_notice_heading_and_retry_in_either_reply_order() {
    use crate::{draw, localize, view::Message, Key};
    use std::time::{Duration, Instant};

    for known in [false, true] {
        for seasons_first in [false, true] {
            let (mut f, pages) = setup(false);
            if known {
                let cards = pages.ui.cards(&pages.ui.session().unwrap()).unwrap();
                cards.borrow_mut().card(&json!({"Id":"s","Type":"Series","Name":"Known"}), false, false).unwrap();
            }
            begin(&pages, "series", "s");
            pages.show("series", "s");
            f.tasks.drain();
            let mut seasons = None;
            let mut details = None;
            while let Some((id, work)) = f.io.take() {
                let Work::Silo { command, .. } = work else { panic!("expected native operation") };
                match text(&command["op"]) {
                    "seasons" => seasons = Some(id),
                    "titleDetails" => details = Some(id),
                    "photoWidths" => reply(&mut f, id, json!(false)),
                    _ => {}
                }
            }
            let now = Instant::now();
            let mut app = crate::pages::App::new(crate::core::Core::fixture());
            app.take(Message::Start(crate::start::Step { kind: crate::start::Kind::None, ..Default::default() }), now);
            app.take(Message::Go(("series".into(), "s".into())), now);
            let mut ui = draw::Ui::fixture();
            ui.now = now;
            let mut order = [seasons.unwrap(), details.unwrap()];
            if !seasons_first { order.reverse(); }
            for read in [None, Some(order[0]), Some(order[1])] {
                if let Some(id) = read { f.reply(id, json!({"error":{"network":true}})); }
                while let Some(effect) = pages.ui.take() {
                    let message = match effect {
                        Effect::Page(kind, id, data) if kind == "series" =>
                            Message::read(&kind, id, &data.to_string()).unwrap(),
                        Effect::Failed(kind, id, words) => Message::Failed((kind, id), words),
                        _ => continue,
                    };
                    app.take(message, now);
                }
                draw::paint_text(|| app.draw(&mut ui));
            }
            let words = draw::paint_text(|| app.draw(&mut ui));
            let heading = if known { "Known" } else { "Untitled" };
            assert!(words.iter().any(|w| w.font == draw::face(72, 900) && w.text == heading));
            assert!(words.iter().any(|w| w.text.starts_with("This page couldn't be loaded.")));
            let error = localize::label(localize::Key::LugeBrowseEpisodesFailed, "Couldn’t load episodes");
            assert!(words.iter().any(|w| w.text == error));
            // Play, Watchlist, More, Retry. The focused label expands after movement.
            for _ in 0..3 { assert!(app.key(Key::Right, now)); }
            ui.now = now + Duration::from_secs(1);
            let focused = draw::paint_text(|| app.draw(&mut ui));
            assert!(focused.iter().any(|w| w.text == "Retry"));
        }
    }
}
