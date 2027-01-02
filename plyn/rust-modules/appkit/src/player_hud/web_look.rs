//! **Spool's look: the controls of Silo's Apple TV player, drawn here.** What plays at the top left, the clock at the
//! top right, and at the foot the timeline over a row of named buttons, with the chapters looking in from under it.
//! Where each thing stands is in the pixels of a 1920 x 1080 screen, which are that player's own points. It is worn by
//! a compiled package's states (`Compiled::dressed`), Chapters and Info included, so focus, the pointer, the menus and
//! the scrub preview read it as they read any layout; only the paint is this module's. Every edge stands on a whole
//! pixel.
//!
//! The controls are named in the viewer's language ([`super::web_words`]). Info's words are English.

use std::ffi::CString;
use std::num::NonZeroI32;
use std::borrow::Cow;
use std::sync::Arc;

use plx_data::metadata::{MarkerKind, MetadataView, NowPlaying};
use plx_machine::machine::Measure;
use plx_media::player::text_style::{position_lift, size_scale, HudBand, TextStyle, CAPTION_INK_CLEARANCE, CAPTION_LINE_PITCH};
use plx_media::route::PlaybackSession;
use plx_media::spool::{About, Person};
use plx_plex::plex::session::SubtitlePosition;
use plx_ui::icons::{self, Svg};
use plx_ui::screen::ClipScope;
use plx_ui::text_view::TextView;
use plx_ui::theme::{self, spool};
use plx_ui::widgets::resolve_tex_wh_on;
use plx_ui::{Crop, Painter, Rect};

use super::classic::{fmt_time, Knob, Playbar};
use super::command::{HudCommand, MorePage, SeekBy, ShelfKind, TrackTab};
use super::model::HudModel;
use super::web_words::Words;
use crate::hud_format::compile::DrawOp;

/// The web player slides its rows in 110 ms.
pub(super) const WEB_K_SCROLL: f32 = 1200.0;
const LEFT: f32 = 80.0;
const RIGHT: f32 = 1840.0;
/// The top of the block the controls stand in, which captions keep clear of. All of these are where things stand over
/// the chapters that look in; a film without any has its controls [`NO_SHELF`] lower.
pub const TOP: f32 = 752.0;
/// The band the title and the clock stand in. It is no part of what a section opens, so captions do not rise over it.
pub const HEAD: &str = "head";
/// The air between a menu and the captions under it.
const MENU_AIR: f32 = 16.0;

/// Where a menu of the row's stands: over the button at `anchor`, its foot over the timeline, or over two lines of
/// captions as the viewer has them when there are any, which are what the subtitle timing is set by.
pub fn menu_host(anchor: Rect, captions: bool) -> plx_ui::menu::Host {
    let lines = captions.then(|| {
        let style = TextStyle::current();
        (size_scale(style.size), style.edges().boxed.map_or(0.0, |b| b.pad as f32))
    });
    plx_ui::menu::Host::Web { left: anchor.x, foot: menu_foot(anchor.y - ROW.y, lines) }
}

/// The foot of a menu whose row stands `lower` than it does with chapters, over `captions` of this scale and box.
fn menu_foot(lower: f32, captions: Option<(f32, f32)>) -> f32 {
    match captions {
        Some((scale, pad)) => {
            let lines = 2.0 * CAPTION_LINE_PITCH * scale + 2.0 * pad;
            (TOP + lower - CAPTION_INK_CLEARANCE - lines - MENU_AIR).round().max(MENU_LEAST)
        }
        None => TRACK.y - 39.0 + lower,
    }
}

/// While one of the row's menus is open the captions stand on the timeline, whatever height the viewer gave them:
/// higher up is where the menu is.
pub fn under_menu(band: HudBand) -> HudBand {
    band.with_rise(SubtitlePosition::LADDER.map(|p| -position_lift(p).max(0.0)))
}
pub const SCRIM: Rect = Rect { x: 0.0, y: 486.0, w: 1920.0, h: 594.0 };
/// What plays and the clock.
pub const TITLE: Rect = Rect { x: LEFT, y: 60.0, w: RIGHT - LEFT, h: 150.0 };
pub const TRACK: Rect = Rect { x: LEFT, y: 793.0, w: RIGHT - LEFT, h: 8.0 };
pub const GRAB: Rect = Rect { x: LEFT, y: 773.0, w: RIGHT - LEFT, h: 48.0 };
pub const ROW: Rect = Rect { x: LEFT, y: 877.0, w: RIGHT - LEFT, h: 66.0 };
pub const NO_SHELF: f32 = 76.0;

