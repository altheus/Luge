use super::*;

const KEY: &str = "playback.next_up_enabled";

fn terminal() -> (Fixture, Rc<Play>, Rc<Bridge>) {
    let (f, play, host, who) = setup();
    play.ui.bind_room_player(&play);
    play.ui.begin_page("film", "m");
    play.start_ready(who, movie(), json!(0), json!({}), watch());
    // Close before polling any opening reads. They must not own the end request.
    play.event(&json!({"is":"over","n":1,"how":"ended","endCause":"natural","at":90}));
    (f, play, host)
}

fn stopped(play: &Rc<Play>) {
    play.event(&json!({"is":"stopped","n":1}));
}

fn preference(f: &mut Fixture, value: Value) {
    let reads = queued(f);
    assert_eq!(reads.len(), 1);
    let (id, Work::Fetch {url,..}) = &reads[0] else { panic!("expected Next Up") };
    assert!(url.ends_with(KEY));
    f.answer(*id, 200, json!({"items":[{"key":KEY,"value":value}]}));
}

fn fetch(f: &mut Fixture, path: &str) -> u64 {
    f.tasks.drain();
    let (id, Work::Fetch {url,..}) = f.fetch() else { panic!("expected GET") };
    assert!(url.ends_with(path), "{url}");
    id
}

fn layout(f: &mut Fixture, id: u64) {
    f.answer(id, 200, json!({"sections":[{"id":"a","section_type":"continue_watching","library_id":"4"},
        {"id":"b","section_type":"next_up"}]}));
}

fn section(f: &mut Fixture, id: u64) {
    f.answer(id, 200, json!({"id":"a","items":[
        {"type":"movie","content_id":"m","title":"Current"},
        {"type":"movie","content_id":"other","title":"Other"}
    ]}));
}

#[test]
fn terminal_end_waits_for_release_then_reads_once_across_settlement_redraws() {
    let (mut f, play, host) = terminal();
    assert!(queued(&mut f).is_empty());
    assert!(host.all("stopped").is_empty());
    let old = Rc::downgrade(play.runs.borrow().get(&1).unwrap());
    play.ui.begin_level("film", "m", 1, true);
    stopped(&play);
    stopped(&play);
    assert!(old.upgrade().is_none());
    assert_eq!(host.all("stopped").len(), 1);
    assert_eq!(host.all("settled").len(), 1);
    play.ui.begin_level("film", "m", 1, true);
    preference(&mut f, json!(true));
    play.ui.begin_level("film", "m", 1, true);
    let home = fetch(&mut f, "/home/layout");
    layout(&mut f, home);
    let first = fetch(&mut f, "/home/sections/a/items");
    section(&mut f, first);
    let last = fetch(&mut f, "/home/sections/b/items");
    f.answer(last, 200, json!({"items":[]}));
    assert!(queued(&mut f).is_empty());
    let cards = play.end_targets();
    assert_eq!(cards.len(), 1);
    assert_eq!(cards[0]["Id"], "other");
    assert_eq!(cards[0]["LibraryId"], "4");
    assert_eq!(host.all("open").len(), 1);
    assert_ne!(play.ui.current_panel(), 0);
    play.cancel_end(1);
    assert!(play.end_targets().is_empty());
}

