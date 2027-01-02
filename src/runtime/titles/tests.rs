//! Synthetic native replies through the real client and core task queue.
use super::*;
use crate::runtime::{
    client::fixture::account,
    tasks::Tasks,
    transport::{Reply, Transport, Work},
};
use std::{cell::RefCell, pin::Pin, rc::Rc, task::{Context, Waker}};

struct Fixture {
    io: Transport,
    tasks: RefCell<Tasks>,
    client: Client,
    who: Session,
    caps: Capabilities,
}

fn poll<F: Future>(f: &mut Pin<Box<F>>) -> Poll<F::Output> {
    f.as_mut().poll(&mut Context::from_waker(Waker::noop()))
}

impl Fixture {
    fn new() -> Self {
        let io = Transport::default();
        let tasks = Tasks::default();
        let client = Client::new(io.clone(), tasks.spawner.clone(), account(json!({
            "serverUrl":"https://example.test/sub","userId":"a","profileId":"p",
            "profileToken":"fixture-proof","accessToken":"fixture"
        })));
        let who = client.session().unwrap();
        let caps = Capabilities::new(&who, &tasks.spawner);
        Self { io, tasks: RefCell::new(tasks), client, who, caps }
    }

    fn drain(&self) { self.tasks.borrow_mut().drain(); }

    // Only the operation fields reach assertions or diagnostic output.
    fn next(&self) -> Option<(u64, Value)> {
        let (id, work) = self.io.take()?;
        let Work::Silo { mut command, server, .. } = work else { panic!("expected native command") };
        assert_eq!(server, "https://example.test/sub");
        let fields = command.as_object_mut().unwrap();
        let access = fields.remove("access").unwrap();
        let profile = fields.remove("profile").unwrap();
        assert!(profile["id"] == "p");
        assert!((access == "fixture" && profile["token"] == "fixture-proof")
            || (access == "synthetic-guest" && profile["token"] == "synthetic-guest-proof"));
        Some((id, command))
    }

    fn deliver(&self, id: u64, reply: Value) {
        self.io.deliver(id, Reply::Native(Rc::new(reply)));
    }

    fn run(&self, future: impl Future<Output = Result<Value>>, mut reply: impl FnMut(&Value) -> Value) -> Result<Value> {
        let mut future = Box::pin(future);
        for _ in 0..64 {
            self.drain();
            if let Poll::Ready(result) = poll(&mut future) {
                assert!(self.next().is_none());
                return result;
            }
            self.drain();
            while let Some((id, command)) = self.next() {
                self.deliver(id, reply(&command));
            }
        }
        panic!("request did not finish")
    }

    fn one(&self, future: impl Future<Output = Result<Value>>, expected: Value, ok: Value) -> Value {
        let mut calls = 0;
        let result = self.run(future, |args| {
            calls += 1;
            assert_eq!(args, &expected);
            json!({"ok":ok})
        }).unwrap();
        assert_eq!(calls, 1);
        result
    }
}

// Catalog and personal lists.
#[test]
fn one_detail_read_supplies_the_scoped_series_play_target_and_credits() {
    let f = Fixture::new();
    let mut discovery = 0;
    for (place, photo) in [(Place::Page { logo_width: false }, "page"), (Place::Player { logo_width: false }, "player")] {
        let mut reads = 0;
        let details = f.run(get_title_details(&f.client, &f.who, &f.caps, "s/2", Some("room/+"), place), |args| {
            if args["op"] == "photoWidths" {
                discovery += 1;
                return json!({"ok":true});
            }
            reads += 1;
            assert_eq!(*args, json!({"op":"titleDetails","id":"s/2","library":"room/+","photo":photo}));
            json!({"ok":{"item":{"content_id":"s/2","type":"Series","play_content_id":"part","play_season_number":0},
                "extras":{"cast":[{"name":"Ann"}],"crew":[],"trailers":[]}}})
        }).unwrap();
        assert_eq!((discovery, reads), (1, 1));
        assert_eq!(details["item"]["LibraryId"], "room/+");
        assert_eq!(details["item"]["PlayTarget"], json!({"id":"part","season":0}));
        assert_eq!(details["extras"]["cast"][0]["name"], "Ann");
    }
    assert_eq!(discovery, 1);
    let movie = f.one(get_catalog_item(&f.client, &f.who, "m", None),
        json!({"op":"catalogItem","id":"m"}), json!({"content_id":"m","type":"movie","play_content_id":"wrong"}));
    assert!(movie.get("LibraryId").is_none());
    assert!(movie.get("PlayTarget").is_none());
}

#[test]
fn optional_photo_discovery_retries_errors_caches_false_and_stops_on_forget() {
    let f = Fixture::new();
    let mut discovery = 0;
    for _ in 0..3 {
        let details = f.run(get_title_details(&f.client, &f.who, &f.caps, "m", None, Place::Page { logo_width: false }), |args| {
            if args["op"] == "photoWidths" {
                discovery += 1;
                if discovery == 1 { return json!({"error":{"network":true}}) }
                return json!({"ok":false});
            }
            assert_eq!(*args, json!({"op":"titleDetails","id":"m"}));
            json!({"ok":{"item":{"content_id":"m"},"extras":null}})
        }).unwrap();
        assert_eq!(details.get("extras"), Some(&Value::Null));
    }
    assert_eq!(discovery, 2);

    let f = Fixture::new();
    let result = f.run(get_title_details(&f.client, &f.who, &f.caps, "s", None, Place::Page { logo_width: false }), |args| {
        assert_eq!(args["op"], "photoWidths");
        f.client.forget();
        json!({"ok":true})
    });
    assert_eq!(result, Err(Error::Changed));
}

