use super::*;
use plxnative_modules::host::{ShelfId, ShelfKind, ShelfPermit, ShelfPick, ShelfReply, ShelfRequest};
use std::sync::mpsc::{sync_channel, Receiver};

fn commit(pick: ShelfPick) -> ShelfRequest {
    ShelfRequest::Commit { pick, position_ms: None, retain: None }
}

fn mounted() -> (Fixture, Rc<Play>, Rc<Bridge>) {
    let (mut f, play, host, who) = setup();
    let mut detail = watch();
    detail["content_id"] = "e".into();
    detail["series_id"] = "s".into();
    play.start_ready(who, episode(), json!(0), json!({}), detail);
    for (id, work) in queued(&mut f) {
        if let Work::Silo { command, .. } = work {
            assert_eq!(command["op"], "episodes");
            f.reply(id, json!({"ok":[{"season_number":2,"episode_number":2,"content_id":"before"},
                {"season_number":2,"episode_number":4,"content_id":"after","title":"Next"}]}));
        }
    }
    assert!(play.on().unwrap().next.borrow().is_some());
    (f, play, host)
}

fn open(f: &mut Fixture, play: &Rc<Play>, visit: u64) -> (ShelfPermit, ShelfPick, Receiver<ShelfReply>) {
    let (reply, rx) = sync_channel(1);
    let (permit, pick) = ready(f, play, visit, reply, &rx);
    (permit, pick, rx)
}

fn ready(f: &mut Fixture, play: &Rc<Play>, visit: u64, reply: std::sync::mpsc::SyncSender<ShelfReply>,
    rx: &Receiver<ShelfReply>) -> (ShelfPermit, ShelfPick) {
    let permit = ShelfPermit::default();
    let id = ShelfId { visit, request: 1 };
    play.shelf(ShelfRequest::Open { kind:ShelfKind::Episodes, id, order:"order-a".into(), permit:permit.clone(), reply });
    f.tasks.drain();
    let (season, _) = f.operation("episodes");
    f.reply(season, json!({"ok":[{"season_number":2,"episode_number":4,"content_id":"after","title":"Next"}]}));
    let (seasons, _) = f.operation("seasons");
    f.reply(seasons, json!({"ok":[]}));
    let ShelfReply::Ready { id: actual, kind: ShelfKind::Episodes, revision, rows } = rx.try_recv().unwrap() else { panic!("no episode") };
    assert_eq!(actual, id);
    assert_eq!(rows.len(), 1);
    let pick = ShelfPick { id, revision, key: rows[0].key };
    (permit, pick)
}

fn reply(f: &mut Fixture, id: u64) {
    let mut data = watch();
    data["content_id"] = "after".into();
    data["series_id"] = "s".into();
    f.reply(id, json!({"ok":data}));
}

fn prepare(f: &mut Fixture, play: &Rc<Play>, visit: u64) -> (ShelfPermit, ShelfPick, Receiver<ShelfReply>) {
    let (permit, pick, rx) = open(f, play, visit);
    play.shelf(ShelfRequest::Select(pick));
    let id = operation(&queued(f), "watch");
    reply(f, id);
    assert!(matches!(rx.try_recv(), Ok(ShelfReply::Prepared(actual)) if actual == pick));
    (permit,pick,rx)
}

#[test]
fn shelf_commits_once_only_for_the_exact_prepared_pick() {
    let (mut f,play,host) = mounted();
    let (permit, pick, _rx) = prepare(&mut f,&play,1);
    for wrong in [
        ShelfPick { key: 9, ..pick }, ShelfPick { revision: 8, ..pick },
        ShelfPick { id: ShelfId { request: 2, ..pick.id }, ..pick },
        ShelfPick { id: ShelfId { visit: 2, ..pick.id }, ..pick },
    ] {
        play.shelf(commit(wrong));
        assert!(permit.live());
    }
    play.shelf(commit(pick));
    play.shelf(commit(pick));
    assert!(!permit.live());
    assert_eq!(host.all("open").len(), 2);
    assert_eq!(host.last("open")["item"], "after");
}

