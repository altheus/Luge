//! Bounded keyframe landing for Matroska files and MPEG transport streams.
//!
//! Interpolation chooses where to look for cluster headers. A byte estimate
//! is never handed to the decoder. Only a declared video key with a real
//! timestamp may become a cue, and libavformat must confirm the landing.
use super::*;
use std::time::{Duration, Instant};

const MAGIC: [u8; 4] = [0x1f, 0x43, 0xb6, 0x75];
const CLUSTER: u32 = 0x1f43b675;
const WINDOW: usize = 64 * 1024;
type ReadAt<'a> = dyn FnMut(i64, &mut [u8]) -> Option<()> + 'a;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Anchor {
    pos: i64,
    ts: i64,
}
#[derive(Clone, Copy)]
struct Element {
    id: u32,
    data: i64,
    end: i64,
}
struct Reader<'a> {
    fetch: &'a mut ReadAt<'a>,
    limit: i64,
    start: i64,
    buf: Vec<u8>,
    remaining: usize,
}

impl Reader<'_> {
    fn window(&mut self, pos: i64, need: usize) -> Option<&[u8]> {
        if pos < 0 || pos >= self.limit || need > WINDOW {
            return None;
        }
        if pos < self.start
            || pos - self.start > self.buf.len().saturating_sub(need) as i64
            || self.buf.len() < need
        {
            let len = (self.limit - pos).min(WINDOW as i64) as usize;
            if len < need {
                return None;
            }
            self.remaining = self.remaining.checked_sub(len)?;
            self.buf.resize(len, 0);
            if (self.fetch)(pos, &mut self.buf).is_none() {
                // A short read can overwrite bytes before returning an
                // error. The old offset must no longer address this data.
                self.buf.clear();
                return None;
            }
            self.start = pos;
        }
        self.buf.get((pos - self.start) as usize..)
    }
    fn uint(&mut self, pos: i64, width: i64) -> Option<i64> {
        if !(1..=8).contains(&width) {
            return None;
        }
        let b = &self.window(pos, width as usize)?[..width as usize];
        b.iter()
            .try_fold(0i64, |v, n| v.checked_mul(256)?.checked_add(*n as i64))
    }
    fn vint(&mut self, pos: i64, id: bool) -> Option<(i64, i64)> {
        let n = self.window(pos, 1)?[0].leading_zeros() as i64 + 1;
        if n > if id { 4 } else { 8 } {
            return None;
        }
        let v = self.uint(pos, n)?;
        Some((
            if id { v } else { v & ((1i64 << (7 * n)) - 1) },
            pos.checked_add(n)?,
        ))
    }
    fn element(&mut self, pos: i64, limit: i64) -> Option<Element> {
        let (id, at) = self.vint(pos, true)?;
        let (len, data) = self.vint(at, false)?;
        let unknown = len == (1i64 << (7 * (data - at))) - 1;
        let end = if unknown {
            if id != 0x18538067 {
                return None;
            }
            limit
        } else {
            data.checked_add(len)?
        };
        if end > limit || data > end {
            return None;
        }
        Some(Element {
            id: id as u32,
            data,
            end,
        })
    }
    fn number(&mut self, e: Element) -> Option<i64> {
        self.uint(e.data, e.end - e.data)
    }

    // Only the ordinary, unambiguous single-video timeline is eligible.
    fn header(&mut self, num: i32, den: i32) -> Option<(i64, i64, i64)> {
        let ebml = self.element(0, self.limit)?;
        if ebml.id != 0x1a45dfa3 {
            return None;
        }
        let mut at = ebml.end;
        let seg = loop {
            let e = self.element(at, self.limit)?;
            if e.id == 0x18538067 {
                break e;
            }
            if e.id != 0xec || at > 1024 * 1024 {
                return None;
            }
            at = e.end;
        };
        let mut track = None;
        let mut scale = 1_000_000;
        at = seg.data;
        for _ in 0..128 {
            let entry = self.element(at, seg.end)?;
            if entry.id == CLUSTER {
                if i128::from(scale) * i128::from(den) != 1_000_000_000 * i128::from(num) {
                    return None;
                }
                return Some((track?, at, seg.end));
            }
            if matches!(entry.id, 0x1549a966 | 0x1654ae6b) {
                let mut j = entry.data;
                for _ in 0..512 {
                    if j == entry.end {
                        break;
                    }
                    let row = self.element(j, entry.end)?;
                    if row.id == 0x2ad7b1 && entry.id == 0x1549a966 {
                        scale = self.number(row)?
                    }
                    if row.id == 0xae && entry.id == 0x1654ae6b {
                        let (mut video, mut number, mut scaled) = (false, None, false);
                        let mut k = row.data;
                        for _ in 0..128 {
                            if k == row.end {
                                break;
                            }
                            let e = self.element(k, row.end)?;
                            match e.id {
                                0x83 => video = self.number(e)? == 1,
                                0xd7 => number = Some(self.number(e)?),
                                0x23314f | 0x537f => scaled = true,
                                0x56aa => scaled |= self.number(e)? != 0,
                                _ => {}
                            }
                            k = e.end;
                        }
                        if k != row.end {
                            return None;
                        }
                        if video {
                            if scaled || track.is_some() || number? <= 0 {
                                return None;
                            }
                            track = number;
                        }
                    }
                    j = row.end;
                }
                if j != entry.end {
                    return None;
                }
            }
            at = entry.end;
        }
        None
    }

    fn next_header(&mut self, mut pos: i64, end: i64, stop: i64) -> Option<(i64, Element)> {
        let mut tries = 0;
        while pos <= end - 4 && pos < stop && tries < 32 {
            let block = self.window(pos, 4)?;
            if let Some(i) = block.windows(4).position(|w| w == MAGIC) {
                pos += i as i64;
                if pos >= stop {
                    return None;
                }
                tries += 1;
                if let Some(e) = self.element(pos, end) {
                    if e.id == CLUSTER && e.end - e.data >= 7 {
                        let mut at = e.data;
                        for _ in 0..4 {
                            let Some(field) = self.element(at, e.end) else {
                                break;
                            };
                            if field.id == 0xe7 && (1..=8).contains(&(field.end - field.data)) {
                                return Some((pos, e));
                            }
                            if !matches!(field.id, 0xbf | 0xec | 0xab | 0xa7) {
                                break;
                            }
                            at = field.end;
                        }
                    }
                }
                pos += 1;
            } else {
                pos += (block.len() - 3) as i64;
            }
        }
        None
    }

    fn group(&mut self, e: Element) -> Option<(Element, bool)> {
        if e.id == 0xa3 {
            return Some((e, false));
        }
        let mut at = e.data;
        let mut block = None;
        let mut referenced = false;
        for _ in 0..32 {
            if at == e.end {
                return Some((block?, !referenced));
            }
            let f = self.element(at, e.end)?;
            match f.id {
                0xa1 if block.is_none() => block = Some(f),
                0xa1 => return None,
                0xfb => referenced = true,
                _ => {}
            }
            at = f.end;
        }
        None
    }

    fn inspect(
        &mut self,
        cluster: Element,
        track: i64,
        target: i64,
        close: i64,
    ) -> Option<(i64, Option<i64>, bool)> {
        let mut at = cluster.data;
        let mut clock = None;
        let mut key = None;
        for _ in 0..8192 {
            if at == cluster.end {
                return Some((clock?, key, false));
            }
            let e = self.element(at, cluster.end)?;
            at = e.end;
            if e.id == 0xe7 {
                if clock.is_some() {
                    return None;
                }
                let base = self.number(e)?;
                if base.abs_diff(target) > close as u64 {
                    return Some((base, None, base > target));
                }
                clock = Some(base);
            }
            if !matches!(e.id, 0xa0 | 0xa3) {
                continue;
            }
            let (block, independent) = self.group(e)?;
            let (id, p) = self.vint(block.data, false)?;
            if p.checked_add(3)? >= block.end {
                return None;
            }
            if id != track {
                continue;
            }
            let flags = self.uint(p + 2, 1)?;
            if (independent || (block.id == 0xa3 && flags & 128 != 0)) && flags & 14 == 0 {
                let ts = clock?.checked_add(self.uint(p, 2)? as i16 as i64)?;
                if ts < 0 {
                    return None;
                }
                if ts > target {
                    return Some((clock?, key, true));
                }
                key = Some(ts);
                // The cluster is the seek unit. Do not fetch each following
                // inter frame just to reach the next cluster header.
                return Some((clock?, key, ts == target));
            }
            // Only index clusters which start video at a key. Skipping
            // this cluster is safe even if it has a later random access
            // point. Reading every frame and TrueHD unit is not bounded
            // by the number of cluster headers.
            return Some((clock?, None, false));
        }
        None
    }
}

