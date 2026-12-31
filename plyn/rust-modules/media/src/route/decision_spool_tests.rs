use super::*;
use crate::route::receiver::ReceiverWithdrawal;
use crate::route::silo;
use crate::spool::OnForTest;
use plx_os::devcaps::Caps;
use plx_os::tv::sound::{EarcRouteSpyGuard, EarcRouteStatus, KadpSeamSpyGuard, PollMock, ReceiverOffer, StartMock, WatchSpyGuard};
use plx_playback_contract::feed::ReceiverAudioPlan;
use spool_handoff::{Command, Order};

/// The example's TrueHD and AC-3, both English, with a Profile 7 picture.
fn order() -> Order {
    match serde_json::from_str(include_str!("../../../../../handoff/examples/order.json")).unwrap() {
        Command::Play { order } => *order,
        _ => panic!("the example plays something"),
    }
}

/// A television with an amp on `output`, as far as the player can tell.
struct Room {
    watch: WatchSpyGuard,
    _node: EarcRouteSpyGuard,
    _seam: KadpSeamSpyGuard,
    _on: OnForTest,
}

impl Room {
    fn new(output: &'static str, node: EarcRouteStatus) -> Room {
        reset_in_flight_watch_for_test();
        Room {
            watch: WatchSpyGuard::install(StartMock::Active(output), PollMock::Unchanged),
            _node: EarcRouteSpyGuard::install(node),
            _seam: KadpSeamSpyGuard::install(true),
            _on: OnForTest::new(),
        }
    }
}

const READY: EarcRouteStatus = EarcRouteStatus::Ready { params_verified: true };

fn both() -> Link {
    Link { output: Output::Earc, pass_through: true, true_hd: 8, dts_hd: 8, ac3_51: false }
}

/// The answer to `setting`, worked out as in the menus.
fn keeper(setting: Passthrough) -> SoundKeeper {
    let mut keeper = SoundKeeper { offer: || ReceiverOffer::DtsCoreAndHbr, read: both, ..SoundKeeper::default() };
    keeper.follow(setting);
    settle(&mut keeper);
    keeper
}

