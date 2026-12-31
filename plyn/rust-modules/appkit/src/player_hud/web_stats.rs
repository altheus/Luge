//! **Stats for nerds as Spool's web player shows it**: the rows of its panel (`NerdStats.tsx`, `nerdStats.ts`) in
//! its words, for what this player knows, and how the panel is drawn. Pure: the app samples [`Facts`], and nothing
//! here reads the player. A row without a value is left out.
//!
//! The words are English, as Spool's are.

use std::borrow::Cow;

use plx_machine::machine::Measure;
use plx_media::spool::{About, Layer};
use plx_ui::theme::{self, spool};
use plx_ui::{Painter, Rect};

use super::web_look::{at, text};

const LEFT: f32 = 96.0;
const TOP: f32 = 52.0;
const PAD: (f32, f32) = (26.0, 18.0);
const RADIUS: f32 = 20.0;
const LINE: f32 = 30.0;
const GROUP_GAP: f32 = 12.0;
const NAME_W: f32 = 132.0;

/// How the sound leaves the television's pipeline.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sound {
    /// Nothing was handed over yet.
    #[default]
    None,
    /// The file's own sound, for the television to play or pass on.
    AsItIs,
    /// The file's own sound, for the receiver.
    ToTheAmp,
    /// The DTS every receiver reads, out of a DTS-HD or DTS:X track.
    CoreToTheAmp,
    /// Decoded in the player.
    Decoded,
}

/// What becomes of a Dolby Vision film.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Vision {
    /// As the file has it, or no Dolby Vision at all.
    #[default]
    Whole,
    /// Profile 7 with both its layers.
    BothLayers,
    /// Profile 7 as 8.1.
    WithoutEnhancement,
    /// The picture it also holds.
    BaseOnly,
}

/// One look at the player.
#[derive(Clone, Debug, Default)]
pub struct Facts<'a> {
    pub about: Option<&'a About>,
    /// the player's id of the track that plays
    pub sound_track: i64,
    /// the subtitle that shows, in words; empty for none
    pub subtitles: String,
    pub vision: Vision,
    pub sound: Sound,
    pub buffer_ms: Option<i64>,
    /// `None` until there is enough to go on
    pub arriving_kbps: Option<i64>,
    pub stalls: (u32, u32),
}