// Seek an interval by timestamp, then walk consecutive cluster headers.
// The interpolation estimate is never a presentation time or a keyframe.
fn find<'a>(
    fetch: &'a mut ReadAt<'a>,
    size: i64,
    duration_us: i64,
    ts: i64,
    num: i32,
    den: i32,
    hint: Option<Anchor>,
) -> Option<Anchor> {
    if size < 32 || num <= 0 || den <= 0 || ts < 0 {
        return None;
    }
    let mut r = Reader {
        fetch,
        limit: size,
        start: 0,
        buf: Vec::new(),
        remaining: 16 * 1024 * 1024,
    };
    let (track, first, end) = r.header(num, den)?;
    let per_second = (i64::from(den) / i64::from(num)).max(1);
    let dur =
        i64::try_from(i128::from(duration_us) * i128::from(den) / (1_000_000 * i128::from(num)))
            .ok()?;
    // A real key may lie more than ten seconds back. Use the same
    // tolerance as Feed while retaining short forward walks for dense
    // streams. Both indexed and recovered keys are re-read for proof.
    let close = i64::try_from(i128::from(crate::native_executor::SEEK_STALE_BEHIND_NS)
        * i128::from(den) / (1_000_000_000 * i128::from(num))).ok()?;
    let walk = per_second * 10;
    let (mut lo, mut hi) = (first, end);
    let mut last = (first, 0i64);
    let mut scale = (end - first, dur);
    let mut best = None;
    // A final cue is a useful lower bound only if the cluster really
    // starts with that key. Follow element lengths from there, since a
    // truncated index may be missing a nearer key. Distant or bogus cues
    // still take the independent interpolation path.
    if let Some(p) = hint.filter(|p| p.pos >= first && p.pos < end
        && p.ts >= 0 && p.ts <= ts && ts - p.ts <= close)
    {
        if let Some(e) = r.element(p.pos, end).filter(|e| e.id == CLUSTER) {
            if matches!(r.inspect(e, track, ts, close), Some((_, Some(t), _)) if t == p.ts) {
                best = Some(p);
                lo = e.end;
                if p.ts == ts {
                    return best;
                }
            }
        }
    }
    let mut forward = best.is_some();
    let mut step = WINDOW as i64;
    let mut earlier = 0;
    // Several dozen tiny clusters can fit in a single buffer.
    // The byte, transport jump and time limits are independent.
    for _ in 0..128 {
        if lo >= hi {
            break;
        }
        // A file-wide average can miss by minutes. Estimate from the last
        // two real timestamps when they move in the same direction.
        let pos =
            if forward || hi - lo < WINDOW as i64 || ts.saturating_sub(earlier) <= per_second * 2 {
                lo
            } else if scale.1 > 0 {
                let time = ts.saturating_sub(per_second).saturating_sub(last.1);
                let guess = i128::from(last.0)
                    + i128::from(time) * i128::from(scale.0) / i128::from(scale.1);
                let limit = hi.saturating_sub(step).max(lo);
                guess.clamp(i128::from(lo), i128::from(limit)) as i64
            } else {
                lo + (hi - lo) / 2
            };
        let Some((at, e)) = r.next_header(pos, end, hi) else {
            // The final cluster can be followed by Cues or other metadata.
            if forward && pos == lo && r.remaining > 0 {
                return best;
            }
            if pos <= lo || r.remaining == 0 {
                return None;
            }
            // This range has no header. Do not fetch it again.
            hi = pos;
            step = step.saturating_mul(2);
            continue;
        };
        let (base, key, after) = r.inspect(e, track, ts, close)?;
        if let Some(t) = key {
            if ts - t <= close {
                best = Some(Anchor { pos: at, ts: t })
            }
            if t == ts {
                return best;
            }
        }
        let dt = base - last.1;
        let dx = at - last.0;
        if dt != 0 && dt.signum() == dx.signum() {
            scale = (dx.abs(), dt.abs());
        }
        last = (at, base);
        if after || base > ts || !forward && key.is_none() && ts - base < close && pos > lo {
            if best.is_some() && (forward || key.is_some()) {
                return best;
            }
            // No cluster starts between pos and this one. Back up by at
            // least half a second, bounded by the current search window.
            hi = pos;
            step = ((i128::from(scale.0) * i128::from(per_second))
                / (2 * i128::from(scale.1.max(1))))
            .clamp(WINDOW as i128, 2 * 1024 * 1024) as i64;
            forward = false;
        } else {
            earlier = base;
            lo = e.end;
            // The interval narrowed while we backed up over dependent
            // frames. Once at an earlier key or the lower edge, follow
            // element lengths to recover any nearer key we jumped over.
            forward = ts - base <= walk || best.is_some() || lo >= hi;
            step = WINDOW as i64;
            if forward {
                hi = end;
            }
        }
    }
    if lo == end {
        best
    } else {
        None
    }
}

