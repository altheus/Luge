//! Whole plays against a pretend server, pages and player: what goes out for what comes in.
mod ladder;
mod p7_consent;
mod captions;
mod control;
mod devices;
mod parts;
mod sleep;
mod pinned;
mod rc50_playback;
#[path = "rooms/trial.rs"]
mod room_tests;
mod recovery;
mod replacement;
use super::desk::{Out, LEFT};
use super::play::{Films, Kept};
use super::{id, text};
use serde_json::{json, Value};
use spool_handoff::{Command, Event, Failure, Order, State, Want};

/// A trial: the time, and what went out and isn't looked at yet.
struct Trial { films: Films, now: u64, settings: Value, asks: Vec<Value>, player: Vec<Command>, sockets: Vec<crate::socket::Order>, pages: Vec<Value>, kept: Option<String> }
impl Trial {
    fn new() -> Trial { Trial { films: Films::default(), now: 1000, settings: json!({}), asks: vec![], player: vec![], sockets: vec![], pages: vec![], kept: None } }
    fn take(&mut self) {
        while let Some(out) = self.films.desk.out.pop_front() {
            match out {
                Out::Page(p) if p["is"] == "ask" => self.asks.push(p),
                Out::Page(p) => self.pages.push(p),
                Out::Player(c) => {
                    // plx_fel_check clears a failed parser on every non-P7 Load.
                    // An 8.1 order retains the encoded P7 metadata for demux.
                    if let Command::Play { order } = &c {
                        if order.local_p81 || order.video.dolby_vision.is_none_or(|dv| dv.profile != 7) {
                            super::play::p7::TEST_FAILED.with(|p| p.set(false));
                        }
                    }
                    self.player.push(c);
                }
                Out::Socket(c) => self.sockets.push(c),
                Out::Keep(LEFT, v) => self.kept = v,
                _ => {}
            }
        }
    }
    fn tell(&mut self, message: Value) -> Value {
        let said = self.films.tell(self.now, &message, Kept { settings: self.settings.clone(), left: self.kept.clone() });
        self.take();
        said
    }
    fn event(&mut self, event: Event) { self.films.event(self.now, &event); self.take() }
    /// Time passes, with everything that is due on the way.
    fn wait(&mut self, ms: u64) {
        let end = self.now + ms;
        for _ in 0..1000 {
            let Some(at) = self.films.next().filter(|at| *at <= end) else { self.now = end; return };
            self.now = at.max(self.now);
            self.films.tick(self.now);
            self.take();
        }
        panic!("it never rests");
    }
    /// The first question to that path, taken out.
    fn asked(&mut self, path: &str) -> Value {
        let at = self.asks.iter().position(|a| text(&a["path"]).ends_with(path)).unwrap_or_else(|| panic!("{path} wasn't asked: {:?}", self.asks.iter().map(|a| text(&a["path"])).collect::<Vec<_>>()));
        let mut ask = self.asks.remove(at);
        ask["body"] = serde_json::from_str(text(&ask["body"])).unwrap_or_default();
        ask
    }
    fn quiet(&self, path: &str) -> bool { !self.asks.iter().any(|a| text(&a["path"]).ends_with(path)) }
    fn answer(&mut self, ask: &Value, status: u16, body: Value) { self.tell(json!({ "do": "answer", "id": ask["id"], "status": status, "body": body.to_string(), "server": "https://silo.test", "profile": "p" })); }
    fn order(&self) -> &Order { self.player.iter().rev().find_map(|c| if let Command::Play { order } = c { Some(&**order) } else { None }).expect("an order") }
    fn orders(&self) -> usize { self.player.iter().filter(|c| matches!(c, Command::Play { .. })).count() }
    fn over(&self) -> &Value { self.pages.iter().rev().find(|p| p["is"] == "over").expect("it is over") }
    fn open(&mut self, n: u64, more: Value) {
        let mut open = json!({ "do": "open", "n": n, "item": "m1", "server": "https://silo.test", "profile": "p", "heads": { "Authorization": "x" }, "title": { "main": "A" }, "choices": {}, "count": 0 });
        open.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        self.tell(open);
    }
    fn watch(&mut self, n: u64) {
        self.tell(json!({ "do": "watch", "n": n, "watch": { "versions": [file(7, "1080p"), file(8, "2160p")], "user_data": { "position_seconds": 50 } } }));
    }
    fn server(&mut self) { let ask = self.asked("/capabilities"); self.answer(&ask, 200, json!({ "installation_id": "i", "features": [] })) }
    fn dress(&mut self, n: u64) { assert_eq!(self.pages.pop().unwrap()["is"], "dress"); self.tell(json!({ "do": "dress", "n": n, "dress": { "title": { "main": "A" }, "subtitle": -1 } })); }
    fn extras(&mut self, n: u64, mut extras: Value) { extras["all"] = true.into(); self.tell(json!({ "do": "extras", "n": n, "extras": extras })); }
    /// From Play to the picture, with the next episode there.
    fn playing(url: &str) -> Trial {
        let mut t = Trial::new();
        t.open(1, json!({}));
        t.server();
        t.watch(1);
        let start = t.asked("/start");
        t.answer(&start, 200, plan("s1", 8, url));
        t.dress(1);
        t.extras(1, json!({ "plays_on": true, "next": { "main": "B" } }));
        t
    }
    fn renew_base(&mut self, session: &str, track: i64) {
        assert!(self.order().local_p81);
        assert!(!super::play::p7::TEST_FAILED.with(|p| p.get()));
        let order_id = self.order().id.clone();
        let at_ms = self.order().start_ms;
        self.event(Event::Wanted { order_id:order_id.clone(), at_ms, what:Want::NewLink, auto:false, reason:None });
        let ask = self.asked(&format!("/playback/{session}/replan"));
        let who = &self.films.play.as_ref().unwrap().who;
        let mut reply = plan(session, 8, "/renewed");
        reply["playback_plan"]["selected_tracks"]["audio"]["index"] = track.into();
        self.tell(json!({"do":"answer","id":ask["id"],"status":200,"body":reply.to_string(),
            "server":who.server,"profile":who.profile}));
        assert!(matches!(self.player.last(), Some(Command::Renew { order_id:id, media, .. })
            if *id == order_id && media.url.0.ends_with("/renewed")));
        assert!(self.quiet("/start") && self.quiet(&format!("/playback/{session}")));
    }

    fn picture(&mut self) { let order_id = self.order().id.clone(); self.event(Event::Started { order_id, at_ms: 43_000, took: Default::default() }) }
    fn progress(&mut self, at_ms: u64, state: State) { let order_id = self.order().id.clone(); self.event(Event::Progress { order_id, at_ms, state }) }
    fn wants(&mut self, what: Want, auto: bool) { let order_id = self.order().id.clone(); self.event(Event::Wanted { order_id, at_ms: 100_000, what, auto, reason: None }) }
    fn fails(&mut self, why: Failure) { let order_id = self.order().id.clone(); self.event(Event::Failed { order_id, at_ms: 0, why, attempted_audio: None, retry_at_ms: None, renewal_rejected: false, message: String::new() }) }
}
fn file(id: u64, resolution: &str) -> Value { json!({ "file_id": id.to_string(), "resolution": resolution, "codec_video": "hevc", "audio_tracks": [{ "language": "en", "codec": "ac3" }, { "language": "de", "codec": "ac3" }] }) }
fn plan(session: &str, file: u64, url: &str) -> Value {
    json!({ "outcome": "playable", "playback_plan": { "session_id": session, "plan_id": "p", "plan_attempt_key": "k", "delivery": "original_http", "effective_media_file_id": file, "stream": { "url": url }, "source": { "duration_seconds": 120 }, "selected_tracks": { "audio": { "index": 0 } } } })
}
fn problem(name: &str) -> Value { json!({ "type": format!("/problems/{name}") }) }

#[test]
fn passthrough_refusal_stops_once_and_never_asks_the_server_to_convert() {
    let mut t = Trial::playing("/file");
    let old = t.order().id.clone();
    t.event(Event::Failed { order_id: "stale".into(), at_ms: 0, why: Failure::Passthrough,
        attempted_audio: None, retry_at_ms: None, renewal_rejected: false, message: String::new() });
    assert!(t.quiet("/playback/s1"));
    t.fails(Failure::Passthrough);
    let offer = t.over().clone();
    assert_eq!(offer["offerLocalAudio"], "8");
    assert_eq!(offer["sound"], 0);
    assert!(!offer["audioMix"].is_null());
    assert_eq!(offer["at"], 43.0);
    assert!(offer.get("offerConversion").is_none() && offer.get("offerP81").is_none());
    t.event(Event::Failed { order_id: old, at_ms: 0, why: Failure::Passthrough,
        attempted_audio: None, retry_at_ms: None, renewal_rejected: false, message: String::new() });
    assert_eq!(t.player.iter().filter(|c| matches!(c, Command::Stop)).count(), 1);
    assert_eq!(t.asked("/playback/s1")["method"], "DELETE");
    assert!(t.quiet("/playback/s1"));
    assert!(t.quiet("/replan") && t.quiet("/start"));
    assert_eq!(t.orders(), 1);
}

