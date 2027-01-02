use super::*;
use crate::runtime::rooms;

#[test]
fn room_invitation_is_not_submitted_after_the_viewer_changes() {
    let (mut f, play, _, _) = setup();
    let ui = &play.ui;
    ui.bind_room_player(&play);
    rooms::menu(ui, movie(), json!({}));
    ui.choose(ui.current_panel(), 1);
    for _ in 0..8 { ui.choose(ui.current_panel(), 1); }
    f.tasks.drain();
    let (request, work) = f.fetch();
    assert!(matches!(work, Work::Fetch { method:"GET", url, .. } if url.ends_with("/watch-together/capabilities")));
    ui.forget();
    f.answer(request, 200, json!({"allowed":true,"state":"available","connection_replaced":true,
        "socket_protocol":"silo.room.v2"}));
    while let Some((_, work)) = f.io.take() { assert!(matches!(work, Work::Timer(_))); }
    assert!(play.playing().is_none());
}

#[test]
fn room_proof_is_header_only_and_requires_an_ordinary_non_replayed_request() {
    use crate::runtime::client::Request;
    let (mut fixture, _, _, who) = setup();
    let result = fixture.launch(move |client| async move {
        let mut req = Request::write("POST","/watch-together/rooms/one/ws-ticket",None).without_replay();
        req.room_token = Some("private-proof".to_owned());
        client.response(&who,&req,&|| false).await.is_ok()
    });
    let (key,work) = fixture.fetch();
    let Work::Fetch{url, heads, body, ..} = work else { panic!() };
    assert!(url.ends_with("/rooms/one/ws-ticket") && body.is_empty());
    for name in ["authorization: Bearer initial","x-profile-id: one","x-profile-token: profile-one","x-room-token: private-proof"] {
        assert!(heads.lines().any(|line| line == name));
    }
    fixture.answer(key, 200, json!({}));
    assert!(result.take());
}

#[test]
fn room_proof_cannot_be_replayed_or_sent_to_another_service() {
    use crate::runtime::client::Request;
    let (mut f, _, _, who) = setup();
    let result = f.launch(move |client| async move {
        for (path, replay, proof) in [
            ("/playback/start", false, "proof"),
            ("/watch-together/rooms/one/ws-ticket", true, "proof"),
            ("/watch-together/rooms/one/ws-ticket", false, "bad\nheader"),
        ] {
            let mut req = Request::write("POST", path, None);
            req.room_token = Some(proof.into());
            req.replay_after_refresh = replay;
            assert!(client.response(&who, &req, &|| false).await.is_err());
        }
    });
    result.take();
    assert!(f.io.take().is_none());
}

const SWITCH: &str = "silo-webos-watch-together";
// Opens the hub and answers its support check.
fn open_hub(f: &mut Fixture, ui: &Ui, caps: Value) {
    rooms::hub(ui);
    let (id, _, url, _) = next_fetch(f).unwrap();
    assert!(url.ends_with("/watch-together/capabilities"));
    f.answer(id, 200, caps);
    assert!(next_fetch(f).is_none());
}

// Row 1 of the keyboard types an A; eight make a code.
fn type_code(ui: &Ui) { for _ in 0..8 { ui.choose(ui.current_panel(), 1); } }

fn next_fetch(f: &mut Fixture) -> Option<(u64, String, String, String)> {
    f.tasks.drain();
    while let Some((id, work)) = f.io.take() {
        if let Work::Fetch { method, url, body, .. } = work { return Some((id, method.to_string(), url, body)) }
    }
    None
}

fn supported() -> Value {
    json!({"allowed":true,"state":"available","connection_replaced":true,"socket_protocol":"silo.room.v2"})
}

fn notices(ui: &Ui) -> Vec<String> {
    std::iter::from_fn(||ui.take()).filter_map(|e|match e { Effect::Notice(words) => Some(words), _ => None }).collect()
}

#[test]
fn room_hub_joins_by_code_alone_and_offers_a_wrong_code_again() {
    let (mut f, play, _, _) = setup();
    let ui = &play.ui;
    ui.bind_room_player(&play);
    // A title's menu opened earlier leaves nothing behind for the hub.
    rooms::menu(ui, movie(), json!({"fileId":"7","pinsVersion":true}));
    ui.close();
    open_hub(&mut f, ui, supported());
    ui.choose(ui.current_panel(), 0);
    for _ in 0..2 {
        type_code(ui);
        let (id, ..) = next_fetch(&mut f).unwrap();
        f.answer(id, 200, supported());
        let (id, method, url, body) = next_fetch(&mut f).unwrap();
        assert!(method == "POST" && url.ends_with("/watch-together/join"));
        assert_eq!(serde_json::from_str::<Value>(&body).unwrap(), json!({"code":"AAAAAAAA"}));
        notices(ui);
        f.answer(id, 404, json!({}));
        assert!(next_fetch(&mut f).is_none());
        assert_eq!(notices(ui), ["Room not found."]);
        assert!(ui.panel_is("Join with Code"));
        assert!(play.playing().is_none());
    }
    ui.panel_back(ui.current_panel());
    assert_eq!(ui.current_panel(), 0);
    assert!(next_fetch(&mut f).is_none());
}

