//! The native player supplies the transport snapshot. Only an authorized
//! controller asks for the additional catalogue information, lazily.
use super::{json, list, text, Play, Rc, Run, Session, Value};
use crate::runtime::{library::cards::image_url, titles};

const MINUTE: u64 = 60_000;

struct Poster {
    url: String,
    until: Option<u64>,
}

impl Poster {
    fn due(&self, now: u64) -> u64 {
        self.until.map_or(now + 30 * MINUTE, |at| at.saturating_sub(10 * MINUTE))
    }
}

pub(super) struct Info {
    source: Option<Value>,
    picture: Option<Poster>,
    busy: bool,
    retry: u64,
    due: u64,
}

impl Info {
    pub(super) fn new(who: &Session, item: &Value, now: u64) -> Self {
        // Use the viewer's known portrait immediately. A fresh series read is
        // still due on the first authorised request. Never send an episode still.
        let episode = item["Type"] == "Episode";
        let art = if episode { &item["EpisodePosterUrl"] } else { item };
        let picture = poster(image_url(who, art));
        let due = if episode { 0 } else { picture.as_ref().map_or(0, |p| p.due(now)) };
        Self { source: None, picture, busy: false, retry: 0, due }
    }

    pub(super) fn clear(&mut self) {
        self.source = None;
        self.picture = None;
    }

    fn begin(&mut self, now: u64) -> bool {
        if self.busy || now < self.due || now < self.retry { return false }
        self.busy = true;
        self.retry = now + MINUTE;
        true
    }

    fn show(&self, snapshot: &mut Value, now: u64) {
        if let Some(p) = self.picture.as_ref().filter(|p| p.until.is_none_or(|at| at > now)) {
            snapshot["posterUrl"] = p.url.clone().into();
        }
    }
}

impl Play {
    pub(super) fn native_snapshot(&self, run: &Run) -> Value {
        let value = self.host.film(json!({"do":"snapshot", "n":run.n}));
        if !value.is_null() { run.seen.replace(value); }
        run.seen.borrow().clone()
    }

    pub(crate) fn snapshot(self: &Rc<Self>) -> Option<Value> {
        let run = self.on().filter(|r| self.current(r))?;
        let mut snapshot = self.native_snapshot(&run);
        if !self.current(&run) || !snapshot.is_object() { return None }
        let now = self.ui.now();
        let episode = run.item["Type"] == "Episode";
        let key = if episode { text(&run.item["SeriesId"]) } else { run.id() };
        if !key.is_empty() && run.info.borrow_mut().begin(now) {
            let (play, mine, key) = (self.clone(), run.clone(), key.to_owned());
            self.during(&run, async move {
                if !play.current(&mine) { return }
                let result = titles::get_catalog_item(play.ui.client(), &mine.who, &key, mine.library()).await;
                if !play.current(&mine) { return }
                let mut info = mine.info.borrow_mut();
                info.busy = false;
                let Ok(fresh) = result else { return };
                if text(&fresh["Id"]) != key || (episode && fresh["Type"] != "Series") { return }
                let now = play.ui.now();
                info.picture = poster(image_url(&mine.who, &fresh)).or_else(|| {
                    if !episode { return None }
                    poster(image_url(&mine.who, &mine.item["EpisodePosterUrl"]))
                        .filter(|art| art.until.is_none_or(|at| at > now))
                });
                info.due = info.picture.as_ref().map_or(now + 30 * MINUTE, |p| p.due(now));
                info.source = Some(fresh);
            });
        }
        let cards = self.ui.cards(&run.who).ok()?;
        let overview = |item: &Value| cards.borrow().for_display(item)["Overview"].as_str().map(|s| s.trim().to_owned());
        let info = run.info.borrow();
        info.show(&mut snapshot, now);
        let description = overview(&run.item).filter(|s| !s.is_empty()).or_else(|| info.source.as_ref().and_then(overview));
        if let Some(words) = description {
            let mut size = 0;
            snapshot["overview"] = words.chars().take_while(|c| { size += c.len_utf16(); size <= 2048 }).collect::<String>().into();
        }
        Some(snapshot)
    }

    pub(crate) fn command(&self, command: &Value) -> Result<(), String> {
        let Some(run) = self.on().filter(|r| self.current(r)) else { return Err("Nothing is playing on the TV.".into()) };
        let name = text(&command["name"]).trim();
        let scoped = !text(&command["sessionId"]).is_empty();
        let snapshot = if scoped || name == "context_action" { self.native_snapshot(&run) } else { Value::Null };
        if !self.current(&run) || (scoped && command["sessionId"] != snapshot["sessionId"]) {
            return Err("Playback changed.".into())
        }
        if !command.is_object() { return Err("The TV couldn't do that.".into()) }
        // Native Next ends the current session before sending "over".
        // Refuse here so the phone gets a failure and can retry in place.
        let next_prompt = name == "context_action" && list(&snapshot["contextActions"]).iter().any(|action|
            action["name"] == "play_next" && action["id"] == text(&command["value"]).trim());
        if name == "play_next" || next_prompt {
            if let Some(words) = run.next.borrow().as_ref().and_then(|next| self.ui.watches().audio_refusal(&run.who, next)) {
                return Err(words.into());
            }
        }
        let mut message = command.clone();
        message["n"] = run.n.into();
        message["do"] = "command".into();
        match self.host.film(message) {
            Value::Null => Ok(()),
            Value::String(why) if why.is_empty() => Ok(()),
            Value::String(why) => Err(why),
            _ => Err("The TV couldn't do that.".into()),
        }
    }
}