#[test]
fn shelf_refuses_after_cancel_watch_change_room_or_visit_change() {
    for case in 0..8 {
        let (mut f,play,host) = mounted();
        let (permit,pick,_rx) = prepare(&mut f,&play,1);
        let run = play.on().unwrap();
        match case {
            0 => permit.revoke(),
            1 => play.shelf(ShelfRequest::Cancel(pick.id)),
            2 => play.ui.watches().invalidate(Some("after")),
            3 => {
                let ui = play.ui.clone();
                let target = run.next.borrow().clone().unwrap();
                let _new = f.launch(move |_| async move {
                    playback::get_watch_detail(&ui,&run.who,&target,true).await
                });
                let id = operation(&queued(&mut f), "watch");
                reply(&mut f,id);
            }
            4 => {
                play.ui.watches().write_audio(&play.ui,&run.who,"s",None);
                let id = operation(&queued(&mut f),"clearSeriesAudio");
                f.reply(id,json!({"ok":{}}));
            }
            5 => play.ui.cancel_room(),
            6 => { play.ui.begin_page("home",""); }
            _ => run.next.borrow_mut().as_mut().unwrap()["LibraryId"] = "other".into(),
        }
        play.shelf(commit(pick));
        assert_eq!(host.all("open").len(),1,"case {case}");
        assert_eq!(play.on().unwrap().id(),"e");
    }
}

#[test]
fn shelf_reopen_rejects_late_answers_and_old_commits() {
    let (mut f,play,host) = mounted();
    let (permit, old, rx) = open(&mut f,&play,1);
    play.shelf(ShelfRequest::Select(old));
    let id = operation(&queued(&mut f),"watch");
    let (next,pick,new_rx) = open(&mut f,&play,2);
    reply(&mut f,id);
    assert!(rx.try_recv().is_err() && !permit.live());
    play.shelf(ShelfRequest::Select(pick));
    let id = operation(&queued(&mut f),"watch");
    reply(&mut f,id);
    assert!(matches!(new_rx.try_recv(), Ok(ShelfReply::Prepared(_))));
    play.shelf(ShelfRequest::Cancel(old.id));
    play.shelf(commit(old));
    assert!(next.live() && host.all("closed").is_empty());
    play.shelf(commit(pick));
    assert_eq!(host.all("open").len(),2);
}

#[test]
fn shelf_is_unavailable_for_a_loan() {
    let (f,play,_,_) = setup();
    let loan = f.client.loan(crate::runtime::client::fixture::as_loan(viewer()), Rc::new(|| {})).unwrap();
    play.start(loan,episode(),json!(0),json!({}));
    let run = play.on().unwrap();
    run.next.replace(Some(json!({"Type":"Episode","Id":"next","SeriesId":"s","LibraryId":"library"})));
    assert!(!play.eligible(&run,"order-a"));
    assert_eq!(play.shelf_available("order-a"), None);
}

#[test]
fn shelf_drops_unreadable_replies_and_revoked_reads_without_switching() {
    for case in 0..3 {
        let (mut f,play,host) = mounted();
        let (send,rx) = sync_channel(1);
        let (permit,pick) = ready(&mut f,&play,1,send.clone(),&rx);
        play.shelf(ShelfRequest::Select(pick));
        let id = operation(&queued(&mut f),"watch");
        match case {
            0 => drop(rx),
            1 => assert!(send.try_send(ShelfReply::Empty(pick.id, ShelfKind::Episodes)).is_ok()),
            _ => permit.revoke(),
        }
        reply(&mut f,id);
        assert!(play.shelf.borrow().is_none());
        assert!(!permit.live());
        play.shelf(commit(pick));
        assert_eq!(host.all("open").len(),1);
    }
}

fn begin(f: &mut Fixture, play: &Rc<Play>, visit: u64) -> (ShelfPermit, Receiver<ShelfReply>, u64) {
    let (reply, rx) = sync_channel(1);
    let permit = ShelfPermit::default();
    play.shelf(ShelfRequest::Open { kind:ShelfKind::Episodes, id:ShelfId { visit, request:1 }, order:"order-a".into(), permit:permit.clone(), reply });
    f.tasks.drain();
    let (ticket, command) = f.operation("episodes");
    assert_eq!(command["season"],2);
    assert_eq!(command["id"],"s");
    assert_eq!(command["library"],"library");
    assert!(f.io.take().is_none());
    (permit, rx, ticket)
}

