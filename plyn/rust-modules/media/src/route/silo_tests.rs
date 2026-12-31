use super::*;
use spool_handoff::{Audio, Command, DolbyVision, Link, Subtitle};

fn order() -> Order {
    let Command::Play { order } = serde_json::from_str(include_str!("../../../../../handoff/examples/order.json")).unwrap() else {
        panic!("the example plays something")
    };
    *order
}

fn plan_on(order: &Order, caps: &Caps) -> Plan {
    plan(order, &Television { caps, dolby_vision: DvCapability::Supported, dolby_vision_mode: Default::default() })
}

/// AC-3 and E-AC-3, and what the player decodes itself.
fn television() -> Caps {
    Caps::assumed().with_app_lossy_as_last_resort()
}

fn planned(order: &Order) -> Plan {
    plan_on(order, &television())
}

#[test]
fn a_declared_avi_file_cannot_reach_the_elementary_stream_probe() {
    let mut film = order();
    film.video.dolby_vision = None;
    film.video.hdr = false;
    film.video.codec = "h264".into();
    for name in ["avi", "AVI"] {
        film.container = name.into();
        assert!(planned(&film).url.is_empty());
    }
    film.container = "mkv".into();
    assert!(!planned(&film).url.is_empty(), "legacy VFW in Matroska is a separate format");
}

#[test]
fn webm_preserves_opus_and_obeys_the_measured_video_decoder() {
    let mut film = order();
    film.container = "webm".into();
    film.video.dolby_vision = None;
    film.video.hdr = false;
    film.video.width = 1280;
    film.video.height = 720;
    film.audio = vec![Audio { id:"a0".into(), codec:"opus".into(), channels:2, sample_rate:48_000, ..Default::default() }];
    film.selected_audio = Some("a0".into());
    for codec in ["vp9", "av1"] {
        film.video.codec = codec.into();
        let mut caps = television();
        // The conservative fallback table grants neither Opus nor a
        // WebM decoder. A read table includes the pipeline Opus entry.
        caps.vp9 = codec == "vp9";
        caps.av1 = codec == "av1";
        assert!(plan_on(&film, &caps).url.is_empty(), "no Opus path on an unread table");
        caps.audio.push_str(",opus");
        for enabled in [false, true] {
            caps.vp9 = enabled && codec == "vp9";
            caps.av1 = enabled && codec == "av1";
            let p = plan_on(&film, &caps);
            assert_eq!(!p.url.is_empty(), enabled, "{codec}");
            if enabled {
                assert_eq!(p.vcodec, codec);
                assert_eq!(p.acodec, "opus");
                assert_eq!(p.feed_audio_ordinal, Some(0));
            }
        }
    }
}

#[test]
fn an_order_is_the_original_file_and_its_address_stays_out_of_the_plan() {
    let order = order();
    let p = planned(&order);
    assert_eq!(p.url, crate::spool::FILM_URL);
    assert!(p.tsession.is_empty() && p.sess.is_empty() && p.client.is_none() && !p.sid.is_set());
    assert_eq!(p.direct_play_mode, DirectPlayMode::Forced, "nothing may ask for a conversion");
    assert_eq!((p.vcodec.as_str(), p.src_vcodec.as_str(), p.fps), ("hevc", "hevc", 23.976));
    let item = p.playing.unwrap();
    assert!(item.hdr && item.dovi.present && item.dovi.profile == 7 && item.dovi.el_present);
    assert_eq!((item.width, item.height, item.bitrate, item.duration_ms), (3840, 2160, 80_000, Some(7_200_000)));
    assert_eq!(item.chapters.iter().map(|c| (c.start_ms, c.title.as_str())).collect::<Vec<_>>(), [(0, "Opening"), (600_000, "Chapter 2")]);
}

fn track(id: &str, ordinal: u32, codec: &str, language: &str, title: &str) -> Audio {
    Audio { id: id.into(), ordinal, codec: codec.into(), channels: 6, language: language.into(), title: title.into(), ..Default::default() }
}

/// The codec and place of what plays when the first of `audio` is asked for.
fn sound_of(audio: Vec<Audio>, caps: &Caps) -> Option<(String, i32)> {
    let mut order = order();
    order.selected_audio = Some(audio[0].id.clone());
    order.audio = audio;
    let p = plan_on(&order, caps);
    if p.url.is_empty() {
        assert!(matches!(p.verdict, Some(PlayVerdict::Forced(ForcedFailure::Audio { .. }))));
    }
    p.feed_audio_ordinal.map(|o| (p.acodec, o))
}

