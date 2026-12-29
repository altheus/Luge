//! One pending intent on one socket generation. The host checks the live
//! viewer/play/order and receipt, then attaches once or drops this collector.
//! On terminal updates stop collecting and reconcile through the host.
use serde_json::Value;
use std::collections::BTreeSet;
use std::io::{self, Write};

const FRAME_BYTES: usize = 64 * 1024;
const EARLY_FRAMES: usize = 32;
const EARLY_BYTES: usize = 256 * 1024;
const BATCH_CUES: usize = 256;
const TEXT_BYTES: usize = 8192;
const MAX_SEEN: usize = 16384;
const MAX_TEXT: usize = 2 * 1024 * 1024;

#[derive(Clone, Eq, PartialEq, Ord, PartialOrd)]
pub(super) struct Cue {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

pub(super) enum Update {
    None,
    Cues(Vec<Cue>),
    Completed(u64),
    Failed,
}

#[derive(PartialEq)]
enum Event {
    Batch(Vec<Cue>),
    Completed(u64),
    Failed,
}

pub(super) struct Collector {
    session: String,
    file: u64,
    socket: u64,
    job: Option<u64>,
    closed: bool,
    early: Vec<(u64, Event)>,
    early_bytes: usize,
    seen: BTreeSet<Cue>,
    text_bytes: usize,
}

// The socket enforces the raw wire limit. Count compact JSON here, including
// ignored fields, without allocating a second copy of the input.
struct Size(usize);

impl Write for Size {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.len() > FRAME_BYTES - self.0 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        self.0 += buf.len();
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn id(value: &Value) -> Option<u64> {
    value.as_u64().filter(|n| *n != 0)
}

fn millis(value: &Value) -> Option<u64> {
    let ms = (value.as_f64()? * 1000.0).round();
    // Stay within the exact integer range and reject negative sub-ms starts.
    if ms.is_sign_negative() || !ms.is_finite() || ms >= (1u64 << 53) as f64 {
        return None;
    }
    Some(ms as u64)
}

fn cue(value: &Value) -> Option<Cue> {
    let start_ms = millis(&value["start"])?;
    let end_ms = millis(&value["end"])?;
    let text = value["text"].as_str()?;
    if end_ms <= start_ms
        || text.len() > TEXT_BYTES
        || text.trim().is_empty()
        || text.chars().any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
    {
        return None;
    }
    Some(Cue {
        start_ms,
        end_ms,
        text: text.to_owned(),
    })
}

impl Collector {
    pub(super) fn new(session: &str, file: u64, socket: u64) -> Self {
        let closed = session.len() > FRAME_BYTES || session.trim().is_empty() || file == 0;
        Self {
            session: if closed { String::new() } else { session.to_owned() },
            file,
            socket,
            job: None,
            closed,
            early: Vec::new(),
            early_bytes: 0,
            seen: BTreeSet::new(),
            text_bytes: 0,
        }
    }

    fn parse(&self, frame: &Value) -> Option<(u64, Event, usize)> {
        let payload = &frame["payload"];
        let job = id(&payload["job_id"])?;
        if frame["type"].as_str()? != "event"
            || frame["session_id"].as_str()? != self.session
            || payload["session_id"].as_str()? != self.session
            || id(&payload["file_id"])? != self.file
            || self.job.is_some_and(|attached| attached != job)
            || payload["track_key"].as_str()? != format!("ai-{job}")
        {
            return None;
        }
        let mut size = Size(0);
        serde_json::to_writer(&mut size, frame).ok()?;
        // Both job kinds use these names. Started, progress and subtitle_ready
        // convey no authoritative additions or terminal job result.
        let event = match frame["name"].as_str()? {
            "subtitle_translation_cues" => {
                let rows = payload["cues"].as_array()?;
                if rows.is_empty() || rows.len() > BATCH_CUES {
                    return None;
                }
                Event::Batch(rows.iter().map(cue).collect::<Option<Vec<_>>>()?)
            }
            "subtitle_translation_completed" => Event::Completed(id(&payload["subtitle_id"])?),
            "subtitle_translation_failed" => Event::Failed,
            _ => return None,
        };
        Some((job, event, size.0))
    }

    pub(super) fn push(&mut self, socket: u64, frame: &Value) -> Update {
        if self.closed || socket != self.socket {
            return Update::None;
        }
        let Some((job, event, bytes)) = self.parse(frame) else {
            return Update::None;
        };
        if self.job.is_some() {
            return self.apply(event);
        }
        let entry = (job, event);
        if !self.early.contains(&entry) {
            if self.early.len() >= EARLY_FRAMES || self.early_bytes + bytes > EARLY_BYTES {
                return self.close(Update::Failed);
            }
            self.early.push(entry);
            self.early_bytes += bytes;
        }
        Update::None
    }

