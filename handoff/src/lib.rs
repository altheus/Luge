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

/// Number of container ordinals the player can address per track type.
pub const TRACK_LIMIT: u32 = 512;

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

/// One verified embedded SubRip track eligible as the primary of a pair.
/// The menu ID selects a Subtitle with a File ordinal. Its
/// decoder must also match this absolute stream index in the original.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmbeddedPrimary {
    pub id: String,
    pub stream_index: u32,
}

/// Appearance for the upper text layer. Its position is fixed to keep
/// the two dialogue bands apart. These names are stable across menu reorders.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecondaryStyle {
    pub size: SecondarySize,
    pub color: SecondaryColor,
    pub font: SecondaryFont,
    pub edge: SecondaryEdge,
    pub background: SecondaryBackground,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SecondarySize { Small, Medium, Large, ExtraLarge, Huge }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SecondaryColor { White, Yellow }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SecondaryFont { Inter, LgDisplay, Arimo }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SecondaryEdge { None, Outline, ThickOutline, DropShadow, OutlineShadow }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SecondaryBackground { Off, Translucent, Solid }

/// Only current order IDs cross this boundary. Stable track identity
/// and the right to retain a preference belong to the host.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecondarySettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<SecondaryStyle>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub offsets_ms: BTreeMap<String, i32>,
}

/// An in-play page. Only the host knows what an index does. A new revision
/// retires every pending press from the previous page, including a retry.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CaptionMenu {
    pub revision: u64,
    pub title: String,
    pub rows: Vec<CaptionRow>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CaptionRow {
    pub label: String,
    pub detail: String,
    pub enabled: bool,
}

/// Absolute file time. Never include a viewer's cues in debug output.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LiveCue {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: Secret,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum LiveUpdate {
    Begin,
    Append { cues: Vec<LiveCue> },
    Clear,
}

/// Local transport choices. The host owns the deadline across order changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SleepChoice { Off, Minutes(u16), EndOfEpisode }