#[test]
fn a_loan_cannot_share_discovery_or_complete_a_watch_after_return() {
    let f = Fixture::new();
    let loan = f.client.loan(crate::runtime::client::fixture::as_loan(f.client.snapshot(&f.who).unwrap()), Rc::new(|| {})).unwrap();
    let result = f.run(get_title_details(&f.client, &loan, &f.caps, "s", None, Place::Player { logo_width: false }),
        |_| panic!("mismatched viewer must send nothing"));
    assert_eq!(result, Err(Error::Changed));
    let watch = f.run(read_watch(&f.client, &loan, "m", None, "tv"), |args| {
        assert_eq!(*args, json!({"op":"watch","id":"m","device":"tv"}));
        loan.end_loan();
        json!({"ok":{"versions":[]}})
    });
    assert_eq!(watch, Err(Error::Changed));
    let late = f.run(get_markers(&f.client, &loan, "m"), |_| panic!("ended loan"));
    assert_eq!(late, Err(Error::Changed));
}

#[test]
fn watch_and_audio_keep_original_fields_zero_and_device_context() {
    let f = Fixture::new();
    let (client, who) = (&f.client, &f.who);
    let original = json!({"versions":[{"file_id":0,"video_tracks":[{"dv_profile":7}],
        "audio_tracks":[{"index":6,"codec":"truehd"},{"index":9,"codec":"dts"}]}],
        "user_data":{"position_seconds":0}});
    let watch = f.one(read_watch(client, who, "m", Some("4"), "tv"),
        json!({"op":"watch","id":"m","device":"tv","library":"4"}), original.clone());
    assert_eq!(watch, original);
    let sound = &watch["versions"][0]["audio_tracks"][0];
    f.one(save_series_audio(client, who, "s", sound, 0),
        json!({"op":"seriesAudio","id":"s","track":{"index":6,"codec":"truehd"},"index":0}), Value::Null);
    f.one(save_series_audio(client, who, "s", sound, -1),
        json!({"op":"seriesAudio","id":"s","track":sound,"index":-1}), Value::Null);
    for rating in [0.0, 8.0] {
        f.one(set_user_rating(client, who, "m", rating),
            json!({"op":"rateTitle","id":"m","rating":rating}), Value::Null);
    }
    assert_eq!(f.one(get_markers(client, who, "m"), json!({"op":"markers","id":"m"}), Value::Null), Value::Null);
    let similar = f.one(get_similar_items(client, who, "m", false),
        json!({"op":"similar","id":"m"}), json!([{},{"content_id":"another"}]));
    assert_eq!(similar.as_array().unwrap().len(), 1);
    assert_eq!(similar[0]["Id"], "another");
}

#[test]
fn seasons_pin_specials_zero_progress_and_episodes_pin_series_and_library() {
    let f = Fixture::new();
    let (client, who) = (&f.client, &f.who);
    let seasons = f.one(get_seasons(client, who, "show/1", Some("4")),
        json!({"op":"seasons","id":"show/1","library":"4"}), json!([
            {"content_id":"specials","season_number":0,"play_content_id":"bonus",
                "user_data":{"watched_count":2,"in_progress_count":1}},
            {"content_id":"regular","season_number":2},
            {"content_id":"extra","season_number":4,"is_specials":true}
        ]));
    for (n, id) in ["specials", "regular", "extra"].into_iter().enumerate() {
        assert_eq!(seasons[n]["Id"], id);
        assert_eq!(seasons[n]["Type"], "Season");
        assert_eq!(seasons[n]["LibraryId"], "4");
    }
    assert_eq!(seasons[0]["IsSpecials"], true);
    assert_eq!(seasons[0]["PlayTarget"], json!({"id":"bonus","season":0}));
    assert_eq!(seasons[0]["SeasonProgress"], json!({"watched":2,"inProgress":1}));
    assert_eq!(seasons[1]["IsSpecials"], false);
    assert!(seasons[1].get("PlayTarget").is_none());
    assert_eq!(seasons[1]["SeasonProgress"], json!({"watched":0,"inProgress":0}));
    assert_eq!(seasons[2]["IsSpecials"], true);
    let rows = json!([{"content_id":"e","series_id":"wrong","type":"other","season_number":0,
        "episode_number":2,"episode_number_end":4}]);
    let present = f.one(get_episodes(client, who, "show/1", 0, Some("4")),
        json!({"op":"episodes","id":"show/1","season":0,"library":"4"}), rows.clone());
    f.one(get_unavailable_episodes_capability(client, who), json!({"op":"unavailableEpisodesCapability"}), json!(true));
    let missing = f.one(get_unavailable_episodes(client, who, "season:0", "show/1", Some("4")),
        json!({"op":"unavailableEpisodes","id":"season:0","library":"4"}), rows);
    for list in [&present, &missing] {
        assert_eq!(list[0]["Type"], "Episode");
        assert_eq!(list[0]["SeriesId"], "show/1");
        assert_eq!(list[0]["ParentIndexNumber"], 0);
        assert_eq!(list[0]["IndexNumberEnd"], 4);
    }
    assert_eq!(present[0]["LibraryId"], "4");
    assert!(missing[0].get("LibraryId").is_none());
}

