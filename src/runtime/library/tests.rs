//! Exercise the real client and transport with synthetic HTTP replies only.
use super::{browse::catalog_page, cards::*, discovery::*, *};
use crate::{
    http::Answer,
    runtime::{client::fixture::account, tasks::Tasks, transport::{Reply, Transport, Work}},
};
use serde_json::json;
use std::task::{Context, Waker};

struct Server {
    tasks: Tasks,
    io: Transport,
}

fn fixture() -> (Library, Server) {
    let tasks = Tasks::default();
    let io = Transport::default();
    let client = Client::new(io.clone(), tasks.spawner.clone(), account(json!({"serverUrl":"HTTPS://example.invalid/Mount/", "userId":"reader",
            "profileId":"main", "accessToken":"synthetic"})));
    let who = client.session().unwrap();
    (Library::new(client, who, tasks.spawner.clone()), Server { tasks, io })
}

impl Server {
    // Reply in reverse within each batch. No headers are retained or printed.
    fn drive<T>(&mut self, job: impl Future<Output = T>,
                mut reply: impl FnMut(&str, &str, Option<Value>) -> (u16, Value)) -> T {
        let mut job = pin!(job);
        let mut cx = Context::from_waker(Waker::noop());
        for _ in 0..300 {
            self.tasks.drain();
            if let Poll::Ready(value) = job.as_mut().poll(&mut cx) {
                assert!(self.io.take().is_none());
                return value;
            }
            self.tasks.drain();
            let mut replies = vec![];
            while let Some((id, work)) = self.io.take() {
                let Work::Fetch { method, url, body, .. } = work else { panic!("expected HTTP") };
                let path = url.strip_prefix("https://example.invalid/Mount/api/v2").unwrap();
                let body = (!body.is_empty()).then(|| serde_json::from_str(&body).unwrap());
                let (status, data) = reply(method, path, body);
                let body = if status == 204 { vec![] } else { data.to_string().into_bytes() };
                let heads = vec![("content-type".into(), "application/json".into())];
                replies.push((id, Reply::Http(Some(Rc::new(Answer { status, heads, body })))));
            }
            for (id, reply) in replies.into_iter().rev() { self.io.deliver(id, reply); }
        }
        panic!("request did not settle")
    }
}

fn widths() -> Value {
    json!({"state":"available","slot_width_params":{
        "poster":"poster_width","logo":"logo_width","backdrop":"backdrop_width"
    }})
}

#[test]
fn grouped_episodes_use_only_a_confirmed_portrait_beside_the_still() {
    let mut row = json!({"type":"episode","content_id":"e","still_url":"/still","poster_url":"/series"});
    for flag in [Value::Null, json!(true), json!(false)] {
        row["poster_is_episode_still"] = flag.clone();
        let card = catalog_card(&row);
        assert_eq!(card["PosterUrl"], "/still");
        assert_eq!(card["EpisodePosterUrl"].as_str(), (flag == false).then_some("/series"));
    }
    row["season_poster_url"] = "/season".into();
    assert_eq!(catalog_card(&row)["EpisodePosterUrl"], "/season");
    row["series_poster_url"] = "/show".into();
    assert_eq!(catalog_card(&row)["EpisodePosterUrl"], "/show");
}

#[test]
fn typed_cards_keep_season_zero_span_art_and_progress_provenance() {
    let card = catalog_card(&json!({
        "type":"EPISODE", "content_id":0, "id":"other", "title":"", "series_id":8,
        "season_number":0, "episode_number":1, "episode_number_end":2,
        "spanned_episodes":[{"content_id":"other","episode_number":2,"title":null}],
        "still_url":"/still", "still_thumbhash":"stillhash", "still_is_episode_still":true,
        "poster_url":"/poster", "series_poster_url":"/show", "series_backdrop_url":"/banner",
        "duration_seconds":90, "position_seconds":45, "user_data":{"played":false},
        "user_state":{"played":true, "in_watchlist":false},
        "ratings":[{"source":"x","name":"X","display":"8.8"}, {"source":"y","display":9}],
        "genres":["Drama",false], "upcoming_event":{"air_date":"2026-03-01","air_time":null}
    }));
    assert_eq!(card["Id"], "0");
    assert_eq!(card["Name"], "Untitled");
    assert_eq!(card["Type"], "Episode");
    assert_eq!(card["SeriesId"], "8");
    assert_eq!(card["ParentIndexNumber"], 0);
    assert_eq!(card["IndexNumberEnd"], 2);
    assert_eq!(card["SpannedEpisodes"], json!([{"Id":"other","IndexNumber":2,"Name":""}]));
    assert_eq!(card["PosterUrl"], "/still");
    assert_eq!(card["PosterThumbhash"], "stillhash");
    assert_eq!(card["PosterIsEpisodeStill"], true);
    assert_eq!(card["EpisodePosterUrl"], "/show");
    assert_eq!(card["BackdropIsEpisodeStill"], false);
    assert_eq!(card["CardBackdropUrl"], "/still");
    assert_eq!(card["BackdropUrl"], "/banner");
    assert_eq!(card["Genres"], json!(["Drama"]));
    assert_eq!(list(&card["Ratings"]).len(), 1);
    assert_eq!(card["UpcomingEvent"], json!({"AirDate":"2026-03-01"}));
    assert_eq!(card["RuntimeMinutes"], 2);
    assert_eq!(card["RunTimeTicks"], 900000000);
    assert_eq!(card["UserData"], json!({"Played":false,"InWatchlist":false,
        "PlaybackPositionTicks":450000000,"PlayedPercentage":50}));
    let season = catalog_card(&json!({"type":"season","season_number":0,"episode_number":6}));
    assert_eq!(season["IndexNumber"], 0);
    assert!(season.get("ParentIndexNumber").is_none());
}

