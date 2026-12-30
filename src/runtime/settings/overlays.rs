use super::*;
use api::{CUSTOM, OVERLAYS, OVERLAY_KEY};

impl State {
    fn badge_document(&self, key: &str) -> Option<Value> {
        if !self.remote(key) { return None }
        let config = self.overlay_config.as_ref()?;
        let mut doc = self.values.get(key)?.clone();
        if key == CUSTOM {
            if list(&config["custom_overlays"]).is_empty() { return None }
            if doc.is_null() { doc = json!({"version":1,"items":{}}); }
            return (doc["version"] == 1 && doc["items"].is_object()).then_some(doc)
        }
        if doc.is_null() {
            if !config["enabled"].is_boolean() { return None }
            doc = config["defaults"].clone();
            if doc.is_null() { doc = json!({"version":2,"preset":"classic","order":[],"items":{}}); }
        }
        (doc["version"] == 2 && doc["items"].is_object() && doc["order"].is_array()
            && doc["preset"].is_string()).then_some(doc)
    }

    pub(super) fn badge_rows(&self) -> Vec<Row> {
        let Some(config) = &self.overlay_config else { return vec![] };
        let mut rows = vec![];
        if self.remote(OVERLAY_KEY) && self.values.get(OVERLAY_KEY).is_some() {
            let on = self.values[OVERLAY_KEY].as_bool().unwrap_or(config["enabled"] == true);
            rows.push(Row::toggle(OVERLAY_KEY, "Show poster badges", on, Action::Save(OVERLAY_KEY, (!on).into())));
            if self.values[OVERLAY_KEY].is_boolean() {
                rows.push(Row::value("badges-default", "Use server switch", "", Action::Save(OVERLAY_KEY, Value::Null)));
            }
        }
        for (key, label) in [(OVERLAYS, "Format and availability"), (CUSTOM, "Custom badges")] {
            if self.badge_document(key).is_some() {
                rows.push(Row::value(key, label, "", Action::BadgeOptions(key)));
            }
        }
        rows
    }
}

impl Editor {
    pub(super) fn badge_options(&self, key: &'static str) {
        let s = self.state.borrow();
        let Some(doc) = s.badge_document(key) else { return };
        let mut rows = vec![];
        if !s.values[key].is_null() {
            rows.push((Choice::new("Use server defaults", Value::Null), false, Action::Save(key, Value::Null)));
        }
        let mut option = |id: &str, label: &str, enabled: bool| {
            let mut next = doc.clone();
            let item = &mut next["items"][id];
            if item.is_null() { *item = if key == CUSTOM { json!({}) } else { json!({"position":"top-left"}) }; }
            if !item.is_object() { return }
            item["enabled"] = (!enabled).into();
            rows.push((Choice::new(label, id), enabled, Action::Save(key, next)));
        };
        if key == CUSTOM {
            let config = s.overlay_config.as_ref().unwrap();
            for def in list(&config["custom_overlays"]).iter().take(32) {
                let id = text(&def["id"]);
                if !id.starts_with("custom:") || text(&def["name"]).is_empty() { continue }
                option(id, text(&def["name"]), doc["items"][id]["enabled"].as_bool()
                    .unwrap_or(def["default_enabled"] == true));
            }
        } else {
            let rev = s.contract.as_ref().and_then(|c| c["revision"].as_u64()).unwrap_or(1);
            for &(id, label, since) in api::TECHNICAL {
                if rev >= since { option(id, label, api::badge_on(&doc, id)); }
            }
        }
        drop(s);
        self.pick("Poster Badges", rows);
    }
}