#[test]
fn losing_the_receiver_while_a_version_is_being_replaced_never_offers_the_new_file() {
    let mut t = Trial::playing("/f");
    t.picture();
    let start = switch_to(&mut t, 7, "s1");
    t.fails(Failure::Passthrough);
    assert!(t.over().get("offerLocalAudio").is_none());
    t.answer(&start, 200, plan("s2", 7, "/g"));
    assert_eq!(t.orders(), 1);
    assert_eq!(t.asked("/playback/s2")["method"], "DELETE");
}

#[test]
fn local_audio_retry_is_bound_to_the_mix_and_does_not_rewind_again() {
    for changed in [false, true] {
        let mut t = Trial::playing("/file");
        t.fails(Failure::Passthrough);
        let offer = t.over().clone();
        let mut mix = offer["audioMix"].clone();
        if changed { mix[0] = json!("dts") }
        t.open(2, json!({"start":43,"localAudio":"8","audioMix":mix,
            "choices":{"fileId":"8","audioIndex":0,"pinsVersion":true}}));
        t.watch(2);
        assert!(t.quiet("/start"), "wait for the previous session to close");
        let stop = t.asked("/playback/s1");
        t.answer(&stop, 200, json!({}));
        if changed {
            assert!(t.quiet("/start"));
            assert_eq!(t.over()["n"], 2);
            continue;
        }
        let next = t.asked("/start");
        t.answer(&next, 200, plan("s2", 8, "/file"));
        t.dress(2);
        t.extras(2, json!({}));
        assert!(t.order().local_audio && !t.order().local_p81);
        assert_eq!(t.order().start_ms, 43_000);
        t.fails(Failure::Passthrough);
        assert!(t.over().get("offerLocalAudio").is_none(), "no loop");
    }
}

#[test]
fn a_new_server_gets_original_sidecars_and_only_the_delivery_gets_the_codec_promise() {
    let offered = ["subrip_sidecar_v1", "multipart_item_timeline_v1", "explicit_codec_lists_v1"];
    for newer in [false, true] {
        let mut t = Trial::new();
        t.open(1, json!({}));
        t.watch(1);
        let caps = t.asked("/capabilities");
        let body = |modern: bool| json!({"installation_id":"i", "features": if modern { &offered[..] } else { &[] }});
        t.answer(&caps, 200, body(newer));
        let first = t.asked("/start");
        let features = first["body"]["client_features"].as_array().unwrap();
        assert_eq!(features.contains(&json!("subrip_sidecar_v1")), newer);
        assert_eq!(features.contains(&json!("multipart_item_timeline_v1")), newer);
        assert!(!features.contains(&json!("explicit_codec_lists_v1")));
        let ways = &first["body"]["client_playback_context"]["deliveries"];
        let original = &ways["original_http"];
        assert_eq!(original["features"].as_array().unwrap().contains(&json!("explicit_codec_lists_v1")), newer);
        assert_eq!(original["video_codecs"], json!(["h264","hevc"]));
        for codec in ["truehd", "dts"] { assert!(original["audio_decode_codecs"].as_array().unwrap().contains(&json!(codec))) }
        for kind in ["hls", "progressive"] { assert_eq!(ways[kind]["enabled"], false) }
        t.answer(&first, 200, plan("one", 8, "/file"));
        t.dress(1);
        t.extras(1, json!({}));
        t.picture();
        // A server update during a film cannot change its subtitles or progress contract.
        let who = t.films.play.as_ref().unwrap().who.clone();
        assert!(t.films.desk.is(&who, &body(!newer)));
        t.wants(Want::NewLink, false);
        let again = t.asked("/replan");
        assert_eq!(again["body"]["client_features"], first["body"]["client_features"]);
    }
}

#[test]
fn profile_seven_keeps_the_layer_and_sound_when_the_origin_replaces_a_node() {
    check_node_replacement(false);
}

#[test]
fn midfilm_node_loss_keeps_fel_and_the_original_truehd_or_dts_track() {
    check_node_replacement(true);
}

fn check_node_replacement(after_picture: bool) {
    use spool_handoff::{Delivery, Layer};

    // The source on an older server can omit audio_channels. The file still
    // tells us these tracks have more than two channels, also on a replan.
    let version = json!({
        "file_id":"416", "resolution":"2160p", "container":"mkv", "codec_video":"hevc", "hdr":true,
        "video_tracks":[{"width":3840,"height":2160,"dv_profile":7,"dv_level":6,
                         "dv_bl_compat_id":6,"dv_el_present":true,"dv_enhancement_layer":"fel"}],
        "audio_tracks":[{"index":0,"codec":"truehd","profile":"Dolby TrueHD + Dolby Atmos","channels":8},
                        {"index":1,"codec":"dts","profile":"DTS-HD MA","channels":6},
                        {"index":2,"codec":"dts","profile":"DTS","channels":6}]
    });
    for (n, track) in version["audio_tracks"].as_array().unwrap().iter().enumerate() {
        let mut t = Trial::new();
        t.open(1, json!({"choices":{"audioIndex":n}}));
        t.server();
        t.tell(json!({"do":"watch", "n":1, "watch":{"versions":[version]}}));
        let start = t.asked("/start");
        assert_eq!(start["body"]["file_id"], "416");
        assert_eq!(start["body"]["audio_track_id"], format!("file:416:audio:{n}"));
        let accepted = |url| {
            let mut answer = plan("s1", 416, url);
            answer["playback_plan"]["selected_tracks"]["audio"]["index"] = n.into();
            answer
        };
        let check = |order: &Order| {
            assert_eq!(order.delivery, Delivery::File);
            assert!(order.settings.as_ref().unwrap().dolby_vision);
            let dv = order.video.dolby_vision.as_ref().unwrap();
            assert_eq!((dv.profile, dv.bl_compat_id, dv.enhancement_layer, dv.layer), (7, 6, true, Some(Layer::Fel)));
            let sound = &order.audio[n];
            assert_eq!(order.selected_audio.as_ref(), Some(&sound.id));
            assert_eq!((sound.ordinal, sound.codec.as_str(), sound.profile.as_str()), (n as u32, text(&track["codec"]), text(&track["profile"])));
            assert_eq!(sound.atmos, n == 0);
        };
        t.answer(&start, 200, accepted("https://node.test/f"));
        t.dress(1);
        t.extras(1, json!({}));
        check(t.order());
        if after_picture {
            t.picture();
            t.progress(45_200, State::Buffering);
            t.fails(Failure::Network);
        } else {
            t.fails(Failure::Media);
        }
        let again = t.asked("/playback/s1/replan");
        assert_eq!(again["body"]["failure"]["classification"], "sourceRefused");
        assert_eq!(again["body"]["selected_tracks"]["audio"]["index"], n);
        for request in [&start, &again] {
            let body = &request["body"];
            let ways = &body["client_playback_context"]["deliveries"];
            assert_eq!(body["quality_preference"], "original");
            assert_eq!(ways["original_http"]["audio_decode_codecs"], json!(["aac","ac3","eac3","truehd","dts"]));
            assert_eq!(ways["original_http"]["audio_decode_codecs"], body["client_capabilities"]["codecs_audio"]);
            assert!(ways["original_http"]["enabled"] == true && ways["hls"]["enabled"] == false && ways["progressive"]["enabled"] == false);
        }
        t.answer(&again, 200, accepted("/f"));
        t.dress(1);
        check(t.order());
        // Once the origin also fails, offer its base to the page without
        // another node attempt, a sound change or a server conversion.
        t.fails(if after_picture { Failure::Decoder } else { Failure::Media });
        assert_eq!(t.over()["offerP81"], "416");
        assert_eq!(t.over()["sound"], n);
        assert_eq!(t.orders(), 2);
        assert!(t.quiet("/replan") && t.quiet("/start") && t.player.contains(&Command::Stop));
        assert_eq!(t.over()["how"], "back");
    }
}