impl SleepChoice {
    pub fn allowed(self, can_end_episode: bool) -> bool {
        match self {
            Self::Off => true,
            Self::Minutes(n) => matches!(n, 5 | 15 | 30 | 45 | 60 | 90 | 120),
            Self::EndOfEpisode => can_end_episode,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SleepMenu {
    pub revision: u64,
    pub choice: SleepChoice,
    pub can_end_episode: bool,
}

/// One film or episode, ready to play.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Order {
    /// Local timing grant, play and attempt. Never accepted or sent on the wire.
    #[serde(skip)]
    pub timing: Option<(u16, u32, u16)>,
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
    /// Allow this original file’s Profile 7 enhancement layer to be dropped locally.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub local_p81: bool,
    /// Decode this mix for this play only. Never change the saved receiver mode.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub local_audio: bool,
    /// Local surround encoding already failed. Do not retry it on this order.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stereo_only: bool,
    /// A named viewer choice or saved mix. Only an unselected default can
    /// move to a similar track to improve receiver compatibility.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub keep_audio: bool,
    /// Main soundtrack IDs in viewer preference and bitrate order for an
    /// automatic original. Empty preserves the older compatible-mix policy.
    /// This list never renumbers the streams in the physical file.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub auto_audio: Vec<String>,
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
    /// Linked text tracks eligible for the second slot. These can also
    /// be primary. No list means a single subtitle, as on older hosts.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub secondary_candidates: Vec<String>,
    /// Identity check for eligible file tracks. This list alone permits
    /// only the primary slot, including on orders from older hosts.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub embedded_primaries: Vec<EmbeddedPrimary>,
    /// Explicit subset of embedded_primaries eligible in the second slot.
    /// No in-file track can be selected as the second on older orders.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub embedded_secondaries: Vec<String>,
    /// Optional second text track for this play only. Its ID must occur in
    /// secondary_candidates or embedded_secondaries and differ from the primary.
    /// Primary Off clears both.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secondary_subtitle: Option<String>,
    /// This does not select a track. Apply a seed only to an authorized pair.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secondary_settings: Option<SecondarySettings>,
    /// Absent for older clients and when no in-play tools are available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption_tools: Option<CaptionMenu>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sleep: Option<SleepMenu>,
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
    /// An unavailable choice left subtitles off. Repeat the explanation
    /// over the first picture, even when loading was too brief to read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle_notice: Option<String>,
    /// What this copy, or this television, leaves out of the picture. The
    /// player says it once, with any loss of sound it finds itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture_notice: Option<String>,
    /// Try the selected FEL original when the TV has not answered yet.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub try_fel: bool,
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

/// Keep fractions as supplied. A decimal report does not identify a
/// particular film time base, even if it is close to a common one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SignalRate {
    Ratio(u32, u32),
    Decimal { units: u64, places: u8 },
    Variable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SignalDelivery { Direct, Remux, Transcode, Unknown }

/// Technical metadata only. Never include a media URL, title or viewer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceSignal {
    pub delivery: SignalDelivery,
    pub source: Option<SignalRate>,
    pub stream: Option<SignalRate>,
    pub width: u32,
    pub height: u32,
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signal: Option<SourceSignal>,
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

/// A requested text family. Missing or unavailable uses the player's usual face.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SubtitleFamily {
    SansSerif,
    Serif,
    Monospace,
}

/// Sizes in px of a 1920x1080 picture. Colours as they shall appear: dimmed already where the viewer
/// wants subtitles dimmer over HDR.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SubtitleLook {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub family: Option<SubtitleFamily>,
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
    SleepChanged { order_id: String, menu: SleepMenu, auto_next: bool },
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
    /// A delayed subtitle result must not supersede a manual selection.
    /// The player decides against its current order and local input before
    /// it queues a replacement. It answers even if the request is stale.
    PlaySaved { order_id: String, epoch: u64, order: Box<Order>, paused: bool },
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
        /// The complete pair, scoped to this order. Omission clears the second track.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        secondary_subtitle: Option<String>,
    },
    /// The answer to [`Want::Cast`], in billing order. Empty: the film has none. `logo` is the title's
    /// or its show's, for an order that had none.
    Cast {
        order_id: String,
        people: Vec<Person>,
        #[serde(default)]
        logo: Option<Link>,
    },
    /// The player advances epoch locally on manual track changes.
    CaptionTools { order_id: String, epoch: u64, menu: Option<CaptionMenu> },
    LiveText { order_id: String, epoch: u64, instance: u64, update: LiveUpdate },
    /// Stop and close the player.
    Stop,
}