fn later(number: u32) -> Value {
    json!({"season_number":2,"episode_number":number,"content_id":format!("id-{number}"),"title":format!("Later {number}")})
}

#[test]
fn shelf_orders_ten_across_one_regular_season_and_commits_only_the_chosen_watch() {
    let (mut f,play,host) = mounted();
    assert!(f.io.take().is_none());
    let (permit,rx,ticket) = begin(&mut f,&play,31);
    f.reply(ticket,json!({"ok":[later(6),later(2),later(4),later(5),later(5),
        {"season_number":2,"episode_number":7,"content_id":"e","title":"Replay"}]}));
    let (ticket, _) = f.operation("seasons");
    f.reply(ticket,json!({"ok":[{"season_number":6},{"season_number":3,"is_specials":true},{"season_number":4}]}));
    let (ticket, command) = f.operation("episodes");
    assert_eq!(command["season"],4);
    assert_eq!(command["library"],"library");
    let rows: Vec<_> = (1..=15).rev().map(|n| json!({"season_number":4,"episode_number":n,
        "content_id":format!("remote-{n}"),"title":format!("Next {n}"), "overview":"private"})).collect();
    f.reply(ticket,json!({"ok":rows}));
    let ShelfReply::Ready { id, kind: ShelfKind::Episodes, revision, rows } = rx.try_recv().unwrap() else { panic!() };
    assert_eq!(rows.iter().map(|r| r.main.as_str()).collect::<Vec<_>>(),
        ["Later 4","Later 5","Later 6","Next 1","Next 2","Next 3","Next 4","Next 5","Next 6","Next 7"]);
    assert!(rows.iter().all(|r| r.sub.is_empty()));
    assert!(f.io.take().is_none());
    let pick = ShelfPick { id, revision, key:rows[6].key };
    for bad in [ShelfPick { key:0,..pick },ShelfPick { key:11,..pick },ShelfPick { key:u64::MAX,..pick },
                ShelfPick { revision:revision-1,..pick },ShelfPick { id:ShelfId { request:2,..id },..pick }] {
        play.shelf(ShelfRequest::Select(bad));
    }
    f.tasks.drain();
    assert!(f.io.take().is_none());
    for _ in 0..2 { play.shelf(ShelfRequest::Select(pick)); }
    f.tasks.drain();
    let (ticket, command) = f.operation("watch");
    assert_eq!(command["id"],"remote-4");
    assert_eq!(command["library"],"library");
    assert!(f.io.take().is_none());
    let mut watch = watch();
    watch["content_id"]="remote-4".into();
    watch["series_id"]="s".into();
    f.reply(ticket,json!({"ok":watch}));
    assert!(matches!(rx.try_recv(),Ok(ShelfReply::Prepared(actual)) if actual == pick));
    play.shelf(commit(ShelfPick {key:rows[0].key,..pick}));
    assert_eq!(host.all("open").len(),1);
    for _ in 0..2 { play.shelf(commit(pick)); }
    assert_eq!(host.all("open").len(),2);
    assert_eq!(host.last("open")["item"],"remote-4");
    assert!(!permit.live());
}

#[test]
fn shelf_cancellation_and_supersession_fence_every_catalogue_read() {
    for stage in 0..5 {
        let (mut f,play,host) = mounted();
        let (permit,rx,ticket) = begin(&mut f, &play, 11);
        let id = ShelfId {visit:11, request:1};
        if stage == 0 { play.shelf(ShelfRequest::Cancel(id)); }
        if stage == 1 { play.ui.cancel_room(); }
        if stage == 2 { f.client.forget(); }
        f.reply(ticket, json!({"ok":[later(4)]}));
        if stage >= 3 {
            let (season,_) = f.operation("seasons");
            if stage == 3 { permit.revoke(); }
            f.reply(season,json!({"ok":[{"season_number":3}]}));
            if stage == 4 {
                let (ticket,_) = f.operation("episodes");
                let (new,_,_rx) = open(&mut f,&play,12);
                f.reply(ticket,json!({"ok":[{"season_number":3,"episode_number":1,"content_id":"stale"}]}));
                assert!(new.live());
            }
        }
        assert!(!permit.live());
        assert!(rx.try_recv().is_err());
        assert!(f.io.take().is_none());
        assert_eq!(host.all("open").len(),1);
    }
}