#[test]
fn a_film_from_play_to_the_stop() {
    let mut t = Trial::new();
    t.open(1, json!({}));
    assert!(matches!(&t.player[..], [Command::Opening { title, .. }] if title.main == "A"));
    t.watch(1);
    assert!(t.quiet("/start"), "the server isn't known yet");
    t.server();
    let start = t.asked("/start");
    assert_eq!((&start["body"]["file_id"], &start["body"]["start_position"], &start["body"]["installation_id"]), (&json!("8"), &json!(43.0), &json!("i")), "the best file, 7 s before the saved place");
    t.answer(&start, 200, plan("s1", 8, "/f?st=1"));
    t.dress(1);
    assert_eq!(t.orders(), 0, "markers are on their way");
    t.wait(1500);
    let Command::Opening { order_id, .. } = &t.player[0] else { panic!() };
    assert_eq!((&t.order().id, t.order().start_ms, t.order().selected_audio.as_deref()), (order_id, 43_000, Some("a0")));
    t.picture();
    t.progress(48_000, State::Playing);
    t.wait(10_000);
    let report = t.asked("/progress");
    assert_eq!((&report["body"]["sequence"], &report["body"]["position"], &report["body"]["is_paused"]), (&json!(1), &json!(48.0), &json!(false)));
    t.progress(50_000, State::Paused);
    assert!(t.quiet("/progress"), "one at a time");
    t.answer(&report, 200, json!({}));
    assert_eq!(t.asked("/progress")["body"]["is_paused"], true);
    assert!(t.kept.as_ref().unwrap().contains("s1"));
    t.tell(json!({ "do": "stop" }));
    let stop = t.asked("/playback/s1");
    assert_eq!((&stop["method"], &stop["body"]["sequence"], &stop["body"]["position"]), (&json!("DELETE"), &json!(3), &json!(50.0)));
    assert_eq!((t.player.last(), &t.over()["how"], &t.over()["at"], t.kept.as_ref()), (Some(&Command::Stop), &json!("back"), &json!(50.0), None));
    t.answer(&stop, 200, json!({}));
    assert_eq!(t.pages.last().unwrap()["is"], "stopped");
    assert_eq!(t.films.next(), None);
}
#[test]
fn a_viewer_gone_before_the_session_is_there_leaves_none_open() {
    let mut t = Trial::new();
    t.open(1, json!({}));
    t.server();
    t.watch(1);
    let start = t.asked("/start");
    let Command::Opening { order_id, .. } = t.player[0].clone() else { panic!() };
    t.event(Event::Closing { order_id: Some(order_id), at_ms: 0, exit_app: false });
    assert_eq!(t.over()["how"], "back");
    t.answer(&start, 200, plan("s1", 8, "/f"));
    assert_eq!(t.asked("/playback/s1")["method"], "DELETE");
    assert_eq!(t.orders(), 0);
}
#[test]
fn a_server_not_ready_is_asked_the_same_again() {
    let mut t = Trial::new();
    t.open(1, json!({}));
    t.server();
    t.watch(1);
    let first = t.asked("/start");
    t.answer(&first, 503, json!({}));
    t.wait(1000);
    let second = t.asked("/start");
    assert_eq!(first["body"], second["body"]);
    t.answer(&second, 0, json!({}));
    for _ in 0..10 { t.wait(5000); if t.quiet("/start") { break } let ask = t.asked("/start"); t.answer(&ask, 0, json!({})) }
    assert_eq!(t.over()["how"], "back");
    assert!(text(&t.over()["notice"]).contains("can't be reached"));
}
#[test]
fn a_new_installation_or_a_retryable_no_gets_one_new_attempt() {
    for (status, body, asks_again) in [(409, problem("installation_changed"), true), (200, json!({ "outcome": "terminal", "terminal": { "reason": "slots", "retryable": true } }), false)] {
        let mut t = Trial::new();
        t.open(1, json!({}));
        t.server();
        t.watch(1);
        let first = t.asked("/start");
        t.answer(&first, status, body.clone());
        if asks_again { t.server() }
        let second = t.asked("/start");
        assert_ne!(first["body"]["playback_attempt_id"], second["body"]["playback_attempt_id"]);
        t.answer(&second, status, body);
        assert_eq!(t.over()["how"], "back", "once is enough");
    }
}
#[test]
fn an_original_refusal_can_retry_the_same_file_but_unsolicited_hls_is_retired() {
    let terminal = json!({ "outcome": "terminal", "terminal": { "reason": "no_playable_file" } });
    let mut hls = plan("s1", 8, "/f");
    hls["playback_plan"]["delivery"] = "server_hls".into();
    for (cap, answer, how) in [(1080, terminal.clone(), "cannot"), (2160, terminal, "back"), (2160, hls, "back")] {
        let mut t = Trial::new();
        t.open(1, json!({ "cap": cap }));
        t.server();
        t.watch(1);
        let start = t.asked("/start");
        t.answer(&start, 200, answer.clone());
        assert_eq!(t.over()["how"], how);
        assert_eq!(!t.quiet("/playback/s1"), answer["outcome"] == "playable", "a converted session is stopped");
        if answer["outcome"] == "playable" {
            assert_ne!(t.over()["autoConvert"], true);
            assert_eq!(t.over()["notice"], "Silo couldn’t send the original 4K file.");
        } else {
            assert_eq!(t.over()["autoConvert"], true);
            assert_eq!(t.over()["offerConversion"], if cap == 2160 { "8" } else { "7" });
            assert!(t.over()["notice"].is_null());
        }
        assert_eq!(t.orders(), 0);
    }
}
#[test]
fn hdr_off_needs_another_picture_than_the_files() {
    let mut t = Trial::new();
    t.settings = json!({ "player.hdr_enabled": true });
    t.open(1, json!({"video":{"hdr":false}}));
    let mut hdr = file(7, "1080p");
    hdr["hdr"] = true.into();
    t.tell(json!({ "do": "watch", "n": 1, "watch": { "versions": [hdr] } }));
    assert_eq!(t.over()["how"], "cannot");
}
#[test]
fn a_failed_node_makes_way_for_the_main_server_once() {
    let mut t = Trial::playing("https://node.test/f");
    t.fails(Failure::Media);
    let replan = t.asked("/playback/s1/replan");
    assert_eq!((&replan["body"]["operation"], &replan["body"]["failure"]["classification"]), (&json!("failure_recovery"), &json!("sourceRefused")));
    t.answer(&replan, 200, plan("s1", 8, "/f"));
    let first = t.order().id.clone();
    t.dress(1);
    assert!(t.orders() == 2 && t.order().id != first);
    t.fails(Failure::Media);
    assert!(t.quiet("/replan"));
    assert_eq!(t.over()["how"], "back", "4K: the end");
}
#[test]
fn a_node_that_stays_away_isnt_the_files_fault() {
    let mut t = Trial::playing("https://node.test/f");
    t.fails(Failure::Network);
    let replan = t.asked("/replan");
    t.answer(&replan, 200, json!({ "outcome": "terminal", "terminal": { "reason": "none" } }));
    // Refused, so the first failure counts: the network, for which the plan is asked again.
    assert_eq!(t.asked("/replan")["body"]["operation"], "track_change");
}

fn seek(t: &mut Trial, seconds: f64) {
    assert_eq!(t.tell(json!({ "do": "command", "name": "seek", "seconds": seconds })), Value::Null);
}
fn switch_to(t: &mut Trial, file: u64, old: &str) -> Value {
    assert_eq!(t.tell(json!({ "do": "command", "name": "set_quality", "value": format!("file-{file}") })), Value::Null);
    let stop = t.asked(&format!("/playback/{old}"));
    t.answer(&stop, 200, json!({}));
    t.asked("/start")
}

#[test]
fn a_phone_seek_during_a_file_change_reaches_both_players_even_if_the_old_position_arrives_late() {
    let mut t = Trial::playing("/f");
    t.picture();
    let start = switch_to(&mut t, 7, "s1");
    seek(&mut t, 60.0);
    seek(&mut t, 82.25);
    assert!(matches!(t.player.last(), Some(Command::Seek { to_ms: 82_250 })), "no delay if the old film is still playing");
    t.progress(43_100, State::Playing);
    t.progress(43_200, State::Buffering);
    t.answer(&start, 200, plan("s2", 7, "/g"));
    t.dress(1);
    assert_eq!(t.order().start_ms, 82_250);
    assert_eq!(t.orders(), 2);
}

#[test]
fn a_phone_seek_while_opening_is_bounded_by_the_title_and_does_not_spill_into_the_next_film() {
    let mut t = Trial::new();
    t.open(1, json!({}));
    t.server();
    t.watch(1);
    let first = t.asked("/start");
    seek(&mut t, 240.0);
    t.answer(&first, 200, plan("s1", 8, "/f"));
    t.dress(1);
    t.extras(1, json!({}));
    assert_eq!(t.order().start_ms, 120_000);
    let second = switch_to(&mut t, 7, "s1");
    seek(&mut t, 85.0);
    t.open(2, json!({ "start": 10.0 }));
    t.watch(2);
    assert!(t.quiet("/start"));
    t.answer(&second, 200, plan("s2", 7, "/g"));
    let stop = t.asked("/playback/s2");
    assert_eq!(stop["n"], 1);
    assert!(stop["body"].get("position").is_none());
    assert!(t.quiet("/start"));
    t.answer(&stop, 204, Value::Null);
    let start = t.asked("/start");
    t.answer(&start, 200, plan("s3", 8, "/next"));
    t.dress(2);
    t.extras(2, json!({}));
    // The next film gets its own normal seven-second resume rewind.
    assert_eq!(t.order().start_ms, 3_000);
}

#[test]
fn a_phone_seek_while_the_origin_replaces_a_node_is_kept_on_the_new_order() {
    let mut t = Trial::playing("https://node.test/f");
    t.fails(Failure::Media);
    let asked = t.asked("/replan");
    seek(&mut t, 77.0);
    t.answer(&asked, 200, plan("s1", 8, "/g"));
    t.dress(1);
    assert_eq!(t.order().start_ms, 77_000);
}

#[test]
fn a_phone_seek_that_landed_during_a_slow_change_does_not_rewind_the_new_order() {
    let mut t = Trial::playing("/f");
    t.picture();
    let start = switch_to(&mut t, 7, "s1");
    seek(&mut t, 22.0);
    t.now += 4000;
    t.progress(25_200, State::Playing);
    t.answer(&start, 200, plan("s2", 7, "/g"));
    t.dress(1);
    assert_eq!(t.order().start_ms, 25_200);
}

