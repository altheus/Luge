use super::*;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Viewer { Owner, Guest, Moved, Room, Split, GuestSplit }
use Viewer::*;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Picture { Full, Other, Base, Plain, Converted }
use Picture::*;

#[derive(Clone, Copy, Debug)]
struct Case { viewer: Viewer, first: Picture, sibling: bool, seen: bool, paused: bool }

#[derive(Clone, Copy, Debug, PartialEq)]
struct Route { picture: Picture, sound: u8 }

impl Case {
    // R on a local order is the legacy encoder signal. D lacks a track
    // identity. On a full-layer original the picture retry comes first.
    fn next(self, mut r: Route, fault: u8) -> Option<Route> {
        match fault {
            b'R' if r.sound < 2 && r.picture != Converted => r.sound += 1,
            b'E' if r.sound < 2 && r.picture != Converted => r.sound = 2,
            b'L' | b'D' | b'M' | b'P' if r.picture == Full => r.picture = if self.viewer == Owner && self.sibling && r.sound == 0 { Other } else { Base },
            b'X' => r.picture = Base,
            b'D' | b'M' | b'P' if r.picture == Other => r.picture = Base,
            b'D' | b'M' | b'P' if r.picture == Plain => r.picture = Converted,
            b'D' if matches!(self.viewer, Room | Split | GuestSplit) && r.sound == 0 => r.sound = 1,
            _ => return None,
        }
        Some(r)
    }

    fn run(self, faults: &[u8]) {
        TEST_FAILED.with(|p| p.set(false));
        let mut detail = watch(self.first == Full, self.sibling);
        for f in detail["versions"].as_array_mut().unwrap() {
            f["audio_tracks"] = json!([{"index":0,"language":"en","codec":"truehd","channels":8}]);
        }
        let mut page = (self.viewer == Owner).then(|| crate::runtime::bookmark_page(detail.clone(), json!(90), json!({})));
        let mut t = Trial::new();
        let mut session = "viewer".to_owned();
        let local = matches!(self.viewer, Room | Split | GuestSplit);
        match self.viewer {
            Owner => play(&mut t, page.as_mut().unwrap()(&Value::Null), &session, true),
            Room | Split | GuestSplit => t = local_recovery::launch_with_copy(self.viewer == Room, self.paused, true, self.sibling, self.viewer == GuestSplit),
            Guest | Moved => {
                let [open, watch] = crate::runtime::borrowed_launch(self.viewer == Guest, detail);
                let reply = |t:&mut Trial, path:&str, body:Value| {
                    let ask = t.asked(path);
                    t.tell(json!({"do":"answer","id":ask["id"],"status":200,"body":body.to_string(),
                        "server":open["server"],"profile":open["profile"]}));
                };
                t.tell(open.clone());
                t.tell(watch);
                reply(&mut t, "/capabilities", json!({"installation_id":"i","features":[]}));
                reply(&mut t, "/start", plan(&session, 8, "/film"));
                t.dress(1);
                t.extras(1, json!({}));
            }
        }
        if self.paused && !local { assert!(t.tell(json!({"do":"command","name":"pause"})).is_null()); }
        let track = if local { "a1" } else { "a0" };
        let target = if self.seen { 47_123 } else if local { 23_500 } else { 83_000 };
        let bookmark = if self.seen { 47.123 } else if local { 23.5 } else if self.viewer == Moved { 83.0 } else { 90.0 };
        let mut r = Route { picture:self.first, sound:0 };
        let mut routes = vec![r];
        let mut starts = 1;
        let mut ended = false;
        let mut budget_changed = false;
        let mut i = 0;
        while i < faults.len() {
            if self.seen { t.picture(); t.progress(target, if self.paused { State::Paused } else { State::Playing }); }
            let fault = faults[i];
            i += 1;
            let why = match fault {
                b'R' => Failure::Passthrough,
                b'E' => Failure::Surround,
                b'L' => { TEST_FAILED.with(|p| p.set(true)); Failure::Decoder }
                b'D' => Failure::Decoder,
                b'M' => Failure::Media,
                b'P' => Failure::Player,
                _ => unreachable!(),
            };
            let pages = t.pages.len();
            let picture_spent = t.films.play.as_ref().unwrap().open["recoveryUsed"] == true;
            t.event(Event::Failed { order_id:t.order().id.clone(), at_ms:0, why,
                attempted_audio:matches!(fault,b'R'|b'E').then(||track.into()),
                retry_at_ms:None, renewal_rejected:false, message:String::new() });
            let Some(mut next) = self.next(r, fault) else {
                assert_eq!(i, faults.len());
                assert_eq!(t.orders(), routes.len());
                let end = t.pages[pages..].iter().find(|p| p["is"] == "over").unwrap();
                assert!(!text(&end["notice"]).is_empty() || end["how"] == "cannot");
                assert!(["offerP81","offerLocalAudio","offerConversion"].iter().all(|k| end.get(k).is_none()));
                ended = true;
                break
            };
            if r.picture == Other && fault == b'R' && r.sound == 0 {
                assert!(t.pages[pages..].iter().any(|p| p["offerLocalAudio"] == "7"),
                    "retry the alternate through the page");
            }
            let switch = next.picture == Other && r.picture != Other;
            if switch {
                assert_eq!(stop(&mut t, &session), bookmark);
                let ask = t.asked("/start");
                assert_eq!(ask["body"]["file_id"], "7");
                starts += 1;
                if faults.get(i) == Some(&b'X') {
                    i += 1;
                    next = self.next(next, b'X').unwrap();
                    answer(&mut t, ask, 400, problem("no_playable_file"));
                } else {
                    session = "other".into();
                    answer(&mut t, ask, 200, plan(&session, 7, "/other"));
                    t.dress(1);
                }
            }
            if let Some(over) = t.pages[pages..].iter().find(|p| p["is"] == "over") {
                assert_eq!(self.viewer, Owner);
                assert!(over.get("offerP81").is_some() || over.get("offerLocalAudio").is_some()
                    || over.get("offerConversion").is_some(), "stopped instead of {next:?}");
                let launch = page.as_mut().unwrap()(over);
                if !switch { assert_eq!(stop(&mut t, &session), bookmark); }
                starts += 1;
                session = format!("retry{starts}");
                play(&mut t, launch, &session, true);
            }
            assert!(!routes.contains(&next));
            routes.push(next);
            // Original, other copy, base, local decode and stereo. Conversion
            // only applies to the separate ordinary-file control.
            assert!(starts <= 5 && routes.len() <= 5);
            assert_eq!(t.orders(), routes.len());
            assert!(t.quiet("/start") && t.quiet("/replan") && t.quiet(&format!("/playback/{session}")));
            let play = t.films.play.as_ref().unwrap();
            let active = play.active.as_ref().unwrap();
            assert_eq!(active.session(), session);
            assert_eq!(active.file(), if next.picture == Other { "7" } else { "8" });
            if matches!(fault,b'R'|b'E') || next.sound != r.sound {
                budget_changed |= (play.open["recoveryUsed"] == true) != picture_spent;
            }
            let order = t.order();
            assert_eq!(order.start_ms, target);
            assert_eq!(matches!(t.player.last(), Some(Command::Pause)), self.paused);
            assert_eq!(order.local_p81, next.picture == Base);
            if next.picture == Converted {
                assert_eq!(play.open["convert"], true);
                assert_eq!(play.open["choices"]["audioIndex"], 0);
            } else {
                assert_eq!(order.selected_audio.as_deref(), Some(track));
                assert_eq!((order.local_audio,order.stereo_only), (next.sound > 0,next.sound == 2));
                assert_eq!(order.video.dolby_vision.map(|d| d.profile), match next.picture {
                    Full | Base => Some(7), Other => Some(8), _ => None,
                });
            }
            assert!(!TEST_FAILED.with(|p| p.get()));
            assert!(!t.pages.iter().any(|p| p["is"] == "roomPress"));
            r = next;
        }
        assert!(!budget_changed, "sound changed picture budget");
        if !ended { t.tell(json!({"do":"stop"})); }
        let at = bookmark + if matches!(self.viewer, Split | GuestSplit) { 120.0 } else { 0.0 };
        assert_eq!(t.over()["at"], at);
        if let Some(mut page) = page { assert_eq!(page(t.over()), [json!(at),json!(at)]); }
        assert_eq!(stop(&mut t, &session), bookmark);
        assert!(t.quiet("/start") && t.quiet("/replan"));
    }
}