#[test]
fn shelf_permission_loss_and_untrusted_watch_cannot_replace_the_order() {
    for case in 0..7 {
        let (mut f,play,host) = mounted();
        let (permit,pick,rx) = open(&mut f,&play,2);
        if case == 0 { f.client.forget(); }
        play.shelf(ShelfRequest::Select(pick));
        f.tasks.drain();
        if case == 0 {
            assert!(f.io.take().is_none());
        } else {
            let (ticket,_) = f.operation("watch");
            let mut answer = watch();
            answer["series_id"] = "s".into();
            answer["content_id"] = "after".into();
            match case {
                1 => f.client.forget(),
                2 => answer["versions"][0]["library_id"] = "wrong".into(),
                3 => answer["versions"][0]["unreadable"] = true.into(),
                4 => answer["series_id"] = "wrong".into(),
                _ => {}
            }
            if case == 5 { f.reply(ticket,json!({"error":{"status":403}})); }
            else { f.reply(ticket,json!({"ok":answer})); }
            if case == 6 {
                assert!(matches!(rx.try_recv(),Ok(ShelfReply::Prepared(actual)) if actual == pick));
                f.client.forget();
            }
        }
        play.shelf(commit(pick));
        assert!(!permit.live(),"case {case}");
        assert_eq!(host.all("open").len(),1);
        assert!(host.all("closed").is_empty());
    }
}

#[test]
fn shelf_honours_spans_skips_duplicate_ids_and_stops_at_ten_without_rollover() {
    let (mut f,play,_) = mounted();
    let (_permit,rx,ticket) = begin(&mut f,&play,4);
    let mut list = vec![json!({"content_id":"anchor","season_number":2,"episode_number":2,
        "episode_number_end":5,"spanned_episodes":[{"content_id":"e","episode_number":3}]}),
        later(4),later(5),later(6),later(6)];
    list.extend((7..20).rev().map(later));
    f.reply(ticket,json!({"ok":list}));
    let ShelfReply::Ready { rows,.. } = rx.try_recv().unwrap() else { panic!() };
    assert_eq!(rows.len(),10);
    for (n,row) in rows.iter().enumerate() { assert_eq!(row.main,format!("Later {}",n+6)); }
    assert!(f.io.take().is_none());
}

#[test]
fn shelf_never_uses_hidden_or_stale_neighbours_on_failure() {
    for case in 0..4 {
        let (mut f,play,_) = mounted();
        let (_permit,rx,ticket) = begin(&mut f,&play,4);
        if case == 0 {
            f.reply(ticket,json!({"error":{"network":true}}));
        } else {
            f.reply(ticket,json!({"ok":if case == 1 {vec![]} else {vec![later(5)]}}));
            let (ticket,_) = f.operation("seasons");
            match case {
                1 => f.reply(ticket,json!({"ok":[]})),
                2 => f.reply(ticket,json!({"error":{"status":403}})),
                _ => f.reply(ticket,json!({"error":{"network":true}})),
            }
        }
        if case == 1 { home(&mut f, "/home/layout", json!({"sections":[]})); }
        match (case,rx.try_recv().unwrap()) {
            (0 | 2, ShelfReply::Refused(_, ShelfKind::Episodes)) | (1, ShelfReply::Empty(_, ShelfKind::OnDeck)) => {}
            (3, ShelfReply::Ready{rows,..}) => assert_eq!(rows[0].main,"Later 5"),
            _ => panic!("case {case}"),
        }
        assert!(f.io.take().is_none());
    }
}

#[test]
fn shelf_availability_requires_the_current_order_scope_and_series() {
    let (f,play,_) = mounted();
    assert_eq!(play.shelf_available("order-a"), Some(ShelfKind::Episodes));
    assert_eq!(play.shelf_available("order-b"), None);
    let run = play.on().unwrap();
    let next = run.next.take().unwrap();
    assert_eq!(play.shelf_available("order-a"), Some(ShelfKind::Episodes));
    for field in ["SeriesId","LibraryId","Type","Id"] {
        let mut bad = next.clone();
        bad[field] = if field == "Id" { "e" } else { "other" }.into();
        run.next.replace(Some(bad));
        assert_eq!(play.shelf_available("order-a"), None);
    }
    run.next.replace(Some(next));
    assert_eq!(play.shelf_available("order-a"), Some(ShelfKind::Episodes));
    f.client.forget();
    assert_eq!(play.shelf_available("order-a"), None);
    assert!(f.io.take().is_none());
}

