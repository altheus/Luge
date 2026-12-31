//! Mark changes which settle after a return to Home.
use super::*;

// A global card and the same episode in a library-backed section. Open the
// scoped copy, hold the write and return before the Home refresh has landed.
fn home_copies(tv: &mut Tv, played: bool, at: i64) {
    tv.answer("/home/layout", json!({"sections":[
        {"id":"all","title":"Recent","section_type":"latest"},
        {"id":"local","title":"Library","section_type":"latest","library_id":5}
    ]}));
    for (id, name) in [("all", "Global"), ("local", "Scoped")] {
        let mut row = episode(name);
        row["items"][0]["user_data"] = json!({"played":played,"position_seconds":at,"duration_seconds":900});
        tv.answer(&format!("/home/sections/{id}/items"), row);
    }
}

fn pending_home_mark(tv: &mut Tv, watched: bool) -> (crate::runtime::details::Details, u64) {
    let ui = tv.app.ui.clone();
    let details = crate::runtime::details::Details::with_browse(ui.clone(),tv.app.clone());
    tv.show("rails", "home");
    tv.answer("/images/capabilities", json!({}));
    home_copies(tv, !watched, if watched { 0 } else { 64 });
    let home = tv.last("rails");
    let card = &home["rows"][1]["cards"][0];
    assert_eq!(card["open"], json!(["film","e"]));
    assert_eq!(card["watched"], !watched);
    tv.app.on_show("film");
    ui.begin_level("film", "e", 2, false);
    details.on_show("film");
    assert!(details.show("film", "e"));
    tv.f.tasks.drain();
    let (_, Work::Silo { command, .. }) = tv.work(|work| matches!(work,
        Work::Silo { command, .. } if command["op"] == "watch")) else { unreachable!() };
    assert_eq!(command["library"], "5");
    assert!(details.action("more", &[json!("e")]));
    let label = if watched { "Mark as Watched" } else { "Mark as Unwatched" };
    assert_eq!(tv.last("panel")["lines"][0]["label"], label);
    tv.choose(0);
    tv.pages("");
    let (ticket, Work::Silo { command, .. }) = tv.work(|work| matches!(work,
        Work::Silo { command, .. } if command["op"] == "setWatched")) else { unreachable!() };
    assert_eq!(command["id"], "e");
    assert_eq!(command["enabled"], watched);
    tv.app.on_show("rails");
    ui.begin_level("rails", "home", 1, true);
    details.on_show("rails");
    assert!(tv.app.show("rails", "home"));
    tv.f.tasks.drain();
    assert_eq!(tv.last("rails")["rows"][0]["cards"][0]["watched"], !watched);
    tv.drain();
    (details, ticket)
}

#[test]
fn late_home_mark_repaints_scoped_and_global_copies_without_reopening_home() {
    for watched in [false, true] {
        let mut tv = Tv::new();
        let (_details, ticket) = pending_home_mark(&mut tv, watched);
        let ui = tv.app.ui.clone();
        let who = ui.session().unwrap();
        let visit = ui.visit();
        tv.f.reply(ticket, json!({"ok":null}));
        let Some(Effect::Page(kind, id, frame)) = ui.take() else { panic!("expected a Home repaint") };
        assert_eq!((kind.as_str(), id.as_str()), ("rails", "home"));
        assert!(crate::view::Message::read(&kind, id, &frame.to_string()).is_ok());
        assert_eq!(ui.visit(), visit);
        assert!(ui.take().is_none());
        assert!(tv.f.io.take().is_none());
        let rows = tv.app.recent_home_rails(&who);
        let cards = ui.cards(&who).unwrap();
        for (n, library, name) in [(0, None, "Global"), (1, Some("5"), "Scoped")] {
            let card = &frame["rows"][n]["cards"][0];
            assert_eq!(card["title"], name);
            assert_eq!(card["watched"], watched);
            assert_eq!(card["hero"]["overview"], if watched { "Story" } else { "" });
            if !watched { assert_eq!(card["image"], ""); }
            let item = &rows[n]["items"][0];
            assert_eq!(item["LibraryId"].as_str(), library);
            assert_eq!(item["UserData"]["PlaybackPositionTicks"], 0);
            assert_eq!(cards.borrow().item("e", library).unwrap(), Some(item));
        }
    }
}

