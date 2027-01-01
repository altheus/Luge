//! Absolute, append-only primary text for one live intent. The caller owns
//! selection, clock, offset and lifetime. No cue text leaves this timeline
//! except in the renderer's immutable packets.
use super::{ass, ass_script, ass_source, text_ass, text_style};
use std::collections::BTreeSet;
use std::sync::Arc;

const MAX_CUES: usize = 16_384;
const MAX_TEXT: usize = 2 * 1024 * 1024;
const MAX_CUE: usize = 8192;
// The collector may release its entire early queue on attachment.
const MAX_BATCH_CUES: usize = 32 * 256;
const MAX_BATCH_TEXT: usize = 256 * 1024;
const MS_LIMIT: u64 = 1 << 53; // exclusive, matching the collector's exact millisecond range
type Cue = (u64, u64, Box<str>);

#[derive(Default)]
pub struct LiveText {
    seen: BTreeSet<Cue>,
    raw_bytes: usize,
    log: ass::EventLog,
    published: Option<Arc<ass::Source>>,
}

impl LiveText {
    pub(crate) fn has_cues(&self) -> bool { self.log.len() != 0 }

    /// True for a valid nonempty batch, including a duplicate-only replay.
    /// False leaves the entire timeline and its published identity untouched.
    /// An attachment can combine several collector frames in one call.
    pub fn append(&mut self, cues: impl IntoIterator<Item = (u64, u64, String)>) -> bool {
        let mut fresh = BTreeSet::new();
        let mut bytes = self.raw_bytes;
        let mut input_bytes = 0;
        for (i, (start, end, text)) in cues.into_iter().enumerate() {
            if i >= MAX_BATCH_CUES || start >= end || end >= MS_LIMIT || text.len() > MAX_CUE {
                return false;
            }
            input_bytes += text.len();
            if input_bytes > MAX_BATCH_TEXT || text.trim().is_empty()
                || text.chars().any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
            {
                return false;
            }

            // Do not retain oversized spare capacity from the producer.
            let cue = (start, end, text.into_boxed_str());
            if self.seen.contains(&cue) || fresh.contains(&cue) { continue }
            bytes += cue.2.len();
            if bytes > MAX_TEXT || self.seen.len() + fresh.len() >= MAX_CUES { return false }
            fresh.insert(cue);
        }
        if input_bytes == 0 { return false }
        if fresh.is_empty() { return true }

        // Stable ReadOrder is arrival order across batches, chronological
        // inside a batch. ASS uses each event's absolute span, not this order,
        // to decide visibility. A late batch never renumbers earlier packets.
        let mut packets = Vec::with_capacity(fresh.len());
        let mut encoded = self.log.bytes();
        for (start, end, text) in &fresh {
            let order = (self.log.len() + packets.len()) as u32;
            let body = literal(text);
            let payload = text_ass::event_payload(order, text_ass::DEFAULT_ALIGN, &body);
            encoded += payload.len();
            if payload.len() > ass_source::MAX_PACKET_BYTES
                || encoded > ass_script::WINDOW_BYTES - ass_source::MAX_HEADER_BYTES
            {
                return false;
            }
            packets.push(ass::Event {
                start_ms: *start as i64,
                duration_ms: (*end - *start) as i64,
                payload: Arc::from(payload.into_bytes()),
            });
        }
        // All fallible checks precede mutation. Inserting individually avoids
        // merging the entire existing index for each small incoming batch.
        for key in fresh { self.seen.insert(key); }
        for packet in packets { self.log.push(packet); }
        self.raw_bytes = bytes;
        true
    }

    /// The common unchanged frame costs one Arc clone. The log shares
    /// immutable chunks with all outstanding snapshots, including on restyle.
    pub fn source(&mut self, style: text_style::TextStyle) -> Option<Arc<ass::Source>> {
        if !self.has_cues() { return None }
        let origin = ass::Origin::Text(style);
        let mut header = None;
        let mut snapshot = None;
        let (id, revision) = if let Some(old) = &self.published {
            let ass::Content::Embedded { header: existing, events, .. } = &old.content else {
                unreachable!("live text only publishes embedded packets")
            };
            if old.origin == origin {
                if events.len() == self.log.len() { return Some(old.clone()) }
                header = Some(existing.clone());
            } else if events.len() == self.log.len() {
                snapshot = Some(events.clone());
            }
            (old.id, old.revision.checked_add(1)?)
        } else {
            (ass::next_source_id(), 1)
        };
        let header = header.unwrap_or_else(|| Arc::from(text_ass::header(&style).into_bytes()));
        if header.len() > ass_source::MAX_HEADER_BYTES { return None }
        let source = Arc::new(ass::Source {
            id, revision, origin,
            content: ass::Content::Embedded {
                header, events: snapshot.unwrap_or_else(|| self.log.snapshot()), fonts: Default::default(),
            },
        });
        self.published = Some(source.clone());
        Some(source)
    }
}

