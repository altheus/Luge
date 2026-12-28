//! SiloControl version 2 on the wire: what a Silo phone app sends a television and what that answers. Names, codes and shapes
//! are Silo's own (silo-android `cast/SiloCastMessage.kt`, silo-apple `Control/SiloControlProtocol.swift`). A phone's words
//! are only ever data here: sizes are bounded and none of them runs.
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{json, Value};

/// The phone sees only the Skip or Next button the player currently offers.
pub const CONTEXT: &str = "context_actions_v1";
// SiloCastMessage.kt and SiloControlProtocol.swift define these v2 wire
// identifiers. Keep the advertised sequence stable for existing controllers.
pub const FEATURES: [&str; 10] = [CONTEXT, "multi_controller", "close_reason", "resume_token", "replace_confirmation", "presence", "volume_mute_only", "no_playback_speed", "handoff_approved", "command_receipt_v1"];
const COMMANDS: [&str; 16] = ["context_action", "play", "pause", "play_pause", "seek", "stop", "select_audio_track", "select_subtitle_track", "set_playback_speed", "set_quality", "set_video_gravity", "set_subtitle_sync_ms", "set_subtitle_position", "set_volume", "set_muted", "play_next"];
/// Ids are UUIDs or Silo's own numbers; one of this size is neither.
const LONGEST_ID: usize = 256;

#[derive(Deserialize, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Role { Phone, Tv }
#[derive(Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Hello { pub role: Role, pub device_name: String, pub device_id: String, pub server_id: Option<String>, pub server_identity: Option<String>, pub supported_versions: Vec<i64>, pub features: Option<Vec<String>>, pub passive: Option<bool> }
#[derive(Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Offer {
    pub request_id: String, pub server_id: String, #[serde(rename = "serverURL")] pub _server_url: String, pub profile_id: String, pub profile_name: Option<String>, pub server_identity: Option<String>,
    /// The phone's account. Older phones and iPhones don't say.
    pub user_id: Option<String>,
    pub resume_token: Option<String>, pub replace_confirmed: Option<bool>, pub replacing_content_id: Option<String>,
}
#[derive(Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
struct Named { request_id: String }
#[derive(Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Launch { pub server_id: String, pub playback: Playback }
#[derive(Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Playback {
    pub content_id: String,
    pub library_id: Option<i32>,
    file_id: Option<i64>,
    pins_version: Option<bool>,
    audio_track_index: Option<i64>,
    subtitle_track_index: Option<i64>,
    start_from_beginning: bool,
    resume_position: Option<f64>,
}
#[derive(Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Command { pub name: String, seconds: Option<f64>, track_id: Option<i64>, speed: Option<f64>, volume: Option<f64>, value: Option<String>, enabled: Option<bool>, milliseconds: Option<i64>, pub command_id: Option<String>, session_id: Option<String> }
#[derive(Deserialize, Debug)]
struct Presence { passive: bool }

#[derive(Debug)]
pub enum Said {
    Hello(Hello), Offer(Offer), Cancel(String), Approved(String), Launch(Launch), Control(Command), Presence(bool),
    /// A kind from a newer phone, or one only a television sends: the connection stays.
    Other,
    /// No kind, or one that isn't as agreed: the connection closes.
    Nonsense,
}

pub fn read(mut message: Value) -> Said {
    fn part<T: DeserializeOwned>(m: &mut Value, key: &str) -> Option<T> { serde_json::from_value(m.get_mut(key)?.take()).ok() }
    let fits = |id: &str| id.len() <= LONGEST_ID;
    let m = &mut message;
    let said = match m["type"].as_str().map(String::from).as_deref() {
        None => None,
        Some("hello") => part(m, "hello").filter(|h: &Hello| fits(&h.device_id) && !h.device_id.trim().is_empty() && !h.device_id.chars().any(char::is_control)).map(Said::Hello),
        Some("handoff_offer") => part(m, "handoffOffer").filter(|o: &Offer| fits(&o.request_id) && fits(&o.profile_id)).map(Said::Offer),
        Some("handoff_cancel") => part(m, "handoffCancel").map(|n: Named| Said::Cancel(n.request_id)),
        Some("handoff_approved") => part(m, "handoffApproved").map(|n: Named| Said::Approved(n.request_id)),
        Some("launch") => part(m, "launch").filter(|l: &Launch| fits(&l.playback.content_id)).map(Said::Launch),
        Some("control") => part(m, "control").map(Said::Control),
        Some("presence") => part(m, "presence").map(|p: Presence| Said::Presence(p.passive)),
        Some(_) => Some(Said::Other),
    };
    said.unwrap_or(Said::Nonsense)
}

