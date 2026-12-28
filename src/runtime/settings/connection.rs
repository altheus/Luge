//! Never follow the advertised probe URL. The client owns the fixed,
//! authenticated COUNT request and the transport's ten-second cutoff.
use super::*;
use std::time::Instant;
use time::{format_description::well_known::Rfc3339, OffsetDateTime};

const CONNECTION: &str = "/playback/connection";
const PROBE: &str = "/playback/bandwidth-probe?size=16000000&media_path=true";

#[derive(Default)]
pub(super) struct Connection {
    pub shown: bool,
    pub can_test: bool,
    pub testing: bool,
    pub message: String,
    pub speed: String,
    pub reset_failed: bool,
    pub data: Value,
    revision: u64,
}

fn rate(value: &Value) -> String {
    bitrate(value).to_lowercase().replace("mbps", "Mbps")
}

fn age(now: u64, date: &str) -> String {
    let Ok(t) = OffsetDateTime::parse(date, &Rfc3339) else { return "NaN days ago".into() };
    let ms = now as f64 - (t.unix_timestamp_nanos() / 1_000_000) as f64;
    let (interval, unit) = if ms < 60_000.0 { return "just now".into() }
        else if ms < 3_600_000.0 { (60_000.0, "minute") }
        else if ms < 86_400_000.0 { (3_600_000.0, "hour") }
        else { (86_400_000.0, "day") };
    let count = (ms / interval).round();
    format!("{count} {unit}{} ago", if count == 1.0 { "" } else { "s" })
}

impl Connection {
    pub fn words(&self, now: u64) -> String {
        if !self.speed.is_empty() { return self.speed.clone() }
        let probe = &self.data["probe"];
        let reading = if probe.is_object() { probe } else { &self.data["playback_sample"] };
        if !reading.is_object() { return "Not measured yet".into() }
        let speed = rate(&reading["kbps"]);
        let age = age(now, text(&reading["measured_at"]));
        if !probe.is_object() { return format!("Faster than {speed} · Playback sample {age}") }
        let link = match text(&probe["transport"]) {
            "wifi" => "Wi-Fi", "ethernet" => "Ethernet", "cellular" => "cellular", _ => "This connection",
        };
        let prefix = if probe["lower_bound"] == true { "Faster than " } else { "" };
        format!("{prefix}{speed} · {link} · {age}")
    }

    pub fn limit(&self, ui: &Ui) -> String {
        let v = &self.data["learned_limit"];
        let day = OffsetDateTime::parse(text(&v["observed_at"]), &Rfc3339).ok().and_then(|date| {
            let offset = ui.zone_offset(None, date.unix_timestamp()).unwrap_or_default();
            date.checked_add(time::Duration::minutes(i64::from(offset)))
        });
        let when = day.map(|date| format!(" on {:.3} {}", date.month().to_string(), date.day())).unwrap_or_default();
        format!("Limited to {} after buffering{when}", rate(&v["kbps"]))
    }

    pub fn budget(&self) -> String {
        format!("Silo estimates {} is available for playback.", rate(&self.data["auto_budget_kbps"]))
    }
}

fn measurement(bytes: &str, ms: f64, receipt: Option<&str>) -> Result<Value> {
    let bytes = bytes.trim().parse::<u64>().ok().filter(|n| (1..=9_007_199_254_740_991).contains(n))
        .ok_or_else(Error::invalid)?;
    let duration = ms.round().max(1.0) as u64;
    let measured = (bytes as f64 * 8.0 / duration as f64).round() as u64;
    let kbps = measured.clamp(100, 1_000_000);
    let mut body = json!({"bytes":bytes, "duration_ms":duration, "kbps":kbps, "transport":"other",
        "manual":true, "lower_bound":measured > kbps});
    if let Some(value) = receipt.filter(|s| !s.is_empty()) { body["connection_receipt"] = value.into(); }
    Ok(body)
}

impl Editor {
    pub(super) async fn connection(&self) {
        let revision = self.state.borrow().connection.revision;
        let result = async {
            let caps = self.ui.client().get(&self.who, "/playback/capabilities").await?;
            if !self.visible() || !list(&caps["features"]).iter().any(|v| v == "connection_speed_v1") {
                return Err(Error::Changed)
            }
            let can_test = !text(&caps["bandwidth_probe_url"]).is_empty();
            let reply = self.ui.client().get(&self.who, CONNECTION).await?;
            Ok((can_test, reply))
        }.await;
        if !self.visible() { return }
        let mut s = self.state.borrow_mut();
        if s.connection.revision != revision { return }
        if let Ok((can_test, data)) = result {
            s.connection.data = data;
            s.connection.shown = !s.connection.data.is_null();
            s.connection.can_test = can_test;
        } else { s.connection.shown = false; }
        drop(s);
        self.draw();
    }

    async fn probe(&self) -> Result<(Value, bool)> {
        let start = Instant::now();
        let reply = self.ui.client().response(&self.who, &Request::get(PROBE), &|| !self.live()).await?;
        let elapsed = start.elapsed().as_secs_f64() * 1000.0;
        if reply.status != 200 { return Err(Error::http(&reply)) }
        let receipt = reply.heads.iter().find(|(k,_)| k.eq_ignore_ascii_case("Silo-Connection-Receipt"))
            .map(|(_, v)| v.trim());
        let body = measurement(std::str::from_utf8(&reply.body).map_err(|_| Error::invalid())?, elapsed, receipt)?;
        if !self.live() { return Err(Error::Changed) }
        let request = Request::write("POST", "/playback/bandwidth-probe/results", Some(&body));
        let saved = self.request(request).await.is_ok();
        Ok((body["kbps"].clone(), saved))
    }

    pub(super) fn test_speed(&self) {
        {
            let mut s = self.state.borrow_mut();
            if s.connection.testing { return }
            s.connection.testing = true;
            s.connection.revision += 1;
            s.connection.speed.clear();
            s.connection.message.clear();
        }
        self.draw();
        self.spawn(|e| async move {
            let result = e.probe().await;
            if !e.live() { return }
            let reading = if result.is_ok() { e.ui.client().get(&e.who, CONNECTION).await.ok() } else { None };
            if !e.live() { return }
            let mut s = e.state.borrow_mut();
            let c = &mut s.connection;
            c.testing = false;
            c.revision += 1;
            if let Some(data) = reading { c.data = data; }
            if let Ok((kbps, saved)) = result {
                c.speed = format!("{} · measured just now on this connection", rate(&kbps));
                if !saved { c.message = "Run the test again to save a new result.".into(); }
            } else { c.message = "The speed test failed. Check your connection.".into(); }
            drop(s);
            e.redraw();
        });
    }

    pub(super) fn reset_limit(&self) {
        self.spawn(|e| async move {
            let request = Request::write("DELETE", "/playback/connection/learned-limit", None);
            let reset = e.request(request).await.is_ok();
            if !e.live() { return }
            let reading = if reset { e.ui.client().get(&e.who, CONNECTION).await.ok() } else { None };
            if !e.live() { return }
            let mut s = e.state.borrow_mut();
            s.connection.reset_failed = !reset;
            s.connection.revision += 1;
            if let Some(data) = reading { s.connection.data = data; }
            drop(s);
            e.redraw();
        });
    }
}