// Limit a single seek across libavformat's own fallback, the range probes
// and the landing check. Do not let a reopen or a short body reset the cap.
pub struct Limit {
    pub(super) until: Instant,
    end: u64,
    jumps: u8,
    hit: bool,
    allow_index: bool,
    pub(super) transport: bool,
}
impl Limit {
    pub(super) fn new(start: u64) -> Self {
        Self {
            until: Instant::now() + Duration::from_secs(12),
            end: start.saturating_add(1024 * 1024),
            jumps: 32,
            transport: false,
            hit: false,
            allow_index: true,
        }
    }
    pub(super) fn room(&mut self, received: u64, wanted: i32) -> i32 {
        if received >= self.end || Instant::now() >= self.until || (self.transport && replaced()) {
            self.hit = true
        }
        if self.hit {
            0
        } else {
            wanted.min((self.end - received).min(i32::MAX as u64) as i32)
        }
    }
    pub(super) fn jump(&mut self) -> bool {
        if self.jumps == 0 || Instant::now() >= self.until || (self.transport && replaced()) {
            self.hit = true
        }
        if self.hit {
            return false;
        }
        self.jumps -= 1;
        true
    }
    pub(super) fn captions(start: u64) -> Self {
        Self::look_behind(start, Duration::from_millis(700))
    }

    pub(super) fn hevc(start: u64) -> Self {
        Self::look_behind(start, Duration::from_secs(2))
    }