impl Command {
    pub fn known(&self) -> bool { COMMANDS.contains(&self.name.as_str()) }
    /// As Luge's code takes it (`NativePlay.command`), with the play it was meant for.
    pub fn plain(&self) -> Value {
        json!({"name": self.name, "seconds": self.seconds, "trackId": self.track_id, "speed": self.speed, "volume": self.volume, "value": self.value, "enabled": self.enabled, "milliseconds": self.milliseconds, "sessionId": self.session_id})
    }
}
impl Playback {
    /// Omitted means resume. Android sends zero to avoid another cut's saved place.
    pub fn from(&self) -> Option<f64> { if self.start_from_beginning { Some(0.0) } else { self.resume_position.filter(|p| *p >= 0.0) } }
    /// Luge's `PlaybackChoices`. A phone sends this kind of television the server's own track numbers; a subtitle below zero is none.
    pub fn choices(&self) -> Value {
        let mut c = json!({});
        if let Some(file) = self.file_id { c["fileId"] = file.into() }
        if self.pins_version == Some(true) { c["pinsVersion"] = true.into() }
        if let Some(audio) = self.audio_track_index.filter(|n| *n >= 0) { c["audioIndex"] = audio.into() }
        match self.subtitle_track_index { Some(n) if n < 0 => c["subtitleOff"] = true.into(), Some(n) => c["subtitleIndex"] = n.into(), None => {} }
        c
    }
}

pub fn error(code: &str, message: &str) -> Value { json!({"type": "error", "v": 2, "error": {"code": code, "message": message}}) }
pub fn cancel(request: &str, reason: &str, message: &str) -> Value { json!({"type": "handoff_cancel", "v": 2, "handoffCancel": {"requestId": request, "reason": reason, "message": message}}) }
pub fn receipt(id: &str, refused: Option<&str>) -> Value {
    let mut r = json!({"commandId": id, "accepted": refused.is_none()});
    if let Some(code) = refused { r["code"] = code.into() }
    json!({"type": "command_receipt", "v": 2, "commandReceipt": r})
}
pub fn ready(offer: &Offer, profile: &str, until: &str, reused: bool, token: Option<&str>) -> Value {
    let mut r = json!({"requestId": offer.request_id, "serverId": offer.server_id, "profileId": profile, "sessionExpiresAt": until, "reused": reused});
    if let Some(token) = token { r["resumeToken"] = token.into() }
    json!({"type": "handoff_ready", "v": 2, "handoffReady": r})
}

/// What Luge's player says of itself (`RemoteSnapshot`).
#[derive(Deserialize, Clone, Default, Debug)]
#[serde(rename_all = "camelCase", default)]
pub struct Film {
    pub content_id: String, session_id: Option<String>, pub title: String, pub subtitle: Option<String>, current_time: f64, duration: f64, is_playing: bool, is_loading: bool, is_buffering: bool, error: Option<String>,
    audio_tracks: Vec<Track>, selected_audio_track_id: Option<i64>, subtitle_tracks: Vec<Track>, selected_subtitle_track_id: Option<i64>, quality_options: Vec<Quality>, active_quality_id: String, is_quality_switching: bool,
    poster_url: Option<String>, overview: Option<String>, context_actions: Vec<Value>,
    playback_speed: f64, is_muted: bool, has_next_episode: bool, next_episode_title: Option<String>,
}
#[derive(Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
struct Track { track_id: i64, title: String, detail: Option<String> }
#[derive(Deserialize, Clone, Debug)]
struct Quality { id: String, label: String, detail: Option<String> }