/// How much higher the bar and the row stand while the chapters have the focus.
pub const CHAPTERS_RISE: f32 = 258.0;
pub const SCRIM_RAISED: Rect = Rect { x: 0.0, y: 260.0, w: 1920.0, h: 820.0 };
pub const CHAPTERS: Rect = Rect { x: 0.0, y: 741.0, w: 1920.0, h: 339.0 };
/// The heading over the chapters, while they only look in.
pub const SHELF: Rect = Rect { x: LEFT, y: 963.0, w: RIGHT - LEFT, h: 36.0 };
/// What the heading op's `bind` says.
pub const SHELF_BIND: &str = "shelf.title";
const CARD: Rect = Rect { x: LEFT, y: 761.0, w: 320.0, h: 180.0 };
const CARD_PITCH: f32 = 348.0;
const CARD_RADIUS: f32 = 16.0;
const CARD_RING: f32 = 4.0;
/// the start's pill: its inset from the picture's corner, its height and its padding
const CHIP: (f32, f32, f32) = (12.0, 36.0, 12.0);
const PLAYING_MARK: (f32, f32) = (24.0, 10.0);

/// What the Info op's `bind` says: the sheet, whole.
pub const INFO_BIND: &str = "info.sheet";
/// Info has the margins its cast has.
const INFO_LEFT: f32 = 96.0;
/// Where Info's one stop stands. The sheet's own top follows its words ([`draw_info`]).
pub const INFO: Rect = Rect { x: INFO_LEFT, y: 562.0, w: 1920.0 - 2.0 * INFO_LEFT, h: 478.0 };
/// The foot of Info's words: what stands under them is the cast's place, which is kept.
const INFO_FOOT: f32 = 748.0;
const INFO_FADE: f32 = 220.0;
const INFO_TITLE_W: f32 = 992.0;
const INFO_OVERVIEW_W: f32 = 960.0;
const INFO_PLAYING_X: f32 = 1184.0;
const INFO_VALUE: (f32, f32) = (1344.0, 480.0);

/// what plays: its room, a line of its name, and the line under it
/// The highest a menu's foot goes: under that its rows have no room.
const MENU_LEAST: f32 = 480.0;
const NAME_W: f32 = 1080.0;
const NAME_LINE: f32 = 54.0;
const UNDER_NAME: (f32, f32) = (8.0, 32.0);
/// the clock, when the film ends, and what the file is
const NOW_LINE: (f32, f32) = (58.0, 44.0);
const ENDS_LINE: (f32, f32) = (109.0, 32.0);
const DELIVERED_LINE: (f32, f32) = (147.0, 32.0);
/// the line under the track, from its top
const CLOCK_LINE: (f32, f32) = (31.0, 36.0);
/// between the clock there and the chapter's name
const CLOCK_GAP: f32 = 22.0;
pub(super) const EYEBROW_TRACKING: f32 = 3.0;
pub(super) const TITLE_TRACKING: f32 = -1.0;
const BUTTON_GAP: f32 = 14.0;
/// the least between the buttons and the two at the right end
const SIDES_GAP: f32 = 40.0;
const BUTTON_PAD: f32 = 24.0;
/// a named button's icon, the width it has, and what is between it and the name
const NAMED_ICON: (f32, f32, f32) = (30.0, 32.0, 12.0);
/// an icon alone
const ICON: f32 = 34.0;
/// the skip icons hold a number
const SKIP_ICON: f32 = 44.0;
/// a chapter's tick, wider while scrubbing, and how far it reaches over and under the bar
const TICK: (f32, f32, f32) = (3.0, 4.0, 7.0);
/// the playhead, without the focus and with it
const PUCK: (f32, f32) = (22.0, 42.0);

/// **What the film and the player offer now**: everything the row's layout depends on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Offer {
    pub next: bool,
    pub audio: bool,
    pub subtitles: bool,
    pub back: NonZeroI32,
    pub forward: NonZeroI32,
    /// There are chapters, which look in under the row.
    pub chapters: bool,
}

impl Offer {
    /// The web player's rules: Audio with more than one track, Subtitles with any. The steps are the viewer's, in
    /// nanoseconds; without them 10 s back and 30 s forward.
    pub fn of(meta: MetadataView<'_>, next: bool, back_ns: Option<i64>, forward_ns: Option<i64>) -> Offer {
        let secs = |ns: Option<i64>, or| ns.and_then(|ns| i32::try_from(ns / 1_000_000_000).ok()).filter(|s| *s > 0).and_then(NonZeroI32::new).unwrap_or(or);
        let (audio, subs) = meta.playing().map_or((0, 0), |p| (p.audio.len(), p.subs.len()));
        Offer { next, audio: audio > 1, subtitles: subs > 0, back: secs(back_ns, SECS_10), forward: secs(forward_ns, SECS_30), chapters: !meta.playing_chapters().is_empty() }
    }
}

const SECS_10: NonZeroI32 = NonZeroI32::new(10).unwrap();
const SECS_30: NonZeroI32 = NonZeroI32::new(30).unwrap();