#[test]
fn late_home_mark_never_replaces_a_new_snapshot_even_at_the_same_position() {
    for at in [64, 112] {
        let mut tv = Tv::new();
        let (_details, ticket) = pending_home_mark(&mut tv, false);
        home_copies(&mut tv, true, at);
        tv.last("rails");
        let who = tv.app.ui.session().unwrap();
        let before = tv.app.recent_home_rails(&who);
        tv.f.reply(ticket, json!({"ok":null}));
        assert!(tv.app.ui.take().is_none());
        assert_eq!(tv.app.recent_home_rails(&who), before);
    }
}

#[test]
fn late_home_mark_cannot_undo_a_newer_edit_or_cross_viewers() {
    for switch in [false, true] {
        let mut tv = Tv::new();
        let (details, ticket) = pending_home_mark(&mut tv, false);
        if switch {
            let _old_layout = tv.fetch("/home/layout");
            tv.switch();
            details.forget();
            show_rewatch(&mut tv, 64, true);
        } else {
            // Unmark, then mark again before the older response arrives.
            let write = tv.request_unwatch("e");
            tv.f.reply(write, json!({"ok":null}));
            tv.redraw_after_unwatch();
            tv.last("rails");
            tv.act("titleMenu", &[json!("e")]);
            tv.choose(0);
            tv.reply("setWatched", Value::Null);
            tv.redraw_after_unwatch();
            assert_eq!(tv.last("rails")["rows"][0]["cards"][0]["watched"], true);
        }
        let who = tv.app.ui.session().unwrap();
        let before = tv.app.recent_home_rails(&who);
        tv.f.reply(ticket, json!({"ok":null}));
        assert!(tv.app.ui.take().is_none());
        assert_eq!(tv.app.recent_home_rails(&who), before);
    }
}

#[test]
fn late_home_mark_respects_an_intervening_press_playback_exit_or_title_visit() {
    for step in ["press", "playback", "edit", "reopen"] {
        let mut tv = Tv::new();
        let (details, ticket) = pending_home_mark(&mut tv, false);
        let ui = tv.app.ui.clone();
        let who = ui.session().unwrap();
        match step {
            "press" => { tv.request_unwatch("e"); }
            "playback" => tv.app.outdate_home_rails(&who),
            "edit" => tv.app.with_home_cache(&who, |cache| {
                cache.update(who.fields(), |rows| rows.to_vec());
            }).unwrap(),
            _ => {
                tv.app.on_show("film");
                ui.begin_level("film", "e", 2, false);
                details.on_show("film");
                assert!(details.show("film", "e"));
                tv.drain();
                tv.pages("");
            }
        }
        let before = tv.app.cached_home_rails(&who);
        tv.f.reply(ticket, json!({"ok":null}));
        assert!(ui.take().is_none());
        assert_eq!(tv.app.cached_home_rails(&who), before);
    }
}

#[test]
fn late_home_mark_while_away_only_changes_the_next_cached_paint_on_success() {
    for success in [true, false] {
        let mut tv = Tv::new();
        let (details, ticket) = pending_home_mark(&mut tv, false);
        tv.show("grid", "history");
        details.on_show("grid");
        tv.pages("");
        tv.drain();
        let reply = if success { json!({"ok":null}) } else { json!({"error":{"status":403}}) };
        tv.f.reply(ticket, reply);
        assert!(tv.app.ui.take().is_none());
        assert!(tv.f.io.take().is_none());
        tv.show("rails", "home");
        assert_eq!(tv.last("rails")["rows"][0]["cards"][0]["watched"], !success);
    }
}

