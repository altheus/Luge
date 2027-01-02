use super::*;
use crate::runtime::details::Details;

fn capabilities(advertised: bool) -> Value {
    json!({"state":"available","slot_width_params": if advertised {
        json!({"logo":"logo_width"})
    } else { json!({"poster":"poster_width"}) }})
}

// Model the server: a width-qualified request gets a different stable address.
fn item(kind: &str, width: bool, has_logo: bool) -> Value {
    let mut value = json!({"content_id":"fixture","type":kind,"title":"Fixture"});
    if has_logo {
        value["logo_url"] = if width { "/fixture/logo/880" } else { "/fixture/logo/default" }.into();
    }
    value
}

fn detail_request(tv: &mut Tv, details: &Details, kind: &str, needs_photo_widths: bool) -> (u64, Value) {
    tv.app.on_show(kind);
    tv.app.ui.begin_level(kind, "fixture", 2, false);
    details.on_show(kind);
    assert!(details.show(kind, "fixture"));
    if needs_photo_widths { tv.reply("photoWidths", json!(false)); }
    let (request, Work::Silo { command, .. }) =
        tv.work(|work| matches!(work, Work::Silo { command, .. } if command["op"] == "titleDetails"))
    else { unreachable!() };
    (request, command)
}

fn read_detail(tv: &mut Tv, details: &Details, kind: &str, has_logo: bool) -> (bool, Value, Value) {
    let (request, command) = detail_request(tv, details, kind, true);
    let width = command["logoWidth"] == true;
    let media = if kind == "film" { "movie" } else { "series" };
    tv.f.reply(request, json!({"ok":{"item":item(media, width, has_logo)}}));
    tv.f.tasks.drain();
    let frames = tv.pages(kind);
    (width, frames.first().unwrap()["logo"].clone(), frames.last().unwrap()["logo"].clone())
}

fn check_open(source: &str, kind: &str, advertised: bool, has_logo: bool) {
    let media = if kind == "film" { "movie" } else { "series" };
    let mut tv = Tv::new();
    let details = Details::with_browse(tv.app.ui.clone(), tv.app.clone());
    let (prefix, surface) = if source == "home" {
        tv.show("rails", "home");
        tv.app.choose_title_art(true);
        tv.answer("/home/layout", json!({"sections":[{"id":"fixture","title":"Fixture","section_type":"recently_added"}]}));
        ("/home/sections/fixture/items", "rails")
    } else {
        tv.show("grid", if kind == "film" { "browse:movies:4" } else { "browse:series:4" });
        tv.reply("libraries", json!([{"id":4,"type":"mixed"}]));
        ("/catalog?", "grid")
    };
    tv.answer("/images/capabilities", capabilities(advertised));
    let api = format!("{HOME}/api/v2{prefix}");
    let (request, Work::Fetch { url, .. }) =
        tv.work(|w| matches!(w, Work::Fetch { url, .. } if url.starts_with(&api)))
    else { unreachable!() };
    let width = url.split_once('?').is_some_and(|(_, query)| query.split('&').any(|p| p == "logo_width=880"));
    tv.f.answer(request, 200, json!({"items":[item(media, width, has_logo)]}));
    let page = tv.last(surface);
    let card = if source == "home" { &page["rows"][0]["cards"][0]["hero"] } else { &page["cards"][0] };
    let listed_logo = card["logo"].as_str().unwrap_or_default();
    let (detail_width, _, detail_logo) = read_detail(&mut tv, &details, kind, has_logo);
    assert_eq!(width, advertised, "listing width for {source}/{kind}");
    assert_eq!(detail_width, advertised, "detail width for {source}/{kind}");
    assert_eq!(detail_logo.as_str().unwrap_or_default(), listed_logo);
    assert_eq!(listed_logo.is_empty(), !has_logo);
    if source == "home" && has_logo {
        use crate::pictures::{Fit, Pictures};
        let now = std::time::Instant::now();
        let mut art = Pictures::fixture();
        art.seed(listed_logo, 880, 162, Fit::Whole, Some(9), now);
        let height = if kind == "film" { 156 } else { 120 };
        let picture = art.title_logo(detail_logo.as_str().unwrap(), 500, height, now, true).unwrap();
        assert_eq!(picture.tex, 9);
        assert_eq!(art.held(), (1, 880 * 162 * 4));
        assert!(!art.requested(listed_logo, 500, height, Fit::Whole));
    }
}