/// The buttons by their place in the row. Close and Stats stand at its right end.
const ACTS: [fn(&Offer) -> Option<HudCommand>; 11] = [
    |o| Some(HudCommand::Seek(SeekBy::Secs(o.back.checked_neg().unwrap_or(o.back)))),
    |_| Some(HudCommand::TogglePlay),
    |o| Some(HudCommand::Seek(SeekBy::Secs(o.forward))),
    |o| o.subtitles.then_some(HudCommand::OpenTracks(TrackTab::Subtitles)),
    |o| o.audio.then_some(HudCommand::OpenTracks(TrackTab::Audio)),
    |_| Some(HudCommand::OpenMore(MorePage::Root)),
    |o| o.next.then_some(HudCommand::Next),
    |_| None, // Replaced by the embedded offer in place().
    |_| Some(HudCommand::ToggleStats),
    |_| Some(HudCommand::Close),
    |_| None, // Scoped title return, independent of the queue.
];
const LEFT_ACTS: usize = 8;
/// Where the names are too long for one row, these go first, one after the other: what its icon says best.
const NAMES_GO: [usize; 7] = [8, 1, 6, 4, 3, 5, 7];

/// One button, placed.
#[derive(Clone, Debug, PartialEq)]
pub struct Button {
    pub act: HudCommand,
    pub rect: Rect,
    /// stands at the left end of the row
    pub left: bool,
    /// has its name beside its icon
    pub named: bool,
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
    pub shelf: Option<(plx_media::route::RouteStartAttempt, ShelfKind)>,
    pub return_offer: Option<(plx_media::route::RouteStartAttempt, u64, Arc<str>)>,
    pub return_label: Option<Arc<str>>,
    said: Said,
    words: Arc<Words>,
    buttons: Vec<Option<Button>>,
    back: String,
    forward: String,
}

impl Look {
    /// Laid out by icons alone, until it is given [names](Self::naming).
    pub fn new(offer: Offer) -> Look {
        Look {
            offer, shelf: None, return_offer: None, return_label: None, said: Said::default(), words: Arc::default(), buttons: place(&offer, None, false, |_| None),
            back: skip_icon(false, offer.back.get()), forward: skip_icon(true, offer.forward.get()),
        }
    }

    /// The buttons with their names, as many as the row has room for.
    pub fn naming(self, words: Arc<Words>, measure: &dyn Measure) -> Look {
        let wide = |s: &str| measure.width_str(s, spool::BUTTON, false).ceil();
        // Fit just the title so languages with a trailing verb keep it. Isolate
        // the title after fitting so truncation never loses the closing mark.
        let return_label: Option<Arc<str>> = self.return_offer.as_ref().map(|(_, _, title)| {
            let prefix = words.return_title.replace("{title}", "");
            let budget = (600.0 - wide(&prefix)).max(80.0);
            let short = measure.fit_line(title, budget, spool::BUTTON, false);
            words.return_title.replacen("{title}", &format!("\u{2068}{}\u{2069}", short.to_string_lossy()), 1).into()
        });
        let name_w = |act: HudCommand| match act {
            // it says the other one after a press, and keeps its place
            HudCommand::TogglePlay => Some(wide(&words.play).max(wide(&words.pause))),
            HudCommand::ReturnTitle => return_label.as_deref().map(wide),
            _ => name(&words, act, false).map(wide),
        };
        let buttons = place(&self.offer, self.shelf.map(|(_, kind)| kind), return_label.is_some(), name_w);
        Look { words, buttons, return_label, ..self }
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

    pub fn words(&self) -> &Arc<Words> {
        &self.words
    }

    /// How much lower everything at the foot stands.
    pub fn drop(&self) -> f32 {
        if self.offer.chapters { 0.0 } else { NO_SHELF }
    }

    /// What captions stay above.
    pub fn top(&self) -> f32 {
        TOP + self.drop()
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
            HudCommand::ReturnTitle => RETURN,
            HudCommand::Shelf(_) => EPISODES,
            HudCommand::Next => UP_NEXT,
            HudCommand::OpenTracks(TrackTab::Audio) => AUDIO,
            HudCommand::OpenTracks(TrackTab::Subtitles) => SUBTITLES,
            HudCommand::ToggleStats => STATS,
            HudCommand::Close => CLOSE,
            _ => TUNE,
        }
    }
}

/// What a button is called. Skipping and Close are icons alone: the number says the one, and every screen has the other.
fn name(words: &Words, act: HudCommand, paused: bool) -> Option<&str> {
    Some(match act {
        HudCommand::TogglePlay if paused => &words.play,
        HudCommand::TogglePlay => &words.pause,
        HudCommand::OpenTracks(TrackTab::Audio) => &words.audio,
        HudCommand::OpenTracks(TrackTab::Subtitles) => &words.subtitles,
        HudCommand::OpenMore(_) => &words.playback,
        HudCommand::Shelf(kind) => words.shelf(kind),
        HudCommand::Next => &words.next,
        HudCommand::ToggleStats => &words.stats,
        _ => return None,
    })
}