/// From the player to the web app.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "is", rename_all = "snake_case")]
pub enum Event {
    SetSleep { order_id: String, revision: u64, choice: SleepChoice },
    CaptionTool { order_id: String, epoch: u64, revision: u64, row: u16, at_ms: u64 },
    /// Any older receipt, page or picture was invalidated at the player.
    CaptionDismissed { order_id: String, epoch: u64 },
    /// Sent before any events for the replacement order.
    SavedResponse { order_id: String, epoch: u64, replacement: String, accepted: bool },
    /// The first picture is on the screen.
    Started {
        order_id: String,
        at_ms: u64,
        #[serde(default)]
        took: Took,
    },
    /// On every change, and every 5 seconds while playing.
    Progress { order_id: String, at_ms: u64, state: State },
    /// The first stable mix of an integrated order. Observation alone is
    /// never a request to change a viewer's saved preference.
    AudioObserved { order_id: String, audio: String },
    /// A phone request could not be applied. Retire only that request.
    AudioRefused { order_id: String, audio: String },
    /// These tracks play now: the viewer changed one, [`Command::Tracks`] did, or the film started
    /// with another than the order's. Empty subtitle: off.
    Tracks {
        order_id: String,
        audio: Option<String>,
        subtitle: Option<String>,
        /// Session only. Never a replacement for the primary preference.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        secondary_subtitle: Option<String>,
    },
    /// The viewer moved the subtitles in the player: Spool keeps it, for the films after this one too.
    SubtitleTiming { order_id: String, ms: i32 },
    /// A confirmed edit of the currently selected pair. No selection implied.
    /// Positive milliseconds delay the upper cue. Zero clears the saved offset.
    SecondaryAdjustment {
        order_id: String,
        subtitle: String,
        secondary_subtitle: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        delay_ms: Option<i32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        style: Option<SecondaryStyle>,
    },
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
        /// A Feed seek interrupted before its first picture. Retry this target,
        /// including an explicit zero, but save only the confirmed at_ms.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        retry_at_ms: Option<u64>,
        /// A failed carrier may belong to a live switch that never reached
        /// its first picture. Retry identity only, never a track receipt.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        attempted_audio: Option<String>,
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
    /// A requested receiver route could not be established or was lost.
    Passthrough,
    /// The local Dolby Digital encoder could not deliver this soundtrack.
    Surround,
    /// The server or the network.
    Network,
    /// The file can't be read.
    Media,
    /// The TV refused it.
    Decoder,
    /// The file could not supply a verified random access point.
    Position,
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
    fn caption_commands_keep_exact_identity_and_do_not_log_text() {
        let instance = 9_007_199_254_740_995;
        let cue = LiveCue { start_ms: 100, end_ms: 500, text: Secret("never print me".into()) };
        let command = Command::LiveText {
            order_id: "one".into(), epoch: 5, instance, update: LiveUpdate::Append { cues: vec![cue] },
        };
        let wire = serde_json::to_value(&command).unwrap();
        assert_eq!(wire["instance"].as_u64(), Some(instance));
        assert_eq!(serde_json::from_value::<Command>(wire).unwrap(), command);
        assert!(!format!("{command:?}").contains("never print me"));
        let event = Event::CaptionTool { order_id: "one".into(), epoch: 5, revision: instance, row: 3, at_ms: 68750 };
        assert_eq!(serde_json::from_slice::<Event>(&serde_json::to_vec(&event).unwrap()).unwrap(), event);
    }