#[test]
fn late_home_mark_from_a_library_menu_reaches_the_global_copy_after_back() {
    let mut tv = Tv::new();
    show_rewatch(&mut tv, 64, true);
    let who = tv.app.ui.session().unwrap();
    let cards = tv.app.ui.cards(&who).unwrap();
    let mut local = cards.borrow().item("e", None).unwrap().unwrap().clone();
    local["LibraryId"] = "5".into();
    local["Name"] = "Library episode".into();
    tv.app.ui.begin_level("grid", "browse:series:5", 2, false);
    cards.borrow_mut().card(&local, false, false).unwrap();
    let ticket = tv.request_unwatch("e");
    tv.show("rails", "home");
    assert_eq!(tv.last("rails")["rows"][0]["cards"][0]["watched"], true);
    tv.f.reply(ticket, json!({"ok":null}));
    let frame = tv.last("rails");
    let tile = &frame["rows"][0]["cards"][0];
    assert_eq!(tile["title"], "Rewatch");
    assert_eq!(tile["watched"], false);
    assert_eq!(tile["hero"]["overview"], "");
    assert_eq!(cards.borrow().item("e", Some("5")).unwrap(), Some(&local));
}

#[test]
fn late_home_mark_cannot_repaint_after_the_same_profile_becomes_restricted() {
    let mut tv = Tv::new();
    let (_details, ticket) = pending_home_mark(&mut tv, true);
    let who = tv.app.ui.session().unwrap();
    let mut restricted = viewer();
    restricted["profileIsChild"] = true.into();
    tv.f.replace(restricted);
    assert!(tv.f.client.check(&who).is_err());
    tv.f.reply(ticket, json!({"ok":null}));
    assert!(tv.app.ui.take().is_none());
    let current = tv.app.ui.session().unwrap();
    assert!(tv.app.cached_home_rails(&current).is_none());
}

// An episode can be farther down a library section than its Home preview.
// Only the global copy of e is on Home, so Back really changes scope.
fn late_global_unwatch(tv: &mut Tv, from_title: bool) -> (crate::runtime::details::Details, u64, u64) {
    let ui = tv.app.ui.clone();
    let details = crate::runtime::details::Details::with_browse(ui.clone(),tv.app.clone());
    tv.show("rails", "home");
    tv.answer("/images/capabilities", json!({}));
    tv.answer("/home/layout", json!({"sections":[
        {"id":"recent","title":"Recent","section_type":"latest"},
        {"id":"west","title":"West","section_type":"latest","library_id":5}
    ]}));
    let mut row = episode("Global");
    row["items"][0]["user_data"] = json!({"played":true,"position_seconds":64,"duration_seconds":900});
    tv.answer("/home/sections/recent/items", row.clone());
    let mut preview = episode("Preview");
    preview["items"][0]["content_id"] = "other".into();
    tv.answer("/home/sections/west/items", preview);
    let home = tv.last("rails");
    let grid = text(&home["rows"][1]["explore"][1]);
    assert_eq!(grid, "section::west:5:West");
    tv.app.on_show("grid");
    ui.begin_level("grid", grid, 2, false);
    details.on_show("grid");
    assert!(tv.app.show("grid", grid));
    row["items"][0]["title"] = "Library".into();
    tv.answer("/catalog?source=section", row);
    assert_eq!(tv.last("grid")["cards"][0]["open"], json!(["film","e"]));
    let cards = ui.cards(&ui.session().unwrap()).unwrap();
    assert_eq!(cards.borrow().latest("e").unwrap().unwrap()["LibraryId"], "5");
    let write = if from_title {
        tv.app.on_show("film");
        ui.begin_level("film", "e", 3, false);
        details.on_show("film");
        assert!(details.show("film", "e"));
        tv.reply("photoWidths", json!(false));
        tv.native("titleDetails");
        tv.native("watch");
        assert!(details.action("more", &[json!("e")]));
        assert_eq!(tv.last("panel")["lines"][0]["label"], "Mark as Unwatched");
        tv.choose(0);
        let write = tv.native("setWatched");
        tv.app.on_show("grid");
        ui.begin_level("grid", grid, 2, true);
        details.on_show("grid");
        assert!(tv.app.show("grid", grid));
        tv.drain();
        write
    } else {
        tv.request_unwatch("e")
    };
    tv.app.on_show("rails");
    ui.begin_level("rails", "home", 1, true);
    details.on_show("rails");
    assert!(tv.app.show("rails", "home"));
    tv.answer("/home/layout", json!({"sections":[{"id":"recent","title":"Recent","section_type":"latest"}]}));
    let refresh = tv.fetch("/home/sections/recent/items");
    let home = tv.last("rails");
    assert_eq!(home["rows"][0]["cards"][0]["open"], json!(["film","e"]));
    let global = cards.borrow().latest("e").unwrap().unwrap().clone();
    assert!(global.get("LibraryId").is_none());
    assert_eq!(global["UserData"]["PlaybackPositionTicks"], 640000000);
    tv.f.reply(write, json!({"ok":null}));
    tv.pages("");
    (details, refresh, ui.visit())
}