    fn look_behind(start: u64, duration: Duration) -> Self {
        Self {
            until: Instant::now() + duration,
            end: start.saturating_add(24 * 1024 * 1024),
            jumps: 32,
            transport: false,
            hit: false,
            allow_index: false,
        }
    }
    /// FFmpeg may load a deferred Cues table on its first seek. Give this
    /// specific element room before the linear-read cutoff. An unexpected
    /// marker in packet data cannot buy more than one bounded extension.
    pub(super) fn observe(&mut self, data: &[u8]) {
        if !self.allow_index || !data.starts_with(&[0x1c, 0x53, 0xbb, 0x6b]) {
            return;
        }
        let Some(&first) = data.get(4) else { return };
        let n = 1 + first.leading_zeros() as usize;
        if n > 8 || data.len() < 4 + n {
            return;
        }
        let mask = (1u64 << (7 * n)) - 1;
        let size = data[4..4 + n]
            .iter()
            .fold(0u64, |size, &v| (size << 8) | u64::from(v))
            & mask;
        if size != 0 && size != mask {
            self.allow_index = false;
            self.end = self.end.saturating_add(size.min(8 * 1024 * 1024));
        }
    }
    fn extend(&mut self, end: u64) {
        self.allow_index = false;
        self.end = end;
        self.hit = self.jumps == 0 || Instant::now() >= self.until;
    }
}
// Observe without consuming the request. The owning demux loop takes it
// after the superseded walk has released FFmpeg and its IO budget.
pub(super) fn replaced() -> bool {
    crate::shared::FEED_SHARED.seek_to_ns.load(Ordering::Acquire) >= 0
}

pub(super) struct Wake {
    pub(super) transport: bool,
    pub(super) aq: *mut AuQueue,
    pub(super) until: Instant,
}
impl plx_base::checkpoint::Checkpoint for Wake {
    fn check(&mut self) -> plx_base::checkpoint::Flow {
        use plx_base::checkpoint::Flow;
        let now = Instant::now();
        if now >= self.until || (self.transport && replaced()) || unsafe { crate::aq::aq_is_aborted(self.aq) } {
            return Flow::Stop;
        }
        Flow::Continue {
            next_check: Some(self.until.min(now + Duration::from_millis(50))),
        }
    }
}

/// Safety: only the demux thread calls this, with its own live FFmpeg objects.
/// No reference to the IO state may cross an FFmpeg call into read_cb/seek_cb.
pub(super) unsafe fn eligible(fmt: *mut AVFormatContext, size: i64, seek_ns: i64) -> bool {
    size > 0 && ((seek_ns > 0 && format_is(fmt, b"matroska")) || format_is(fmt, b"mpegts"))
}

unsafe fn format_is(fmt: *mut AVFormatContext, name: &[u8]) -> bool {
    if (*fmt).iformat.is_null() {
        return false;
    }
    let names = (*fmt).iformat.cast::<*const std::os::raw::c_char>().read();
    !names.is_null()
        && std::ffi::CStr::from_ptr(names)
            .to_bytes()
            .split(|b| *b == b',')
            .any(|n| n == name)
}

unsafe fn permitted(io: *mut AvioState) -> bool {
    !crate::aq::aq_is_aborted((*io).aq)
        && (*io)
            .seek_limit
            .as_ref()
            .is_some_and(|s| !s.hit && Instant::now() < s.until)
}

// Some Matroska files have audio at zero and the first video packet
// slightly later. The stream can declare zero for both. Only consider
// a verified first key within Feed's forward tolerance relative to
// the beginning of the file. A later key near a mid-film seek is ineligible.
fn at_video_start(goal: i64, time: i64, tb: AVRational) -> bool {
    tb.num > 0
        && tb.den > 0
        && goal >= 0
        && time > goal
        && i128::from(time) * i128::from(tb.num) * 1_000_000_000
            <= i128::from(crate::native_executor::SEEK_STALE_AHEAD_NS) * i128::from(tb.den)
}

// Match the packet clock used by Feed. Legacy Matroska video may
// carry only decode timestamps. A negative PTS is still a real PTS
// and cannot be replaced with a later decode timestamp.
fn key_time(pts: i64, dts: i64) -> Option<i64> {
    let time = if pts == AV_NOPTS_VALUE { dts } else { pts };
    (time >= 0).then_some(time)
}

unsafe fn read_key(
    io: *mut AvioState,
    fmt: *mut AVFormatContext,
    pkt: *mut AVPacket,
    vi: i32,
) -> Option<i64> {
    for _ in 0..1024 {
        if !permitted(io) || av_read_frame(fmt, pkt) < 0 {
            return None;
        }
        let video = (*pkt).stream_index == vi;
        let time = key_time((*pkt).pts, (*pkt).dts);
        let key = (*pkt).flags & AV_PKT_FLAG_KEY != 0;
        av_packet_unref(pkt);
        if video {
            return time.filter(|_| key);
        }
    }
    None
}

