use super::*;
use time::{ OffsetDateTime, format_description::well_known::Rfc3339 };

fn nanos(v: &Value) -> Option<i128> { Some(OffsetDateTime::parse(v.as_str()?, &Rfc3339).ok()?.unix_timestamp_nanos()) }
fn stamp(v: &Value) -> Option<i64> { Some((nanos(v)?/1_000_000) as i64) }

fn position(v: &Value) -> Option<f64> { v.as_f64().filter(|p|p.is_finite() && *p >= 0.0) }

#[derive(Default)]
pub(super) struct Clock {
    sent: i64,
    echoed: Option<i64>,
    last: i64,
    // Round trip excluding server work and its associated offset, newest first.
    samples: std::collections::VecDeque<(i64, i64)>,
}

impl Clock {
    pub fn tick(&mut self, now: i64, link: &mut wire::Link) -> Result<()> {
        if self.last != 0 && (now < self.last || now - self.last > 15_000) { return Err(LOST) }
        if self.last == 0 { self.last = now }
        // Take four quick clock samples. Keep the existing five-second
        // heartbeat after that so a lost link is detected within 15 s.
        let interval = if self.samples.len() >= 4 { 5000 }
            else if self.echoed == Some(self.sent) { 2000 } else { 2501 };
        if self.sent == 0 || now - self.sent >= interval {
            self.sent = now;
            link.send(json!({"type": "ping", "client_sent_at": now.to_string() }))
        }
        Ok(())
    }

    pub fn pong(&mut self, v: &Value, now: i64) {
        let elapsed = now - self.sent;
        if self.sent == 0 || self.echoed == Some(self.sent) || !(0..=2500).contains(&elapsed)
            || id(&v["client_sent_at"]) != self.sent.to_string() { return }
        let (Some(a), Some(b)) = (stamp(&v["server_received_at"]), stamp(&v["server_sent_at"])) else { return };
        if b < a || b - a > elapsed + 1 { return }
        let offset = ((a - self.sent) + (b - now)) / 2;
        if self.samples.len() == 8 { self.samples.pop_back(); }
        self.samples.push_front(((elapsed - (b - a)).max(0), offset));
        self.echoed = Some(self.sent);
        self.last = now;
    }

    pub fn server(&self, now: i64) -> Option<i64> {
        self.samples.iter().min_by_key(|s| s.0).map(|s| now + s.1)
    }
}

/// A receiver can require 1x playback. Keep corrections on the same
/// loaded file and let a previous random-access seek settle before retry.
#[derive(Default)]
struct Drift {
    wait_ms: i64,
    due: i64,
}

impl Drift {
    fn adjust(&mut self, step: Step, now: i64, actual: f64, duration: Option<f64>) -> Step {
        match step {
            Step::Correct { seek: Some(target), pause: None } => {
                if now < self.due { return Step::Hold }
                let lead = if self.wait_ms == 0 { 0.0 } else { (target - actual).clamp(0.0, 2.0) };
                let aim = if duration.is_some_and(|end| target + lead < end) { target + lead } else { target };
                self.wait_ms = (2 * self.wait_ms).clamp(1000, 16000);
                self.due = now + self.wait_ms;
                Step::Correct { pause: None, seek: Some(aim) }
            }
            Step::Report(_) => { *self = Self::default(); step }
            // Never delay an explicit play, including the first after pause.
            _ => step,
        }
    }
}

#[derive(Default)]
pub(super) struct Player {
    pending: Option<(String, String, bool)>,
    static_seeks: u8,
    local_load: Option<(String, i64)>,
    drift: Drift,
    // Preserve receive order only within an exact tie. A replay must
    // neither displace a newer intent nor replenish its correction budget.
    tied: Vec<String>,
    pub revision: Option<u64>, session: String, attach: i64, attempts: u8, command: Option<Command>, correction: i64, report: i64, stall: Option<i64>, mismatch: Option<i64>, stalled: bool
}

struct Command { key: String, issued: i128, at: i64, seconds: f64, state: String }