fn settle(keeper: &mut SoundKeeper) {
    for _ in 0..2_000 {
        keeper.frame();
        if keeper.asked.is_none() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    panic!("the television never answered");
}

fn play(order: &Order) -> PlaybackSession {
    play_on(&keeper(Passthrough::Auto), Caps::assumed(), order)
}

fn play_on(keeper: &SoundKeeper, caps: Caps, order: &Order) -> PlaybackSession {
    let mut ps = PlaybackSession::default();
    reset_player_control_for_test(&ps);
    let mut meta = plx_data::stores::metadata::MetadataStore::default();
    let caps = std::sync::Arc::new(caps.with_app_lossy_as_last_resort());
    let television = silo::Television {
        caps: &keeper.caps(&caps),
        dolby_vision: plx_os::devcaps::dv::DvCapability::Supported,
        dolby_vision_mode: Default::default(),
    };
    let plan = silo::plan(order, &television);
    assert!(play_order(&mut ps, &mut meta, caps, keeper, plan, "", "", 0));
    let landing = take_landing_for_test().expect("the order lands at once");
    super::super::test_support::apply_plan(&mut ps, landing.plan, &landing.rk);
    ps
}

fn hbr(output: &str) -> ReceiverAudioPlan {
    ReceiverAudioPlan::HbrTrueHd { output: output.into() }
}

#[test]
fn truehd_goes_to_the_receiver_whole_beside_a_profile_7_picture() {
    let _serial = plx_base::testlock::serial();
    let _room = Room::new("external_arc", READY);
    let ps = play(&order());
    assert_eq!(receiver_plan(&ps), hbr("external_arc"));
    assert_eq!((stream_acodec(&ps).as_str(), stream_pcm(&ps)), ("truehd", None), "nothing decodes it here");
    assert!(ps.src_dovi.profile == 7 && ps.src_dovi.el_present);
}

#[test]
fn dts_hd_goes_to_the_receiver_whole() {
    let _serial = plx_base::testlock::serial();
    let _room = Room::new("external_arc", READY);
    assert_eq!(receiver_plan(&play(&with("dts", "ma"))), hbr_dts());
}

#[test]
fn dts_hd_ma_aliases_keep_the_same_feed_carrier_without_a_profile() {
    let _serial = plx_base::testlock::serial();
    let _room = Room::new("external_arc", READY);
    for codec in ["dtsma", "DTS_HD_MA", "dts-hd-ma"] {
        let film = with(codec, "");
        assert_eq!(receiver_plan(&play(&film)), hbr_dts(), "{codec}");
    }
}

#[test]
fn dts_hd_ma_aliases_respect_the_receiver_and_decoded_fallback() {
    let _serial = plx_base::testlock::serial();
    for (output, node, receiver) in [("tv_speaker", READY, true),
        ("external_arc", EarcRouteStatus::NodeInvalid("missing".into()), true), ("external_arc", READY, false)] {
        let _room = Room::new(output, node);
        // A connected eARC device can advertise TrueHD without accepting DTS-HD.
        let mut k = SoundKeeper { offer: || ReceiverOffer::DtsCoreAndHbr, read: if receiver { both } else { || Link { dts_hd: 0, ..both() } }, ..SoundKeeper::default() };
        k.follow(Passthrough::Auto);
        settle(&mut k);
        for codec in ["dtsma", "DTS_HD_MA", "dts-hd-ma"] {
            let mut film = with(codec, "");
            film.audio.truncate(1);
            let ps = play_on(&k, Caps::assumed(), &film);
            assert_eq!(receiver_plan(&ps), ReceiverAudioPlan::Standard, "{output} {codec}");
            assert_eq!(stream_pcm(&ps), Some(Ok(PcmFormat::STEREO_48K)), "{output} {codec}");
        }
    }
}

/// The example with this sound in the TrueHD's place.
fn with(codec: &str, profile: &str) -> Order {
    let mut order = order();
    let sound = &mut order.audio[0];
    (sound.codec, sound.profile, sound.sample_rate) = (codec.into(), profile.into(), 48_000);
    order
}

fn hbr_dts() -> ReceiverAudioPlan {
    ReceiverAudioPlan::HbrDts { output: "external_arc".into() }
}

#[test]
fn every_film_after_the_first_has_the_same_answer() {
    let _serial = plx_base::testlock::serial();
    let room = Room::new("external_arc", READY);
    let keeper = keeper(Passthrough::Auto);
    let first = play_on(&keeper, Caps::assumed(), &with("eac3", ""));
    assert_eq!((receiver_plan(&first), stream_acodec(&first).as_str()), (ReceiverAudioPlan::Standard, "eac3"));
    let mut second = play_on(&keeper, Caps::assumed(), &with("dts", "ma"));
    assert_eq!((receiver_plan(&second), stream_acodec(&second).as_str()), (hbr_dts(), "dts"));
    clear_player_plan(&mut second);
    assert_eq!(receiver_plan(&play_on(&keeper, Caps::assumed(), &order())), hbr("external_arc"));
    assert_eq!(room.watch.counts(), (1, 0), "asked once, and no film ends the watch");
}

/// Ends what a film had, as the player does when it stops.
fn clear_player_plan(ps: &mut PlaybackSession) {
    let _ = step_receiver(ps, crate::route::receiver::ReceiverEvent::Reset);
}

#[test]
fn each_setting_decides_what_goes_out_whole() {
    let _serial = plx_base::testlock::serial();
    let films = [with("dts", "ma"), with("truehd", "")];
    let plans = |setting| {
        let keeper = keeper(setting);
        films.each_ref().map(|film| receiver_plan(&play_on(&keeper, Caps::assumed(), film)).label())
    };
    {
        let room = Room::new("external_arc", READY);
        assert_eq!(plans(Passthrough::Off), ["standard", "standard"]);
        assert_eq!(room.watch.counts(), (0, 0));
        assert_eq!(plans(Passthrough::Auto), ["hbr_dts", "hbr_truehd"]);
        assert_eq!(plans(Passthrough::Dts), ["hbr_dts", "standard"]);
        assert_eq!(plans(Passthrough::DtsTrueHd), ["hbr_dts", "hbr_truehd"]);
        assert_eq!(room.watch.counts().0, 3, "every receiver mode checks the live output");
    }
    let room = Room::new("tv_speaker", EarcRouteStatus::NodeInvalid("missing".into()));
    assert_eq!(plans(Passthrough::Auto), ["standard", "standard"]);
    assert_eq!(plans(Passthrough::Dts), ["standard", "standard"]);
    assert_eq!(plans(Passthrough::DtsTrueHd), ["standard", "standard"]);
    assert_eq!(room.watch.counts().0, 3);
}

#[test]
fn a_play_never_waits_for_the_answer() {
    let _serial = plx_base::testlock::serial();
    let room = Room::new("external_arc", READY);
    let plan = |keeper: &SoundKeeper| receiver_plan(&play_on(keeper, Caps::assumed(), &order()));
    let mut keeper = SoundKeeper { offer: || ReceiverOffer::DtsCoreAndHbr, read: both, ..SoundKeeper::default() };
    keeper.follow(Passthrough::Auto);
    assert_eq!(plan(&keeper), ReceiverAudioPlan::Standard, "what the television plays itself");
    settle(&mut keeper);
    assert_eq!(plan(&keeper), hbr("external_arc"));
    keeper.refresh();
    assert_eq!(plan(&keeper), ReceiverAudioPlan::Standard, "the previous subscription has retired");
    settle(&mut keeper);
    assert_eq!(plan(&keeper), hbr("external_arc"));
    keeper.follow(Passthrough::Auto);
    assert!(keeper.asked.is_none(), "nothing changed");
    assert_eq!(room.watch.counts().0, 2);
    // Missing feedback cannot revive the old watch, even for one frame.
    drop(room);
    let mut room = Room::new("external_arc", READY);
    room.watch = WatchSpyGuard::install(StartMock::Unavailable, PollMock::Unchanged);
    keeper.refresh();
    settle(&mut keeper);
    assert_eq!(plan(&keeper), ReceiverAudioPlan::Standard);
    assert!(keeper.sound.watch.is_none());
}

#[test]
fn replacement_never_borrows_optical_or_hbr_from_a_retired_watch() {
    let _serial = plx_base::testlock::serial();
    let movie = with("dts", "ma");
    for (setting, old) in [(Passthrough::Auto, "external_optical"), (Passthrough::Dts, "external_arc")] {
        let room = Room::new(old, READY);
        let mut k = keeper(setting);
        assert_eq!(receiver_plan(&play_on(&k, Caps::assumed(), &movie)).is_passthrough(),
            setting == Passthrough::Dts, "optical has no verified receiver capability list");
        k.refresh();
        assert_eq!(receiver_plan(&play_on(&k, Caps::assumed(), &movie)), ReceiverAudioPlan::Standard);
        if setting == Passthrough::Dts {
            assert_eq!(k.audio_start(&movie, 0), AudioStart::Probing);
        }
        settle(&mut k);
        assert_eq!(room.watch.counts().0, 2);
        for answer in [Some(sound::WatchStart::Unavailable), Some(sound::WatchStart::Disconnected), None] {
            let (tx, rx) = sync_channel(1);
            if let Some(result) = answer { tx.send(Err(result)).unwrap(); }
            drop(tx);
            k.asked = Some(rx);
            k.frame();
            assert_eq!(receiver_plan(&play_on(&k, Caps::assumed(), &movie)), ReceiverAudioPlan::Standard);
            if setting == Passthrough::Dts {
                assert_eq!(k.audio_start(&movie, 0), AudioStart::Unavailable);
            }
            k.refresh();
            settle(&mut k);
        }
    }
}

#[test]
fn a_queued_change_supersedes_the_first_watch_answer_before_play() {
    let _serial = plx_base::testlock::serial();
    let movie = with("dts", "ma");
    for (setting, first, next) in [
        (Passthrough::Auto, "external_optical", PollMock::Active("external_arc")),
        (Passthrough::Dts, "external_arc", PollMock::Disconnected),
        (Passthrough::Dts, "external_arc", PollMock::Refused),
    ] {
        let room = Room::new(first, if setting == Passthrough::Auto {
            EarcRouteStatus::NodeInvalid("missing".into())
        } else { READY });
        room.watch.set_poll(next);
        let k = keeper(setting);
        assert_eq!(receiver_plan(&play_on(&k, Caps::assumed(), &movie)), ReceiverAudioPlan::Standard);
        if setting == Passthrough::Dts {
            assert_eq!(k.audio_start(&movie, 0), AudioStart::Unavailable);
        }
    }
}

#[test]
fn a_menu_probe_can_finish_after_play_while_the_menu_is_hidden() {
    let _serial = plx_base::testlock::serial();
    let _room = Room::new("external_arc", EarcRouteStatus::NodeInvalid("missing".into()));
    let mut k = keeper(Passthrough::Dts);
    let (tx, rx) = sync_channel(1);
    k.sound.pending_hbr = Some(rx);
    let movie = with("dts", "ma");
    assert_eq!(k.audio_start(&movie, 0), AudioStart::Probing);
    tx.send((true, both())).unwrap();
    k.frame();
    assert_eq!(k.audio_start(&movie, 100), AudioStart::Ready);
}

#[test]
fn an_amp_that_goes_is_news_for_the_film_and_for_the_next_one() {
    use plx_os::tv::sound::WatchStatus;
    let _serial = plx_base::testlock::serial();
    let room = Room::new("external_arc", READY);
    let mut keeper = keeper(Passthrough::Auto);
    let film = play_on(&keeper, Caps::assumed(), &order());
    assert!(receiver_watch_active(&film));
    keeper.frame();
    assert_eq!(receiver_news(), WatchStatus::Unchanged, "the answer it started with is no news");
    room.watch.set_poll(PollMock::Active("tv_speaker"));
    keeper.frame();
    assert_eq!(receiver_news(), WatchStatus::Active("tv_speaker".into()));
    assert_eq!(receiver_news(), WatchStatus::Unchanged);
    assert_eq!(receiver_plan(&play_on(&keeper, Caps::assumed(), &order())), ReceiverAudioPlan::Standard);
    room.watch.set_poll(PollMock::Active("external_arc"));
    keeper.frame();
    assert_eq!(receiver_plan(&play_on(&keeper, Caps::assumed(), &order())), ReceiverAudioPlan::Standard);
    keeper.follow(Passthrough::Auto);
    settle(&mut keeper);
    assert_eq!(receiver_plan(&play_on(&keeper, Caps::assumed(), &order())), hbr("external_arc"), "it is back");
    room.watch.set_poll(PollMock::Disconnected);
    keeper.frame();
    assert_eq!(receiver_plan(&play_on(&keeper, Caps::assumed(), &order())), ReceiverAudioPlan::Standard);
}

#[test]
fn play_discards_an_unfinished_menu_query_and_rejects_its_late_reply() {
    let _serial = plx_base::testlock::serial();
    let _room = Room::new("external_arc", READY);
    let mut k = keeper(Passthrough::Auto);
    let (old, pending) = sync_channel(1);
    k.asked = Some(pending);
    k.read = || Link { pass_through: false, ..both() };
    k.prepare(&order());
    assert!(old.send(Ok(Sound { link: both(), ..Default::default() })).is_err());
    settle(&mut k);
    assert_eq!(receiver_plan(&play_on(&k, Caps::assumed(), &order())), ReceiverAudioPlan::Standard);
}

#[test]
fn changing_the_arc_alias_or_receiver_retires_the_sessions_evidence() {
    let _serial = plx_base::testlock::serial();
    let room = Room::new("external_arc", READY);
    for next in [both(), Link { dts_hd: 6, ..both() }, Link { pass_through: false, ..both() },
        Link { true_hd: 0, ..both() }, Link::default()] {
        let mut k = keeper(Passthrough::Auto);
        let ps = play_on(&k, Caps::assumed(), &order());
        assert!(receiver_hbr_admitted(&ps));
        assert!(!receiver_link_changed(&ps, "external_arc"));
        assert!(receiver_link_changed(&ps,"external_arc_bno"));
        let (send, receive) = sync_channel(1);
        send.send(next).unwrap();
        let now = Instant::now();
        k.sound.sample = Some((now + Duration::from_secs(1), receive));
        k.monitor(now);
        k.frame();
        assert_eq!(k.sound.admission.hbr, next == both());
        assert_eq!(receiver_news(), if next == both() { sound::WatchStatus::Unchanged }
            else { sound::WatchStatus::Disconnected });
    }
    let mut k = keeper(Passthrough::Auto);
    let _ps = play_on(&k, Caps::assumed(), &order());
    room.watch.set_poll(PollMock::Active("external_arc_bno"));
    k.frame();
    assert!(!k.sound.admission.hbr && !k.sound.link.ready());
    assert_eq!(receiver_news(), sound::WatchStatus::Active("external_arc_bno".into()));
}

#[test]
fn a_stalled_receiver_sample_disables_admission_without_blocking_a_frame() {
    let _serial = plx_base::testlock::serial();
    let _room = Room::new("external_arc", READY);
    let mut k = keeper(Passthrough::DtsTrueHd);
    let (_send, receive) = sync_channel(1);
    let now = Instant::now();
    k.sound.sample = Some((now + Duration::from_millis(750),receive));
    k.monitor(now);
    assert!(k.sound.admission.hbr);
    k.monitor(now + Duration::from_millis(751));
    assert!(!k.sound.admission.hbr);
    assert_eq!(k.audio_start(&order(),0),AudioStart::Unavailable);
}

#[test]
fn each_order_rechecks_the_current_receiver_and_respects_channel_limits() {
    let _serial = plx_base::testlock::serial();
    let _room = Room::new("external_arc", READY);
    let dts = with("dts", "ma");
    let mut k = keeper(Passthrough::Auto);
    let plan = |k: &SoundKeeper, film: &Order| receiver_plan(&play_on(k, Caps::assumed(), film));
    assert_eq!(plan(&k, &dts), hbr_dts());
    k.read = || Link { dts_hd: 0, ..both() };
    k.prepare(&dts);
    assert_eq!(k.audio_start(&dts, 0), AudioStart::Probing);
    assert_eq!(k.audio_start(&dts, 500), AudioStart::Ready);
    assert_eq!(plan(&k, &dts), ReceiverAudioPlan::Standard);
    settle(&mut k);
    assert_eq!(plan(&k, &dts), ReceiverAudioPlan::Standard);
    assert_eq!(plan(&k, &order()), hbr("external_arc"));
    k.read = || Link { true_hd: 0, dts_hd: 6, ..both() };
    k.prepare(&dts);
    settle(&mut k);
    assert_eq!(plan(&k, &order()), ReceiverAudioPlan::Standard);
    let mut six = with("dts", "ma");
    six.audio[0].channels = 6;
    assert_eq!(plan(&k, &six), hbr_dts());
    six.audio[0].channels = 8;
    assert_eq!(plan(&k, &six), ReceiverAudioPlan::Standard);
    k.follow(Passthrough::DtsTrueHd);
    settle(&mut k);
    assert_eq!(k.audio_start(&six, 0), AudioStart::Unavailable);
    assert_eq!(k.audio_start(&order(), 0), AudioStart::Unavailable);
    k.read = Link::default;
    k.prepare(&dts);
    settle(&mut k);
    assert_eq!(k.audio_start(&dts, 0), AudioStart::Unavailable);
    assert_eq!(k.setting, Some(Passthrough::DtsTrueHd));
}

#[test]
fn mel_declares_a_single_layer_and_only_fel_can_override_an_unknown_panel() {
    use plx_os::devcaps::dv::DvCapability::{Supported, Unknown, Unsupported};
    use spool_handoff::Layer;
    let _serial = plx_base::testlock::serial();
    let _room = Room::new("external_arc", READY);
    let sound = keeper(Passthrough::Auto);
    let caps = sound.caps(&Caps::assumed());
    let plan = |film: &Order, dolby_vision| silo::plan(film, &silo::Television {
        caps: &caps, dolby_vision, dolby_vision_mode: Default::default(),
    }).dv_decision;
    let mut film = order();
    film.try_fel = true;
    film.local_p81 = true;
    film.video.dolby_vision.as_mut().unwrap().layer = Some(Layer::Mel);
    let declared = plan(&film, Supported).presentation.declared().unwrap();
    assert_eq!(declared.profile_id, 8);
    assert_eq!(declared.track_type, "single");
    assert_eq!(picture_lost(&film), None);
    assert!(plan(&film, Unknown).presentation.declared().is_none());
    film.video.dolby_vision.as_mut().unwrap().layer = Some(Layer::Fel);
    film.local_p81 = false;
    let attempted = plan(&film, Unknown);
    assert_eq!(attempted.capability, Unknown);
    assert!(attempted.presentation.declared().is_some());
    assert!(plan(&film, Unsupported).presentation.declared().is_none());
    film.try_fel = false;
    assert!(plan(&film, Unknown).presentation.declared().is_none());
}

#[test]
fn every_loss_is_named_and_a_change_that_loses_nothing_is_silent() {
    let _serial = plx_base::testlock::serial();
    let _room = Room::new("external_arc", READY);
    let said = |setting, order: &Order, refused: bool| {
        let keeper = keeper(setting);
        // A read codec table admits PCM. The unread-table baseline refuses
        // FLAC before playback, which cannot exercise a quality notice.
        let mut caps = Caps::assumed();
        caps.audio.push_str(",flac,alac");
        for codec in ["flac", "alac"] {
            caps.audio_channels.insert(codec.into(), plx_os::devcaps::PCM_MAX_CHANNELS);
        }
        let mut ps = play_on(&keeper, caps, order);
        if matches!(order.audio[0].codec.as_str(), "flac" | "alac") {
            let pcm = stream_pcm(&ps).expect("PCM selected").expect("valid PCM");
            assert_eq!(pcm.source_rate, order.audio[0].sample_rate);
            assert_eq!((pcm.channels, pcm.sample_rate, pcm.bits), (2, 48_000, 32));
        }
        if refused { withdraw_receiver(&mut ps, "HBR earc_route lease refused"); }
        quality_lost(&ps, order, &keeper, true)
    };
    let alone = |mut order: Order| { order.audio.truncate(1); order };
    let hd = alone(with("dts", "ma"));
    let width = layout(hd.audio[0].channels);
    for setting in [Passthrough::Auto, Passthrough::Dts, Passthrough::DtsTrueHd] {
        assert_eq!(said(setting, &hd, false), None, "sent whole");
        assert_eq!(said(setting, &hd, true), Some(format!("DTS-HD is playing in stereo, not {width}.")), "{setting:?}");
        let words = said(setting, &order(), setting != Passthrough::Dts).expect("another track is a loss on every setting");
        assert!(words.starts_with("TrueHD") && words.contains("can’t play on this setup. You’re hearing Dolby Digital"), "{words}");
    }
    assert_eq!(said(Passthrough::Off, &hd, false), None, "the viewer chose it");

    let flac = |channels, rate| {
        let mut film = alone(with("flac", ""));
        film.audio[0].atmos = false; // The example starts as TrueHD Atmos.
        (film.audio[0].channels, film.audio[0].sample_rate) = (channels, rate);
        film
    };
    assert_eq!(said(Passthrough::Auto, &flac(2, 48_000), false), None, "FLAC to PCM is exact");
    let mut alac = flac(2, 48_000);
    alac.audio[0].codec = "alac".into();
    assert_eq!(said(Passthrough::Auto, &alac, false), None, "ALAC to PCM is exact");
    let hires = said(Passthrough::Auto, &flac(2, 96_000), false).expect("a lower rate is a loss");
    assert_eq!(hires, "FLAC is playing at 48 kHz, not 96 kHz.");

    let mut atmos = alone(order());
    atmos.audio[0].channels = 2;
    assert_eq!(said(Passthrough::Dts, &atmos, false).as_deref(),
        Some("TrueHD Atmos is playing as stereo without Atmos."), "object loss even at unchanged width and rate");

    let mut lesser = flac(2, 48_000);
    lesser.picture_notice = Some("This title has Dolby Vision. You’re watching in HDR10.".into());
    assert_eq!(said(Passthrough::Off, &lesser, false), lesser.picture_notice);

    use spool_handoff::Layer;
    let mut film = order();
    film.local_p81 = true;
    for (layer, loses) in [(Some(Layer::Mel), false), (Some(Layer::Fel), true), (None, true)] {
        film.video.dolby_vision.as_mut().unwrap().layer = layer;
        assert_eq!(picture_lost(&film).is_some(), loses, "{layer:?}");
    }
}

#[test]
fn plain_dts_is_left_to_the_televisions_own_player() {
    let _serial = plx_base::testlock::serial();
    let _room = Room::new("external_arc", READY);
    let mut restored = Caps::assumed();
    restored.audio.push_str(",dts");
    restored.audio_channels.insert("dts".into(), 6);
    let mut order = with("dts", "");
    order.audio.truncate(1);
    for setting in [Passthrough::Auto, Passthrough::Dts, Passthrough::DtsTrueHd] {
        let keeper = keeper(setting);
        let ps = play_on(&keeper, restored.clone(), &order);
        assert_eq!((receiver_plan(&ps), stream_pcm(&ps)), (ReceiverAudioPlan::Standard, None), "{setting:?}: a television with DTS");
        assert_eq!(stream_surround(&ps), None, "{setting:?}: native DTS");

        // Exercise the competing encoder with both Dolby Digital and the
        // restored TV decoder explicitly available on the same setup.
        let mut both = restored.clone();
        both.dts_restored = true;
        both.audio.push_str(",ac3");
        both.audio_channels.insert("ac3".into(), 6);
        let mut keeper = keeper;
        keeper.sound.link.ac3_51 = true;
        let mut plain = order.clone();
        plain.audio[0].channels = 6;
        let native = play_on(&keeper, both, &plain);
        assert_eq!(stream_acodec(&native), "dts");
        assert_eq!(stream_pcm(&native), None);
        assert_eq!(stream_surround(&native), None, "{setting:?}: DTS Enabler owns plain DTS");
        keeper.sound.link.ac3_51 = false;
        let ps = play_on(&keeper, Caps::assumed(), &order);
        assert_eq!((receiver_plan(&ps), stream_pcm(&ps)), (ReceiverAudioPlan::Standard, Some(Ok(PcmFormat::STEREO_48K))), "{setting:?}: one without");
    }
}

#[test]
fn nothing_raw_leaves_without_a_receiver_that_is_ready() {
    let _serial = plx_base::testlock::serial();
    let missing = || EarcRouteStatus::NodeInvalid("missing".into());
    let wrong = EarcRouteStatus::WrongParams { param: "es_ch", expected: "8", actual: "2".into() };
    for (output, node) in [("external_arc", missing()), ("external_arc", wrong), ("tv_speaker", READY),
        ("tv_speaker_optical_arc", READY), ("external_optical", READY)] {
        let _room = Room::new(output, node);
        let ps = play(&order());
        assert_eq!((receiver_plan(&ps), stream_acodec(&ps).as_str()), (ReceiverAudioPlan::Standard, "ac3"), "{output}");
    }
}

#[test]
fn an_explicit_original_decodes_the_selected_track_with_or_without_a_receiver_at_start() {
    let _serial = plx_base::testlock::serial();
    let mut movie = order();
    movie.keep_audio = true;
    movie.selected_audio = Some("a1".into());
    {
        let _room = Room::new("tv_speaker", READY);
        let ps = play_on(&keeper(Passthrough::Off), Caps::assumed(), &movie);
        assert_eq!(stream_acodec(&ps), "truehd");
        assert_eq!(stream_pcm(&ps), Some(Ok(PcmFormat::STEREO_48K)));
        assert_eq!(silo::audio_name(&movie, cur_audio_sid(&ps)).as_deref(), Some("a1"));
    }
    let _room = Room::new("external_arc", READY);
    let mut ps = play(&movie);
    preserve_active_mix(&mut ps);
    assert_eq!(receiver_plan(&ps), hbr("external_arc"));
    assert_eq!(withdraw_receiver(&mut ps, "switched to tv_speaker"), ReceiverWithdrawal::ReloadStandard);
    assert_eq!(stream_acodec(&ps), "truehd");
    assert_eq!(stream_pcm(&ps), Some(Ok(PcmFormat::STEREO_48K)));
    assert_eq!(silo::audio_name(&movie, cur_audio_sid(&ps)).as_deref(), Some("a1"));
}

#[test]
fn a_film_that_loses_its_receiver_goes_on_with_what_the_television_plays() {
    let _serial = plx_base::testlock::serial();
    let _room = Room::new("external_arc", READY);
    let mut ps = play(&order());
    assert_eq!(withdraw_receiver(&mut ps, "switched to tv_speaker"), ReceiverWithdrawal::ReloadStandard);
    assert_eq!((receiver_plan(&ps), stream_acodec(&ps).as_str()), (ReceiverAudioPlan::Standard, "ac3"));
    assert_eq!((ps.readout().audio_choice(), stream_pcm(&ps)), (1, None));
    assert_eq!(silo::audio_name(&order(), cur_audio_sid(&ps)).as_deref(), Some("a2"), "the web app hears of it");

    let mut alone = order();
    alone.audio.truncate(1);
    let mut ps = play(&alone);
    assert_eq!(receiver_plan(&ps), hbr("external_arc"));
    assert_eq!(withdraw_receiver(&mut ps, "switched to tv_speaker"), ReceiverWithdrawal::ReloadStandard, "never a server");
    assert_eq!((receiver_plan(&ps), stream_acodec(&ps).as_str()), (ReceiverAudioPlan::Standard, "truehd"));
    assert_eq!(stream_pcm(&ps), Some(Ok(PcmFormat::STEREO_48K)), "decoded in here");
}

#[test]
fn a_refusal_says_why_in_our_own_words() {
    let _serial = plx_base::testlock::serial();
    let _room = Room::new("tv_speaker", READY);
    let said = |order: &Order| {
        let mut ps = play(order);
        crate::player::observe_failure(&mut ps, crate::player::FailureTrigger::NONE, 1);
        failure(&ps).map(|f| f.shape().readout.to_owned())
    };
    assert_eq!(said(&order()), None);
    let mut hls = order();
    hls.delivery = spool_handoff::Delivery::Hls;
    assert_eq!(said(&hls).as_deref(), Some("Unsupported HLS stream."));
    let mut vc1 = order();
    vc1.video.codec = "vc1".into();
    assert_eq!(said(&vc1).as_deref(), Some("This TV can't play this picture format."));
}

#[test]
fn forced_live_picks_require_the_exact_carrier_before_track_memory_changes() {
    let _serial = plx_base::testlock::serial();
    for mode in [Passthrough::Dts, Passthrough::DtsTrueHd] {
        for ready in [true, false] {
            let _room = Room::new("external_arc", if ready { READY } else {
                EarcRouteStatus::NodeInvalid("missing".into())
            });
            let k = keeper(mode);
            let mut film = with("dts", "DTS");
            film.selected_audio = Some(film.audio[1].id.clone());
            let mut ps = play_on(&k, Caps::assumed(), &film);
            let before = ps.cur_audio.clone().expect("AC-3 control");
            assert_eq!(before.codec,"ac3");
            assert!(!requires_normal_receiver_speed(&ps));
            let mut pick = before.clone();
            pick.sid += 1;
            pick.codec = "dts".into();
            pick.sample_rate = 48_000;
            pick.channels = 6;
            pick.dts_extension = false;
            assert!(carrier_allows_pick(&ps,"dts",6,48_000,false), "plain DTS plays without a carrier");
            pick.dts_extension = true;
            pick.sample_rate = 44_100;
            assert!(!commit_audio_selection(&mut ps,pick));
            assert_eq!(ps.cur_audio.as_ref(),Some(&before));
            assert!(!carrier_allows_pick(&ps,"dts",6,44_100,true));
            assert_eq!(carrier_allows_pick(&ps,"dts",6,48_000,true),ready);
            assert_eq!(carrier_allows_pick(&ps,"truehd",8,48_000,false),ready || mode == Passthrough::Dts);
            assert!(carrier_allows_pick(&ps,"ac3",6,48_000,false));
            ps.accept_requested_rate(1250);
            assert!(!carrier_allows_pick(&ps,"dts",6,48_000,true));
            ps.accept_requested_rate(plx_playback_contract::RATE_NORMAL);
            assert_eq!(carrier_allows_pick(&ps,"dts",6,48_000,true),ready);
            if ready {
                let active = play_on(&k,Caps::assumed(),&with("dts","ma"));
                assert!(requires_normal_receiver_speed(&active));
                assert!(crate::player::speed_offer(&active).is_empty());
            }
        }
    }
}

#[test]
fn a_track_asked_for_in_the_middle_uses_the_specific_mix() {
    use silo::MixRequest::{Compatible, Exact};
    let _serial = plx_base::testlock::serial();
    let mut order = order();
    order.audio.push(spool_handoff::Audio { id: "a3".into(), ordinal: 2, codec: "truehd".into(), channels: 6, language: "de".into(), ..Default::default() });
    let asked = |ps: &PlaybackSession, name: &str, request| {
        let item = silo::plan(&order, &silo::Television { caps: &ps.attempt_caps(), dolby_vision: plx_os::devcaps::dv::DvCapability::Supported, dolby_vision_mode: Default::default() }).playing.unwrap();
        silo::audio_name(&order, silo::sound_to_play(ps, &order, &item, name, request)?)
    };
    {
        let _room = Room::new("tv_speaker", READY);
        let ps = play(&order);
        assert_eq!(asked(&ps, "a1", Exact).as_deref(), Some("a1"), "decode the chosen mix without substitution");
        assert_eq!(asked(&ps, "a1", Compatible).as_deref(), Some("a2"), "standalone host allows a native sibling");
        assert_eq!(asked(&ps, "a3", Exact).as_deref(), Some("a3"), "decode in the selected language");
        assert_eq!(asked(&ps, "a3", Compatible).as_deref(), Some("a3"));
        assert_eq!(asked(&ps, "nothing", Exact), None);
    }
    let _room = Room::new("external_arc", READY);
    assert_eq!(asked(&play(&order), "a1", Exact).as_deref(), Some("a1"), "the receiver has");
}

#[test]
fn auto_finds_a_late_route_without_replacing_the_output_watch() {
    let _serial = plx_base::testlock::serial();
    let mut room = Room::new("external_arc", EarcRouteStatus::NodeInvalid("late".into()));
    let mut keeper = keeper(Passthrough::Auto);
    let plan = |k: &SoundKeeper| receiver_plan(&play_on(k, Caps::assumed(), &order()));
    assert_eq!(plan(&keeper), ReceiverAudioPlan::Standard);
    drop(room._node);
    room._node = EarcRouteSpyGuard::install(READY);
    let due = keeper.retry.unwrap().0;
    keeper.retry_startup(due - Duration::from_millis(1));
    assert!(keeper.sound.pending_hbr.is_none());
    keeper.retry_startup(due);
    assert!(keeper.sound.pending_hbr.is_some());
    for _ in 0..2000 {
        keeper.retry_startup(due);
        if keeper.retry.is_none() { break; }
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(keeper.retry.is_none());
    assert_eq!(room.watch.counts().0, 1);
    assert_eq!(plan(&keeper), hbr("external_arc"));
}

#[test]
fn auto_stops_retrying_and_discards_late_results_after_off() {
    let _serial = plx_base::testlock::serial();
    let _room = Room::new("external_arc", READY);
    let mut keeper = keeper(Passthrough::Auto);
    keeper.sound.hbr_ready = false;
    let (tx, rx) = sync_channel(1);
    keeper.sound.pending_hbr = Some(rx);
    keeper.follow(Passthrough::Off);
    assert!(tx.send((true, both())).is_err());
    assert!(keeper.retry.is_none());
    assert!(!keeper.sound.hbr_ready);
    keeper.follow(Passthrough::Auto);
    settle(&mut keeper);
    keeper.sound.hbr_ready = false;
    let now = Instant::now();
    keeper.retry = Some((now, 0));
    keeper.retry_startup(now);
    assert!(keeper.retry.is_none() && keeper.sound.pending_hbr.is_none());
}

#[test]
fn auto_reacquires_a_disconnected_watch_from_the_menu_once() {
    let _serial = plx_base::testlock::serial();
    let room = Room::new("external_arc", READY);
    let mut keeper = keeper(Passthrough::Auto);
    keeper.follow(Passthrough::Auto);
    assert!(keeper.retry.is_none());
    room.watch.set_poll(PollMock::Disconnected);
    keeper.frame();
    assert_eq!(keeper.sound.admission, plx_os::devcaps::ReceiverAdmission::NONE);
    assert!(keeper.asked.is_none());
    room.watch.set_poll(PollMock::Unchanged);
    let due = keeper.retry.expect("recover the lost watch").0;
    keeper.retry_startup(due);
    settle(&mut keeper);
    keeper.follow(Passthrough::Auto);
    assert_eq!(receiver_plan(&play_on(&keeper, Caps::assumed(), &order())), hbr("external_arc"));
    assert_eq!(receiver_plan(&play_on(&keeper, Caps::assumed(), &with("dts", "ma"))), hbr_dts());
    assert_eq!(room.watch.counts().0, 2);
    room.watch.set_poll(PollMock::Disconnected);
    keeper.frame();
    assert!(keeper.retry.is_none(), "no endless resubscription loop");
}

#[test]
fn auto_does_not_retry_a_refused_watch_or_reconnect_after_off() {
    let _serial = plx_base::testlock::serial();
    let room = Room::new("external_arc", READY);
    let mut keeper = keeper(Passthrough::Auto);
    room.watch.set_poll(PollMock::Refused);
    keeper.frame();
    assert!(keeper.retry.is_none());
    assert!(keeper.sound.watch.is_none());
    keeper.follow(Passthrough::Off);
    // The replacement is active before the separate disconnect being tested.
    room.watch.set_poll(PollMock::Unchanged);
    keeper.follow(Passthrough::Auto);
    settle(&mut keeper);
    assert!(keeper.sound.watch.is_some());
    keeper.follow(Passthrough::Auto);
    room.watch.set_poll(PollMock::Disconnected);
    keeper.frame();
    assert!(keeper.retry.is_some());
    keeper.follow(Passthrough::Off);
    assert!(keeper.retry.is_none() && keeper.asked.is_none());
}

#[test]
fn an_initial_service_refusal_cancels_auto_retries() {
    let _serial = plx_base::testlock::serial();
    let mut room = Room::new("external_arc", READY);
    drop(room.watch);
    room.watch = WatchSpyGuard::install(StartMock::Refused, PollMock::Unchanged);
    let keeper = keeper(Passthrough::Auto);
    assert!(keeper.retry.is_none());
    assert_eq!(keeper.sound.admission, plx_os::devcaps::ReceiverAdmission::NONE);
}

#[test]
fn a_refused_refresh_retires_the_previous_admission_and_watch() {
    let _serial = plx_base::testlock::serial();
    let mut room = Room::new("external_arc", READY);
    let mut keeper = keeper(Passthrough::Auto);
    keeper.follow(Passthrough::Auto);
    assert!(keeper.sound.admission.truehd);
    drop(room.watch);
    room.watch = WatchSpyGuard::install(StartMock::Refused, PollMock::Disconnected);
    keeper.refresh();
    settle(&mut keeper);
    assert_eq!(keeper.sound.admission, plx_os::devcaps::ReceiverAdmission::NONE);
    keeper.frame();
    keeper.follow(Passthrough::Auto);
    assert!(keeper.sound.watch.is_none() && keeper.retry.is_none());
}

#[test]
fn auto_does_not_wrap_dts_in_pcm_on_earc_without_the_route() {
    let _serial = plx_base::testlock::serial();
    let _room = Room::new("external_arc", EarcRouteStatus::NodeInvalid("missing".into()));
    for profile in ["", "ma"] {
        let mut movie = with("dts", profile);
        movie.audio.truncate(1);
        let ps = play(&movie);
        assert_eq!(receiver_plan(&ps), ReceiverAudioPlan::Standard, "DTS {profile}");
        assert_eq!(stream_pcm(&ps), Some(Ok(PcmFormat::STEREO_48K)));
    }
}

#[test]
fn forcing_dts_cannot_override_missing_earc_access() {
    let _serial = plx_base::testlock::serial();
    let _room = Room::new("external_arc", EarcRouteStatus::NodeInvalid("missing".into()));
    let keeper = keeper(Passthrough::Dts);
    assert!(!keeper.sound.admission.hbr);
    assert_eq!(keeper.audio_start(&with("dts", ""), 0), AudioStart::Ready, "plain DTS has no carrier to miss");
    for mut movie in [with("dts", "ma")] {
        assert_eq!(keeper.audio_start(&movie, 0), AudioStart::Unavailable);
        movie.start_ms = 80_000;
        assert_eq!(keeper.audio_start(&movie, 0), AudioStart::Unavailable);
        movie.local_audio = true;
        assert_eq!(keeper.audio_start(&movie, 0), AudioStart::Ready);
    }
    assert_eq!(keeper.audio_start(&order(), 0), AudioStart::Ready, "TrueHD is not forced");
    assert_eq!(keeper.audio_start(&with("aac", ""), 0), AudioStart::Ready);
    assert_eq!(keeper.setting, Some(Passthrough::Dts));
}

#[test]
fn a_cold_or_denied_route_exits_promptly_and_another_start_can_recover() {
    let _serial = plx_base::testlock::serial();
    let mut room = Room::new("external_arc_bno", EarcRouteStatus::NodeInvalid("permission denied".into()));
    let mut k = keeper(Passthrough::DtsTrueHd);
    let film = with("dts", "ma");
    let (_tx, rx) = sync_channel(1);
    k.asked = Some(rx);
    assert_eq!(k.audio_start(&film, 499), AudioStart::Probing);
    assert_eq!(k.audio_start(&film, 500), AudioStart::Unavailable);
    assert_eq!(k.audio_start(&order(), 500), AudioStart::Unavailable);
    assert_eq!(k.audio_start(&with("ac3", ""), 0), AudioStart::Ready);
    k.asked = None;
    drop(room._node);
    room._node = EarcRouteSpyGuard::install(READY);
    k.refresh();
    settle(&mut k);
    assert_eq!(k.audio_start(&film, 0), AudioStart::Ready);
    assert!(receiver_plan(&play_on(&k, Caps::assumed(), &film)).declares_hbr_carrier());
    assert_eq!(k.setting, Some(Passthrough::DtsTrueHd));
}

#[test]
fn forced_start_requires_the_exact_requested_high_bitrate_carrier() {
    let _serial = plx_base::testlock::serial();
    let _room = Room::new("external_arc", READY);
    for mode in [Passthrough::Dts, Passthrough::DtsTrueHd] {
        let k = keeper(mode);
        let caps = k.caps(&Caps::assumed().with_app_lossy_as_last_resort());
        let tv = silo::Television { caps: &caps, dolby_vision: plx_os::devcaps::dv::DvCapability::Supported,
            dolby_vision_mode: Default::default() };
        for sibling in [true,false] {
            for (profile, rate) in [("ma",0), ("ma",44100)] {
                let mut movie = with("dts",profile);
                movie.audio[0].sample_rate = rate;
                if !sibling { movie.audio.truncate(1) }
                assert_eq!(k.audio_start(&movie,0), AudioStart::Unavailable);
                let plan = silo::plan(&movie,&tv);
                if !plan.url.is_empty() { assert!(k.missing_forced_carrier(&movie,&plan)); }
                movie.local_audio = true;
                assert_eq!(k.audio_start(&movie,0), AudioStart::Ready);
                assert!(!k.missing_forced_carrier(&movie,&plan));
            }
        }
        let hd = with("dts","ma");
        let mut plan = silo::plan(&hd,&tv);
        assert_eq!(k.audio_start(&hd,0), AudioStart::Ready);
        assert!(!k.missing_forced_carrier(&hd,&plan));
        plan.audio.as_mut().unwrap().sid += 1;
        assert!(k.missing_forced_carrier(&hd,&plan));
    }
}

#[test]
fn unavailable_or_incorrect_routes_never_enable_forced_hbr() {
    let _serial = plx_base::testlock::serial();
    for (output, status) in [
        ("external_arc", EarcRouteStatus::WrongParams { param: "es_out", actual: "0".into(), expected: "1" }),
        ("tv_speaker", READY),
        ("external_optical", READY),
    ] {
        let _room = Room::new(output, status);
        let k = keeper(Passthrough::DtsTrueHd);
        assert_eq!(k.audio_start(&with("dts", "ma"), 0), AudioStart::Unavailable);
        assert_eq!(k.audio_start(&order(), 0), AudioStart::Unavailable);
        assert_eq!(k.sound.admission, plx_os::devcaps::ReceiverAdmission::NONE);
    }
}

#[test]
fn rc2_enabler_live_access_outweighs_the_default_tier() {
    let _serial = plx_base::testlock::serial();
    let _room = Room::new("external_arc", READY);
    for offer in [ReceiverOffer::None, ReceiverOffer::DtsCore, ReceiverOffer::DtsCoreAndHbr] {
        let mut k = SoundKeeper { read: both, ..SoundKeeper::default() };
        k.offer = match offer {
            ReceiverOffer::None => || ReceiverOffer::None,
            ReceiverOffer::DtsCore => || ReceiverOffer::DtsCore,
            ReceiverOffer::DtsCoreAndHbr => || ReceiverOffer::DtsCoreAndHbr,
        };
        k.follow(Passthrough::Auto);
        settle(&mut k);
        assert!(k.sound.admission.hbr, "verified route on {offer:?}");
        assert_eq!(receiver_plan(&play_on(&k, Caps::assumed(), &order())), hbr("external_arc"));
        assert_eq!(receiver_plan(&play_on(&k, Caps::assumed(), &with("dts", "ma"))), hbr_dts());
        k.follow(Passthrough::Off);
        assert_eq!(k.sound.admission, plx_os::devcaps::ReceiverAdmission::NONE);
    }
}

#[test]
fn rc2_enabler_unchanged_hdmi_cannot_hide_a_disabled_driver() {
    let _serial = plx_base::testlock::serial();
    let mut room = Room::new("external_arc", READY);
    let mut k = keeper(Passthrough::Auto);
    let ps = play_on(&k, Caps::assumed(), &order());
    assert!(receiver_hbr_admitted(&ps));
    drop(room._node);
    room._node = EarcRouteSpyGuard::install(EarcRouteStatus::WrongParams {
        param: "enabled", expected: "1", actual: "0".into(),
    });
    k.monitor(Instant::now());
    for _ in 0..500 {
        if k.sound.sample.is_none() { break }
        std::thread::sleep(Duration::from_millis(1));
        k.monitor(Instant::now());
    }
    assert!(k.sound.sample.is_none());
    assert!(!k.sound.admission.hbr);
    assert!(!k.sound.hbr_ready);
    assert_eq!(receiver_news(), sound::WatchStatus::Disconnected);
}

#[test]
fn settings_hidden_by_the_app_sandbox_do_not_block_a_working_route() {
    let _serial = plx_base::testlock::serial();
    let _room = Room::new("external_arc", EarcRouteStatus::Ready { params_verified: false });
    for setting in [Passthrough::Auto, Passthrough::DtsTrueHd] {
        let k = keeper(setting);
        assert!(k.sound.admission.hbr);
        assert_eq!(k.audio_start(&order(), 0), AudioStart::Ready);
        assert!(receiver_plan(&play_on(&k, Caps::assumed(), &order())).declares_hbr_carrier());
    }
}

#[test]
fn rc2_enabler_inaccessible_or_wrong_providers_stay_off() {
    let _serial = plx_base::testlock::serial();
    for state in [EarcRouteStatus::NodeInvalid("not accessible".into()),
        EarcRouteStatus::WrongParams { param: "es_ch", expected: "8", actual: "2".into() }] {
        let _room = Room::new("external_arc", state);
        for setting in [Passthrough::Auto, Passthrough::Dts, Passthrough::DtsTrueHd] {
            let k = keeper(setting);
            assert!(!k.sound.admission.hbr);
            assert_eq!(k.audio_start(&with("aac", ""), 0), AudioStart::Ready);
            if setting == Passthrough::DtsTrueHd {
                assert_eq!(k.audio_start(&order(), 0), AudioStart::Unavailable);
            }
        }
    }
    let mut room = Room::new("external_arc", READY);
    drop(room._seam);
    room._seam = KadpSeamSpyGuard::install(false);
    assert!(!keeper(Passthrough::Auto).sound.admission.hbr);
}

#[test]
fn rc2_enabler_legacy_optical_is_independent_of_an_hdmi_driver() {
    let _serial = plx_base::testlock::serial();
    for state in [READY, EarcRouteStatus::NodeInvalid("not installed".into())] {
        let _room = Room::new("external_optical", state);
        let mut k = SoundKeeper { offer: || ReceiverOffer::DtsCore, read: || Link {
            output: Output::Optical, ..Link::default()
        }, ..SoundKeeper::default() };
        k.follow(Passthrough::Auto);
        settle(&mut k);
        assert!(k.sound.admission.dts_core);
        assert!(!k.sound.admission.hbr);
        k.follow(Passthrough::Dts);
        settle(&mut k);
        assert!(!k.sound.admission.dts_core);
        assert_eq!(k.audio_start(&with("dts", "ma"), 0), AudioStart::Unavailable);
    }
}

#[test]
fn rc2_enabler_rechecks_on_return_and_play_but_never_upgrades_a_live_film() {
    let _serial = plx_base::testlock::serial();
    let mut room = Room::new("external_arc", EarcRouteStatus::NodeInvalid("not mounted yet".into()));
    let mut k = SoundKeeper { offer: || ReceiverOffer::None, read: both, ..SoundKeeper::default() };
    k.follow(Passthrough::Auto);
    settle(&mut k);
    assert!(!k.sound.admission.hbr);
    assert_eq!(k.audio_start(&order(), 501), AudioStart::Ready);
    drop(room._node);
    room._node = EarcRouteSpyGuard::install(READY);
    k.monitor(Instant::now());
    assert!(!k.sound.admission.hbr);
    receiver::refresh();
    k.follow(Passthrough::Auto);
    settle(&mut k);
    assert_eq!(receiver_plan(&play_on(&k, Caps::assumed(), &order())), hbr("external_arc"));
    drop(room._seam);
    room._seam = KadpSeamSpyGuard::install(false);
    k.prepare(&order());
    settle(&mut k);
    assert!(!k.sound.admission.hbr);
    assert_eq!(k.audio_start(&order(), 501), AudioStart::Ready);
    assert_eq!(receiver_plan(&play_on(&k, Caps::assumed(), &order())), ReceiverAudioPlan::Standard);
}

#[test]
fn rc2_enabler_resume_seek_or_foreground_revalidates_unchanged_hdmi_immediately() {
    let _serial = plx_base::testlock::serial();
    for returning in [false, true] {
        let mut room = Room::new("external_arc", READY);
        let mut k = keeper(Passthrough::DtsTrueHd);
        let _ps = play_on(&k, Caps::assumed(), &order());
        let now = Instant::now();
        k.sound.sample_due = Some(now + Duration::from_secs(2));
        let (old, pending) = sync_channel(1);
        k.sound.sample = Some((now + Duration::from_millis(750), pending));
        if returning { receiver::refresh() } else { k.recheck_active() }
        drop(room._seam);
        room._seam = KadpSeamSpyGuard::install(false);
        old.send(both()).unwrap();
        k.monitor(now);
        assert!(k.sound.admission.hbr && k.sound.sample_due.is_none());
        k.monitor(now);
        assert!(k.sound.sample.is_some());
        for _ in 0..500 {
            if k.sound.sample.is_none() { break }
            std::thread::sleep(Duration::from_millis(1));
            k.monitor(now);
        }
        assert!(k.sound.sample.is_none() && !k.sound.admission.hbr);
        assert_eq!(receiver_news(), sound::WatchStatus::Disconnected);
        assert_eq!(k.audio_start(&order(), 0), AudioStart::Unavailable);
        drop(room._seam);
        room._seam = KadpSeamSpyGuard::install(true);
        k.monitor(now + Duration::from_secs(3));
        assert!(!k.sound.admission.hbr);
        k.prepare(&order());
        settle(&mut k);
        assert!(k.sound.admission.hbr);
    }
}

#[test]
fn rc2_enabler_delayed_provider_and_link_promote_auto_without_another_watch() {
    let _serial = plx_base::testlock::serial();
    for offer in [ReceiverOffer::None, ReceiverOffer::DtsCore, ReceiverOffer::DtsCoreAndHbr] {
        let mut room = Room::new("external_arc", EarcRouteStatus::NodeInvalid("late".into()));
        let mut k = SoundKeeper { read: || Link { output: Output::Arc, ..Link::default() }, ..Default::default() };
        k.offer = match offer {
            ReceiverOffer::None => || ReceiverOffer::None,
            ReceiverOffer::DtsCore => || ReceiverOffer::DtsCore,
            ReceiverOffer::DtsCoreAndHbr => || ReceiverOffer::DtsCoreAndHbr,
        };
        k.follow(Passthrough::Auto);
        settle(&mut k);
        assert!(!k.sound.admission.hbr && !k.sound.admission.truehd);
        assert_eq!(k.sound.admission.dts_core, offer == ReceiverOffer::DtsCore, "legacy ARC remains available");
        assert_eq!(receiver::current().link.output, Output::Arc);
        drop(room._node);
        room._node = EarcRouteSpyGuard::install(READY);
        k.read = both;
        let due = k.retry.unwrap().0;
        for _ in 0..500 {
            k.retry_startup(due);
            k.frame();
            if k.retry.is_none() { break }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(k.retry.is_none());
        assert_eq!(room.watch.counts().0,1);
        assert_eq!(receiver::current().link,both());
        assert!(k.sound.admission.hbr && k.sound.admission.truehd);
        assert_eq!(receiver_plan(&play_on(&k,Caps::assumed(),&order())),hbr("external_arc"));
    }
}

#[test]
fn rc2_enabler_denied_device_preserves_known_output_and_bounds_retries() {
    let _serial = plx_base::testlock::serial();
    for (name, output) in [("external_arc", Output::Earc), ("tv_speaker",Output::Speakers)] {
        let room = Room::new(name, EarcRouteStatus::NodeInvalid("denied".into()));
        let mut k = SoundKeeper { offer: || ReceiverOffer::None, read: both, ..Default::default() };
        if output == Output::Speakers { k.read = || Link { output: Output::Speakers, ..Link::default() } }
        k.follow(Passthrough::Auto);
        settle(&mut k);
        for _ in 0..5 {
            assert_eq!(receiver::current().link.output,output);
            assert!(!receiver::current().device);
            assert_eq!(k.sound.admission,plx_os::devcaps::ReceiverAdmission::NONE);
            let Some((due,_)) = k.retry else { break };
            k.retry_startup(due);
            for _ in 0..500 {
                k.frame();
                if k.sound.pending_hbr.is_none() { break }
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        assert_eq!(room.watch.counts().0,1);
        assert!(k.retry.is_none() && k.sound.pending_hbr.is_none());
    }
}

#[test]
fn rc2_enabler_refresh_waits_for_a_new_sample_even_when_the_old_query_was_pending() {
    let _serial = plx_base::testlock::serial();
    let _room = Room::new("external_arc", READY);
    let mut k = keeper(Passthrough::Auto);
    let (tell, answer) = sync_channel(1);
    let old = std::mem::take(&mut k.sound);
    k.asked = Some(answer);
    receiver::refresh();
    k.follow(Passthrough::Auto);
    tell.send(Ok(old)).unwrap();
    k.frame();
    assert!(receiver::menu_status().checking);
    k.read = || Link { true_hd: 0, ..both() };
    k.follow(Passthrough::Auto);
    settle(&mut k);
    assert!(!receiver::menu_status().checking);
    assert_eq!(receiver::menu_status().link, Link { true_hd: 0, ..both() });
    assert!(k.sound.admission.hbr && !k.sound.admission.truehd);
}

#[test]
fn rc2_enabler_does_not_stop_while_earc_negotiates_after_driver_start() {
    let _serial = plx_base::testlock::serial();
    let room = Room::new("external_arc", READY);
    let mut k = SoundKeeper { offer: || ReceiverOffer::None, read: || Link {
        output: Output::Arc, ..Link::default()
    }, ..Default::default() };
    k.follow(Passthrough::Auto);
    settle(&mut k);
    assert!(!k.sound.admission.hbr && k.sound.hbr_ready);
    k.read = both;
    let due = k.retry.unwrap().0;
    for _ in 0..500 {
        k.retry_startup(due);
        k.frame();
        if k.retry.is_none() { break }
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(k.retry.is_none() && k.sound.admission.hbr);
    assert_eq!(room.watch.counts().0,1);
}

#[test]
fn rc2_enabler_speakers_to_hdmi_restarts_one_bounded_probe_window() {
    let _serial = plx_base::testlock::serial();
    for ready in [true,false] {
        let mut room = Room::new("tv_speaker", EarcRouteStatus::NodeInvalid("not ready".into()));
        let mut k = SoundKeeper { offer: || ReceiverOffer::None, read: || Link {
            output: Output::Speakers, ..Link::default()
        }, ..Default::default() };
        k.follow(Passthrough::Auto);
        settle(&mut k);
        k.follow(Passthrough::Auto);
        assert!(k.retry.is_none());
        room.watch.set_poll(PollMock::Active("external_arc"));
        k.frame();
        drop(room.watch);
        room.watch = WatchSpyGuard::install(StartMock::Active("external_arc"),PollMock::Unchanged);
        k.read = || Link { output: Output::Arc, ..Link::default() };
        k.follow(Passthrough::Auto);
        settle(&mut k);
        assert!(!k.sound.admission.hbr);
        assert_eq!(k.retry.unwrap().1,4);
        if ready {
            drop(room._node);
            room._node = EarcRouteSpyGuard::install(READY);
        }
        k.read = both;
        for _ in 0..5 {
            let Some((due,_)) = k.retry else { break };
            k.retry_startup(due);
            for _ in 0..500 {
                k.frame();
                if k.sound.pending_hbr.is_none() { break }
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        assert!(k.retry.is_none() && k.sound.pending_hbr.is_none());
        assert_eq!(room.watch.counts().0,1);
        assert_eq!(k.sound.admission.hbr,ready);
        assert_eq!(k.sound.admission.truehd,ready);
        assert_eq!(receiver::menu_status().link,both());
    }
}

#[test]
fn rc2_enabler_legacy_arc_with_active_hbr_driver_never_wraps_core_as_pcm() {
    let _serial = plx_base::testlock::serial();
    let _room = Room::new("external_arc", READY);
    let mut k = SoundKeeper { offer: || ReceiverOffer::DtsCore, read: || Link {
        output: Output::Arc, ..Link::default()
    }, ..Default::default() };
    k.follow(Passthrough::Auto);
    settle(&mut k);
    let mut core = with("dts","");
    core.audio.truncate(1);
    core.audio[0].channels = 6;
    assert_eq!(core.audio[0].sample_rate,48_000);
    assert_eq!(k.sound.admission,plx_os::devcaps::ReceiverAdmission::NONE);
    assert_eq!(receiver_plan(&play_on(&k,Caps::assumed(),&core)),ReceiverAudioPlan::Standard);
}

fn ranked_movie() -> Order {
    let mut movie = order();
    let mut dts = with("dts","DTS-HD MA").audio.remove(0);
    dts.id = "a18".into();
    dts.ordinal = 2;
    dts.atmos = false;
    dts.channels = 6;
    dts.bitrate_kbps = 3772;
    let mut dolby = movie.audio[1].clone();
    dolby.id = "a9".into();
    dolby.ordinal = 3;
    dolby.codec = "eac3".into();
    dolby.sample_rate = 48_000;
    dolby.bitrate_kbps = 1024;
    movie.audio[0].bitrate_kbps = 4107;
    movie.audio[1].bitrate_kbps = 192;
    movie.audio.extend([dts,dolby]);
    movie.auto_audio = ["a1","a18","a9","a2"].map(String::from).to_vec();
    movie
}

#[test]
fn quality_auto_preserves_demux_ordinal_and_tracks_either_receiver_format() {
    let _serial = plx_base::testlock::serial();
    let _room = Room::new("external_arc", READY);
    for start in [0,83_000] {
        let mut movie = ranked_movie();
        movie.start_ms = start;
        let ps = play(&movie);
        assert_eq!(receiver_plan(&ps), hbr("external_arc"));
        assert_eq!(silo::audio_name(&movie, cur_audio_sid(&ps)).as_deref(), Some("a1"));
        assert_eq!(stream_pcm(&ps), None);
        movie.audio[2].bitrate_kbps = 4700;
        movie.auto_audio.swap(0,1);
        movie.selected_audio = Some("a18".into());
        let keeper = keeper(Passthrough::Auto);
        let caps = keeper.caps(&Caps::assumed().with_app_lossy_as_last_resort());
        let tv = silo::Television { caps:&caps, dolby_vision: plx_os::devcaps::dv::DvCapability::Supported,
            dolby_vision_mode:Default::default() };
        let plan = silo::plan(&movie,&tv);
        assert_eq!(plan.feed_audio_ordinal,Some(2));
        let ps = play_on(&keeper,Caps::assumed(),&movie);
        assert_eq!(receiver_plan(&ps),hbr_dts());
        assert_eq!(silo::audio_name(&movie,cur_audio_sid(&ps)).as_deref(),Some("a18"));
        assert_eq!(stream_pcm(&ps),None);
    }
}

#[test]
fn quality_auto_uses_best_compatible_sibling_without_hbr_and_respects_explicit_picks() {
    let _serial = plx_base::testlock::serial();
    let _room = Room::new("tv_speaker", READY);
    let mut movie = ranked_movie();
    let ps = play(&movie);
    assert_eq!(receiver_plan(&ps), ReceiverAudioPlan::Standard);
    assert_eq!(silo::audio_name(&movie, cur_audio_sid(&ps)).as_deref(), Some("a9"));
    assert_eq!(stream_acodec(&ps), "eac3");
    movie.keep_audio = true;
    movie.selected_audio = Some("a2".into());
    let ps = play(&movie);
    assert_eq!(silo::audio_name(&movie,cur_audio_sid(&ps)).as_deref(),Some("a2"));
    movie.selected_audio = Some("a1".into());
    let ps = play(&movie);
    assert_eq!(silo::audio_name(&movie,cur_audio_sid(&ps)).as_deref(),Some("a1"));
    assert_eq!(stream_pcm(&ps), Some(Ok(PcmFormat::STEREO_48K)));
}

#[test]
fn quality_auto_excluded_roles_and_languages_cannot_be_substituted_on_fallback() {
    let _serial = plx_base::testlock::serial();
    let _room = Room::new("tv_speaker", READY);
    let mut movie=ranked_movie();
    movie.audio[1].language = "fr".into();
    movie.audio[3].title = "Audio Description".into();
    movie.auto_audio.truncate(1);
    let ps=play(&movie);
    assert_eq!(silo::audio_name(&movie,cur_audio_sid(&ps)).as_deref(),Some("a1"));
    assert_eq!(stream_pcm(&ps),Some(Ok(PcmFormat::STEREO_48K)));
}

#[test]
fn report_core_and_force_match_the_gate_before_planning_with_or_without_a_sibling() {
    let _serial = plx_base::testlock::serial();
    for count in [1,2] {
        let mut order = with("dts","");
        order.audio[0].channels = 6;
        order.audio.truncate(count);
        assert_eq!(order.audio.len(),count);
        {
            let _room=Room::new("external_arc",READY);
            for mode in [Passthrough::Dts,Passthrough::DtsTrueHd] {
                let k=keeper(mode);
                assert!(k.sound.admission.hbr);
                assert_eq!(k.audio_start(&order,500),AudioStart::Ready);
                assert!(!receiver::menu_status().dts_core);
            }
        }
        let _room=Room::new("external_optical",READY);
        let mut k=SoundKeeper { offer: || ReceiverOffer::DtsCore, read: || Link {
            output:Output::Optical,..Link::default()
        }, ..SoundKeeper::default() };
        k.follow(Passthrough::Auto);
        settle(&mut k);
        assert!(k.sound.admission.dts_core);
        assert!(receiver::menu_status().dts_core);
        assert_eq!(k.audio_start(&order,500),AudioStart::Ready);
        let ps=play_on(&k,Caps::assumed(),&order);
        assert!(matches!(receiver_plan(&ps),ReceiverAudioPlan::DtsCore{..}));
        drop(ps);
        if count == 1 {
            for profile in ["DTS-HD MA","DTS-HD HRA","DTS:X"] {
                for rate in [48_000,96_000] {
                    order.audio[0].profile=profile.into();
                    order.audio[0].sample_rate=rate;
                    let audio=silo::ordered_sound(&order).unwrap();
                    assert!(audio.has_dts_extension(),"{profile}");
                    let ps=play_on(&k,Caps::assumed(),&order);
                    assert_eq!(matches!(receiver_plan(&ps),ReceiverAudioPlan::DtsCore{..}),rate==48_000,"{profile} {rate}");
                    if rate==96_000 { assert_eq!(stream_pcm(&ps),Some(Ok(PcmFormat::STEREO_48K))); }
                }
            }
        }
        k.follow(Passthrough::Off);
        k.frame();
        assert!(!receiver::menu_status().dts_core);
    }
}

#[test]
fn local_surround_preserves_original_dolby_vision_and_respects_output() {
    let _serial = plx_base::testlock::serial();
    let _room = Room::new("external_arc", READY);
    let mut keeper = keeper(Passthrough::Auto);
    for (codec,channels,rate,confirmed,expected) in [
        ("flac",6,48000,true,Some("ac3")),
        ("alac",8,48000,true,Some("ac3")),
        ("pcm_s24le",6,48000,true,Some("ac3")),
        ("flac",6,48000,false,None),
        ("flac",8,96000,true,Some("ac3")),
        ("flac",3,44100,true,Some("ac3")),
        ("flac",4,48000,true,Some("ac3")),
        ("flac",5,48000,true,Some("ac3")),
        ("flac",7,48000,true,Some("ac3")),
        ("flac",2,48000,true,None),
    ] {
        keeper.sound.link.ac3_51 = confirmed;
        let mut film = with(codec,"");
        film.audio.truncate(1);
        film.audio[0].channels = channels;
        film.audio[0].sample_rate = rate;
        film.audio[0].atmos = false;
        let mut caps = Caps::assumed();
        caps.audio.push_str(",flac,alac,pcm,ac3");
        caps.audio_channels.insert("ac3".into(),6);
        for id in ["flac","alac","pcm"] { caps.audio_channels.insert(id.into(),2); }
        let ps = play_on(&keeper,caps,&film);
        assert!(ps.src_dovi.profile == 7 && ps.src_dovi.el_present);
        assert_eq!(stream_surround(&ps),expected,"{codec}/{channels}/{rate}/{confirmed}");
        assert_eq!(stream_pcm(&ps).is_some(),expected.is_none());
        let words = quality_lost(&ps,&film,&keeper,true);
        assert_eq!(words.is_some(), channels > 2);
        if expected.is_some() { assert!(words.unwrap().contains("Dolby Digital 5.1")); }
    }
}

#[test]
fn automatic_recovers_a_refused_lossless_mix_at_the_confirmed_output_width() {
    let _serial = plx_base::testlock::serial();
    let _room = Room::new("external_arc", READY);
    let mut output = keeper(Passthrough::Auto);
    let mut caps = Caps::assumed();
    caps.audio.push_str(",ac3");
    caps.audio_channels.insert("ac3".into(), 6);
    for (codec, profile) in [("truehd", "Atmos"), ("dts", "dts:x")] {
        let mut film = with(codec, profile);
        film.audio[0].channels = 8;
        film.audio[0].atmos = codec == "truehd";
        film.selected_audio = Some(film.audio[0].id.clone());
        film.local_audio = true;
        for declared in [false, true] {
            output.sound.link.ac3_51 = declared;
            let local = output.local_decode(&film);
            let ps = play_on(&local, caps.clone(), &film);
            assert!(!receiver_plan(&ps).is_passthrough());
            assert_eq!(stream_surround(&ps), declared.then_some("ac3"), "{codec}");
            assert_eq!(silo::audio_name(&film, cur_audio_sid(&ps)), film.selected_audio);
            assert!(ps.src_dovi.el_present);
            let words = quality_lost(&ps, &film, &local, true).unwrap();
            assert!(words.contains(if declared { "Dolby Digital 5.1" } else { "stereo" }), "{words}");
            film.stereo_only = true;
            let last = output.local_decode(&film);
            let stereo = play_on(&last, caps.clone(), &film);
            assert_eq!(stream_surround(&stereo), None);
            assert!(matches!(stream_pcm(&stereo), Some(Ok(_))));
            assert!(!receiver_plan(&stereo).is_passthrough());
            assert_eq!(silo::audio_name(&film, cur_audio_sid(&stereo)), film.selected_audio);
            let words = quality_lost(&stereo, &film, &last, true).unwrap();
            assert!(words.contains("stereo") && words.contains("7.1"), "{words}");
            film.stereo_only = false;
        }
    }
}

#[test]
fn a_refused_earc_track_keeps_confirmed_dolby_surround_without_trying_hbr_twice() {
    let _serial = plx_base::testlock::serial();
    let _room = Room::new("external_arc", READY);
    let mut output = keeper(Passthrough::DtsTrueHd);
    let mut caps = Caps::assumed();
    caps.audio.push_str(",ac3");
    caps.audio_channels.insert("ac3".into(), 6);
    for (codec, profile) in [("truehd", "Atmos"), ("dts", "dts:x"), ("pcm_s24le", "")] {
        for declared in [true, false] {
            output.sound.link.ac3_51 = declared;
            let mut film = with(codec, profile);
            film.audio[0].channels = 8;
            film.audio[0].atmos = codec == "truehd";
            film.selected_audio = Some(film.audio[0].id.clone());
            film.start_ms = 87_123;
            film.local_audio = true;
            assert_eq!(output.audio_start(&film, 0), AudioStart::Ready);
            let local = output.local_decode(&film);
            let ps = play_on(&local, caps.clone(), &film);
            assert!(!receiver_plan(&ps).is_passthrough());
            assert_eq!(silo::audio_name(&film, cur_audio_sid(&ps)), film.selected_audio);
            assert!(ps.src_dovi.profile == 7 && ps.src_dovi.el_present);
            // A failed PCM encoder is already the 5.1 attempt. Never repeat it.
            if declared && codec != "pcm_s24le" {
                assert_eq!(stream_surround(&ps), Some("ac3"), "{codec}");
                let words = quality_lost(&ps, &film, &local, true).unwrap();
                assert!(words.contains("Dolby Digital 5.1") && words.contains("7.1"), "{words}");
                assert!(words.contains(if codec == "truehd" { "without Atmos" } else { "without DTS:X" }));
            } else {
                assert_eq!(stream_surround(&ps), None);
                assert!(matches!(stream_pcm(&ps), Some(Ok(_))));
            }
        }
    }
}

#[test]
fn surround_load_is_selected_per_mix_and_only_at_normal_speed() {
    use crate::player::test_support::capture_session_open;
    use plx_playback_contract::packet_sink::RouteAudioKind;
    let _serial = plx_base::testlock::serial();
    let _room=Room::new("external_arc",READY);
    let mut output=keeper(Passthrough::Auto);
    output.sound.link=Link { output:Output::Earc,pass_through:true,ac3_51:true,..Default::default() };
    let mut caps=Caps::assumed();
    caps.audio.push_str(",ac3,aac");
    for id in ["ac3","aac"] { caps.audio_channels.insert(id.into(),6); }
    for (codec,profile) in [("truehd","Atmos"),("dts","dts:x"),("flac",""),("alac",""),("pcm_s24le","")] {
        let mut movie=with(codec,profile);
        movie.audio[0].channels=8;
        movie.audio[0].atmos=codec=="truehd";
        movie.audio[1].channels=2;
        movie.selected_audio=Some(movie.audio[0].id.clone());
        movie.keep_audio=true;
        let ps=play_on(&output,caps.clone(),&movie);
        for speed in [1000,1250,1000] {
            let open=capture_session_open(&ps,speed);
            let audio=open.audio.unwrap();
            assert_eq!(matches!(&audio.kind,RouteAudioKind::Codec(c) if c=="ac3"),speed==1000,"{codec} at {speed}");
            if speed==1000 {
                assert_eq!(audio.channels,6);
                assert!(!audio.atmos);
            }
        }
        let notice=quality_lost(&ps,&movie,&output,true).unwrap();
        assert!(notice.contains("Dolby Digital 5.1"),"{notice}");
        if codec=="truehd" {assert!(notice.contains("without Atmos"));}
        if codec=="dts" {assert!(notice.contains("without DTS:X"));}
        movie.selected_audio=Some(movie.audio[1].id.clone());
        let next=play_on(&output,caps.clone(),&movie);
        assert!(stream_surround(&next).is_none());
        assert_eq!(stream_acodec(&next),"ac3");
    }
}

#[test]
fn fixed_hls_keeps_dolby_copy_and_only_encodes_six_channel_aac() {
    let _serial = plx_base::testlock::serial();
    let _room=Room::new("external_arc",READY);
    let mut output=keeper(Passthrough::Auto);
    output.sound.link.ac3_51=true;
    let mut caps=Caps::assumed();
    for codec in ["ac3","eac3","aac"] { caps.audio_channels.insert(codec.into(),6); }
    for (codec,channels,target) in [("ac3",6,None),("eac3",6,None),("aac",2,None),("aac",6,Some("ac3"))] {
        let mut movie=with(codec,"");
        movie.audio.truncate(1);
        movie.audio[0].channels=channels;
        movie.audio[0].sample_rate=0;
        movie.audio[0].atmos=false;
        movie.media.url.0="https://silo.test/film.m3u8".into();
        movie.media.headers.clear();
        movie.video.dolby_vision=None;
        movie.video.hdr=true;
        movie.video.codec="hevc".into();
        movie.delivery=spool_handoff::Delivery::Hls;
        movie.container="mpegts".into();
        let ps=play_on(&output,caps.clone(),&movie);
        assert_eq!(stream_vcodec(&ps),"hevc");
        assert_eq!(stream_acodec(&ps),codec);
        assert_eq!(stream_surround(&ps),target);
    }
}