#[test]
fn all_personal_pages_keep_opaque_cursors_without_a_five_thousand_item_limit() {
    let f = Fixture::new();
    let mut page = 0;
    let items = f.run(get_watchlist(&f.client, &f.who, false), |args| {
        assert_eq!(args["op"], "personalPage");
        assert_eq!(args["list"], "watchlist");
        if page == 0 { assert!(args.get("cursor").is_none()); }
        else { assert_eq!(args["cursor"], format!("a/+b=&{page}")); }
        let rows: Vec<_> = (0..200).map(|i| json!({"content_id":(page * 200 + i).to_string()})).collect();
        page += 1;
        let mut result = json!({"items":rows});
        if page < 26 { result["nextCursor"] = format!("a/+b=&{page}").into(); }
        json!({"ok":result})
    }).unwrap();
    assert_eq!(page, 26);
    assert_eq!(items.as_array().unwrap().len(), 5200);
    assert_eq!(items[5199]["Id"], "5199");
}

#[test]
fn a_loop_refusal_or_viewer_change_never_returns_a_partial_list() {
    for list in ["watchlist", "favorites"] {
        for case in ["loop", "refused", "switched"] {
            let f = Fixture::new();
            let mut calls = 0;
            let request = async {
                if list == "favorites" { get_favorites(&f.client, &f.who, false).await }
                else { get_watchlist(&f.client, &f.who, false).await }
            };
            let result = f.run(request, |args| {
                calls += 1;
                assert_eq!(args["list"], list);
                if case == "switched" { f.client.forget(); }
                if calls == 2 && case == "refused" { return json!({"error":{"status":403}}) }
                json!({"ok":{"items":[{},{"content_id":"hidden"}],"nextCursor":"once"}})
            });
            let error = result.unwrap_err();
            match case {
                "refused" => assert_eq!(error.status(), Some(403)),
                "switched" => assert_eq!(error, Error::Changed),
                _ => assert_eq!(error, Error::Plain("Silo repeated a page of this list.")),
            }
            assert_eq!(calls, if case == "switched" { 1 } else { 2 });
        }
    }
}

#[test]
fn filmography_totals_are_independent_parallel_reads_and_keep_server_order() {
    let f = Fixture::new();
    let (client, who) = (&f.client, &f.who);
    let view = json!({"sort":"title","type":"movie"});
    let page = f.one(get_person_filmography_page(client, who, "p:7", &view, Some("a/="), false),
        json!({"op":"filmography","id":"p:7","view":view,"cursor":"a/="}),
        json!({"items":[{"content_id":"z"},{},{"content_id":"a"}],"nextCursor":"b"}));
    assert_eq!(page["items"][0]["Id"], "z");
    assert_eq!(page["items"][1]["Id"], "a");
    assert_eq!(page["nextCursor"], "b");
    let mut totals = Box::pin(get_person_filmography_counts(client, who, "p:7"));
    assert!(poll(&mut totals).is_pending());
    let mut calls = Vec::new();
    for kind in [None, Some("movie"), Some("series")] {
        let (id, command) = f.next().unwrap();
        assert_eq!(command["op"], "filmographyCount");
        assert_eq!(command["id"], "p:7");
        assert_eq!(command.get("kind").map(|k| k.as_str().unwrap()), kind);
        calls.push(id);
    }
    f.deliver(calls[2], json!({"ok":3}));
    f.deliver(calls[1], json!({"ok":2}));
    assert!(poll(&mut totals).is_pending());
    f.deliver(calls[0], json!({"ok":9}));
    assert_eq!(poll(&mut totals), Poll::Ready(Ok(json!({"all":9,"movie":2,"series":3}))));
}

#[test]
fn simultaneous_membership_checks_share_discovery_and_writes_keep_false() {
    let f = Fixture::new();
    let (client, who, caps) = (&f.client, &f.who, &f.caps);
    let mut favorite = Box::pin(is_favorite(client, who, caps, "m"));
    let mut watchlist = Box::pin(is_in_watchlist(client, who, caps, "m"));
    assert!(poll(&mut favorite).is_pending());
    assert!(poll(&mut watchlist).is_pending());
    f.drain();
    let (id, command) = f.next().unwrap();
    assert_eq!(command, json!({"op":"personalLists"}));
    assert!(f.next().is_none());
    f.deliver(id, json!({"ok":false}));
    f.drain();
    assert!(poll(&mut favorite).is_pending());
    assert!(poll(&mut watchlist).is_pending());
    for list in ["favorites", "watchlist"] {
        let (id, command) = f.next().unwrap();
        assert_eq!(command, json!({"op":"membership","list":list,"id":"m","modern":false}));
        f.deliver(id, json!({"ok":list == "favorites"}));
    }
    assert_eq!(poll(&mut favorite), Poll::Ready(Ok(json!(true))));
    assert_eq!(poll(&mut watchlist), Poll::Ready(Ok(json!(false))));
    f.one(set_favorite(client, who, "m", false),
        json!({"op":"setMembership","list":"favorites","id":"m","enabled":false}), Value::Null);
    f.one(set_watchlist(client, who, "m", true),
        json!({"op":"setMembership","list":"watchlist","id":"m","enabled":true}), Value::Null);
    f.one(set_watched(client, who, "m", false), json!({"op":"setWatched","id":"m","enabled":false}), Value::Null);
}

#[test]
fn membership_refusal_cannot_be_cached_as_a_negative_result() {
    let f = Fixture::new();
    let lookup = || is_favorite(&f.client, &f.who, &f.caps, "m");
    let error = f.run(lookup(), |args| {
        assert_eq!(args["op"], "personalLists");
        json!({"error":{"status":403}})
    }).unwrap_err();
    assert_eq!(error.status(), Some(403));
    let mut calls = 0;
    let value = f.run(lookup(), |args| {
        calls += 1;
        if calls == 1 { assert_eq!(args["op"], "personalLists"); }
        else { assert_eq!(args["modern"], true); }
        json!({"ok":true})
    }).unwrap();
    assert_eq!(value, true);
    assert_eq!(calls, 2);
}