// Hold titleDetails. The resolved Play command, not a Resume label, tells
// us which position the selector chose when Watch omitted its zero.
fn global_play(tv: &mut Tv, details: &crate::runtime::details::Details, position: Option<i64>) -> f64 {
    let ui = tv.app.ui.clone();
    tv.app.on_show("film");
    ui.begin_level("film", "e", 2, false);
    details.on_show("film");
    assert!(details.show("film", "e"));
    tv.drain();
    if tv.queue.iter().any(|(_, work)| matches!(work,
        Work::Silo { command, .. } if command["op"] == "photoWidths")) {
        tv.reply("photoWidths", json!(false));
    }
    tv.native("titleDetails");
    let (read, Work::Silo { command, .. }) = tv.work(|work| matches!(work,
        Work::Silo { command, .. } if command["op"] == "watch")) else { unreachable!() };
    assert_eq!(command["id"], "e");
    assert!(command.get("library").is_none());
    assert!(details.action("play", &[json!("e"), json!(false)]));
    tv.drain();
    while let Some(effect) = ui.take() {
        assert!(!matches!(effect, Effect::Play(..) | Effect::PlayReady(..)));
    }
    let mut watch = json!({"content_id":"e","user_data":{},"versions":[{"file_id":8,"duration_seconds":900}]});
    if let Some(at) = position { watch["user_data"]["position_seconds"] = at.into(); }
    tv.f.reply(read, json!({"ok":watch}));
    let mut start = None;
    while let Some(effect) = ui.take() {
        match effect {
            Effect::PlayReady(_, item, at, _, resolved) => {
                assert!(item.get("LibraryId").is_none());
                assert_eq!(item["Id"], "e");
                assert_eq!(resolved["user_data"]["position_seconds"].as_i64(), position);
                assert!(start.replace(at.as_f64().unwrap()).is_none());
            }
            Effect::Play(..) => panic!("missing resolved Watch"),
            _ => {}
        }
    }
    start.expect("expected exactly one resolved Play")
}

#[test]
fn late_home_mark_play_global_after_library_menu_without_watch_position() {
    let mut tv = Tv::new();
    let (details, _, _) = late_global_unwatch(&mut tv, false);
    assert_eq!(global_play(&mut tv, &details, None), 0.0);
}

#[test]
fn late_home_mark_play_global_after_library_title_without_watch_position() {
    let mut tv = Tv::new();
    let (details, _, _) = late_global_unwatch(&mut tv, true);
    assert_eq!(global_play(&mut tv, &details, None), 0.0);
}

