//! A monotonic local clock with an offset measured on a prompt server
//! response. Long polls include the server's wait, so do not halve their RTT.
use super::wire::{device, group, mounted, ms, paused};
use super::super::{list, text};
use serde_json::Value;

#[derive(Default)]
pub(super) struct Clock {
    offset: Option<i128>,
    best: Option<(u64, u64)>,
}
impl Clock {
    pub fn record(&mut self, sent: u64, received: u64, server: u64, wait: bool) {
        let delay = received.saturating_sub(sent);
        if !wait && self.best.is_none_or(|(gap, at)| delay <= gap || received.saturating_sub(at) >= 60_000) {
            self.best = Some((delay, received));
            self.offset = Some(server as i128 + (delay / 2) as i128 - received as i128);
        } else if self.offset.is_none() {
            self.offset = Some(server as i128 - received as i128);
        }
    }
    pub fn server(&self, now: u64) -> u64 {
        (now as i128 + self.offset.unwrap_or_default()).clamp(0, u64::MAX as i128) as u64
    }
}

/// If two reports project to the same point too soon, repeat the first sample
/// verbatim. It does not count as evidence that a buffering leader is moving.
pub(super) fn same_projection(a: &Value, b: &Value, elapsed: u64) -> bool {
    if !mounted(a, b) || paused(a) != paused(b) { return false }
    match (ms(a), ms(b)) {
        (Some(a_ms), Some(b_ms)) => a_ms.saturating_add(if paused(a) { 0 } else { elapsed }).abs_diff(b_ms) <= 50,
        _ => false,
    }
}

#[derive(Default)]
pub(super) struct Follow {
    observed: Option<(u64, Value)>,
    steady: bool,
    quiet_until: u64,
    corrected: u64,
}

impl Follow {
    /// A shared command can be visible in the roster before it is applied on
    /// the leader. Forget the planned sample and let fresh evidence come in.
    pub fn hold(&mut self, now: u64) {
        self.observed = None;
        self.steady = false;
        self.quiet_until = now.saturating_add(1000);
    }
    pub fn update(&mut self, snapshot: &Value, now: u64) {
        let me = device(snapshot, text(&snapshot["self_id"]));
        let leader = me.filter(|me| !group(me).is_empty() && me["leader"] != true).and_then(|me| {
            list(&snapshot["devices"]).iter().find(|other| other["leader"] == true && group(other) == group(me)
                && other["content_id"] == me["content_id"] && other["file_id"] == me["file_id"]
                && !text(&me["file_id"]).is_empty() && !text(&other["session_id"]).is_empty())
        });
        let Some(leader) = leader.filter(|_| now >= self.quiet_until) else {
            self.observed = None;
            self.steady = false;
            return
        };
        let Some(at) = snapshot["server_ms"].as_u64() else { return };
        let Some(position) = ms(leader) else { self.observed = None; return };
        self.steady = false;
        if let Some((before, previous)) = &self.observed {
            let since = at.saturating_sub(*before);
            if previous["id"] == leader["id"] && same_projection(previous, leader, since) {
                if since < 200 { return }
                self.steady = true;
            }
        }
        // Keep only the public fields needed to compare this clock.
        self.observed = Some((at, serde_json::json!({"id":leader["id"], "session_id":leader["session_id"],
            "content_id":leader["content_id"], "file_id":leader["file_id"], "paused":paused(leader),
            "position":position as f64 / 1000.0})));
    }
    /// Correct only a material difference on the same timeline. Do not chase
    /// a different edition, a buffering device or the last two seconds.
    pub fn target(&mut self, now: u64, server: u64, local: &Value, duration: Option<u64>) -> Option<u64> {
        let (at, leader) = self.observed.as_ref()?;
        let elapsed = server.saturating_sub(*at);
        if now < self.quiet_until || now < self.corrected || elapsed > 5000 ||
            local["content_id"] != leader["content_id"] || local["file_id"] != leader["file_id"] ||
            paused(leader) != paused(local) || (!paused(leader) && !self.steady && elapsed < 1000) { return None }
        let target = ms(leader)?.saturating_add(if paused(leader) { 0 } else { elapsed });
        if target.abs_diff(ms(local)?) < 750 || duration.is_some_and(|end| target.saturating_add(2000) >= end) { return None }
        self.corrected = now.saturating_add(5000);
        Some(target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn only_a_short_round_trip_refines_the_server_clock() {
        let mut clock = Clock::default();
        clock.record(50, 150, 1000, false);
        assert_eq!(clock.server(150), 1050);
        clock.record(200, 1200, 2100, true);
        assert_eq!(clock.server(1200), 2100);
        clock.record(1500, 1510, 3005, false);
        assert_eq!(clock.server(1510), 3010);
    }
    fn roster(at: u64, position: f64) -> Value {
        json!({"self_id":"M", "server_ms":at, "devices":[
            {"id":"M","session_id":"mine","content_id":"x","file_id":"7","group_id":"g"},
            {"id":"L","session_id":"other","content_id":"x","file_id":"7","group_id":"g","position":position,"leader":true}]})
    }
    #[test]
    fn follow_only_after_two_matching_samples_or_a_second_of_quiet() {
        let mut f = Follow::default();
        let local = json!({"content_id":"x","file_id":"7","position":3});
        f.update(&roster(5000, 7.0), 0);
        f.update(&roster(5100, 7.1), 100);
        assert_eq!(f.target(100, 5100, &local, None), None);
        f.update(&roster(5300, 7.0), 300);
        assert_eq!(f.target(300, 5300, &local, None), None);
        f.update(&roster(5600, 7.31), 600);
        assert_eq!(f.target(600, 5600, &local, None), Some(7310));
        assert_eq!(f.target(700, 5700, &local, None), None);
        f.hold(800);
        f.update(&roster(6050, 14.0), 1050);
        assert_eq!(f.target(6000, 11000, &local, None), None);
        f.update(&roster(11000, 14.0), 6000);
        assert_eq!(f.target(6999, 11999, &local, None), None);
        assert_eq!(f.target(7000, 12000, &local, None), Some(15000));
    }
    #[test]
    fn no_correction_across_episodes_files_groups_or_at_the_end() {
        let local = json!({"content_id":"x","file_id":"7","position":3});
        for key in ["content_id","file_id","group_id"] {
            let mut f = Follow::default();
            let mut s = roster(5000, 7.0);
            s["devices"][1][key] = "different".into();
            f.update(&s, 0);
            assert_eq!(f.target(1000, 6000, &local, None), None);
        }
        let mut f = Follow::default();
        f.update(&roster(5000, 7.0), 0);
        assert_eq!(f.target(1000, 6000, &local, Some(9500)), None);
        assert_eq!(f.target(7000, 12000, &local, None), None);
    }
}