#[test]
fn library_ids_and_people_keep_native_types_and_signed_image_queries() {
    let f = Fixture::new();
    let (client, who) = (&f.client, &f.who);
    let libraries = f.one(get_libraries(client, who), json!({"op":"libraries"}), json!([{"id":7}]));
    assert_eq!(libraries[0]["id"], 7);
    f.one(get_library_collections(client, who, 7), json!({"op":"collections","library":7}), json!([]));
    let people = f.one(search_people(client, who, "A + B",Some("video")), json!({"op":"searchPeople","query":"A + B","scope":"video"}),
        json!([{"id":"7","photoUrl":"/images/a?x=a%2Bb&y=1"},{"id":"8","photoUrl":"//bad"}]));
    assert_eq!(people[0]["photoUrl"], "https://example.test/sub/images/a?x=a%2Bb&y=1");
    assert!(people[1].get("photoUrl").is_none());
    let person = f.one(get_person(client, who, "7"), json!({"op":"person","id":"7"}),
        json!({"id":"7","photoUrl":"https://images.test/a?x=1","name":"Ann"}));
    assert_eq!(person["photoUrl"], "https://images.test/a?x=1");
}

// Episode spoilers and catalog cards.
fn episode() -> Value {
    json!({"Id":"e3","Type":"Episode","Name":"The visit","SeriesName":"Evening","SeriesId":"s",
        "ParentIndexNumber":0,"IndexNumber":3,"IndexNumberEnd":5,"Overview":"ending",
        "CardBackdropUrl":"/small","PosterUrl":"/poster","BackdropUrl":"/full",
        "PosterThumbhash":"tiny","BackdropThumbhash":"small",
        "SpannedEpisodes":[{"Id":"e4","Overview":"next ending"}]})
}

#[test]
fn first_frame_hides_episode_spoilers_without_changing_the_source() {
    let f = Fixture::new();
    let mut cards = cards::Cards::new(&f.client, &f.who);
    let original = episode();
    let shown = cards.card(&original, true, true).unwrap();
    assert_eq!(shown["image"], "");
    assert_eq!(shown["hero"]["backdrop"], "");
    assert_eq!(shown["hero"]["overview"], "");
    assert_eq!(cards.latest("e3").unwrap(), Some(&original));
    assert_eq!(shown["meta"], "Evening · S00E03–E05");
    assert_eq!(shown["hero"]["parts"], json!([{"text":"S00 · E03"},{"text":"The visit"}]));
    for images in [true, false] {
        for descriptions in [true, false] {
            cards.protect_episodes(images, descriptions);
            let visible = cards.for_display(&original);
            assert_eq!(visible.get("PosterUrl").is_none(), images);
            assert_eq!(visible.get("PosterThumbhash").is_none(), images);
            assert_eq!(visible.get("BackdropThumbhash").is_none(), images);
            assert_eq!(visible["SpannedEpisodes"][0].get("Overview").is_none(), descriptions);
            let shown = cards.card(&original, true, true).unwrap();
            assert_eq!(shown["image"], if images { "" } else { "https://example.test/sub/small" });
            assert_eq!(shown["hero"]["overview"], if descriptions { "" } else { "ending" });
            assert_eq!(shown["hero"]["backdrop"], if images { "" } else { "https://example.test/sub/full" });
        }
    }
    assert_eq!(cards.item("e3", None).unwrap(), Some(&episode()));
}

#[test]
fn card_headings_have_visible_fallbacks() {
    let f = Fixture::new();
    let mut cards = cards::Cards::new(&f.client, &f.who);
    for (kind, fallback) in [("Movie", "Untitled"), ("Series", "Untitled"), ("Season", "Untitled"),
        ("Episode", "Untitled"), ("Collection", "Collection"), ("Calendar", "Untitled"),
        ("Party", "Untitled")] {
        let blanks = [None, Some(Value::Null), Some(json!("")), Some(json!(" \t\u{a0}")),
            Some(json!("\u{200b}\u{200d}\u{2060}\u{feff}\u{ad}\u{2800}\u{fe0f}"))];
        for blank in blanks {
            let mut item = json!({"Id":"fixture", "Type":kind});
            if kind == "Collection" { item["CollectionCard"] = json!({}); }
            if let Some(value) = blank {
                item["Name"] = value.clone();
                item["SeriesName"] = value;
            }
            let card = cards.card(&item, false, true).unwrap();
            assert_eq!(card["title"], fallback, "{kind} {item}");
            assert_eq!(card["hero"]["title"], fallback, "{kind} {item}");
            assert!(card["hero"]["parts"].as_array().unwrap().iter().all(|part| part["text"] != fallback));
        }
    }

    let mut item = json!({"Type":"Episode", "Id":"fixture", "Name":"Episode name", "SeriesName":"Series name"});
    let hero = cards.hero(&item).unwrap();
    assert_eq!(hero["title"], "Series name");
    assert_eq!(hero["parts"], json!([{"text":"Episode name"}]));
    item["SeriesName"] = json!("\u{200b}");
    let hero = cards.hero(&item).unwrap();
    assert_eq!(hero["title"], "Episode name");
    assert_eq!(hero["parts"], json!([]));
}