#[test]
fn late_home_mark_play_respects_a_subsequent_explicit_watch_position() {
    let mut tv = Tv::new();
    let (details, _, _) = late_global_unwatch(&mut tv, true);
    assert_eq!(global_play(&mut tv, &details, Some(93)), 93.0);
}

fn finish_earlier_home_read(tv: &mut Tv, refresh: u64, at: i64, newer: bool) -> Value {
    let mut row = episode("New metadata");
    row["items"][0]["user_data"] = json!({"played":true,"position_seconds":at,"duration_seconds":900});
    if newer { row["items"][0]["progress_updated_at"] = "2026-02-11T00:01:00Z".into(); }
    row["items"].as_array_mut().unwrap().push(json!({"content_id":"added","type":"movie","title":"New arrival"}));
    tv.f.answer(refresh, 200, row);
    let home = tv.last("rails");
    assert_eq!(home["rows"][0]["cards"][1]["title"], "New arrival");
    let card = &home["rows"][0]["cards"][0];
    assert_eq!(card["title"], "New metadata");
    card.clone()
}

#[test]
fn late_home_mark_play_earlier_home_reply_cannot_restore_the_cleared_position() {
    let mut tv = Tv::new();
    let (details, refresh, visit) = late_global_unwatch(&mut tv, true);
    let card = finish_earlier_home_read(&mut tv, refresh, 64, false);
    assert_eq!(tv.app.ui.visit(), visit);
    assert_eq!(global_play(&mut tv, &details, None), 0.0);
    assert_eq!(card["watched"], false);
    assert_eq!(card["hero"]["overview"], "");
}

#[test]
fn late_home_mark_play_earlier_read_with_new_progress_is_authoritative() {
    for (at, newer) in [(93, false), (64, true)] {
        let mut tv = Tv::new();
        let (details, refresh, _) = late_global_unwatch(&mut tv, true);
        let card = finish_earlier_home_read(&mut tv, refresh, at, newer);
        assert_eq!(card["watched"], true);
        assert_eq!(global_play(&mut tv, &details, None), at as f64);
    }
}

// Reopening e immediately can reuse the corrected popped title. Visiting
// another film first evicts that record and makes Play rely on Home again.
#[test]
fn late_home_mark_play_global_title_after_visiting_another_film() {
    for confirmed in [false, true] {
        let mut tv = Tv::new();
        let ui = tv.app.ui.clone();
        let details = crate::runtime::details::Details::with_browse(ui.clone(),tv.app.clone());
        tv.show("rails", "home");
        tv.answer("/images/capabilities", json!({}));
        tv.answer("/home/layout", json!({"sections":[{"id":"recent","title":"Recent","section_type":"latest"}]}));
        let mut row = episode("Global");
        row["items"][0]["user_data"] = json!({"played":true,"position_seconds":64,"duration_seconds":900});
        row["items"].as_array_mut().unwrap().push(json!({"content_id":"other","type":"movie","title":"Other"}));
        tv.answer("/home/sections/recent/items", row);
        let mut home = tv.last("rails");
        let mut pending = None;
        for (index, id) in [(0, "e"), (1, "other")] {
            assert_eq!(home["rows"][0]["cards"][index]["open"], json!(["film",id]));
            tv.app.on_show("film");
            ui.begin_level("film", id, 2, false);
            details.on_show("film");
            assert!(details.show("film", id));
            if index == 0 { tv.reply("photoWidths", json!(false)); }
            tv.native("titleDetails");
            let (_, Work::Silo { command, .. }) = tv.work(|work| matches!(work,
                Work::Silo { command, .. } if command["op"] == "watch")) else { unreachable!() };
            assert_eq!(command["id"], id);
            assert!(command.get("library").is_none());
            if index == 0 {
                assert!(details.action("more", &[json!("e")]));
                assert_eq!(tv.last("panel")["lines"][0]["label"], "Mark as Unwatched");
                tv.choose(0);
                pending = Some(tv.native("setWatched"));
            } else {
                tv.pages("");
                let reply = if confirmed { json!({"ok":null}) } else { json!({"error":{"status":409}}) };
                tv.f.reply(pending.take().unwrap(), reply);
                assert!(ui.take().is_none());
                assert!(tv.f.io.take().is_none());
            }
            tv.app.on_show("rails");
            ui.begin_level("rails", "home", 1, true);
            details.on_show("rails");
            assert!(tv.app.show("rails", "home"));
            tv.fetch("/home/layout");
            home = tv.last("rails");
        }
        let start = global_play(&mut tv, &details, None);
        assert_eq!(start, if confirmed { 0.0 } else { 64.0 });
        let card = &home["rows"][0]["cards"][0];
        assert_eq!(card["watched"], !confirmed);
        assert_eq!(card["hero"]["overview"], if confirmed { "" } else { "Story" });
    }
}

