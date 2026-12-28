//! What the Spool web app and the native player say to each other.
//!
//! The web app owns Silo: login, session, progress, replans, next episode. The player owns the
//! picture. Neither side's own types cross: the web app turns a Silo plan into an [`Order`], and
//! the player reports [`Event`]s. See `SPOOL.md`.
//!
//! Times are whole milliseconds in the film's own time.
//! Nothing here prints an address, a header or the nonce.

pub mod server;

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;

pub const VERSION: u32 = 1;
pub const PORT: u16 = 47653;

/// A value that must never reach a log: an address, a header, the nonce.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Secret(pub String);

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.0.is_empty() { "<empty>" } else { "<hidden>" })
    }
}

/// `{"spool":{"v":1,"nonce":"…"}}`, the player app's launch parameters.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Launch {
    pub spool: LaunchInner,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaunchInner {
    pub v: u32,
    pub nonce: Secret,
}

/// Something to fetch, with the headers it needs.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Link {
    pub url: Secret,
    #[serde(default)]
    pub headers: BTreeMap<String, Secret>,
    /// Only Luge knows which film address came from a delivery node. Never infer it from headers.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub monitor_node: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Delivery {
    /// The original file, read with range requests.
    File,
    /// HLS from the server.
    Hls,
}

/// One film or episode, ready to play.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Order {
    /// The web app's own name for this play. Every event carries it back.
    pub id: String,
    pub media: Link,
    pub delivery: Delivery,
    #[serde(default)]
    pub container: String,
    /// The whole file's rate, 0 when unknown.
    #[serde(default)]
    pub bitrate_kbps: u32,
    #[serde(default)]
    pub duration_ms: Option<u64>,
    #[serde(default)]
    pub start_ms: u64,
    pub video: Video,
    pub audio: Vec<Audio>,
    /// [`Audio::id`]. None: the file's default.
    #[serde(default)]
    pub selected_audio: Option<String>,
    #[serde(default)]
    pub subtitles: Vec<Subtitle>,
    /// [`Subtitle::id`]. None: off.
    #[serde(default)]
    pub selected_subtitle: Option<String>,
    #[serde(default)]
    pub chapters: Vec<Chapter>,
    #[serde(default)]
    pub markers: Vec<Marker>,
    pub title: Title,
    /// What Previous and Next lead to. None: no such episode.
    #[serde(default)]
    pub previous: Option<Neighbour>,
    #[serde(default)]
    pub next: Option<Neighbour>,
    /// The viewer's Up Next settings. None: the player's own.
    #[serde(default)]
    pub up_next: Option<UpNext>,
    /// The viewer's settings in Spool. None: the player's own.
    #[serde(default)]
    pub settings: Option<Settings>,
    #[serde(default)]
    pub words: Words,
    /// What to say while the film loads, one after the other. The first is on the web app's screen
    /// already. Empty: the player's own words.
    #[serde(default)]
    pub loading: Vec<String>,
}

/// How long a start took in the player, in ms since the order came. 0: not known.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Took {
    /// The television had said what sound it takes, and the film was asked for.
    pub asked_ms: u32,
    /// The film's file was open and the television's decoder ready.
    pub open_ms: u32,
    /// Enough was loaded to play.
    pub filled_ms: u32,
    pub picture_ms: u32,
}

/// What the web app says about the file, ready to show. Empty: nothing to say.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Words {
    /// `4K · Dolby Vision`, for the line at the right of the title. The player adds ` · ` and the
    /// [`Audio::words`] of the track that plays.
    pub picture: String,
    /// Two rows of Stats: `Direct play, file untouched · main server`, and `MKV · 61.2 GB · 73.4 Mbps average`.
    pub route: String,
    pub file: String,
}

/// The viewer's settings that the player follows. Spool is the only place that keeps them: the player
/// saves none, and says what the viewer changed in it ([`Event::SubtitleTiming`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    /// False: a Dolby Vision film plays as the HDR10 or SDR picture it also holds.
    #[serde(default = "yes")]
    pub dolby_vision: bool,
    /// One press of Left and Right, or of the skip buttons. 0: the player's own.
    #[serde(default)]
    pub skip_back_ms: u32,
    #[serde(default)]
    pub skip_forward_ms: u32,
    /// Subtitles this much later, or earlier below 0.
    #[serde(default)]
    pub subtitle_timing_ms: i32,
    /// How text subtitles look. None: the player's own way.
    #[serde(default)]
    pub subtitle_look: Option<SubtitleLook>,
    /// The subtitle to show for a moment after a short skip back while subtitles are off, by its `id`.
    /// None: nothing. The player doesn't tell of it as a change of track.
    #[serde(default)]
    pub skip_back_subtitle: Option<String>,
    /// Nothing moves or fades that doesn't have to.
    #[serde(default)]
    pub reduce_motion: bool,
}