#[test]
fn a_phone_seek_during_renewal_is_immediate_and_does_not_survive_the_renewal() {
    let mut t = Trial::playing("/f");
    t.picture();
    t.wants(Want::NewLink, false);
    let asked = t.asked("/replan");
    seek(&mut t, 8.0);
    assert!(matches!(t.player.last(), Some(Command::Seek { to_ms: 8_000 })));
    t.answer(&asked, 200, plan("s1", 8, "/g"));
    assert_eq!(t.orders(), 1);
    t.progress(17_000, State::Playing);
    let start = switch_to(&mut t, 7, "s1");
    t.answer(&start, 200, plan("s2", 7, "/h"));
    t.dress(1);
    assert_eq!(t.order().start_ms, 17_000);
}
#[test]
fn an_address_that_ran_out_is_renewed_and_the_film_plays_on() {
    let mut t = Trial::playing("/f?st=1");
    t.picture();
    t.wants(Want::NewLink, false);
    let replan = t.asked("/replan");
    t.answer(&replan, 200, plan("s1", 8, "/f?st=2"));
    assert!(matches!(t.player.last(), Some(Command::Renew { media, .. }) if media.url.0.ends_with("st=2") && media.headers.is_empty()));
    // Turned down again at once: the sign-in goes with it.
    t.wants(Want::NewLink, false);
    let replan = t.asked("/replan");
    t.answer(&replan, 200, plan("s1", 8, "/f?st=3"));
    assert!(matches!(t.player.last(), Some(Command::Renew { media, .. }) if media.headers.len() == 1));
    assert_eq!(t.orders(), 1);
}
#[test]
fn a_session_that_is_gone_or_stale_is_followed_by_another_at_the_same_place() {
    for (status, body) in [(404, json!({})), (409, problem("plan_conflict"))] {
        let mut t = Trial::playing("/f");
        t.picture();
        t.wants(Want::NewLink, false);
        let replan = t.asked("/replan");
        t.answer(&replan, status, body);
        assert!(t.quiet("/start"), "one session at a time");
        let stop = t.asked("/playback/s1");
        t.answer(&stop, 404, json!({}));
        let start = t.asked("/start");
        assert_eq!((&start["body"]["start_position"], &start["body"]["audio_track_index"]), (&json!(100.0), &json!(0)));
        t.answer(&start, 200, plan("s2", 8, "/f?st=2"));
        assert!(matches!(t.player.last(), Some(Command::Renew { .. })));
    }
}
#[test]
fn a_session_ended_on_purpose_isnt_started_again() {
    let mut t = Trial::playing("/f");
    t.picture();
    t.wait(10_000);
    let report = t.asked("/progress");
    t.answer(&report, 410, json!({ "type": "/problems/playback_session_ended", "reason": "admin" }));
    assert_eq!((&t.over()["how"], &t.over()["notice"]), (&json!("back"), &json!("An administrator stopped playback.")));
    assert!(t.quiet("/start"));
}
#[test]
fn a_conflicting_report_changes_nothing() {
    let mut t = Trial::playing("/f");
    t.picture();
    t.wait(10_000);
    let report = t.asked("/progress");
    t.answer(&report, 409, problem("progress_conflict"));
    assert!(t.asks.is_empty());
}
#[test]
fn midfilm_node_loss_asks_for_the_same_original_at_the_last_sample_first() {
    let mut t = Trial::new();
    t.open(1, json!({}));
    t.server();
    t.watch(1);
    let start = t.asked("/start");
    let original = |url: &str| {
        let mut reply = plan("s1", 8, url);
        reply["playback_plan"]["subtitle"] = json!({"inventory":[{"combined_index":0,"source":"embedded","codec":"srt"}]});
        reply
    };
    t.answer(&start, 200, original("https://node.test/f"));
    t.dress(1);
    t.extras(1, json!({}));
    t.picture();
    t.event(Event::Tracks { order_id: t.order().id.clone(), audio: Some("a1".into()), subtitle: Some("s0".into()), secondary_subtitle:None });
    t.progress(45_200, State::Playing);
    t.wait(1_500); // No newer position on the failure.
    t.fails(Failure::Network);
    let replan = t.asked("/playback/s1/replan");
    let body = &replan["body"];
    assert_eq!(body["operation"], "failure_recovery");
    assert_eq!(body["failure"]["classification"], "sourceRefused");
    assert_eq!(body["playback_attempt_id"], start["body"]["playback_attempt_id"]);
    assert_eq!(body["attempted_plan_keys"], json!([]));
    assert_eq!(body["quality_preference"], "original");
    assert_eq!(body["position_seconds"], 45.2);
    assert_eq!(body["selected_tracks"]["audio"]["id"], "file:8:audio:1");
    t.answer(&replan, 200, original("/f"));
    t.dress(1);
    assert_eq!((t.orders(), t.order().start_ms), (2, 45_200));
    assert_eq!(t.order().media.url.0, "https://silo.test/api/v2/f");
    assert_eq!(t.order().selected_audio.as_deref(), Some("a1"));
    assert_eq!(t.order().selected_subtitle.as_deref(), Some("s0"));
    t.picture();
    t.fails(Failure::Network);
    assert!(t.quiet("/replan") && t.quiet("/start"));
    t.wait(999);
    assert!(t.quiet("/replan"));
    t.wait(1);
    assert_eq!(t.asked("/replan")["body"]["operation"], "track_change");
}
#[test]
fn midfilm_node_loss_only_reports_one_refusal_per_attempt() {
    let mut t = Trial::playing("https://node.test/f");
    t.picture();
    t.progress(45_200, State::Buffering);
    t.fails(Failure::Network);
    let first = t.asked("/replan");
    assert_eq!(first["body"]["failure"]["classification"], "sourceRefused");
    t.answer(&first, 200, plan("s1", 8, "/main"));
    t.dress(1);
    t.picture();
    t.wait(61_000); // Outside the fast repeat guard, still the same attempt.
    t.fails(Failure::Network);
    let next = t.asked("/replan");
    assert_eq!(next["body"]["playback_attempt_id"], first["body"]["playback_attempt_id"]);
    assert_eq!(next["body"]["operation"], "track_change");
}
#[test]
fn a_dry_film_is_ordered_again_and_a_quick_repeat_backs_off() {
    let mut t = Trial::playing("/f");
    t.picture();
    t.progress(60_000, State::Buffering);
    t.fails(Failure::Network);
    let replan = t.asked("/replan");
    assert_eq!(replan["body"]["operation"], "track_change");
    t.answer(&replan, 200, plan("s1", 8, "/f"));
    t.dress(1);
    assert_eq!((t.orders(), t.order().start_ms), (2, 60_000));
    t.picture();
    t.fails(Failure::Network);
    t.wait(999);
    assert!(t.quiet("/replan"));
    t.wait(1);
    assert_eq!(t.asked("/replan")["body"]["operation"], "track_change");
}
#[test]
fn the_next_episode_follows_and_the_player_waits_for_it() {
    let mut t = Trial::playing("/f");
    t.picture();
    assert_eq!(t.order().up_next.map(|u| u.auto), Some(true));
    t.wants(Want::Next, true);
    assert_eq!((&t.over()["how"], &t.over()["count"]), (&json!("next"), &json!(1)));
    let stop = t.asked("/playback/s1");
    assert!(!t.player.contains(&Command::Stop));
    t.open(2, json!({ "goes_on": true, "count": 1 }));
    t.watch(2);
    assert!(t.quiet("/start"), "the last session is being stopped");
    t.answer(&stop, 200, json!({}));
    t.asked("/start");
    t.wait(6000);
    assert!(!t.player.contains(&Command::Stop), "it has its film");
}
// A stream can have been reserved on the server while its successful
// reply is still on the way. A replacement must not race that reservation.
fn cancelled_start() -> (Trial, Value) {
    let mut t = Trial::new();
    t.open(1, json!({}));
    t.server();
    t.watch(1);
    let first = t.asked("/start");
    let Command::Opening { order_id, .. } = t.player[0].clone() else { panic!() };
    t.event(Event::Closing { order_id: Some(order_id), at_ms: 0, exit_app: false });
    assert_eq!(t.over()["how"], "back");
    (t, first)
}

#[test]
fn replacing_a_cancelled_start_waits_for_the_late_session_and_its_delete() {
    let (mut t, first) = cancelled_start();
    t.open(2, json!({"item":"m2"}));
    t.watch(2);
    assert!(t.quiet("/start"), "the previous POST may still occupy the sole stream");
    t.wait(40);
    t.answer(&first, 200, plan("late", 8, "/file"));
    let stop = t.asked("/playback/late");
    assert_eq!(stop["n"], 1);
    assert!(stop["body"].get("position").is_none());
    assert!(t.quiet("/start"), "the previous session has not stopped yet");
    t.answer(&stop, 204, Value::Null);
    let second = t.asked("/start");
    assert_eq!(second["n"], 2);
    t.answer(&second, 200, plan("second", 8, "/b"));
    t.dress(2);
    t.extras(2, json!({}));
    assert_eq!(t.orders(), 1);
    assert!(t.quiet("/start"));
}

