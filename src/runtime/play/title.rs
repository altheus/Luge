use super::{json, list, playback, text, Play, Rc, Reading, Run, Session, Value};
use crate::runtime::{
    catalog::dates::episode_label, library::cards::{heading_text, image_url, media_logo_url}, prefs::labels, titles,
};

fn key(value: &Value) -> String {
    if value.is_number() { value.to_string() } else { text(value).into() }
}

pub(super) fn facts(watch: &Value, run: &Run) -> String {
    let Some(file) = playback::select_playback_version(watch, &run.choices, run.cap) else { return String::new() };
    let sound = &file["audio_tracks"][0];
    let channels = sound["channels"].as_f64().filter(|n| *n != 0.0)
        .map(|n| format!("{n} channels")).unwrap_or_default();
    let audio = [text(&sound["codec"]), &channels].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ");
    [text(&file["container"]), text(&file["codec_video"]), &audio].into_iter()
        .filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ")
}

impl Play {
    pub(super) fn title(&self, who: &Session, item: &Value, watch: &Value) -> Option<Value> {
        let cards = self.ui.cards(who).ok()?;
        let cards = cards.borrow();
        let mut source = item.clone();
        if !watch["overview"].is_null() { source["Overview"] = watch["overview"].clone(); }
        let display = cards.for_display(&source);
        let name = heading_text(&watch["title"]).unwrap_or_else(|| crate::runtime::library::cards::item_heading(item));
        let series = heading_text(&watch["series_title"]).or_else(|| heading_text(&item["SeriesName"])).unwrap_or_default();
        let mut title = json!({"name":name, "logo":media_logo_url(who, item, cards.display.title_art),
            "overview":text(&display["Overview"]), "poster":image_url(who, &display)});
        if series.is_empty() {
            title["main"] = name.into();
            title["sub"] = item["ProductionYear"].as_i64().filter(|&y| y != 0).map(|y| y.to_string()).unwrap_or_default().into();
        } else {
            let field = |key: &str, fallback: &str| watch.get(key).filter(|v| !v.is_null()).unwrap_or(&item[fallback]);
            let label = |between: &str| {
                let Some(season) = field("season_number", "ParentIndexNumber").as_i64() else { return String::new() };
                let Some(episode) = field("episode_number", "IndexNumber").as_i64() else { return String::new() };
                episode_label(text(field("episode_labels", "EpisodeLabels")), text(field("air_date", "AirDate")),
                    &format!("S{season}{between}E{episode}"))
            };
            let sub = [label(" "), name.to_owned()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
            title["series"] = series.into();
            title["main"] = series.into();
            title["sub"] = sub.into();
            title["episode"] = name.into();
            title["code"] = label(":").into();
        }
        Some(title)
    }

    pub(super) async fn dress(&self, run: &Run, message: &Value) {
        let details = self.host.details();
        details.subtitle_preferences_ready(&run.who, run.opening_subtitles.take()).await;
        let reading = run.watch.wait().await;
        if !self.current(run) { return }
        let watch = reading.as_deref().unwrap_or(&Value::Null);
        let Some(title) = self.title(&run.who, &run.item, watch) else { return };
        let versions = list(&watch["versions"]);
        let file = versions.iter().find(|f| key(&f["file_id"]) == text(&message["file"])).unwrap_or(&Value::Null);
        let sounds: Vec<_> = list(&file["audio_tracks"]).iter().enumerate()
            .map(|(i, track)| labels::audio_choice_label(track, i)).collect();
        let mut files = json!({});
        for version in versions { files[key(&version["file_id"])] = labels::version_short_label(version).into(); }
        let mut subtitles = json!({});
        let inventory = list(&message["inventory"]);
        for track in inventory {
            let mut row = labels::inventory_labels(track);
            if let Some(fields) = row.as_object_mut() { fields.remove("flags"); }
            subtitles[key(&track["combined_index"])] = row;
        }
        let language = reading.as_ref().and_then(|_| details.profile_subtitle_language(&run.who, watch));
        let mut dress = json!({"title":title, "sounds":sounds, "files":files, "subtitles":subtitles, "language":language});
        if !inventory.is_empty() && !file.is_null() {
            if let Some(at) = details.session_subtitle_index(&run.who, watch, file, message["sound"].as_i64(), inventory) {
                dress["subtitle"] = at.into();
            }
        }
        let mut reply = json!({"do":"dress", "n":run.n, "dress":dress});
        if let Some(request) = message["savedRequest"].as_str() { reply["savedRequest"] = request.into(); }
        self.host.film(reply);
    }

    // Pause and Info share one read for this film. After failure the next
    // request can retry. Each caller still needs its own native order ID.
    pub(super) async fn cast(&self, run: &Run, order: &Value) {
        let watch = run.watch.wait().await;
        if !self.current(run) { return }
        let pending = run.cast.borrow().clone();
        let answer = match pending {
            Some(read) => read.wait().await,
            None => {
                let read = Reading::default();
                run.cast.replace(Some(read.clone()));
                let series = watch.as_ref().and_then(|w| w["series_id"].as_str()).unwrap_or(text(&run.item["SeriesId"]));
                let result = self.load_cast(run, series).await.map(Rc::new);
                if result.is_none() { run.cast.take(); }
                read.finish(result.clone());
                result
            }
        };
        if let Some(data) = answer.filter(|_| self.current(run)) {
            self.host.film(json!({"do":"cast", "n":run.n, "order":order, "logo":data["logo"], "people":data["people"]}));
        }
    }

    async fn load_cast(&self, run: &Run, series: &str) -> Option<Value> {
        let caps = self.ui.caps(&run.who).ok()?;
        let client = self.ui.client();
        let logo_width = self.ui.library(&run.who).is_ok_and(|api| api.knows_logo_width());
        let own = titles::get_title_details(client, &run.who, &caps, run.id(), run.library(), titles::Place::Player { logo_width }).await.ok();
        if !self.current(run) { return None }
        let art = self.ui.cards(&run.who).ok()?.borrow().display.title_art;
        let mut logo = own.as_ref().map(|v| media_logo_url(&run.who, &v["item"], art)).unwrap_or_default();
        let mut cast = own.as_ref().map(|v| list(&v["extras"]["cast"])).unwrap_or_default();
        let show;
        if !series.is_empty() && series != run.id() && (cast.is_empty() || logo.is_empty()) {
            show = titles::get_title_details(client, &run.who, &caps, series, run.library(), titles::Place::Player { logo_width }).await.ok();
            if !self.current(run) || (show.is_none() && own.is_none()) { return None }
            if let Some(data) = show.as_ref() {
                if cast.is_empty() { cast = list(&data["extras"]["cast"]); }
                if logo.is_empty() { logo = media_logo_url(&run.who, &data["item"], art); }
            }
        } else if own.is_none() { return None }
        let people: Vec<_> = cast.iter().take(30).map(|person| {
            let mut row = json!({"name":person["name"]});
            if let Some(role) = person.get("role") { row["role"] = role.clone(); }
            if let Some(url) = person.get("photoUrl") { row["photo"] = url.clone(); }
            row
        }).collect();
        Some(json!({"logo":logo, "people":people}))
    }
}