fn yes() -> bool {
    true
}

impl Default for Settings {
    fn default() -> Settings {
        Settings { dolby_vision: true, skip_back_ms: 0, skip_forward_ms: 0, subtitle_timing_ms: 0, subtitle_look: None, skip_back_subtitle: None, reduce_motion: false }
    }
}

/// Sizes in px of a 1920x1080 picture. Colours as they shall appear: dimmed already where the viewer
/// wants subtitles dimmer over HDR.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SubtitleLook {
    pub size_px: u16,
    /// Under the last line.
    pub gap_px: u16,
    /// At the top of the picture instead, `gap_px` unused.
    #[serde(default)]
    pub top: bool,
    pub text: Paint,
    #[serde(default)]
    pub outline: Option<Paint>,
    #[serde(default)]
    pub shadow: bool,
    /// The box behind the lines.
    #[serde(default)]
    pub boxed: Option<Paint>,
}

/// `alpha`: 255 is solid.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Paint {
    pub rgb: [u8; 3],
    #[serde(default = "solid")]
    pub alpha: u8,
}

fn solid() -> u8 {
    255
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpNext {
    /// Go on to the next episode without being asked. False: only offer it.
    pub auto: bool,
    /// When the offer opens and counts down to the end. 0: at the end.
    #[serde(default)]
    pub before_end_ms: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Video {
    /// FFmpeg's names: `hevc`, `h264`, `av1`, `vp9`.
    pub codec: String,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    /// 0 when unknown.
    #[serde(default)]
    pub fps: f64,
    /// PQ, HLG or Dolby Vision.
    #[serde(default)]
    pub hdr: bool,
    #[serde(default)]
    pub dolby_vision: Option<DolbyVision>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DolbyVision {
    pub profile: u8,
    #[serde(default)]
    pub level: u8,
    /// 0 none, 1 HDR10, 2 SDR, 4 HLG, 6 Blu-ray HDR10.
    #[serde(default)]
    pub bl_compat_id: u8,
    /// An enhancement layer is in the file. Whether it is FEL is read from the film itself.
    #[serde(default)]
    pub enhancement_layer: bool,
    /// Which kind, as the server says, for words on the screen only. None: it doesn't.
    #[serde(default)]
    pub layer: Option<Layer>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Layer {
    /// Full.
    Fel,
    /// Minimal.
    Mel,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Audio {
    pub id: String,
    /// Which audio track of the file, counted from 0 over audio tracks only.
    pub ordinal: u32,
    /// FFmpeg's names: `truehd`, `eac3`, `ac3`, `dts`, `aac`, `flac`…
    pub codec: String,
    /// FFmpeg's profile, for example `DTS-HD MA`.
    #[serde(default)]
    pub profile: String,
    #[serde(default)]
    pub channels: u32,
    #[serde(default)]
    pub sample_rate: u32,
    #[serde(default)]
    pub bitrate_kbps: u32,
    #[serde(default)]
    pub atmos: bool,
    /// BCP 47 or ISO 639, empty when unknown.
    #[serde(default)]
    pub language: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub default: bool,
    /// `Dolby Atmos`, `DTS 5.1`: see [`Words::picture`].
    #[serde(default)]
    pub words: String,
    /// Its whole row in the list of tracks: `English · AC3 · 5.1 · Default`. Empty: the web app says nothing.
    #[serde(default)]
    pub row: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Subtitle {
    pub id: String,
    pub source: SubtitleSource,
    /// FFmpeg's names: `subrip`, `ass`, `hdmv_pgs_subtitle`, `webvtt`…
    #[serde(default)]
    pub codec: String,
    #[serde(default)]
    pub language: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub forced: bool,
    #[serde(default)]
    pub default: bool,
    #[serde(default)]
    pub hearing_impaired: bool,
    /// Its row in the list of tracks: `English`, under it the track's own title where that says more,
    /// and `PGS · SDH · Forced` beside it. Empty: the web app says nothing.
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub second: String,
    #[serde(default)]
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "in", rename_all = "snake_case")]
pub enum SubtitleSource {
    /// In the film's file: which subtitle track, counted from 0 over subtitle tracks only.
    File { ordinal: u32 },
    /// A file of its own.
    Link { link: Link },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chapter {
    pub start_ms: u64,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub image: Option<Link>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MarkerKind {
    Intro,
    Recap,
    Credits,
    /// A kind a later web app knows and this player does not. No button is shown for it.
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Marker {
    pub kind: MarkerKind,
    pub start_ms: u64,
    pub end_ms: u64,
    /// Skip it without asking. A part the viewer never wants skipped has no marker.
    #[serde(default)]
    pub auto_skip: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Title {
    /// The film's or the show's name.
    pub main: String,
    /// `S2 E4 · The Name`, or the year.
    #[serde(default)]
    pub sub: String,
    #[serde(default)]
    pub overview: String,
    #[serde(default)]
    pub poster: Option<Link>,
    /// An episode's own name, and `S2:E4` or its air date, for a player that draws them apart.
    /// `main` is the show's name then. Both empty: a film, or a web app that only fills `sub`.
    #[serde(default)]
    pub episode: String,
    #[serde(default)]
    pub code: String,
    /// The film's or the show's name as a picture.
    #[serde(default)]
    pub logo: Option<Link>,
    /// The wide picture behind the film while it loads: the one the web app shows at that moment.
    #[serde(default)]
    pub backdrop: Option<Link>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Neighbour {
    pub title: Title,
}

/// One of the cast. `role`: who they play, empty when unknown.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Person {
    pub name: String,
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub photo: Option<Link>,
}

/// From the web app to the player.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Command {
    /// The viewer chose this title and the web app is asking the server for it. Shown at once, instead of
    /// whatever plays now. [`Command::Play`] with the same id follows, or [`Command::Stop`].
    Opening {
        order_id: String,
        title: Title,
        /// [`Order::loading`].
        #[serde(default)]
        loading: Vec<String>,
        /// The backdrop's ThumbHash (base64), to show until the picture is there.
        #[serde(default)]
        wash: Option<String>,
        /// [`Settings::reduce_motion`], which only comes with the order.
        #[serde(default)]
        reduce_motion: bool,
    },
    /// Play this, instead of whatever plays now.
    Play { order: Box<Order> },
    /// The same film at a new address after expiry or node loss. Playback goes on where it is.
    /// `subtitles` has fresh links for those with a file of their own, by [`Subtitle::id`].
    Renew {
        order_id: String,
        media: Link,
        #[serde(default)]
        subtitles: BTreeMap<String, Link>,
    },
    /// The answer to [`Event::Wanted`] when it can't be done. The player says so on screen.
    Refused { order_id: String, message: String },
    Pause,
    Resume,
    Seek { to_ms: u64 },
    /// Play these tracks. No audio: the sound stays as it is. No subtitle: off. The answer is
    /// [`Event::Tracks`] with what plays then.
    Tracks {
        order_id: String,
        /// [`Audio::id`].
        #[serde(default)]
        audio: Option<String>,
        /// [`Subtitle::id`].
        #[serde(default)]
        subtitle: Option<String>,
    },
    /// The answer to [`Want::Cast`], in billing order. Empty: the film has none. `logo` is the title's
    /// or its show's, for an order that had none.
    Cast {
        order_id: String,
        people: Vec<Person>,
        #[serde(default)]
        logo: Option<Link>,
    },
    /// Stop and close the player.
    Stop,
}

/// From the player to the web app.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "is", rename_all = "snake_case")]
pub enum Event {
    /// The first picture is on the screen.
    Started {
        order_id: String,
        at_ms: u64,
        #[serde(default)]
        took: Took,
    },
    /// On every change, and every 5 seconds while playing.
    Progress { order_id: String, at_ms: u64, state: State },
    /// These tracks play now: the viewer changed one, [`Command::Tracks`] did, or the film started
    /// with another than the order's. Empty subtitle: off.
    Tracks { order_id: String, audio: Option<String>, subtitle: Option<String> },
    /// The viewer moved the subtitles in the player: Spool keeps it, for the films after this one too.
    SubtitleTiming { order_id: String, ms: i32 },
    /// The viewer asked for something only the web app can do.
    Wanted {
        order_id: String,
        at_ms: u64,
        what: Want,
        /// Only for NewLink. Absent means ordinary expiry, including older players.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<LinkReason>,
        /// The player's own countdown asked, or the film's end, and not the viewer. Always sent.
        #[serde(default)]
        auto: bool,
    },
    /// The film stopped and the player isn't closing yet: an order can still follow.
    Ended { order_id: String, at_ms: u64 },
    Failed {
        order_id: String,
        at_ms: u64,
        why: Failure,
        message: String,
        /// The replacement cannot safely reuse held bytes. A transport outage leaves this false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        renewal_rejected: bool,
    },
    /// The last event. The player closes after it.
    Closing { order_id: Option<String>, at_ms: u64, exit_app: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Playing,
    Paused,
    Buffering,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinkReason {
    /// A monitored node may be down. Luge checks the active route before asking the server.
    NodeLost,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Want {
    /// The server refused the film's or a subtitle's address (401, 403, 404, 410). Answer with [`Command::Renew`].
    NewLink,
    Previous,
    Next,
    /// Play this film in the web app's own player, from here, and keep to that one. The answer is [`Command::Stop`].
    WebPlayer,
    /// The film's cast and logo, for Info and the pause screen. The answer is [`Command::Cast`], or nothing
    /// when it can't be read: the player asks again the next time one of them opens. Never while a film starts.
    Cast,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Failure {
    /// The server or the network.
    Network,
    /// The file can't be read.
    Media,
    /// The TV refused it.
    Decoder,
    /// Any other fault in the player.
    Player,
}

/// One entry of `GET /v1/events`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Numbered {
    /// Counts from 1.
    pub seq: u64,
    pub event: Event,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Events {
    pub events: Vec<Numbered>,
}

/// The player's end of the conversation. The loopback server implements it; tests use their own.
/// Neither call waits.
pub trait Peer: Send {
    fn next_command(&mut self) -> Option<Command>;
    fn emit(&mut self, event: Event);
}

#[cfg(test)]
mod tests {
    use super::*;

    const ORDER: &str = include_str!("../examples/order.json");

    #[test]
    fn the_example_order_reads_and_survives_a_round_trip() {
        let command: Command = serde_json::from_str(ORDER).unwrap();
        let again: Command = serde_json::from_str(&serde_json::to_string(&command).unwrap()).unwrap();
        assert_eq!(command, again);
    }

    #[test]
    fn debug_shows_no_address_header_or_nonce() {
        let command: Command = serde_json::from_str(ORDER).unwrap();
        let shown = format!("{command:?}");
        assert!(!shown.contains("http") && !shown.contains("example-token"), "{shown}");
        let launch: Launch = serde_json::from_str(r#"{"spool":{"v":1,"nonce":"abc123"}}"#).unwrap();
        assert!(!format!("{launch:?}").contains("abc123"));
    }

    #[test]
    fn a_later_side_can_add_fields_and_marker_kinds() {
        let marker: Marker = serde_json::from_str(r#"{"kind":"preview","start_ms":1,"end_ms":2,"new":3}"#).unwrap();
        assert_eq!(marker.kind, MarkerKind::Unknown);
    }

    #[test]
    fn a_side_without_the_later_fields_is_understood() {
        let tracks: Command = serde_json::from_str(r#"{"do":"tracks","order_id":"a"}"#).unwrap();
        assert_eq!(tracks, Command::Tracks { order_id: "a".into(), audio: None, subtitle: None });
        let opening: Command = serde_json::from_str(r#"{"do":"opening","order_id":"a","title":{"main":"b"}}"#).unwrap();
        assert_eq!(opening, Command::Opening { order_id: "a".into(), title: Title { main: "b".into(), ..Default::default() }, loading: Vec::new(), wash: None, reduce_motion: false });
        let up_next: UpNext = serde_json::from_str(r#"{"auto":false}"#).unwrap();
        assert_eq!(up_next, UpNext { auto: false, before_end_ms: 0 });
        let settings: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(settings, Settings::default());
        let title: Title = serde_json::from_str(r#"{"main":"a"}"#).unwrap();
        assert_eq!(title, Title { main: "a".into(), ..Default::default() });
        let paint: Paint = serde_json::from_str(r#"{"rgb":[1,2,3]}"#).unwrap();
        assert_eq!(paint.alpha, 255);
        let wanted: Event = serde_json::from_str(r#"{"is":"wanted","order_id":"a","at_ms":1,"what":"next"}"#).unwrap();
        // Luge guesses when the field is missing, so it is there also when it says no.
        assert!(serde_json::to_string(&wanted).unwrap().contains(r#""auto":false"#));
    }
}
