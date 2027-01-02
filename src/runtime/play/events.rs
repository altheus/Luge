use super::{json, playback, text, Launch, Play, Rc, Run, Value};
use crate::runtime::client::Request;

impl Play {
    #[cfg(test)]
    pub(crate) fn action(self: &Rc<Self>, name: &str, args: &[Value]) -> bool {
        if name != "__film" { return false }
        match args.first() {
            Some(Value::String(raw)) => if let Ok(message) = serde_json::from_str(raw) { self.event(&message) },
            Some(message) => self.event(message),
            None => {}
        }
        true
    }

    pub(crate) fn event(self: &Rc<Self>, message: &Value) {
        let kind = text(&message["is"]);
        if kind == "log" {
            self.host.log(&format!("film: {}", text(&message["words"])));
            return
        }
        let Some(n) = message["n"].as_u64() else { return };
        let Some(run) = self.runs.borrow().get(&n).cloned() else { return };
        match kind {
            "captionTool" | "captionGone" | "captionTerminal" => self.caption_event(&run, message),
            "upperPrefs" => self.upper_edit(&run, message),
            "roomPress" if run.room.is_some() && self.current(&run) => {
                let mut queue = run.press.borrow_mut();
                if queue.len() < 8 {
                    queue.push_back(message.clone());
                } else {
                    drop(queue);
                    if let Some(key) = message["control"].as_str() { self.room_result(n, key, false); }
                    self.ui.notice("Wait for Watch Together to catch up.");
                }
            }
            "stopped" => self.stopped(&run),
            "over" => self.over(&run, message),
            "ask" => {
                let (play, message) = (self.clone(), message.clone());
                self.ui.spawn(async move { play.answer(&run, &message).await; });
            }
            "storedLost" if self.current(&run) => {
                let pick = &run.choices["storedSubtitle"];
                if pick.is_object() && message["pick"] == *pick {
                    self.host.details().stored_track_unavailable(&run.who, &run.item, pick);
                }
            }
            "sound" if self.current(&run) => self.remember_audio(&run, message),
            "subtitle" if self.current(&run) => {
                // A pick already sent to Silo can be acknowledged after Next.
                // Its cache invalidation still belongs to the original viewer.
                let (play, message) = (self.clone(), message.clone());
                self.ui.spawn(async move { play.remember(&run, &message).await; });
            }
            "dress" | "cast" => {
                let (play, mine, message) = (self.clone(), run.clone(), message.clone());
                self.during(&run, async move {
                    if !play.current(&mine) { return }
                    if message["is"] == "dress" { play.dress(&mine, &message).await; }
                    else { play.cast(&mine, &message["order"]).await; }
                });
            }
            _ => {}
        }
    }

    // Even a late start needs an answer. Films owns the request ID and stops
    // a session that arrived after its play left, without inventing a position.
    async fn answer(&self, run: &Run, message: &Value) {
        let mut reply = json!({"do":"answer", "id":message["id"], "status":0, "body":"", "wait":null, "heads":{}});
        if let Some(req) = request(message, self.current(run)) {
            // Start the independent defaults read alongside the first plan.
            // Keep the timeout at dress, and skip loans and copies with a declared DV profile.
            if req.method == "POST" && req.path == "/playback/start" && run.item["Type"] == "Movie"
                && !run.who.temporary() && run.opening_subtitles.borrow().is_none()
                && run.watch.ready().flatten().is_some_and(|watch| super::list(&watch["versions"])
                    .iter().all(|file| file["video_tracks"][0]["dv_profile"].is_null())) {
                run.opening_subtitles.replace(self.host.details().begin_subtitle_preferences(&run.who));
            }
            // The final position can outlive the controls. Only a validated
            // stop may renew after close, and only for the same live owner.
            let stop = req.stop();
            let retired = || if stop { !self.owns(run) } else { !self.current(run) };
            match self.ui.client().response(&run.who, &req, &retired).await {
                Ok(data) => {
                    reply["status"] = data.status.into();
                    reply["body"] = String::from_utf8_lossy(&data.body).into_owned().into();
                    if let Some((_, wait)) = data.heads.iter().find(|(k, _)| k.eq_ignore_ascii_case("retry-after")) {
                        reply["wait"] = wait.trim().into();
                    }
                }
                Err(error) => reply["status"] = error.status().unwrap_or_default().into(),
            }
            if self.current(run) {
                if let Ok(heads) = self.host.account_headers(&run.who) { reply["heads"] = heads; }
            }
        }
        self.host.film(reply);
    }

