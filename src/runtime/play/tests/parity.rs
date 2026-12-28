use super::*;
use crate::runtime::client::fixture::as_loan;

#[test]
fn app_caption_extras_honor_all_ranges_without_erasing_device_matching() {
    let (mut f, play, host, who) = setup();
    let profile = who.fields()["profileId"].as_str().unwrap().to_owned();
    local::set_subtitle_matches_device(&mut f.saved.store.borrow_mut(), Some(&profile), true);
    let levels = json!({"sdr":90,"hdr":70,"dolbyVision":60});
    play.start_ready(who, movie(), json!(0), json!({}), watch());
    for (id, work) in queued(&mut f) {
        let Work::Fetch { url, .. } = work else { panic!("expected an app setting") };
        let key = url.split_once("keys=").unwrap().1;
        let value = match key {
            "playback.subtitle_appearance" => json!({"fontSize":"small"}),
            "playback.subtitle_brightness" => levels.clone(),
            _ => Value::Null,
        };
        f.answer(id, 200, json!({"items":[{"key":key,"value":value}]}));
    }
    let sent = host.all("extras");
    assert!(sent.iter().any(|e| e["extras"]["look"]["fontSize"] == "small"));
    assert!(sent.iter().any(|e| e["extras"]["bright"] == levels));
    assert_eq!(sent.last().unwrap()["extras"], json!({"all":true}));
    let store = f.saved.store.borrow();
    assert!(local::subtitle_matches_device(&store, Some(&profile), true));
    assert!(!local::subtitle_matches_device(&store, Some(&profile), false));
}

#[test]
fn loading_wash_only_uses_the_cleared_series_backdrop() {
    let (_f, play, host, who) = setup();
    for still in [true, false] {
        let mut item = episode();
        item["BackdropIsEpisodeStill"] = still.into();
        item["BackdropThumbhash"] = if still { "episode" } else { "series" }.into();
        play.start(who.clone(), item, json!(0), json!({}));
        let open = host.last("open");
        assert_eq!(open.get("wash").and_then(Value::as_str), (!still).then_some("series"));
    }
    assert_eq!(host.all("open").len(), 2);
}

#[test]
fn returning_a_loan_withdraws_its_phone_description_and_poster() {
    let (mut f, play, host, _) = setup();
    let guest = f.client.loan(as_loan(viewer()), Rc::new(|| {})).unwrap();
    play.start_ready(guest.clone(), episode(), json!(0), json!({}), watch());
    queued(&mut f);
    let pending = play.snapshot().unwrap();
    assert!(pending.get("overview").is_none() && pending.get("posterUrl").is_none());
    f.tasks.drain();
    let (id, command) = f.operation("catalogItem");
    assert_eq!(command["library"], "library");
    assert_eq!(command["id"], "s");
    f.reply(id, json!({"ok":{"type":"series","content_id":"s","overview":"Series",
        "poster_url":"https://art.test/series"}}));
    let live = play.snapshot().unwrap();
    assert_eq!(live["posterUrl"], "https://art.test/series");
    assert_eq!(live["overview"], "Series");
    play.ui.cards(&guest).unwrap().borrow_mut().protect_episodes(true, false);
    assert_eq!(play.snapshot().unwrap()["overview"], "Ending");
    let calls = host.all("snapshot").len();
    guest.end_loan();
    assert!(play.snapshot().is_none());
    assert_eq!(host.all("snapshot").len(), calls);
}