// A positive seek return can mean only that the index claimed a position.
// Verify the video packet before publishing any audio, text or clock change.
// Seek back through the demuxer so its normal interleaving is preserved.
unsafe fn verify(
    io: *mut AvioState,
    fmt: *mut AVFormatContext,
    pkt: *mut AVPacket,
    vi: i32,
    goal: i64,
    point: i64,
    tb: AVRational,
    expected: Option<i64>,
) -> bool {
    let Some(time) = read_key(io, fmt, pkt, vi) else {
        return false;
    };
    if time > goal {
        // With no earlier index entry, prove that a demuxer seek to
        // zero returns this same first key. Keep the requested output
        // time and replay from zero so leading audio stays available.
        return expected.is_none()
            && at_video_start(goal, time, tb)
            && permitted(io)
            && av_seek_frame(fmt, vi, 0, AVSEEK_FLAG_BACKWARD) >= 0
            && read_key(io, fmt, pkt, vi) == Some(time)
            && permitted(io)
            && av_seek_frame(fmt, vi, 0, AVSEEK_FLAG_BACKWARD) >= 0
            && permitted(io);
    }
    // Honour a real long GOP when the demuxer landed on its indexed key.
    // Keep the same stale-frame guard as the feed.
    let ns = (i128::from(goal) - i128::from(time)) * i128::from(tb.num) * 1_000_000_000
        / i128::from(tb.den);
    let behind = if expected.is_some() {
        crate::native_executor::SEEK_STALE_BEHIND_NS
    } else {
        10_000_000_000
    };
    ns <= i128::from(behind)
        && expected.is_none_or(|stamp| stamp == time)
        && permitted(io)
        && av_seek_frame(fmt, vi, point, AVSEEK_FLAG_BACKWARD) >= 0
        && permitted(io)
}

pub(super) unsafe fn land(
    io: *mut AvioState,
    fmt: *mut AVFormatContext,
    pkt: *mut AVPacket,
    vi: i32,
    ts: i64,
) -> i32 {
    if (*io).seek_limit.is_none() {
        return av_seek_frame(fmt, vi, ts, AVSEEK_FLAG_BACKWARD);
    }
    let start = (*io).body_bytes;
    if let Src::Curl(cs) = &mut (*io).src {
        cs.set_seeking(true)
    }
    let rv = if format_is(fmt, b"mpegts") {
        let walk = &crate::shared::FEED_SHARED.transport_walk;
        walk.store(true, Ordering::Release);
        let result = transport(io, fmt, pkt, vi, ts, start);
        walk.store(false, Ordering::Release);
        result
    } else {
        locate(io, fmt, pkt, vi, ts, start)
    };
    if let Src::Curl(cs) = &mut (*io).src {
        cs.set_seeking(false)
    }
    // libavformat can reopen while unwinding a timed-out read and clear
    // io_failed. Keep elapsed time distinct from a responsive file that
    // ran out of valid keys, probes or byte budget.
    if rv.is_none() && (*io).seek_limit.as_ref().is_some_and(|s| Instant::now() >= s.until)
        && !crate::aq::aq_is_aborted((*io).aq)
    {
        (*io).io_failed = true;
    }
    (*io).seek_limit = None;
    if rv.is_some() {
        0
    } else {
        -1
    }
}