#[test]
fn late_home_mark_play_library_card_menu_on_home_repaints_once_after_search() {
    let mut tv = Tv::new();
    let ui = tv.app.ui.clone();
    tv.show("rails", "home");
    tv.answer("/images/capabilities", json!({}));
    home_copies(&mut tv, true, 64);
    let who = ui.session().unwrap();
    let cards = ui.cards(&who).unwrap();
    assert_eq!(cards.borrow().latest("e").unwrap().unwrap()["LibraryId"], "5");
    let write = tv.request_unwatch("e");
    tv.show("grid", "search");
    tv.show("rails", "home");
    assert_eq!(tv.last("rails")["rows"][1]["cards"][0]["watched"], true);
    tv.drain();
    let visit = ui.visit();
    tv.f.reply(write, json!({"ok":null}));
    let Some(Effect::Page(kind, id, home)) = ui.take() else { panic!("expected Home repaint") };
    assert_eq!((kind.as_str(), id.as_str()), ("rails", "home"));
    assert_eq!(ui.visit(), visit);
    assert!(ui.take().is_none());
    assert!(tv.f.io.take().is_none());
    for row in list(&home["rows"]) {
        assert_eq!(row["cards"][0]["watched"], false);
        assert_eq!(row["cards"][0]["hero"]["overview"], "");
    }
    for library in [None, Some("5")] {
        assert_eq!(cards.borrow().item("e", library).unwrap().unwrap()["UserData"]["PlaybackPositionTicks"], 0);
    }
}

#[test]
fn late_home_mark_play_after_returning_to_the_same_global_rail() {
    for confirmed in [true, false] {
        let mut tv = Tv::new();
        let details = crate::runtime::details::Details::with_browse(tv.app.ui.clone(),tv.app.clone());
        show_rewatch(&mut tv, 64, true);
        let write = tv.request_unwatch("e");
        tv.show("grid", "search");
        tv.show("rails", "home");
        assert!(tv.last("rails")["rows"][0]["cards"][0]["watched"] == true);
        let reply = if confirmed { json!({"ok":null}) } else { json!({"error":{"status":409}}) };
        tv.f.reply(write, reply);
        tv.pages("");
        let start = global_play(&mut tv, &details, None);
        assert_eq!(start, if confirmed { 0.0 } else { 64.0 });
    }
}

