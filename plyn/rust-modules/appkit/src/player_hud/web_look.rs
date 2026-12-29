//! **Spool's look: the web player's controls, drawn here.** Where each thing stands, in the 1920 x 1080 pixels
//! the web player's own style sheet gives, and how it is drawn. It is worn by a compiled package's states
//! (`Compiled::dressed`), Chapters and Info included, so focus, the pointer, the menus and the scrub preview read it as they read any layout;
//! only the paint is this module's. Every edge stands on a whole pixel, a chapter's too, as the browser puts them.
//!
//! The words are English, as Spool's are.

use std::ffi::CString;
use std::num::NonZeroI32;
use std::borrow::Cow;
use std::sync::Arc;

use plx_data::metadata::{MarkerKind, MetadataView, NowPlaying};
use plx_machine::machine::Measure;
use plx_media::route::PlaybackSession;
use plx_media::spool::{About, Person};
use plx_ui::icons::{self, Svg};
use plx_ui::screen::ClipScope;
use plx_ui::text_view::TextView;
use plx_ui::theme::{self, spool};
use plx_ui::widgets::resolve_tex_wh_on;
use plx_ui::{Crop, Painter, Rect};

use super::classic::{fmt_time, Knob, Playbar};
use super::command::{HudCommand, MorePage, SeekBy, TrackTab};
use super::model::HudModel;
use crate::hud_format::compile::DrawOp;

/// The web player slides its rows in 110 ms.
pub(super) const WEB_K_SCROLL: f32 = 1200.0;
const LEFT: f32 = 96.0;
const RIGHT: f32 = 1824.0;
/// The top of the block the controls stand in, which captions keep clear of.
pub const TOP: f32 = 704.0;
pub const SCRIM: Rect = Rect { x: 0.0, y: 560.0, w: 1920.0, h: 520.0 };
pub const BLOCK: Rect = Rect { x: LEFT, y: TOP, w: RIGHT - LEFT, h: 324.0 };
/// What a menu and Stats take of the title's row, from its right end.
const MENU_ROOM: f32 = 672.0;
const STATS_ROOM: f32 = 1072.0;
pub const TITLE: Rect = Rect { x: LEFT, y: 740.0, w: RIGHT - LEFT, h: 66.0 };
pub const TRACK: Rect = Rect { x: LEFT, y: 848.0, w: RIGHT - LEFT, h: 8.0 };
pub const GRAB: Rect = Rect { x: LEFT, y: 828.0, w: RIGHT - LEFT, h: 48.0 };
pub const ROW: Rect = Rect { x: LEFT, y: 940.0, w: RIGHT - LEFT, h: 88.0 };

/// How much higher the bar and the row stand over the chapters' pictures.
pub const CHAPTERS_RISE: f32 = 288.0;
/// The scrim then: the same gradient, `CHAPTERS_RISE` less the 104 px the title no longer takes, and dark below it.
pub const SCRIM_RAISED: Rect = Rect { x: 0.0, y: 376.0, w: 1920.0, h: 704.0 };
pub const CHAPTERS: Rect = Rect { x: 0.0, y: 784.0, w: 1920.0, h: 296.0 };
const CARD: Rect = Rect { x: LEFT, y: 804.0, w: 320.0, h: 180.0 };
const CARD_PITCH: f32 = 348.0;
const CARD_RADIUS: f32 = 16.0;
const CARD_RING: f32 = 4.0;
/// the start's pill: its inset from the picture's corner, its height and its padding
const CHIP: (f32, f32, f32) = (12.0, 36.0, 12.0);
const PLAYING_MARK: (f32, f32) = (24.0, 10.0);

/// What the Info op's `bind` says: the sheet, whole.
pub const INFO_BIND: &str = "info.sheet";
/// Where Info's one stop stands. The sheet's own top follows its words ([`draw_info`]).
pub const INFO: Rect = Rect { x: LEFT, y: 562.0, w: RIGHT - LEFT, h: 478.0 };
/// The foot of Info's words: what stands under them is the cast's place, which is kept.
const INFO_FOOT: f32 = 748.0;
const INFO_FADE: f32 = 220.0;
const INFO_TITLE_W: f32 = 992.0;
const INFO_OVERVIEW_W: f32 = 960.0;
const INFO_PLAYING_X: f32 = 1184.0;
const INFO_VALUE: (f32, f32) = (1344.0, 480.0);

const EYEBROW_LINE: (f32, f32) = (704.0, 28.0);
/// the clocks' line, from the track's top
const CLOCK_LINE: (f32, f32) = (24.0, 36.0);
pub(super) const EYEBROW_TRACKING: f32 = 3.0;
pub(super) const TITLE_TRACKING: f32 = -1.0;
const CODE_GAP: f32 = 18.0;
/// between the title and what the file is, at the right end of its line
const DELIVERED_GAP: f32 = 48.0;
const BUTTON_GAP: f32 = 20.0;
const ICON: f32 = 40.0;
const PLAY_ICON: f32 = 44.0;
/// a gap between two chapters on the bar, and the narrowest chapter that is still drawn as one
const CHAPTER_GAP: f32 = 4.0;
const CHAPTER_MIN: f32 = 16.0;
const PUCK: f32 = 42.0;

/// **What the film and the player offer now**: everything the row's layout depends on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Offer {
    pub next: bool,
    pub audio: bool,
    pub subtitles: bool,
    pub back: NonZeroI32,
    pub forward: NonZeroI32,
}

impl Offer {
    /// The web player's rules: Audio with more than one track, Subtitles with any. The steps are the viewer's, in
    /// nanoseconds; without them 10 s back and 30 s forward.
    pub fn of(meta: MetadataView<'_>, next: bool, back_ns: Option<i64>, forward_ns: Option<i64>) -> Offer {
        let secs = |ns: Option<i64>, or| ns.and_then(|ns| i32::try_from(ns / 1_000_000_000).ok()).filter(|s| *s > 0).and_then(NonZeroI32::new).unwrap_or(or);
        let (audio, subs) = meta.playing().map_or((0, 0), |p| (p.audio.len(), p.subs.len()));
        Offer { next, audio: audio > 1, subtitles: subs > 0, back: secs(back_ns, SECS_10), forward: secs(forward_ns, SECS_30) }
    }
}