#[test]
fn omitted_title_fields_keep_progress_and_zero_restarts() {
    let raw = json!({"content_id":"m","type":"movie","user_data":{"position_seconds":55,"duration_seconds":110,"played":false}});
    let card = catalog_card(&raw);
    let omitted = catalog_card(&json!({"id":"m","content_id":null,"position_seconds":null,"duration_seconds":"110"}));
    assert_eq!(omitted["Id"], "m");
    assert!(omitted.get("RunTimeTicks").is_none());
    assert_eq!(omitted["UserData"], json!({}));
    let merged = crate::runtime::catalog::episodes::with_title_read(&card, &omitted);
    assert_eq!(merged["UserData"]["PlaybackPositionTicks"], 550000000);
    assert_eq!(merged["UserData"]["PlayedPercentage"], 50);
    assert_eq!(merged["UserData"]["Played"], false);
    assert_eq!(merged["RunTimeTicks"], 1100000000);
    for restart in [json!({"position_seconds":0}), json!({"position_seconds":15,"user_data":{"position_seconds":0}})] {
        let data = catalog_card(&restart);
        assert_eq!(data["UserData"], json!({"PlaybackPositionTicks":0,"PlayedPercentage":0}));
        let merged = crate::runtime::catalog::episodes::with_title_read(&card, &data);
        assert_eq!(merged["UserData"]["PlaybackPositionTicks"], 0);
        assert_eq!(merged["UserData"]["PlayedPercentage"], 0);
    }
    let precise = catalog_card(&json!({"runtime":30, "duration_seconds":100, "position_seconds":0.12345678,
        "user_data":{"progress_percent":0}}));
    assert_eq!(precise["UserData"]["PlaybackPositionTicks"], 1234568);
    assert_eq!(precise["UserData"]["PlayedPercentage"], 0);
    assert_eq!(precise["RunTimeTicks"], 1000000000);
    assert_eq!(precise["RuntimeMinutes"], 30);
}

#[test]
fn artwork_preserves_signed_bytes_and_has_explicit_logo_preference() {
    let (api, _) = fixture();
    let who = &api.who;
    let opaque = "art?x=%2f+y&x=%20";
    let direct = format!("https://other.invalid/{opaque}");
    assert_eq!(server_image_url(who, &format!("/{opaque}")), format!("https://example.invalid/Mount/{opaque}"));
    assert_eq!(server_image_url(who, &direct), direct);
    for invalid in ["", "//other.invalid", "data:x", "file:///x", "a b", "a\\b", "a\nb"] {
        assert_eq!(server_image_url(who, invalid), "");
    }
    let item = json!({"LogoUrl":opaque,"PosterUrl":"/p","BackdropUrl":"/b","CardBackdropUrl":"/s"});
    assert_eq!(media_logo_url(who, &item, false), "");
    assert_eq!(media_logo_url(who, &item, true), server_image_url(who, opaque));
    assert!(image_url(who, &item).ends_with("/p"));
    assert!(backdrop_url(who, &item).ends_with("/b"));
    let mut cards = crate::runtime::titles::cards::Cards::new(&api.client, who);
    let mut wide = item;
    for (field, path) in [("CardBackdropUrl", "/s"), ("BackdropUrl", "/b"), ("PosterUrl", "/p")] {
        assert_eq!(cards.card(&wide, true, false).unwrap()["image"], server_image_url(who, path));
        wide[field] = "".into();
    }
    assert_eq!(cards.card(&wide, true, false).unwrap()["image"], "");
}

#[test]
fn home_uses_matching_preview_ids_and_preserves_card_library_through_explore() {
    let (api, mut server) = fixture();
    let rails = server.drive(api.get_home_rails(), |method, path, _| {
        assert_eq!(method, "GET");
        let body = match path {
            "/home/layout" => json!({"sections":[
                {"id":"a/b ?","section_type":"continue_watching","title":"Watching","library_id":12},
                {"id":"changed","section_type":"latest"}, {"id":"empty","section_type":"latest"}
            ]}),
            "/images/capabilities" => widths(),
            "/home/sections/a%2Fb%20%3F/items?poster_width=188&backdrop_width=1280&logo_width=880" =>
                json!({"id":"a/b ?", "library_id":"73", "items":[
                    {"content_id":"a","backdrop_url":"/large"}, {"content_id":"b","backdrop_url":"/other"}
                ]}),
            "/home/sections/a%2Fb%20%3F/items?backdrop_width=368" =>
                json!({"items":[{"content_id":"z","backdrop_url":"/bad"},{"content_id":"b","backdrop_url":"/small"}]}),
            p if p.starts_with("/home/sections/changed/") => json!({"id":"unexpected","items":[{"content_id":"x"}]}),
            p if p.starts_with("/home/sections/empty/") => json!({"items":[]}),
            _ => panic!("unexpected route"),
        };
        (200, body)
    }).unwrap();
    assert_eq!(list(&rails).len(), 1);
    let row = &rails[0];
    assert_eq!(row.get("libraryId"), Some(&Value::Null));
    assert_eq!(row["cardLibraryId"], "73");
    assert_eq!(row["items"][0]["LibraryId"], "73");
    assert_eq!(row["items"][0]["CardBackdropUrl"], "/large");
    assert_eq!(row["items"][1]["CardBackdropUrl"], "/small");
    let page = server.drive(api.get_section_browse_page(row, Some("a/+b")), |_, path, _| {
        assert_eq!(path, "/catalog?source=section&section_id=a%2Fb+%3F&scope=home&limit=100&skip_total=true&cursor=a%2F%2Bb&poster_width=272&logo_width=880");
        (200, json!({"items":[{"content_id":"m"},{}],"page":{"has_more":true,"next_cursor":"next"}}))
    }).unwrap();
    assert_eq!(page["items"][0]["LibraryId"], "73");
    assert_eq!(list(&page["items"]).len(), 1);
    assert_eq!(page["nextCursor"], "next");
}