#[test]
fn wide_episode_still_cannot_inherit_the_series_backdrops_clearance() {
    let f = Fixture::new();
    let mut cards = cards::Cards::new(&f.client, &f.who);
    let mut item = catalog_card(&json!({
        "type":"episode","content_id":"e","title":"The visit",
        "series_backdrop_url":"/series","series_backdrop_thumbhash":"series-hash",
        "still_url":"/ending","still_is_episode_still":true,"overview":"ending"
    }));
    let series = "https://example.test/sub/series";
    let still = "https://example.test/sub/ending";
    assert_eq!(item["CardBackdropUrl"], "/ending");
    let shown = cards.card(&item, true, true).unwrap();
    assert_eq!(shown["image"], series);
    assert_eq!(shown["hero"]["backdrop"], series);
    assert_eq!(cards.for_display(&item)["BackdropThumbhash"], "series-hash");
    assert_eq!(cards.latest("e").unwrap(), Some(&item));

    cards.protect_episodes(false, true);
    let revealed = cards.card(&item, true, true).unwrap();
    assert_eq!(revealed["image"], still);
    assert_eq!(revealed["hero"]["overview"], "");
    cards.protect_episodes(true, true);
    for data in [json!({"Played":true}), json!({"PlaybackPositionTicks":1})] {
        item["UserData"] = data;
        assert_eq!(cards.card(&item, true, true).unwrap()["image"], still);
    }
}

#[test]
fn wide_card_and_hero_require_independent_evidence_even_on_legacy_records() {
    let f = Fixture::new();
    let mut cards = cards::Cards::new(&f.client, &f.who);
    let mut item = episode();
    item["BackdropIsEpisodeStill"] = json!(false);
    for flag in [None, Some(Value::Null), Some(json!(true)), Some(json!("false"))] {
        if let Some(flag) = flag { item["CardBackdropIsEpisodeStill"] = flag; }
        let visible = cards.for_display(&item);
        assert!(visible.get("CardBackdropUrl").is_none());
        assert_eq!(visible["BackdropUrl"], "/full");
        assert_eq!(cards.card(&item, true, true).unwrap()["image"], "https://example.test/sub/full");
    }
    // A confirmed safe preview can also accompany a protected full image.
    item["CardBackdropIsEpisodeStill"] = json!(false);
    item["BackdropIsEpisodeStill"] = json!(true);
    let shown = cards.card(&item, true, true).unwrap();
    assert_eq!(shown["image"], "https://example.test/sub/small");
    assert_eq!(shown["hero"]["backdrop"], "");
    assert!(cards.for_display(&item).get("BackdropThumbhash").is_none());
}

#[test]
fn home_preview_replacement_is_filtered_before_the_wide_row_is_drawn() {
    use crate::runtime::{client::fixture, library::Library};
    let mut f = fixture::Fixture::new(fixture::viewer());
    let who = f.client.session().unwrap();
    let library = Library::new(f.client.clone(), who.clone(), f.tasks.spawner.clone());
    let rails = f.launch(|_| async move { library.get_home_rails().await });
    for _ in 0..4 {
        let (id, work) = f.fetch();
        let Work::Fetch { url, .. } = work else { unreachable!() };
        let reply = match url.split_once("/api/v2").unwrap().1 {
            "/home/layout" => json!({"sections":[{"id":"s","title":"Shows","featured":true}]}),
            "/images/capabilities" => json!({"state":"available","slot_width_params":{"backdrop":"backdrop_width"}}),
            "/home/sections/s/items?backdrop_width=1280" => json!({"items":[{
                "type":"episode","content_id":"e","backdrop_url":"/series","backdrop_is_episode_still":false
            }]}),
            "/home/sections/s/items?backdrop_width=368" => json!({"items":[{
                "type":"episode","content_id":"e","backdrop_url":"/preview","backdrop_is_episode_still":true
            }]}),
            _ => panic!("unexpected Home request"),
        };
        f.answer(id, 200, reply);
    }
    let mut rails = rails.take().unwrap();
    let rail = &mut rails[0];
    assert_eq!(rail["items"][0]["CardBackdropUrl"], "/preview");
    let mut cards = cards::Cards::new(&f.client, &who);
    let shown = cards.row(rail, true).unwrap();
    let series = format!("{}/series", fixture::HOME);
    let preview = format!("{}/preview", fixture::HOME);
    assert_eq!(shown["cards"][0]["image"], series);
    assert_eq!(shown["cards"][0]["hero"]["backdrop"], series);
    cards.protect_episodes(false, true);
    assert_eq!(cards.row(rail, true).unwrap()["cards"][0]["image"], preview);
    cards.protect_episodes(true, true);
    rail["items"][0]["UserData"]["Played"] = json!(true);
    assert_eq!(cards.row(rail, true).unwrap()["cards"][0]["image"], preview);
}

#[test]
fn series_art_and_progress_are_available_before_preferences_arrive() {
    let f = Fixture::new();
    let mut cards = cards::Cards::new(&f.client, &f.who);
    let mut safe = episode();
    safe["PosterIsEpisodeStill"] = json!(false);
    safe["BackdropIsEpisodeStill"] = json!(false);
    safe["EpisodePosterUrl"] = json!("/series");
    let narrow = cards.card(&safe, false, false).unwrap();
    assert_eq!(narrow["image"], "https://example.test/sub/series");
    assert_eq!(narrow["meta"], "S00E03–E05 · Evening");
    assert_eq!(narrow.get("hero"), Some(&Value::Null));
    assert_eq!(cards.for_display(&safe)["PosterUrl"], "/poster");
    assert_eq!(cards.for_display(&safe)["BackdropUrl"], "/full");
    assert!(cards.for_display(&safe).get("Overview").is_none());
    for state in [json!({"Played":true}),json!({"PlaybackPositionTicks":1})] {
        let mut item = episode();
        item["UserData"] = state;
        assert_eq!(cards.for_display(&item), item);
    }
    safe["IndexNumber"] = json!(3.0);
    safe["IndexNumberEnd"] = json!(5.0);
    assert_eq!(cards::meta(crate::localize::Language::resolve_for_test("en"), &safe, false), "Evening · S00E03–E05");
    safe["EpisodeLabels"] = json!("air_date");
    safe["AirDate"] = json!("2024-02-29T23:15:00-03:00");
    assert_eq!(cards::meta(crate::localize::Language::resolve_for_test("en"), &safe, true), "Feb 29, 2024 · Evening");
    assert_eq!(cards.hero(&safe).unwrap()["parts"][0]["text"], "Feb 29, 2024");
}