#[test]
fn shelf_availability_excludes_room_and_shuffle_even_with_a_series_neighbour() {
    for room in [true,false] {
        let (_f,play,_,who) = setup();
        let card = |id: &str| json!({"content_id":id,"type":"episode","series_id":"s","season_number":2,
            "episode_number":3,"series_title":"Series","title":"Episode","position_seconds":91});
        let shuffle = (!room).then(|| crate::runtime::details::shuffle::fixture_pick(&json!({
            "id":"test-1","scope":{"kind":"series","id":"s"},"current":card("e"),"next":card("after")
        })));
        play.open(who,episode(),json!(0),json!({}),Launch { room:room.then_some(1), shuffle, ..Launch::default() });
        let run = play.on().unwrap();
        run.next.replace(Some(json!({"Type":"Episode","Id":"after","SeriesId":"s","LibraryId":"library"})));
        assert_eq!(run.room.is_some(),room);
        assert_eq!(run.shuffle.is_some(),!room);
        assert_eq!(play.shelf_available("order-a"), None);
    }
}

fn home(f: &mut Fixture, path: &str, body: Value) {
    let (id, work) = f.fetch();
    assert!(matches!(work, Work::Fetch { method, url, .. } if method == "GET" && url.ends_with(path)));
    f.answer(id, 200, body);
}

fn movie_deck() -> (Fixture, Rc<Play>, Rc<Bridge>, ShelfPermit, Receiver<ShelfReply>) {
    let (mut f, play, host, who) = setup();
    let item = crate::runtime::library::cards::catalog_card(&json!({"content_id":"m","type":"movie","title":"Movie"}));
    play.start_ready(who, item, json!(0), json!({}), watch());
    let _extras = queued(&mut f);
    assert!(play.on().unwrap().next.borrow().is_none());
    assert_eq!(play.shelf_available("order-a"), Some(ShelfKind::OnDeck));
    assert!(f.io.take().is_none());
    let (reply,rx) = sync_channel(1);
    let permit = ShelfPermit::default();
    play.shelf(ShelfRequest::Open { id:ShelfId { visit:1, request:1 }, kind:ShelfKind::OnDeck,
        order:"order-a".into(), permit:permit.clone(), reply });
    f.tasks.drain();
    (f,play,host,permit,rx)
}

#[test]
fn shelf_movie_reads_only_visible_home_progress_and_resumes_the_chosen_watch() {
    let (mut f,play,host,permit,rx) = movie_deck();
    let who = play.on().unwrap().who.clone();
    crate::runtime::catalog::layout::write_local(&mut f.saved.store.borrow_mut(), who.fields(),
        &json!({"order":["next","cw"],"hidden":["hidden"]}));
    home(&mut f,"/home/layout",json!({"sections":[
        {"id":"hidden","section_type":"continue_watching"},{"id":"cw","section_type":"continue_watching"},
        {"id":"other","section_type":"featured"},{"id":"next","section_type":"next_up"},
        {"id":"later","section_type":"in_progress"}]}));
    home(&mut f,"/home/sections/next/items",json!({"items":[
        {"type":"movie","content_id":"m","title":"Playing"},
        {"type":"series","content_id":"show","title":"Series"},
        {"type":"movie","content_id":"bad","unreadable":true},
        {"type":"movie","content_id":"n","title":"First","library_id":7}]}));
    home(&mut f,"/home/sections/cw/items",json!({"items":[
        {"type":"movie","content_id":"n","title":"Duplicate"},
        {"type":"movie","content_id":"p","title":"Second","library_id":9}]}));
    let more:Vec<_> = (0..15).map(|i|json!({"type":"movie","content_id":format!("later-{i}"),"title":"More"})).collect();
    home(&mut f,"/home/sections/later/items",json!({"items":more}));
    let ShelfReply::Ready { id, kind:ShelfKind::OnDeck, revision, rows } = rx.try_recv().unwrap() else { panic!() };
    assert_eq!(rows.len(),12);
    assert_eq!(rows[0].main,"First");
    assert_eq!(rows[1].main,"Second");
    assert!(f.io.take().is_none());
    let pick = ShelfPick { id, revision, key:rows[1].key };
    play.shelf(ShelfRequest::Select(pick));
    f.tasks.drain();
    let (ticket,cmd) = f.operation("watch");
    assert_eq!(cmd["id"],"p");
    assert_eq!(cmd["library"],"9");
    let mut data = watch();
    data["content_id"] = "p".into();
    data["library_id"] = 9.into();
    data["type"] = "movie".into();
    f.reply(ticket,json!({"ok":data}));
    assert!(matches!(rx.try_recv(),Ok(ShelfReply::Prepared(actual)) if actual == pick));
    play.shelf(commit(pick));
    play.shelf(commit(pick));
    assert!(!permit.live());
    assert_eq!(host.all("open").len(),2);
    assert_eq!(host.last("open")["item"],"p");
    assert!(host.last("open")["start"].is_null());
}