#[test]
fn a_movie_refresh_keeps_the_plot_and_never_duplicates_a_pending_or_failed_read() {
    for fail in [true, false] {
        let (mut f, play, _, who) = setup();
        let mut item = movie();
        item["Overview"] = "Plot".into();
        let old = format!("https://art.test/old?exp={}", play.ui.now() / 1000 + 300);
        item["PosterUrl"] = old.clone().into();
        play.start_ready(who, item, json!(0), json!({}), watch());
        queued(&mut f);
        for _ in 0..2 {
            assert_eq!(play.snapshot().unwrap()["posterUrl"], old);
        }
        f.tasks.drain();
        let (id, command) = f.operation("catalogItem");
        assert_eq!(command["id"], "m");
        assert!(f.io.take().is_none());
        let fresh = "https://art.test/new";
        if fail { f.reply(id, json!({"error":{"network":true}})); }
        else { f.reply(id, json!({"ok":{"content_id":"m","type":"movie","poster_url":fresh,"overview":"Other"}})); }
        let shown = play.snapshot().unwrap();
        assert_eq!(shown["posterUrl"], if fail { old.as_str() } else { fresh });
        assert_eq!(shown["overview"], "Plot");
        assert!(queued(&mut f).is_empty());
    }
}

fn ask_cast(f: &mut Fixture, play: &Rc<Play>, n: u64) -> u64 {
    play.event(&json!({"is":"cast","order":"info","n":n}));
    f.tasks.drain();
    let (id, _) = f.operation("photoWidths");
    f.reply(id, json!({"ok":true}));
    let (read, command) = f.operation("titleDetails");
    assert_eq!(command["photo"], "player");
    assert_eq!(command["library"], "library");
    assert_eq!(command["id"], "e");
    read
}

#[test]
fn each_account_and_loan_reads_its_own_portraits_on_demand() {
    let (mut f, play, host, local) = setup();
    let guest = f.client.loan(as_loan(viewer()), Rc::new(|| {})).unwrap();
    for (n, name) in [(1, "local"), (2, "guest"), (3, "other")] {
        let who = match name {
            "local" => local.clone(),
            "guest" => guest.clone(),
            _ => {
                guest.end_loan();
                let mut other = viewer();
                other["userId"] = name.into();
                f.replace(other);
                play.ui.session().unwrap()
            }
        };
        play.start_ready(who, episode(), json!(0), json!({}), watch());
        let start = queued(&mut f);
        assert!(start.iter().all(|(_, work)| !matches!(work, Work::Silo { command, .. }
            if matches!(text(&command["op"]), "titleDetails" | "photoWidths"))));
        let id = ask_cast(&mut f, &play, n);
        assert_eq!(host.all("cast").len(), n as usize - 1);
        let photo = format!("https://art.test/portrait?sig={name}");
        f.reply(id, json!({"ok":{"item":{"type":"episode","content_id":"e","logo_url":"https://art.test/logo"},
            "extras":{"cast":[{"name":"Cast","photoUrl":photo}]}}}));
        let shown = host.last("cast");
        assert_eq!(shown["n"], n);
        assert_eq!(shown["people"][0]["photo"], photo);
        assert!(f.io.take().is_none());
    }
}

#[test]
fn a_retry_can_publish_empty_cast_but_a_departed_viewer_cannot_start_fallback() {
    let (mut f, play, host, who) = setup();
    let mut item = episode();
    item.as_object_mut().unwrap().remove("SeriesId");
    play.start_ready(who.clone(), item, json!(0), json!({}), watch());
    queued(&mut f);
    let first = ask_cast(&mut f, &play, 1);
    f.reply(first, json!({"error":{"network":true}}));
    assert!(host.all("cast").is_empty());
    play.event(&json!({"is":"cast","n":1,"order":"retry"}));
    f.tasks.drain();
    let (second, _) = f.operation("titleDetails");
    f.reply(second, json!({"ok":{"item":{"type":"episode","content_id":"e"},"extras":{"cast":[]}}}));
    let result = host.last("cast");
    assert_eq!(result["order"], "retry");
    assert_eq!(result["people"], json!([]));
    play.start_ready(who, episode(), json!(0), json!({}), watch());
    queued(&mut f);
    play.event(&json!({"is":"cast","n":2,"order":"late"}));
    f.tasks.drain();
    let (last, _) = f.operation("titleDetails");
    play.ui.forget();
    f.reply(last, json!({"ok":{"item":{"type":"episode","content_id":"e"},"extras":{"cast":[]}}}));
    assert!(f.io.take().is_none(), "late reply must not read the series");
    assert_eq!(host.all("cast").len(), 1);
}

