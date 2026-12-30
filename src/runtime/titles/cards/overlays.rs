use super::{badges::Badges, resolution_badge, text, Cards};
use crate::runtime::prefs::settings::{badge_item, badge_on, TECHNICAL};
use serde_json::{json, Value};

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
    pub(super) fn project(&mut self, item: &Value) -> Option<Value> {
        let summary = &item["OverlaySummary"];
        let resolution = resolution_badge(&item["Resolution"]);
        let matches = list(&item["CustomOverlays"]);
        if resolution.is_none() && !summary.is_object() && !item["Availability"].is_string()
            && matches.is_empty() { return None }
        self.wanted = true;
        if !self.enabled { return None }
        let doc = &self.document;
        let full = badge_on(doc, "resolution_hdr_audio");
        let combined = full || badge_on(doc, "resolution_hdr");
        let mut labels = vec![];
        let mut add = |label: String, position: &str| {
            let position = match position {
                "top-right" => "right-edge",
                "bottom-left" | "bottom-right" | "left-edge" | "right-edge" => position,
                _ => "top-left",
            };
            labels.push(json!({"label":label,"position":position}));
        };
        let mut ids: Vec<_> = TECHNICAL.iter().map(|&(id,_,_)| id).filter(|id| badge_on(doc,id)).collect();
        ids.sort_by_key(|id| order(doc,id));
        for id in ids {
            let value = match id {
                "resolution" | "hdr" if combined => continue,
                "resolution_hdr" | "audio" if full => continue,
                "availability" => clean(&item["Availability"]),
                "resolution" => resolution,
                "resolution_hdr" | "resolution_hdr_audio" => {
                    let parts = [resolution, clean(&summary["hdr"]), if full { clean(&summary["audio"]) } else { None }];
                    let label = parts.into_iter().flatten().collect::<Vec<_>>().join(" ");
                    if !label.is_empty() { add(label, text(&badge_item(doc,id)["position"])); }
                    continue
                }
                "multi_audio" => (summary[id] == true).then_some("Multi"),
                "multi_sub" => (summary[id] == true).then_some("Sub"),
                _ => clean(&summary[id]),
            };
            if let Some(value) = value { add(value.into(), text(&badge_item(doc,id)["position"])); }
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
            if !label.is_empty() {
                add(label, clean(&prefs["position"]).unwrap_or_else(|| text(&def["default_position"])));
            }
        }
        match labels.len() {
            0 => None,
            1 if labels[0]["position"] == "top-left" => Some(labels[0]["label"].take()),
            _ => Some(Value::Array(labels)),
        }
    }
}