#[test]
fn film_opened_from_home_reuses_the_logo_address() {
    check_open("home", "film", true, true);
}

#[test]
fn film_opened_from_a_grid_reuses_the_logo_address() {
    check_open("grid", "film", true, true);
}

#[test]
fn series_opened_from_home_or_a_grid_reuses_the_logo_address() {
    check_open("grid", "series", true, true);
    check_open("home", "series", true, true);
}

#[test]
fn unavailable_sizing_or_missing_logo_keeps_the_existing_fallback() {
    check_open("home", "film", false, true);
    check_open("home", "film", true, false);
}

#[test]
fn opening_a_page_does_not_wait_for_pending_widths_or_use_a_previous_profiles_widths() {
    for switch in [false, true] {
        let mut tv = Tv::new();
        let details = Details::with_browse(tv.app.ui.clone(), tv.app.clone());
        tv.show("rails", "home");
        tv.app.choose_title_art(true);
        let caps = tv.fetch("/images/capabilities");
        if switch {
            tv.f.answer(caps, 200, capabilities(true));
            tv.switch();
        }
        let (width, _, logo) = read_detail(&mut tv, &details, "film", true);
        assert!(!width);
        assert!(logo.as_str().unwrap().ends_with("/fixture/logo/default"));
        if !switch { tv.f.answer(caps, 200, capabilities(true)); }
    }
}

#[test]
fn a_late_logo_width_reply_is_discarded_after_a_profile_switch() {
    let mut tv = Tv::new();
    let details = Details::with_browse(tv.app.ui.clone(), tv.app.clone());
    tv.show("rails", "home");
    let old_viewer = tv.app.ui.session().unwrap();
    let old_library = tv.app.ui.library(&old_viewer).unwrap();
    let old_reply = tv.fetch("/images/capabilities");

    tv.switch();
    tv.show("rails", "home");
    let new_reply = tv.fetch("/images/capabilities");
    assert_ne!(old_reply, new_reply);
    tv.f.answer(old_reply, 200, capabilities(true));
    assert!(!old_library.knows_logo_width(), "the retired viewer accepted a late width reply");

    let (request, command) = detail_request(&mut tv, &details, "film", true);
    assert_eq!(command["profile"]["id"], "two");
    assert!(command.get("logoWidth").is_none());
    tv.f.reply(request, json!({"ok":{"item":item("movie", false, true)}}));

    tv.f.answer(new_reply, 200, capabilities(true));
    let (_, command) = detail_request(&mut tv, &details, "film", false);
    assert_eq!(command["profile"]["id"], "two");
    assert_eq!(command["logoWidth"], true);
}

#[test]
fn an_episode_opens_the_parent_before_its_logo_address_arrives() {
    let mut tv = Tv::new();
    let details = Details::with_browse(tv.app.ui.clone(), tv.app.clone());
    tv.show("rails", "home");
    tv.app.choose_title_art(true);
    tv.answer("/images/capabilities", capabilities(true));
    tv.answer("/home/layout", json!({"sections":[{"id":"fixture","title":"Fixture","section_type":"continue_watching"}]}));
    tv.answer("/home/sections/fixture/items", json!({"items":[
        {"content_id":"episode","type":"episode","title":"Fixture","series_title":"Known","series_id":"fixture","season_number":1}
    ]}));
    assert_eq!(tv.last("rails")["rows"][0]["cards"][0]["episode"], true);
    assert!(details.action("openEpisode", &[json!("episode"), Value::Null]));
    assert_eq!(tv.last("go"), json!(["series","fixture"]));
    let (request, command) = detail_request(&mut tv, &details, "series", true);
    assert_eq!(command["logoWidth"], true);
    let first = &tv.pages("series")[0];
    check_heading("series", first, "Known");
    assert_eq!(first["logo"], "");
    tv.f.reply(request, json!({"ok":{"item":item("series", true, true)}}));
    tv.f.tasks.drain();
    assert!(tv.last("series")["logo"].as_str().unwrap().ends_with("/fixture/logo/880"));
}