#[test]
fn card_labels_follow_a_late_language_read_without_changing_title_identity() {
    let f = Fixture::new();
    let choice = Rc::new(std::cell::Cell::new(Some(crate::localize::Language::resolve_for_test("en"))));
    let mut cards = cards::Cards::for_viewer(&f.client, &f.who, choice.clone());
    let mut movie = json!({"Id":"m","Name":"Movie","Type":"Movie","ProductionYear":2025,
        "RunTimeTicks":27000000000_i64,"UserData":{"PlaybackPositionTicks":600000000}});
    let initial = cards.card(&movie, false, true).unwrap();
    assert_eq!(initial["meta"], "Movie · 2025");
    for (tag, meta, remaining) in [("de","Film · 2025","Noch 44 Min."),
                                  ("ja","映画 · 2025","残り44分"),
                                  ("ar","فيلم · 2025","يتبقى 44 د"),
                                  ("en","Movie · 2025","44m left")] {
        choice.set(Some(crate::localize::Language::resolve_for_test(tag)));
        let changed = cards.card(&movie, false, true).unwrap();
        assert_eq!(changed["meta"], meta);
        assert_eq!(changed["hero"]["left"]["text"], remaining);
        for field in ["id","title","open","hold","progress"] {
            assert_eq!(changed[field], initial[field], "{tag} {field}");
        }
    }
    choice.set(Some(crate::localize::Language::resolve_for_test("ja")));
    movie["CardCaption"] = json!("Movie");
    assert_eq!(cards.card(&movie, false, true).unwrap()["meta"], "Movie");
}

#[test]
fn movie_facts_title_art_and_resume_use_the_home_rules() {
    let f = Fixture::new();
    let mut cards = cards::Cards::new(&f.client, &f.who);
    let movie = json!({"Id":"m","Name":"Flight","Type":"Movie","ProductionYear":2025,
        "RuntimeMinutes":45,"RunTimeTicks":27000000000_i64,"LogoUrl":"/logo","ContentRating":"pg",
        "ImdbRating":7.5,"TmdbRating":8.25,"Genres":[" ","Drama","Mystery"],
        "UserData":{"PlaybackPositionTicks":600000000,"PlayedPercentage":25}});
    let shown = cards.card(&movie, false, true).unwrap();
    assert_eq!(shown["progress"], 0.25);
    assert_eq!(shown["open"], json!(["film","m"]));
    assert_eq!(shown["hold"], json!({"name":"titleMenu","args":["m"]}));
    assert_eq!(shown["meta"], "Movie · 2025");
    assert_eq!(shown["hero"]["parts"], json!([
        {"text":"2025"},{"text":"0h 45m"},{"text":"8.3","tmdb":true},{"text":"Drama"}
    ]));
    assert_eq!(shown["hero"]["chip"], "PG");
    assert_eq!(shown["hero"]["left"]["text"], "44m left");
    assert_eq!(shown["hero"]["logo"], "https://example.test/sub/logo");
    let grid = cards.card(&movie, false, false).unwrap();
    assert_eq!(grid["logo"], shown["hero"]["logo"]);
    cards.display.title_art = false;
    assert_eq!(cards.hero(&movie).unwrap()["logo"], "");
    assert!(cards.card(&movie, false, false).unwrap().get("logo").is_none());
    assert_eq!(cards::left(crate::localize::Language::resolve_for_test("en"), 30.0, 100.0, false), Value::Null);
    assert_eq!(cards::left(crate::localize::Language::resolve_for_test("en"), 95.0, 100.0, false), Value::Null);
    assert_eq!(cards::left(crate::localize::Language::resolve_for_test("en"), 60.0, 100.0, true), Value::Null);
    assert_eq!(cards::minutes(Some(1.0)), "1m");
    assert_eq!(cards::minutes(Some(3570.0)), "1h 0m");
    assert_eq!(cards::minutes(None), "");
    assert_eq!(cards::two(0), "00");
    assert_eq!(cards::cut("A🎬B", 3), "A🎬");
    assert_eq!(cards::cut("A🎬B", -1), "A🎬");
}

#[test]
fn cards_preserve_scoped_search_results_and_refuse_stale_viewers() {
    let f = Fixture::new();
    let mut cards = cards::Cards::new(&f.client, &f.who);
    let mut item = json!({"Id":"same","Name":"Meridian","Type":"Movie"});
    let search = cards.card(&item, false, false).unwrap();
    for library in ["4","1"] {
        item["LibraryId"] = json!(library);
        let scoped = cards.card(&item, false, false).unwrap();
        assert_eq!(search["open"],scoped["open"]);
        assert_eq!(cards.latest("same").unwrap().unwrap()["LibraryId"], library);
    }
    assert!(cards.item("same", None).unwrap().unwrap().get("LibraryId").is_none());
    assert_eq!(cards.item("same", Some("4")).unwrap().unwrap()["LibraryId"], "4");
    assert!(cards.item("same", Some("other")).unwrap().is_none());
    f.client.forget();
    assert_eq!(cards.latest("same"), Err(Error::Changed));
    assert_eq!(cards.card(&item, false, false), Err(Error::Changed));
}