#[test]
fn replacing_a_cancelled_start_continues_immediately_on_refusal() {
    let (mut t, first) = cancelled_start();
    t.open(2, json!({"item":"m2"}));
    t.watch(2);
    assert!(t.quiet("/start"));
    t.answer(&first, 403, json!({}));
    assert_eq!(t.asked("/start")["n"], 2);
    assert!(t.quiet("/start"));
}

#[test]
fn replacing_a_cancelled_start_twice_only_sends_the_last_choice() {
    let (mut t, first) = cancelled_start();
    t.open(2, json!({"item":"m2"}));
    t.watch(2);
    t.tell(json!({"do":"stop","n":2}));
    t.open(3, json!({"item":"m3"}));
    t.watch(3);
    t.answer(&first, 200, plan("late", 8, "/a"));
    let stop = t.asked("/playback/late");
    assert!(t.quiet("/start"));
    t.answer(&stop, 204, Value::Null);
    assert_eq!(t.asked("/start")["n"], 3);
    assert!(t.quiet("/start"));
}

#[test]
fn replacing_a_cancelled_start_recognises_the_same_origin_but_respects_mounts() {
    for (server, same) in [
        ("https://SILO.test/", true),
        ("https://Silo.test:443", true),
        ("https://silo.test:444", false),
        ("https://silo.test/other", false),
    ] {
        let (mut t, first) = cancelled_start();
        t.open(2, json!({"server":server,"item":"m2"}));
        t.server();
        t.watch(2);
        assert_eq!(t.quiet("/start"), same, "{server}");
        t.answer(&first, 403, json!({}));
        assert_eq!(t.asked("/start")["n"], 2);
        assert!(t.quiet("/start"));
    }
}

#[test]
fn replacing_a_cancelled_start_never_delays_a_different_server() {
    let (mut t, _) = cancelled_start();
    t.open(2, json!({"server":"https://other.invalid","item":"m2"}));
    t.server();
    t.watch(2);
    assert_eq!(t.asked("/start")["n"], 2);
}

#[test]
fn replacing_a_cancelled_start_never_hangs_or_opens_after_a_timeout() {
    let (mut t, first) = cancelled_start();
    t.open(2, json!({"item":"m2"}));
    t.watch(2);
    t.wait(8_001);
    assert_eq!(t.over()["n"], 2);
    assert_eq!(t.over()["notice"], super::play::SWITCHING);
    assert!(t.quiet("/start"));
    t.answer(&first, 200, plan("late", 8, "/file"));
    let stop = t.asked("/playback/late");
    assert_eq!(stop["n"], 1);
    assert!(stop["body"].get("position").is_none());
    t.answer(&stop, 204, Value::Null);
    t.wait(1_000);
    assert!(t.quiet("/start") && t.orders() == 0);
}

#[test]
fn replacing_a_cancelled_start_honours_the_same_server_across_profiles() {
    let (mut t, first) = cancelled_start();
    t.open(2, json!({"item":"m2","profile":"other","server":"https://silo.test/"}));
    t.server();
    t.watch(2);
    t.wait(3_100);
    assert!(t.quiet("/start"));
    t.answer(&first, 200, plan("late", 8, "/file"));
    let stop = t.asked("/playback/late");
    assert!(t.quiet("/start"));
    t.answer(&stop, 204, Value::Null);
    assert_eq!(t.asked("/start")["n"], 2);
}

#[test]
fn an_older_plan_or_stop_does_not_shorten_a_capabilities_retry() {
    for late_start in [true, false] {
        let (mut t, old) = if late_start {
            cancelled_start()
        } else {
            let mut t = Trial::playing("/old");
            t.tell(json!({"do":"drop","n":1}));
            let stop = t.asked("/playback/s1");
            (t, stop)
        };
        t.open(2, json!({"server":"https://other.invalid","item":"m2"}));
        t.watch(2);
        let caps = t.asked("/capabilities");
        t.tell(json!({"do":"answer","id":caps["id"],"status":429,"wait":"4","body":"{}"}));
        assert!(t.quiet("/capabilities"));
        t.wait(10);
        t.answer(&old, if late_start { 403 } else { 204 }, Value::Null);
        t.wait(3989);
        assert!(t.quiet("/capabilities"), "Retry-After interrupted, late start = {late_start}");
        t.wait(1);
        t.server();
        assert_eq!(t.asked("/start")["n"], 2);
    }
}

#[test]
fn a_start_waits_for_a_stop_no_longer_than_three_seconds() {
    let mut t = Trial::playing("/f");
    t.tell(json!({ "do": "drop" }));
    t.open(2, json!({}));
    t.watch(2);
    t.wait(2900);
    assert!(t.quiet("/start"));
    t.wait(200);
    t.asked("/start");
}
#[test]
fn a_player_without_a_next_film_closes() {
    let mut t = Trial::playing("/f");
    t.tell(json!({ "do": "drop" }));
    t.wait(5000);
    assert_eq!(t.player.last(), Some(&Command::Stop));
}
#[test]
fn what_holds_the_next_episode_back() {
    let end = |t: &mut Trial| { let order_id = t.order().id.clone(); t.event(Event::Ended { order_id, at_ms: 120_000 }); t.over().clone() };
    let mut t = Trial::playing("/f");
    t.picture();
    assert_eq!(end(&mut t)["how"], "next");
    // Three in a row without a press, the timer, and the setting.
    for (open, extras, notice) in [(json!({ "count": 3 }), json!({ "plays_on": true }), true), (json!({ "sleep": "end" }), json!({ "plays_on": true }), true), (json!({}), json!({ "plays_on": false }), false)] {
        let mut t = Trial::new();
        t.open(1, open);
        t.server();
        t.watch(1);
        let start = t.asked("/start");
        t.answer(&start, 200, plan("s1", 8, "/f"));
        t.dress(1);
        let mut extras = extras;
        extras["next"] = json!({ "main": "B" });
        t.extras(1, extras);
        t.picture();
        t.wants(Want::Next, true);
        assert!(matches!(t.player.last(), Some(Command::Refused { .. })));
        let over = end(&mut t);
        assert_eq!((&over["how"], over["notice"].is_string()), (&json!("ended"), notice));
        // A press goes on whatever holds it.
        assert_eq!(t.player.last(), Some(&Command::Stop));
    }
}
#[test]
fn the_sleep_timer_ends_the_film_and_outlives_an_episode() {
    let mut t = Trial::new();
    t.open(1, json!({ "sleep": 1 }));
    t.wait(30_000);
    t.open(2, json!({ "goes_on": true }));
    t.wait(29_000);
    assert!(!t.pages.iter().any(|p| p["is"] == "over"));
    t.wait(2000);
    assert!(text(&t.over()["notice"]).contains("sleep timer"));
}
#[test]
fn a_session_left_behind_is_stopped_first() {
    let mut t = Trial::new();
    t.kept = Some(json!({ "sessionId": "old", "serverUrl": "https://silo.test", "profileId": "p" }).to_string());
    t.open(1, json!({}));
    t.server();
    assert!(t.asked("/playback/old")["body"].get("sequence").is_none());
    let mut other = Trial::new();
    other.kept = Some(json!({ "sessionId": "old", "serverUrl": "https://other.test", "profileId": "p" }).to_string());
    other.open(1, json!({}));
    other.server();
    assert!(other.asks.is_empty());
}
#[test]
fn a_phone_sees_and_changes_what_plays() {
    let mut t = Trial::playing("/f");
    let command = |t: &mut Trial, more: Value| { let mut c = json!({ "do": "command" }); c.as_object_mut().unwrap().extend(more.as_object().unwrap().clone()); t.tell(c) };
    assert_eq!(t.tell(json!({ "do": "snapshot" }))["isLoading"], true);
    t.picture();
    t.now += 2000;
    let seen = t.tell(json!({ "do": "snapshot" }));
    assert_eq!((&seen["currentTime"], &seen["isPlaying"], &seen["activeQualityId"], super::list(&seen["qualityOptions"]).len()), (&json!(45.0), &json!(true), &json!("file-8"), 2));
    assert_eq!(command(&mut t, json!({ "name": "select_audio_track", "trackId": 1 })), Value::Null);
    assert!(matches!(t.player.last(), Some(Command::Tracks { audio: Some(a), .. }) if a == "a1"));
    assert!(!t.pages.iter().any(|page| page["is"] == "sound"));
    t.event(Event::Tracks { order_id: t.order().id.clone(), audio: Some("a1".into()),
        subtitle: None, secondary_subtitle: None });
    assert_eq!(t.pages.last().unwrap()["is"], "sound");
    assert!(command(&mut t, json!({ "name": "select_audio_track", "trackId": 9 })).is_string());
    assert_eq!(command(&mut t, json!({ "name": "set_quality", "value": "file-7" })), Value::Null);
    let stop = t.asked("/playback/s1");
    t.answer(&stop, 200, json!({}));
    let start = t.asked("/start");
    assert_eq!((&start["body"]["file_id"], &start["body"]["audio_track_index"]), (&json!("7"), &json!(1)), "the same sound");
    assert!(command(&mut t, json!({ "name": "set_quality", "value": "file-8" })).is_string(), "still switching");
    // Silo won't send that one: the old film goes on.
    t.answer(&start, 200, json!({ "outcome": "terminal", "terminal": { "reason": "no" } }));
    let back = t.asked("/start");
    assert_eq!(id(&back["body"]["file_id"]), "8");
    t.answer(&back, 200, plan("s2", 8, "/f"));
    t.dress(1);
    assert!(matches!(&t.player[t.player.len() - 2..], [Command::Renew { .. }, Command::Refused { .. }]) && t.orders() == 1);
}
#[test]
fn what_another_film_still_says_is_not_heard() {
    let mut t = Trial::playing("/f");
    t.event(Event::Closing { order_id: Some("old".into()), at_ms: 1, exit_app: false });
    t.event(Event::Failed { order_id: "old".into(), at_ms: 1, why: Failure::Decoder, attempted_audio: None, retry_at_ms: None, renewal_rejected: false, message: String::new() });
    assert!(!t.pages.iter().any(|p| p["is"] == "over"));
}