#[test]
fn library_rows_share_capabilities_preserve_order_and_distinguish_collection_sources() {
    let (api, mut server) = fixture();
    let mut reads = 0;
    let libraries = [json!({"id":4}), json!({"id":2})];
    let rows = server.drive(api.get_libraries_rails(&libraries), |_, path, _| {
        if path == "/images/capabilities" {
            reads += 1;
            return (200, json!({}));
        }
        if path.ends_with("/layout") {
            return (200, json!({"sections":[{"id":"c","section_type":"collection_posters"},
                {"id":"v","section_type":"latest","library_id":77}]}));
        }
        if path.ends_with("/c/items") {
            return (200, json!({"collections":[{"id":"u","source":"user","item_count":0},
                {"id":"l","source":"library","library_id":"12"},{"id":"x","source":"library","library_id":0}]}));
        }
        (200, json!({"library_id":55,"items":[{"content_id":"x"}]}))
    }).unwrap();
    assert_eq!(reads, 1);
    assert_eq!(rows[0]["id"], "4-c");
    assert_eq!(rows[1]["id"], "4-v");
    assert_eq!(rows[1]["items"][0]["LibraryId"], "4");
    assert_eq!(rows[2]["id"], "2-c");
    assert_eq!(list(&rows[0]["items"]).len(), 2);
    assert_eq!(rows[0]["items"][0]["CollectionCard"], json!({"source":"user","itemCount":0}));
    assert_eq!(rows[0]["items"][1]["CollectionCard"]["libraryId"], 12);
}

#[test]
fn untitled_collections_still_render_beside_named_collections() {
    let (api, mut server) = fixture();
    let rows = server.drive(api.get_home_rails(), |_, path, _| match path {
        "/images/capabilities" => (200,json!({})),
        "/home/layout" => (200,json!({"sections":[{"id":"sets","section_type":"collection_posters","title":"Sets"}]})),
        "/home/sections/sets/items" => (200,json!({"collections":[
            {"id":"a","source":"user"},
            {"id":"b","source":"library","library_id":4,"title":false},
            {"id":"c","source":"user","title":"Named"}]})),
        _ => panic!("unexpected Home request"),
    }).unwrap();
    let mut cards = crate::runtime::titles::cards::Cards::new(&api.client, &api.who);
    let shown = cards.row(&rows[0],true).unwrap();
    let page = json!({"rows":[shown]});
    crate::view::Message::read("rails","home".into(),&page.to_string()).unwrap();
    assert_eq!(shown["cards"][0]["title"], "Collection");
    assert_eq!(shown["cards"][1]["open"], json!(["grid","collection:library_collection:4:b:Collection"]));
    assert_eq!(shown["cards"][2]["title"], "Named");
}

#[test]
fn no_filled_home_rows_returns_first_failure_and_changed_viewer_cannot_get_partial_rows() {
    for changed in [false, true] {
        let (api, mut server) = fixture();
        let result = server.drive(api.get_home_rails(), |_, path, _| match path {
            "/home/layout" => (200, json!({"sections":[{"id":"first"},{"id":"second"}]})),
            "/images/capabilities" => (200, json!({})),
            "/home/sections/first/items" => (403, json!({})),
            "/home/sections/second/items" if changed => {
                api.client.forget();
                (200, json!({"items":[{"content_id":"other"}]}))
            }
            _ => (500, json!({})),
        });
        if changed { assert_eq!(result, Err(Error::Changed)); }
        else { assert_eq!(result.unwrap_err().status(), Some(403)); }
    }
}

#[test]
fn browse_post_keeps_boolean_facets_and_collection_order_has_no_sort() {
    let (api, mut server) = fixture();
    let rules = json!([{"field":"watched","op":"is","value":false},{"field":"hdr","op":"is","value":true}]);
    let options = json!({"type":"Movie", "limit":40, "groups":[{"match":"all","rules":rules}],
        "scope":{"source":"library_collection","collectionId":"r/+"}, "sort":"collection", "letter":"#"});
    let page = server.drive(api.get_library_items_page(Some(73), &options), |method, path, body| {
        if path == "/images/capabilities" { return (200, widths()) }
        assert_eq!((method, path), ("POST", "/catalog/query?poster_width=256&logo_width=880"));
        assert_eq!(body.unwrap(), json!({"type":"movie","limit":40,"skip_total":true,"source":"library_collection",
            "collection_id":"r/+","library_id":"73","name_prefix":"#","groups":options["groups"],"match":"all"}));
        (200, json!({"items":[{"content_id":"m"}]}))
    }).unwrap();
    assert_eq!(page["items"][0]["LibraryId"], "73");
    assert!(page.get("nextCursor").is_none());
    let options = json!({"order":"desc", "cursor":"a =+&🙂"});
    server.drive(api.get_library_items_page(Some(0), &options), |method, path, body| {
        assert_eq!((method, path), ("GET", "/catalog?source=query&library_id=0&limit=100&skip_total=true&cursor=a+%3D%2B%26%F0%9F%99%82&sort=-title&poster_width=256&logo_width=880"));
        assert!(body.is_none());
        (200, json!({"items":[]}))
    }).unwrap();
}