    pub(super) fn attach(&mut self, job: u64) -> Update {
        if self.closed || self.job.is_some() {
            return Update::None;
        }
        if job == 0 {
            return self.close(Update::Failed);
        }
        self.job = Some(job);
        // A terminal result supersedes all pending cues. Never flash an
        // already failed track or choose between conflicting saved IDs.
        let mut saved = None;
        let mut batch = Vec::new();
        for (candidate, event) in std::mem::take(&mut self.early) {
            if candidate != job {
                continue;
            }
            match event {
                Event::Batch(rows) => batch.extend(rows),
                Event::Completed(id) if saved.is_none() || saved == Some(id) => saved = Some(id),
                _ => return self.close(Update::Failed),
            }
        }
        self.early_bytes = 0;
        match saved {
            Some(id) => self.close(Update::Completed(id)),
            None => self.apply(Event::Batch(batch)),
        }
    }

    fn apply(&mut self, event: Event) -> Update {
        let rows = match event {
            Event::Completed(id) => return self.close(Update::Completed(id)),
            Event::Failed => return self.close(Update::Failed),
            Event::Batch(rows) => rows,
        };
        let mut fresh = Vec::new();
        for row in rows {
            if self.seen.contains(&row) {
                continue;
            }
            if self.seen.len() >= MAX_SEEN || self.text_bytes + row.text.len() > MAX_TEXT {
                return self.close(Update::Failed);
            }
            self.text_bytes += row.text.len();
            self.seen.insert(row.clone());
            fresh.push(row);
        }
        if fresh.is_empty() {
            Update::None
        } else {
            fresh.sort_unstable();
            Update::Cues(fresh)
        }
    }

    fn close(&mut self, update: Update) -> Update {
        self.closed = true;
        self.early.clear();
        self.seen.clear();
        update
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const JOB: u64 = 9_007_199_254_740_995;
    const SAVED: u64 = 9_007_199_254_740_993;

    fn pending() -> Collector {
        Collector::new("s1", 112, 7)
    }

    fn frame(job: u64, suffix: &str) -> Value {
        json!({
            "type":"event", "session_id":"s1",
            "name":format!("subtitle_translation_{suffix}"),
            "payload":{
                "session_id":"s1", "file_id":112, "job_id":job,
                "track_key":format!("ai-{job}")
            }
        })
    }

    fn batch(start: f64, text: &str) -> Value {
        let mut f = frame(JOB, "cues");
        f["payload"]["cues"] = json!([{"start":start,"end":start+2.0,"text":text}]);
        f
    }

    fn completed(id: u64) -> Value {
        let mut f = frame(JOB, "completed");
        f["payload"]["subtitle_id"] = json!(id);
        f
    }

    fn quiet(update: Update) {
        assert!(matches!(update, Update::None));
    }

    fn additions(update: Update) -> Vec<Cue> {
        match update {
            Update::Cues(rows) => rows,
            _ => panic!("expected cue additions"),
        }
    }

    #[test]
    fn live_collector_absolute_replay_and_late_chunks() {
        let mut c = pending();
        let mut first = batch(69.25, "Lune\nbleue");
        first["payload"]["done"] = json!(1);
        first["payload"]["total"] = json!(3);
        quiet(c.push(7, &frame(JOB - 1, "failed")));
        for _ in 0..=EARLY_FRAMES {
            quiet(c.push(7, &first));
        }
        let rows = additions(c.attach(JOB));
        assert_eq!(rows.len(), 1);
        assert_eq!((rows[0].start_ms, rows[0].end_ms), (69250, 71250));
        assert!(rows[0].text == "Lune\nbleue");
        quiet(c.attach(JOB - 1));
        quiet(c.push(7, &first));
        let mut late = batch(60.25, "Avant");
        late["payload"]["done"] = json!(3);
        late["payload"]["total"] = json!(3);
        assert_eq!(additions(c.push(7, &late))[0].start_ms, 60250);
        let mut last = batch(73.25, "Le verger");
        last["payload"]["done"] = json!(2);
        last["payload"]["cues"]
            .as_array_mut()
            .unwrap()
            .push(first["payload"]["cues"][0].clone());
        let rows = additions(c.push(7, &last));
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].start_ms, 73250);
        assert!(matches!(c.push(7, &completed(SAVED)), Update::Completed(SAVED)));
        quiet(c.push(7, &last));
    }

    #[test]
    fn live_collector_transcription_unknown_total_and_exact_text() {
        let mut c = pending();
        let mut started = frame(JOB, "started");
        started["payload"]["total_cues"] = json!(0);
        quiet(c.push(7, &started));
        let mut f = batch(0.0, " Über\n月 🌙 ");
        f["payload"]["total"] = json!(0);
        f["payload"]["done"] = json!(42);
        quiet(c.push(7, &f));
        quiet(c.push(7, &batch(0.0, "Blauer\nMond")));
        let rows = additions(c.attach(JOB));
        assert_eq!(rows.len(), 2);
        assert!(rows[0].text == " Über\n月 🌙 ");
        assert!(matches!(c.push(7, &frame(JOB, "failed")), Update::Failed));
        quiet(c.push(7, &completed(SAVED)));
    }