impl Command {
    fn read(v: &Value, revision: u64, session: &str) -> Option<Self> {
        if v["selection_revision"] != revision || (!v["session_id"].is_null() && v["session_id"] != session) || session.is_empty() ||
        !matches!(v["action"].as_str(), Some("pause"|"play"|"seek")) || !matches!(v["playback_state"].as_str(), Some("waiting"|"paused"|"playing")) { return None }
        Some(Self { key: v["command_id"].as_str().filter(|s|!s.is_empty())?.into(), issued: nanos(&v["issued_at"])?, at: stamp(&v["execute_at"])?, seconds: position(&v["position_seconds"])?, state: id(&v["playback_state"]) })
    }

    fn request(&self, room: &Value, press: &Value, at: f64, paused: bool) -> Option<Value> {
        // A paused sample is a decoder landing, not a new room anchor.
        // Explicit seeks still carry their own time and reports the real sample.
        let anchor = if paused && self.state == "paused" { self.seconds } else { at };
        intent(room, press, anchor, paused)
    }

    fn target(&self, now: i64) -> f64 { self.seconds + if self.state == "playing" { (now-self.at).max(0) as f64/1000.0 } else { 0.0 } }
}

fn intent(r: &Value, press: &Value, at: f64, paused: bool) -> Option<Value> {
    if !r["up_next"].is_null() || r["phase"] != "playing" { return None }
    let action = match press["name"].as_str()? {
        "seek" if r["self_can_seek"] == true => "seek",
        "play_pause" if r["self_can_control_transport"] == true => if paused {"play"} else {"pause"},
        name @ ("play"|"pause") if r["self_can_control_transport"] == true => name,
        _ => return None };
    let target = if action == "seek" { position(&press["seconds"])? } else { at };
    Some(json!({"type": "transport_request", "action": action, "position_seconds": target, "is_paused": paused }))
}

impl Player {
    pub fn receive(&mut self, v: &Value) {
        let Some(rev) = self.revision else { return };
        if let Some(cmd) = Command::read(v, rev, &self.session) {
            if let Some(last) = &self.command {
                if last.key == cmd.key || last.issued > cmd.issued { return }
                if last.issued == cmd.issued {
                    if self.tied.len() >= 16 || self.tied.contains(&cmd.key) { return }
                    self.tied.push(last.key.clone());
                } else { self.tied.clear() }
            } else { self.tied.clear() }
            self.command = Some(cmd);
            self.stall = None;
            self.stalled = false;
            self.mismatch = None;
            self.correction = 0;
            self.drift = Drift::default();
            self.static_seeks = 0;
            self.report = 0;
        }
    }

