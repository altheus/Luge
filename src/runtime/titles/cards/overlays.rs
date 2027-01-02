use super::{badges::Badges, resolution_badge, text, Cards};
use crate::runtime::prefs::settings::{badge_item, badge_on, TECHNICAL};
use serde_json::{json, Value};

// This remains the key of a saved badge-image override in every locale.
const UPCOMING_IMAGE_KEY: &str = "Upcoming";

fn list(value: &Value) -> &[Value] { value.as_array().map(Vec::as_slice).unwrap_or_default() }

fn clean(value: &Value) -> Option<&str> {
    let label = value.as_str()?.trim();
    (!label.is_empty() && !label.chars().any(char::is_control) && label.len() <= 256).then_some(label)
}

fn order(doc: &Value, id: &str) -> usize {
    list(&doc["order"]).iter().position(|key| key == id).unwrap_or(usize::MAX)
}

impl Cards {
    pub(crate) fn want_season_badges(&mut self, visit: u64) {
        self.begin_badge_page(visit);
        self.badges.wanted = true;
    }

    pub(crate) fn season_fraction<'a>(&self, season: &'a Value) -> Option<&'a str> {
        (self.badges.enabled && badge_on(&self.badges.document, "availability"))
            .then(|| season["Availability"].as_str()).flatten()
    }
}

impl Badges {
    pub(super) fn project(&mut self, item: &Value, wide: bool, lang: crate::localize::Language) -> Option<Value> {
        let request = text(&item["Id"]).starts_with("request:");
        let remaining = item["RemainingEpisodes"].as_u64().filter(|n| *n > 0 && !wide
            && item["UserData"]["Played"] != true && matches!(text(&item["Type"]), "Series" | "Season"));
        let summary = &item["OverlaySummary"];
        let resolution = resolution_badge(&item["Resolution"]);
        let matches = list(&item["CustomOverlays"]);
        let has_info = ["Availability","ProductionYear","RuntimeMinutes","ShowStatus","BadgeNetwork",
            "BadgeLanguage","BadgeStudio","ContentRating","AdvisoryAge","ImdbRating","TmdbRating",
            "RtCritic","RtAudience","RequestStatus"].iter().any(|key| !item[*key].is_null());
        self.wanted |= has_info || (!request && (resolution.is_some() || summary.is_object() || !matches.is_empty()));
        let mut labels = vec![];
        if self.enabled && self.wanted {
            let doc = &self.document;
            let full = badge_on(doc, "resolution_hdr_audio");
            let combined = full || badge_on(doc, "resolution_hdr");
            let mut ids: Vec<_> = TECHNICAL.iter().map(|&(id,_,_)| id).filter(|id| badge_on(doc,id)).collect();
            ids.sort_by_key(|id| order(doc,id));
            for id in ids {
                if request && !matches!(id, "request_status" | "rating_tmdb" | "content_rating" | "year") { continue }
                if (combined && matches!(id, "resolution" | "hdr")) || (full && matches!(id, "resolution_hdr" | "audio")) { continue }
                let Some(label) = value(item, id) else { continue };
                let prefs = badge_item(doc, id);
                let position = clean(&prefs["position"]).unwrap_or_else(|| crate::runtime::prefs::settings::badge_position(id));
                let key = match id {
                    "resolution" | "resolution_hdr" | "resolution_hdr_audio" => {
                        let mut parts = vec![clean(&item["Resolution"]).unwrap_or("")];
                        if id != "resolution" { parts.extend(clean(&summary["hdr"])); }
                        if id == "resolution_hdr_audio" { parts.extend(clean(&summary["audio"])); }
                        parts.join(" ").trim().to_owned()
                    }
                    "original_language" => text(&item["BadgeLanguage"]).to_owned(),
                    _ => label.clone(),
                };
                let display = if id == "show_status" && label == UPCOMING_IMAGE_KEY {
                    lang.word(crate::localize::Key::DetailUpcomingTag)
                } else { &label };
                let mut row = self.label(id, display, position, prefs, &key);
                if id == "resolution_hdr_audio" && label.contains(' ') {
                    if let Some(audio) = clean(&summary["audio"]).filter(|a| label != *a) {
                        row["second"] = audio.into();
                    }
                }
                labels.push(row);
            }
            let mut definitions: Vec<_> = list(&self.definitions).iter().take(32).collect();
            definitions.sort_by_key(|def| (order(&self.custom, text(&def["id"])), def["sort_order"].as_i64()));
            for def in definitions {
                let id = text(&def["id"]);
                if !id.starts_with("custom:") { continue }
                let prefs = &self.custom["items"][id];
                if !prefs["enabled"].as_bool().unwrap_or(def["default_enabled"] == true) { continue }
                let Some(hit) = matches.iter().find(|row| row["id"] == id) else { continue };
                let name = clean(&def["label"]).or_else(|| clean(&def["name"])).unwrap_or_default();
                let label = match text(&def["label_mode"]) {
                    "rank" => {
                        let Some(rank) = hit["rank"].as_u64().filter(|n| *n > 0) else { continue };
                        format!("#{rank} {name}").trim_end().to_owned()
                    }
                    "static" => clean(&hit["value"]).unwrap_or(name).into(),
                    _ => continue,
                };
                if label.is_empty() { continue }
                let pos = clean(&prefs["position"]).unwrap_or_else(|| text(&def["default_position"]));
                let key = clean(&hit["value"]).map(str::to_owned)
                    .or_else(|| hit["rank"].as_u64().filter(|n| *n > 0 && def["label_mode"] == "rank").map(|n| n.to_string()))
                    .unwrap_or_else(|| clean(&def["label"]).unwrap_or("match").to_owned());
                let mut row = self.label(id, &label, pos, prefs, &key);
                // Null explicitly clears an administrator choice. Absence inherits.
                if prefs.get("accentColor").is_none() { row["accentColor"] = json!(def["default_accent"].as_str()); }
                if prefs.get("image").is_none() || prefs["image"].is_string() && row["image"].is_null() {
                    if let Some(url) = self.images.get(text(&def["image"])) { row["image"] = url.clone().into(); }
                }
                if prefs.get("valueImages").is_none() {
                    if let Some(url) = self.images.get(text(&def["value_images"][key.as_str()])) {
                        row["replacement"] = url.clone().into();
                    }
                }
                if def["label_mode"] == "static" && clean(&hit["value"]).is_none() && clean(&def["label"]).is_none() {
                    row["imageOnly"] = true.into();
                }
                labels.push(row);
            }
        }
        if let Some(n) = remaining { return Some(json!({"remaining":n,"items":labels})) }
        match labels.len() {
            0 => None,
            1 if labels[0]["position"] == "top-left" && labels[0]["preset"].is_null()
                && labels[0]["style"].is_null() && labels[0]["accentColor"].is_null()
                && labels[0]["image"].is_null() && labels[0]["replacement"].is_null()
                && labels[0]["showIcon"].is_null() => Some(labels[0]["label"].take()),
            _ => Some(Value::Array(labels)),
        }
    }