#[test]
fn sound_goes_whole_to_a_receiver_that_is_ready() {
    let receiver = television().with_receiver_admission(plx_os::devcaps::ReceiverAdmission { dts_core: false, hbr: true, truehd: true });
    let ac3 = || track("b", 1, "ac3", "en", "");
    assert_eq!(sound_of(vec![track("a", 0, "truehd", "eng", ""), ac3()], &receiver), Some(("truehd".into(), 0)));
    let master = Audio { profile: "ma".into(), sample_rate: 48_000, ..track("a", 0, "dts", "eng", "") };
    assert_eq!(sound_of(vec![master, ac3()], &receiver), Some(("dts".into(), 0)));
}

#[test]
fn a_viewer_selected_mix_is_decoded_instead_of_substituted_in_auto() {
    let mut movie = order();
    movie.audio = vec![track("main", 0, "dts", "en", ""), track("alt", 1, "ac3", "en", "")];
    movie.selected_audio = Some("main".into());
    assert_eq!(planned(&movie).feed_audio_ordinal, Some(1));
    movie.keep_audio = true;
    assert_eq!(planned(&movie).feed_audio_ordinal, Some(0));
    movie.audio[0].codec = "wmapro".into();
    assert!(planned(&movie).url.is_empty());
}

#[test]
fn decoded_audio_retry_keeps_the_chosen_mix_over_a_native_sibling() {
    let mut movie = order();
    movie.local_audio = true;
    for codec in ["truehd", "dts"] {
        movie.audio[0].codec = codec.into();
        let p = planned(&movie);
        assert_eq!((p.acodec.as_str(), p.feed_audio_ordinal), (codec, Some(0)));
        assert_eq!(audio_name(&movie, p.audio.unwrap().sid), movie.selected_audio);
    }
    movie.audio[0].codec = "wmapro".into();
    assert!(planned(&movie).url.is_empty());
    movie.selected_audio = Some("missing".into());
    assert!(planned(&movie).url.is_empty());
}

#[test]
fn sound_this_television_cannot_play_gives_way_to_a_track_like_it() {
    let order = order();
    let p = planned(&order);
    // TrueHD was asked for. The AC-3 track of the same language plays, and events name it.
    assert_eq!((p.acodec.as_str(), p.feed_audio_ordinal), ("ac3", Some(1)));
    assert_eq!(audio_name(&order, p.audio.unwrap().sid).as_deref(), Some("a2"));
    let truehd = || track("a", 0, "truehd", "eng", "");
    let comment = "Director's Commentary";
    let tv = television();
    let last = track("d", 3, "eac3", "en-GB", "");
    assert_eq!(sound_of(vec![truehd(), track("b", 1, "ac3", "fr", ""), track("c", 2, "ac3", "en", comment), last], &tv), Some(("eac3".into(), 3)));
    assert_eq!(sound_of(vec![track("a", 0, "ac3", "en", comment), track("b", 1, "ac3", "en", "")], &tv), Some(("ac3".into(), 0)), "asked for");
}

#[test]
fn never_another_language_or_a_commentary_unasked() {
    let (tv, stock) = (television(), Caps::assumed());
    for other in [None, Some(track("b", 1, "ac3", "fr", "")), Some(track("b", 1, "ac3", "en", "Director's Commentary"))] {
        let with = |codec| std::iter::once(track("a", 0, codec, "eng", "")).chain(other.clone()).collect::<Vec<_>>();
        // The player mixes these down itself, and nothing else.
        assert_eq!(sound_of(with("truehd"), &tv), Some(("truehd".into(), 0)));
        assert_eq!(sound_of(with("dts"), &tv), Some(("dts".into(), 0)));
        assert_eq!(sound_of(with("wmapro"), &tv), None);
        assert_eq!(sound_of(with("truehd"), &stock), None);
    }
    let mut order = order();
    order.audio.truncate(1);
    let Some(PlayVerdict::Forced(ForcedFailure::Audio { codec })) = plan_on(&order, &stock).verdict else { panic!("refused") };
    assert_eq!(codec, plx_data::metadata::friendly_codec("truehd"), "named");
}

#[test]
fn a_track_the_order_leaves_out_does_not_move_the_ones_after_it() {
    let mut order = order();
    order.audio.remove(0);
    order.audio[0].ordinal = 3;
    order.selected_audio = Some("a2".into());
    assert_eq!(planned(&order).feed_audio_ordinal, Some(3));
    order.subtitles[0].source = SubtitleSource::File { ordinal: 2 };
    let p = planned(&order);
    assert_eq!(p.sub_render_ordinal, Some(2));
    assert_eq!(subtitle_name(&order, p.sub_sid).as_deref(), Some("s1"));
    // A senseless number is dropped, not made room for.
    order.audio.push(Audio { id: "x".into(), ordinal: u32::MAX, codec: "ac3".into(), ..Default::default() });
    assert_eq!(planned(&order).playing.unwrap().audio.len(), 4);
}