fn check_heading(kind: &str, page: &Value, expected: &str) {
    use crate::{draw, view::Message};
    let now = std::time::Instant::now();
    let mut app = crate::pages::App::new(crate::core::Core::fixture());
    app.take(Message::Start(crate::start::Step { kind: crate::start::Kind::None, ..Default::default() }), now);
    app.take(Message::Go((kind.into(), "fixture".into())), now);
    app.take(Message::read(kind, "fixture".into(), &page.to_string()).unwrap(), now);
    let mut ui = draw::Ui::fixture();
    ui.now = now;
    let words = draw::paint_text(|| app.draw(&mut ui));
    let font = draw::face(if kind == "series" { 72 } else { 76 }, 900);
    let headings: Vec<_> = words.iter().filter(|w| w.font == font && !w.text.is_empty())
        .map(|w| w.text.as_str()).collect();
    assert_eq!((page["title"].as_str(), headings),
        (Some(expected), vec![expected]));
}

fn name_visit(route: &str, reply: Option<&str>) {
    let mut tv = Tv::new();
    let details = Details::with_browse(tv.app.ui.clone(), tv.app.clone());
    tv.app.ui.begin_page("grid", "search");
    let who = tv.app.ui.session().unwrap();
    let cards = tv.app.ui.cards(&who).unwrap();
    let add = |item: Value| cards.borrow_mut().card(&item, false, false).unwrap();
    let kind = if route == "film" { "film" } else { "series" };
    let mut known = "Known";
    match route {
        "film" | "series" => {
            add(json!({"Id":"fixture","Type":if kind == "film" {"Movie"} else {"Series"},"Name":known}));
        }
        _ => {
            if route != "stale" {
                add(json!({"Id":"fixture","Type":"Series","LibraryId":"other","Name":"Wrong library"}));
            }
            if route == "blank" {
                add(json!({"Id":"fixture","Type":"Series","LibraryId":"here","Name":" "}));
            }
            if route == "cached" {
                add(json!({"Id":"fixture","Type":"Series","LibraryId":"here","Name":"Parent"}));
            }
            let source = add(json!({"Id":"e","Type":"Episode","Name":"Episode only","SeriesId":"fixture",
                "SeriesName":if route == "unknown" { "  " } else { known },"LibraryId":"here"}));
            if route == "menu" || route == "more" {
                if route == "menu" {
                    add(json!({"Id":"e","Type":"Episode","SeriesId":"fixture","LibraryId":"other"}));
                    let card = serde_json::from_value(source).unwrap();
                    let crate::pages::Did::HoldAction(_, menu) = crate::pages::Did::card(&card) else { panic!() };
                    tv.act(&menu.name, &menu.args);
                } else {
                    tv.app.ui.begin_level("film", "e", 1, false);
                    details.on_show("film");
                    details.show("film", "e");
                    details.action("more", &[json!("e")]);
                }
                let panel = tv.last("panel");
                let n = panel["lines"].as_array().unwrap().iter().position(|l| l["label"] == "Go to Series").unwrap();
                tv.choose(n);
            } else {
                details.action("openEpisode", &[json!("e"),json!("here")]);
            }
            assert_eq!(tv.last("go"), json!(["series","fixture"]));
            if route == "viewer" { tv.switch(); }
            if route == "stale" { tv.app.ui.begin_page("grid","elsewhere"); }
            if matches!(route, "unknown" | "viewer" | "stale") { known = "Untitled"; }
            if route == "cached" { known = "Parent"; }
        }
    }
    let (request, _) = detail_request(&mut tv, &details, kind, true);
    let pages = tv.pages(kind);
    check_heading(kind, pages.first().unwrap(), known);
    for page in &pages { assert_eq!(page["title"], known); }
    let answer = match reply {
        Some(name) => json!({"ok":{"item":{"content_id":"fixture","title":name,
            "type":if kind == "film" {"movie"} else {"series"}}}}),
        None => json!({"error":{"network":true}}),
    };
    tv.f.reply(request, answer);
    tv.f.tasks.drain();
    let updates = tv.pages(kind);
    let expected = reply.filter(|s| !s.trim().is_empty()).unwrap_or(if known.is_empty() { "Untitled" } else { known });
    check_heading(kind, updates.last().unwrap_or_else(|| pages.last().unwrap()), expected);
}