#[test]
fn shelf_falls_through_only_after_success_and_binds_the_result_to_the_original_visit() {
    for case in 0..5 {
        let (mut f,play,host) = mounted();
        play.on().unwrap().next.take();
        let (permit,rx,ticket) = begin(&mut f,&play,5);
        assert!(f.io.take().is_none());
        f.reply(ticket,json!({"ok":[later(2)]}));
        let (seasons,_) = f.operation("seasons");
        if case == 0 {
            f.reply(seasons,json!({"error":{"status":503}}));
            assert!(matches!(rx.try_recv(),Ok(ShelfReply::Refused(_,ShelfKind::Episodes))));
        } else {
            f.reply(seasons,json!({"ok":[]}));
            home(&mut f,"/home/layout",json!({"sections":[{"id":"a","section_type":"next_up"}]}));
            let (ticket,_) = f.fetch();
            if case == 1 { permit.revoke(); }
            if case == 2 { f.client.forget(); }
            f.answer(ticket,if case == 3 {403} else {200},json!({"items":[
                {"type":"episode","content_id":"e","series_id":"s","season_number":2,"episode_number":3},
                {"type":"episode","content_id":"sibling","series_id":"s","season_number":2,"episode_number":4},
                {"type":"movie","content_id":"ok","title":"Different"}]}));
            match case {
                1 | 2 => assert!(rx.try_recv().is_err()),
                3 => assert!(matches!(rx.try_recv(),Ok(ShelfReply::Refused(_,ShelfKind::OnDeck)))),
                _ => assert!(matches!(rx.try_recv(),Ok(ShelfReply::Ready{kind:ShelfKind::OnDeck,rows,..})
                    if rows.len()==1 && rows[0].main=="Different")),
            }
        }
        assert!(f.io.take().is_none());
        assert_eq!(host.all("open").len(),1);
    }
}