fn visit_global_and_back(tv: &mut Tv, details: &crate::runtime::details::Details, seconds: i64) {
    let ui = tv.app.ui.clone();
    tv.app.on_show("film");
    ui.begin_level("film", "e", 2, false);
    details.on_show("film");
    assert!(details.show("film", "e"));
    tv.drain();
    if tv.queue.iter().any(|(_, work)| matches!(work,
        Work::Silo { command, .. } if command["op"] == "photoWidths")) {
        tv.reply("photoWidths", json!(false));
    }
    let mut item = episode("Earlier visit")["items"][0].take();
    item["user_data"] = json!({"played":true,"duration_seconds":900,"position_seconds":seconds});
    tv.reply("titleDetails", json!({"item":item}));
    tv.reply("watch", json!({"content_id":"e","user_data":{"position_seconds":seconds},
        "versions":[{"file_id":8,"duration_seconds":900}]}));
    let before = details.film("e").unwrap();
    assert_eq!(before.detail["UserData"]["PlaybackPositionTicks"], seconds * 10_000_000);
    tv.pages("");
    tv.app.on_show("rails");
    ui.begin_level("rails", "home", 1, true);
    details.on_show("rails");
    assert!(tv.app.show("rails", "home"));
    tv.fetch("/home/layout");
    assert_eq!(tv.last("rails")["rows"][0]["cards"][0]["watched"], true);
}

#[test]
fn late_home_mark_play_reconciles_the_original_popped_title() {
    for (confirmed, position, expected) in [(false, None, 64.0), (true, Some(93), 93.0), (true, None, 0.0)] {
        let mut tv = Tv::new();
        let details = crate::runtime::details::Details::with_browse(tv.app.ui.clone(),tv.app.clone());
        show_rewatch(&mut tv, 64, true);
        visit_global_and_back(&mut tv, &details, 64);
        let write = tv.request_unwatch("e");
        tv.show("grid", "search");
        details.on_show("grid");
        tv.show("rails", "home");
        details.on_show("rails");
        tv.fetch("/home/layout");
        assert_eq!(tv.last("rails")["rows"][0]["cards"][0]["watched"], true);
        let reply = if confirmed { json!({"ok":null}) } else { json!({"error":{"status":409}}) };
        tv.f.reply(write, reply);
        if confirmed {
            assert_eq!(tv.last("rails")["rows"][0]["cards"][0]["watched"], false);
        } else {
            assert!(tv.pages("rails").is_empty());
        }
        assert_eq!(global_play(&mut tv, &details, position), expected);
    }
}

#[test]
fn late_home_mark_play_protects_a_newer_popped_title() {
    let mut tv = Tv::new();
    let details = crate::runtime::details::Details::with_browse(tv.app.ui.clone(),tv.app.clone());
    show_rewatch(&mut tv, 64, true);
    visit_global_and_back(&mut tv, &details, 64);
    let write = tv.request_unwatch("e");
    visit_global_and_back(&mut tv, &details, 93);
    tv.f.reply(write, json!({"ok":null}));
    tv.pages("");
    assert_eq!(global_play(&mut tv, &details, None), 93.0);
}

#[test]
fn home_followup_two_delayed_unwatches_survive_an_older_read_in_either_order() {
    for reverse in [false, true] {
        let mut tv = Tv::new();
        let layout = json!({"sections":[{"id":"recent","title":"Recent","section_type":"latest"}]});
        let mut items = vec![];
        for id in ["a", "b", "c"] {
            let mut item = episode(id)["items"][0].clone();
            item["content_id"] = json!(id);
            item["series_id"] = json!(format!("series-{id}"));
            item["user_data"] = json!({"played":true,"duration_seconds":900,"position_seconds":64});
            items.push(item);
        }
        let reply = json!({"items":items});
        tv.show("rails", "home");
        tv.answer("/images/capabilities", json!({}));
        tv.answer("/home/layout", layout.clone());
        tv.answer("/home/sections/recent/items", reply.clone());
        tv.last("rails");
        let a = tv.request_unwatch("a");
        let b = tv.request_unwatch("b");
        // A new visit paints the old cache while its own item read is in flight.
        tv.show("rails", "home");
        tv.answer("/home/layout", layout);
        let read = tv.fetch("/home/sections/recent/items");
        tv.last("rails");
        let visit = tv.app.ui.visit();
        let check = |frame: Value, watched: [bool; 3]| {
            let cards = frame["rows"][0]["cards"].as_array().unwrap();
            assert_eq!(cards.len(), 3);
            for (i, id) in ["a", "b", "c"].iter().enumerate() {
                assert_eq!(cards[i]["id"], *id);
                assert_eq!(cards[i]["watched"], watched[i]);
            }
        };
        let (first, last) = if reverse { (b, a) } else { (a, b) };
        tv.f.reply(first, json!({"ok":null}));
        check(tv.last("rails"), [reverse, !reverse, true]);
        tv.f.reply(last, json!({"ok":null}));
        check(tv.last("rails"), [false, false, true]);
        tv.f.answer(read, 200, reply);
        check(tv.last("rails"), [false, false, true]);
        assert_eq!(tv.app.ui.visit(), visit);
    }
}