// MPEG-TS timestamp probes index arbitrary PES packets by DTS. Use them
// only to start a bounded walk, then replay from the actual demuxed key.
// Packet positions come from the demuxer (including M2TS framing).
unsafe fn transport(
    io: *mut AvioState,
    fmt: *mut AVFormatContext,
    pkt: *mut AVPacket,
    vi: i32,
    goal: i64,
    start: u64,
) -> Option<()> {
    const BYTE: i32 = 2; // AVSEEK_FLAG_BYTE
    const CORRUPT: i32 = 2; // AV_PKT_FLAG_CORRUPT
    let tb = stream_time_base(*(*fmt).streams.add(vi as usize));
    if tb.num <= 0 || tb.den <= 0 { return None }
    let second = i64::from(tb.den) / i64::from(tb.num);
    let origin = av_rescale_q(stream_origin_ns(fmt_start_time(fmt), NalInput::StartCodes), NS_TB, tb);
    let max_age = av_rescale_q(crate::native_executor::SEEK_STALE_BEHIND_NS, NS_TB, tb);
    let latest = goal.saturating_add(av_rescale_q(crate::native_executor::SEEK_STALE_AHEAD_NS, NS_TB, tb));

    // Ten seconds at 80 Mbit/s plus transport framing, timestamp probes
    // and decoder reordering. Never buffer a GOP. Reserve 8 MiB, 16 jumps
    // and 1.5 s for recovery, and a final jump for the proven key.
    let budget = (*io).seek_limit.as_mut()?;
    budget.transport = true;
    budget.jumps = 79;
    budget.extend(start.saturating_add(120 * 1024 * 1024));
    let stop = budget.until - Duration::from_millis(1500);
    let mut best = None;
    let mut upper = i64::MAX;
    let mut packets = 65536;
    // The overlap is just enough to recognize the first video packet
    // already inspected in the previous window. FFmpeg unwraps the clock.
    for back in [second, 2 * second, 4 * second, 10 * second, max_age, 0] {
        let recovery = back == 0;
        if recovery {
            if best.is_some() { break }
            let budget = (*io).seek_limit.as_mut()?;
            budget.jumps += 16;
            budget.extend(start.saturating_add(128 * 1024 * 1024));
            packets = 8192;
        }
        let from = if recovery {
            // A timestamp probe is not a landing. If the opening key is
            // still usable, prefer it to guessing a dependent packet.
            if goal.saturating_sub(origin) <= max_age { origin }
            else { goal.saturating_sub(10 * second + second / 5) }
        } else {
            goal.saturating_sub(back + second / 5)
        };
        let beginning = from <= origin;
        let allowed = |io: *mut AvioState| permitted(io) && !(*io).io_failed && !replaced()
            && (recovery || Instant::now() < stop);
        if !allowed(io) { continue }
        let rv = if beginning {
            av_seek_frame(fmt, vi, 0, BYTE)
        } else {
            av_seek_frame(fmt, vi, from, AVSEEK_FLAG_BACKWARD)
        };
        if rv < 0 { continue }
        let mut first = upper;
        while packets > 0 && allowed(io) {
            packets -= 1;
            if av_read_frame(fmt, pkt) < 0 { break }
            let video = (*pkt).stream_index == vi;
            let (pts, dts, flags, pos) = ((*pkt).pts, (*pkt).dts, (*pkt).flags, (*pkt).pos);
            av_packet_unref(pkt);
            if !video { continue }
            if pos >= 0 {
                if pos >= upper && !recovery { break }
                first = first.min(pos);
            }
            let time = if pts == AV_NOPTS_VALUE { dts } else { pts };
            if time != AV_NOPTS_VALUE && flags & AV_PKT_FLAG_KEY != 0 && flags & CORRUPT == 0 && pos >= 0 {
                if time > goal {
                    // Only recovery may look past the request, after all
                    // preceding windows failed. Replay the real key, never
                    // the dependent packet returned by a timestamp probe.
                    if best.is_none() && ((recovery && time <= latest)
                        || (beginning && at_video_start(goal.saturating_sub(origin), time.saturating_sub(origin), tb)))
                    {
                        best = Some(pos);
                    }
                    break;
                }
                if goal.saturating_sub(time) <= max_age {
                    best = Some(pos);
                    if time == goal || recovery { break }
                }
            }
            if dts > (if recovery { latest } else { goal }) { break }
        }
        if best.is_some() { break }
        upper = first;
    }
    let pos = best?;
    let budget = (*io).seek_limit.as_mut()?;
    budget.jumps += 1;
    budget.extend(start.saturating_add(128 * 1024 * 1024));
    // Byte seeks can return success even when the underlying seek
    // failed. Confirm the cursor before releasing the A/V streams.
    (permitted(io) && !(*io).io_failed && !replaced()
        && av_seek_frame(fmt, vi, pos, BYTE) >= 0
        && avio_seek((*fmt).pb, 0, SEEK_CUR) == pos
        && permitted(io) && !(*io).io_failed).then_some(())
}

// Even an exact seek to the final cue makes Matroska scan for a later
// entry. Limit that lookahead on both verification and replay. FFmpeg
// resets its parser but its final IO rewind can be refused at the cutoff.
// Complete that rewind only for a matching, independently inspected cue.
unsafe fn seek_anchor(io: *mut AvioState, fmt: *mut AVFormatContext, vi: i32, p: Anchor) -> bool {
    if !permitted(io) || (*io).io_failed { return false }
    let Some(limit) = (*io).seek_limit.as_mut() else { return false };
    let end = limit.end;
    limit.end = end.min((*io).body_bytes.saturating_add(WINDOW as u64));
    let rc = av_seek_frame(fmt, vi, p.ts, AVSEEK_FLAG_BACKWARD);
    let Some(limit) = (*io).seek_limit.as_mut() else { return false };
    limit.extend(end);
    if rc < 0 || !permitted(io) || (*io).io_failed || (*io).body_bytes >= end { return false }
    let stream = *(*fmt).streams.add(vi as usize);
    let entry = avformat_index_get_entry_from_timestamp(stream, p.ts, AVSEEK_FLAG_BACKWARD);
    entry.as_ref().is_some_and(|e| e.pos == p.pos && e.timestamp == p.ts)
        && avio_seek((*fmt).pb, p.pos, SEEK_SET) == p.pos && permitted(io)
}