const SECS_10: NonZeroI32 = NonZeroI32::new(10).unwrap();
const SECS_30: NonZeroI32 = NonZeroI32::new(30).unwrap();

/// One button, placed.
#[derive(Clone, Debug, PartialEq)]
pub struct Button {
    pub act: HudCommand,
    pub rect: Rect,
    /// stands at the left end of the row
    pub left: bool,
}

/// What the order says about the film, its cast once that is there, and the track that plays, by the player's id of it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Said {
    pub about: Arc<About>,
    pub cast: Option<Arc<Vec<Person>>>,
    pub sound: i64,
    /// The film's Dolby Vision is not used: it plays the picture it also holds.
    pub base_only: bool,
}

const DOLBY_VISION: &str = "Dolby Vision";

impl Said {
    /// Whether nothing changed, without a look at the words.
    pub fn is(&self, about: &Arc<About>, cast: Option<&Arc<Vec<Person>>>, sound: i64, base_only: bool) -> bool {
        self.sound == sound && self.base_only == base_only && Arc::ptr_eq(&self.about, about) && self.cast.as_ref().map(Arc::as_ptr) == cast.map(Arc::as_ptr)
    }

    fn sound_words(&self) -> &str {
        self.about.sound(self.sound).map_or("", |a| a.words.as_str())
    }

    /// `4K · Dolby Vision`: the web app's words, which follow the viewer's settings. What the television really gets
    /// counts for more, and only the player knows that.
    fn picture(&self) -> Cow<'_, str> {
        let words = self.about.words.picture.as_str();
        if !self.base_only || !words.contains(DOLBY_VISION) {
            return words.into();
        }
        let base = self.about.video.dolby_vision.map_or("", |d| super::web_stats::base_layer(d.bl_compat_id));
        words.split(" · ").map(|w| if w == DOLBY_VISION { base } else { w }).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" · ").into()
    }

    /// `4K · Dolby Vision · Dolby Atmos`
    fn line(&self) -> String {
        [self.picture().as_ref(), self.sound_words()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ")
    }
}

/// An [`Offer`] laid out. A button keeps its index whether or not the others are there; an absent one is `None`.
#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    offer: Offer,
    said: Said,
    buttons: Vec<Option<Button>>,
    back: String,
    forward: String,
}

impl Look {
    pub fn new(offer: Offer) -> Look {
        let back = offer.back.checked_neg().unwrap_or(offer.back);
        let left = [HudCommand::Seek(SeekBy::Secs(back)), HudCommand::TogglePlay, HudCommand::Seek(SeekBy::Secs(offer.forward))];
        // icons alone, as in the web player
        let right = [
            (offer.next, HudCommand::Next),
            (offer.audio, HudCommand::OpenTracks(TrackTab::Audio)),
            (offer.subtitles, HudCommand::OpenTracks(TrackTab::Subtitles)),
            (true, HudCommand::OpenMore(MorePage::Root)),
            (true, HudCommand::ToggleStats),
            (true, HudCommand::Close),
        ];
        let mut buttons = Vec::new();
        let mut x = LEFT;
        for act in left {
            buttons.push(Some(Button { act, rect: Rect::new(x, ROW.y, ROW.h, ROW.h), left: true }));
            x += ROW.h + BUTTON_GAP;
        }
        let mut end = RIGHT;
        let mut placed: Vec<Option<Button>> = right.iter().rev().map(|&(there, act)| {
            if !there {
                return None;
            }
            let rect = Rect::new(end - ROW.h, ROW.y, ROW.h, ROW.h);
            end -= ROW.h + BUTTON_GAP;
            Some(Button { act, rect, left: false })
        }).collect();
        placed.reverse();
        buttons.append(&mut placed);
        Look { offer, said: Said::default(), buttons, back: skip_icon(false, offer.back.get()), forward: skip_icon(true, offer.forward.get()) }
    }

    pub fn saying(self, said: Said) -> Look {
        Look { said, ..self }
    }

    pub fn offer(&self) -> Offer {
        self.offer
    }

    pub fn said(&self) -> &Said {
        &self.said
    }

    pub fn buttons(&self) -> &[Option<Button>] {
        &self.buttons
    }

    fn icon(&self, act: HudCommand, paused: bool) -> &str {
        match act {
            HudCommand::Seek(SeekBy::Secs(n)) if n.get() < 0 => &self.back,
            HudCommand::Seek(_) => &self.forward,
            HudCommand::TogglePlay if paused => PLAY,
            HudCommand::TogglePlay => PAUSE,
            HudCommand::Next => UP_NEXT,
            HudCommand::OpenTracks(TrackTab::Audio) => AUDIO,
            HudCommand::OpenTracks(TrackTab::Subtitles) => SUBTITLES,
            HudCommand::ToggleStats => STATS,
            HudCommand::Close => CLOSE,
            _ => TUNE,
        }
    }
}