// Replay each reachable prefix independently, including Back after every
// successful step. X can only refuse a pending sibling start, L only a FEL.
#[test]
fn separate_recovery_budgets() {
    let mut failures = vec![];
    let mut count = 0;
    for (viewer, first, sibling) in [(Owner,Full,false),(Owner,Full,true),(Owner,Plain,false),
        (Guest,Full,false),(Guest,Full,true),(Moved,Full,false),(Moved,Full,true),
        (Room,Full,false),(Room,Full,true),(Split,Full,false),(Split,Full,true),
        (GuestSplit,Full,false),(GuestSplit,Full,true)] {
        for seen in [false,true] {
            for paused in [false,true] {
                let case = Case { viewer, first, sibling, seen, paused };
                let mut pending = vec![(Vec::new(),Some(Route { picture:first, sound:0 }))];
                while let Some((path, state)) = pending.pop() {
                    if !path.is_empty() {
                        count += 1;
                        if std::panic::catch_unwind(|| case.run(&path)).is_err() {
                            failures.push(format!("{case:?} {}", String::from_utf8_lossy(&path)));
                        }
                    }
                    let Some(r) = state else { continue };
                    if path.len() == 5 { continue }
                    for &fault in b"RELDMPX".iter() {
                        if fault == b'L' && r.picture != Full { continue }
                        if fault == b'X' && !(matches!(path.last(), Some(b'L'|b'D'|b'M'|b'P')) && r.picture == Other) { continue }
                        let mut next = path.clone();
                        next.push(fault);
                        pending.push((next,case.next(r,fault)));
                    }
                }
            }
        }
    }
    assert!(failures.is_empty(), "{} failures in {count} sequences\n{}", failures.len(), failures.join("\n"));
    println!("{count} sequences");
}