impl Film {
    pub fn idle() -> Film { Film { title: "Ready".into(), ..Film::default() } }
    /// A phone's title before its player says anything.
    pub fn loading(content: &str) -> Film { Film { content_id: content.into(), title: "Loading".into(), is_loading: true, ..Film::default() } }
    /// Every key an Android phone insists on is there, or it leaves.
    pub fn state(&self) -> Value {
        let text = |t: &Option<String>| t.clone().filter(|t| !t.is_empty());
        let tracks = |kind: &str, all: &[Track]| all.iter().map(|t| json!({"kind": kind, "trackId": t.track_id, "title": t.title, "detail": text(&t.detail)})).collect::<Vec<_>>();
        json!({"type": "state", "v": 2, "state": {
            "contentId": text(&Some(self.content_id.clone())), "sessionId": text(&self.session_id), "title": self.title, "subtitle": text(&self.subtitle),
            "isPlaying": self.is_playing, "isLoading": self.is_loading, "isBuffering": self.is_buffering, "currentTime": self.current_time.max(0.0), "duration": self.duration.max(0.0),
            "posterUrl": text(&self.poster_url), "overview": text(&self.overview),
            "contextActions": self.context_actions,
            "audioTracks": tracks("audio", &self.audio_tracks), "subtitleTracks": tracks("subtitle", &self.subtitle_tracks), "selectedAudioTrackId": self.selected_audio_track_id, "selectedSubtitleTrackId": self.selected_subtitle_track_id,
            "qualityOptions": self.quality_options.iter().map(|q| json!({"id": q.id, "label": q.label, "detail": text(&q.detail)})).collect::<Vec<_>>(),
            "activeQualityId": if self.active_quality_id.is_empty() { "auto" } else { &self.active_quality_id }, "isQualitySwitching": self.is_quality_switching, "playbackSpeed": if self.playback_speed > 0.0 { self.playback_speed } else { 1.0 },
            "videoGravity": "fit", "hdrEnabled": false, "supportsVideoGravity": false, "supportsHDRToggle": false, "supportsSubtitleDelay": false, "supportsSubtitlePosition": false,
            "volume": if self.is_muted { 0.0 } else { 1.0 }, "isMuted": self.is_muted, "hasNextEpisode": self.has_next_episode, "nextEpisodeTitle": text(&self.next_episode_title), "error": text(&self.error)
        }})
    }
}

/// A name a phone gives itself, for the screen: no line breaks or other control characters, and no longer than fits.
pub fn name(of: &str, most: usize) -> String { of.chars().filter(|c| !c.is_control()).take(most * 4).collect::<String>().trim().chars().take(most).collect() }

// Servers. A phone names one by its address in base64url.
const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
fn plain(url: &str) -> &str { url.trim().trim_end_matches('/') }
pub fn server_id(url: &str) -> String {
    plain(url).as_bytes().chunks(3).flat_map(|c| {
        let all = (0..3).fold(0u32, |all, n| all << 8 | *c.get(n).unwrap_or(&0) as u32);
        (0..=c.len()).map(move |n| B64[(all >> (18 - 6 * n) & 63) as usize] as char)
    }).collect()
}
fn address(id: &str) -> Option<String> {
    let (mut out, mut all, mut bits) = (vec![], 0u32, 0);
    for c in id.trim_end_matches('=').bytes() {
        all = all << 6 | B64.iter().position(|b| *b == match c { b'+' => b'-', b'/' => b'_', c => c })? as u32;
        bits += 6;
        if bits >= 8 { bits -= 8; out.push((all >> bits) as u8); all &= (1 << bits) - 1 }
    }
    String::from_utf8(out).ok()
}
/// Scheme, host, port unless it is the usual one, and path; all in small letters.
fn comparable(url: &str) -> Option<String> {
    let url = plain(url).to_lowercase();
    let (scheme, rest) = url.split_once("://").filter(|(s, _)| matches!(*s, "http" | "https"))?;
    let rest = rest.split(['?', '#']).next()?;
    let (host, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let host = host.rsplit('@').next()?;
    let host = host.strip_suffix(if scheme == "https" { ":443" } else { ":80" }).unwrap_or(host);
    (!host.is_empty()).then(|| format!("{scheme}://{host}{}", path.trim_end_matches('/')))
}
/// Whether a phone means this television's server: by its address, or by what the server calls itself at every address.
pub fn same_server(id: &str, identity: &str, origin: &str, own_identity: &str) -> bool {
    let by_address = !id.is_empty() && !origin.is_empty() && (id == server_id(origin) || address(id).and_then(|a| comparable(&a)).is_some_and(|a| Some(a) == comparable(origin)));
    by_address || !identity.trim().is_empty() && identity.trim() == own_identity.trim()
}

// Times, as the server writes them.
pub fn time(seconds: i64) -> String {
    let Ok(t) = time::OffsetDateTime::from_unix_timestamp(seconds) else { return String::new() };
    format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z", t.year(), t.month() as u8, t.day(), t.hour(), t.minute(), t.second())
}
pub fn seconds(input: &str) -> Option<i64> {
    use time::{OffsetDateTime, format_description::well_known::Rfc3339};
    OffsetDateTime::parse(input, &Rfc3339).ok().map(|t| t.unix_timestamp())
}