unsafe fn locate(
    io: *mut AvioState,
    fmt: *mut AVFormatContext,
    pkt: *mut AVPacket,
    vi: i32,
    ts: i64,
    start: u64,
) -> Option<()> {
    let stream = *(*fmt).streams.add(vi as usize);
    let pb = (*fmt).pb;
    let tb = stream_time_base(stream);
    if tb.num <= 0 || tb.den <= 0 || ts < 0 || !permitted(io) {
        return None;
    }
    let indexed = av_seek_frame(fmt, vi, ts, AVSEEK_FLAG_BACKWARD) >= 0 && permitted(io);
    // A bad index can point a whole film away. FFmpeg may silently
    // discard packets until the claimed timestamp is reached. Reserve
    // room for the independent cluster search in that case.
    let verification_end = (*io)
        .body_bytes
        .saturating_add(4 * 1024 * 1024)
        .min(start.saturating_add(13 * 1024 * 1024));
    (*io).seek_limit.as_mut()?.extend(verification_end);
    if indexed {
        // Copy before av_read_frame, which may reallocate FFmpeg's index.
        let entry = avformat_index_get_entry_from_timestamp(stream, ts, AVSEEK_FLAG_BACKWARD);
        let expected = entry
            .as_ref()
            .filter(|e| e.pos >= 0 && e.pos < (*io).size)
            .map(|e| e.timestamp);
        if verify(io, fmt, pkt, vi, ts, ts, tb, expected) {
            return Some(());
        }
    }
    (*io)
        .seek_limit
        .as_mut()?
        .extend(start.saturating_add(24 * 1024 * 1024));
    if !permitted(io) || (*io).io_failed {
        return None;
    }
    let mut read = |pos: i64, dst: &mut [u8]| {
        if !permitted(io) || avio_seek(pb, pos, SEEK_SET) != pos {
            return None;
        }
        let n = i32::try_from(dst.len()).ok()?;
        if avio_read(pb, dst.as_mut_ptr(), n) != n {
            return None;
        }
        Some(())
    };
    let entry = avformat_index_get_entry_from_timestamp(stream, ts, AVSEEK_FLAG_BACKWARD);
    let hint = entry.as_ref().map(|e| Anchor { pos: e.pos, ts: e.timestamp });
    let p = find(&mut read, (*io).size, fmt_duration(fmt), ts, tb.num, tb.den, hint)?;
    if !permitted(io) || av_add_index_entry(stream, p.pos, p.ts, 0, 0, 1) < 0 {
        return None;
    }
    (seek_anchor(io, fmt, vi, p)
        && read_key(io, fmt, pkt, vi) == Some(p.ts)
        && seek_anchor(io, fmt, vi, p)).then_some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefer_presentation_time_and_accept_only_a_real_fallback() {
        let missing = AV_NOPTS_VALUE;
        assert_eq!(key_time(90, 40), Some(90));
        assert_eq!(key_time(0, 40), Some(0));
        assert_eq!(key_time(85, missing), Some(85));
        assert_eq!(key_time(missing, 90), Some(90));
        assert_eq!(key_time(missing, 0), Some(0));
        assert_eq!(key_time(missing, missing), None);
        assert_eq!(key_time(missing, -1), None);
        assert_eq!(key_time(-1, 100), None);
    }

    fn get(data: &[u8], ts: i64, size: i64, duration: i64) -> Option<Anchor> {
        let mut bytes = 0;
        let mut read = |pos: i64, out: &mut [u8]| {
            let from = usize::try_from(pos).ok()?;
            let src = data.get(from..from.checked_add(out.len())?)?;
            out.copy_from_slice(src);
            bytes += out.len();
            Some(())
        };
        let found = find(&mut read, size, duration, ts, 1, 1000, None);
        assert!(bytes <= 8 * 1024 * 1024);
        found
    }

    fn item(id: &[u8], value: &[u8]) -> Vec<u8> {
        let size = (0x10000000u32 | value.len() as u32).to_be_bytes();
        [id, &size, value].concat()
    }
    fn file(group: bool) -> Vec<u8> {
        let mut rows = item(&[0x1a, 0x45, 0xdf, 0xa3], &[]);
        let mut body = item(
            &[0x16, 0x54, 0xae, 0x6b],
            &item(&[0xae], &[0xd7, 0x81, 7, 0x83, 0x81, 1]),
        );
        for i in 0..1200u32 {
            let mut fields = item(&[0xe7], &(i * 1000).to_be_bytes());
            fields.extend(item(&[0xa3], &[0x82, 0, 0, 128, 0, 0]));
            let mut video = vec![0x87, 0, 0, if i % 3 == 0 { 128 } else { 0 }, 1, 2, 3];
            video.resize(1000 + i as usize % 13 * 183, 3);
            // A cluster signature inside payload must not by itself create a seek point.
            video[306..310].copy_from_slice(&MAGIC);
            if group {
                video[3] = 0;
                let mut g = item(&[0xa1], &video);
                if i % 3 != 0 {
                    g.extend(item(&[0xfb], &[0xff]));
                }
                fields.extend(item(&[0xa0], &g));
            } else {
                fields.extend(item(&[0xa3], &video));
            }
            body.extend(item(&MAGIC, &fields));
        }
        rows.extend(item(&[0x18, 0x53, 0x80, 0x67], &body));
        rows
    }

    #[test]
    fn remux_sparse_started_audio_may_precede_the_first_video_key() {
        let ms = AVRational { num: 1, den: 1000 };
        for ts in 0..5 {
            assert!(at_video_start(ts, 5, ms));
        }
        for start in [23, 99, 100, 101, 250, 1_000, 6_000] {
            assert!(at_video_start(0, start, ms));
            assert!(at_video_start(start - 1, start, ms));
        }
        for (target, start) in [(-1, 5), (5, 5), (6, 5), (0, 0), (0, -1), (0, i64::MIN),
                               (0, 6_001), (6_000, 6_001), (99, i64::MAX)] {
            assert!(!at_video_start(target, start, ms));
        }
        let ticks = AVRational { num: 1, den: 90_000 };
        assert!(at_video_start(0, 540_000, ticks));
        assert!(!at_video_start(0, 540_001, ticks));
        assert!(at_video_start(0, 179, AVRational { num: 1001, den: 30_000 }));
        assert!(!at_video_start(0, 180, AVRational { num: 1001, den: 30_000 }));
        for (num, den) in [(0, 1), (-1, 1), (1, 0), (1, -1), (i32::MAX, 1)] {
            assert!(!at_video_start(0, i64::MAX, AVRational { num, den }));
        }
    }

    #[test]
    fn remux_sparse_failed_probe_cannot_poison_an_earlier_window() {
        let mut read = |pos: i64, data: &mut [u8]| {
            data.fill(if pos == 0 { 0x42 } else { 0x89 });
            (pos == 0).then_some(())
        };
        let mut reader = Reader {
            fetch: &mut read,
            limit: 3 * WINDOW as i64,
            start: 0,
            buf: Vec::new(),
            remaining: 3 * WINDOW,
        };
        assert_eq!(reader.uint(0, 1), Some(0x42));
        assert_eq!(reader.uint(WINDOW as i64, 1), None);
        assert_eq!(reader.uint(0, 1), Some(0x42));
    }

    #[test]
    fn remux_sparse_metadata_has_one_capped_allowance_per_attempt() {
        const MIB: u64 = 1024 * 1024;
        let mut limit = Limit::new(73);
        for prefix in [&[0x1c, 0x53, 0xbb, 0x6b, 0xff][..], &[0x1c, 0x53, 0xbb, 0x6b, 0x01], &[0x1c]] {
            limit.observe(prefix);
        }
        assert_eq!(limit.end, 73 + MIB);
        let big = [0x1c, 0x53, 0xbb, 0x6b, 0x1f, 0xff, 0xff, 0xfe];
        limit.observe(&big);
        limit.observe(&big);
        assert_eq!(limit.end, 73 + 9 * MIB);
        assert_eq!(limit.room(limit.end - 1, 4096), 1);
        assert_eq!(limit.room(limit.end, 4096), 0);
        limit.extend(73 + 24 * MIB);
        limit.observe(&big);
        assert_eq!(limit.end, 73 + 24 * MIB);
        for _ in 0..32 {
            assert!(limit.jump());
        }
        assert!(!limit.jump());
        limit.extend(73 + 24 * MIB);
        assert!(!limit.jump());
    }

    #[test]
    fn remux_sparse_uses_a_real_video_key_before_the_requested_frame() {
        for group in [false, true] {
            let data = file(group);
            for (target, expected) in [
                (1138000, 1137000),
                (603500, 603000),
                (37000, 36000),
                (1197000, 1197000),
            ] {
                let found = get(&data, target, data.len() as i64, 1_200_000_000).unwrap();
                assert_eq!(found.ts, expected);
                assert_eq!(&data[found.pos as usize..][..4], &MAGIC);
            }
        }
    }

    #[test]
    fn remux_sparse_last_cue_does_not_hide_a_nearer_key_or_require_a_successor() {
        let mut data = file(false);
        let hint = get(&data, 1_185_000, data.len() as i64, 1_200_000_000).unwrap();
        data.extend(item(&[0x1c, 0x53, 0xbb, 0x6b], &[]));
        let size = data.len() as i64;
        data[12..16].copy_from_slice(&(0x10000000 | (size - 16) as u32).to_be_bytes());
        let mut read = |pos: i64, dst: &mut [u8]| {
            dst.copy_from_slice(data.get(pos as usize..pos as usize + dst.len())?);
            Some(())
        };
        for (target, key) in [(1_186_000, hint.ts), (1_199_999, 1_197_000)] {
            let found = find(&mut read, size, 1_200_000_000, target, 1, 1000, Some(hint));
            assert_eq!(found.map(|p| p.ts), Some(key));
        }
    }

    #[test]
    fn remux_sparse_never_promotes_audio_or_untrusted_offsets() {
        let mut data = file(false);
        let len = data.len() as i64;
        for i in [0, 1, 8, 64, 1000, 65535] {
            assert!(get(&data[..i], 1138000, i as i64, 1_200_000_000).is_none());
        }
        let i = data.windows(3).position(|w| w == [0x83, 0x81, 1]).unwrap();
        data[i + 2] = 2;
        assert!(get(&data, 1138000, len, 1_200_000_000).is_none());
        assert!(get(&[255; 100], i64::MAX, i64::MAX, i64::MAX).is_none());
        assert!(get(&[0; 100], i64::MIN, 100, i64::MIN).is_none());
    }
}