#[test]
fn home_recheck_current_reply_cannot_retire_a_newer_press_before_back() {
    for (first, last) in [("e", "e"), ("s", "e"), ("e", "s")] {
        for newest_first in [false, true] {
            let mut tv = Tv::new();
            show_rewatch(&mut tv, 64, true);
            let ui = tv.app.ui.clone();
            let who = ui.session().unwrap();
            let cards = ui.cards(&who).unwrap();
            // The series is selectable elsewhere. Only its episode is on Home.
            let series = json!({"Id":"s","Type":"Series","Name":"Show","UserData":{"Played":true}});
            cards.borrow_mut().card(&series, false, false).unwrap();
            let older = tv.request_unwatch(first);
            let newer = tv.request_unwatch(last);
            if newest_first {
                tv.f.reply(newer, json!({"ok":null}));
                // Hold the queued redraw, so the older reply is also current.
                tv.pages("");
                tv.f.reply(older, json!({"ok":null}));
                assert!(ui.take().is_none(), "a superseded press requested another redraw");
            } else {
                tv.f.reply(older, json!({"ok":null}));
                assert!(ui.take().is_none(), "an older current reply must not publish");
                assert_eq!(tv.app.cached_home_rails(&who).unwrap()[0]["items"][0]["UserData"]["Played"], true);
                assert_eq!(cards.borrow().latest("e").unwrap().unwrap()["UserData"]["Played"], true);
                // The newer confirmation now takes the delayed Home path.
                tv.show("rails", "home");
                assert_eq!(tv.last("rails")["rows"][0]["cards"][0]["watched"], true);
                let visit = ui.visit();
                tv.f.reply(newer, json!({"ok":null}));
                assert_eq!(tv.last("rails")["rows"][0]["cards"][0]["watched"], false);
                assert_eq!(ui.visit(), visit);
            }
            assert_eq!(tv.app.cached_home_rails(&who).unwrap()[0]["items"][0]["UserData"]["Played"], false);
            assert_eq!(cards.borrow().latest("e").unwrap().unwrap()["UserData"]["Played"], false);
        }
    }
}

#[test]
fn home_recheck_uncached_current_mark_still_updates_the_selected_card() {
    let mut tv = Tv::new();
    show_rewatch(&mut tv, 64, true);
    let who = tv.app.ui.session().unwrap();
    let cards = tv.app.ui.cards(&who).unwrap();
    let other = json!({"Id":"other","SeriesId":"s","Type":"Episode","Name":"Other","UserData":{"Played":true}});
    cards.borrow_mut().card(&other, false, false).unwrap();
    let held = tv.request_unwatch("e");
    let uncached = tv.request_unwatch("other");
    tv.f.reply(uncached, json!({"ok":null}));
    assert_eq!(cards.borrow().latest("other").unwrap().unwrap()["UserData"]["Played"], false);
    tv.redraw_after_unwatch();
    assert_eq!(tv.last("rails")["rows"][0]["cards"][0]["watched"], true);
    tv.f.reply(held, json!({"ok":null}));
    assert_eq!(tv.last("rails")["rows"][0]["cards"][0]["watched"], false);
}
