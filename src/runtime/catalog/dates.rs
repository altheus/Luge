//! Air dates are civil days. The caller supplies local today and, when
//! available, zone offsets in minutes east of UTC at the given Unix second.
use super::text;
use serde_json::{json, Value};
use time::{format_description::well_known::Rfc3339, Date, Duration, OffsetDateTime};

pub(crate) type ZoneLookup<'a> = dyn Fn(Option<&str>, i64) -> Option<i32> + 'a;

pub(super) fn day_shape(raw: &str) -> bool {
    raw.len() == 10 && raw.bytes().enumerate().all(|(i, b)| match i {
        4 | 7 => b == b'-',
        _ => b.is_ascii_digit(),
    })
}

pub(crate) fn calendar_day(raw: &str) -> Option<Date> {
    let day = raw.trim().split('T').next()?;
    if !day_shape(day) { return None }
    let year = day[..4].parse::<i32>().ok()?;
    // The old Date(year, month, day) maps 0..99 into the 1900s, failing its round trip.
    if year < 100 { return None }
    let month = day[5..7].parse::<u8>().ok()?.try_into().ok()?;
    Date::from_calendar_date(year, month, day[8..].parse().ok()?).ok()
}

// ISO 24:00 names the beginning of the following civil day. Roll the
// date before applying the offset or resolving the local clock across DST.
fn end_of_day(raw: &str) -> Option<String> {
    if !matches!(raw.as_bytes().get(10), Some(b'T' | b't' | b' ')) { return None }
    let next = calendar_day(raw.get(..10)?)?.next_day()?;
    let mut zone = raw.get(11..)?.strip_prefix("24:00")?;
    if let Some(seconds) = zone.strip_prefix(":00") {
        zone = seconds;
        if let Some(fraction) = seconds.strip_prefix('.') {
            zone = fraction.trim_start_matches('0');
            if zone.len() == fraction.len() { return None }
        }
    }
    if zone.is_empty() || matches!(zone, "Z" | "z") {
        return Some(format!("{next}T00:00:00{zone}"));
    }
    let sign = zone.get(..1)?;
    if !matches!(sign, "+" | "-") { return None }
    let hours = zone.get(1..3)?;
    let tail = zone.get(3..)?;
    let minutes = tail.strip_prefix(':').unwrap_or(tail);
    if minutes.len() != 2 || !hours.bytes().chain(minutes.bytes()).all(|b| b.is_ascii_digit()) {
        return None;
    }
    if hours > "23" || minutes > "59" { return None }
    Some(format!("{next}T00:00:00{sign}{hours}:{minutes}"))
}

pub(super) fn timestamp_ms(raw: &str) -> Option<i128> {
    let normalized;
    let raw = if raw.get(11..13) == Some("24") {
        normalized = end_of_day(raw)?;
        normalized.as_str()
    } else { raw };
    if day_shape(raw) {
        return Some(i128::from(calendar_day(raw)?.midnight().assume_utc().unix_timestamp()) * 1000);
    }
    if let Ok(instant) = OffsetDateTime::parse(raw, &Rfc3339) {
        return Some(instant.unix_timestamp_nanos().div_euclid(1_000_000));
    }

    // Date.parse treats an ISO date-time without an offset as local time.
    // Parse the fields with a placeholder Z, then resolve the wall clock on
    // that date (including its DST rules) before comparing it to other stamps.
    if !matches!(raw.as_bytes().get(10), Some(b'T' | b't' | b' ')) { return None }
    let suffix = if raw.len() == 16 { ":00Z" } else { "Z" };
    let wall = OffsetDateTime::parse(&format!("{raw}{suffix}"), &Rfc3339).ok()?;
    // SAFETY: tm contains only integer and pointer fields, all valid when
    // zeroed. mktime receives a writable local value and retains no pointer.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    tm.tm_year = wall.year() - 1900;
    tm.tm_mon = wall.month() as i32 - 1;
    tm.tm_mday = i32::from(wall.day());
    tm.tm_hour = i32::from(wall.hour());
    tm.tm_min = i32::from(wall.minute());
    tm.tm_sec = i32::from(wall.second());
    tm.tm_isdst = -1;
    tm.tm_wday = -1;
    // SAFETY: all input fields are initialized above and tm is exclusively borrowed.
    let seconds = unsafe { libc::mktime(&mut tm) };
    // -1 is also a valid time just before the epoch. A successful conversion sets wday.
    if seconds == -1 && tm.tm_wday == -1 { return None }
    Some(i128::from(seconds) * 1000 + i128::from(wall.millisecond()))
}