#[test]
fn the_answer_to_a_previous_play_cannot_replace_the_new_players_headers() {
    // A previous stop can answer between the new plan and its final title/track labels.
    let mut t = Trial::playing("/f");
    t.tell(json!({ "do": "drop", "n": 1 }));
    let stop = t.asked("/playback/s1");
    t.open(2, json!({ "server": "https://new.test", "heads": { "Authorization": "new" } }));
    t.server();
    t.watch(2);
    t.wait(3100);
    let start = t.asked("/start");
    t.answer(&start, 200, plan("s2", 8, "/file"));
    t.tell(json!({ "do": "answer", "id": stop["id"], "status": 204, "body": "",
        "server": "https://silo.test", "profile": "p", "heads": { "Authorization": "old" } }));
    assert!(t.pages.iter().any(|m| m["is"] == "dress" && m["n"] == 2));
    t.tell(json!({ "do": "dress", "n": 2, "dress": { "title": { "main": "B" }, "subtitle": -1 } }));
    t.extras(2, json!({}));
    assert_eq!(t.orders(), 2);
    assert!(t.order().media.headers["Authorization"].0 == "new");
}

#[test]
fn a_capabilities_error_from_the_old_server_cannot_cancel_the_new_play() {
    let mut t = Trial::new();
    t.open(1, json!({}));
    let old = t.asked("/capabilities");
    t.open(2, json!({ "server": "https://new.test" }));
    t.server();
    t.watch(2);
    let start = t.asked("/start");
    t.answer(&old, 403, json!({}));
    assert!(!t.pages.iter().any(|m| m["is"] == "over"));
    t.answer(&start, 200, plan("s2", 8, "/file"));
    t.dress(2);
    t.extras(2, json!({}));
    assert_eq!(t.orders(), 1);
}

#[test]
fn a_borrowed_sign_in_neither_consumes_nor_saves_the_tvs_recovery_record() {
    let mut t = Trial::new();
    let saved = Some(json!({ "sessionId": "old", "serverUrl": "https://silo.test", "profileId": "p" }).to_string());
    t.kept = saved.clone();
    t.open(1, json!({ "temporary": true }));
    t.server();
    assert!(t.quiet("/playback/old"));
    t.watch(1);
    let start = t.asked("/start");
    t.answer(&start, 200, plan("loan", 8, "/file"));
    t.dress(1);
    t.extras(1, json!({}));
    assert_eq!(t.kept, saved);
    t.tell(json!({ "do": "drop", "n": 1 }));
    let stop = t.asked("/playback/loan");
    assert_eq!(stop["n"], 1);
    t.answer(&stop, 204, Value::Null);
    assert_eq!(t.kept, saved);
    t.open(2, json!({}));
    assert_eq!(t.asked("/playback/old")["n"], 2);
}

#[test]
fn replacing_a_live_session_sends_one_stop_with_the_last_position() {
    let mut t = Trial::playing("/f");
    t.picture();
    t.open(2, json!({}));
    let stop = t.asked("/playback/s1");
    assert_eq!(stop["n"], 1);
    assert_eq!(stop["body"]["position"], 43.0);
    assert!(t.quiet("/playback/s1"));
}

#[test]
fn ambiguous_server_names_never_receive_the_viewers_headers() {
    let mut way = super::order::Way { server: "https://silo.test".into(), ..Default::default() };
    way.heads.insert("Authorization".into(), spool_handoff::Secret("viewer".into()));
    assert_eq!(way.link("https://silo.test/a").headers.len(), 1);
    for other in [r"https://silo.test\@node.test/a", r"https://silo.test\unexpected/a", "https://silo.test\n/a"] {
        assert!(way.link(other).headers.is_empty());
    }
}

#[test]
fn session_names_stay_in_one_path_segment() {
    let mut t = Trial::new();
    t.open(1, json!({}));
    t.server();
    t.watch(1);
    let start = t.asked("/start");
    t.answer(&start, 200, plan("a/b?c", 8, "/file"));
    t.dress(1);
    t.extras(1, json!({}));
    t.picture();
    t.tell(json!({ "do": "drop" }));
    assert!(!t.quiet("/playback/a%2Fb%3Fc"));
    let mut other = Trial::new();
    other.kept = Some(json!({ "sessionId": "..", "serverUrl": "https://silo.test", "profileId": "p" }).to_string());
    other.open(1, json!({}));
    other.server();
    assert!(other.asks.is_empty());
}

#[test]
fn a_retired_start_needs_only_its_session_id_to_stop_without_writing_progress() {
    let mut t = Trial::new();
    t.open(1, json!({}));
    t.server();
    t.watch(1);
    let start = t.asked("/start");
    t.tell(json!({ "do": "stop", "n": 1 }));
    t.answer(&start, 200, json!({"outcome": "playable", "playback_plan": {"session_id": "late"}}));
    let stop = t.asked("/playback/late");
    assert_eq!(stop["n"], 1);
    assert_eq!(stop["method"], "DELETE");
    assert!(stop["body"].get("position").is_none());
    assert_eq!(t.orders(), 0);
}

#[test]
fn the_pages_keep_a_loan_only_until_any_late_start_has_been_stopped() {
    let mut t = Trial::new();
    t.open(1, json!({ "temporary": true }));
    t.server();
    t.watch(1);
    let start = t.asked("/start");
    let done = |t: &Trial| t.pages.iter().filter(|p| p["is"] == "stopped" && p["n"] == 1).count();
    t.tell(json!({ "do": "stop", "n": 1 }));
    assert_eq!(done(&t), 0);
    t.answer(&start, 200, plan("late", 8, "/file"));
    let stop = t.asked("/playback/late");
    assert_eq!(stop["n"], 1);
    assert_eq!(done(&t), 0);
    t.answer(&stop, 204, Value::Null);
    assert_eq!(done(&t), 1);
    t.wait(10_000);
    assert_eq!(done(&t), 1);
    t.open(2, json!({ "temporary": true }));
    t.tell(json!({ "do": "drop", "n": 2 }));
    assert!(t.pages.iter().any(|p| p["is"] == "stopped" && p["n"] == 2));
}

#[test]
fn the_opening_viewer_decides_dolby_vision_even_on_retry() {
    // All three keys could be present in older stores without any owner.
    for (opening, enabled) in [
        (json!({}), true),
        (json!({"video":{"hdr":true,"dolbyVision":true}}), true),
        (json!({"video":{"hdr":true,"dolbyVision":false}}), false),
        (json!({"video":{"hdr":false,"dolbyVision":false},"temporary":true}), true),
    ] {
        let mut t = Trial::new();
        t.settings = json!({"player.hdr_enabled":true,"player.dolby_vision_enabled":!enabled,
            "player.dv_profile7_hdr10_fallback":enabled});
        let mut source = file(7, "2160p");
        source["video_tracks"] = json!([{"dv_profile":7,"dv_bl_compat_id":6,"dv_el_present":true,
            "dv_enhancement_layer":"fel","width":3840,"height":2160}]);
        t.open(1, opening);
        t.server();
        t.tell(json!({"do":"watch","n":1,"watch":{"versions":[source]}}));
        let request = t.asked("/start");
        t.answer(&request, 200, plan("s1", 7, "https://node.test/f"));
        t.dress(1);
        t.extras(1, json!({}));
        let check = |o: &Order| {
            assert_eq!(o.settings.as_ref().unwrap().dolby_vision, enabled);
            assert_eq!(o.video.dolby_vision.as_ref().unwrap().layer, Some(spool_handoff::Layer::Fel));
            assert_eq!(o.delivery, spool_handoff::Delivery::File);
        };
        check(t.order());
        assert_eq!(t.orders(), 1);
        t.settings = json!({"player.hdr_enabled":false,"player.dolby_vision_enabled":!enabled});
        t.tell(json!({"do":"extras","n":1,"extras":{"all":true}}));
        t.fails(Failure::Media);
        let again = t.asked("/playback/s1/replan");
        t.answer(&again, 200, plan("s1", 7, "/f"));
        t.dress(1);
        assert_eq!(t.orders(), 2);
        check(t.order());
    }
}


