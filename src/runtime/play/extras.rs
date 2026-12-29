//! Deliver each piece as it arrives. Older servers reject an entire settings
//! read if even one key is unknown. The native player owns the extras deadline.
use super::{json, list, text, Cell, Play, Rc, Run, Value};
use crate::runtime::{catalog::episodes, prefs::{settings, style}, titles};

#[derive(Clone, Copy)]
enum Extra {
    Setting(&'static str, &'static str),
    Continue(&'static str),
    Markers,
    Next,
    Previous,
}

const EXTRAS: &[Extra] = &[
    Extra::Continue("playback.next_up_enabled"),
    Extra::Continue("playback.auto_play_next"),
    Extra::Setting("prompt", "playback.next_up_prompt_seconds"),
    Extra::Setting("intro", "playback.intro_skip_mode"),
    Extra::Setting("credits", "playback.auto_skip_credits"),
    Extra::Setting("recap", "playback.auto_skip_recap"),
    Extra::Setting("skip_back", "player.video_skip_back_seconds"),
    Extra::Setting("skip_forward", "player.video_skip_forward_seconds"),
    // Luge has no PalmServiceBridge. Use the app's caption style and brightness.
    Extra::Setting("look", "playback.subtitle_appearance"),
    Extra::Setting("bright", style::BRIGHTNESS_KEY),
    Extra::Markers, Extra::Next, Extra::Previous,
];

impl Play {
    pub(super) fn extras(self: &Rc<Self>, mine: &Rc<Run>) {
        let pending = Rc::new(Cell::new(EXTRAS.len()));
        let enabled = Rc::new(Cell::new(None));
        for &extra in EXTRAS {
            let (play, run, pending, enabled) = (self.clone(), mine.clone(), pending.clone(), enabled.clone());
            self.during(mine, async move {
                if !play.current(&run) { return }
                let more = play.read(&run, extra, &enabled).await;
                if !play.current(&run) { return }
                if let Some(data) = more {
                    play.host.film(json!({"do":"extras", "n":run.n, "extras":data}));
                }
                pending.set(pending.get() - 1);
                if pending.get() == 0 && play.current(&run) {
                    play.host.film(json!({"do":"extras", "n":run.n, "extras":{"all":true}}));
                }
            });
        }
    }

    async fn read(&self, run: &Run, extra: Extra, enabled: &Cell<Option<(&'static str, Option<bool>)>>) -> Option<Value> {
        // The room owns episode transitions, seeks and skips. Keep local caption and display preferences.
        if run.room.is_some() && !matches!(extra, Extra::Setting("look" | "bright" | "skip_back" | "skip_forward", _)) {
            return None
        }
        match extra {
            Extra::Setting(name, key) => {
                let rows = self.ui.effective(&run.who, &[key]).await.ok();
                let value = rows.as_ref().map(|r| &r[key]["value"]).unwrap_or(&Value::Null);
                let value = match name {
                    "look" => style::parse_appearance(value),
                    "bright" => settings::subtitle_brightness(rows.as_ref())["value"].clone(),
                    _ => value.clone(),
                };
                (!value.is_null()).then(|| json!({(name):value}))
            }
            Extra::Continue(key) => {
                // A shuffle owns its queue. An unavailable episode-card
                // preference must not delay its next item.
                if run.shuffle.is_some() && key == "playback.next_up_enabled" { return None }
                let value = self.ui.effective(&run.who, &[key]).await.ok()
                    .and_then(|rows| rows[key]["value"].as_bool());
                if run.shuffle.is_some() {
                    return Some(json!({"show_next":true,"plays_on":value == Some(true)}))
                }
                let (prior, first) = enabled.replace(Some((key, value)))?;
                let (show, auto) = if prior == "playback.next_up_enabled" { (first, value) } else { (value, first) };
                // A failed read is not proof that this server predates the visibility setting.
                let visible = match show {
                    Some(on) => on,
                    None if auto.is_some() && self.current(run) =>
                        self.ui.client().get(&run.who, settings::CONTRACT).await
                            .is_ok_and(|doc| matches!(doc["revision"].as_u64(), Some(1..=32))),
                    None => false,
                };
                Some(json!({"show_next":visible,"plays_on":visible && auto == Some(true)}))
            }
            Extra::Markers => {
                let watch = run.watch.wait().await;
                if !self.current(run) || watch.is_some_and(|w| list(&w["versions"]).iter()
                    .any(|v| v.get("marker_segments").is_some())) { return None }
                let markers = titles::get_markers(self.ui.client(), &run.who, run.id()).await.ok()?;
                (!markers.is_null()).then(|| json!({"markers":markers}))
            }
            Extra::Next | Extra::Previous => {
                let next = matches!(extra, Extra::Next);
                let item = self.neighbour(run, next).await?;
                if !self.current(run) { return None }
                let title = self.title(&run.who, &item, &Value::Null)?;
                let (name, slot) = if next { ("next", &run.next) } else { ("previous", &run.previous) };
                slot.replace(Some(item));
                Some(json!({(name):title}))
            }
        }
    }

    async fn neighbour(&self, run: &Run, next: bool) -> Option<Value> {
        if let Some(pick) = &run.shuffle {
            return if next { pick.upcoming(&self.ui, &run.who).await } else { None };
        }
        let series = text(&run.item["SeriesId"]);
        let season = run.item["ParentIndexNumber"].as_i64()?;
        let number = run.item["IndexNumber"].as_i64()?;
        if series.is_empty() { return None }
        let client = self.ui.client();
        let season_rows = |n| titles::get_episodes(client, &run.who, series, n, run.library());
        let rows = season_rows(season.try_into().ok()?).await.ok()?;
        let here = if next { episodes::next_episode_after(list(&rows), season, number) }
            else { episodes::previous_episode_before(list(&rows), number) };
        if here.is_some() || (!next && season <= 1) { return here.cloned() }
        if !self.current(run) { return None }
        let seasons = titles::get_seasons(client, &run.who, series, run.library()).await.ok()?;
        let numbers = list(&seasons).iter().filter_map(|s| s["IndexNumber"].as_i64());
        let other = if next { numbers.filter(|&n| n > season).min()? }
            else { numbers.filter(|&n| n > 0 && n < season).max()? };
        if !self.current(run) { return None }
        let rows = season_rows(other.try_into().ok()?).await.ok()?;
        if next { episodes::first_episode_of_season(list(&rows)).cloned() }
        else { episodes::last_episode_of_season(list(&rows)).cloned() }
    }
}