#[test]
fn collection_sort_round_trips_source_and_clears_the_viewer_override() {
    let (api,mut server) = fixture();
    for kind in ["library","user"] {
        let scope = json!({"collectionId":"a/b","source":format!("{kind}_collection")});
        for field in ["title","collection"] {
            let mut written = false;
            server.drive(api.save_collection_sort(&scope,field,"desc"), |method,path,body| {
                if method == "GET" {
                    assert_eq!(path,"/collections/capabilities");
                    return (200,json!({"allowed":true,"collection_sort_preferences":true,"sort_preference_kinds":[kind]}))
                }
                written = true;
                if field == "collection" {
                    assert_eq!(method,"DELETE");
                    assert_eq!(path,format!("/collections/sort-preference?collection_kind={kind}&collection_id=a%2Fb"));
                    (204,Value::Null)
                } else {
                    assert_eq!((method,path),("PUT","/collections/sort-preference"));
                    assert_eq!(body.unwrap(),json!({"collection_id":"a/b","collection_kind":kind,"field":"title","order":"desc"}));
                    (200,json!({}))
                }
            }).unwrap();
            assert!(written);
        }
        assert!(server.drive(api.save_collection_sort(&scope,"title","asc"), |method,_,_| {
            assert_eq!(method,"GET");
            (200,json!({"allowed":false}))
        }).is_err());
    }
    let page = catalog_page(&json!({"items":[],"effective_sort":{"field":"title","order":"desc"}}),None,None).unwrap();
    assert_eq!(page["effectiveSort"],json!({"field":"title","order":"desc"}));
}

#[test]
fn catalog_continuations_reject_repeats_and_inconsistent_flags() {
    for page in [json!({"has_more":true}), json!({"has_more":false,"next_cursor":"next"}),
        json!({"has_more":true,"next_cursor":"again"}), json!({})]
    {
        let data = json!({"items":[],"page":page});
        assert_eq!(catalog_page(&data, None, Some("again")), Err(Error::Plain("This list has changed. Open it again.")));
    }
}

#[test]
fn global_search_keeps_duplicate_title_ids_and_retries_failed_image_discovery() {
    let (api, mut server) = fixture();
    for retry in [false, true] {
        let cards = server.drive(async {
            let caps = api.search_capabilities().await.unwrap_or_default();
            let kind = if caps["video_with_episodes_scope"] == true { "video_with_episodes" } else { "video" };
            let params = api.search_params("A +~!",kind).await?;
            Ok::<_,crate::runtime::client::Error>(api.search_page(params,None).await?["items"].take())
        }, |_, path, _| {
            match path {
                "/images/capabilities" if retry => return (200, widths()),
                "/catalog/search/capabilities" if retry => return (200, json!({"video_with_episodes_scope":true})),
                "/images/capabilities" | "/catalog/search/capabilities" => return (404, json!({})),
                _ => {}
            }
            let expected = if retry {
                "/catalog?poster_width=282&logo_width=880&type=video_with_episodes&source=query&q=A+%2B%7E%21&limit=100&skip_total=true"
            } else {
                "/catalog?type=video&source=query&q=A+%2B%7E%21&limit=100&skip_total=true"
            };
            assert_eq!(path, expected);
            (200, json!({"items":[{"content_id":"hd","title":"Film"},{"content_id":"uhd","title":"Film"}]}))
        }).unwrap();
        assert_eq!(cards[0]["Id"], "hd");
        assert_eq!(cards[1]["Id"], "uhd");
        assert!(cards[0].get("LibraryId").is_none());
    }
}

#[test]
fn home_dismissals_use_path_segments_and_surface_specific_anchors() {
    let (api, mut server) = fixture();
    for (surface, field) in [("continue_watching","progress_updated_at"), ("next_up","series_id")] {
        server.drive(api.dismiss_home_item(surface, "a/b ?!~", "anchor"), |method, path, body| {
            assert_eq!(method, "PUT");
            assert_eq!(path, format!("/home/dismissals/{surface}/a%2Fb%20%3F!~"));
            assert_eq!(body.unwrap()[field], "anchor");
            (204, Value::Null)
        }).unwrap();
    }
}

#[test]
fn boxes_history_and_for_you_keep_keys_and_server_order() {
    let (api, mut server) = fixture();
    let data = json!({"id":"a/b","library_id":"7 +","title":"Box", "poster_url":null, "movie_count":2});
    let boxes = server.drive(api.search_box_sets("A B"), |_, path, _| {
        assert_eq!(path, "/catalog/box-sets?q=A+B&limit=10");
        (200, json!({"items":[data]}))
    }).unwrap();
    assert_eq!(boxes[0]["Id"], "box:7 +:a/b");
    assert_eq!(boxes[0].get("PosterUrl"), Some(&Value::Null));
    assert!(boxes[0].get("BackdropUrl").is_none());
    let boxed = server.drive(api.get_box_set("a/b", "7 +"), |_, path, _| {
        assert_eq!(path, "/catalog/box-sets/a%2Fb?library_id=7+%2B");
        let mut reply = data.clone();
        reply["items"] = json!([{"content_id":"m"}]);
        (200, reply)
    }).unwrap();
    assert_eq!(boxed["items"][0]["LibraryId"], "7 +");
    server.drive(api.get_history_page(Some("c/2")), |_, path, _| {
        if path == "/images/capabilities" { return (200, widths()) }
        assert_eq!(path, "/history?limit=100&cursor=c%2F2&poster_width=272&logo_width=880");
        (200, json!({"items":[]}))
    }).unwrap();
    let rows = server.drive(api.get_for_you_rails(), |_, path, _| {
        assert_eq!(path, "/recommendations/for-you/rows?poster_width=188&backdrop_width=1920&logo_width=880&limit=20");
        (200, json!({"items":[{"type":"top","items":[]},{"type":"top","items":[{"content_id":"a"}]}]}))
    }).unwrap();
    assert_eq!(rows[0]["id"], "top-0");
    assert_eq!(rows[1]["id"], "top-1");
}

