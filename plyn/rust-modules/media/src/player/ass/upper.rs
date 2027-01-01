//! A second text track must never change the primary mailbox's selection.
//! Its one worker owns this renderer, including destruction of native state.
use super::{mailbox, Engine, Frame, Job, Key, Origin, RenderScale, Source};
use crate::player::{ass_timing::Validity, text_ass::TextScript, text_style::{self, TextStyle}};
use std::sync::Arc;

#[derive(Default)]
pub(in crate::player) struct UpperRenderer(Engine, Option<(u64, u64)>);

impl UpperRenderer {
    pub(in crate::player) fn render(&mut self, script: &TextScript, style: TextStyle, now_ms: i64)
        -> (Arc<Frame>, Validity)
    {
        let source = self.0.source.as_ref().filter(|s| s.origin == Origin::Text(style)).cloned()
            .unwrap_or_else(|| Arc::new(Source {
                id: super::next_source_id(),
                revision: 1,
                origin: Origin::Text(style),
                content: super::Content::Script {
                    bytes: Arc::from(script.assemble(&style).into_bytes()),
                    fonts: Default::default(),
                },
            }));
        self.draw(source, now_ms)
    }

    pub(in crate::player) fn embedded(&mut self, input: &Source, style: TextStyle, now_ms: i64)
        -> Option<(Arc<Frame>, Validity)>
    {
        let super::Content::Embedded { events, .. } = &input.content else { return None };
        if !input.origin.is_text() { return None }
        let stamp = (input.id, input.revision);
        let old = self.0.source.as_ref().filter(|s| s.origin == Origin::Text(style));
        if let Some(held) = old.filter(|_| self.1 == Some(stamp)).cloned() {
            return Some(self.draw(held, now_ms));
        }
        let header = match old.map(|s| &s.content) {
            Some(super::Content::Embedded { header, .. }) => header.clone(),
            _ => crate::player::text_ass::aligned_header(&style, true).into_bytes().into(),
        };
        // Preserve the append path for new packets. A seek or style change
        // gets a fresh renderer identity even if the input revision repeats.
        let id = old.filter(|_| self.1.is_some_and(|(id, _)| id == input.id))
            .map_or_else(super::next_source_id, |s| s.id);
        self.1 = Some(stamp);
        Some(self.draw(Arc::new(Source {
            id, revision: input.revision, origin: Origin::Text(style),
            content: super::Content::Embedded { header, events: events.clone(), fonts: Default::default() },
        }), now_ms))
    }

    fn draw(&mut self, source: Arc<Source>, now_ms: i64) -> (Arc<Frame>, Validity) {
        let (width, height) = (text_style::SCR_W as i32, text_style::SCR_H as i32);
        let rendered = self.0.render(&Job {
            kind: mailbox::Kind::Normal,
            key: Key {
                epoch: source.id, source_id: source.id, revision: source.revision,
                width, height, storage_width: width, storage_height: height,
            },
            now_ms, seq: 1, source, queued: None, reference: None, scale: RenderScale::Full,
        });
        (rendered.frame, rendered.validity)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::player::text_ass::{upper_script, TextDialect};

    #[test]
    fn embedded_upper_keeps_style_names_and_forces_the_upper_band() {
        let style = TextStyle::default();
        let upper = crate::player::text_ass::aligned_header(&style, true);
        let normal = crate::player::text_ass::header(&style);
        let rows = |text: &str| text.lines().filter(|l| l.starts_with("Style: "))
            .map(|l| l.split(',').map(str::to_owned).collect::<Vec<_>>()).collect::<Vec<_>>();
        let base = rows(&normal);
        let raised = rows(&upper);
        assert_eq!(raised.len(), 9);
        for (a, b) in base.iter().zip(&raised) {
            assert_eq!(a[..18], b[..18]);
            assert_eq!(b[18], "8");
            assert_eq!(b[21], text_style::TOP_MARGIN_V.round().to_string());
        }
        assert_eq!(base[0][18], "2");
    }

    #[test]
    #[ignore = "requires the pinned native host libass artifact and packaged fonts"]
    fn embedded_upper_native_uses_absolute_times_and_independent_style() {
        use crate::player::{ass, text_ass};
        let style = TextStyle::default();
        let packet = text_ass::event_payload(0, 1, "Upper");
        let input = Source {
            id: ass::next_source_id(), revision: 1, origin: Origin::Text(style),
            content: ass::Content::Embedded {
                header: text_ass::header(&style).into_bytes().into(), fonts: Default::default(),
                events: vec![ass::Event { start_ms: 1003, duration_ms: 1004, payload: packet.into_bytes().into() }].into(),
            },
        };
        let mut renderer = UpperRenderer::default();
        for (at, visible) in [(1002, false), (1003, true), (2007, false), (1500, true)] {
            let (frame, _) = renderer.embedded(&input, style, at).unwrap();
            assert!(frame.error.is_none());
            assert_eq!(!frame.rects.is_empty(), visible);
            assert!(frame.rects.iter().all(|r| frame.output_edges(r).3 < text_style::SCR_H * 0.5));
        }
        let yellow = TextStyle { tone: plx_plex::plex::session::SubtitleTone::Yellow, ..style };
        let (frame, _) = renderer.embedded(&input, yellow, 1500).unwrap();
        assert!(frame.error.is_none() && frame.rects.iter().any(|r| r.rgba.chunks_exact(4)
            .any(|c| c[0] > 180 && c[1] > 180 && c[2] < 100)));
        assert_eq!(input.origin, Origin::Text(style));
    }

    #[test]
    #[ignore = "requires the pinned native host libass artifact and packaged fonts"]
    fn secondary_native_text_seeks_back_and_clears_at_the_cue_end() {
        let script = upper_script("1\n00:00:01,000 --> 00:00:02,000\nSecond\n", TextDialect::Srt);
        let style = TextStyle::default();
        let mut renderer = UpperRenderer::default();
        let (first, span) = renderer.render(&script, style, 1000);
        assert!(first.error.is_none() && !first.rects.is_empty());
        assert!(span.contains(1999) && !span.contains(2000));
        assert!(first.rects.iter().all(|r| first.output_edges(r).3 < text_style::SCR_H * 0.5));
        let (end, _) = renderer.render(&script, style, 2000);
        assert!(end.error.is_none() && end.rects.is_empty());
        let (back, _) = renderer.render(&script, style, 1200);
        assert!(back.error.is_none() && !back.rects.is_empty());
    }
}
