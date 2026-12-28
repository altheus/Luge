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
            "sound" | "subtitle" if self.current(&run) => {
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

    async fn remember(&self, run: &Run, message: &Value) {
        let Some(watch) = run.watch.wait().await else { return };
        let series = text(&watch["series_id"]);
        if series.is_empty() || !self.current(run) { return }
        if message["is"] == "sound" {
            if !playback::audio::matches_watch(&run.item, &watch) {
                self.ui.notice(playback::audio::FAILED);
                return;
            }
            let mut track = message["track"].clone();
            if !track.is_object() { return }
            track["index"] = message["index"].clone();
            let details = self.host.details();
            details.clear_audio_overrides(&run.who, series);
            let result = playback::save_audio_preference(&self.ui, &run.who, series, &track).await;
            if !self.owns(run) { return }
            if self.current(run) {
                if result.is_err() && matches!(self.ui.watches().audio_status(&run.who, series),
                    Some(playback::audio::Status::Failed)) { self.ui.notice(playback::audio::FAILED); }
            } else {
                details.audio_finished(&run.who, series);
            }
        } else if playback::audio::matches_watch(&run.item, &watch) {
            let track = message.get("track").filter(|v| !v.is_null());
            self.host.details().save_subtitle_preference(&run.who, playback::audio::key(&run.item), track);
        }
    }

    fn over(self: &Rc<Self>, run: &Run, message: &Value) {
        if self.active.get() != Some(run.n) { return }
        self.close(run);
        if !self.owns(run) || self.count.get() != run.n { return }
        let how = text(&message["how"]);
        if let Some(file) = message["offerConversion"].as_str().filter(|s| !s.is_empty()) {
            let play = Rc::downgrade(self);
            let (n, viewer, who, item) = (run.n, run.viewer.clone(), run.who.clone(), run.item.clone());
            let mut choices = run.choices.clone();
            choices["fileId"] = file.into();
            choices["pinsVersion"] = true.into();
            let start = json!({"seek":message["at"]});
            self.ui.ask("Try a compatible stream?",
                "Conversion can reduce picture quality and won’t preserve lossless audio.",
                "Ask Silo to convert", move || {
                    let Some(play) = play.upgrade() else { return };
                    if play.count.get() != n || play.active.get().is_some() || viewer != play.ui.viewer()
                        || play.ui.client().check(&who).is_err() { return }
                    play.open(who.clone(), item.clone(), start.clone(), choices.clone(),
                        Launch { convert: true, ..Launch::default() });
                }, "Cancel", false);
            return
        }
        if how == "cannot" {
            let facts = run.facts.take();
            let detail = if facts.is_empty() { String::new() } else { format!(" ({facts})") };
            self.host.log(&format!("not played {}", if facts.is_empty() { "unknown file" } else { facts.as_str() }));
            self.ui.notice(&format!("{} can't play this file yet{detail}.", crate::APP.trim()));
            return
        }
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

    fn stopped(&self, run: &Run) {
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