/// The row: the buttons from the left margin on, and the last two up to the right one. Names go until it fits.
fn place(offer: &Offer, shelf: Option<ShelfKind>, returning: bool, name_w: impl Fn(HudCommand) -> Option<f32>) -> Vec<Option<Button>> {
    let mut acts = ACTS.map(|act| act(offer));
    // Append only while offered. No existing ordinal changes as the offer expires.
    acts[10] = returning.then_some(HudCommand::ReturnTitle);
    acts[7] = shelf.map(HudCommand::Shelf);
    let mut names = acts.map(|act| act.and_then(&name_w));
    let wide = |name: Option<f32>| name.map_or(ROW.h, |w| 2.0 * BUTTON_PAD + NAMED_ICON.1 + NAMED_ICON.2 + w);
    let needs = |names: &[Option<f32>]| {
        let buttons = acts.iter().zip(names).filter(|(act, _)| act.is_some());
        buttons.clone().map(|(_, name)| wide(*name)).sum::<f32>() + buttons.count().saturating_sub(2) as f32 * BUTTON_GAP + SIDES_GAP
    };
    for i in NAMES_GO {
        if needs(&names) <= ROW.w {
            break;
        }
        names[i] = None;
    }
    let mut x = LEFT;
    let right = (LEFT_ACTS..acts.len()).filter(|&i| acts[i].is_some()).map(|i| wide(names[i]) + BUTTON_GAP).sum::<f32>() - BUTTON_GAP;
    acts.iter().take(if returning { 11 } else { 10 }).enumerate().map(|(i, act)| {
        if i == LEFT_ACTS {
            x = RIGHT - right;
        }
        let (act, w) = ((*act)?, wide(names[i]));
        let rect = Rect::new(x, ROW.y, w, ROW.h);
        x += w + BUTTON_GAP;
        Some(Button { act, rect, left: i < LEFT_ACTS, named: names[i].is_some() })
    }).collect()
}