#[test]
fn known_name_episode() {
    for reply in [None, Some(" "), Some("Replacement")] { name_visit("episode", reply); }
}

#[test]
fn known_name_card_menu() { name_visit("menu", None); }

#[test]
fn known_name_detail_menu() { name_visit("more", Some(" ")); }

#[test]
fn known_name_film() {
    for reply in [Some(" "), Some("Untitled"), Some("Replacement"), None] { name_visit("film", reply); }
}

#[test]
fn known_name_series() {
    for reply in [Some(" "), Some("Untitled"), Some("Replacement"), None] { name_visit("series", reply); }
}

#[test]
fn refreshed_grid_draws_the_known_name_at_the_new_slot_and_accepts_a_replacement() {
    use crate::{draw, grid, pages::{Did, Screen}, view::Data, Key};
    use std::time::{Duration, Instant};

    let tv = Tv::new();
    let cards = tv.app.ui.cards(&tv.app.ui.session().unwrap()).unwrap();
    let data = |slot, title: Option<&str>| {
        let rows: Vec<_> = (0..24).map(|n| {
            let mut item = json!({"content_id":n.to_string(),"type":"movie"});
            if n == slot {
                item["content_id"] = "fixture".into();
                if let Some(title) = title { item["title"] = title.into(); }
            }
            let item = crate::runtime::library::cards::catalog_card(&item);
            cards.borrow_mut().card(&item, false, false).unwrap()
        }).collect();
        serde_json::from_value(json!({
            "look":"browse","eyebrow":"","title":"","pills":[],"letters":[],"letter":0,
            "query":"","words":[],"note":"","cards":rows,"more":false,"busy":false,"error":"","empty":["",""]
        })).unwrap()
    };
    let now = Instant::now();
    let mut page = grid::Page::new(data(6, Some("Known")), true);
    let mut ui = draw::Ui::fixture();
    let paint = |page: &mut grid::Page, ui: &mut draw::Ui, at| {
        ui.now = at;
        draw::no_spots();
        draw::paint_text(|| {
            ui.begin_motion(false);
            page.draw(ui);
            ui.end_motion(page.surface());
        })
    };
    assert_eq!(page.key(Key::Down, now), Did::Moved);
    let settled = now + Duration::from_secs(1);
    let first = paint(&mut page, &mut ui, settled);
    let original = first.iter().find(|line| line.text == "Known").unwrap();

    page.renew(Data::Grid(Box::new(data(13, None))), settled);
    let refreshed = paint(&mut page, &mut ui, settled);
    let known = refreshed.iter().find(|line| line.text == "Known").unwrap();
    assert_eq!(refreshed.iter().filter(|line| line.text == "Known").count(), 1);
    assert!(known.x > original.x, "the caption follows the moved card");
    assert!(matches!(page.key(Key::Ok, settled), Did::Title(open, _, _)
        if open.0 == "film" && open.1 == "fixture"));

    page.renew(Data::Grid(Box::new(data(13, Some("Replacement")))), settled);
    let updated = paint(&mut page, &mut ui, settled);
    let replacement = updated.iter().find(|line| line.text == "Replacement").unwrap();
    assert_eq!((replacement.x, replacement.y), (known.x, known.y));
    assert!(!updated.iter().any(|line| line.text == "Known"));
}