    // Reserve the write while this event still owns the run. Back or
    // Next can clear run.watch before the executor polls another task.
    fn remember_audio(self: &Rc<Self>, run: &Rc<Run>, message: &Value) {
        let Some(Some(watch)) = run.watch.ready() else { return };
        let key = playback::audio::key(&run.item);
        if key.is_empty() || !playback::audio::matches_watch(&run.item, &watch) {
            self.ui.notice(playback::audio::FAILED);
            return
        }
        let track = &message["track"];
        let ordinal = message.get("ordinal").unwrap_or(&message["index"]);
        let Some(index) = crate::runtime::prefs::tracks::audio_id(ordinal) else { return };
        if !track.is_object() { return }
        let details = self.host.details();
        details.clear_audio_overrides(&run.who, key);
        // The server stores an ordinal. A sparse player ID only identifies
        // the stream on this particular mounted order.
        let mut saved = track.clone();
        saved["index"] = index.into();
        let done = playback::save_audio_preference(&self.ui, &run.who, key, &saved);
        let (play, run) = (self.clone(), run.clone());
        self.ui.spawn(async move {
            let result = done.await;
            if !play.owns(&run) { return }
            let key = playback::audio::key(&run.item);
            if play.current(&run) {
                if result.is_err() && matches!(play.ui.watches().audio_status(&run.who, key),
                    Some(playback::audio::Status::Failed)) { play.ui.notice(playback::audio::FAILED); }
            } else {
                details.audio_finished(&run.who, key);
            }
        });
    }

    async fn remember(&self, run: &Run, message: &Value) {
        let Some(watch) = run.watch.wait().await else { return };
        if text(&watch["series_id"]).is_empty() || !self.current(run) { return }
        if playback::audio::matches_watch(&run.item, &watch) {
            let track = message.get("track").filter(|v| !v.is_null());
            self.host.details().save_subtitle_preference(&run.who, playback::audio::key(&run.item), track);
        }
    }

    fn over(self: &Rc<Self>, run: &Run, message: &Value) {
        if self.active.get() != Some(run.n) { return }
        self.close(run);
        if !self.owns(run) || self.count.get() != run.n { return }
        let how = text(&message["how"]);
        if run.room.is_some() {
            self.room_end.replace(Some((run.n, how.to_owned())));
            self.ui.watches().invalidate(Some(run.id()));
            self.host.outdate(&run.who);
            if how == "cannot" { self.ui.notice("Couldn’t play the room’s version."); }
            else if !text(&message["notice"]).is_empty() { self.ui.notice(text(&message["notice"])); }
            return
        }
        let local = message["offerP81"].as_str();
        let audio = message["offerLocalAudio"].as_str();
        if let Some(file) = local.or(audio).or_else(|| message["offerConversion"].as_str()).filter(|s| !s.is_empty()) {
            let retry_of = run.ticket;
            let shuffle = run.shuffle.clone();
            let play = Rc::downgrade(self);
            let (n, viewer, who, item) = (run.n, run.viewer.clone(), run.who.clone(), run.item.clone());
            let mut choices = run.choices.clone();
            // Track numbers belong to a file. Silo may have selected a
            // different copy before the decoder reported the failure.
            let same_file = local.or(audio).is_some() && choices["fileId"].is_null() || choices["storedSubtitle"]["fileId"] == file
                || choices["fileId"] == file
                || choices["fileId"].as_u64().is_some_and(|id| id.to_string() == file);
            if let Some(fields) = choices.as_object_mut().filter(|_| !same_file) {
                fields.remove("audioIndex");
                if fields.remove("subtitleIndex").is_some() || fields.contains_key("storedSubtitle") {
                    fields.insert("subtitleOff".into(), true.into());
                }
            }
            let conversion_mix = message.get("conversionMix").filter(|mix| mix.is_array()
                && local.or(audio).is_none() && message["sound"].is_i64()).cloned();
            if (local.or(audio).is_some() || conversion_mix.is_some()) && message["sound"].is_i64() {
                choices["audioIndex"] = message["sound"].clone();
            }
            choices["fileId"] = file.into();
            choices["pinsVersion"] = true.into();
            let start = json!({"seek":message["at"]});
            // One local change can follow the other in the same play. Keep both.
            let local_p81 = local.map(|file| (file.to_owned(), message["p81Mix"].clone()))
                .or_else(|| audio.filter(|_| message["localP81"] == true).map(|file| (file.to_owned(), message["audioMix"].clone())));
            let caption = message["captionFrom"].as_u64().filter(|&from| from == n);
            if (audio.is_some() || local.is_some() || message["autoConvert"] == true) && (caption.is_some() || message["captionOff"] == true) {
                // A copy chosen automatically can have a different track at
                // the same number. Only the original player's key may rebind.
                if let Some(fields) = choices.as_object_mut() {
                    fields.remove("subtitleIndex");
                    fields.remove("storedSubtitle");
                    fields.insert("subtitleOff".into(), true.into());
                }
            }
            let local_audio = audio.map(|file| (file.to_owned(), message["audioMix"].clone(), caption))
                .or_else(|| local.filter(|_| message["localAudio"] == true).map(|file| (file.to_owned(), message["p81Mix"].clone(), None)));
            // Carry Pause only on this run's automatic retry. The player
            // reports any quality loss on the replacement route.
            let retry_bookmark = message["retryBookmark"].as_f64().filter(|at| *at >= 0.0);
            let retry_paused = message["retryPaused"] == true;
            // Only this active run can offer an automatic retry. Its pinned
            // mix is checked against the new Watch by the player.
            let bound_retry = message["sound"].as_i64().is_some_and(|at| at >= 0)
                && (if local.is_some() { &message["p81Mix"] } else if audio.is_some() { &message["audioMix"] }
                    else { &message["conversionMix"] }).as_array().is_some_and(|mix| !mix.is_empty());
            if local.or(audio).is_some() {
                if viewer != self.ui.viewer() || self.ui.client().check(&who).is_err() { return }
                self.open(who, item, start, choices, Launch {
                    retry_of, bound_retry, copy_from: audio.map(|_| n), recovery_used: message["recoveryUsed"] == true, stereo_only: message["stereoOnly"] == true,
                    retry_bookmark, retry_paused, local_p81, local_audio, retry_caption: caption, shuffle, ..Launch::default()
                });
                return
            }
            if message["autoConvert"] == true {
                if self.count.get() != n || self.active.get().is_some() || viewer != self.ui.viewer()
                    || self.ui.client().check(&who).is_err() { return }
                self.open(who, item, start, choices, Launch { retry_of, bound_retry, recovery_used: true, retry_bookmark, retry_paused, convert: true, conversion_mix, retry_caption: caption, shuffle, ..Launch::default() });
                return
            }
            let (title, body, accept) = (
                "Try a compatible stream?", "Conversion can reduce picture quality and won’t preserve lossless audio.", "Ask Silo to convert");
            self.ui.ask(title, body, accept, move || {
                    let Some(play) = play.upgrade() else { return };
                    if play.count.get() != n || play.active.get().is_some() || viewer != play.ui.viewer()
                        || play.ui.client().check(&who).is_err() { return }
                    play.open(who.clone(), item.clone(), start.clone(), choices.clone(),
                        Launch { retry_of, retry_bookmark, convert: true, conversion_mix: conversion_mix.clone(),
                            shuffle: shuffle.clone(), ..Launch::default() });
                }, "Cancel", false);
            return
        }
        if how == "cannot" {
            let facts = run.facts.take();
            let detail = if facts.is_empty() { String::new() } else { format!(" ({facts})") };
            self.ui.notice(&format!("{} can't play this file yet{detail}.", crate::APP.trim()));
            return
        }
        if self.shuffle_exit(run, how, message) { return }
        if how == "next" {
            if let Some(next) = run.next.take() {
                self.follow(run, next, message["count"].as_u64().unwrap_or_default());
                return
            }
        }
        let watched = how == "ended";
        let at = message["at"].as_f64().unwrap_or_default();
        if !run.who.temporary() {
            self.host.details().left(&run.item, at, watched);
            #[cfg(test)]
            self.host.left(&run.item, at, watched);
        }
        if !self.owns(run) { return }
        let words = text(&message["notice"]);
        if !words.is_empty() { self.ui.notice(words); }
        if !run.who.temporary() {
            #[cfg(feature = "player")]
            if watched { self.remember_end(run, text(&message["endCause"])); }
            run.settle.set(true);
            self.host.outdate(&run.who);
            self.ui.again();
        }
        if how == "previous" {
            if let Some(previous) = run.previous.take() { self.follow(run, previous, 0); }
        }
    }