#[test]
fn rail_filters_before_limiting_and_keeps_collection_request_and_box_set_routes() {
    let f = Fixture::new();
    let mut cards = cards::Cards::new(&f.client, &f.who);
    let items: Vec<_> = (0..24).map(|i| json!({"Id":i.to_string(),"Name":"Film","Type":"Movie",
        "UserData":{"Played":i < 2}})).collect();
    let mut rail = json!({"id":"r","title":"Continue Watching","sectionId":"sec","libraryId":0,
        "cardLibraryId":"4","items":items});
    let shown = cards.row(&rail, true).unwrap();
    assert_eq!(shown["wide"],true);
    assert_eq!(shown["explore"],json!(["grid","section:0:sec:4:Continue Watching"]));
    assert_eq!(shown["cards"].as_array().unwrap().len(),20);
    assert_eq!(shown["cards"][0]["id"],"2");
    assert_eq!(shown["cards"][19]["id"],"21");
    rail["title"] = json!("Sets");
    rail["items"][0] = json!({"Id":"c","Name":"Stories","CollectionCard":{"source":"library","libraryId":7,"itemCount":1}});
    let sets = cards.row(&rail, true).unwrap();
    assert!(sets["explore"].is_null());
    assert_eq!(sets["cards"].as_array().unwrap().len(),24);
    assert_eq!(sets["cards"][0]["open"],json!(["grid","collection:library_collection:7:c:Stories"]));
    assert_eq!(sets["cards"][0]["meta"],"1 title");
    assert!(sets["cards"][0]["hold"].is_null());
    let boxed = json!({"Id":"box","Name":"West","BoxSet":{"libraryId":"7","id":"b","movieCount":2}});
    assert_eq!(cards::leads(&boxed),json!(["grid","boxset:7:b:West"]));
    assert_eq!(cards::meta(crate::localize::Language::resolve_for_test("en"), &boxed, false),"Box Set · 2 films");
    let request = json!({"Id":"request:a\"b","Type":"Movie","Name":"Ask","CardCaption":"Pending"});
    let card = cards.card(&request, false, false).unwrap();
    assert_eq!(card["open"],json!(["request","request:a\"b"]));
    assert_eq!(card["meta"],"Pending");
    assert!(card["hold"].is_null());
}

#[test]
fn scoped_series_target_and_opaque_personal_pages_use_the_original_profile() {
    use crate::runtime::client::fixture;
    let mut f = fixture::Fixture::new(fixture::viewer());
    let series = f.launch(|client| async move {
        get_catalog_item(&client, &client.session()?, "show", Some("73")).await
    });
    let (id, command) = f.operation("catalogItem");
    assert_eq!(command["id"], "show");
    assert_eq!(command["library"], "73");
    assert!(command["profile"] == json!({"id":"one","token":"profile-one"}));
    f.reply(id, json!({"ok":{"type":"series","content_id":"show","play_content_id":"bonus","play_season_number":0}}));
    let item = series.take().unwrap();
    assert_eq!(item["LibraryId"], "73");
    assert_eq!(item["PlayTarget"], json!({"id":"bonus","season":0}));

    for list in ["watchlist", "favorites"] {
        let read = f.launch(move |client| async move {
            let who = client.session()?;
            if list == "favorites" { get_favorites(&client, &who, false).await }
            else { get_watchlist(&client, &who, false).await }
        });
        for cursor in [None, Some("a/+b=&")] {
            let (id, Work::Silo { server, command, .. }) = f.io.take().unwrap() else { panic!("expected page") };
            assert_eq!(server, fixture::HOME);
            assert!(command["access"] == "initial" && command["profile"] == json!({"id":"one","token":"profile-one"}));
            assert_eq!(command["op"], "personalPage");
            assert_eq!(command["list"], list);
            assert_eq!(command.get("cursor"), cursor.map(Value::from).as_ref());
            let data = if cursor.is_none() {
                json!({"items":[{"content_id":"first"},{}],"nextCursor":"a/+b=&"})
            } else { json!({"items":[{"content_id":"last"}]}) };
            f.reply(id, json!({"ok":data}));
        }
        let items = read.take().unwrap();
        assert_eq!(items.as_array().unwrap().len(), 2);
        assert_eq!(items[0]["Id"], "first");
        assert_eq!(items[1]["Id"], "last");
        assert!(f.io.take().is_none());
    }
}

#[test]
fn returned_loan_cannot_start_retry_or_deliver_watch() {
    use crate::runtime::client::fixture;
    for stage in ["before", "renew", "after"] {
        let mut f = fixture::Fixture::new(fixture::viewer());
        let loan = f.client.loan(fixture::as_loan(fixture::viewer()), Rc::new(|| panic!("returned loan"))).unwrap();
        if stage == "before" { loan.end_loan() }
        let who = loan.clone();
        let read = f.launch(move |client| async move { read_watch(&client, &who, "film", None, "tv").await });
        if stage != "before" {
            let (id, _) = f.operation("watch");
            loan.end_loan();
            f.reply(id, if stage == "renew" { json!({"error":{"status":401}}) }
                else { json!({"ok":{"versions":[]}}) });
        }
        assert_eq!(read.take(), Err(Error::Changed));
        assert!(f.io.take().is_none());
    }
}