    #[test]
    fn live_collector_scope_before_and_after_attach() {
        let good = batch(1.0, "fixture");
        let mut c = pending();
        for attached in [false, true] {
            if attached {
                quiet(c.attach(JOB));
            }
            quiet(c.push(6, &good));
            for (path, value) in [
                ("/type", json!("reply")),
                ("/name", json!("subtitle_ready")),
                ("/session_id", json!("s2")),
                ("/payload/session_id", json!("s2")),
                ("/payload/file_id", json!(113)),
                ("/payload/file_id", json!("112")),
                ("/payload/file_id", json!(112.0)),
                ("/payload/job_id", json!(JOB.to_string())),
                ("/payload/job_id", json!(JOB as f64)),
                ("/payload/track_key", json!(format!("ai-0{JOB}"))),
            ] {
                let mut bad = good.clone();
                *bad.pointer_mut(path).unwrap() = value;
                quiet(c.push(7, &bad));
            }
            for job in [0, JOB - 1] {
                let mut other = frame(job, "cues");
                other["payload"]["cues"] = good["payload"]["cues"].clone();
                quiet(c.push(7, &other));
            }
            quiet(c.push(7, &completed(0)));
        }
        assert_eq!(additions(c.push(7, &good)).len(), 1);
    }

    #[test]
    fn live_collector_invalid_batch_is_atomic() {
        let mut c = pending();
        quiet(c.attach(JOB));
        let good = batch(1.0, "ok");
        for (field, value) in [
            ("start", json!(-0.0001)),
            ("start", json!("1")),
            ("end", json!(1.0001)),
            ("end", json!(0)),
            ("end", json!(1e300)),
            ("text", json!(false)),
            ("text", json!(" \n")),
            ("text", json!("a\u{0}b")),
            ("text", json!("a".repeat(TEXT_BYTES + 1))),
        ] {
            let mut bad = good.clone();
            let mut row = good["payload"]["cues"][0].clone();
            row[field] = value;
            bad["payload"]["cues"].as_array_mut().unwrap().push(row);
            quiet(c.push(7, &bad));
        }
        let mut large = good.clone();
        large["padding"] = json!("x".repeat(FRAME_BYTES));
        quiet(c.push(7, &large));
        large = good.clone();
        large["payload"]["cues"] = json!(vec![&good["payload"]["cues"][0]; BATCH_CUES + 1]);
        quiet(c.push(7, &large));
        assert_eq!(additions(c.push(7, &good)).len(), 1);
    }

    #[test]
    fn live_collector_early_terminals_supersede_cues() {
        for terminal in [None, Some(frame(JOB, "failed")), Some(completed(SAVED + 1))] {
            let mut c = pending();
            quiet(c.push(7, &completed(SAVED)));
            quiet(c.push(7, &batch(0.0, "early")));
            if let Some(f) = terminal {
                quiet(c.push(7, &f));
                assert!(matches!(c.attach(JOB), Update::Failed));
            } else {
                assert!(matches!(c.attach(JOB), Update::Completed(SAVED)));
            }
            quiet(c.attach(JOB));
            quiet(c.push(7, &batch(2.0, "late")));
        }
        let mut c = pending();
        quiet(c.push(7, &frame(JOB, "failed")));
        assert!(matches!(c.attach(JOB), Update::Failed));
    }

    #[test]
    fn live_collector_pending_limits_seal_without_replay() {
        for (count, padding) in [(EARLY_FRAMES, 0), (4, 60000)] {
            let mut c = pending();
            for i in 0..=count {
                let mut f = batch(i as f64, "pending");
                f["extra"] = json!("a".repeat(padding));
                let update = c.push(7, &f);
                if i < count {
                    quiet(update);
                } else {
                    assert!(matches!(update, Update::Failed));
                }
            }
            quiet(c.attach(JOB));
            assert!(c.early.is_empty());
        }
    }

    #[test]
    fn live_collector_seen_limit_rejects_entire_addition() {
        let mut c = pending();
        quiet(c.attach(JOB));
        let text = "a".repeat(TEXT_BYTES);
        for i in 0..MAX_TEXT / TEXT_BYTES {
            assert_eq!(additions(c.push(7, &batch(i as f64, &text))).len(), 1);
        }
        quiet(c.push(7, &batch(0.0, &text)));
        assert!(matches!(c.push(7, &batch(0.0, "new")), Update::Failed));
        assert!(c.seen.is_empty());
        quiet(c.push(7, &batch(0.0, "new")));
    }
}