    fn follow(self: &Rc<Self>, run: &Run, item: Value, played: u64) {
        if self.owns(run) && self.count.get() == run.n {
            self.open(run.who.clone(), item, json!(0), json!({}), Launch { played, goes_on: true, ..Launch::default() });
        }
    }

    fn stopped(self: &Rc<Self>, run: &Run) {
        self.close(run);
        self.runs.borrow_mut().remove(&run.n);
        self.host.stopped(run.n, &run.who);
        if !run.settle.get() || !self.owns(run) { return }
        self.ui.watches().invalidate(Some(run.id()));
        self.host.outdate(&run.who);
        #[cfg(test)]
        {
            let mut ids = vec![run.id().to_owned()];
            let series = text(&run.item["SeriesId"]);
            if !series.is_empty() && series != run.id() { ids.push(series.into()); }
            self.host.settled(&ids);
        }
        self.ui.again();
        // Cleanup has settled. This does not attest a successful server write.
        #[cfg(feature = "player")]
        self.release_end(run);
    }
}

fn request(message: &Value, current: bool) -> Option<Request> {
    let path = message["path"].as_str()?;
    let tail = path.strip_prefix("/playback/")?;
    let method = match text(&message["method"]) {
        "GET" if tail == "capabilities" => "GET",
        "POST" if current => "POST",
        "DELETE" if !tail.is_empty() && !tail.contains(['/', '?', '#']) => "DELETE",
        _ => return None,
    };
    Some(Request { method, body: message["body"].as_str().map(String::from), ..Request::get(path) })
}