#[test]
fn retired_title_filmography_and_episode_reads_discard_success() {
    let f = Fixture::new();
    let (client, who) = (&f.client, &f.who);
    let view = json!({"sort":"newest"});
    let mut title = Box::pin(get_catalog_item(client, who, "film", None));
    let mut credits = Box::pin(get_person_filmography_page(client, who, "p", &view, None, false));
    let mut episodes = Box::pin(get_episodes(client, who, "show", 1, None));
    assert!(poll(&mut title).is_pending());
    assert!(poll(&mut credits).is_pending());
    assert!(poll(&mut episodes).is_pending());
    client.forget();
    for (op, ok) in [
        ("catalogItem", json!({"content_id":"film"})),
        ("filmography", json!({"items":[{"content_id":"film"}]})),
        ("episodes", json!([{"content_id":"episode"}])),
    ] {
        let (id, command) = f.next().unwrap();
        assert_eq!(command["op"], op);
        f.deliver(id, json!({"ok":ok}));
    }
    for read in [poll(&mut title), poll(&mut credits), poll(&mut episodes)] {
        assert_eq!(read, Poll::Ready(Err(Error::Changed)));
    }
    assert!(f.next().is_none());
}

#[test]
fn watchlist_replays_a_refused_read_only_for_the_same_viewer() {
    use crate::runtime::client::fixture;
    for switched in [false, true] {
        let mut f = fixture::Fixture::new(fixture::viewer());
        let result = f.launch(|client| async move { get_watchlist(&client, &client.session()?, false).await });
        let (id, first) = f.operation("personalPage");
        if switched { f.client.forget() }
        f.reply(id, json!({"error":{"status":401}}));
        if switched {
            assert_eq!(result.take(), Err(Error::Changed));
        } else {
            let renew = f.operation("renew").0;
            f.reply(renew, json!({"ok":{"accessToken":"rotated","refreshToken":"replacement"}}));
            let (retry, command) = f.operation("personalPage");
            assert_eq!(command["list"], "watchlist");
            assert!(command["profile"] == first["profile"] && command["access"] == "rotated");
            f.reply(retry, json!({"ok":{"items":[{"content_id":"film"}]}}));
            assert_eq!(result.take().unwrap()[0]["Id"], "film");
        }
        assert!(f.io.take().is_none());
    }
}

#[test]
fn unrestricted_types_and_explicit_preview_clearance_keep_each_image_independent() {
    let f = Fixture::new();
    let cards = cards::Cards::new(&f.client, &f.who);
    for kind in ["Movie", "Series"] {
        let mut title = episode();
        title["Type"] = kind.into();
        assert_eq!(cards.for_display(&title), title);
    }
    for flag in [Some(true), None, Some(false)] {
        let mut raw = json!({"type":"episode","id":"e","series_backdrop_url":"/series","still_url":"/frame"});
        if let Some(value) = flag { raw["still_is_episode_still"] = value.into() }
        let original = catalog_card(&raw);
        let visible = cards.for_display(&original);
        assert_eq!(original["CardBackdropUrl"], "/frame");
        assert_eq!(visible["BackdropUrl"], "/series");
        assert_eq!(visible.get("CardBackdropUrl").and_then(Value::as_str), (flag == Some(false)).then_some("/frame"));
    }
}

#[cfg(feature = "player")]
#[test]
fn shelf_episodes_check_ownership_and_readability_before_projection() {
    let f = Fixture::new();
    let row = json!({"content_id":"a","season_number":0,"episode_number":3,"title":"Title"});
    let mut rows = vec![row.clone()];
    for patch in [
        json!({"series_id":"wrong"}), json!({"series_id":{}}), json!({"library_id":8}),
        json!({"library_id":false}), json!({"season_number":1}), json!({"season_number":null}),
        json!({"episode_number":-1}), json!({"episode_number_end":2}), json!({"content_id":" "}),
        json!({"type":"movie"}), json!({"files":[]}), json!({"files":[{"unreadable":true}]}),
        json!({"files":[{"library_id":"8"}]}), json!({"files":[{"unreadable":"no"}]}),
    ] {
        let mut bad = row.clone();
        bad.as_object_mut().unwrap().extend(patch.as_object().unwrap().clone());
        rows.push(bad);
    }
    rows.push(json!({"content_id":"b","season_number":0,"episode_number":4,"series_id":2,
        "library_id":7,"files":[{"unreadable":true},{"unreadable":false,"library_id":"7"}]}));
    let choices = f.one(shelf_episodes(&f.client, &f.who, "2", 0, Some("7")),
        json!({"op":"episodes","id":"2","season":0,"library":"7"}), Value::Array(rows));
    assert_eq!(choices.as_array().unwrap().len(),2);
    assert_eq!(choices[0]["Id"],"a");
    assert_eq!(choices[1]["Id"],"b");
    assert_eq!(choices[1]["HasEpisodeFile"],true);
    for row in choices.as_array().unwrap() {
        assert_eq!(row["SeriesId"],"2");
        assert_eq!(row["LibraryId"],"7");
    }
}

#[test]
fn episode_caption_ignores_blank_series() {
    let f = Fixture::new();
    let mut cards = cards::Cards::new(&f.client, &f.who);
    let item = json!({"Id":"e","Type":"Episode","Name":"Extra","SeriesName":"  ","IndexNumber":2});
    for wide in [false, true] {
        assert_eq!(cards.card(&item, wide, false).unwrap()["meta"], "E02");
    }
}
