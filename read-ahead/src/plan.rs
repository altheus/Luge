//! When to start, and how full the ring is.
//!
//! A Matroska file's index gives the time and byte position of every few seconds of the film, so
//! the size of each coming scene is known before the first picture. That turns "how much should be
//! buffered before starting" into a sum: enough that the download, at the speed measured now, is
//! never behind the film.

/// One index entry: film time in milliseconds, position in the file.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub ms: i64,
    pub byte: i64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Start {
    /// Bytes to hold before playing.
    pub bytes: i64,
    /// Film time from here to the first stall that no amount of memory would prevent, if any.
    pub stall_ms: Option<i64>,
}

/// Position in the file of film time `ms`, between index entries by proportion.
pub fn byte_at(index: &[Point], ms: i64) -> i64 {
    let i = index.partition_point(|p| p.ms <= ms);
    match (i.checked_sub(1).map(|i| index[i]), index.get(i)) {
        (Some(a), Some(b)) => a.byte + ((b.byte - a.byte) as i128 * (ms - a.ms) as i128 / (b.ms - a.ms).max(1) as i128) as i64,
        (Some(a), None) => a.byte,
        (None, Some(b)) => b.byte,
        (None, None) => 0,
    }
}

/// Film time held between byte positions `from` and `to`.
pub fn held_ms(index: &[Point], from: i64, to: i64) -> i64 {
    let at = |byte: i64| {
        let i = index.partition_point(|p| p.byte <= byte);
        match (i.checked_sub(1).map(|i| index[i]), index.get(i)) {
            (Some(a), Some(b)) => a.ms + ((b.ms - a.ms) as i128 * (byte - a.byte) as i128 / (b.byte - a.byte).max(1) as i128) as i64,
            (Some(a), None) => a.ms,
            (None, Some(b)) => b.ms,
            (None, None) => 0,
        }
    };
    (at(to) - at(from)).max(0)
}

/// The least to hold at `ms` before playing.
///
/// `rate` is the measured download speed in bytes a second; `memory` is the most the buffer holds;
/// `floor_ms` is what the decoder wants regardless. The speed is taken at 80%, because Wi-Fi dips.
pub fn start(index: &[Point], ms: i64, rate: i64, memory: i64, floor_ms: i64) -> Start {
    let origin = byte_at(index, ms);
    let floor = (byte_at(index, ms + floor_ms) - origin).clamp(0, memory);
    let rate = rate * 8 / 10;
    if rate <= 0 {
        return Start { bytes: memory, stall_ms: Some(0) };
    }
    let stall = |held: i64| -> Option<i64> {
        // `end` is how far the download has reached, from `origin`.
        let (mut end, mut last) = (held, ms);
        let first = index.partition_point(|p| p.ms <= ms);
        for p in &index[first..] {
            let used = p.byte - origin;
            // The buffer cannot be further ahead of the film than its size.
            end = (end + rate * (p.ms - last) / 1000).min(used + memory);
            if used > end {
                return Some(p.ms - ms);
            }
            last = p.ms;
        }
        None
    };
    if stall(floor).is_none() {
        return Start { bytes: floor, stall_ms: None };
    }
    if let Some(at) = stall(memory) {
        return Start { bytes: memory, stall_ms: Some(at) };
    }
    let (mut low, mut high) = (floor, memory);
    while high - low > 65_536 {
        let mid = low + (high - low) / 2;
        if stall(mid).is_none() { high = mid } else { low = mid }
    }
    Start { bytes: high, stall_ms: None }
}

#[cfg(test)]
mod tests {
    use super::*;
    const MB: i64 = 1_000_000;

    /// One entry a second; `mb(second)` megabytes in each.
    fn film(seconds: i64, mb: impl Fn(i64) -> i64) -> Vec<Point> {
        let mut byte = 0;
        (0..=seconds).map(|s| { let p = Point { ms: s * 1000, byte }; byte += mb(s) * MB; p }).collect()
    }

    #[test]
    fn a_fast_line_starts_on_the_floor() {
        let f = film(600, |_| 8);
        assert_eq!(start(&f, 0, 25 * MB, 96 * MB, 700), Start { bytes: 5_600_000, stall_ms: None });
    }

    #[test]
    fn a_heavy_scene_ahead_is_paid_for_before_starting() {
        // 8 MB/s film, 12 MB/s for ten seconds at 0:30. A line good for 10 MB/s gains nothing at
        // the 80% it is trusted for, so the scene's extra 40 MB must be held from the start.
        let f = film(600, |s| if (30..40).contains(&s) { 12 } else { 8 });
        let s = start(&f, 0, 10 * MB, 96 * MB, 700);
        assert_eq!(s.stall_ms, None);
        assert!((40 * MB..41 * MB).contains(&s.bytes), "{s:?}");
    }

    #[test]
    fn a_line_slower_than_the_film_says_when_it_stalls() {
        let f = film(600, |_| 8);
        let s = start(&f, 0, 5 * MB, 96 * MB, 700);
        assert_eq!(s.bytes, 96 * MB);
        assert_eq!(s.stall_ms, Some(25_000));
    }

    #[test]
    fn time_and_bytes_convert_both_ways() {
        let f = film(100, |_| 8);
        assert_eq!(byte_at(&f, 1500), 12 * MB);
        assert_eq!(held_ms(&f, 12 * MB, 28 * MB), 2000);
    }

    #[test]
    fn the_end_of_the_film_needs_nothing_more() {
        let f = film(10, |_| 8);
        assert_eq!(start(&f, 10_000, 5 * MB, 96 * MB, 700).bytes, 0);
    }
}