#[test]
fn film_start_and_exit_use_the_same_resolved_watch_through_the_host() {
    for (position, restart, expected, how, after) in [
        (70, false, 70, "ended", 0), (0, false, 0, "back", 65),
        (30, false, 0, "back", 46), (85, true, 0, "back", 53),
    ] {
        let (mut f, play, host, who) = setup();
        let mut card = movie();
        card["RunTimeTicks"] = json!(1_200_000_000);
        card["UserData"] = json!({"PlaybackPositionTicks":450_000_000});
        play.ui.cards(&who).unwrap().borrow_mut().card(&card, false, false).unwrap();
        play.ui.begin_page("film", "m");
        host.details.on_show("film");
        host.details.show("film", "m");
        let read = operation(&queued(&mut f), "watch");
        host.details.action("play", &[json!("m"), json!(restart)]);
        assert!(queued(&mut f).is_empty());
        let mut original = watch();
        original["user_data"]["position_seconds"] = position.into();
        f.reply(read, json!({"ok":original}));
        while let Some(effect) = play.ui.take() {
            match effect {
                Effect::PlayReady(owner, item, at, choices, data) =>
                    play.start_ready(owner, item, at, choices, data),
                Effect::Failed(..) | Effect::Play(..) => panic!("missing resolved Watch"),
                _ => {}
            }
        }
        queued(&mut f);
        assert_eq!(host.all("open").len(), 1);
        assert_eq!(host.last("open")["start"].as_f64(), Some(expected as f64));
        let sent = host.last("watch");
        assert_eq!(sent["watch"]["versions"], original["versions"]);
        assert_eq!(sent["watch"]["user_data"]["position_seconds"], position);
        play.event(&json!({"is":"over","n":1,"how":how,"at":after}));
        assert_eq!(host.last("left")["watched"], how == "ended");
        let film = host.details.film("m").unwrap();
        assert_eq!(film.watch.unwrap()["user_data"]["position_seconds"].as_f64(), Some(after as f64));
        assert_eq!(film.detail["UserData"]["Played"], how == "ended");
        assert_eq!(film.detail["UserData"]["PlaybackPositionTicks"], after * 10_000_000);
    }
}

#[test]
fn the_film_opening_carries_only_the_active_viewers_video_choices() {
    let (f, play, host, who) = setup();
    play.ui.accept_video_settings(&who, &json!({
        "player.hdr_enabled":true, "player.dolby_vision_enabled":false
    }));
    play.start_ready(who, movie(), json!(0), json!({}), watch());
    assert_eq!(host.last("open")["video"], json!({"hdr":true,"dolbyVision":false}));
    let guest = f.client.loan(as_loan(viewer()), Rc::new(|| {})).unwrap();
    play.start_ready(guest, episode(), json!(0), json!({}), watch());
    let open = host.last("open");
    assert_eq!(open["temporary"], true);
    assert_eq!(open["video"], json!({"hdr":true,"dolbyVision":true}));
}

#[test]
fn the_borrowed_film_uses_its_own_quality_ceiling() {
    let (mut f, play, host, who) = setup();
    play.ui.load_resolution(&who);
    f.tasks.drain();
    let (request, _) = f.fetch();
    f.answer(request, 200, json!({"items":[{"key":"playback.preferred_quality","value":"480p"}]}));
    play.start_ready(who, movie(), json!(0), json!({}), watch());
    assert_eq!(host.last("open")["cap"], 480);

    let guest = f.client.loan(as_loan(viewer()), Rc::new(|| {})).unwrap();
    play.start_ready(guest, episode(), json!(0), json!({}), watch());
    let open = host.last("open");
    assert_eq!(open["temporary"], true);
    assert_eq!(open["cap"], 2160);
    assert_eq!(play.ui.resolution(), 480);
}
