//! The film for a phone that controls this television: what plays, and what it may ask for.
use super::{desk::Desk, id, index, list, num, order, play::{Play, SWITCHING}, text, yes};
use serde_json::{json, Value};
use spool_handoff::{Command, State};

impl Play {
    pub fn snapshot(&self, desk: &Desk, now: u64) -> Value {
        let (watch, files) = (&self.watch, self.files());
        let title = |v: &Value, own: &str| if text(v).is_empty() { self.open["title"][own].clone() } else { v.clone() };
        let shown = |t: &Value| self.order.as_ref().is_some_and(|o| o.subtitles.iter().any(|s| s.id == order::subtitle_id(num(&t["combined_index"]).unwrap_or(-1.0) as i64)));
        let sounds: Vec<Value> = if self.order.is_none() { Vec::new() } else { list(&self.file["audio_tracks"]).iter().enumerate().map(|(n, t)| json!({ "trackId": index(t, n), "title": self.dress["sounds"][n] })).collect() };
        let subtitles: Vec<Value> = self.inventory().iter().filter(|t| shown(t)).map(|t| {
            let said = &self.dress["subtitles"][id(&t["combined_index"])];
            let detail: Vec<&str> = [text(&said["second"]), if yes(&t["hearing_impaired"]) { "SDH" } else { "" }, if yes(&t["forced"]) { "Forced" } else { "" }].into_iter().filter(|w| !w.is_empty()).collect();
            json!({ "trackId": t["combined_index"], "title": said["name"], "detail": detail.join(" · ") })
        }).collect();
        let qualities: Vec<Value> = files.iter().map(|f| json!({ "id": quality(f), "label": self.dress["files"][id(&f["file_id"])] })).collect();
        let duration = self.active.as_ref().and_then(|a| num(&a.plan["source"]["duration_seconds"])).or_else(|| num(&self.file["duration"])).unwrap_or(0.0);
        let at = self.seconds(now);
        let (at, duration) = super::parts::Parts::of(watch, &self.file).and_then(|p| p.clock(at)).unwrap_or((at, duration));
        json!({
            "contentId": self.open["item"], "sessionId": self.active.as_ref().map(|a| a.session()), "title": title(&watch["title"], "name"), "subtitle": title(&watch["series_title"], "series"),
            "currentTime": at, "duration": duration, "isPlaying": self.started && self.state == State::Playing, "isLoading": !self.started, "isBuffering": self.started && self.state == State::Buffering,
            "contextActions": if self.started && !self.busy() { desk.prompt.actions(&self.order_id) } else { Vec::new() },
            "audioTracks": sounds, "selectedAudioTrackId": self.sound, "subtitleTracks": subtitles, "selectedSubtitleTrackId": self.subtitle,
            "qualityOptions": qualities, "activeQualityId": if files.is_empty() { "original".into() } else { quality(&self.file) }, "isQualitySwitching": self.switching(), "playbackSpeed": 1, "isMuted": false,
            "hasNextEpisode": !yes(&self.open["shuffle"]) && self.extras["next"].is_object(),
            "nextEpisodeTitle": if yes(&self.open["shuffle"]) { &Value::Null } else { &self.extras["next"]["name"] },
        })
    }
    /// What a phone asks for. The answer: null, or why not.
    pub fn command(&mut self, desk: &mut Desk, now: u64, asked: &Value) -> Value {
        match self.obey(desk, now, asked) { Ok(()) => Value::Null, Err(why) => why.into() }
    }
    fn obey(&mut self, desk: &mut Desk, now: u64, asked: &Value) -> Result<(), &'static str> {
        let (what, track) = (text(&asked["name"]), num(&asked["trackId"]).map(|n| n as i64));
        let selection = matches!(what, "select_audio_track" | "select_subtitle_track" | "set_quality");
        if selection && (self.order.is_none() || self.active.is_none() || self.busy()) { return Err(SWITCHING) }
        // The runtime snapshot may predate a switch in the same run.
        if selection && !asked["sessionId"].is_null() && self.active.as_ref().is_none_or(|a| {
            let session = a.session();
            session.is_empty() || asked["sessionId"] != session
        }) {
            return Err("Playback changed.")
        }
        match what {
            "play" => self.pause(desk, false),
            "pause" => self.pause(desk, true),
            "play_pause" => self.pause(desk, !self.wants_pause()),
            "seek" => self.seek(desk, now, (num(&asked["seconds"]).ok_or("No position given.")?.max(0.0) * 1000.0).round() as u64)?,
            "stop" => self.stop_requested(desk, now),
            "context_action" => {
                if !self.started || self.busy() || !desk.prompt.press(&self.order_id, text(&asked["value"])) {
                    return Err("This action is no longer available.");
                }
            }
            "play_next" if yes(&self.open["shuffle"]) => return Err("Use the shuffle controls on the TV."),
            "play_next" => if !self.next() { return Err("There's no next episode.") },
            "select_audio_track" => {
                let at = track.ok_or("That audio track isn't available.")?;
                if asked["trackId"].as_f64() != Some(at as f64) || super::pick::audio_row(&self.file, at).is_none()
                    || !self.order.as_ref().is_some_and(|o| o.audio.iter().any(|a| a.id == order::sound_id(at))) {
                    return Err("That audio track isn't available.")
                }
                if Some(at) != self.sound || self.phone_audio.wanted.is_some() {
                    if self.started { self.phone_audio.request(at); }
                    self.pick(desk, now, Some(at), self.subtitle)
                }
            }
            "select_subtitle_track" => {
                let at = track.filter(|at| *at >= 0);
                if let Some(at) = at {
                    let there = self.inventory().iter().find(|t| num(&t["combined_index"]) == Some(at as f64)).ok_or("That subtitle track isn't available.")?;
                    if order::unplayable(there) { return Err("The TV can't show that subtitle format.") }
                    if !self.order.as_ref().is_some_and(|o| o.subtitles.iter().any(|s| s.id == order::subtitle_id(at))) { return Err("That subtitle track isn't available.") }
                }
                // Off and an explicit re-selection must reach the player even
                // when the underlying track is unchanged beneath a preview.
                // Omitting audio distinguishes Off from an audio-only change.
                if at.is_none() && self.subtitle.is_none() {
                    self.subtitles_off(desk)
                } else if at != self.subtitle || self.started && self.order.as_ref().is_some_and(|o| o.caption_tools.is_some()) {
                    self.pick(desk, now, None, at)
                }
            }
            "set_quality" => {
                let wanted = text(&asked["value"]);
                if wanted.is_empty() { return Err("No quality given.") }
                if wanted.eq_ignore_ascii_case("auto") || wanted.eq_ignore_ascii_case("original") { return Ok(()) }
                // A lower step would be a conversion, which is never asked for.
                let file = self.files().into_iter().find(|f| quality(f) == wanted).cloned().ok_or("Only original files play here.")?;
                if id(&file["file_id"]) != id(&self.file["file_id"]) {
                    self.switch(desk, now, file)?
                }
            }
            _ => return Err("Not available in this player."),
        }
        Ok(())
    }
    /// Other tracks. A film without a picture yet is ordered again with them.
    fn pick(&mut self, desk: &mut Desk, now: u64, sound: Option<i64>, subtitle: Option<i64>) {
        let (audio, subtitle) = (sound.map(order::sound_id), subtitle.map(order::subtitle_id));
        // A request alone is never a preference. Save only the observed
        // selection reported back by the mounted player for this order.
        if sound.is_none() {
            self.tracks(desk, None, subtitle.as_deref());
        } else if !self.started {
            self.sound = sound;
            self.phone_audio.opening = sound;
            self.explicit_audio = true;
        }
        if self.started { desk.player(Command::Tracks { order_id: self.order_id.clone(), audio, subtitle, secondary_subtitle: self.secondary_subtitle() }) } else { self.order_again(desk, now) }
    }
}
/// A file of the title, as a phone names a quality.
fn quality(file: &Value) -> String { format!("file-{}", id(&file["file_id"])) }

pub(super) const NO_MIX: &str = "That audio mix isn't available. Choose audio in Options.";

// Plyn reports the observed tracks after a command, possibly coalescing
// several commands into a single frame. A superseded echo must not become
// a new local pick. Discard the fence on acknowledgement or a new order.
#[derive(Default)]
pub(super) struct PhoneAudio {
    pub(super) opening: Option<i64>,
    wanted: Option<i64>,
    earlier: Vec<i64>,
}

impl PhoneAudio {
    fn request(&mut self, at: i64) {
        self.opening = None;
        if let Some(old) = self.wanted.replace(at) {
            if !self.earlier.contains(&old) { self.earlier.push(old); }
        }
    }

    pub(super) fn refused(&mut self, at: i64) {
        if self.wanted == Some(at) {
            *self = Self::default();
        } else {
            self.earlier.retain(|&other| other != at);
        }
    }

    pub(super) fn superseded(&mut self, at: i64) -> bool {
        if self.wanted != Some(at) {
            if let Some(i) = self.earlier.iter().position(|old| *old == at) {
                self.earlier.swap_remove(i);
                return true
            }
        }
        *self = Self::default();
        false
    }
}