#[test]
fn p7load_original_keeps_viewer_policy_and_mix_without_a_local_grant() {
    for (opening, enabled) in [
        (json!({"video":{"hdr":true,"dolbyVision":true}}), true),
        (json!({"video":{"hdr":true,"dolbyVision":false}}), false),
        (json!({"temporary":true,"video":{"hdr":false,"dolbyVision":false}}), true),
    ] {
        let mut t = Trial::new();
        t.settings = json!({"player.dolby_vision_enabled":!enabled,
            "player.dv_profile7_hdr10_fallback":true});
        let mut movie = file(7, "2160p");
        movie["video_tracks"] = json!([{"dv_profile":7,"dv_bl_compat_id":6,
            "dv_el_present":true,"dv_enhancement_layer":"fel"}]);
        movie["audio_tracks"] = json!([{"index":0,"codec":"truehd","channels":8}]);
        t.open(1, opening);
        t.server();
        t.tell(json!({"do":"watch","n":1,"watch":{"versions":[movie]}}));
        let ask = t.asked("/start");
        assert_eq!(ask["body"]["client_playback_context"]["deliveries"]["original_http"]["transformations"], json!([]));
        t.answer(&ask, 200, plan("s1", 7, "/original"));
        t.dress(1);
        t.extras(1, json!({}));
        assert_eq!(t.orders(), 1);
        let o = t.order();
        assert_eq!(o.settings.as_ref().unwrap().dolby_vision, enabled);
        assert_eq!(o.delivery, spool_handoff::Delivery::File);
        assert!(!o.local_p81);
        let dv = o.video.dolby_vision.as_ref().unwrap();
        assert_eq!((dv.profile, dv.bl_compat_id, dv.enhancement_layer), (7, 6, true));
        assert_eq!(dv.layer, Some(spool_handoff::Layer::Fel));
        assert_eq!(o.audio[0].codec, "truehd");
    }
}

#[test]
fn an_unowned_hdr_switch_cannot_block_a_new_viewers_film() {
    let mut t = Trial::new();
    t.settings = json!({"player.hdr_enabled":false});
    t.open(1, json!({"video":{"hdr":true}}));
    t.server();
    let mut hdr = file(7, "2160p");
    hdr["hdr"] = true.into();
    t.tell(json!({"do":"watch","n":1,"watch":{"versions":[hdr]}}));
    assert_eq!(t.asked("/start")["body"]["file_id"], "7");
}

fn sdr_start() -> (Trial, Value) {
    let mut t = Trial::new();
    t.open(1, json!({"video":{"hdr":false},"cap":1080}));
    t.server();
    let mut hdr = file(8, "2160p");
    hdr["hdr"] = true.into();
    t.tell(json!({"do":"watch","n":1,"watch":{"versions":[file(7, "1080p"),hdr]}}));
    let first = t.asked("/start");
    assert_eq!(first["body"]["file_id"], "7");
    (t, first)
}

fn sdr_playing() -> Trial {
    let (mut t, first) = sdr_start();
    t.answer(&first, 200, plan("s1", 7, "https://node.test/f"));
    t.dress(1);
    t.extras(1, json!({}));
    t
}

#[test]
fn hdr_off_rejects_an_alternate_start_and_releases_the_new_session() {
    let (mut t, first) = sdr_start();
    t.answer(&first, 200, plan("s1", 8, "/other"));
    assert_eq!(t.over()["how"], "cannot");
    assert!(!t.quiet("/playback/s1"));
    assert!(!t.pages.iter().any(|m| m["is"] == "dress"));
    assert_eq!(t.orders(), 0);
}

#[test]
fn hdr_off_checks_the_effective_file_again_after_a_node_failure() {
    let mut t = sdr_playing();
    t.fails(Failure::Media);
    let request = t.asked("/playback/s1/replan");
    t.answer(&request, 200, plan("s1", 8, "/other"));
    assert_eq!(t.over()["how"], "cannot");
    assert!(!t.quiet("/playback/s1"));
    assert!(t.quiet("/start"));
    assert_eq!(t.orders(), 1);
}

#[test]
fn plan_only_video_metadata_respects_hdr_and_profile_five_preferences() {
    for (video, source) in [
        (json!({"hdr":false}), json!({"dynamic_range":"HDR10"})),
        (json!({"hdr":false}), json!({"dolby_vision_profile":7})),
        (json!({"dolbyVision":false}), json!({"dolby_vision_profile":5})),
    ] {
        let mut t = Trial::new();
        t.open(1, json!({"video":video}));
        t.server();
        t.watch(1);
        let first = t.asked("/start");
        let mut answer = plan("s1", 8, "/f");
        answer["playback_plan"]["source"] = source;
        t.answer(&first, 200, answer);
        assert_eq!(t.over()["how"], "cannot");
        assert!(!t.quiet("/playback/s1"));
        assert_eq!(t.orders(), 0);
    }
}

#[test]
fn a_phone_cannot_switch_an_sdr_film_to_a_disabled_hdr_copy() {
    let mut t = sdr_playing();
    t.picture();
    let reply = t.tell(json!({"do":"command","name":"set_quality","value":"file-8"}));
    assert!(reply.is_string());
    assert!(t.quiet("/playback/s1") && t.quiet("/start"));
    assert_eq!(t.orders(), 1);
    seek(&mut t, 14.0);
}

#[test]
fn audio_auto_omits_both_audio_overrides_on_start() {
    let mut t = Trial::new();
    t.open(1, json!({"choices":{"sleep":30}}));
    t.server();
    let mut version = file(7, "2160p");
    version["effective_audio_track_index"] = 1.into();
    t.tell(json!({"do":"watch","n":1,"watch":{"versions":[version]}}));
    let start = t.asked("/start");
    assert!(start["body"].get("audio_track_id").is_none());
    assert!(start["body"].get("audio_track_index").is_none());
}

#[test]
fn conversion_needs_a_new_play_and_only_accepts_the_requested_file() {
    let mut t = Trial::playing("/film");
    t.fails(Failure::Decoder);
    assert_eq!(t.over()["offerConversion"], "8");
    assert!(t.quiet("/start"));
    for (file_id, count) in [(7,0), (8,1)] {
        let mut t = Trial::new();
        t.open(1, json!({"convert":true,"choices":{"fileId":"8","pinsVersion":true}}));
        t.server();
        t.watch(1);
        let start = t.asked("/start");
        let ways = &start["body"]["client_playback_context"]["deliveries"];
        assert_eq!(ways["original_http"]["enabled"], false);
        assert_eq!(ways["hls"]["video_codecs"], json!(["h264"]));
        assert_eq!(start["body"]["allow_alternate_versions"], false);
        let mut response = plan("s2", file_id, "/playback/transcode/s2/master.m3u8?st=fixture");
        let p = &mut response["playback_plan"];
        p["delivery"] = "server_transcode_hls".into();
        p["effective_recipe"] = json!({"video_codec":"h264","audio_codec":"aac","dynamic_range":"sdr","height":1080});
        t.answer(&start, 200, response);
        if count == 1 {
            t.dress(1);
            t.extras(1,json!({}));
            assert_eq!(t.order().delivery, spool_handoff::Delivery::Hls);
            assert!(t.order().media.headers.is_empty());
            assert_eq!(t.order().video.codec, "h264");
            assert_eq!(t.order().audio[0].codec, "aac");
            assert_eq!(t.order().words.route, "Silo transcode");
            t.fails(Failure::Decoder);
            assert!(t.over().get("offerConversion").is_none());
        }
        assert_eq!(t.orders(), count);
    }
}

#[test]
fn the_offer_reuses_the_rewound_position_and_never_plays_unsolicited_hls() {
    let mut t = Trial::new();
    t.open(1,json!({"start":100}));
    t.server();
    t.watch(1);
    let first = t.asked("/start");
    assert_eq!(first["body"]["start_position"], 93.0);
    t.answer(&first,201,json!({"outcome":"terminal","terminal":{"reason":"client_hls_unsupported"}}));
    assert_eq!(t.over()["at"], 93.0);
    assert_eq!(t.over()["offerConversion"], "8");
    let mut approved = Trial::new();
    approved.open(1,json!({"convert":true,"start":t.over()["at"],"choices":{"fileId":"8","pinsVersion":true}}));
    approved.server();
    approved.watch(1);
    assert_eq!(approved.asked("/start")["body"]["start_position"], 93.0);
    let mut original = Trial::new();
    original.open(1,json!({}));
    original.server();
    original.watch(1);
    let request = original.asked("/start");
    let mut converted = plan("unexpected",8,"/master.m3u8");
    converted["playback_plan"]["delivery"] = "server_transcode_hls".into();
    original.answer(&request,201,converted);
    assert_eq!(original.orders(),0);
    assert_eq!(original.asked("/playback/unexpected")["method"],"DELETE");
}