    pub fn drive(&mut self, o: &Owner, n: u64, r: &Value, s: &Value, link: &mut wire::Link, now: i64) -> Result<()> {
        let Some(session) = s["session"].as_str().filter(|s|!s.is_empty()) else { return Ok(()) };
        if id(&s["file"]) != id(&r["selected_file_id"]) { return Err(SOURCE) }
        if self.session != session {
            self.session = session.into();
            self.pending = None;
            self.command = None;
            self.attach = 0;
            self.attempts = 0;
            self.stall = None;
            self.stalled = false;
        }
        if self.attach == 0 || r["attached_session_id"] != session {
            if now - self.attach > 2000 {
                if self.attempts >= 3 { return Err(LOST) }
                self.attempts += 1;
                self.command = None;
                link.send(json!({"type": "attach_session", "session_id": session }));
                self.attach = now;
            }
            return Ok(())
        }
        self.attempts = 0;
        let Some(c) = self.command.as_ref() else {
            if now-self.attach>6000 { return Err(LOST) }
            return Ok(()) };
        if now < c.at { return Ok(()) }
        if r["playback_state"] != c.state {
            // A newer snapshot can precede its targeted command.
            if now - *self.mismatch.get_or_insert(now) > 6000 { return Err(LOST) }
            return Ok(())
        }
        self.mismatch = None;
        let at = position(&s["at"]).ok_or(LOST)?;
        let paused = s["paused"] == true;
        // Each replacement can spend two 20-second loads before falling
        // back. Room commands must not renew this viewer's deadline.
        if s["localRetry"] == true {
            let order = id(&s["order"]);
            if self.local_load.as_ref().is_none_or(|(key, _)| *key != order) {
                self.local_load = Some((order, now));
                self.stall = None;
                self.stalled = false;
            }
            if self.local_load.as_ref().is_some_and(|(_, since)| now - since >= 45_000) {
                return Err("The player couldn’t prepare the room position.")
            }
            return Ok(())
        }
        self.local_load = None;
        if s["ready"] != true {
            let waiting = now - *self.stall.get_or_insert(now);
            // Bound local decoder stalls only. A ready viewer can wait for
            // another member or the host for as long as the room needs.
            if c.state != "playing" && waiting > 30_000 { return Err("The player couldn’t prepare the room position.") }
            if r["playback_state"] == "playing" && !self.stalled && waiting > 1200 {
                self.stalled = true;
                link.send(json!({"type": "buffering", "session_id": session, "position_seconds": at, "is_paused": paused }))
            }
            return Ok(())
        }
        self.stall = None;
        self.stalled = false;
        let settled = c.controls_ready(now, at, paused, self.correction);
        if let Some((key, before, want_pause)) = self.pending.as_ref() {
            if s["control"] != *key {
                self.pending = None;
            } else if settled && c.key != *before && paused == *want_pause {
                o.play.room_result(n, key, true);
                self.pending = None;
            }
        }
        // Keep early presses through the attach and seek barriers. Never
        // apply them to the local player ahead of a server command.
        if settled {
            if let Some(p) = o.play.room_press(n) {
                let key = p["control"].as_str();
                if key.is_some() && p["control"] != s["control"] {
                    // This command expired or its original session ended.
                } else if let Some(msg) = c.request(r, &p, at, paused) {
                    if let Some(key) = key {
                        let want = msg["action"] == "pause";
                        if want == paused && paused == (c.state == "paused") {
                            o.play.room_result(n, key, true);
                        } else {
                            self.pending = Some((key.into(), c.key.clone(), want));
                            link.send(msg);
                        }
                    } else { link.send(msg) }
                } else {
                    if let Some(key) = key { o.play.room_result(n, key, false) }
                    o.ui.notice("The host controls playback.");
                }
            }
        }
        // The socket anchor is already projected at snapshot time, while
        // anchor_updated_at is the original write time. Project only from
        // the command, whose position is explicitly at execute_at.
        let mut step = c.step(now, at, paused, self.correction, self.report, me(r).is_some_and(|m| m["is_ready"] == true));
        if c.state == "playing" {
            step = self.drift.adjust(step, now, at, position(&s["duration"]));
        }
        match step {
            Step::Hold => {}
            Step::Correct { pause, seek } => {
                if c.state != "playing" && seek.is_some() {
                    // A long GOP need not contain a random access point in
                    // the permitted interval. Never loop or report a false position.
                    if self.static_seeks >= 3 { return Err("The player couldn’t match the room position.") }
                    self.static_seeks += 1;
                }
                if pause == Some(true) { o.play.room_command(n, "pause", 0.0) }
                if let Some(target) = seek { o.play.room_command(n, "seek", target) }
                if pause == Some(false) { o.play.room_command(n, "play", 0.0) }
                self.correction = now;
            }
            Step::Report(pending) => {
                self.static_seeks = 0;
                self.report = now;
                link.send(json!({"type": if pending {"ready"} else {"state_report"},
                    "session_id": session, "position_seconds": at, "is_paused": paused,
                    "is_ready": true, "command_id": c.key }))
            }
        }
        Ok(())
    }
}

#[derive(Debug, PartialEq)]
enum Step {
    Hold,
    Correct { pause: Option<bool>, seek: Option<f64> },
    Report(bool),
}