#[test]
fn filters_and_ratings_keep_direct_and_technical_sources_distinct() {
    let (api, mut server) = fixture();
    let scope = json!({"source":"user_collection","collectionId":"x +y"});
    let filters = server.drive(api.get_catalog_filter_options(Some(4), &scope), |_, path, _| {
        assert_eq!(path, "/catalog/filters?source=user_collection&collection_id=x+%2By&library_id=4");
        (200, json!({"content_ratings":["PG"],"genres":null,"technical":{"audio_languages":["eng"]}}))
    }).unwrap();
    assert_eq!(filters["genres"], json!([]));
    assert_eq!(filters["contentRatings"], json!(["PG"]));
    assert_eq!(filters["audioLanguages"], json!(["eng"]));
    assert_eq!(filters["subtitleLanguages"], json!([]));
    let ratings = server.drive(api.get_ratings_capability(), |_, path, _| {
        assert_eq!(path, "/capabilities/ratings");
        (200, json!({"sources":[{"source":"rt_critic"}, {"source":"imdb"}]}))
    }).unwrap();
    assert_eq!(ratings["sources"], json!(["rt_critic", "imdb"]));
}

#[test]
fn calendar_requests_known_logo_width_and_keeps_the_returned_address() {
    let (api, mut server) = fixture();
    server.drive(api.artwork_width_params(&[]), |_, path, _| {
        assert_eq!(path, "/images/capabilities");
        (200, widths())
    }).unwrap();
    let calendar = server.drive(api.get_calendar("2027-01-02", "2027-01-03", "all", "UTC"), |_, path, _| {
        assert_eq!(path, "/calendar?start=2027-01-02&end=2027-01-03&filter=all&timezone=UTC&logo_width=880");
        (200, json!({"events":[{"date":"2027-01-02","items":[
            {"type":"movie","content_id":"fixture","logo_url":"/fixture/logo/880"}
        ]}]}))
    }).unwrap();
    assert_eq!(calendar[0]["items"][0]["logoUrl"], "/fixture/logo/880");
}

#[test]
fn calendar_keeps_server_day_order_and_missing_differs_from_null() {
    let (api, mut server) = fixture();
    let days = server.drive(api.get_calendar("2026-01-01","2026-01-07","all","Europe/Dublin"), |_, path, _| {
        assert_eq!(path, "/calendar?start=2026-01-01&end=2026-01-07&filter=all&timezone=Europe%2FDublin");
        (200, json!({"events":[{"date":"2026-01-03","items":[
            {"content_id":"a","episode_title":null,"season_number":0,"air_date":"2026-01-02","watched":1},
            {"content_id":"b","local_air_date":"2026-01-04","watched":true,"badges":["new"]}
        ]},{"date":"2026-01-01","items":[]}]}))
    }).unwrap();
    let items = &days[0]["items"];
    assert_eq!(items[0], json!({"contentId":"a","episodeTitle":null,"seasonNumber":0,
        "airDate":"2026-01-02","localAirDate":"2026-01-03","watched":false,"badges":[]}));
    assert_eq!(items[1], json!({"contentId":"b","localAirDate":"2026-01-04","watched":true,"badges":["new"]}));
    assert_eq!(days[1]["date"], "2026-01-01");
}

#[test]
fn request_continuations_are_opaque_and_never_return_partial_results() {
    let (api, mut server) = fixture();
    for repeat in [true, false] {
        let mut index = 0;
        let result = server.drive(api.requests_while(&|| true).get_my_requests(), |_, path, _| {
            index += 1;
            assert_eq!(path, if index == 1 { "/requests/mine?limit=50" }
                else { "/requests/mine?limit=50&cursor=a%2Bb%2F" });
            (200, json!({"items":[{"id":index, "outcome":"failed"}],
                "page":{"has_more":index == 1 || repeat, "next_cursor":"a+b/"}}))
        });
        assert_eq!(index, 2);
        if repeat {
            assert_eq!(result, Err(Error::Plain("Couldn't load the complete request list.")));
        } else {
            let mine = result.unwrap();
            assert_eq!(mine[0]["id"], "1");
            assert_eq!(mine[1]["id"], "2");
            assert_eq!(mine[1]["removable"], true);
        }
    }
    let mut count = 0;
    let result = server.drive(api.requests_while(&|| true).get_my_requests(), |_, _, _| {
        count += 1;
        (200, json!({"items":[], "page":{"has_more":true, "next_cursor":count.to_string()}}))
    });
    assert!(result.is_err());
    assert_eq!(count, 100);
}