    fn label(&self, id: &str, label: &str, pos: &str, prefs: &Value, key: &str) -> Value {
        let position = match pos {
            "top-right" => "right-edge",
            "bottom-left" | "bottom-right" | "left-edge" | "right-edge" => pos,
            _ => "top-left",
        };
        let image = |v: &Value| self.images.get(text(v)).cloned();
        json!({"id":id,"position":position,"label":label,"preset":self.document["preset"].as_str(),
            "style":self.document["style"].as_object(),"accentColor":prefs["accentColor"].as_str(),
            "showIcon":prefs["showIcon"].as_bool(),"image":image(&prefs["image"]),
            "replacement":image(&prefs["valueImages"][key])})
    }
}

fn value(item: &Value, id: &str) -> Option<String> {
    let summary = &item["OverlaySummary"];
    let resolution = resolution_badge(&item["Resolution"]);
    let score = |field: &str, mark: &str, percent: bool| {
        let n = item[field].as_f64()?;
        if percent && (0.0..=100.0).contains(&n) { Some(format!("{mark} {}%",n.round() as i32)) }
        else if !percent && (0.0..=10.0).contains(&n) { Some(format!("{mark} {:.1}",(n*10.).round()/10.)) }
        else { None }
    };
    let label = match id {
        "rating_imdb" => return score("ImdbRating","IMDb",false),
        "rating_tmdb" => return score("TmdbRating","TMDB",false),
        "rating_rt" => return score("RtCritic","RT",true),
        "rating_rt_audience" => return score("RtAudience","Audience",true),
        "content_rating" => clean(&item["ContentRating"]),
        "advisory_age" => return item["AdvisoryAge"].as_f64().filter(|n| (0.0..=99.0).contains(n)).map(|n| format!("{n:.0}+")),
        "year" => return item["ProductionYear"].as_f64().filter(|n| *n > 0.0).map(|n| format!("{n:.0}")),
        "runtime" => return item["RuntimeMinutes"].as_f64().filter(|n| *n > 0.0).map(|n| super::minutes(Some(n * 60.0))),
        "original_language" => return Some(crate::runtime::prefs::language::language_display_name(clean(&item["BadgeLanguage"])?)),
        "studio" => clean(&item["BadgeStudio"]),
        "network" => clean(&item["BadgeNetwork"]),
        "show_status" => {
            let raw = clean(&item["ShowStatus"])?;
            Some(match raw.to_ascii_lowercase().as_str() {
                "returning" | "returning series" | "continuing" | "in_production" | "in production" => "Returning",
                "ended" => "Ended", "cancelled" | "canceled" => "Cancelled",
                "upcoming" | "planned" => UPCOMING_IMAGE_KEY, _ => raw,
            })
        }
        "request_status" => clean(&item["RequestStatus"]),
        "availability" => clean(&item["Availability"]),
        "resolution" => resolution,
        "resolution_hdr" | "resolution_hdr_audio" => {
            if id == "resolution_hdr" && resolution.is_none() { return None }
            let audio = if id == "resolution_hdr_audio" { clean(&summary["audio"]) } else { None };
            let hdr = clean(&summary["hdr"]).map(|v| {
                if v.contains("DV") { "DV" } else if v.contains("HDR10+") { "HDR10+" } else { "HDR" }
            });
            let label = [resolution, hdr, audio].into_iter().flatten().collect::<Vec<_>>().join(" ");
            return (!label.is_empty()).then_some(label)
        }
        "multi_audio" => (summary[id] == true).then_some("Multi"),
        "multi_sub" => (summary[id] == true).then_some("Sub"),
        _ => clean(&summary[id]),
    };
    label.map(str::to_owned)
}
