//! What we tell Silo about the player, what we ask, and what its answers mean. Original delivery is the default.
//! Compatible delivery can be requested for the same file after a failure.
use super::{id, list, low, num, text};
use serde_json::{json, Map, Value};

/// The server's own bounds for what a replan lists.
const MOST_TRIED: usize = 16;
const MOST_COUNTED: usize = 8;
/// Its name for a film's address that didn't work: the main server sends the same file then.
pub const NODE: &str = "sourceRefused";

/// From `/playback/capabilities`.
#[derive(Clone, Debug)]
pub struct Server { pub installation: String, features: Vec<String> }
impl Server {
    pub fn read(body: &Value) -> Option<Server> {
        let installation = id(&body["installation_id"]);
        (!installation.is_empty()).then(|| Server { installation, features: list(&body["features"]).iter().map(|f| text(f).into()).collect() })
    }
    pub fn has(&self, feature: &str) -> bool { self.features.iter().any(|f| f == feature) }
}
/// This program, as the pages know it.
#[derive(Clone, Debug, Default)]
pub struct App { pub version: String, pub agent: String }

const VIDEO: [&str; 2] = ["h264", "hevc"];
const FILES: [&str; 5] = ["mkv", "matroska", "mp4", "mov", "m4v"];
/// Sent to the television as they are; what it doesn't take is the player's to refuse or unpack.
const SOUND: [&str; 5] = ["aac", "ac3", "eac3", "truehd", "dts"];
/// The player unpacks these itself, and the television takes two channels from it.
const STEREO: [&str; 7] = ["opus", "flac", "alac", "pcm_s16le", "pcm_s24le", "pcm_s16be", "pcm_s24be"];
/// `header_authenticated_media_v1` is left out: without it Silo signs the film's address, and no sign-in goes to the player.
const FEATURES: [&str; 8] = ["playback_plan_v3", "neutral_playback_v3_contract_v1", "playback_route_diagnostics", "seek_reanchor_v1", "direct_stream_resume_v1", "plan_source_duration_v1", "client_video_transformations_v1", "parallel_range_origin_v1"];
/// Named only to a server that has them.
const LATER: [&str; 5] = [super::control::FEATURE, "buffering_quality_v1", "paused_timeout_v1", super::parts::FEATURE, "subrip_sidecar_v1"];

// DeliveryClass*V3 and DeliveryCapabilityV3 in Silo's protocol_v3.go.
// Use the same signed original class when checking a returned plan. No
// progressive or HLS fallback may silently replace a Profile 7 file.
const ORIGINAL: &str = "original_http";
fn deliveries(server: &Server, sound: &[&str]) -> Value {
    let subtitles = json!({ "embedded_text": true, "sidecar_text": true, "ass_styling": true, "embedded_bitmap": true, "sidecar_bitmap": true, "font_attachments": true });
    let mut routes = Map::new();
    for class in [ORIGINAL, "progressive", "hls"] {
        let enabled = class == ORIGINAL;
        let mut capability = json!({
            "enabled": enabled, "supported_on_device": enabled,
            "subtitles": subtitles, "max_channels": 8, "auth_header_refresh": false,
            "audio_passthrough_codecs": [], "audio_decode_codecs": [], "video_codecs": [], "containers": [],
            "features": [], "validated_claims": [], "transformations": [],
        });
        if enabled {
            capability["containers"] = json!(FILES);
            capability["video_codecs"] = json!(VIDEO);
            capability["audio_decode_codecs"] = json!(sound);
            if server.has("explicit_codec_lists_v1") { capability["features"] = json!(["explicit_codec_lists_v1"]) }
            capability["validated_claims"] = json!(["client_selected_audio_track_v1", "client_managed_dynamic_range_v1"]);
            capability["transformations"] = ["client_dv7_to_dv81", "client_dv7_to_hdr10"].iter().map(|name| {
                json!({ "name": name, "executor": "client", "recipe_version": "1", "validated_claims": [] })
            }).collect();
        } else {
            capability["failure_reason"] = "native_player_plays_originals".into();
        }
        routes.insert(class.to_owned(), capability);
    }
    Value::Object(routes)
}