// text_ass::convert parses authored overrides even in Plain. Use only its
// literal escaping convention. No HTML, entity, ASS or timestamp parsing.
fn literal(text: &str) -> String {
    let mut body = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' | '\n' => {
                if c == '\r' && chars.peek() == Some(&'\n') { chars.next(); }
                body.push_str("\\N");
            }
            '{' | '}' => {
                body.push('\\');
                body.push(c);
            }
            '\\' => {
                body.push('\\');
                if matches!(chars.peek(), Some('N' | 'n' | 'h' | '{' | '}')) {
                    body.push('\u{200B}');
                }
            }
            _ => body.push(c),
        }
    }
    body
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::text_style::TextStyle;

    fn events(source: &ass::Source) -> &ass::Events {
        let ass::Content::Embedded { events, .. } = &source.content else { panic!() };
        events
    }

    #[test]
    fn late_packets_keep_exact_spans_read_order_and_old_snapshots() {
        let mut live = LiveText::default();
        let style = TextStyle::default();
        assert!(live.source(style).is_none());
        let late = (69_251, 71_253, "late".to_owned());
        assert!(live.append([late.clone(), late.clone()]));
        let first = live.source(style).unwrap();
        assert!(live.append([late.clone()]));
        assert!(Arc::ptr_eq(&first, &live.source(style).unwrap()));
        assert!(live.append([late, (69_251, 71_253, "other".into()), (3, 4, "early".into())]));
        let next = live.source(style).unwrap();
        assert_eq!(next.id, first.id);
        assert_eq!(next.revision, first.revision + 1);
        assert_eq!(events(&first).len(), 1);
        let append = events(&next).appended_to(events(&first)).unwrap();
        assert_eq!(append.from_seq, 1);
        assert_eq!(append.prune_before_ms, None);
        let spans = events(&next).iter().map(|e| (e.start_ms, e.end_ms())).collect::<Vec<_>>();
        assert_eq!(spans, [(69_251, 71_253), (3, 4), (69_251, 71_253)]);
        for (n, event) in events(&next).iter().enumerate() {
            assert!(event.payload.starts_with(format!("{n},0,Default,,0,0,0,,").as_bytes()));
        }
        assert!(Arc::ptr_eq(&next, &live.source(style).unwrap()));
    }

    #[test]
    fn newlines_are_real_and_markup_is_literal() {
        let mut live = LiveText::default();
        let raw = "a\r\nb\nc\rd, <i>&amp;</i> {\\an8}{\\p1}\\N\\n\\h\\{z}";
        assert!(live.append([(0, 1, raw.into())]));
        let source = live.source(TextStyle::default()).unwrap();
        let packet = events(&source).first().unwrap();
        assert_eq!(&*packet.payload, concat!(
            "0,0,Default,,0,0,0,,a\\Nb\\Nc\\Nd, <i>&amp;</i> ",
            "\\{\\an8\\}\\{\\p1\\}\\\u{200B}N\\\u{200B}n\\\u{200B}h\\\u{200B}\\{z\\}"
        ).as_bytes());
    }

    #[test]
    fn restyle_preserves_packets_and_intents_are_independent() {
        let mut live = LiveText::default();
        let mut other = LiveText::default();
        for t in [&mut live, &mut other] {
            assert!(t.append([(0, 1000, "sample".into())]));
        }
        let mut style = TextStyle::default();
        let a = live.source(style).unwrap();
        assert_ne!(other.source(style).unwrap().id, a.id);
        style.size = plx_plex::plex::session::SubtitleSize::Huge;
        let b = live.source(style).unwrap();
        assert_eq!((b.id, b.revision, b.origin), (a.id, a.revision + 1, ass::Origin::Text(style)));
        assert!(Arc::ptr_eq(&events(&a).first().unwrap().payload, &events(&b).first().unwrap().payload));
        assert!(Arc::ptr_eq(&b, &live.source(style).unwrap()));
    }

    #[test]
    fn an_invalid_tail_never_publishes_its_valid_prefix() {
        let mut live = LiveText::default();
        assert!(!live.append([]));
        assert!(live.append([(0, 1, "kept".into())]));
        let before = live.source(Default::default()).unwrap();
        for bad in [
            (2, 2, "zero".into()), (3, 2, "backwards".into()), (0, MS_LIMIT, "large".into()),
            (0, u64::MAX, "overflow".into()), (0, 1, " \t\n".into()), (0, 1, "x\0y".into()),
            (0, 1, "x\u{7f}".into()), (0, 1, "x".repeat(MAX_CUE + 1)),
        ] {
            assert!(!live.append([(1, 2, "prefix".into()), bad]));
            assert!(Arc::ptr_eq(&before, &live.source(Default::default()).unwrap()));
        }
        assert!(live.append([(1, 2, "prefix".into())]));
        assert_eq!(live.log.len(), 2);
    }

    #[test]
    fn oversized_batches_do_not_consume_space_or_read_orders() {
        let mut live = LiveText::default();
        assert!(!live.append((0..=MAX_BATCH_CUES).map(|i| (i as u64, 9000, "x".into()))));
        assert!(!live.append((0..=MAX_BATCH_TEXT / MAX_CUE)
            .map(|i| (i as u64, 9000, "x".repeat(MAX_CUE)))));
        assert!(live.source(Default::default()).is_none());
        assert_eq!((live.seen.len(), live.raw_bytes), (0, 0));
        assert!(live.append([(0, 9000, "x".into())]));
        assert!(live.log.iter().next().unwrap().payload.starts_with(b"0,"));
    }

    #[test]
    fn film_limits_are_inclusive_and_replays_cost_nothing() {
        let mut live = LiveText::default();
        let cue = |n: u64| (n, n + 1, "x".to_owned());
        for start in (0..MAX_CUES).step_by(256) {
            assert!(live.append((start..start + 256).map(|i| cue(i as u64))));
        }
        assert!(live.append([cue(0)]));
        assert!(!live.append([cue(MAX_CUES as u64)]));
        assert_eq!(live.log.len(), MAX_CUES);

        let mut bytes = LiveText::default();
        let wide = |n: u64| (n, n + 1, "界".repeat(MAX_CUE / 3) + "ab");
        for n in 0..(MAX_TEXT / MAX_CUE) as u64 {
            assert!(bytes.append([wide(n)]));
        }
        assert!(bytes.append([wide(0)]));
        assert!(!bytes.append([cue(1)]));
        assert_eq!(bytes.raw_bytes, MAX_TEXT);
        assert_eq!(bytes.log.len(), MAX_TEXT / MAX_CUE);
    }
}