// Decode only for validation. A signature covers the URL's original spelling.
fn decode(raw: &str) -> Option<String> {
    let mut bytes = raw.bytes();
    let mut out = Vec::new();
    while let Some(b) = bytes.next() {
        out.push(match b {
            b'%' => {
                let hi = (bytes.next()? as char).to_digit(16)?;
                let lo = (bytes.next()? as char).to_digit(16)?;
                (hi * 16 + lo) as u8
            }
            b'+' => b' ',
            _ => b,
        });
    }
    String::from_utf8(out).ok()
}

fn seconds(raw: &str) -> Option<u64> {
    let value = raw.trim().parse::<u64>().ok()?;
    (1..=9_007_199_254_740_991).contains(&value).then_some(value)
}

fn utc(raw: &str) -> Option<u64> {
    if !raw.is_ascii() || raw.len() != 16 || &raw[8..9] != "T" || &raw[15..] != "Z" { return None }
    let month = time::Month::try_from(raw[4..6].parse::<u8>().ok()?).ok()?;
    let date = time::Date::from_calendar_date(raw[..4].parse().ok()?, month, raw[6..8].parse().ok()?).ok()?;
    let time = date.with_hms(raw[9..11].parse().ok()?, raw[11..13].parse().ok()?, raw[13..15].parse().ok()?).ok()?;
    time.assume_utc().unix_timestamp().try_into().ok()
}

fn poster(url: String) -> Option<Poster> {
    if url.encode_utf16().count() > 4096 || url.contains(['\\', '#']) ||
        url.chars().any(|c| c.is_whitespace() || c.is_control()) { return None }
    let (path, query) = url.split_once('?').unwrap_or((&url, ""));
    let (scheme, rest) = path.split_once("://")?;
    let (host, route) = rest.split_once('/').unwrap_or((rest, ""));
    crate::runtime::client::root(&format!("{scheme}://{host}")).ok()?;
    if format!("/{}", decode(route)?).to_ascii_lowercase().contains("/stream/") { return None }
    let (mut exp, mut date, mut duration) = (None, None, None);
    for pair in query.split('&') {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        match decode(key)?.to_ascii_lowercase().as_str() {
            "st" | "authorization" | "accesstoken" | "access_token" | "access-token" |
            "refreshtoken" | "refresh_token" | "refresh-token" | "profiletoken" | "profile_token" |
            "profile-token" | "x-profile-token" | "sessionid" | "session_id" | "session-id" |
            "apikey" | "api_key" | "api-key" => return None,
            "exp" => exp = Some(decode(value)?),
            "x-amz-date" => date = Some(decode(value)?),
            "x-amz-expires" => duration = Some(decode(value)?),
            _ => {}
        }
    }
    let until = if let Some(raw) = exp { Some(seconds(&raw)? * 1000) }
        else if date.is_some() || duration.is_some() { Some((utc(&date?)? + seconds(&duration?)?) * 1000) }
        else { None };
    Some(Poster { url, until })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_catalogue_art_is_exposed_and_signed_spelling_is_preserved() {
        for bad in ["file:///tmp/x", "https://user@art.test/a", "https://art.test/STREAM/a",
            "https://art.test/a?st=x", "https://art.test/a?%61pi_key=x", "https://art.test/a?access_token=x",
            "https://art.test/a?X-Profile-Token=x", "https://art.test/a?sessionId=x", "https://art.test/a?exp=no",
            "https://art.test/a?X-Amz-Date=20260101T110000Z", "https://art.test/a?X-Amz-Expires=60"] {
            assert!(poster(bad.into()).is_none());
        }
        let url = "https://art.test/a%2Fb?X-Amz-Date=20260101T110000Z&X-Amz-Expires=60";
        let art = poster(url.into()).unwrap();
        assert_eq!(art.url, url);
        assert_eq!(art.until, Some(1_767_265_260_000));
    }

    #[test]
    fn refresh_is_single_flight_and_expiry_is_independent_of_retry() {
        let f = crate::runtime::client::fixture::Fixture::new(crate::runtime::client::fixture::viewer());
        let who = f.client.session().unwrap();
        let mut info = Info::new(&who, &json!({"PosterUrl":"https://art.test/a?exp=1010"}), 1_000_000);
        assert!(info.begin(1_000_000));
        assert!(!info.begin(1_000_000));
        info.busy = false;
        let mut snapshot = json!({});
        info.show(&mut snapshot, 1_009_999);
        assert!(snapshot.get("posterUrl").is_some());
        snapshot = json!({});
        info.show(&mut snapshot, 1_010_000);
        assert!(snapshot.get("posterUrl").is_none());
        assert!(!info.begin(1_059_999));
        assert!(info.begin(1_060_000));
    }
}