#[test]
fn shelf_return_revalidates_edition_and_uses_the_confirmed_clock_once() {
    for case in ["success", "edition", "missing", "unreadable", "viewer", "cancel", "room", "expired", "unknown", "zero"] {
        let (mut f,play,host) = mounted();
        let (_, pick, _rx) = prepare(&mut f, &play, 11);
        let position_ms = match case { "unknown" => None, "zero" => Some(0), _ => Some(8500) };
        play.shelf(ShelfRequest::Commit { pick, position_ms, retain:None });
        let _extras = queued(&mut f);
        assert_eq!(host.all("open").len(), 2);
        assert!(play.return_offer("order-a").is_none());
        assert!(host.last("open")["returnToTitle"].is_null());
        if case == "unknown" { assert!(play.return_offer("order-b").is_none()); continue }
        let (key, label) = play.return_offer("order-b").unwrap();
        assert_eq!(key,11);
        assert!(!label.is_empty());
        let id = ShelfId {visit:12,request:1};
        let permit = ShelfPermit::default();
        let (reply,rx) = sync_channel(1);
        for stale in [key+1,key] {
            play.shelf(ShelfRequest::Return {id,key:stale,order:"order-b".into(),permit:permit.clone(),reply:reply.clone()});
            f.tasks.drain();
            if stale != key { assert!(f.io.take().is_none()); }
        }
        let (read, command) = f.operation("watch");
        assert_eq!(command["id"], "e");
        assert_eq!(command["library"], "library");
        let mut data = watch();
        data["content_id"]="e".into();
        data["series_id"]="s".into();
        match case {
            "edition" => data["versions"][0]["edition_key"]="another".into(),
            "missing" => data["versions"][0]["file_id"]=99.into(),
            "unreadable" => data["versions"][0]["unreadable"]=true.into(),
            "viewer" => play.ui.client().forget(),
            "room" => play.ui.cancel_room(),
            "cancel" => permit.revoke(),
            _ => {}
        }
        f.reply(read,json!({"ok":data}));
        if case=="expired" {
            let ShelfReply::Prepared(back)=rx.try_recv().unwrap() else { panic!("no return") };
            play.shelf(ShelfRequest::Commit {pick:back, position_ms:Some(20), retain:None});
            assert_eq!(host.all("open").len(),2);
        } else if matches!(case, "success" | "zero") {
            let ShelfReply::Prepared(back) = rx.try_recv().unwrap() else { panic!("no return") };
            for _ in 0..2 { play.shelf(ShelfRequest::Commit {pick:back, position_ms:Some(99000), retain:Some(key)}); }
            assert_eq!(host.all("open").len(),3);
            let opened = host.last("open");
            assert_eq!(opened["item"],"e");
            assert_eq!(opened["choices"]["fileId"],"8");
            assert_eq!(opened["choices"]["pinsVersion"],true);
            assert_eq!(opened["explicit"],true);
            assert_eq!(opened["returnToTitle"],true);
            assert!(play.return_offer("order-c").is_none());
            assert!(play.on().unwrap().return_origin.is_none());
            assert_eq!(opened["start"], if case == "zero" { 0.0 } else { 8.5 });
        } else {
            assert!(!matches!(rx.try_recv(),Ok(ShelfReply::Prepared(_))),"{case}");
            assert_eq!(host.all("open").len(),2);
        }
    }
}

#[test]
fn shelf_second_explicit_switch_rotates_the_key_and_keeps_only_the_live_origin() {
    for retain in [Some(1),None] {
        let (mut f,play,host,_permit,mut rx) = movie_deck();
        for (i,target) in ["b","c"].into_iter().enumerate() {
            if i==1 {
                assert_eq!(play.return_offer("order-b").unwrap().0,1);
                let (reply,next) = sync_channel(1);
                rx = next;
                play.shelf(ShelfRequest::Open { id:ShelfId { visit:2,request:1 },kind:ShelfKind::OnDeck,
                    order:"order-b".into(),permit:ShelfPermit::default(),reply });
                f.tasks.drain();
            }
            home(&mut f,"/home/layout",json!({"sections":[{"id":"cw","section_type":"continue_watching"}]}));
            home(&mut f,"/home/sections/cw/items",json!({"items":[{"type":"movie","content_id":target,"title":target}]}));
            let ShelfReply::Ready { id, revision, rows, .. } = rx.try_recv().unwrap() else { panic!("no deck") };
            let pick = ShelfPick { id, revision, key:rows[0].key };
            play.shelf(ShelfRequest::Select(pick));
            f.tasks.drain();
            let (ticket,cmd) = f.operation("watch");
            assert_eq!(cmd["id"],target);
            let mut data = watch();
            data["content_id"]=target.into();
            f.reply(ticket,json!({"ok":data}));
            assert!(matches!(rx.try_recv(),Ok(ShelfReply::Prepared(actual)) if actual==pick));
            play.shelf(ShelfRequest::Commit { pick,position_ms:Some(if i==0 {8500} else {2000}),
                retain:if i==0 {None} else {retain} });
            let _extras=queued(&mut f);
        }
        assert_eq!(play.return_offer("order-c").unwrap().0,2);
        assert!(play.return_offer("order-b").is_none());
        let (reply,rx) = sync_channel(1);
        for key in [1,2] {
            play.shelf(ShelfRequest::Return {id:ShelfId{visit:3,request:1},key,order:"order-c".into(),
                permit:ShelfPermit::default(),reply:reply.clone()});
            f.tasks.drain();
            if key==1 { assert!(f.io.take().is_none()); }
        }
        let (ticket,cmd)=f.operation("watch");
        let target=if retain.is_some() {"m"} else {"b"};
        assert_eq!(cmd["id"],target);
        let mut data=watch();
        data["content_id"]=target.into();
        f.reply(ticket,json!({"ok":data}));
        let ShelfReply::Prepared(back)=rx.try_recv().unwrap() else { panic!("no return") };
        play.shelf(ShelfRequest::Commit {pick:back, position_ms:None, retain:Some(2)});
        assert_eq!(host.all("open").len(),4);
        let opened=host.last("open");
        assert_eq!(opened["item"],target);
        assert_eq!(opened["start"],if retain.is_some() {8.5} else {2.0});
        assert!(play.return_offer("order-d").is_none());
    }
}