#[test]
fn terminal_end_rejects_stale_intent_preference_and_deck() {
    for stage in 0..4 {
        for change in ["push","away","depth","dismiss","play","viewer","profile","room"] {
            let (mut f, play, _) = terminal();
            if stage > 0 { stopped(&play); }
            let pending = match stage {
                0 => None,
                1 => Some(fetch(&mut f, KEY)),
                _ => {
                    preference(&mut f, json!(true));
                    let home = fetch(&mut f, "/home/layout");
                    if stage == 2 { Some(home) } else {
                        layout(&mut f, home);
                        Some(fetch(&mut f, "/home/sections/a/items"))
                    }
                }
            };
            match change {
                "push" => play.ui.begin_page("film", "m"),
                "away" => {
                    play.ui.begin_page("rails", "home");
                    play.ui.begin_level("film", "m", 1, true);
                }
                "depth" => play.ui.begin_level("film", "m", 2, true),
                "dismiss" => play.cancel_end(1),
                "play" => {
                    play.start(play.ui.session().unwrap(), movie(), json!(0), json!({}));
                    play.drop_play(false);
                }
                "viewer" => play.ui.forget(),
                "profile" => {
                    let mut other = viewer();
                    other["profileId"] = "two".into();
                    f.replace(other);
                }
                "room" => play.ui.cancel_room(),
                _ => unreachable!(),
            }
            if stage == 0 { stopped(&play); }
            if let Some(id) = pending {
                match stage {
                    1 => f.answer(id, 200, json!({"items":[{"key":KEY,"value":true}]})),
                    2 => layout(&mut f, id),
                    _ => section(&mut f, id),
                }
            }
            assert!(queued(&mut f).is_empty(), "{stage} {change}");
            assert!(play.end_targets().is_empty(), "{stage} {change}");
            assert_eq!(play.ui.current_panel(), 0);
        }
    }
}

#[test]
fn terminal_end_requires_positive_next_up_and_nonempty_deck() {
    for value in [json!(false), Value::Null, json!("true"), json!(true)] {
        let (mut f, play, host) = terminal();
        stopped(&play);
        preference(&mut f, value.clone());
        if value == true {
            let home = fetch(&mut f, "/home/layout");
            f.answer(home, 200, json!({"sections":[]}));
        }
        assert!(queued(&mut f).is_empty());
        assert!(play.end_targets().is_empty());
        assert_eq!(play.ui.current_panel(), 0);
        assert_eq!(host.all("open").len(), 1);
    }
}

#[test]
fn terminal_end_requires_explicit_solo_natural_completion() {
    for (how, cause) in [
        ("ended","held"), ("ended","interrupted"), ("ended",""), ("next","natural"),
        ("previous","natural"), ("cannot","natural"), ("back","natural"), ("stop","natural"),
    ] {
        let (mut f, play, _, who) = setup();
        play.ui.begin_page("film", "m");
        play.start_ready(who, movie(), json!(0), json!({}), watch());
        play.event(&json!({"is":"over","n":1,"how":how,"endCause":cause}));
        stopped(&play);
        assert!(queued(&mut f).is_empty(), "{how} {cause}");
    }
}

#[test]
fn terminal_end_excludes_non_solo_runs_and_lost_focus() {
    for case in ["room", "shuffle", "temporary", "left", "panel"] {
        let (mut f, play, host, who) = setup();
        play.ui.begin_page("film", "m");
        match case {
            "room" => { play.room_start(who, movie(), json!({}), watch(), 1, 0.0).unwrap(); }
            "shuffle" => {
                play.ui.begin_page("series", "s");
                let row = json!({"type":"episode","content_id":"e","series_id":"s"});
                let pick = crate::runtime::details::shuffle::fixture_pick(&json!({
                    "id":"a","scope":{"kind":"series","id":"s"},"current":row,"next":row
                }));
                play.start_shuffle(who, pick, json!({"content_id":"e","series_id":"s"}), None);
            }
            "temporary" => {
                let guest = f.client.loan(crate::runtime::client::fixture::as_loan(viewer()), Rc::new(|| {})).unwrap();
                play.start_ready(guest, movie(), json!(0), json!({}), watch());
            }
            _ => play.start_ready(who, movie(), json!(0), json!({}), watch()),
        }
        assert_eq!(host.all("open").len(), 1, "{case}");
        if case == "left" { play.ui.begin_page("film", "m"); }
        if case == "panel" { play.ui.panel(json!({"title":"Other","lines":[{"label":"A"}]}), |_| {}, None); }
        let panel = play.ui.current_panel();
        play.event(&json!({"is":"over","n":1,"how":"ended","endCause":"natural"}));
        stopped(&play);
        assert!(queued(&mut f).is_empty(), "{case}");
        assert_eq!(play.ui.current_panel(), panel);
    }
}