#[test]
fn request_actions_and_writes_filter_fields_and_classify_removal_conflicts() {
    let (api, mut server) = fixture();
    let item = suggestion(&json!({"media_type":"tv/special", "tmdb_id":8, "title":"Eight",
        "year":null,"request":null}));
    assert_eq!(item["availability"], "missing");
    assert_eq!(item["requestable"], false);
    assert_eq!(item["following"], false);
    assert!(item.get("requestId").is_none());
    let made = server.drive(api.requests_while(&|| true).create_media_request(&item), |method, path, body| {
        assert_eq!((method, path), ("POST", "/requests"));
        assert_eq!(body.unwrap(), json!({"media_type":"tv/special","tmdb_id":8,"title":"Eight","year":null,"overview":""}));
        (200, json!({"id":"a/b","outcome":"failed","targets":[{"status":"completed"}]}))
    }).unwrap();
    assert_eq!(made["removable"], false);
    for on in [true, false] {
        server.drive(api.requests_while(&|| true).set_request_follow(&item, on), |method, path, body| {
            assert_eq!(method, if on { "PUT" } else { "DELETE" });
            assert_eq!(path, "/requests/follows/tv%2Fspecial/8");
            assert!(body.is_none());
            (204, Value::Null)
        }).unwrap();
    }
    server.drive(api.requests_while(&|| true).cancel_media_request("a/b"), |method, path, body| {
        assert_eq!((method, path), ("POST", "/requests/a%2Fb/cancel"));
        assert_eq!(body, Some(json!({})));
        (200, json!({"id":"a/b","outcome":"cancelled"}))
    }).unwrap();
    for status in [204, 404, 409, 403] {
        let result = server.drive(api.requests_while(&|| true).remove_failed_request("a/b"), |method, path, body| {
            assert_eq!((method, path), ("DELETE", "/requests/a%2Fb"));
            assert!(body.is_none());
            (status, json!({}))
        });
        match status {
            204 => assert_eq!(result.unwrap(), "removed"),
            404 | 409 => assert_eq!(result.unwrap(), "changed"),
            _ => assert_eq!(result.unwrap_err().status(), Some(403)),
        }
    }
    assert_eq!(request_artwork_url("/poster-x_1.jpg"), "https://image.tmdb.org/t/p/w780/poster-x_1.jpg");
    for invalid in ["", "/", "../other", "x/y", "x?size=2", "https://other.invalid"] {
        assert_eq!(request_artwork_url(invalid), "");
    }
}

#[test]
fn discovery_search_and_detail_return_only_explicit_actions() {
    let (api, mut server) = fixture();
    let media = json!({"title":"Sample", "media_type":"movie", "tmdb_id":42,
        "request":{"following":true, "requestable":false, "reason":"requested", "request_id":"r"}});
    let status = server.drive(api.requests_while(&|| true).get_requests_feature_status(), |method, path, _| {
        assert_eq!((method, path), ("GET", "/requests/status"));
        (200, json!({"requests_enabled":true, "allowed":false}))
    }).unwrap();
    assert_eq!(status["allowed"], false);
    let groups = server.drive(api.requests_while(&|| true).get_requests_discover(), |_, path, _| {
        assert_eq!(path, "/requests/discover");
        (200, json!({"items":[{"key":"popular","title":"Popular","results":[media]}]}))
    }).unwrap();
    let item = &groups[0]["items"][0];
    assert_eq!(item["requestId"], "r");
    assert_eq!(item["following"], true);
    assert_eq!(item["requestable"], false);
    let results = server.drive(api.requests_while(&|| true).search_requests("Sample +"), |_, path, _| {
        assert_eq!(path, "/requests/search?q=Sample+%2B&page=1&media_type=all");
        (200, json!({"results":[media]}))
    }).unwrap();
    assert_eq!(&results[0], item);
    let detail = server.drive(api.requests_while(&|| true).get_request_detail(item), |_, path, _| {
        assert_eq!(path, "/requests/detail/movie/42");
        (200, media.clone())
    }).unwrap();
    assert_eq!(&detail, item);
}

#[test]
fn discovery_detail_omits_relationships_when_every_recommendation_is_filtered() {
    let (api, mut server) = fixture();
    let item = json!({"title":"Sample", "mediaType":"movie", "tmdbId":42});
    for valid in [false,true] {
        let detail = server.drive(api.requests_while(&|| true).get_request_detail(&item), |method, path, _| {
            assert_eq!((method,path),("GET","/requests/detail/movie/42"));
            let mut rows = vec![
                json!({"title":"Sample","media_type":"movie","tmdb_id":42}),
                json!({"title":"Unknown type","media_type":"other","tmdb_id":43}),
                json!({"title":"No identity","media_type":"series","tmdb_id":0})
            ];
            if valid { rows.push(json!({"title":"Another","media_type":"series","tmdb_id":42})); }
            (200,json!({"title":"Sample","media_type":"movie","tmdb_id":42,"recommendations":rows}))
        }).unwrap();
        if valid {
            let related = detail["related"].as_array().unwrap();
            assert_eq!(related.len(),1);
            assert_eq!(related[0]["title"],"Another");
            assert_eq!(related[0]["mediaType"],"series");
        } else {
            assert!(detail.get("related").is_none());
        }
    }
}

#[test]
fn home_layout_library_is_a_card_hint_and_small_art_is_optional() {
    let (api, mut server) = fixture();
    let rows = server.drive(api.get_home_rails(), |_, path, _| match path {
        "/images/capabilities" => (200, json!({"state":"available",
            "slot_width_params":{"poster":null, "backdrop":"backdrop_width"}})),
        "/home/layout" => (200, json!({"sections":[
            {"id":"new","section_type":"latest","featured":true,"library_id":73}
        ]})),
        "/home/sections/new/items?backdrop_width=1280" =>
            (200, json!({"items":[{"content_id":"m","backdrop_url":"large"}]})),
        "/home/sections/new/items?backdrop_width=368" => (500, json!({})),
        _ => panic!("unexpected route"),
    }).unwrap();
    assert_eq!(rows[0].get("libraryId"), Some(&Value::Null));
    assert_eq!(rows[0]["cardLibraryId"], "73");
    assert_eq!(rows[0]["items"][0]["LibraryId"], "73");
    assert_eq!(rows[0]["items"][0]["CardBackdropUrl"], "large");
    let page = server.drive(api.get_library_items_page(None, &json!({"scope":{"source":"user_collection","collectionId":"c/1"},"sort":"collection"})), |_, path, _| {
        assert_eq!(path, "/catalog?source=user_collection&collection_id=c%2F1&limit=100&skip_total=true");
        (200, json!({"items":[{"content_id":"m"}]}))
    }).unwrap();
    assert!(page["items"][0].get("LibraryId").is_none());
}