impl Command {
    fn tolerance(&self) -> f64 {
        match self.state.as_str() {
            "waiting" => 0.85,
            "playing" => 1.0,
            _ => 1.25,
        }
    }
    // A resumed socket may have a new timeline while the local reader
    // still reports the old pause and position. Never send that old time.
    fn controls_ready(&self, now: i64, at: f64, paused: bool, corrected: i64) -> bool {
        now >= self.at && now - corrected >= 300 && self.state != "waiting"
            && paused == (self.state == "paused") && (at - self.target(now)).abs() <= self.tolerance()
    }

    fn step(&self, now: i64, at: f64, paused: bool, corrected: i64, reported: i64, ready: bool) -> Step {
        let waiting = self.state == "waiting";
        let desired = self.state != "playing";
        let target = self.target(now);
        let delta = (at - target).abs();
        let tolerance = self.tolerance();
        if now < self.at || now - corrected < 300 { return Step::Hold }
        // A valid held frame may be slightly ahead of the pause anchor.
        // On resume, let the room clock reach that picture. Rewinding it to
        // a preceding keyframe would put this viewer behind all the others.
        if !desired && paused && at > target + 0.06 && delta <= 1.25 && now - self.at <= 1250 {
            return Step::Hold
        }
        if delta > tolerance || paused != desired {
            if now - corrected < 1200 { return Step::Hold }
            // The paused decoder can land on the preceding keyframe.
            // Retrying that same timestamp cannot advance it. Try the far
            // edge of the allowed window, still verifying the actual sample
            // against the unchanged host target before any acknowledgement.
            let aim = if desired && paused && corrected != 0 && at < target - tolerance {
                target + tolerance - 0.05
            } else { target };
            return Step::Correct {
                pause: (paused != desired).then_some(desired),
                seek: (delta > if desired { tolerance } else { 0.85 }).then_some(aim),
            }
        }
        let pending = waiting && !ready;
        let interval = if pending { 500 } else { 1500 };
        if now - reported >= interval { Step::Report(pending) } else { Step::Hold }
    }
}