#[test]
fn terminal_end_old_stop_and_dismissal_cannot_cancel_a_new_owner() {
    let (mut f, play, host) = terminal();
    play.start_ready(play.ui.session().unwrap(), movie(), json!(0), json!({}), watch());
    play.event(&json!({"is":"over","n":2,"how":"ended","endCause":"natural"}));
    stopped(&play);
    assert!(queued(&mut f).is_empty());
    play.event(&json!({"is":"stopped","n":2}));
    preference(&mut f, json!(true));
    let home = fetch(&mut f, "/home/layout");
    play.cancel_end(1);
    layout(&mut f, home);
    let first = fetch(&mut f, "/home/sections/a/items");
    section(&mut f, first);
    let last = fetch(&mut f, "/home/sections/b/items");
    f.answer(last, 200, json!({"items":[]}));
    assert_eq!(play.end_targets().len(), 1);
    assert_eq!(host.all("open").len(), 2);
    play.cancel_end(2);
    assert!(play.end_targets().is_empty());
}

fn offered() -> (Fixture, Rc<Play>, Rc<Bridge>, u64) {
    let (mut f, play, host) = terminal();
    stopped(&play);
    preference(&mut f, json!(true));
    let home = fetch(&mut f, "/home/layout");
    layout(&mut f, home);
    let first = fetch(&mut f, "/home/sections/a/items");
    section(&mut f, first);
    let last = fetch(&mut f, "/home/sections/b/items");
    f.answer(last, 200, json!({"items":[]}));
    let panel = play.ui.current_panel();
    assert_ne!(panel, 0);
    assert_eq!(host.all("open").len(), 1);
    (f, play, host, panel)
}

fn select(f: &mut Fixture, play: &Rc<Play>, panel: u64) -> u64 {
    play.ui.choose(panel, 0);
    play.ui.choose(panel, 0);
    f.tasks.drain();
    let (id, command) = f.operation("watch");
    assert_eq!(command["id"], "other");
    assert_eq!(command["library"], "4");
    assert!(f.io.take().is_none());
    id
}

fn target() -> Value {
    let mut data = watch();
    data["content_id"] = "other".into();
    data["library_id"] = 4.into();
    data["type"] = "movie".into();
    data
}

#[test]
fn terminal_end_panel_selects_once_and_resumes_only_the_checked_watch() {
    let (mut f, play, host, panel) = offered();
    let id = select(&mut f, &play, panel);
    f.reply(id, json!({"ok":target()}));
    play.ui.choose(panel, 0);
    assert_eq!(play.ui.current_panel(), 0);
    assert_eq!(host.all("open").len(), 2);
    assert_eq!(host.last("open")["item"], "other");
    assert!(host.last("open")["start"].is_null());
    assert_eq!(host.last("open")["goes_on"], false);
    let mut delivered = host.last("watch")["watch"].clone();
    assert!(delivered.as_object_mut().unwrap().remove("readAt").unwrap().is_number());
    assert_eq!(delivered, target());
}

fn frame(play: &Play) -> Value {
    std::iter::from_fn(|| play.ui.take()).filter_map(|effect| match effect {
        Effect::Page(kind, _, value) if kind == "panel" => Some(value),
        Effect::Play(..) | Effect::PlayReady(..) => panic!("unexpected automatic launch"),
        _ => None,
    }).last().unwrap()
}