#[test]
fn known_name_scope() {
    name_visit("cached", None);
    name_visit("blank", None);
    name_visit("stale", None);
    name_visit("viewer", None);
    name_visit("unknown", Some(" "));
}

#[test]
fn known_name_back_restores_the_level_but_reopening_drops_the_old_hint() {
    let tv = Tv::new();
    let ui = tv.app.ui.clone();
    let details = Details::with_browse(ui.clone(), tv.app.clone());
    ui.begin_page("grid", "search");
    let cards = ui.cards(&ui.session().unwrap()).unwrap();
    cards.borrow_mut().card(&json!({"Id":"e","Type":"Episode","Name":"Extra",
        "SeriesName":"Original","SeriesId":"fixture"}), false, false).unwrap();
    details.action("openEpisode", &[json!("e"), Value::Null]);
    let visit = |depth, returning| {
        ui.begin_level("series", "fixture", depth, returning);
        details.on_show("series");
        details.show("series", "fixture");
        tv.pages("series").into_iter().next().unwrap()
    };
    check_heading("series", &visit(2, false), "Original");
    ui.begin_level("film", "another", 3, false);
    details.on_show("film");
    check_heading("series", &visit(2, true), "Original");
    ui.begin_level("grid", "search", 1, true);
    details.on_show("grid");
    check_heading("series", &visit(2, false), "Untitled");
    check_heading("series", &visit(2, true), "Untitled");
}

#[test]
fn confirmed_title_survives_an_older_card_but_yields_to_a_new_one() {
    for kind in ["film", "series"] {
        for name in ["Renamed", "Untitled"] {
            let mut tv = Tv::new();
            let ui = tv.app.ui.clone();
            let details = Details::with_browse(ui.clone(), tv.app.clone());
            let cards = ui.cards(&ui.session().unwrap()).unwrap();
            let media = if kind == "film" { "movie" } else { "series" };
            for (n, card, expected) in [(0, "Original", "Original"), (1, "Original", name),
                (2, " ", name), (3, "Refreshed", "Refreshed")] {
                ui.begin_level("grid", "search", 1, n != 0);
                details.on_show("grid");
                cards.borrow_mut().card(&json!({"Id":"fixture","Name":card,"LibraryId":"here",
                    "Type":if kind == "film" { "Movie" } else { "Series" }}), false, false).unwrap();
                ui.select_copy(&ui.session().unwrap(), (kind.into(), "fixture".into()), Some("here".into()));
                let (id, command) = detail_request(&mut tv, &details, kind, n == 0);
                assert_eq!(command["library"], "here");
                check_heading(kind, &tv.pages(kind)[0], expected);
                let reply = if n == 0 {
                    json!({"ok":{"item":{"content_id":"fixture","type":media,"title":name}}})
                } else if n == 3 {
                    json!({"ok":{"item":{"content_id":"wrong","type":media,"title":"Other"}}})
                } else { json!({"error":{"network":true}}) };
                tv.f.reply(id, reply);
                let settled = if n == 0 { name } else { expected };
                for frame in tv.pages(kind) { check_heading(kind, &frame, settled); }
                ui.begin_level(kind, "fixture", 2, true);
                details.on_show(kind);
                details.show(kind, "fixture");
                check_heading(kind, &tv.pages(kind)[0], settled);
            }
        }
    }
}

#[test]
fn episode_parent_change_drops_the_old_series_name_only() {
    let mut tv = Tv::new();
    let ui = tv.app.ui.clone();
    let details = Details::with_browse(ui.clone(), tv.app.clone());
    ui.begin_page("grid", "search");
    ui.cards(&ui.session().unwrap()).unwrap().borrow_mut().card(&json!({
        "Id":"fixture","Type":"Episode","Name":"Extra","SeriesId":"old","SeriesName":"Former"
    }), false, false).unwrap();
    let (id, _) = detail_request(&mut tv, &details, "film", true);
    tv.f.reply(id, json!({"ok":{"item":{"content_id":"fixture","type":"episode",
        "series_id":"new","series_title":" "}}}));
    let item = details.film("fixture").unwrap().detail;
    assert_eq!(item["Name"], "Extra");
    assert_eq!(item["SeriesId"], "new");
    assert!(item["SeriesName"].is_null());
}