    #[test]
    fn secondary_preferences_are_optional_and_never_select_a_track() {
        let Command::Play { mut order } = serde_json::from_str(ORDER).unwrap() else { panic!() };
        assert!(order.secondary_settings.is_none());
        assert!(order.caption_tools.is_none());
        assert!(serde_json::to_value(&order).unwrap().get("caption_tools").is_none());
        assert!(serde_json::to_value(&order).unwrap().get("secondary_settings").is_none());
        let style = SecondaryStyle {
            size: SecondarySize::ExtraLarge, color: SecondaryColor::Yellow, font: SecondaryFont::Arimo,
            edge: SecondaryEdge::ThickOutline, background: SecondaryBackground::Off,
        };
        order.secondary_settings = Some(SecondarySettings {
            style: Some(style), offsets_ms: BTreeMap::from([("s3".into(), -1500)]),
        });
        let value = serde_json::to_value(&order).unwrap();
        assert_eq!(value["secondary_settings"]["style"]["edge"], "thick_outline");
        assert_eq!(value["secondary_settings"]["offsets_ms"]["s3"], -1500);
        assert!(value.get("secondary_subtitle").is_none());
        assert_eq!(serde_json::from_value::<Order>(value).unwrap(), *order);
        let reset = Event::SecondaryAdjustment {
            order_id: "order".into(), subtitle: "s1".into(), secondary_subtitle: "s3".into(),
            delay_ms: Some(0), style: None,
        };
        let report = serde_json::to_value(&reset).unwrap();
        assert_eq!(report["is"], "secondary_adjustment");
        assert_eq!(report["delay_ms"], 0);
        assert!(report.get("style").is_none());
        assert!(matches!(serde_json::from_value::<Event>(report).unwrap(),
            Event::SecondaryAdjustment { delay_ms: Some(0), style: None, .. }));
        assert!(serde_json::from_str::<SecondaryColor>(r#""silver""#).is_err());
    }

    #[test]
    fn secondary_subtitles_are_optional_on_both_sides() {
        let Command::Play { mut order } = serde_json::from_str(ORDER).unwrap() else { panic!() };
        let single = serde_json::to_value(&order).unwrap();
        assert!(single.get("secondary_candidates").is_none());
        assert!(single.get("embedded_primaries").is_none());
        assert!(single.get("secondary_subtitle").is_none());
        order.secondary_candidates = vec!["a".into(), "b".into()];
        order.selected_subtitle = Some("a".into());
        order.secondary_subtitle = Some("b".into());
        assert_eq!(serde_json::from_value::<Order>(serde_json::to_value(&order).unwrap()).unwrap(), *order);
        order.secondary_candidates = vec!["b".into()];
        order.embedded_primaries = vec![EmbeddedPrimary { id: "a".into(), stream_index: 5 }];
        let mixed = serde_json::to_value(&order).unwrap();
        assert_eq!(mixed["embedded_primaries"][0]["stream_index"], 5);
        assert!(mixed.get("embedded_secondaries").is_none());
        assert_eq!(serde_json::from_value::<Order>(mixed).unwrap(), *order);
        order.embedded_secondaries = vec!["a".into()];
        order.selected_subtitle = Some("b".into());
        order.secondary_subtitle = Some("a".into());
        let dual = serde_json::to_value(&order).unwrap();
        assert_eq!(dual["embedded_secondaries"][0], "a");
        assert_eq!(serde_json::from_value::<Order>(dual).unwrap(), *order);
        let older = r#"{"is":"tracks","order_id":"film","audio":null,"subtitle":"a"}"#;
        let old: Event = serde_json::from_str(older).unwrap();
        assert!(matches!(old, Event::Tracks { secondary_subtitle: None, .. }));
        assert!(serde_json::to_value(old).unwrap().get("secondary_subtitle").is_none());
        let change = Command::Tracks { order_id: "film".into(), audio: None,
            subtitle: Some("a".into()), secondary_subtitle: Some("b".into()) };
        let report = Event::Tracks { order_id: "film".into(), audio: None,
            subtitle: Some("a".into()), secondary_subtitle: Some("b".into()) };
        assert_eq!(serde_json::from_value::<Command>(serde_json::to_value(&change).unwrap()).unwrap(), change);
        assert_eq!(serde_json::from_value::<Event>(serde_json::to_value(&report).unwrap()).unwrap(), report);
    }

    #[test]
    fn sleep_requires_an_offer_and_preserves_choice_and_revision() {
        let Command::Play { order } = serde_json::from_str(ORDER).unwrap() else { panic!() };
        assert_eq!(order.sleep, None);
        for choice in [SleepChoice::Off, SleepChoice::Minutes(90), SleepChoice::EndOfEpisode] {
            let press = Event::SetSleep { order_id: order.id.clone(), revision: 3, choice };
            assert_eq!(serde_json::from_slice::<Event>(&serde_json::to_vec(&press).unwrap()).unwrap(), press);
            let menu = SleepMenu { revision: 4, choice, can_end_episode: true };
            let answer = Command::SleepChanged { order_id: order.id.clone(), menu, auto_next: false };
            assert_eq!(serde_json::from_slice::<Command>(&serde_json::to_vec(&answer).unwrap()).unwrap(), answer);
        }
    }

    #[test]
    fn a_side_without_the_later_fields_is_understood() {
        let Command::Play { mut order } = serde_json::from_str(include_str!("../examples/order.json")).unwrap() else { panic!() };
        assert_eq!(order.subtitle_notice, None);
        assert!(serde_json::to_value(&order).unwrap().get("subtitle_notice").is_none());
        order.subtitle_notice = Some("Unavailable".into());
        assert_eq!(serde_json::from_value::<Order>(serde_json::to_value(&order).unwrap()).unwrap(), *order);
        let tracks: Command = serde_json::from_str(r#"{"do":"tracks","order_id":"a"}"#).unwrap();
        assert_eq!(tracks, Command::Tracks { order_id: "a".into(), audio: None, subtitle: None, secondary_subtitle: None });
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
