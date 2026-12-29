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