/// The part a start and a replan share. Dolby Vision 7 is claimed twice: servers that don't know the claim that this player
/// manages the picture's range itself go by the conversions, which never touch the file either.
fn request(server: &Server, app: &App, file: &Value, requested: Option<i64>) -> Map<String, Value> {
    let channels = channels(file, requested);
    let mut sound: Vec<&str> = SOUND.iter().chain(if channels <= 2.0 { &STEREO[..] } else { &[] }).copied().collect();
    // Declare a chosen extra codec only when the original can travel
    // through the existing pipeline. Conversion replaces both lists.
    if let Some((_,track)) = requested.and_then(|id| super::pick::audio_row(file,id))
        .filter(|(_,track)| super::pick::candidate_codec(track) || super::pick::downmix(track)) {
        let codec = text(&track["codec"]);
        if !sound.iter().any(|name| name.eq_ignore_ascii_case(codec)) { sound.push(codec); }
    }
    let range = json!({ "hdr10": true, "hdr10_plus": false, "hlg": true, "dolby_vision_profiles": [5, 7, 8] });
    let features: Vec<&str> = FEATURES.into_iter().chain(LATER.into_iter().filter(|f| server.has(f))).collect();
    let mut all = json!({
        "installation_id": server.installation, "protocol_version": 3, "client_features": features, "quality_preference": "original", "metered": false,
        "client_capabilities": { "video_evidence": "declared", "audio_evidence": "declared", "codecs_video": VIDEO, "codecs_video_hardware": [], "codecs_audio": sound, "containers": FILES, "max_resolution": "2160p", "hdr": true, "video_decode": [] },
        "client_playback_context": {
            "protocol_version": 3, "form_factor": "tv", "app_version": app.version, "device": { "platform": "webos", "manufacturer": "LG", "platform_details": { "user_agent": app.agent.chars().take(128).collect::<String>() } },
            "output": { "display": { "hdr_evidence": "exact", "hdr_types": range }, "hdr_details": range }, "deliveries": deliveries(server, &sound),
        },
    });
    // What it learned of the connection is no reason to send less than the file.
    // A transport claim belongs to this file only. No raw elementary
    // stream or unverified Dolby Vision transport is advertised.
    let container = low(&file["container"]);
    if matches!(container.as_str(), "ts" | "mpegts" | "m2ts" | "mts")
        && matches!(super::play::picture::codec(file).to_ascii_lowercase().as_str(), "h264" | "hevc")
        && !num(&file["video_tracks"][0]["dv_profile"]).is_some_and(|p| p > 0.0)
        && file["dynamic_range"] != "dolby_vision" {
        for path in ["/client_capabilities/containers","/client_playback_context/deliveries/original_http/containers"] {
            if let Some(items) = all.pointer_mut(path).and_then(Value::as_array_mut) {
                items.push(container.clone().into());
                if container != "mpegts" { items.push("mpegts".into()); }
            }
        }
    }
    if server.has("buffering_quality_v1") { all["learned_limit"] = "ignore".into() }
    match all { Value::Object(all) => all, _ => Map::new() }
}
fn with(mut all: Map<String, Value>, more: Value) -> Value { if let Value::Object(more) = more { all.extend(more) } all.into() }
fn track(file: &str, at: i64) -> String { format!("file:{file}:audio:{at}") }

/// The channels of the sound that will play: the one asked for, else the one Silo says it takes, else the file's.
fn channels(file: &Value, sound: Option<i64>) -> f64 {
    let all = list(&file["audio_tracks"]);
    let wanted = sound.or_else(|| num(&file["effective_audio_track_index"]).map(|n| n as i64));
    let one = match wanted { Some(at) => super::sound(file, at), None => all.iter().find(|t| super::yes(&t["default"])).or(all.first()) };
    one.and_then(|t| num(&t["channels"])).unwrap_or(2.0)
}

/// `/playback/start`. Never with a subtitle: the player draws them, and a plan that carries one could draw it into the picture.
pub fn start(server: &Server, app: &App, profile: &str, attempt: &str, file: &Value, sound: Option<i64>, at: f64) -> Value {
    let name = id(&file["file_id"]);
    let mut all = with(request(server, app, file, sound), json!({
        "file_id": name, "profile_id": profile, "playback_attempt_id": attempt, "subtitle_fidelity_preference": "compatible", "progress_persistence": "server", "start_position": at,
    }));
    if let Some(at) = sound { all["audio_track_id"] = track(&name, at).into(); all["audio_track_index"] = at.into() }
    all
}