#[test]
fn failed_library_layout_does_not_wait_for_an_unrelated_read() {
    let (api, mut server) = fixture();
    let libraries = [json!({"id":4}), json!({"id":7})];
    let mut reading = pin!(api.get_libraries_rails(&libraries));
    let mut cx = Context::from_waker(Waker::noop());
    assert!(reading.as_mut().poll(&mut cx).is_pending());
    server.tasks.drain();
    let mut seen = 0;
    while let Some((id, work)) = server.io.take() {
        let Work::Fetch { url, .. } = work else { panic!("expected HTTP") };
        seen += 1;
        if url.ends_with("/library/7/layout") {
            server.io.deliver(id, Reply::Http(Some(Rc::new(Answer {
                status: 403, heads: vec![], body: vec![],
            }))));
        }
    }
    assert_eq!(seen, 3);
    let Poll::Ready(Err(error)) = reading.as_mut().poll(&mut cx) else {
        panic!("one refused layout must fail the whole library read");
    };
    assert_eq!(error.status(), Some(403));
}

// Exercise the client distinction between an empty wire body and JSON null.
fn write_reply<T>(io: &Transport, job: impl Future<Output = T>, status: u16, bytes: &[u8]) -> T {
    let mut job = pin!(job);
    let mut cx = Context::from_waker(Waker::noop());
    assert!(job.as_mut().poll(&mut cx).is_pending());
    let (id, Work::Fetch { .. }) = io.take().unwrap() else { panic!("expected HTTP") };
    let heads = vec![("content-type".into(), "application/json".into())];
    let answer = Answer { status, heads, body: bytes.to_vec() };
    io.deliver(id, Reply::Http(Some(Rc::new(answer))));
    let Poll::Ready(value) = job.as_mut().poll(&mut cx) else { panic!("write still pending") };
    value
}

#[test]
fn empty_request_writes_require_a_record_only_for_creation_and_cancellation() {
    let (api, server) = fixture();
    let item = json!({"mediaType":"movie","tmdbId":8,"title":"Eight"});
    for (status, body) in [(204, ""), (200, ""), (200, "null")] {
        let bytes = body.as_bytes();
        let create = write_reply(&server.io, api.requests_while(&|| true).create_media_request(&item), status, bytes);
        let cancel = write_reply(&server.io, api.requests_while(&|| true).cancel_media_request("r"), status, bytes);
        assert_eq!(create, Err(Error::invalid()), "create {status} {body:?}");
        assert_eq!(cancel, Err(Error::invalid()), "cancel {status} {body:?}");
        for on in [true, false] {
            assert_eq!(write_reply(&server.io, api.requests_while(&|| true).set_request_follow(&item, on), status, bytes), Ok(()));
        }
        assert_eq!(write_reply(&server.io, api.requests_while(&|| true).remove_failed_request("r"), status, bytes), Ok("removed"));
    }
}

#[test]
fn wide_card_provenance_follows_the_selected_image_independently_of_the_hero() {
    let mut raw = json!({"type":"episode","content_id":"e","series_backdrop_url":"series",
                         "still_url":"frame","still_is_episode_still":true});
    let card = catalog_card(&raw);
    assert_eq!(card["BackdropUrl"], "series");
    assert_eq!(card["BackdropIsEpisodeStill"], false);
    assert_eq!(card["CardBackdropUrl"], "frame");
    assert_eq!(card["CardBackdropIsEpisodeStill"], true);

    raw["backdrop_url"] = json!("illustration");
    raw["backdrop_is_episode_still"] = json!(false);
    let safe = catalog_card(&raw);
    assert_eq!(safe["CardBackdropUrl"], "illustration");
    assert_eq!(safe["CardBackdropIsEpisodeStill"], false);
    raw["backdrop_url"] = json!("unknown");
    raw["backdrop_is_episode_still"] = Value::Null;
    let unknown = catalog_card(&raw);
    let merged = crate::runtime::catalog::episodes::with_title_read(&safe, &unknown);
    assert_eq!(merged["CardBackdropUrl"], "unknown");
    assert_ne!(merged["CardBackdropIsEpisodeStill"], false);
}