pub(super) fn me(r: &Value) -> Option<&Value> { r["members"].as_array()?.iter().find(|m|m["is_self"] == true && m["connected"] == true) }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn room_presses_wait_for_the_resumed_players_actual_position() {
        let c = Command { key:"renewed".into(), issued:9900, at:10000, seconds:40.0, state:"playing".into() };
        assert!(!c.controls_ready(10000,30.0,true,0));
        assert!(!c.controls_ready(10000,30.0,false,0));
        assert!(!c.controls_ready(10000,40.0,true,0));
        assert!(!c.controls_ready(10050,40.0,false,10000));
        assert!(c.controls_ready(10500,40.5,false,10000));
        let room=json!({"phase":"playing","self_can_control_transport":true});
        let msg=intent(&room,&json!({"name":"play_pause"}),40.5,false).unwrap();
        assert_eq!(msg["action"],"pause");
        assert_eq!(msg["position_seconds"],40.5);
    }

    #[test]
    fn waiting_ack_needs_a_settled_clock_and_retries_until_the_member_is_ready() {
        let mut c = Command { key:"k".into(), issued:9900, at:10000, seconds:30.0, state:"waiting".into() };
        assert_eq!(c.step(9999,30.0,true,0,0,false), Step::Hold);
        assert_eq!(c.step(10000,10.0,false,0,0,false), Step::Correct { pause:Some(true), seek:Some(30.0) });
        assert_eq!(c.step(10100,30.0,true,10000,0,false), Step::Hold);
        assert_eq!(c.step(10500,30.0,true,10000,0,false), Step::Report(true));
        assert_eq!(c.step(11000,30.0,true,10000,10500,false), Step::Report(true));
        assert_eq!(c.step(11000,30.0,true,10000,10500,true), Step::Hold);
        c.state = "playing".into();
        assert_eq!(c.step(14000,30.0,false,0,0,true), Step::Correct { pause:None, seek:Some(34.0) });
        assert_eq!(c.step(14000,34.0,false,0,0,true), Step::Report(false));
    }

    #[test]
    fn room_a_paused_seek_that_lands_on_the_previous_keyframe_needs_a_different_target() {
        let c = Command { key: "pause".into(), issued: 9450, at: 10000, seconds: 3.664, state: "paused".into() };
        // One guest received pause late. It first corrects to the host's actual request.
        assert_eq!(c.step(10700, 5.2, false, 0, 0, true),
            Step::Correct { pause: Some(true), seek: Some(3.664) });
        let mut landed = 2.109;
        for i in 1..=3 {
            let time = 10700 + i * 1300;
            let Step::Correct { pause: None, seek: Some(aim) } = c.step(time, landed, true, time-1300, 0, true)
                else { panic!("do not report the wrong position or toggle play") };
            assert!((aim - c.seconds).abs() <= 1.25);
            // The paused decoder shows the first image at a two-second random access point.
            landed = (aim / 2.0).floor() * 2.0 + 0.109;
            if c.controls_ready(time+301, landed, true, time) { break }
        }
        assert_eq!(c.step(16000, landed, true, 14600, 0, true), Step::Report(false));
        assert_eq!(c.seconds, 3.664);
    }

    #[test]
    fn room_resume_lets_the_clock_catch_a_held_frame_instead_of_seeking_behind_it() {
        let c = Command { key: "resume".into(), issued: 9450, at: 10000, seconds: 3.440, state: "playing".into() };
        // Same Pause, ordinary host landing and a delayed guest landing.
        for sample in [4.195, 4.640] {
            assert_eq!(c.step(10001, sample, true, 0, 0, true), Step::Hold);
            let aligned = c.at + ((sample-c.seconds)*1000.0).round() as i64;
            assert_eq!(c.step(aligned, sample, true, 0, 0, true),
                Step::Correct { pause: Some(false), seek: None });
            assert_eq!(c.step(aligned+350, sample+0.35, false, aligned, 0, true), Step::Report(false));
        }
        // A genuine change of position still seeks promptly.
        assert_eq!(c.step(10000, 50.0, true, 0, 0, true),
            Step::Correct { pause: Some(false), seek: Some(c.seconds) });
    }

    #[test]
    fn room_resume_keeps_the_pause_anchor_even_if_the_decoder_landed_early_or_late() {
        let c = Command { key: "hold".into(), issued: 9450, at: 10000, seconds: 3.494, state: "paused".into() };
        let room = json!({"phase":"playing", "self_can_control_transport":true, "self_can_seek":true});
        for sample in [2.763,4.188] {
            assert!(c.controls_ready(16000, sample, true, 11000));
            for action in ["play", "play_pause"] {
                let v = c.request(&room, &json!({"name":action}), sample, true).unwrap();
                assert_eq!(v["action"], "play");
                assert_eq!(v["position_seconds"], c.seconds);
            }
            let seek = c.request(&room, &json!({"name":"seek","seconds":9.1}), sample, true).unwrap();
            assert_eq!(seek["position_seconds"], 9.1);
        }
        let playing=Command { state:"playing".into(), ..c };
        let pause=playing.request(&room, &json!({"name":"pause"}), 5.217, false).unwrap();
        assert_eq!(pause["position_seconds"], 5.217);
    }

    #[test]
    fn room_commands_with_identical_issue_times_reject_replays_without_resetting_the_budget() {
        let mut p = Player { revision: Some(4), session:"s".into(), ..Player::default() };
        let mut v = json!({"command_id":"a","session_id":"s","selection_revision":4,"action":"pause",
            "playback_state":"paused","position_seconds":10.25,"issued_at":"2026-01-02T00:00:00.001114Z",
            "execute_at":"2026-01-02T00:00:00.500Z"});
        p.receive(&v);
        v["command_id"]="b".into();
        p.receive(&v);
        p.static_seeks=2;
        v["command_id"]="a".into();
        p.receive(&v);
        assert_eq!(p.command.as_ref().unwrap().key, "b");
        assert_eq!(p.static_seeks,2);
        v["command_id"]="earlier".into();
        v["issued_at"]="2026-01-02T00:00:00.001097Z".into();
        p.receive(&v);
        assert_eq!(p.command.as_ref().unwrap().key, "b");
        assert_eq!(p.static_seeks,2);
        v["command_id"]="c".into();
        v["issued_at"]="2026-01-02T00:00:00.001201Z".into();
        p.receive(&v);
        assert_eq!(p.command.as_ref().unwrap().key, "c");
        assert_eq!(p.static_seeks,0);
    }

    #[test]
    fn command_identity_and_scheduled_position_survive_delayed_frames() {
        let mut player = Player { revision: Some(4), session:"s".into(), ..Player::default() };
        let mut v = json!({"command_id":"new","session_id":"s","selection_revision":4,"action":"play",
            "playback_state":"playing","position_seconds":10.25,"issued_at":"2026-01-02T00:00:00Z",
            "execute_at":"2026-01-02T00:00:00.500Z"});
        player.receive(&v);
        let c = player.command.as_ref().unwrap();
        assert_eq!(c.target(c.at+1250),11.5);
        v["command_id"]="old".into();
        v["issued_at"]="2026-01-01T00:00:00Z".into();
        player.receive(&v);
        v["issued_at"]="2026-01-03T00:00:00Z".into();
        v["session_id"]="different".into();
        player.receive(&v);
        v["session_id"]="s".into();
        v["selection_revision"]=3.into();
        player.receive(&v);
        assert_eq!(player.command.unwrap().key,"new");
    }

    #[test]
    fn room_playing_seek_retries_back_off_limit_lead_and_reset_after_alignment() {
        let seek = |target| Step::Correct {pause: None, seek: Some(target)};
        let mut d = Drift::default();
        let mut now = 10000;
        for (i, delay) in [1000, 2000, 4000, 8000, 16000, 16000].into_iter().enumerate() {
            let at = 30.0 + (now - 10000) as f64/1000.0;
            let lead = if i == 0 { 0.0 } else if i == 1 { 1.5 } else { 2.0 };
            let actual = at - if i==1 { 1.5 } else { 3.2 };
            assert_eq!(d.adjust(seek(at), now, actual, Some(120.0)), seek(at + lead));
            now += delay;
            assert_eq!(d.due, now);
            assert_eq!(d.adjust(seek(at), now - 1, actual, Some(120.0)), Step::Hold);
        }
        assert_eq!(d.adjust(seek(119.0), now, 116.0, Some(120.0)), seek(119.0));
        assert_eq!(d.adjust(Step::Report(false), now+350, 119.0, None), Step::Report(false));
        assert_eq!(d.adjust(seek(10.0), now+400, 7.0, None), seek(10.0));
    }

    #[test]
    fn room_clock_prefers_the_fastest_of_eight_and_expires_that_sample() {
        let mut clock = Clock::default();
        for n in 0..=8 {
            let start = 1000 + n*5000;
            clock.sent = start;
            // All echos arrive after the server read the packet at +50 ms.
            // A busy downlink delays the last eight by another 840 ms.
            let reply = start + if n == 0 { 100 } else { 940 };
            let stamp = format!("1970-01-01T00:00:{:02}.050Z", start / 1000 + 1);
            let pong = json!({"client_sent_at": start.to_string(), "server_received_at":stamp,"server_sent_at":stamp});
            clock.pong(&pong, reply);
            assert_eq!(clock.server(reply), Some(reply + if n < 8 { 1000 } else { 580 }));
        }
    }

    #[test]
    fn room_clock_rejects_replayed_echoes_and_subtracts_server_processing() {
        let mut clock = Clock { sent:1000, ..Default::default() };
        let v = json!({"client_sent_at":"1000","server_received_at":"1970-01-01T00:00:02.050Z",
            "server_sent_at":"1970-01-01T00:00:02.510Z"});
        clock.pong(&v,1560);
        clock.pong(&v,1910);
        assert_eq!(clock.server(2000), Some(3000));
        clock.sent = 3000;
        clock.pong(&json!({"client_sent_at":"3000","server_received_at":"1970-01-01T00:00:04.050Z",
            "server_sent_at":"1970-01-01T00:00:04.050Z"}), 3400);
        assert_eq!(clock.server(3400), Some(4400));
    }

    #[test]
    fn room_playing_drift_above_one_second_needs_correction_before_a_control() {
        let c = Command { key: "play".into(), issued: 9400, at: 10000, seconds: 3.605, state: "playing".into() };
        // Observed guest after the delayed pause. It is 1.076 s behind.
        assert!(!c.controls_ready(11747, 4.276, false, 0));
        assert_eq!(c.step(11747, 4.276, false, 0, 0, true),
            Step::Correct {pause: None, seek: Some(c.target(11747))});
        let edge = c.target(12500)-1.0;
        assert!(c.controls_ready(12500, edge, false, 0));
        assert_eq!(c.step(12500, edge, false, 0, 0, true), Step::Report(false));
    }

    #[test]
    fn clock_uses_the_echoed_round_trip_and_rejects_stale_pongs() {
        let mut clock = Clock { sent:1000, ..Clock::default() };
        let mut v = json!({"client_sent_at":"999","server_received_at":"1970-01-01T00:00:02.050Z",
            "server_sent_at":"1970-01-01T00:00:02.050Z"});
        clock.pong(&v,1100);
        assert_eq!(clock.server(1100),None);
        v["client_sent_at"]="1000".into();
        clock.pong(&v,1100);
        assert_eq!(clock.server(1100),Some(2100));
    }

    #[test]
    fn transport_requires_the_latest_distinct_grants() {
        let mut r = json!({"phase":"playing","self_role":"guest","self_can_control_transport":true});
        let seek = json!({"name":"seek","seconds":12});
        let toggle = json!({"name":"play_pause"});
        assert!(intent(&r,&seek,9.0,true).is_none());
        assert_eq!(intent(&r,&toggle,9.0,true).unwrap()["action"],"play");
        r["self_can_seek"]=true.into();
        assert_eq!(intent(&r,&seek,9.0,true).unwrap()["position_seconds"],12.0);
        r["self_can_control_transport"]=false.into();
        assert!(intent(&r,&toggle,9.0,false).is_none());
        r["up_next"]=json!({});
        assert!(intent(&r,&seek,9.0,false).is_none());
    }
}