#[test]
fn terminal_end_panel_retires_on_back_navigation_room_and_new_play() {
    for picking in [false, true] {
        for case in ["back","push","away","room","epoch","play","viewer","other"] {
            let (mut f, play, host, panel) = offered();
            let pending = picking.then(|| select(&mut f, &play, panel));
            let who = play.ui.session().unwrap();
            let mut keep = 0;
            match case {
                "back" => play.ui.panel_back(panel),
                "push" => play.ui.begin_page("film","m"),
                "away" => play.ui.begin_page("rails","home"),
                "room" => { play.room_start(who, movie(), json!({}), watch(), 4, 0.0).unwrap(); }
                "epoch" => play.ui.cancel_room(),
                "play" => play.start_ready(who, movie(), json!(0), json!({}), watch()),
                "viewer" => play.ui.forget(),
                "other" => {
                    keep = play.ui.panel(json!({"title":"Other","lines":[{"label":"A"}]}), |_| {}, None);
                    play.ui.begin_page("film","new");
                }
                _ => unreachable!(),
            }
            assert_eq!(play.ui.current_panel(), keep, "{case}");
            play.ui.choose(panel, 0);
            if let Some(id) = pending { f.reply(id, json!({"ok":target()})); }
            f.tasks.drain();
            assert_eq!(play.ui.current_panel(), keep);
            assert_eq!(host.all("open").len(), if matches!(case, "room" | "play") {2} else {1});
            assert_eq!(host.last("open")["item"], "m");
        }
    }
}

#[test]
fn terminal_end_panel_refuses_changed_watch_and_retries_with_a_fresh_revision() {
    use crate::localize::Key;
    for case in ["wrong","type","library","file","unreadable","missing","denied"] {
        let (mut f, play, host, panel) = offered();
        let id = select(&mut f, &play, panel);
        let mut data = target();
        match case {
            "wrong" => data["content_id"] = "different".into(),
            "type" => data["type"] = "episode".into(),
            "library" => data["library_id"] = 5.into(),
            "file" => data["versions"][0]["library_id"] = 5.into(),
            "unreadable" => data["versions"][0]["unreadable"] = true.into(),
            "missing" => data["versions"] = json!([]),
            "denied" => {}
            _ => unreachable!(),
        }
        f.reply(id, if case == "denied" {json!({"error":{"status":403}})} else {json!({"ok":data})});
        assert_eq!(host.all("open").len(), 1, "{case}");
        let retry = play.ui.current_panel();
        assert_ne!(retry, 0, "{case}");
        assert_ne!(retry, panel);
        assert_eq!(frame(&play)["text"], play.ui.language().word(Key::LugeBrowseRailsFailed));
        play.ui.choose(panel, 0);
        play.ui.panel_back(panel);
        assert!(queued(&mut f).is_empty());
        let again = select(&mut f, &play, retry);
        f.reply(again, json!({"ok":target()}));
        assert_eq!(host.all("open").len(), 2);
    }
}

#[test]
fn terminal_end_panel_projects_only_labels_and_resolves_the_selected_slot() {
    use crate::localize::Key;
    let (mut f, play, host) = terminal();
    stopped(&play);
    preference(&mut f, json!(true));
    let home = fetch(&mut f, "/home/layout");
    f.answer(home, 200, json!({"sections":[{"id":"a","section_type":"next_up"}]}));
    let first = fetch(&mut f, "/home/sections/a/items");
    f.answer(first, 200, json!({"items":[
        {"type":"movie","content_id":"private-first","title":"First","overview":"private-overview"},
        {"type":"episode","content_id":"private-second","library_id":"private-library","title":"Second",
            "series_title":"Series","series_id":"private-series","episode_number":4,"season_number":2,
            "poster_url":"/private-art","overview":"private-secret"}
    ]}));
    let shown = frame(&play);
    assert_eq!(shown["title"], play.ui.language().word(Key::LugePlayerOnDeck));
    assert_eq!(shown["lines"][0]["label"], "First");
    assert_eq!(shown["lines"][1]["label"], "Series");
    assert!(!shown.to_string().contains("private-"));
    let rev = play.ui.current_panel();
    play.ui.choose(rev, 99);
    assert!(queued(&mut f).is_empty());
    play.ui.choose(rev, 1);
    f.tasks.drain();
    let (ticket, cmd) = f.operation("watch");
    assert_eq!(cmd["id"], "private-second");
    assert_eq!(cmd["library"], "private-library");
    let mut wrong = watch();
    wrong["content_id"] = "private-second".into();
    wrong["series_id"] = "private-series".into();
    wrong["episode_number"] = 5.into();
    f.reply(ticket, json!({"ok":wrong}));
    assert_eq!(host.all("open").len(), 1);
}

mod shuffle;
