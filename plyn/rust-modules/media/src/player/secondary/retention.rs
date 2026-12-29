//! Upper preferences live only for this open film. The host owns durable identities.
use super::{Adjustment, Pick, TextStyle};
use crate::route::silo;
use plx_plex::plex::session::{SubtitleBackground, SubtitleEdge, SubtitleFont, SubtitleSize, SubtitleTone};
use spool_handoff::{Order, SecondaryBackground, SecondaryColor, SecondaryEdge, SecondaryFont, SecondarySize, SecondaryStyle};
use std::collections::BTreeMap;

fn decode(style: SecondaryStyle) -> TextStyle {
    TextStyle {
        size: match style.size {
            SecondarySize::Small => SubtitleSize::Small,
            SecondarySize::Medium => SubtitleSize::Medium,
            SecondarySize::Large => SubtitleSize::Large,
            SecondarySize::ExtraLarge => SubtitleSize::ExtraLarge,
            SecondarySize::Huge => SubtitleSize::Huge,
        },
        tone: match style.color {
            SecondaryColor::White => SubtitleTone::White,
            SecondaryColor::Yellow => SubtitleTone::Yellow,
        },
        font: match style.font {
            SecondaryFont::Inter => SubtitleFont::Inter,
            SecondaryFont::LgDisplay => SubtitleFont::LgDisplay,
            SecondaryFont::Arimo => SubtitleFont::Arimo,
        },
        edge: match style.edge {
            SecondaryEdge::None => SubtitleEdge::None,
            SecondaryEdge::Outline => SubtitleEdge::Outline,
            SecondaryEdge::ThickOutline => SubtitleEdge::ThickOutline,
            SecondaryEdge::DropShadow => SubtitleEdge::DropShadow,
            SecondaryEdge::OutlineShadow => SubtitleEdge::OutlineShadow,
        },
        background: match style.background {
            SecondaryBackground::Off => SubtitleBackground::Off,
            SecondaryBackground::Translucent => SubtitleBackground::Translucent,
            SecondaryBackground::Solid => SubtitleBackground::Solid,
        },
        ..TextStyle::default()
    }
}

pub(super) fn encode(style: TextStyle) -> Option<SecondaryStyle> {
    if style.position != TextStyle::default().position || style.look.is_some() { return None }
    Some(SecondaryStyle {
        size: match style.size {
            SubtitleSize::Small => SecondarySize::Small,
            SubtitleSize::Medium => SecondarySize::Medium,
            SubtitleSize::Large => SecondarySize::Large,
            SubtitleSize::ExtraLarge => SecondarySize::ExtraLarge,
            SubtitleSize::Huge => SecondarySize::Huge,
            _ => return None,
        },
        color: match style.tone {
            SubtitleTone::White => SecondaryColor::White,
            SubtitleTone::Yellow => SecondaryColor::Yellow,
            _ => return None,
        },
        font: match style.font {
            SubtitleFont::Inter => SecondaryFont::Inter,
            SubtitleFont::LgDisplay => SecondaryFont::LgDisplay,
            SubtitleFont::Arimo => SecondaryFont::Arimo,
        },
        edge: match style.edge {
            SubtitleEdge::None => SecondaryEdge::None,
            SubtitleEdge::Outline => SecondaryEdge::Outline,
            SubtitleEdge::ThickOutline => SecondaryEdge::ThickOutline,
            SubtitleEdge::DropShadow => SecondaryEdge::DropShadow,
            SubtitleEdge::OutlineShadow => SecondaryEdge::OutlineShadow,
        },
        background: match style.background {
            SubtitleBackground::Off => SecondaryBackground::Off,
            SubtitleBackground::Translucent => SecondaryBackground::Translucent,
            SubtitleBackground::Solid => SecondaryBackground::Solid,
        },
    })
}

#[derive(Default)]
pub(super) struct Retained {
    order: String,
    style: TextStyle,
    // At most one entry per validated candidate, never per incoming map key.
    tracks: BTreeMap<i64, (String, i32)>,
}

fn local_id(name: &str) -> bool {
    name.strip_prefix('s').is_some_and(|n| !n.is_empty() && n.len() <= 20
        && (n == "0" || !n.starts_with('0')) && n.bytes().all(|b| b.is_ascii_digit())
        && n.parse::<u64>().is_ok())
}

impl Retained {
    pub(super) fn new(order: &Order, candidates: &[usize]) -> Self {
        let settings = order.secondary_settings.as_ref();
        let style = settings.and_then(|s| s.style).map(decode).unwrap_or_default();
        let mut tracks = BTreeMap::new();
        // Candidate validation has already rejected duplicate IDs and links.
        for &place in candidates {
            let Some(track) = order.subtitles.get(place) else { continue };
            if !local_id(&track.id) { continue }
            let delay = settings.and_then(|s| s.offsets_ms.get(&track.id)).copied()
                .filter(|ms| (-60_000..=60_000).contains(ms)).unwrap_or(0);
            tracks.insert(silo::subtitle_id(place), (track.id.clone(), delay));
        }
        Self { order: order.id.clone(), style, tracks }
    }

    pub(super) fn seed(&self, pick: &Pick) -> Option<(TextStyle, i32)> {
        if self.order != pick.order { return None }
        Some((self.style, self.tracks.get(&pick.stream)?.1))
    }

    pub(super) fn record(&mut self, pick: &Pick, next: Adjustment) -> bool {
        if self.order != pick.order { return false }
        let Some((_, delay)) = self.tracks.get_mut(&pick.stream) else { return false };
        *delay = next.delay_ms;
        self.style = next.style;
        true
    }

    pub(super) fn matches(&self, pick: &Pick, name: &str) -> bool {
        self.order == pick.order && self.tracks.get(&pick.stream).is_some_and(|(id, _)| id == name)
    }
}

// One coalescing slot per selection. Never infer that changing a font
// means the viewer also reset the current file's offset, or vice versa.
#[derive(Clone, Copy, Default)]
pub(super) struct Edit {
    pub generation: u64,
    pub delay_ms: Option<i32>,
    pub style: Option<SecondaryStyle>,
}

impl Edit {
    pub(super) fn event(self, order: &str, first: &str, second: &str) -> spool_handoff::Event {
        spool_handoff::Event::SecondaryAdjustment {
            order_id: order.into(), subtitle: first.into(), secondary_subtitle: second.into(),
            delay_ms: self.delay_ms, style: self.style,
        }
    }

    pub(super) fn merge(&mut self, old: Adjustment, next: Adjustment, style: SecondaryStyle) {
        if self.generation != next.generation {
            *self = Self { generation: next.generation, ..Self::default() };
        }
        if old.delay_ms != next.delay_ms { self.delay_ms = Some(next.delay_ms); }
        if old.style != next.style { self.style = Some(style); }
    }
}
