#![cfg(feature = "play-feed")]

use plx_data::metadata::{DolbyHdrInfo, Dovi, DvPresentation};
use plx_media::{player::test_support::capture_session_open, route};
use plx_os::devcaps::dv::DvCapability::Supported;
use plx_feed_starfish::{ffi_host::raw_no_frames_sink, payload::build_open_payload_for_mode};
use plx_plex::plex::session::DolbyVisionMode::{Auto, Off};

#[test]
fn p7load_route_to_starfish_and_retry() {
    let _guard = plx_base::testlock::serial();
    // SAFETY: this serial host test owns the synthetic sink on this thread.
    let mt = unsafe { plx_base::task::MainThread::assume() };
    let source = Dovi {
        present: true, profile: 7, level: 6, bl_compat: 6,
        el_present: true, bl_present: true, rpu_present: true, ..Dovi::NONE
    };
    let mut ps = route::PlaybackSession::default();
    let check = |ps: &route::PlaybackSession, suppress: bool, want: Option<i64>| {
        let mut open = capture_session_open(ps, 1000);
        let raw = open.hints.original_dv;
        assert!(raw.present && raw.el_present);
        assert_eq!((raw.profile, raw.bl_compat), (7, 6));
        if suppress { open.hints.suppress_dv_node = true; }
        let built = build_open_payload_for_mode(&mt, raw_no_frames_sink(), &open, false, || {})
            .expect("HEVC Load");
        let load = built.payload_c.to_str().unwrap();
        let parsed: serde_json::Value = serde_json::from_str(load).unwrap();
        let contents = &parsed["args"][0]["option"]["externalStreamingInfo"]["contents"];
        assert_eq!(contents["codec"]["video"], "H265");
        assert_eq!(contents["codec"]["audio"], "AC3");
        assert_eq!(contents.get("DolbyHdrInfo").is_some(), want.is_some());
        assert_eq!(contents["DolbyHdrInfo"]["profileId"].as_i64(), want);
        assert_eq!(load.contains("\"profileId\":7\x7d"), want == Some(7));
    };
    let install = |ps: &mut route::PlaybackSession, decision| {
        assert!(route::set_stream_declaration_decided_for_test(
            ps, "hevc", "ac3", 23.976, source, false, decision));
    };
    install(&mut ps, route::frozen_dv_decision(Off, Supported, source, "hevc"));
    check(&ps, false, None);
    // Host has no parser. The route declares 8 while demux separately checks permission.
    let mut auto = route::frozen_dv_decision(Auto, Supported, source, "hevc");
    install(&mut ps, auto);
    check(&ps, false, Some(8));
    check(&ps, true, None);
    assert!(route::withdraw_dv_presentation(&mut ps, "decoder retry"));
    check(&ps, false, None);
    // Supply the native parser's declaration without claiming host parser availability.
    auto.presentation = DvPresentation::Declare(DolbyHdrInfo {
        profile_id: 7, track_type: "single", encryption_type: "clear",
    });
    install(&mut ps, auto);
    check(&ps, false, Some(7));
    check(&ps, true, None);
    assert!(route::withdraw_dv_presentation(&mut ps, "decoder retry"));
    check(&ps, false, None);
}