#[test]
fn an_unrequested_conversion_on_renewal_leaves_the_original_in_control() {
    let mut t = Trial::playing("/f");
    t.picture();
    t.wants(Want::NewLink, false);
    let request = t.asked("/replan");
    let mut converted = plan("s1", 8, "/master.m3u8");
    converted["playback_plan"]["delivery"] = "server_transcode_hls".into();
    t.answer(&request, 200, converted);
    assert!(matches!(t.player.last(), Some(Command::Refused { .. })));
    assert!(t.quiet("/playback/s1"));
    assert_eq!(t.orders(), 1);
    t.wants(Want::NewLink, false);
    let request = t.asked("/replan");
    t.answer(&request, 200, plan("s1", 8, "/f?st=2"));
    assert!(matches!(t.player.last(), Some(Command::Renew { .. })));
}

mod audio_round;

#[test]
fn a_missing_next_up_answer_cannot_advance_at_the_deadline() {
    let mut t = Trial::playing("/f");
    t.picture();
    t.films.play.as_mut().unwrap().extras["plays_on"] = Value::Null;
    let order_id = t.order().id.clone();
    t.event(Event::Ended {order_id, at_ms:120_000});
    assert_eq!(t.over()["how"], "ended");
}

#[test]
fn next_up_visibility_is_independent_of_manual_and_automatic_advance() {
    for (show,auto,shuffle,held,card,advance) in [
        (false,false,false,false,None,false), (true,false,false,false,Some(false),false),
        (true,true,false,false,Some(true),true), (false,true,true,false,Some(true),true),
        (false,true,true,true,Some(false),false),
    ] {
        let mut t = Trial::new();
        t.open(1,json!({"kind":"Episode","shuffle":shuffle,"guided":held}));
        t.server();
        t.watch(1);
        let start = t.asked("/start");
        t.answer(&start,200,plan("s1",8,"/f"));
        t.dress(1);
        t.extras(1,json!({"show_next":show,"plays_on":auto,"next":{"main":"B"}}));
        assert_eq!(t.order().up_next.as_ref().map(|rule| rule.auto),card);
        t.picture();
        let order_id = t.order().id.clone();
        t.event(Event::Ended {order_id,at_ms:120_000});
        assert_eq!(t.over()["how"] == "next",advance);
    }
}

mod quality;
mod remux;
mod local_recovery;
mod bookmark_stall;

impl Trial {
    fn layer_then_sound(&mut self, seen: bool, paused: bool, session: &str, track: i64) {
        let state = if paused { State::Paused } else { State::Playing };
        let start = self.order().start_ms;
        assert!(!self.order().local_p81);
        if seen { self.picture(); self.progress(47_123, state); }
        super::play::p7::TEST_FAILED.with(|p| p.set(true));
        self.fails(Failure::Decoder);
        assert!(self.order().local_p81 && !self.order().local_audio);
        assert!(!super::play::p7::TEST_FAILED.with(|p| p.get()));
        if seen { self.picture(); self.progress(55_123, state); }
        let audio = format!("a{track}");
        self.event(Event::Failed { order_id:self.order().id.clone(), at_ms:0, why:Failure::Passthrough,
            attempted_audio:Some(audio.clone()), retry_at_ms:None, renewal_rejected:false, message:String::new() });
        assert_eq!(self.orders(), 3);
        assert!(self.order().local_p81 && self.order().local_audio);
        assert_eq!(self.order().selected_audio.as_ref(), Some(&audio));
        assert_eq!(self.order().start_ms, if seen { 55_123 } else { start });
        assert_eq!(matches!(self.player.last(), Some(Command::Pause)), paused);
        self.renew_base(session, track);
    }
}

#[test]
fn playback_timings_are_local_even_when_the_order_crosses_a_wire() {
    use plx_base::diag::timing::{Reason,Step,TIMELINE};
    let _guard = crate::runtime::DEBUG_TEST.lock().unwrap();
    let grant = TIMELINE.enable().unwrap();
    let mut t = Trial::new();
    let begin = |n, t: &mut Trial| {
        let ticket = grant.play().unwrap();
        let open = json!({"do":"open","n":n,"item":"m1","server":"https://silo.test",
            "profile":"p","heads":{"Authorization":"private"},"title":{"main":"hidden"},"choices":{},"count":0});
        t.films.tell_timed(t.now,&open,Kept { settings:t.settings.clone(),left:None },Some(ticket));
        t.take();
        ticket
    };
    let failed = begin(1, &mut t);
    t.tell(json!({"do":"watch","n":1,"audioUnavailable":true}));
    let mut t = Trial::new();
    let job = begin(2, &mut t);
    t.server();
    t.watch(2);
    let start = t.asked("/start");
    t.answer(&start, 200, plan("s1",8,"/movie"));
    t.dress(2);
    t.extras(2,json!({}));
    assert_eq!(t.order().timing,Some(job.order()));
    let mut json = serde_json::to_value(t.order()).unwrap();
    assert!(json.get("timing").is_none());
    json["timing"] = json!([1,1,1]);
    assert!(serde_json::from_value::<Order>(json).unwrap().timing.is_none());
    failed.mark(Step::Picture);
    let rows = grant.snapshot().unwrap().rows;
    assert!(rows.iter().any(|r| r.ticket == failed && r.step == Step::Refused(Reason::MissingAudio)));
    assert!(rows.iter().any(|r| r.ticket == job && matches!(r.step, Step::Choice {
        copy: 2, copies: 2, reason: Reason::Resolution
    })));
    assert_eq!(rows.last().unwrap().step,Step::Route);
}

#[test]
fn terminal_end_distinguishes_holds_from_disabled_autoplay() {
    for (open, expected) in [
        (json!({}), "natural"), (json!({"sleep":"end"}), "held"),
        (json!({"count":3}), "held"), (json!({"guided":true}), "held"),
        (json!({"recoveryUsed":true}), "interrupted"),
        (json!({"shuffle":true}), "shuffle"),
        (json!({"shuffle":true,"sleep":"end"}), "interrupted"),
        (json!({"shuffle":true,"count":3}), "interrupted"),
        (json!({"shuffle":true,"guided":true}), "interrupted"),
        (json!({"shuffle":true,"room":4}), "interrupted"),
        (json!({"shuffle":true,"temporary":true}), "interrupted"),
        (json!({"shuffle":true,"recoveryUsed":true}), "interrupted"),
    ] {
        for next in [Value::Null, json!({"main":"B"})] {
            let mut t = Trial::new();
            t.open(1, open.clone());
            t.server();
            t.watch(1);
            let start = t.asked("/start");
            t.answer(&start, 200, plan("s1", 8, "/f"));
            t.dress(1);
            t.extras(1, json!({"plays_on":false,"next":next}));
            t.picture();
            t.event(Event::Ended {order_id:t.order().id.clone(), at_ms:120_000});
            assert_eq!(t.over()["how"], "ended");
            assert_eq!(t.over()["endCause"], expected, "{open}");
        }
    }
    let mut t = Trial::playing("/f");
    t.picture();
    t.event(Event::Ended {order_id:t.order().id.clone(), at_ms:120_000});
    assert_eq!(t.over()["how"], "next");
    assert!(t.over().get("endCause").is_none());
}

#[test]
fn shuffle_advance_stop_and_missing_picture_never_offer_a_terminal_pick() {
    for (how, seen) in [("next",true), ("stop",true), ("ended",false), ("back",false), ("back",true)] {
        let mut t = Trial::new();
        t.open(1, json!({"shuffle":true,"count":1}));
        t.server();
        // An interrupted resume goes Back without replacing the bookmark.
        // A fresh start without any picture reports an interrupted end.
        if how == "ended" {
            t.tell(json!({"do":"watch","n":1,"watch":{"versions":[file(8, "1080p")]}}));
        } else { t.watch(1); }
        let start = t.asked("/start");
        t.answer(&start, 200, plan("s1", 8, "/f"));
        t.dress(1);
        t.extras(1, json!({"plays_on":true,"next":{"main":"B"}}));
        if seen { t.picture(); }
        let order_id = t.order().id.clone();
        match how {
            "stop" => { t.tell(json!({"do":"stop","n":1})); }
            "back" if seen => t.event(Event::Closing { order_id: Some(order_id), at_ms: 43_000, exit_app: false }),
            _ => t.event(Event::Ended { order_id, at_ms: 120_000 }),
        }
        assert_eq!(t.over()["how"], how);
        if how == "next" { assert_eq!(t.over()["count"], 2); }
        if how == "ended" { assert_eq!(t.over()["endCause"], "interrupted"); }
        else { assert!(t.over().get("endCause").is_none()); }
    }
}

#[test]
fn terminal_end_after_a_recovered_picture_is_not_a_clean_finish() {
    let mut t = Trial::playing("/f");
    t.picture();
    t.extras(1, json!({"plays_on":false}));
    t.fails(Failure::Network);
    let request = t.asked("/replan");
    t.answer(&request, 200, plan("s1", 8, "/g"));
    t.dress(1);
    t.picture();
    assert_eq!(t.orders(), 2);
    t.event(Event::Ended {order_id:t.order().id.clone(), at_ms:120_000});
    assert_eq!(t.over()["how"], "ended");
    assert_eq!(t.over()["endCause"], "interrupted");
}