#[test]
fn a_subtitle_of_its_own_is_fetched_by_name_and_off_is_off() {
    let mut order = order();
    order.selected_subtitle = Some("s2".into());
    let p = planned(&order);
    let id = p.memory_sidecar.expect("a file of its own");
    assert_eq!((p.sub_sid, p.sub_render_ordinal), (0, None));
    let sub = p.playing.unwrap().subs.into_iter().find(|s| s.id == id).unwrap();
    assert!(crate::spool::is_key(&sub.key) && sub.sidecar_renderable());
    assert_eq!(subtitle_name(&order, id).as_deref(), Some("s2"));
    order.selected_subtitle = None;
    let p = planned(&order);
    assert_eq!((p.sub_sid, p.sub_render_ordinal, p.memory_sidecar), (0, None, None));
    assert_eq!(subtitle_name(&order, 0), None);
    order.subtitles.push(Subtitle { id: "e".into(), source: SubtitleSource::File { ordinal: 1 }, codec: "ass".into(),
        language: String::new(), title: String::new(), forced: false, default: false, hearing_impaired: false, name: String::new(), second: String::new(), detail: String::new() });
    order.selected_subtitle = Some("e".into());
    assert_eq!(planned(&order).sub_render_ordinal, Some(1));
}

#[test]
fn only_a_known_forward_marker_makes_a_button_and_the_last_credits_end_the_film() {
    let mut order = order();
    let marker = |kind, start_ms, end_ms| spool_handoff::Marker { kind, start_ms, end_ms, auto_skip: false };
    order.markers = vec![
        marker(Kind::Recap, 0, 30_000),
        marker(Kind::Intro, 60_000, 60_000),
        marker(Kind::Unknown, 70_000, 80_000),
        marker(Kind::Credits, 6_000_000, 6_100_000),
        marker(Kind::Credits, 6_900_000, 7_199_000),
    ];
    let got: Vec<_> = planned(&order).playing.unwrap().markers.iter().map(|m| (m.kind, m.final_seg)).collect();
    assert_eq!(got, [(MarkerKind::Recap, false), (MarkerKind::Credits, false), (MarkerKind::Credits, true)]);
}

#[test]
fn neighbours_are_the_queue() {
    let mut order = order();
    let p = planned(&order);
    assert_eq!(p.queue.iter().map(|r| r.item_id).collect::<Vec<_>>(), [THIS_ITEM, NEXT_ITEM]);
    assert_eq!(p.pq_item_id, THIS_ITEM.to_string());
    assert_eq!(p.up_next.unwrap().show_title, "Example Show");
    order.previous = order.next.take();
    let p = planned(&order);
    assert_eq!(p.queue.iter().map(|r| r.item_id).collect::<Vec<_>>(), [PREVIOUS_ITEM, THIS_ITEM]);
    assert!(p.up_next.is_none());
}

#[test]
fn a_converted_stream_and_a_picture_this_television_cannot_show_are_refused() {
    let mut hls = order();
    hls.delivery = Delivery::Hls;
    let p = planned(&hls);
    assert!(p.url.is_empty() && matches!(p.verdict, Some(PlayVerdict::Server(..))));
    let mut vc1 = order();
    vc1.video.codec = "vc1".into();
    assert!(matches!(planned(&vc1).verdict, Some(PlayVerdict::Forced(ForcedFailure::Video))));
    // Without Dolby Vision a profile 5 picture has the wrong colours.
    let mut p5 = order();
    p5.video.dolby_vision = Some(DolbyVision { profile: 5, ..Default::default() });
    let caps = Caps::assumed();
    let without = Television { caps: &caps, dolby_vision: DvCapability::Unsupported, dolby_vision_mode: Default::default() };
    assert!(plan(&p5, &without).url.is_empty());
    assert!(!planned(&p5).url.is_empty());
}

#[test]
fn pictures_are_named_only_when_there_are_any() {
    let mut order = order();
    assert_eq!(now_playing(&order).thumb, "");
    order.title.poster = Some(Link::default());
    order.chapters[1].image = Some(Link::default());
    assert!(crate::spool::is_key(&now_playing(&order).thumb));
    let chapters = planned(&order).playing.unwrap().chapters;
    assert!(chapters[0].thumb.is_empty() && crate::spool::is_key(&chapters[1].thumb));
}