pub(crate) fn format_air_date(day: Date) -> String {
    format!("{} {}, {}", &day.month().to_string()[..3], day.day(), day.year())
}

pub(crate) fn episode_label(mode: &str, raw: &str, fallback: &str) -> String {
    if mode == "air_date" {
        if let Some(day) = calendar_day(raw) { return format_air_date(day) }
    }
    fallback.to_owned()
}

fn viewer_date(day: Date, time: &str, zone: &str, offset: &ZoneLookup<'_>) -> Option<Date> {
    if zone.is_empty() { return None }
    let (hour, rest) = time.split_once(':')?;
    let minute = rest.get(..2)?;
    if !(1..=2).contains(&hour.len()) || !hour.bytes().chain(minute.bytes()).all(|b| b.is_ascii_digit()) {
        return None;
    }
    let minutes = hour.parse::<i64>().ok()? * 60 + minute.parse::<i64>().ok()?;
    let wanted = day.midnight().assume_utc().unix_timestamp() + minutes * 60;
    let mut instant = wanted;
    // Re-evaluate the broadcaster's offset once across a DST boundary.
    for _ in 0..2 {
        instant = wanted - i64::from(offset(Some(zone), instant)?) * 60;
    }
    let local = instant + i64::from(offset(None, instant)?) * 60;
    OffsetDateTime::from_unix_timestamp(local).ok().map(|t| t.date())
}

pub(crate) fn airing_day(raw: &str, schedule: &Value, offset: &ZoneLookup<'_>) -> Option<String> {
    let day = calendar_day(raw)?;
    let time = text(&schedule["AirTime"]).trim();
    let zone = text(&schedule["AirTimezone"]).trim();
    Some(viewer_date(day, time, zone, offset).unwrap_or(day).to_string())
}

pub(crate) fn on_viewers_day(item: &Value, schedule: &Value, offset: &ZoneLookup<'_>) -> Value {
    let mut next = item.clone();
    if let Some(day) = airing_day(text(&item["AirDate"]), schedule, offset) {
        next["AirDate"] = json!(day);
    }
    next
}

pub(crate) fn next_airing_day(
    series: &Value, gaps: &[Value], today: &str, offset: &ZoneLookup<'_>,
) -> Option<String> {
    let event = &series["UpcomingEvent"];
    let time = event["AirTime"].as_str().unwrap_or_else(|| text(&series["AirTime"]));
    let schedule = json!({"AirTime":time, "AirTimezone":series["AirTimezone"]});
    let upcoming = airing_day(text(&event["AirDate"]), &schedule, offset);
    gaps.iter().filter_map(|gap| airing_day(text(&gap["AirDate"]), series, offset))
        .chain(upcoming).filter(|day| day.as_str() >= today).min()
}

pub(crate) fn next_episode_text(raw: &str, today: &str) -> String {
    let (Some(day), Some(start)) = (calendar_day(raw), calendar_day(today)) else {
        return String::new();
    };
    let label = match day - start {
        d if d < Duration::ZERO => return String::new(),
        d if d == Duration::ZERO => "today".to_owned(),
        d if d == Duration::days(1) => "tomorrow".to_owned(),
        d if d < Duration::weeks(1) => day.weekday().to_string(),
        _ => format_air_date(day),
    };
    format!("Next episode {label}")
}

pub(crate) fn airing_seasons(seasons: &[Value], latest: i64) -> Vec<Value> {
    let mut rows: Vec<_> = seasons.iter()
        .filter(|s| super::episodes::season_number(s) >= latest.max(1)).cloned().collect();
    rows.sort_by_key(super::episodes::season_number);
    rows
}