/// The plan that plays, and how it came to be.
#[derive(Clone, Debug)]
pub struct Active {
    pub plan: Value,
    /// This playback's name, and this plan's within it.
    pub attempt: String,
    pub step: String,
    /// The plans that failed since the last one that worked.
    tried: Vec<String>,
    /// A retry or renewal must keep the original attempt's wire formats, even after a new capabilities read.
    features: Value,
    pub sequence: u64,
}
impl Active {
    pub fn new(plan: Value, attempt: String, step: String, start: &Value) -> Active {
        Active { plan, attempt, step, tried: Vec::new(), features: start["client_features"].clone(), sequence: 0 }
    }
    pub fn has(&self, feature: &str) -> bool { list(&self.features).iter().any(|f| f == feature) }
    pub fn session(&self) -> String { id(&self.plan["session_id"]) }
    pub fn file(&self) -> String { id(&self.plan["effective_media_file_id"]) }
    pub fn sound(&self) -> Option<i64> { num(&self.plan["selected_tracks"]["audio"]["index"]).map(|n| n as i64) }
    /// `/playback/{session}/replan`: a new address, or with `node` (what went wrong there) one that isn't the delivery node's.
    /// Gives the plans it names as tried, for `follow`.
    pub fn replan(&self, server: &Server, app: &App, request_id: &str, file: &Value, sound: Option<i64>, at: f64, node: Option<&str>) -> (Value, Vec<String>) {
        let key = id(&self.plan["plan_attempt_key"]);
        // The same plan is wanted again, only from the main server: naming it would rule it out.
        let tried = if node.is_some() { self.tried.clone() } else { vec![key.clone()] };
        let selected = sound.map_or_else(|| self.plan["selected_tracks"]["audio"].clone(), |at| json!({ "id": track(&id(&file["file_id"]), at), "index": at }));
        let mut all = with(request(server, app, file, sound), json!({
            "operation": if node.is_some() { "failure_recovery" } else { "track_change" }, "playback_attempt_id": self.attempt, "replan_request_id": request_id, "failed_plan_id": self.plan["plan_id"],
            "plan_attempt_id": self.step, "plan_attempt_key": key, "attempted_plan_keys": tried, "attempt_count": tried.len().clamp(1, MOST_COUNTED), "position_seconds": at,
            "selected_tracks": if selected.is_null() { json!({}) } else { json!({ "audio": selected }) }, "local_mutations": [],
        }));
        if self.features.is_array() { all["client_features"] = self.features.clone() }
        if let Some(why) = node { all["failure"] = json!({ "classification": NODE, "message": format!("native player: {why}") }) }
        (all, if node.is_some() { tried } else { Vec::new() })
    }
    /// A transport outage changes neither the requested route nor the list
    /// of recipes previously ruled out within this attempt (§6.2).
    pub fn reconnect(&self, server: &Server, app: &App, request_id: &str, file: &Value, sound: Option<i64>, at: f64) -> (Value, Vec<String>) {
        let (mut body, _) = self.replan(server, app, request_id, file, sound, at, None);
        body["attempted_plan_keys"] = json!(self.tried);
        body["attempt_count"] = self.tried.len().clamp(1, MOST_COUNTED).into();
        (body, self.tried.clone())
    }
    /// Unlike a delivery node failure, a withdrawal or failed decoder rules
    /// out this route. Keep the failed keys in the same playback attempt.
    pub fn failed_route(&self, server: &Server, app: &App, request_id: &str, file: &Value, sound: Option<i64>, at: f64, failure: (&str, &str)) -> (Value, Vec<String>) {
        let (mut body, _) = self.replan(server, app, request_id, file, sound, at, None);
        let key = id(&self.plan["plan_attempt_key"]);
        let mut tried = self.tried.clone();
        tried.retain(|other| other != &key);
        tried.push(key);
        tried.drain(..tried.len().saturating_sub(MOST_TRIED));
        body["operation"] = "failure_recovery".into();
        body["failure"] = json!({ "classification": failure.0, "message": failure.1 });
        body["attempted_plan_keys"] = json!(tried);
        body["attempt_count"] = tried.len().min(MOST_COUNTED).into();
        (body, tried)
    }
    /// The answer to that takes this one's place.
    pub fn follow(&mut self, plan: Value, step: String, mut tried: Vec<String>) {
        tried.drain(..tried.len().saturating_sub(MOST_TRIED));
        // A sequence counts within its session.
        if id(&plan["session_id"]) != self.session() { self.sequence = 0 }
        (self.plan, self.step, self.tried) = (plan, step, tried);
    }
}