macro_rules! svg {
    ($($part:literal),+) => { concat!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="none">"#, $($part),+, "</svg>") };
}

// The web player's own glyphs (`TransportGlyph`), in white: the draw tints them.
const RETURN: &str = svg!(r##"<path d="M9 5 3 11l6 6M4 11h10a6 6 0 0 1 6 6v2" fill="none" stroke="#fff" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"/>"##);
const EPISODES: &str = svg!(r##"<path d="M3 5h3m3 0h12M3 12h3m3 0h12M3 19h3m3 0h12" fill="none" stroke="#fff" stroke-width="2.4" stroke-linecap="round"/>"##);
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

/// The shade under what plays and the clock, and `r`, the one under the controls: as tall as it darkens and no taller.
pub(super) fn draw_scrim(p: Painter, r: Rect) {
    // whole behind the clock and the title, so a bright sky leaves them readable, and gone under them
    const UP: [(f32, f32); 3] = [(0.0, 0.66), (170.0, 0.60), (350.0, 0.0)];
    shade(p, Rect::new(0.0, 0.0, 1920.0, UP[2].0), UP.into_iter());
    // darker and steeper with the chapters open
    let open = ((r.h - SCRIM.h) / (SCRIM_RAISED.h - SCRIM.h)).clamp(0.0, 1.0);
    let (ramp, dark) = (463.0 - 53.0 * open, 0.78 + 0.08 * open);
    shade(p, r, [(0.0, 0.0), (ramp.min(r.h), dark)].into_iter());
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

/// `S1 · E2 · The Middle One · 52m`, or a film's year and its length.
fn under_name(now: &NowPlaying, said: &Said) -> String {
    let (show, title, code) = names(now, said);
    let code = code.map(|code| if code.starts_with('S') { code.replacen(":E", " \u{b7} E", 1) } else { code });
    let first = code.or_else(|| Some(now.ep_title.trim().to_owned()).filter(|year| show.is_none() && !year.is_empty()));
    // the title is one thing in its own direction, so an Arabic one leaves the numbers round it where they are
    let rtl = |s: &str| s.chars().any(|c| matches!(c, '\u{590}'..='\u{8ff}' | '\u{fb1d}'..='\u{fdff}' | '\u{fe70}'..='\u{feff}'));
    let title = show.map(|_| if rtl(title) { format!("\u{2068}{title}\u{2069}") } else { title.to_owned() });
    first.into_iter().chain(title).chain(runtime(now.dur_ms)).collect::<Vec<_>>().join(" \u{b7} ")
}

/// At the left the show or the film and a line about it, which make way for an open menu and for Stats. At the right
/// the clock, when the film ends and what the file is.
pub(super) fn draw_title(p: Painter, meta: MetadataView<'_>, look: &Look, model: &HudModel, measure: &dyn Measure) {
    let (said, words) = (look.said(), look.words());
    let right = |s: &str, line, sz, ink| text(p, s, RIGHT - measure.width_str(s, sz, false).round(), line, sz, ink, 0.0);
    // the locale's clock joins its day period with a space of its own kind, which the clock's face has not
    let face = |hm: Option<[i32; 2]>| hm.and_then(|hm| plx_os::i18n::current().time_of_day(hm)).map(|s| s.replace(['\u{202f}', '\u{a0}'], " "));
    if let Some(now) = face(model.wall.and_then(|w| plx_ui::fmt::clock_hm(w.unix_s(), i64::from(w.utc_offset_s)))) {
        right(&now, NOW_LINE, spool::NOW, spool::INK);
    }
    if let Some(ends) = face(model.end_time) {
        right(&words.ends_at(&ends), ENDS_LINE, spool::CARD, at(spool::INK, 0.8));
    }
    let delivered = said.line();
    if !delivered.is_empty() {
        right(&delivered, DELIVERED_LINE, spool::ROW_VALUE, at(spool::INK, 0.7));
    }
    let Some(now) = meta.now_playing().filter(|_| model.menu.is_none() && !model.stats) else { return };
    let (show, title, _) = names(now, said);
    let view = TextView::new(show.unwrap_or(title), spool::HEADLINE, spool::INK).with_measure(measure).leading(NAME_LINE).max_lines(2).tracking(TITLE_TRACKING);
    // the title stands at the left in every language: an Arabic one is set from its right edge, so its block hugs it
    let frame = Rect::new(LEFT, text_top((TITLE.y, NAME_LINE), spool::HEADLINE), NAME_W, 0.0);
    let inset = if view.is_rtl() { (view.ink_span(frame).0 - LEFT).max(0.0).round() } else { 0.0 };
    view.draw(p, Rect { x: frame.x - inset, ..frame });
    let y = TITLE.y + view.line_count(NAME_W) as f32 * NAME_LINE;
    let line = measure.fit_line(&under_name(now, said), NAME_W, spool::CARD, false);
    text(p, &line.to_string_lossy(), LEFT, (y + UNDER_NAME.0, UNDER_NAME.1), spool::CARD, at(spool::INK, 0.82), 0.0);
}

/// Where the chapters start on the bar, as fractions of the film. The first one's start is the bar's own.
fn ticks(starts_ms: impl Iterator<Item = i64>, dur_ns: i64) -> impl Iterator<Item = f32> {
    starts_ms.map(move |ms| (ms as f64 * 1e6 / dur_ns.max(1) as f64) as f32).filter(|f| *f > 0.001 && *f < 0.999)
}

/// Only the timeline and its clocks. No title, buttons, focus or offer receipt.
pub fn draw_timeline(p: Painter, look: &Look, meta: MetadataView<'_>, model: &HudModel,
    (position, duration): (i64, i64), measure: &dyn Measure) {
    let sample = HudModel { playpos_ns: position, duration_ns: duration, intended_ns: None,
        seek_display_ns: -1, scrub_ns: -1, ..*model };
    let bar = Playbar::live(&sample, super::Busy::None, super::geometry::GROUP_ROW, None, 0);
    let track = Rect { y: TRACK.y + look.drop(), ..TRACK };
    shade(p, SCRIM, [(0.0, 0.0), (track.y - SCRIM.y, 0.68)].into_iter());
    draw_bar(p, track, &bar, 0.0, &sample, meta, None, measure);
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_bar(p: Painter, track: Rect, bar: &Playbar, focus: f32, model: &HudModel, meta: MetadataView<'_>, chapter_words: Option<&Words>, measure: &dyn Measure) {
    // Held is the scrub event. Only the ordinary focus change eases.
    let held = bar.knob == Knob::Held;
    let active = held || focus > 0.0;
    let (h, rest): (f32, f32) = if held { (14.0, 0.45) } else { ((track.h + (10.0 - track.h) * focus).round(), 0.22 + 0.10 * focus) };
    let y = track.y + track.h - h;
    let clocks = (track.y + CLOCK_LINE.0, CLOCK_LINE.1);
    let known = bar.dur_ns > 0;
    let frac = |ns: i64| if known { (ns as f64 / bar.dur_ns as f64).clamp(0.0, 1.0) as f32 } else { 0.0 };
    let (played, buffered) = (frac(bar.pos_ns), frac(model.buffered_ns));
    let x = |f: f32| (track.x + f * track.w).round();
    let fill = |from: f32, to: f32, ink: [f32; 4]| {
        let r = Rect::new(x(from), y, x(to) - x(from), h);
        if r.w > 0.0 {
            p.rect(r, (h * 0.5).min(r.w * 0.5), ink, ink, 0.0);
        }
    };
    fill(0.0, 1.0, at(spool::LIFT, rest));
    fill(0.0, played, spool::INK);
    fill(played, buffered, at(spool::LIFT, 0.28));
    // over the played part too, so a marked part stays one after it has passed
    for m in meta.playing_markers().iter().filter(|_| known) {
        let ink = match m.kind {
            MarkerKind::Intro => spool::BAND_INTRO,
            MarkerKind::Recap => spool::BAND_RECAP,
            MarkerKind::Credits => spool::BAND_CREDITS,
        };
        fill(frac(m.start_ms * 1_000_000), frac(m.end_ms * 1_000_000), at(ink, if active { 0.45 } else { 0.34 }));
    }
    if known {
        let w = if held { TICK.1 } else { TICK.0 };
        for f in ticks(meta.playing_chapters().iter().map(|c| c.start_ms), bar.dur_ns) {
            let ink = at(spool::LIFT, 0.85);
            p.rect(Rect::new(x(f) - 1.0, y - TICK.2, w, h + 2.0 * TICK.2), 0.0, ink, ink, 0.0);
        }
        let side = if held { PUCK.1 } else { (PUCK.0 + (PUCK.1 - PUCK.0) * focus).round() };
        let r = Rect::new(x(played) - side * 0.5, y + (h - side) * 0.5, side, side);
        if active {
            p.shadow(r, side * 0.5, 16.0, 4.0, theme::scrim_black(0.6));
        }
        p.rect(r, side * 0.5, spool::INK, spool::INK, 0.0);
    }
    let elapsed = fmt_time(bar.pos_ns, false);
    text(p, &elapsed, LEFT, clocks, spool::CLOCK, spool::INK, 0.0);
    let mut end = RIGHT;
    let left_ns = bar.dur_ns - bar.pos_ns;
    if known && left_ns > 0 {
        let left = format!("\u{2212}{}", fmt_time(left_ns, false));
        end -= measure.width_str(&left, spool::CLOCK, false).round();
        text(p, &left, end, clocks, spool::CLOCK, spool::INK, 0.0);
    }
    if let Some(name) = chapter_words.and_then(|words| chapter_named(model, meta, words)) {
        let x = LEFT + measure.width_str(&elapsed, spool::CLOCK, false).round() + CLOCK_GAP;
        text(p, &measure.fit_line(&name, end - CLOCK_GAP - x, spool::CARD, false).to_string_lossy(), x, clocks, spool::CARD, at(spool::INK, 0.76), 0.0);
    }
}

pub(super) fn draw_button(p: Painter, look: &Look, i: usize, r: Rect, (focus, picker): (f32, f32), model: &HudModel, measure: &dyn Measure) {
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
    let rest = mix(theme::scrim_black(0.42), at(spool::LIFT, 0.26), lit);
    let ground = mix(rest, spool::INK, focus);
    if focus > 0.0 {
        p.shadow(r, radius, 20.0, 10.0, theme::scrim_black(0.38 * focus));
    }
    p.rect(r, radius, ground, ground, 0.0);
    if focus < 1.0 {
        p.rring(r, radius, 2.0, at(spool::LIFT, 0.20 * (1.0 - focus)));
    }
    let icon = |side: f32, middle: f32| {
        let at = Rect::new((middle - side * 0.5).round(), (r.y + (r.h - side) * 0.5).round(), side, side);
        icons::draw_svg(p, Svg::new(look.icon(b.act, model.paused)), at, ink);
    };
    let label = match b.act {
        HudCommand::ReturnTitle => look.return_label.as_deref(),
        _ => name(&look.words, b.act, model.paused),
    };
    match label.filter(|_| b.named) {
        Some(name) => {
            let (side, room, gap) = NAMED_ICON;
            let w = room + gap + measure.width_str(name, spool::BUTTON, false).ceil();
            let x = r.x + ((r.w - w) * 0.5).round();
            icon(side, x + room * 0.5);
            text(p, name, x + room + gap, (r.y, r.h), spool::BUTTON, ink, 0.0);
        }
        None => icon(if matches!(b.act, HudCommand::Seek(_)) { SKIP_ICON } else { ICON }, r.x + r.w * 0.5),
    }
}

/// The heading over the chapters and, while the row has the focus, the top of their pictures: the same ones at the same
/// places the open strip has them, so that opening it only raises them.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_shelf(p: Painter, heading: Rect, open: bool, meta: MetadataView<'_>, ps: &PlaybackSession, model: &HudModel, words: &Words, measure: &dyn Measure) {
    // a menu and a scrub have the foot of the screen to themselves
    if model.menu.is_some() || model.scrub_ns >= 0 {
        return;
    }
    text(p, &words.chapters, LEFT, (heading.y, heading.h), spool::NAME, spool::INK, 0.0);
    if open {
        return;
    }
    let chapters = meta.playing_chapters();
    let sid = plx_media::route::item_sid(plx_media::route::cur_sid(ps)).raw();
    let current = super::strip::chapter_at_shown(chapters, model);
    let row = chapters.len() as f32 * CARD_PITCH - (CARD_PITCH - CARD.w);
    let scrolled = (current as f32 * CARD_PITCH + CARD.x + CARD.w * 0.5 - 960.0).min(row - (RIGHT - LEFT)).max(0.0).round();
    for (i, chapter) in chapters.iter().enumerate() {
        let card = Rect { x: CARD.x + i as f32 * CARD_PITCH - scrolled, y: CARD.y + CHAPTERS_RISE, ..CARD };
        if card.x + card.w > 0.0 && card.x < 1920.0 {
            let name = words.chapter_name(&chapter.title, i);
            draw_chapter(p, card, &ChapterCard { number: i + 1, name: &name, start_ms: chapter.start_ms, picture: (sid, &chapter.thumb) }, false, i == current, measure);
        }
    }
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
    rows.extend(chapter_now(model, meta).map(|name| ("Chapter", name)));
    rows
}

/// The name of the chapter that plays, when the title has chapters.
pub fn chapter_now(model: &HudModel, meta: MetadataView<'_>) -> Option<String> {
    chapter_named(model, meta, &super::web_words::now())
}

fn chapter_named(model: &HudModel, meta: MetadataView<'_>, words: &Words) -> Option<String> {
    let chapters = crate::chapters_panel::chapters(meta);
    let i = super::strip::chapter_at_shown(chapters, model);
    chapters.get(i).map(|c| words.chapter_name(&c.title, i))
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
                text(p, &show.to_uppercase(), INFO_LEFT, (y, 28.0), spool::EYEBROW, at(spool::INK, 0.86), EYEBROW_TRACKING);
            }
            y += 28.0 + 8.0;
        }
        y += paragraph(p, title, (INFO_LEFT, y, INFO_TITLE_W), 57.0, 2, spool::HEADLINE, spool::INK, TITLE_TRACKING, measure);
        if !facts.is_empty() {
            if let Some(p) = p {
                text(p, &facts, INFO_LEFT, (y + 8.0, 32.0), spool::FACTS, at(spool::INK, 0.72), 0.0);
            }
            y += 8.0 + 32.0;
        }
        if !now.summary.trim().is_empty() {
            y += 14.0;
            y += paragraph(p, now.summary.trim(), (INFO_LEFT, y, INFO_OVERVIEW_W), 37.0, 4, spool::BODY, at(spool::INK, 0.75), 0.0, measure);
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
        crate::player_hud::loaded::classic_for_test().dressed(Look::new(offer(next, audio, subtitles)))
    }

    fn offer(next: bool, audio: bool, subtitles: bool) -> Offer {
        Offer { next, audio, subtitles, back: SECS_10, forward: SECS_30, chapters: true }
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
            assert_eq!(items[9].map(|r| r.x + r.w), Some(RIGHT));
            // Silo's order: Subtitles, Audio, Playback, Next episode
            assert_eq!((items[3].is_some(), items[4].is_some(), items[6].is_some()), (subtitles, audio, false));
            assert_eq!(row_command(&hud, 0, slot, &model, 9), Some(HudCommand::Close));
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
        // it has the top of the screen to itself, where the pictures never come
        assert_eq!(top(chapters, HEAD), top(compact, HEAD));
        assert_eq!(top(info, HEAD), None);
        // captions stay as far above the raised bar as above the one at rest, not above the title
        assert_eq!(plx_ui::consts::SCR_H - chapters.open_height(), TOP - CHAPTERS_RISE);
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
        assert_eq!(dressed(false, true, true).dressed(Look::new(offer(true, true, true))), dressed(true, true, true));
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
        assert_eq!([at(5), at(8), at(9)], [Some(HudCommand::OpenMore(MorePage::Root)), Some(HudCommand::ToggleStats), Some(HudCommand::Close)]);
    }

    /// The bar is one, however close two chapters stand: each has its tick, but for the start of the film.
    /// Two lines of captions, as large as they come, have room between the menu and the bar, and the menu above them.
    #[test]
    fn a_menu_leaves_the_captions_under_it_their_room() {
        for lower in [0.0, NO_SHELF] {
            // the smallest and the largest size there are, and a box round them
            for (px, pad) in [(28.0, 0.0), (36.0, 20.0), (65.0, 0.0), (65.0, 20.0)] {
                let (scale, foot) = (px / 36.0, menu_foot(lower, Some((px / 36.0, pad))));
                let lines = TOP + lower - 12.0 - 2.0 * 48.0 * scale - 2.0 * pad;
                assert!(foot + MENU_AIR - 1.0 <= lines && foot >= MENU_LEAST, "{px} {pad} {foot}");
            }
            assert_eq!(menu_foot(lower, None), 754.0 + lower, "without captions it stands on the timeline");
        }
        // whatever height the viewer gave them, under a menu they end where the lowest do
        let band = HudBand::from_controls_top(TOP);
        for p in SubtitlePosition::LADDER {
            assert_eq!(band.rest_limit(p) - under_menu(band).rise_for(p), band.ceil_y, "{p:?}");
        }
    }

    #[test]
    fn every_chapter_but_the_first_has_a_tick() {
        let min = 60_000;
        assert_eq!(ticks([0, min, 2 * min].into_iter(), 4 * min * 1_000_000).collect::<Vec<_>>(), [0.25, 0.5]);
        assert_eq!(ticks([0, min, min + 100].into_iter(), 3 * min * 1_000_000).count(), 2);
        assert_eq!(ticks([0].into_iter(), 0).count(), 0);
    }

    #[test]
    fn the_line_under_the_name_says_what_plays_and_how_long() {
        let now = |ep_title: &str, dur_ms| NowPlaying { title: "The Show".into(), ep_title: ep_title.into(), dur_ms, ..NowPlaying::default() };
        let said = Said::default();
        assert_eq!(under_name(&now("S1 E2 \u{b7} The Middle One", 3_120_000), &said), "S1 \u{b7} E2 \u{b7} The Middle One \u{b7} 52m");
        assert_eq!(under_name(&now("1999", 7_260_000), &said), "1999 \u{b7} 2h 1m");
        assert_eq!(under_name(&now("", 0), &said), "");
        assert_eq!(under_name(&now("S1 E2 \u{b7} الرحلة", 120_000), &said), "S1 \u{b7} E2 \u{b7} \u{2068}الرحلة\u{2069} \u{b7} 2m");
    }

    /// Without chapters nothing looks in under the row, and everything at the foot stands lower, the captions too.
    #[test]
    fn a_film_without_chapters_has_its_controls_lower() {
        let with = dressed(true, true, true);
        let without = crate::player_hud::loaded::classic_for_test().dressed(Look::new(Offer { chapters: false, ..offer(true, true, true) }));
        let bar = |hud: &Compiled| hud.states().iter().find(|s| s.key.open == 0 && s.key.slot == crate::hud_format::compile::Slot::Discs).unwrap().playbar.unwrap().track.y;
        assert_eq!(bar(&without), bar(&with) + NO_SHELF);
        assert_eq!(without.band().controls_top_y, with.band().controls_top_y + NO_SHELF);
    }

    /// Whatever the language calls them, all ten stand in the row, apart, inside the margins. What goes is a name.
    #[test]
    fn the_row_fits_however_long_the_names_are() {
        for letters in 0..60usize {
            let w = (letters * 15) as f32;
            let buttons = place(&offer(true, true, true), Some(ShelfKind::Episodes), false, |act| name(&Words::default(), act, false).map(|_| w));
            let placed: Vec<&Button> = buttons.iter().flatten().collect();
            assert_eq!(placed.len(), 10);
            assert!(placed[0].rect.x == LEFT && placed[9].rect.x + placed[9].rect.w == RIGHT, "{letters}");
            assert!(placed.windows(2).all(|p| p[0].rect.x + p[0].rect.w + BUTTON_GAP <= p[1].rect.x), "{letters}");
        }
    }

    #[test]
    fn the_shelf_button_names_the_offered_kind_and_keeps_its_slot() {
        let words = Words::default();
        for (kind, label, action) in [(ShelfKind::Episodes, "Episodes", "episodes"), (ShelfKind::OnDeck, "On Deck", "on_deck")] {
            let buttons = place(&offer(false, true, true), Some(kind), false, |_| None);
            let button = buttons[7].as_ref().unwrap();
            assert_eq!(button.act.a11y_word(), action);
            assert_eq!(name(&words, button.act, false), Some(label));
            assert!(buttons[6].is_none());
        }
        assert!(place(&offer(true, true, true), None, false, |_| None)[7].is_none());
    }

    #[test]
    fn title_return_keeps_existing_controls_and_fits_a_full_row() {
        let offer = offer(true, true, true);
        let words = Words::default();
        let row = place(&offer, Some(ShelfKind::OnDeck), true, |act| {
            (act == HudCommand::ReturnTitle || name(&words, act, false).is_some()).then_some(600.0)
        });
        assert_eq!(row[7].as_ref().unwrap().act, HudCommand::Shelf(ShelfKind::OnDeck));
        assert_eq!(row[9].as_ref().unwrap().act, HudCommand::Close);
        let button = row[10].as_ref().unwrap();
        assert_eq!(button.act.a11y_word(), "return_title");
        assert!(button.named);
        assert_eq!(button.rect.x + button.rect.w, RIGHT);
        let buttons: Vec<_> = row.iter().flatten().collect();
        assert_eq!(buttons.len(), 11);
        assert!(buttons.windows(2).all(|p| p[0].rect.x + p[0].rect.w < p[1].rect.x));
    }

    /// English keeps all its names, and a press of Play does not move the others.
    #[test]
    fn every_name_is_there_in_english() {
        use plx_base::fontcov::advances::ShippedMeasure;
        /// The shipped face at a code's pixels, and bold, which is no narrower than its weight.
        struct AtPixels;
        impl Measure for AtPixels {
            fn width(&self, s: &std::ffi::CStr, sz: i32, _: bool) -> f32 {
                ShippedMeasure.width(s, plx_gfx::text::fit::px(sz), true)
            }
            fn cap_h(&self, sz: i32) -> f32 {
                ShippedMeasure.cap_h(plx_gfx::text::fit::px(sz))
            }
            fn line_h(&self, sz: i32) -> f32 {
                ShippedMeasure.line_h(plx_gfx::text::fit::px(sz))
            }
        }
        let look = Look::new(offer(true, true, true)).naming(Arc::default(), &AtPixels);
        let named: Vec<bool> = look.buttons().iter().flatten().map(|b| b.named).collect();
        assert_eq!(named, [false, true, false, true, true, true, true, true, false]);
        assert!(name(look.words(), HudCommand::TogglePlay, true) != name(look.words(), HudCommand::TogglePlay, false));
    }
}