#[test]
fn autoplay_waits_for_the_effective_device_value_and_rejects_stale_saves() {
    use std::sync::{Arc, OnceLock};
    const KEY: &str = "playback.auto_play_next";
    for case in ["success", "lost_put", "lost_read", "unresolved", "mismatch", "viewer", "run", "room", "attempt"] {
        let (mut f, play, host) = mounted();
        let run = play.on().unwrap();
        run.autoplay.set(Some(true));
        let mut slot = Arc::new(OnceLock::new());
        let reply = Arc::downgrade(&slot);
        assert_eq!(play.autoplay("order-a"), Some(true));
        play.set_autoplay("order-b".into(), false, reply.clone());
        assert!(queued(&mut f).is_empty());
        play.set_autoplay("order-a".into(), false, reply.clone());
        play.set_autoplay("order-a".into(), false, reply);
        assert_eq!(play.autoplay("order-a"), None);
        let mut requests = queued(&mut f);
        assert_eq!(requests.len(), 1);
        let (id, Work::Fetch {method, url, body, ..}) = requests.pop().unwrap() else { panic!() };
        assert_eq!(method, "PUT");
        assert!(url.ends_with("/settings/values/playback.auto_play_next?scope=profile_device&profile_id=one&device_id=fixture"), "{url}");
        assert_eq!(body, json!({"value":false}).to_string());
        if case == "lost_put" {
            f.io.deliver(id, Reply::Http(None));
            f.tasks.drain();
        } else { f.answer(id, 200, json!({})); }
        for read in 0..=usize::from(matches!(case, "lost_read" | "unresolved")) {
            let mut reads = queued(&mut f);
            assert_eq!(reads.len(), 1, "{case}");
            let (id, Work::Fetch {method, url, ..}) = reads.pop().unwrap() else { panic!() };
            assert_eq!(method, "GET");
            assert!(url.ends_with(KEY));
            if case == "viewer" { play.ui.forget(); }
            if case == "run" { play.active.set(None); }
            if case == "room" { play.ui.cancel_room(); }
            if case == "attempt" { slot = Arc::new(OnceLock::new()); }
            if case == "unresolved" || case == "lost_read" && read == 0 {
                f.io.deliver(id, Reply::Http(None));
                f.tasks.drain();
            } else {
                f.answer(id, 200, json!({"items":[{"key":KEY,"value":case == "mismatch"}]}));
            }
        }
        assert!(queued(&mut f).is_empty());
        let updates = host.all("autoplay");
        assert!(updates[0]["enabled"].is_null());
        match case {
            "success" | "lost_put" | "lost_read" => {
                assert_eq!(play.autoplay("order-a"), Some(false), "{case}");
                assert_eq!(slot.get(), Some(&None));
                assert_eq!(updates[1]["enabled"], false);
            }
            "mismatch" | "unresolved" => {
                assert_eq!(play.autoplay("order-a"), (case == "mismatch").then_some(true));
                assert!(slot.get().is_some_and(Option::is_some));
                assert_eq!(updates.len(), if case == "mismatch" { 2 } else { 1 });
            }
            _ => {
                assert_eq!(updates.len(), 1, "{case}");
                assert_eq!(play.autoplay("order-a"), None);
                assert!(slot.get().is_none());
            }
        }
    }
}