pub type Row = (&'static str, String);

fn joined<S: AsRef<str>>(parts: impl IntoIterator<Item = S>) -> String {
    let mut out = String::new();
    for part in parts {
        if !part.as_ref().is_empty() {
            if !out.is_empty() {
                out.push_str(" · ");
            }
            out.push_str(part.as_ref());
        }
    }
    out
}

fn named(names: &[(&str, &'static str)], code: &str) -> String {
    let key = code.trim().to_lowercase();
    if matches!(key.as_str(), "" | "unknown" | "unspecified") {
        return String::new();
    }
    names.iter().find(|(c, _)| *c == key).map_or_else(|| code.trim().to_owned(), |(_, name)| (*name).to_owned())
}

const VIDEO_CODECS: [(&str, &str); 9] = [
    ("hevc", "HEVC"), ("h265", "HEVC"), ("h264", "H.264"), ("avc", "H.264"), ("av1", "AV1"), ("vp9", "VP9"), ("vc1", "VC-1"),
    ("mpeg2video", "MPEG-2"), ("mpeg4", "MPEG-4"),
];
const AUDIO_CODECS: [(&str, &str); 10] = [
    ("truehd", "Dolby TrueHD"), ("eac3", "Dolby Digital Plus"), ("ac3", "Dolby Digital"), ("dts", "DTS"), ("aac", "AAC"),
    ("flac", "FLAC"), ("opus", "Opus"), ("mp3", "MP3"), ("vorbis", "Vorbis"), ("alac", "ALAC"),
];
const RATES: [(f64, &str); 8] = [
    (24000.0 / 1001.0, "23.976"), (24.0, "24"), (25.0, "25"), (30000.0 / 1001.0, "29.97"), (30.0, "30"), (50.0, "50"),
    (60000.0 / 1001.0, "59.94"), (60.0, "60"),
];

fn frame_rate(fps: f64) -> String {
    if !fps.is_finite() || fps <= 0.0 || fps > 1000.0 {
        return String::new();
    }
    if let Some((_, label)) = RATES.iter().find(|(rate, _)| (fps - rate).abs() < 0.01) {
        return format!("{label} fps");
    }
    let digits = format!("{fps:.3}");
    format!("{} fps", digits.trim_end_matches('0').trim_end_matches('.'))
}

/// `82.4 Mbps`, `640 kbps`.
fn bitrate(kbps: i64) -> String {
    match kbps {
        ..=0 => String::new(),
        1..=999 => format!("{kbps} kbps"),
        _ => format!("{:.1} Mbps", kbps as f64 / 1000.0),
    }
}

fn thousands(n: u32) -> String {
    if n < 1000 { n.to_string() } else { format!("{},{:03}", thousands(n / 1000), n % 1000) }
}

/// What a Dolby Vision base layer is by itself, by its compatibility id.
pub(super) fn base_layer(id: u8) -> &'static str {
    match id {
        1 | 6 => "HDR10",
        2 => "SDR",
        4 => "HLG",
        _ => "",
    }
}

/// `PGS · SDH · Forced`: what follows a subtitle's name.
pub fn subtitle_detail(codec: &str, sdh: bool, forced: bool) -> String {
    let key = codec.trim().to_lowercase();
    let format = match key.as_str() {
        "subrip" | "srt" => "SRT".to_owned(),
        "dvd_subtitle" | "dvdsub" | "dvd_sub" | "vobsub" => "VobSub".to_owned(),
        "dvb_subtitle" | "dvbsub" | "dvb_sub" => "DVB".to_owned(),
        "vtt" | "webvtt" => "VTT".to_owned(),
        pgs if pgs.contains("pgs") => "PGS".to_owned(),
        _ => codec.trim().to_uppercase(),
    };
    joined([format.as_str(), if sdh { "SDH" } else { "" }, if forced { "Forced" } else { "" }])
}

/// The subtitle row's words.
pub fn subtitle(lang: &str, title: &str, detail: &str) -> String {
    joined([super::web_look::track_name(lang, title).as_str(), detail])
}

/// The panel's groups, without the empty rows.
pub fn rows(f: &Facts<'_>) -> Vec<Vec<Row>> {
    let none = About::default();
    let about = f.about.unwrap_or(&none);
    let v = &about.video;
    let dv = v.dolby_vision.filter(|d| d.profile > 0);
    let range = match dv {
        Some(d) => joined([
            if d.bl_compat_id > 0 { format!("Dolby Vision Profile {}.{}", d.profile, d.bl_compat_id) } else { format!("Dolby Vision Profile {}", d.profile) },
            if d.level > 0 { format!("Level {}", d.level) } else { String::new() },
        ]),
        // the order says which kind only in its words
        None if v.hdr => about.words.picture.rsplit(" · ").next().filter(|w| w.starts_with('H')).unwrap_or("HDR").to_owned(),
        None if v.codec.is_empty() => String::new(),
        None => "SDR".to_owned(),
    };
    let layers = dv.map_or_else(String::new, |d| {
        let base = match base_layer(d.bl_compat_id) {
            "" => Cow::Borrowed("Base picture"),
            name => Cow::Owned(format!("Base picture ({name})")),
        };
        format!("{base}{} + dynamic metadata (RPU)", match (d.enhancement_layer, d.layer) {
            (false, _) => "",
            (true, Some(Layer::Fel)) => " + full enhancement layer (FEL)",
            (true, Some(Layer::Mel)) => " + minimal enhancement layer (MEL)",
            (true, None) => " + enhancement layer",
        })
    });
    let vision = match (f.vision, dv) {
        (Vision::BothLayers, _) => "Plays with its enhancement layer".to_owned(),
        (Vision::WithoutEnhancement, Some(d)) if d.layer == Some(Layer::Mel) =>
            "Plays as Dolby Vision Profile 8.1 · no picture detail lost".to_owned(),
        (Vision::WithoutEnhancement, _) => "Plays as Dolby Vision Profile 8.1 · enhancement layer not used".to_owned(),
        (Vision::BaseOnly, Some(d)) => match base_layer(d.bl_compat_id) {
            "" => "Plays without Dolby Vision".to_owned(),
            name => format!("Plays its {name} picture, without Dolby Vision"),
        },
        _ => String::new(),
    };
    let track = about.sound(f.sound_track);
    let format = track.map_or_else(String::new, |a| {
        let (codec, profile) = (named(&AUDIO_CODECS, &a.codec), named(&[], &a.profile));
        let family = profile.to_lowercase();
        let name = if family.contains("dolby") || family.contains("dts") { profile } else { [codec, profile].iter().filter(|s| !s.is_empty()).cloned().collect::<Vec<_>>().join(" ") };
        if a.atmos && !name.to_lowercase().contains("atmos") { format!("{name} + Dolby Atmos") } else { name }
    });
    let samples = track.map_or_else(String::new, |a| joined([
        match a.channels {
            0 => String::new(),
            1 => "mono".to_owned(),
            2 => "stereo".to_owned(),
            6 => "5.1".to_owned(),
            7 => "6.1".to_owned(),
            8 => "7.1".to_owned(),
            n => format!("{n} channels"),
        },
        if a.sample_rate > 0 { format!("{} kHz", f64::from(a.sample_rate) / 1000.0) } else { String::new() },
        if a.bitrate_kbps > 0 { format!("{} kbps", thousands(a.bitrate_kbps)) } else { String::new() },
    ]));
    let output = match f.sound {
        Sound::None => "",
        Sound::AsItIs => "Sent as it is",
        Sound::ToTheAmp => "Sent as it is, to the amp",
        Sound::CoreToTheAmp => "Its DTS core, to the amp",
        Sound::Decoded => "Decoded by the player",
    };
    let (stalls, stalled_ms) = f.stalls;
    let groups = [
        vec![
            ("Video", named(&VIDEO_CODECS, &v.codec)),
            ("Picture", joined([if v.width > 0 && v.height > 0 { format!("{} × {}", v.width, v.height) } else { String::new() }, frame_rate(v.fps)])),
            ("Range", range),
            ("Layers", layers),
        ],
        vec![
            ("Audio", format),
            ("", samples),
            ("Output", output.to_owned()),
            ("Subtitles", if f.subtitles.is_empty() { "Off".to_owned() } else { f.subtitles.clone() }),
        ],
        vec![
            ("File", about.words.file.clone()),
            ("Player", "Native Player".to_owned()),
            ("Route", about.words.route.clone()),
            ("On the TV", vision),
        ],
        vec![
            ("Buffer", f.buffer_ms.map_or_else(|| "Not reported".to_owned(), |ms| format!("{:.1} s ahead", ms.max(0) as f64 / 1000.0))),
            ("Arriving", match f.arriving_kbps {
                None => "Measuring…".to_owned(),
                Some(..=0) => "Nothing new".to_owned(),
                Some(kbps) => bitrate(kbps),
            }),
            ("Stalls", if stalls == 0 { "None".to_owned() } else { format!("{stalls} · {:.1} s in all", f64::from(stalled_ms) / 1000.0) }),
        ],
    ];
    groups.into_iter().map(|rows| rows.into_iter().filter(|(_, value)| !value.is_empty()).collect::<Vec<_>>()).filter(|rows| !rows.is_empty()).collect()
}

#[derive(Clone, Copy)]
pub struct Layout {
    bounds: Rect,
    names: f32,
}

/// Size the columns with the same font used to draw them.
pub fn place(groups: &[Vec<Row>], measure: &dyn Measure) -> Layout {
    let names = groups.iter().flatten()
        .map(|(name, _)| measure.width_str(name, spool::STATS, false) + 20.0)
        .fold(NAME_W, f32::max).ceil();
    let widest = groups.iter().flatten().map(|(_, value)| measure.width_str(value, spool::STATS, false)).fold(0.0, f32::max).ceil();
    let lines = groups.iter().map(Vec::len).sum::<usize>() as f32;
    let gaps = groups.len().saturating_sub(1) as f32;
    let bounds = Rect::new(LEFT, TOP, 2.0 * PAD.0 + names + widest, 2.0 * PAD.1 + lines * LINE + gaps * GROUP_GAP);
    Layout { bounds, names }
}

pub fn draw(p: Painter, layout: Layout, groups: &[Vec<Row>]) {
    let Layout { bounds: r, names } = layout;
    p.rect(r, RADIUS, theme::scrim_black(0.72), theme::scrim_black(0.72), 0.0);
    let x = r.x + PAD.0;
    let mut y = r.y + PAD.1;
    for rows in groups {
        for (name, value) in rows {
            text(p, name, x, (y, LINE), spool::STATS, at(spool::INK, 0.66), 0.0);
            text(p, value, x + names, (y, LINE), spool::STATS, spool::INK, 0.0);
            y += LINE;
        }
        y += GROUP_GAP;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value(groups: &[Vec<Row>], name: &str) -> Option<String> {
        groups.iter().flatten().find(|(n, _)| *n == name).map(|(_, v)| v.clone())
    }

    #[test]
    fn nothing_known_is_not_said() {
        let got = rows(&Facts::default());
        assert_eq!((value(&got, "Range"), value(&got, "Audio"), value(&got, "On the TV")), (None, None, None));
        assert_eq!(value(&got, "Arriving").as_deref(), Some("Measuring…"));
    }

    #[test]
    fn small_words() {
        assert_eq!([23.976, 24.0, 12.5, 0.0].map(frame_rate), ["23.976 fps", "24 fps", "12.5 fps", ""]);
        assert_eq!([0, 640, 82_400].map(bitrate), ["", "640 kbps", "82.4 Mbps"]);
        assert_eq!([640, 3198].map(thousands), ["640", "3,198"]);
        assert_eq!(subtitle_detail("hdmv_pgs_subtitle", true, false), "PGS · SDH");
        assert_eq!(subtitle("English", "", "PGS"), "English · PGS");
    }
}