#[cfg(test)]
mod bookmark_stall {
    use super::*;

    #[test]
    fn each_local_order_has_its_own_deadline_and_network_buffering_is_normal() {
        let (ui, play, who) = crate::runtime::play::room_fixture();
        let owner = Owner { mix:None, ui, who, play, viewer:0, visit:0, epoch:0,
            panel:Cell::new(0), run:Cell::new(Some(1)), base:Cell::new(1) };
        let mut link = wire::offline();
        let mut player = Player { session:"mine".into(), attach:1, command:Some(Command {
            key:"play".into(), issued:0, at:1, seconds:10.0, state:"playing".into()
        }), ..Default::default() };
        let room = json!({"selected_file_id":8,"attached_session_id":"mine","playback_state":"playing"});
        let mut sample = json!({"session":"mine","file":8,"at":10,"ready":false,"localRetry":true,"order":"a"});
        for (order, start) in [("a", 100), ("b", 42_100)] {
            sample["order"] = order.into();
            for now in [start, start + 41_000] {
                player.drive(&owner, 1, &room, &sample, &mut link, now).unwrap();
                assert!(!player.stalled);
            }
        }
        assert_eq!(player.drive(&owner, 1, &room, &sample, &mut link, 87_101),
            Err("The player couldn’t prepare the room position."));
        sample["localRetry"] = false.into();
        sample["order"] = "network".into();
        player.drive(&owner, 1, &room, &sample, &mut link, 90_000).unwrap();
        assert!(!player.stalled);
        player.drive(&owner, 1, &room, &sample, &mut link, 150_000).unwrap();
        assert!(player.stalled);
    }
}
