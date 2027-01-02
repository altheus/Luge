//! Release calendar. The bridge supplies the local civil date, fetches the
//! server's local-day groups and projects each raw item through shared card().
use serde_json::{json, Value};
use time::{Date, Duration};

#[cfg(test)]
mod tests;

const FILTERS: [(&str, &str); 3] = [
    ("following", "Following"),
    ("trending", "Trending"),
    ("all", "All"),
];

#[derive(Default)]
pub(super) struct Calendar {
    day: Option<Date>,
    filter: &'static str,
    days: Value,
    have: Option<(Date, &'static str)>,
    busy: bool,
    error: String,
    serial: u64,
    pending: Option<u64>,
    active: bool,
}

fn date(value: &Value) -> Option<Date> {
    let mut parts = value.as_str()?.split('-');
    let year = parts.next()?.parse().ok()?;
    let month = parts.next()?.parse::<u8>().ok()?.try_into().ok()?;
    let day = parts.next()?.parse().ok()?;
    Date::from_calendar_date(year, month, day).ok()
}

fn monday(day: Date) -> Date {
    day - Duration::days(i64::from(day.weekday().number_days_from_monday()))
}

impl Calendar {
    pub(super) fn handle(&mut self, e: &Value) -> Vec<Value> {
        let op = e["op"].as_str().unwrap_or_default();
        match op {
            "forget" => {
                *self = Self { serial: self.serial, ..Self::default() };
                return vec![];
            }
            "leave" => {
                self.active = false;
                self.pending = None;
                return vec![];
            }
            "show" => self.active = true,
            _ if !self.active => return vec![],
            _ => {}
        }
        let Some(today) = date(&e["today"]) else { return vec![] };
        let mut day = self.day.unwrap_or(today);
        let mut effects = Vec::new();
        let mut read = true;
        match op {
            "show" => {
                let before = e["before"].as_str().or_else(|| e["before"]["kind"].as_str());
                if self.day.is_none() || !matches!(before, Some("film" | "series" | "calendar")) {
                    day = today;
                    self.filter = "all";
                }
            }
            "calDay" => {
                let Some(to) = date(&e["arg"]) else { return vec![] };
                if monday(to) != monday(day) { return vec![] }
                day = to;
                read = false;
            }
            "calWeek" => {
                let Some(by @ (-1 | 1)) = e["arg"].as_i64() else { return vec![] };
                day = monday(day) + Duration::weeks(by);
            }
            "calToday" => day = today,
            "calFilter" => {
                let Some(&(to, _)) = FILTERS.iter().find(|(id, _)| e["arg"] == *id) else {
                    return vec![];
                };
                if self.filter == to { return vec![] }
                self.filter = to;
            }
            "badgesReady" => read = false,
            "calRetry" if !self.busy => {}
            "reply" => {
                if self.pending.is_none() || self.pending != e["ticket"].as_u64() {
                    return vec![];
                }
                self.pending = None;
                read = false;
                if let Some(reason) = e["error"].as_str() {
                    // The bridge sends safe errorReason for a load, or the
                    // complete errorText for a background refresh.
                    if self.busy {
                        self.have = None;
                        self.error = if reason.is_empty() { "Something went wrong." } else { reason }.into();
                    } else {
                        let words = if reason.is_empty() { "Couldn't load the release calendar." } else { reason };
                        effects.push(json!({"op":"notice", "words":words}));
                    }
                } else {
                    self.days = e["days"].clone();
                    self.have = Some((monday(day), self.filter));
                    self.error.clear();
                }
                self.busy = false;
            }
            _ => return vec![],
        }
        self.day = Some(day);
        let week = monday(day);
        if read {
            self.serial += 1;
            self.pending = Some(self.serial);
            self.busy = self.have != Some((week, self.filter));
            if op != "calRetry" { self.error.clear(); }
        }
        effects.push(json!({"op":"draw", "data":self.draw(day, today)}));
        if read {
            effects.push(json!({
                "op":"fetch", "ticket":self.serial, "filter":self.filter,
                "start":week.to_string(), "end":(week + Duration::days(6)).to_string()
            }));
        }
        effects
    }

    fn items(&self, key: &str) -> &[Value] {
        self.days.as_array()
            .and_then(|days| days.iter().find(|d| d["date"] == key))
            .and_then(|d| d["items"].as_array())
            .map(Vec::as_slice)
            .unwrap_or_default()
    }

    fn draw(&self, day: Date, today: Date) -> Value {
        let week = monday(day);
        let thursday = week + Duration::days(3);
        let filters: Vec<_> = FILTERS.iter().map(|&(what, label)| {
            json!({"what":what, "label":label, "on":what == self.filter})
        }).collect();
        let days: Vec<_> = (0..7).map(|offset| {
            let d = week + Duration::days(offset);
            let key = d.to_string();
            let count = match self.items(&key).len() {
                0 => "—".to_owned(),
                1 => "1 title".to_owned(),
                n => format!("{n} titles"),
            };
            json!({"what":key, "name":&d.weekday().to_string()[..3],
                   "number":d.day().to_string(), "count":count, "on":d == day})
        }).collect();
        let shown = if self.busy || !self.error.is_empty() { &[][..] } else { self.items(&day.to_string()) };
        let heading = if shown.is_empty() { String::new() } else {
            format!("{}, {} {}", day.weekday(), day.month(), day.day())
        };
        json!({
            "filters":filters, "days":days, "today":week != monday(today),
            "month":format!("{} {}", thursday.month(), thursday.year()), "heading":heading,
            "cards":shown.iter().map(release).collect::<Vec<_>>(), "busy":self.busy, "error":self.error
        })
    }
}

fn capital(words: &str) -> String {
    let mut result = String::new();
    let mut first = true;
    for ch in words.chars() {
        if first { result.extend(ch.to_uppercase()); } else { result.push(ch); }
        first = ch.is_whitespace();
    }
    result
}

fn release(item: &Value) -> Value {
    let episode = item["type"].as_str().is_some_and(|s| s.eq_ignore_ascii_case("episode"));
    use super::library::cards::heading_text;
    let name = heading_text(&item["episodeTitle"]).or_else(|| heading_text(&item["title"]));
    let mut card = json!({
        "Id":item["contentId"], "Name":name, "Type":if episode { "Episode" } else { "Movie" },
        "UserData":{"Played":item["watched"]}
    });
    for (from, to) in [
        ("posterThumbhash", "PosterThumbhash"), ("posterUrl", "PosterUrl"), ("logoUrl", "LogoUrl"),
        ("episodeNumber", "IndexNumber"), ("seasonNumber", "ParentIndexNumber"),
    ] {
        if let Some(value) = item.get(from) { card[to] = value.clone(); }
    }
    if let Some(year) = item["airDate"].as_str().and_then(|s| s.get(..4))
        .and_then(|s| s.parse::<u32>().ok()).filter(|&y| y != 0) {
        card["ProductionYear"] = json!(year);
    }
    if episode {
        card["SeriesName"] = item["title"].clone();
        if let Some(id) = item.get("seriesId") { card["SeriesId"] = id.clone(); }
    }
    let mut marks = Vec::new();
    if let Some(at) = item["airTime"].as_str().filter(|s| !s.is_empty()) {
        marks.push(capital(at));
    }
    if let Some(badges) = item["badges"].as_array() {
        marks.extend(badges.iter().filter_map(Value::as_str).map(|s| capital(&s.replace('_', " "))));
    }
    json!({"card":card, "marks":marks})
}