/// What an answer says about the playback.
#[derive(Debug, PartialEq)]
pub enum Answer {
    Plan(Value),
    Fine(Value),
    /// Nothing, or a server in trouble: the same is asked again, word for word, after this many ms if it says so.
    Away(Option<u64>),
    /// Another file than the original, in this session.
    Converted(String),
    /// The server ended the session on purpose: no new one.
    Ended(&'static str),
    /// It doesn't know the session.
    Gone,
    /// This isn't what it goes by any more.
    Conflict,
    /// It was set up anew: its id is read again.
    Moved,
    /// The film can't play, by the server's name for why, and whether a new attempt can bring a yes.
    No { reason: String, again: bool },
    /// Anything else, by the server's name for it.
    Fault(String),
}
/// `status` 0: no answer.
pub fn read(status: u16, body: &str, wait: Option<f64>) -> Answer {
    let body: Value = serde_json::from_str(body).unwrap_or_default();
    // The last part of a problem's type is its name.
    let code = text(&body["type"]).rsplit('/').next().unwrap_or("");
    match (status, code) {
        (200..=299, _) if body["outcome"] == "playable" && body["playback_plan"].is_object() => {
            let plan = body["playback_plan"].clone();
            if !super::valid_id(&id(&plan["session_id"])) { return Answer::Fault("missing playback session".into()) }
            if plan["delivery"] == ORIGINAL || super::transcode::hls(&plan) { Answer::Plan(plan) } else { Answer::Converted(id(&plan["session_id"])) }
        }
        (200..=299, _) if body["terminal"].is_object() => Answer::No { reason: text(&body["terminal"]["reason"]).into(), again: super::yes(&body["terminal"]["retryable"]) },
        (200..=299, _) => Answer::Fine(body),
        (0 | 408 | 429 | 500..=599, _) => Answer::Away(wait.filter(|s| *s > 0.0).map(|s| (s * 1000.0) as u64)),
        (410, "playback_session_paused_timeout") => Answer::Ended("Playback stopped because it was paused for too long."),
        (410, "playback_session_ended") => Answer::Ended(match text(&body["reason"]) {
            "admin" => "An administrator stopped playback.",
            "no_progress" => "Playback stopped because nothing had played for a while.",
            _ => "The server ended this playback.",
        }),
        (410, _) => Answer::Ended("The server ended this playback."),
        (404, _) => Answer::Gone,
        (409, "installation_changed") => Answer::Moved,
        (409, _) => Answer::Conflict,
        _ => Answer::Fault(format!("{status} {code}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn server() -> Server { Server::read(&json!({ "installation_id": "i", "features": ["paused_timeout_v1", "something_new"] })).unwrap() }
    fn plan() -> Value { json!({ "session_id": "s1", "plan_id": "p1", "plan_attempt_key": "k1", "delivery": "original_http", "stream": { "url": "https://node/x" }, "effective_media_file_id": 7, "selected_tracks": { "audio": { "id": "file:7:audio:0", "index": 0 } } }) }
    fn file() -> Value { json!({ "file_id": "7", "audio_tracks": [{ "codec": "flac", "channels": 2 }, { "codec": "truehd", "channels": 8 }] }) }

    #[test]
    fn only_the_original_is_asked_for() {
        let body = start(&server(), &App::default(), "p", "a", &file(), None, 12.5);
        let ways = &body["client_playback_context"]["deliveries"];
        assert_eq!([&ways["original_http"]["enabled"], &ways["hls"]["enabled"], &ways["progressive"]["enabled"]], [true, false, false]);
        assert_eq!((&body["file_id"], &body["profile_id"], &body["start_position"], &body["quality_preference"]), (&json!("7"), &json!("p"), &json!(12.5), &json!("original")));
        assert!(body.get("audio_track_index").is_none() && body.get("learned_limit").is_none() && body.get("subtitle_track_index").is_none());
        assert_eq!(ways["original_http"]["transformations"][0]["name"], "client_dv7_to_dv81");
        assert_eq!(body["client_capabilities"]["max_resolution"], "2160p");
        let context = &body["client_playback_context"];
        assert!(list(&context["output"]["hdr_details"]["dolby_vision_profiles"]).contains(&json!(7)));
        for class in ["hls", "progressive"] {
            assert_eq!(ways[class]["supported_on_device"], false);
            assert_eq!(ways[class]["audio_decode_codecs"], json!([]));
        }
        assert_eq!(ways[ORIGINAL]["audio_decode_codecs"], body["client_capabilities"]["codecs_audio"]);
        assert_eq!(ways[ORIGINAL]["auth_header_refresh"], false);
    }
    #[test]
    fn features_are_named_only_where_the_server_has_them() {
        let body = start(&server(), &App::default(), "p", "a", &file(), None, 0.0);
        let named: Vec<_> = list(&body["client_features"]).iter().map(text).collect();
        assert!(named.contains(&"paused_timeout_v1") && !named.contains(&"buffering_quality_v1") && !named.contains(&"header_authenticated_media_v1"));
    }
    #[test]
    fn what_the_player_unpacks_is_claimed_in_stereo_only() {
        let takes = |sound| { let body = start(&server(), &App::default(), "p", "a", &file(), Some(sound), 0.0); list(&body["client_capabilities"]["codecs_audio"]).iter().map(|c| text(c).to_string()).collect::<Vec<_>>() };
        assert!(takes(0).contains(&"flac".into()));
        assert!(!takes(1).contains(&"flac".into()) && takes(1).contains(&"truehd".into()) && takes(1).contains(&"dts".into()));
    }
    #[test]
    fn a_failed_node_isnt_named_as_a_tried_plan() {
        let mut active = Active::new(plan(), "a".into(), "s".into(), &Value::Null);
        let (body, tried) = active.replan(&server(), &App::default(), "r", &file(), Some(1), 3.0, Some("media"));
        assert_eq!((&body["operation"], &body["failure"]["classification"], &body["attempted_plan_keys"], &body["attempt_count"]), (&json!("failure_recovery"), &json!("sourceRefused"), &json!([]), &json!(1)));
        assert_eq!(body["selected_tracks"]["audio"], json!({ "id": "file:7:audio:1", "index": 1 }));
        active.sequence = 4;
        active.follow(plan(), "s2".into(), tried);
        assert_eq!((active.sequence, active.step.as_str(), active.attempt.as_str()), (4, "s2", "a"));
        let (body, _) = active.replan(&server(), &App::default(), "r", &file(), None, 3.0, None);
        assert_eq!((&body["operation"], &body["attempted_plan_keys"], body.get("failure")), (&json!("track_change"), &json!(["k1"]), None));
    }
    #[test]
    fn what_the_answers_mean() {
        let said = |status, body: Value| read(status, &body.to_string(), None);
        assert_eq!(said(200, json!({ "outcome": "playable", "playback_plan": plan() })), Answer::Plan(plan()));
        let mut hls = plan(); hls["delivery"] = "server_hls".into();
        assert_eq!(said(200, json!({ "outcome": "playable", "playback_plan": hls })), Answer::Converted("s1".into()));
        assert_eq!(said(200, json!({ "outcome": "terminal", "terminal": { "message": "Busy.", "reason": "slots", "retryable": true } })), Answer::No { reason: "slots".into(), again: true });
        assert_eq!(read(503, "", Some(2.0)), Answer::Away(Some(2000)));
        assert_eq!(read(0, "", None), Answer::Away(None));
        assert_eq!(said(409, json!({ "type": "https://siloserver.org/docs/api/v2/problems/installation_changed" })), Answer::Moved);
        assert_eq!(said(409, json!({ "type": "https://siloserver.org/docs/api/v2/problems/stale_plan" })), Answer::Conflict);
        assert_eq!(said(404, json!({})), Answer::Gone);
        assert_eq!(said(410, json!({ "type": "https://siloserver.org/docs/api/v2/problems/playback_session_ended", "reason": "admin" })), Answer::Ended("An administrator stopped playback."));
        assert_eq!(said(410, json!({ "type": "https://siloserver.org/docs/api/v2/problems/playback_session_ended" })), Answer::Ended("The server ended this playback."));
        assert_eq!(said(403, json!({ "type": "https://siloserver.org/docs/api/v2/problems/forbidden" })), Answer::Fault("403 forbidden".into()));
    }
}