macro_rules! svg {
    ($($part:literal),+) => { concat!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="none">"#, $($part),+, "</svg>") };
}

// The web player's own glyphs (`TransportGlyph`), in white: the draw tints them.
const PLAY: &str = svg!(r##"<path d="M8.2 5.6v12.8c0 .9 1 1.4 1.7.9l9-6.4c.6-.4.6-1.4 0-1.8l-9-6.4c-.7-.5-1.7 0-1.7.9z" fill="#fff"/>"##);
const PAUSE: &str = svg!(r##"<rect x="6.4" y="5" width="3.9" height="14" rx="1.3" fill="#fff"/><rect x="13.7" y="5" width="3.9" height="14" rx="1.3" fill="#fff"/>"##);
const AUDIO: &str = svg!(r##"<path d="M4.5 9.5h3.2L12 5.8v12.4l-4.3-3.7H4.5z" fill="#fff" stroke="#fff" stroke-width="1.4" stroke-linejoin="round"/><path d="M15.4 9.2a4 4 0 0 1 0 5.6M17.9 6.8a7.4 7.4 0 0 1 0 10.4" stroke="#fff" stroke-width="2" stroke-linecap="round"/>"##);
const SUBTITLES: &str = svg!(r##"<rect x="3.4" y="4.8" width="17.2" height="14.4" rx="2.6" stroke="#fff" stroke-width="1.9"/><path d="M6.6 14.6h6.2M15.2 14.6h2.4M6.6 10.4h2.2M11 10.4h6.6" stroke="#fff" stroke-width="1.9" stroke-linecap="round"/>"##);
const TUNE: &str = svg!(r##"<path d="M4 8h9m4 0h3M4 16h3m4 0h9" stroke="#fff" stroke-width="1.9" stroke-linecap="round"/><circle cx="15" cy="8" r="2.1" stroke="#fff" stroke-width="1.9"/><circle cx="9" cy="16" r="2.1" stroke="#fff" stroke-width="1.9"/>"##);
const CLOSE: &str = svg!(r##"<path d="M6.6 6.6l10.8 10.8M17.4 6.6 6.6 17.4" stroke="#fff" stroke-width="2.1" stroke-linecap="round"/>"##);
const STATS: &str = svg!(r##"<path d="M5.5 19v-6.5M12 19V5M18.5 19v-9.5" stroke="#fff" stroke-width="2.6" stroke-linecap="round"/>"##);
/// before the name of the chapter that plays
const PLAYING: &str = svg!(r##"<path d="M7 4.6v14.8c0 .8.9 1.3 1.6.8l11-7.4c.6-.4.6-1.3 0-1.7l-11-7.3C7.9 3.3 7 3.8 7 4.6z" fill="#fff"/>"##);
const UP_NEXT: &str = svg!(r##"<path d="M4 5v14l11-7L4 5zm13 0v14h3V5h-3z" fill="#fff"/>"##);

/// Inter Bold's digits, `(advance, outline)` in 2048ths of an em, y up: an SVG's own text is not drawn here.
#[rustfmt::skip]
const DIGITS: [(i32, &str); 10] = [
    (1381, "M690 -20C1068 -20 1287 261 1287 744C1287 1226 1066 1510 690 1510C315 1510 94 1226 94 744C94 261 314 -20 690 -20ZM690 233C506 233 405 417 405 744C405 1071 507 1258 690 1258C874 1258 976 1072 976 744C976 417 874 233 690 233Z"),
    (883, "M749 1490H422L93 1259V980L434 1221H444V0H749Z"),
    (1290, "M124 0H1178V251H548V262L773 484C1078 765 1158 903 1158 1070C1158 1328 948 1510 633 1510C324 1510 110 1323 110 1033H402C402 1178 492 1266 631 1266C764 1266 862 1184 862 1051C862 931 787 847 652 715L124 220Z"),
    (1322, "M659 -20C991 -20 1228 163 1228 417C1228 602 1112 735 895 764V775C1060 807 1174 925 1174 1092C1174 1325 970 1510 664 1510C361 1510 132 1332 128 1077H422C425 1193 532 1266 662 1266C791 1266 878 1188 878 1073C878 954 777 873 632 873H494V646H632C805 646 910 560 910 437C910 316 807 233 660 233C519 233 411 306 406 418H99C103 159 335 -20 659 -20Z"),
    (1385, "M101 265H814V0H1107V265H1293V511H1107V1490H724L101 506ZM820 511H409V523L808 1154H820Z"),
    (1274, "M628 -20C956 -20 1180 195 1180 495C1180 781 981 985 712 985C584 985 472 933 419 861H411L449 1238H1098V1490H196L125 708L399 660C444 719 534 758 623 758C775 758 884 647 884 488C884 330 778 222 628 222C501 222 396 301 391 418H93C100 163 322 -20 628 -20Z"),
    (1330, "M684 -20C1013 -20 1237 197 1237 498C1237 778 1041 979 778 979C615 979 471 901 404 771H394C394 1065 498 1247 695 1247C813 1247 896 1182 921 1077H1221C1191 1322 988 1510 695 1510C329 1510 94 1211 94 710C94 164 381 -20 684 -20ZM682 222C534 222 425 342 425 489C425 635 538 756 684 756C832 756 940 640 940 490C940 338 829 222 682 222Z"),
    (1191, "M177 0H494L1116 1234V1490H75V1238H797V1228Z"),
    (1333, "M666 -20C999 -20 1240 158 1240 400C1240 586 1096 740 919 770V779C1074 812 1185 947 1185 1110C1185 1339 964 1510 666 1510C367 1510 148 1340 148 1110C148 947 256 812 415 779V770C233 740 94 586 94 400C94 158 332 -20 666 -20ZM666 206C512 206 411 296 411 424C411 556 518 650 666 650C813 650 921 555 921 424C921 295 819 206 666 206ZM666 874C538 874 446 958 446 1077C446 1197 536 1277 666 1277C796 1277 886 1196 886 1077C886 958 793 874 666 874Z"),
    (1330, "M636 -22C1002 -22 1237 279 1237 781C1237 1326 949 1510 649 1512C318 1514 94 1294 94 993C94 713 289 511 554 511C717 511 860 591 928 720H938C938 425 832 241 636 241C518 241 435 309 411 415H109C139 168 342 -22 636 -22ZM647 735C499 735 391 850 391 1001C391 1151 502 1268 649 1268C798 1268 907 1147 907 1003C907 856 794 735 647 735Z"),
];

/// The skip glyph: an open circle with its arrowhead, around the number of seconds at 7.6 units, centred on 12.
fn skip_icon(forward: bool, seconds: i32) -> String {
    const EM: f32 = 7.6 / 2048.0;
    let digits: Vec<&(i32, &str)> = seconds.unsigned_abs().to_string().bytes().filter_map(|b| DIGITS.get(usize::from(b.wrapping_sub(b'0')))).collect();
    let mut x = 12.0 - digits.iter().map(|(w, _)| *w as f32 * EM).sum::<f32>() * 0.5;
    let mut number = String::new();
    for (w, outline) in digits {
        number.push_str(&format!(r##"<g transform="translate({x:.3} 15.6) scale({EM:.7} -{EM:.7})"><path d="{outline}" fill="#fff"/></g>"##));
        x += *w as f32 * EM;
    }
    let arc = if forward { ("M12 4a8 8 0 1 0 7.4 4.9", "M10.4 1.2 13.2 4 10.4 6.8") } else { ("M12 4a8 8 0 1 1-7.4 4.9", "M13.6 1.2 10.8 4 13.6 6.8") };
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="{}" fill="none" stroke="#fff" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"/><path d="{}" fill="none" stroke="#fff" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"/>{number}</svg>"##,
        arc.0, arc.1
    )
}

pub(crate) fn at(ink: [f32; 4], alpha: f32) -> [f32; 4] {
    [ink[0], ink[1], ink[2], alpha]
}

/// The y the shared text draw takes for `sz` set in a CSS line box.
fn text_y((top, leading): (f32, f32), sz: i32) -> f32 {
    top + plx_gfx::text::css_cap_drop(sz, leading, 0.0) - plx_gfx::text::text_cap_band(sz, 0).1
}

/// The y a [`TextView`] takes for it: the top of the capitals, not of the line's box.
pub(super) fn text_top(line: (f32, f32), sz: i32) -> f32 {
    text_y(line, sz) + plx_gfx::text::text_cap_band(sz, 0).0
}

pub(crate) fn text(p: Painter, s: &str, x: f32, line: (f32, f32), sz: i32, ink: [f32; 4], tracking: f32) {
    if let Ok(s) = CString::new(s) {
        p.text_tracked(s.as_ptr(), x, text_y(line, sz), sz, ink, 0, 0, tracking);
    }
}

pub(super) fn tracked_w(s: &str, sz: i32, tracking: f32, measure: &dyn Measure) -> f32 {
    measure.width_str(s, sz, false) + s.chars().count() as f32 * tracking
}

/// Black from the top of `r` to its foot, by `(pixels from the top, alpha)`; the last alpha goes on to the foot.
fn shade(p: Painter, r: Rect, stops: impl Iterator<Item = (f32, f32)>) {
    let mut from: Option<(f32, f32)> = None;
    for (at, alpha) in stops.chain([(r.h, f32::NAN)]) {
        if let Some((y, a)) = from {
            let alpha = if alpha.is_nan() { a } else { alpha };
            let (top, bottom) = ((r.y + y).round(), (r.y + at).round());
            if bottom > top {
                p.rect(Rect::new(r.x, top, r.w, bottom - top), 0.0, theme::scrim_black(a), theme::scrim_black(alpha), 0.0);
            }
        }
        from = Some((at, alpha));
    }
}

pub(super) fn draw_scrim(p: Painter, r: Rect) {
    const STOPS: [(f32, f32); 5] = [(0.0, 0.0), (0.10, 0.12), (0.22, 0.42), (0.35, 0.72), (1.0, 0.76)];
    shade(p, r, STOPS.into_iter().map(|(at, alpha)| (at * SCRIM.h, alpha)));
}

/// `S1 E2 · The Middle One` as `(S1:E2, The Middle One)`; `None` for a film's line, which is its year.
fn episode(line: &str) -> Option<(String, &str)> {
    let rest = line.strip_prefix('S')?;
    let (season, rest) = rest.split_once(" E")?;
    let (number, title) = rest.split_once(" · ").unwrap_or((rest, ""));
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    (digits(season) && digits(number)).then(|| (format!("S{season}:E{number}"), title))
}

/// The show's name, the title and an episode's code: what the order says apart, else read from the player's line.
pub(super) fn names<'a>(now: &'a NowPlaying, said: &'a Said) -> (Option<&'a str>, &'a str, Option<String>) {
    let main = now.title.as_str();
    let (code, title) = match (said.about.episode.trim(), said.about.code.trim()) {
        ("", "") => match episode(&now.ep_title) {
            Some((code, title)) => (Some(code), title),
            None => (None, ""),
        },
        (title, code) => (Some(code.to_owned()).filter(|c| !c.is_empty()), title),
    };
    if title.is_empty() { (None, main, code) } else { (Some(main), title, code) }
}

/// The show's name over the episode's and its code; a film's name alone. At the right end what the file is.
/// The title ends before an open menu, and what is being delivered waits for it to close.
pub(super) fn draw_title(p: Painter, meta: MetadataView<'_>, said: &Said, model: &HudModel, measure: &dyn Measure) {
    let Some(now) = meta.now_playing() else { return };
    let (eyebrow, title, code) = names(now, said);
    // one baseline: a smaller line's own box is moved to the title's
    let beside = |sz| TITLE.y + plx_gfx::text::css_cap_drop(spool::TITLE, TITLE.h, 0.0) - plx_gfx::text::css_cap_drop(sz, TITLE.h, 0.0);
    let (delivered, taken) = match (model.stats, model.menu) {
        (true, _) => (String::new(), STATS_ROOM),
        (_, Some(_)) => (String::new(), MENU_ROOM),
        _ => (said.line(), 0.0),
    };
    let mut room = TITLE.w - taken;
    if !delivered.is_empty() {
        let w = measure.width_str(&delivered, spool::CARD, false).round();
        text(p, &delivered, RIGHT - w, (beside(spool::CARD), TITLE.h), spool::CARD, at(spool::INK, 0.75), 0.0);
        room -= w + DELIVERED_GAP;
    }
    if let Some(show) = eyebrow {
        text(p, &show.to_uppercase(), LEFT, EYEBROW_LINE, spool::EYEBROW, at(spool::INK, 0.86), EYEBROW_TRACKING);
    }
    let code_w = code.as_ref().map_or(0.0, |code| CODE_GAP + measure.width_str(code, spool::CODE, false));
    let title = measure.fit_line(title, room - code_w, spool::TITLE, false);
    let title = title.to_string_lossy();
    let line = (TITLE.y, TITLE.h);
    text(p, &title, LEFT, line, spool::TITLE, spool::INK, TITLE_TRACKING);
    if let Some(code) = code {
        let x = LEFT + tracked_w(&title, spool::TITLE, TITLE_TRACKING, measure) + CODE_GAP;
        text(p, &code, x, (beside(spool::CODE), TITLE.h), spool::CODE, at(spool::INK, 0.72), 0.0);
    }
}

/// The bar's chapters as fractions of the film: one whole bar when any would be too narrow to read as one.
fn chapters(starts_ms: impl Iterator<Item = i64>, dur_ns: i64) -> Vec<(f32, f32)> {
    let mut cuts = vec![0.0f32];
    cuts.extend(starts_ms.map(|ms| (ms as f64 * 1e6 / dur_ns.max(1) as f64) as f32).filter(|f| *f > 0.001 && *f < 0.999));
    cuts.push(1.0);
    cuts.sort_by(f32::total_cmp);
    cuts.dedup();
    if cuts.windows(2).any(|w| (w[1] - w[0]) * TRACK.w < CHAPTER_MIN) {
        return vec![(0.0, 1.0)];
    }
    cuts.windows(2).map(|w| (w[0], w[1])).collect()
}

pub(super) fn draw_bar(p: Painter, track: Rect, bar: &Playbar, focus: f32, buffered_ns: i64, meta: MetadataView<'_>, measure: &dyn Measure) {
    // Held is the scrub event. Only the ordinary focus change eases.
    let held = bar.knob == Knob::Held;
    let active = held || focus > 0.0;
    let (h, rest, radius): (f32, f32, f32) = if held {
        (14.0, 0.45, 7.0)
    } else {
        ((track.h + (10.0 - track.h) * focus).round(), 0.22 + 0.10 * focus, 4.0 + focus)
    };
    let y = track.y + track.h - h;
    let clocks = (track.y + CLOCK_LINE.0, CLOCK_LINE.1);
    let known = bar.dur_ns > 0;
    let frac = |ns: i64| if known { (ns as f64 / bar.dur_ns as f64).clamp(0.0, 1.0) as f32 } else { 0.0 };
    let (played, buffered) = (frac(bar.pos_ns), frac(buffered_ns));
    let segments = if known { chapters(meta.playing_chapters().iter().map(|c| c.start_ms), bar.dur_ns) } else { vec![(0.0, 1.0)] };
    let last = segments.len() - 1;
    for (i, &(start, end)) in segments.iter().enumerate() {
        let x0 = (track.x + start * track.w + if i == 0 { 0.0 } else { CHAPTER_GAP * 0.5 }).round();
        let x1 = (track.x + end * track.w - if i == last { 0.0 } else { CHAPTER_GAP * 0.5 }).round();
        let span = |from: f32, to: f32| {
            let local = |f: f32| ((f - start) / (end - start)).clamp(0.0, 1.0);
            let (a, b) = ((x0 + local(from) * (x1 - x0)).round(), (x0 + local(to) * (x1 - x0)).round());
            Rect::new(a, y, b - a, h)
        };
        let fill = |r: Rect, ink: [f32; 4]| {
            if r.w > 0.0 {
                p.rect(r, radius.min(r.w * 0.5), ink, ink, 0.0);
            }
        };
        fill(Rect::new(x0, y, x1 - x0, h), at(spool::LIFT, rest));
        for m in meta.playing_markers().iter().filter(|_| known) {
            let ink = match m.kind {
                MarkerKind::Intro => spool::BAND_INTRO,
                MarkerKind::Recap => spool::BAND_RECAP,
                MarkerKind::Credits => spool::BAND_CREDITS,
            };
            fill(span(frac(m.start_ms * 1_000_000), frac(m.end_ms * 1_000_000)), at(ink, if active { 0.45 } else { 0.34 }));
        }
        fill(span(start, buffered.max(start)), at(spool::LIFT, 0.20));
        fill(span(start, played.max(start)), spool::INK);
    }
    if active {
        let p = if held { p } else { p.alpha(focus) };
        let r = Rect::new(track.x + played * track.w - PUCK * 0.5, y + (h - PUCK) * 0.5, PUCK, PUCK);
        p.shadow(r, PUCK * 0.5, 16.0, 4.0, theme::scrim_black(0.6));
        p.rect(r, PUCK * 0.5, spool::INK, spool::INK, 0.0);
    }
    text(p, &fmt_time(bar.pos_ns, false), LEFT, clocks, spool::CLOCK, spool::INK, 0.0);
    let left_ns = bar.dur_ns - bar.pos_ns;
    if known && left_ns > 0 {
        let ends = bar.end_time.and_then(|t| plx_os::i18n::current().time_of_day(t));
        let line = remaining(left_ns, ends.as_deref());
        text(p, &line, RIGHT - measure.width_str(&line, spool::CLOCK, false).round(), clocks, spool::CLOCK, at(spool::INK, 0.86), 0.0);
    }
}

fn remaining(left_ns: i64, ends: Option<&str>) -> String {
    let left = fmt_time(left_ns, false);
    match ends {
        // the locale's clock joins its day period with a space of its own kind, which the clock's face has not
        Some(at) => format!("\u{2212}{left} · Ends {}", at.replace(['\u{202f}', '\u{a0}'], " ")),
        None => format!("\u{2212}{left}"),
    }
}

pub(super) fn draw_button(p: Painter, look: &Look, i: usize, r: Rect, (focus, picker): (f32, f32), model: &HudModel) {
    let Some(Some(b)) = look.buttons.get(i) else { return };
    let enabled = b.act.enabled(&HudModel { controls: super::state::Controls { previous: false, next: look.offer.next }, ..*model });
    let p = if enabled { p } else { p.alpha(0.4) };
    let radius = r.h * 0.5;
    // Keep a contrasting glyph throughout the plate transition.
    let ink = if focus >= 0.5 { spool::INK_ON_FOCUS } else { spool::INK };
    let lit = if b.act == HudCommand::ToggleStats && model.stats { 1.0 } else { picker };
    let mix = |a: [f32; 4], b: [f32; 4], t: f32| {
        if t == 1.0 { b } else { std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t) }
    };
    let rest = mix(theme::scrim_black(0.38), at(spool::LIFT, 0.22), lit);
    let ground = mix(rest, spool::INK, focus);
    if focus > 0.0 {
        p.shadow(r, radius, 20.0, 10.0, theme::scrim_black(0.38 * focus));
    }
    p.rect(r, radius, ground, ground, 0.0);
    if focus < 1.0 {
        p.rring(r, radius, 2.0, at(spool::LIFT, 0.24 * (1.0 - focus)));
    }
    let side = if b.act == HudCommand::TogglePlay { PLAY_ICON } else { ICON };
    icons::draw_svg(p, Svg::new(look.icon(b.act, model.paused)), Rect::new(r.x + (r.w - side) * 0.5, r.y + (r.h - side) * 0.5, side, side), ink);
}

/// The chapters' row, as an op of the compiled state: the strip's own Shelf moves it, [`draw_chapter`] draws it.
pub fn chapters_op() -> DrawOp {
    let mut op = DrawOp::Strip {
        rect: CHAPTERS, card: CARD, pitch: CARD_PITCH, visible: 0, radius: CARD_RADIUS, template: Vec::new(), leading_labels: true,
        groups: Vec::new(), web: true,
    };
    let most = super::strip::Geometry::of(&op).map_or(0, |geo| geo.most_painted_at_rest());
    if let DrawOp::Strip { visible, .. } = &mut op {
        *visible = most;
    }
    op
}

pub(super) struct ChapterCard<'a> {
    /// counted from 1
    pub number: usize,
    pub name: &'a str,
    pub start_ms: i64,
    /// the server its picture is on, and its key there, empty without one
    pub picture: (u16, &'a str),
}

pub(super) fn draw_chapter(p: Painter, card: Rect, chapter: &ChapterCard<'_>, focused: bool, current: bool, measure: &dyn Measure) {
    if focused {
        let ring = Rect::new(card.x - CARD_RING, card.y - CARD_RING, card.w + 2.0 * CARD_RING, card.h + 2.0 * CARD_RING);
        p.rring(ring, CARD_RADIUS + CARD_RING, CARD_RING, spool::INK);
    }
    let (sid, key) = chapter.picture;
    let (tex, tex_w, tex_h) = if key.is_empty() { (0, 0.0, 0.0) } else { resolve_tex_wh_on(sid, key, card.w as i32, card.h as i32, 0) };
    if tex == 0 {
        p.rect(card, CARD_RADIUS, spool::CARD_GROUND, spool::CARD_GROUND, 0.0);
    } else {
        // cut by the clip, whose edge falls between two pixels; a rounded picture's own edge is two pixels soft
        let _round = ClipScope::open_rounded_in(p, card, CARD_RADIUS);
        p.tex_uv(tex, card.cover_uv(tex_w, tex_h, Crop::Centre), card, 0.0, theme::TINT_WHITE);
    }
    if key.is_empty() {
        let number = format!("{:02}", chapter.number);
        let x = card.x + ((card.w - measure.width_str(&number, spool::NUMBER, false)) * 0.5).round();
        text(p, &number, x, (card.y, card.h), spool::NUMBER, at(spool::INK, 0.34), 0.0);
    }
    let start = fmt_time(chapter.start_ms.saturating_mul(1_000_000), false);
    let (inset, h, pad) = CHIP;
    let w = measure.width_str(&start, spool::CHIP, false).round() + 2.0 * pad;
    let chip = Rect::new(card.x + card.w - inset - w, card.y + card.h - inset - h, w, h);
    p.rect(chip, h * 0.5, theme::scrim_black(0.7), theme::scrim_black(0.7), 0.0);
    text(p, &start, chip.x + pad, (chip.y + 4.0, 28.0), spool::CHIP, spool::INK, 0.0);

    let line = (card.y + card.h + 18.0, 32.0);
    let (mut x, mut room) = (card.x, card.w);
    let (size, ink) = if current { (spool::NAME, spool::INK) } else if focused { (spool::CARD, spool::LIFT) } else { (spool::CARD, at(spool::INK, 0.75)) };
    if current {
        let (side, gap) = PLAYING_MARK;
        icons::draw_svg(p, Svg::new(PLAYING), Rect::new(x, line.0 + (line.1 - side) * 0.5, side, side), ink);
        x += side + gap;
        room -= side + gap;
    }
    text(p, &measure.fit_line(chapter.name, room, size, false).to_string_lossy(), x, line, size, ink, 0.0);
}

/// Words that wrap in `w` pixels, their first line's box at `top`; the height they take.
#[allow(clippy::too_many_arguments)]
fn paragraph(p: Option<Painter>, s: &str, (x, top, w): (f32, f32, f32), leading: f32, max: usize, sz: i32, ink: [f32; 4], tracking: f32, measure: &dyn Measure) -> f32 {
    let view = TextView::new(s, sz, ink).with_measure(measure).leading(leading).max_lines(max).tracking(tracking);
    if let Some(p) = p {
        view.draw(p, Rect::new(x, text_top((top, leading), sz), w, 0.0));
    }
    view.line_count(w) as f32 * leading
}

fn runtime(ms: i64) -> Option<String> {
    let minutes = (ms.max(0) + 30_000) / 60_000;
    match (minutes / 60, minutes % 60) {
        (0, 0) => None,
        (0, m) => Some(format!("{m}m")),
        (h, 0) => Some(format!("{h}h")),
        (h, m) => Some(format!("{h}h {m}m")),
    }
}

/// `English · Commentary`: a track's own title only when it says more than its language, codec and channels do.
pub(super) fn track_name(lang: &str, title: &str) -> String {
    const SAID: [&str; 22] = [
        "dts", "hd", "ma", "dts-hd", "truehd", "atmos", "ac3", "eac3", "e-ac-3", "ac-3", "aac", "flac", "pcm", "dolby", "digital", "plus",
        "surround", "stereo", "mono", "5.1", "7.1", "2.0",
    ];
    let title = title.trim();
    let more = title.split_whitespace().any(|w| !w.eq_ignore_ascii_case(lang) && !SAID.iter().any(|s| w.eq_ignore_ascii_case(s)));
    match (lang.is_empty(), more) {
        (true, true) => title.to_owned(),
        (true, false) => "Unknown".to_owned(),
        (false, true) => format!("{lang} · {title}"),
        (false, false) => lang.to_owned(),
    }
}

/// What Info says about what plays: its rows by name, without the empty ones.
fn playing_rows(meta: MetadataView<'_>, said: &Said, ps: &PlaybackSession, model: &HudModel) -> Vec<(&'static str, String)> {
    let mut rows = Vec::new();
    let picture = said.picture();
    if !picture.is_empty() {
        rows.push(("Video", picture.into_owned()));
    }
    if let Some(playing) = meta.playing() {
        let sid = plx_media::route::cur_audio_sid(ps);
        if let Some(track) = playing.audio.iter().find(|t| t.id == sid).or(playing.audio.first()) {
            let (name, sound) = (track_name(&track.lang, &track.title), said.sound_words());
            // the name of a track called "Atmos" says no more than its sound does
            let name = if sound.contains("Atmos") { name.strip_suffix(" · Atmos").unwrap_or(&name) } else { &name };
            rows.push(("Audio", if sound.is_empty() { name.to_owned() } else { format!("{name} · {sound}") }));
        }
        let sub = usize::try_from(model.sub_sel).ok().and_then(|i| playing.subs.get(i));
        rows.push(("Subtitles", sub.map_or_else(|| "Off".to_owned(), |t| track_name(&t.lang, &t.title))));
    }
    // the player is only ever handed the file as it is
    rows.push(("Playback", "Direct play".to_owned()));
    let chapters = meta.playing_chapters();
    if !chapters.is_empty() {
        let i = super::strip::chapter_at_shown(chapters, model);
        rows.push(("Chapter", chapter_name(&chapters[i].title, i)));
    }
    rows
}

/// The name of the chapter that plays, when the title has chapters.
pub fn chapter_now(model: &HudModel, meta: MetadataView<'_>) -> Option<String> {
    let chapters = crate::chapters_panel::chapters(meta);
    let i = super::strip::chapter_at_shown(chapters, model);
    chapters.get(i).map(|c| chapter_name(&c.title, i))
}

fn chapter_name(title: &str, i: usize) -> String {
    match title.trim() {
        "" => format!("Chapter {}", i + 1),
        title => title.to_owned(),
    }
}

/// **Info**: a sheet along the foot over a fade: the title's own words, and beside them what plays.
pub(super) fn draw_info(p: Painter, meta: MetadataView<'_>, said: &Said, ps: &PlaybackSession, model: &HudModel, measure: &dyn Measure) {
    let Some(now) = meta.now_playing() else { return };
    let (eyebrow, title, code) = names(now, said);
    // a film's line is its year
    let first = code.or_else(|| Some(now.ep_title.trim().to_owned()).filter(|year| eyebrow.is_none() && !year.is_empty()));
    let facts = first.into_iter().chain(runtime(now.dur_ms)).collect::<Vec<_>>().join("  ·  ");
    let rows = playing_rows(meta, said, ps, model);
    // the words are laid out twice: once for their height, which the sheet's top hangs on, once to be drawn
    let words = |p: Option<Painter>, top: f32| {
        let mut y = top;
        if let Some(show) = eyebrow {
            if let Some(p) = p {
                text(p, &show.to_uppercase(), LEFT, (y, 28.0), spool::EYEBROW, at(spool::INK, 0.86), EYEBROW_TRACKING);
            }
            y += 28.0 + 8.0;
        }
        y += paragraph(p, title, (LEFT, y, INFO_TITLE_W), 57.0, 2, spool::HEADLINE, spool::INK, TITLE_TRACKING, measure);
        if !facts.is_empty() {
            if let Some(p) = p {
                text(p, &facts, LEFT, (y + 8.0, 32.0), spool::FACTS, at(spool::INK, 0.72), 0.0);
            }
            y += 8.0 + 32.0;
        }
        if !now.summary.trim().is_empty() {
            y += 14.0;
            y += paragraph(p, now.summary.trim(), (LEFT, y, INFO_OVERVIEW_W), 37.0, 4, spool::BODY, at(spool::INK, 0.75), 0.0, measure);
        }
        y - top
    };
    let playing = |p: Option<Painter>, top: f32| {
        if let Some(p) = p {
            text(p, "NOW PLAYING", INFO_PLAYING_X, (top, 24.0), spool::EYEBROW, at(spool::INK, 0.6), EYEBROW_TRACKING);
        }
        let mut y = top + 24.0 + 2.0;
        for (name, value) in &rows {
            y += 8.0;
            if let Some(p) = p {
                text(p, name, INFO_PLAYING_X, (y, 32.0), spool::ROW_NAME, at(spool::INK, 0.6), 0.0);
            }
            y += paragraph(p, value, (INFO_VALUE.0, y, INFO_VALUE.1), 32.0, 2, spool::ROW_VALUE, spool::INK, 0.0, measure);
        }
        y - top
    };
    let top = INFO_FOOT - words(None, 0.0).max(playing(None, 0.0));
    let sheet = Rect::new(SCRIM.x, top - INFO_FADE, SCRIM.w, 1080.0 - top + INFO_FADE);
    shade(p, sheet, [(0.0, 0.0), (40.0, 0.08), (90.0, 0.28), (140.0, 0.55), (180.0, 0.74), (INFO_FADE, 0.82), (sheet.h, 0.92)].into_iter());
    words(Some(p), top);
    playing(Some(p), top);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hud_format::compile::Compiled;
    use crate::player_hud::geometry::{geometry, row_command, row_primary};
    use crate::player_hud::state::{ControlSlot, Controls};

    fn dressed(next: bool, audio: bool, subtitles: bool) -> Compiled {
        let offer = Offer { next, audio, subtitles, back: SECS_10, forward: SECS_30 };
        crate::player_hud::loaded::classic_for_test().dressed(Look::new(offer))
    }

    #[test]
    fn a_picture_without_its_dolby_vision_is_not_called_that() {
        let said = |base_only, bl_compat_id| {
            let mut about = About::default();
            about.words.picture = "4K · Dolby Vision".into();
            about.video.dolby_vision = Some(plx_media::spool::DolbyVision { profile: 8, level: 6, bl_compat_id, enhancement_layer: false, layer: None });
            Said { about: Arc::new(about), base_only, ..Said::default() }.line()
        };
        assert_eq!([said(false, 1), said(true, 1), said(true, 4), said(true, 0)], ["4K · Dolby Vision", "4K · HDR10", "4K · HLG", "4K"]);
    }

    #[test]
    fn an_absent_button_leaves_the_others_their_index_and_the_row_its_right_edge() {
        let slot = ControlSlot::Discs(Controls::NONE);
        let model = HudModel { duration_ns: 1, ..HudModel::default() };
        for (audio, subtitles) in [(true, true), (false, true), (true, false), (false, false)] {
            let hud = dressed(false, audio, subtitles);
            let items = geometry(&hud, 0, slot, true, false).items;
            assert_eq!(items[8].map(|r| r.x + r.w), Some(RIGHT));
            assert_eq!((items[3].is_some(), items[4].is_some(), items[5].is_some()), (false, audio, subtitles));
            assert_eq!(row_command(&hud, 0, slot, &model, 8), Some(HudCommand::Close));
            assert_eq!(row_command(&hud, 0, slot, &model, 4).is_some(), audio);
        }
    }

    #[test]
    fn the_cursor_starts_on_play_even_with_a_next_episode() {
        let slot = ControlSlot::Discs(Controls { previous: true, next: true });
        assert_eq!(row_primary(&dressed(true, true, true), 0, slot, &HudModel { duration_ns: 1, ..HudModel::default() }), 1);
    }

    /// One bar and one row in every state, so opening Chapters moves them and never draws a second one.
    #[test]
    fn chapters_raise_the_controls_and_info_takes_their_place() {
        use crate::hud_format::compile::{Slot, OPEN_CHAPTERS, OPEN_INFO};
        use crate::player_hud::strip::strip_of;
        let hud = dressed(true, true, true);
        let state = |open: u8| hud.states().iter().find(|s| s.key.open == open && s.key.slot == Slot::Discs).unwrap();
        let (compact, chapters, info) = (state(0), state(OPEN_CHAPTERS), state(OPEN_INFO));
        let top = |s: &crate::hud_format::compile::CompiledState, id: &str| s.bands.iter().find(|(band, _)| band == id).map(|(_, r)| r.y);
        for band in ["top", "bar"] {
            assert_eq!(top(chapters, band), top(compact, band).map(|y| y - CHAPTERS_RISE), "{band}");
            assert_eq!(top(info, band), None);
        }
        assert_eq!(top(chapters, "title"), None);
        assert_eq!(strip_of(chapters).map(|geo| geo.web), Some(true));
        assert!(strip_of(compact).is_none() && strip_of(info).is_none());
        assert_eq!(crate::player_hud::geometry::section_buttons(info).count(), 1, "focus has a place to wait in Info");
        assert_eq!(crate::player_hud::geometry::section_command(info, 0), None);
    }

    #[test]
    fn a_track_is_named_by_its_language_and_by_what_its_title_adds() {
        assert_eq!(track_name("English", ""), "English");
        assert_eq!(track_name("English", "English DTS-HD MA 5.1"), "English");
        assert_eq!(track_name("English", "Director's Commentary"), "English · Director's Commentary");
        assert_eq!(track_name("", ""), "Unknown");
    }

    #[test]
    fn a_runtime_is_in_hours_and_minutes() {
        assert_eq!([0, 600_000, 3_600_000, 7_260_000].map(runtime), [None, Some("10m".into()), Some("1h".into()), Some("2h 1m".into())]);
    }

    #[test]
    fn dressing_again_replaces_the_look() {
        assert_eq!(dressed(false, true, true).dressed(Look::new(Offer { next: true, audio: true, subtitles: true, back: SECS_10, forward: SECS_30 })), dressed(true, true, true));
    }

    #[test]
    fn an_episode_line_is_split_and_a_year_is_not_one() {
        assert_eq!(episode("S1 E2 · The Middle One"), Some(("S1:E2".into(), "The Middle One")));
        assert_eq!(episode("S1 E2"), Some(("S1:E2".into(), "")));
        assert_eq!(episode("1999"), None);
        assert_eq!(episode("Six Feet E2 · x"), None);
    }

    /// A daily show has a date for a code, which only the order knows to be one.
    #[test]
    fn the_order_names_an_episode_and_a_line_is_read_only_without_it() {
        let now = NowPlaying { title: "The Show".into(), ep_title: "S1 E2 · Old".into(), ..NowPlaying::default() };
        let said = |episode: &str, code: &str| Said { about: Arc::new(About { episode: episode.into(), code: code.into(), ..About::default() }), ..Said::default() };
        assert_eq!(names(&now, &said("The Name", "12 Dec 2026")), (Some("The Show"), "The Name", Some("12 Dec 2026".into())));
        assert_eq!(names(&now, &said("", "")), (Some("The Show"), "Old", Some("S1:E2".into())));
        assert_eq!(names(&now, &said("", "S1:E2")), (None, "The Show", Some("S1:E2".into())));
    }

    #[test]
    fn stats_stands_between_playback_and_close() {
        let (hud, model) = (dressed(false, true, true), HudModel::default());
        let at = |i| row_command(&hud, 0, ControlSlot::Discs(Controls::NONE), &model, i);
        assert_eq!([at(6), at(7), at(8)], [Some(HudCommand::OpenMore(MorePage::Root)), Some(HudCommand::ToggleStats), Some(HudCommand::Close)]);
    }

    #[test]
    fn narrow_chapters_make_one_bar() {
        let min = 60_000;
        assert_eq!(chapters([0, min, 2 * min].into_iter(), 3 * min * 1_000_000).len(), 3);
        assert_eq!(chapters([0, min, min + 100].into_iter(), 3 * min * 1_000_000), [(0.0, 1.0)]);
    }

    #[test]
    fn the_remaining_clock_uses_only_characters_its_face_has() {
        assert_eq!(remaining(450_000_000_000, Some("11:48\u{202f}PM")), "−7:30 · Ends 11:48 PM");
    }
}