#[test]
fn room_hub_says_so_when_the_server_cannot_host_rooms() {
    for (status, caps) in [(200, json!({"allowed":false})), (404, json!({}))] {
        let (mut f, play, _, _) = setup();
        let ui = &play.ui;
        ui.bind_room_player(&play);
        rooms::hub(ui);
        let (id, ..) = next_fetch(&mut f).unwrap();
        notices(ui);
        f.answer(id, status, caps);
        assert!(next_fetch(&mut f).is_none(), "nothing without support");
        assert_eq!(notices(ui), ["Watch Party is not available for this profile on this server."]);
        assert_eq!(ui.current_panel(), 0);
    }
}

#[test]
fn room_hub_cancel_back_and_stale_choices_send_no_join() {
    // Cancel while checking support, Back on the hub, then Cancel while joining.
    let (mut f, play, _, _) = setup();
    let ui = &play.ui;
    ui.bind_room_player(&play);
    rooms::hub(ui);
    let (id, ..) = next_fetch(&mut f).unwrap();
    ui.choose(ui.current_panel(), 0);
    f.answer(id, 200, supported());
    assert!(next_fetch(&mut f).is_none());
    assert_eq!(ui.current_panel(), 0);
    open_hub(&mut f, ui, supported());
    ui.panel_back(ui.current_panel());
    assert_eq!(ui.current_panel(), 0);
    open_hub(&mut f, ui, supported());
    ui.choose(ui.current_panel(), 0);
    type_code(ui);
    let (id, ..) = next_fetch(&mut f).unwrap();
    ui.choose(ui.current_panel(), 0);
    f.answer(id, 200, supported());
    assert!(next_fetch(&mut f).is_none());

    // The switch or the viewer changes under the open hub or keyboard.
    for keyboard in [false, true] {
        for forget in [false, true] {
            let (mut f, play, _, _) = setup();
            let ui = &play.ui;
            ui.bind_room_player(&play);
            open_hub(&mut f, ui, supported());
            if keyboard { ui.choose(ui.current_panel(), 0) }
            let panel = ui.current_panel();
            if forget { ui.forget() } else { ui.saved().store.borrow_mut().set(SWITCH.into(), "0".into()) }
            if keyboard { for _ in 0..8 { ui.choose(ui.current_panel(), 1); } } else { ui.choose(panel, 0) }
            assert!(next_fetch(&mut f).is_none(), "keyboard {keyboard} forget {forget}");
        }
    }
}

#[test]
fn room_hub_starts_a_party_only_when_it_can_be_filled_and_is_still_allowed() {
    let filling = || { let mut caps = supported(); caps["staged_selection"] = true.into(); caps };
    let movies = json!({"items":[{"content_id":"m2","type":"movie","title":"Second"}]});
    // Without staged selection there is only Join, so the first row opens the keyboard.
    let (mut f, play, _, _) = setup();
    let ui = &play.ui;
    ui.bind_room_player(&play);
    open_hub(&mut f, ui, supported());
    ui.choose(ui.current_panel(), 0);
    assert!(ui.panel_is("Join with Code"));

    for (list, off, creates) in [(json!({"items":[]}), false, false), (movies.clone(), true, false), (movies, false, true)] {
        let (mut f, play, _, _) = setup();
        let ui = &play.ui;
        ui.bind_room_player(&play);
        open_hub(&mut f, ui, filling());
        ui.choose(ui.current_panel(), 0);
        let (id, ..) = next_fetch(&mut f).unwrap();
        f.answer(id, 200, filling());
        let mut next = next_fetch(&mut f).unwrap();
        while !next.2.contains("/catalog") {
            f.answer(next.0, 200, json!({}));
            next = next_fetch(&mut f).unwrap();
        }
        if off { ui.saved().store.borrow_mut().set(SWITCH.into(), "0".into()) }
        f.answer(next.0, 200, list);
        let made = next_fetch(&mut f);
        assert_eq!(made.is_some(), creates);
        if let Some((_, method, url, body)) = made {
            assert!(method == "POST" && url.ends_with("/watch-together/rooms"));
            assert_eq!(serde_json::from_str::<Value>(&body).unwrap()["selection_mode"], "host_pick");
        }
    }
}

#[test]
fn room_hub_never_replaces_an_open_panel() {
    let (_f, play, _, _) = setup();
    let ui = &play.ui;
    ui.bind_room_player(&play);
    let lobby = ui.panel(json!({"title":"Watch Together","lines":[{"label":"Leave Room"}]}), |_|{}, None);
    rooms::hub(ui);
    assert_eq!(ui.current_panel(), lobby);
}

#[test]
fn room_hub_is_in_the_profile_menu_only_for_an_offered_viewer() {
    for (child, off) in [(false, false), (true, false), (false, true)] {
        let mut fields = viewer();
        fields["profileIsChild"] = child.into();
        let f = Fixture::new(fields);
        if off { f.saved.store.borrow_mut().set(SWITCH.into(), "0".into()) }
        let (_other, play, _, _) = setup();
        let ui = Ui::fixture(&f);
        ui.bind_room_player(&play);
        let app = crate::runtime::browse::Browse::new(ui.clone());
        app.bar();
        let mut menu = Value::Null;
        while let Some(effect) = ui.take() {
            if let Effect::Page(name, _, data) = effect { if name == "bar" { menu = data["menu"][0].clone() } }
        }
        let listed = menu.as_array().unwrap().iter().any(|row|row["call"] == "openWatchTogether");
        assert_eq!(listed, !child && !off, "child {child} off {off}");
        assert!(app.action("openWatchTogether", &[]));
        assert_eq!(ui.panel_is("Watch Together"), !child && !off, "child {child} off {off}");
    }
}