#[test]
fn preview_replaces_url_and_provenance_together_by_content_id() {
    let (api, mut server) = fixture();
    let rails = server.drive(api.get_home_rails(), |_, path, _| match path {
        "/images/capabilities" => (200, widths()),
        "/home/layout" => (200, json!({"sections":[{"id":"cw","section_type":"continue_watching"}]})),
        p if p.ends_with("?backdrop_width=368") => (200, json!({"items":[
            {"content_id":"c","backdrop_url":"unknown"},
            {"content_id":"b","series_backdrop_url":"series","still_url":"frame","still_is_episode_still":true},
            {"content_id":"a","still_url":"small","still_is_episode_still":true}
        ]})),
        p if p.starts_with("/home/sections/cw/items?") => (200, json!({"items":[
            {"type":"episode","content_id":"a","backdrop_url":"large","backdrop_is_episode_still":false},
            {"type":"episode","content_id":"b","still_url":"old","still_is_episode_still":true},
            {"type":"episode","content_id":"c","backdrop_url":"safe","backdrop_is_episode_still":false},
            {"type":"episode","content_id":"d","still_url":"unchanged","still_is_episode_still":true}
        ]})),
        _ => panic!("unexpected route"),
    }).unwrap();
    let items = &rails[0]["items"];
    assert_eq!(items[0]["CardBackdropUrl"], "small");
    assert_eq!(items[0]["CardBackdropIsEpisodeStill"], true);
    assert_eq!(items[0]["BackdropIsEpisodeStill"], false);
    assert_eq!(items[1]["CardBackdropUrl"], "series");
    assert_eq!(items[1]["CardBackdropIsEpisodeStill"], false);
    assert_eq!(items[1]["BackdropIsEpisodeStill"], true);
    assert_eq!(items[2]["CardBackdropUrl"], "unknown");
    assert_ne!(items[2]["CardBackdropIsEpisodeStill"], false);
    assert_eq!(items[3]["CardBackdropUrl"], "unchanged");
    assert_eq!(items[3]["CardBackdropIsEpisodeStill"], true);
}

#[test]
fn featured_preview_clearance_comes_only_from_the_matching_small_reply() {
    use crate::runtime::titles::cards::Cards;
    for (large, small, allow_preview) in [(false, Some(true), false), (false, None, false), (true, Some(false), true)] {
        let (api, mut server) = fixture();
        let rails = server.drive(api.get_home_rails(), |_, path, _| {
            let data = match path {
                "/images/capabilities" => widths(),
                "/home/layout" => json!({"sections":[{"id":"one","featured":true}]}),
                "/home/sections/one/items?backdrop_width=368" => {
                    let mut row = json!({"id":"e","type":"episode","backdrop_url":"/wide"});
                    if let Some(flag) = small { row["backdrop_is_episode_still"] = flag.into() }
                    json!({"items":[row]})
                }
                p if p.starts_with("/home/sections/one/items?") => json!({"items":[
                    {"id":"e","type":"episode","backdrop_url":"/large","backdrop_is_episode_still":large}
                ]}),
                _ => panic!("unexpected Home request"),
            };
            (200, data)
        }).unwrap();
        let item = &rails[0]["items"][0];
        let mut cards = Cards::new(&api.client, &api.who);
        let visible = cards.for_display(item);
        assert_eq!(item["CardBackdropUrl"], "/wide");
        assert_eq!(visible.get("CardBackdropUrl").and_then(Value::as_str), allow_preview.then_some("/wide"));
        let shown = cards.row(&rails[0], true).unwrap();
        let card = &shown["cards"][0];
        let expected = if allow_preview { "/wide" } else { "/large" };
        assert_eq!(card["image"], format!("https://example.invalid/Mount{expected}"));
        assert_eq!(card["hero"]["backdrop"], if large { "" } else { "https://example.invalid/Mount/large" });
    }
}

#[test]
fn remote_portrait_does_not_promote_a_still_when_series_art_disappears() {
    let mut episode = json!({"content_id":"ep","type":"episode","series_id":"show",
        "still_url":"/wide","poster_url":"/wide","poster_is_episode_still":true,
        "series_poster_url":"/series","season_poster_url":"/season"});
    for (field,expected) in [("series_poster_url","/series"),("season_poster_url","/season")] {
        assert_eq!(catalog_card(&episode)["EpisodePosterUrl"],expected);
        episode[field] = Value::Null;
    }
    assert!(catalog_card(&episode)["EpisodePosterUrl"].is_null());
}

#[test]
fn catalog_lists_follow_cursors_without_recounting_or_loading_per_episode_state() {
    let (api, mut server) = fixture();
    let mut lookups = 0;
    for cursor in [None, Some("c /+🌊")] {
        let options=json!({"type":"Episode","cursor":cursor});
        let page=server.drive(api.get_library_items_page(Some(4), &options), |method,path,body| {
            if path=="/images/capabilities" { return (200,widths()) }
            assert_eq!(method,"GET");
            assert!(body.is_none());
            assert!(path.starts_with("/catalog?source=query&library_id=4&type=episode&limit=100"),"{path}");
            assert_eq!(path.matches("skip_total=true").count(),1,"{path}");
            assert_eq!(path.contains("cursor=c+%2F%2B%F0%9F%8C%8A"),cursor.is_some());
            lookups+=1;
            let data=if cursor.is_none() {
                json!({"items":[{"content_id":"a","type":"episode","user_state":{"is_favorite":true,"in_watchlist":false}},
                    {"content_id":"b","type":"episode","user_state":{"is_favorite":false,"in_watchlist":true}}],
                    "page":{"has_more":true,"next_cursor":"c /+🌊"},"total":0,"total_exact":false})
            } else {
                json!({"items":[{"content_id":"c","type":"episode"}],"page":{"has_more":false},"total":9999,"total_exact":false})
            };
            (200,data)
        }).unwrap();
        if cursor.is_none() {
            assert_eq!(page["nextCursor"],"c /+🌊");
            let a=&page["items"][0]["UserData"];
            let b=&page["items"][1]["UserData"];
            assert_eq!(a["IsFavorite"],true);
            assert_eq!(a["InWatchlist"],false);
            assert_eq!(b["IsFavorite"],false);
            assert_eq!(b["InWatchlist"],true);
        } else {
            assert!(page["nextCursor"].is_null());
            assert!(page["items"][0]["UserData"]["IsFavorite"].is_null());
            assert!(page["items"][0]["UserData"]["InWatchlist"].is_null());
        }
    }
    assert_eq!(lookups,2);
}