#[test]
fn selected_copy_opens_the_first_home_row_even_when_another_library_is_last() {
    use crate::{home::Page, pages::{Did, Screen}, Key};
    for kind in ["film", "series"] {
        for library in [Some("first"), None] {
            let mut tv = Tv::new();
            let ui = tv.app.ui.clone();
            let details = Details::with_browse(ui.clone(), tv.app.clone());
            ui.begin_page("rails", "home");
            let cards = ui.cards(&ui.session().unwrap()).unwrap();
            let rows = [(library, "Chosen"), (Some("last"), "Other")].map(|(scope, name)| {
                let item = json!({"Id":"fixture","LibraryId":scope,"Name":name,
                    "Type":if kind == "film" {"Movie"} else {"Series"}});
                cards.borrow_mut().row(&json!({"id":name,"title":name,"items":[item]}), true).unwrap()
            });
            let now = std::time::Instant::now();
            let mut home = Page::new(serde_json::from_value(json!({"rows":rows})).unwrap(), now);
            let Did::Title(open, scope, Some(menu)) = home.key(Key::Ok, now) else { panic!("expected title press") };
            assert_eq!(scope.as_deref(), library);
            tv.act(&menu.name, &menu.args);
            assert_eq!(tv.last("panel")["title"], "Chosen");
            ui.close();
            ui.select_copy(&ui.session().unwrap(), open.clone(), scope);
            assert_eq!(open, (kind.into(), "fixture".into()));
            let (_, command) = detail_request(&mut tv, &details, kind, true);
            check_heading(kind, &tv.pages(kind)[0], "Chosen");
            assert_eq!(command["library"].as_str(), library);
        }
    }
}

fn duplicate_rows(episode: bool, changed: bool) {
    let mut tv = Tv::new();
    let details = Details::with_browse(tv.app.ui.clone(), tv.app.clone());
    tv.show("rails","home");
    tv.answer("/images/capabilities",json!({}));
    tv.answer("/home/layout", json!({"sections":(["one","two"].map(|id|
        json!({"id":id,"title":id,"section_type":"recently_added"})))}));
    for (row, name) in [("one","Known"),("two"," ")] {
        let item = if episode {
            json!({"content_id":"e","type":"episode","title":"Episode","series_title":name,
                "series_id":if changed && row == "two" {"other"} else {"fixture"},"season_number":1})
        } else { json!({"content_id":"fixture","type":"movie","title":name}) };
        tv.answer(&format!("/home/sections/{row}/items"),json!({"library_id":"4","items":[item]}));
    }
    let frame = tv.last("rails");
    let card = &frame["rows"][0]["cards"][0];
    assert_eq!(card["hero"]["title"], "Known");
    assert_eq!(card["library"], "4");
    if changed {
        let cards = tv.app.ui.cards(&tv.app.ui.session().unwrap()).unwrap();
        assert_ne!(cards.borrow().item("e", Some("4")).unwrap().unwrap()["SeriesName"], "Known");
        return
    }
    let kind = if episode {
        details.action("openEpisode", &[json!("e"),json!("4")]);
        assert_eq!(tv.last("go"),json!(["series","fixture"]));
        "series"
    } else {
        tv.app.ui.select_copy(&tv.app.ui.session().unwrap(),("film".into(),"fixture".into()),Some("4".into()));
        "film"
    };
    detail_request(&mut tv, &details, kind, true);
    check_heading(kind, &tv.pages(kind)[0], "Known");
}

#[test]
fn whole_class_duplicate_movie() { duplicate_rows(false, false); }

#[test]
fn whole_class_duplicate_episode() {
    duplicate_rows(true, true);
    duplicate_rows(true, false);
}
