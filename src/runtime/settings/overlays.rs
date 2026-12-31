use super::*;
use api::{CUSTOM, OVERLAYS, OVERLAY_KEY};

// Keep the editor as close as the contract allows to the local poster.
// Older servers support the same fields as separate badges.
fn tv_layout(rev: u64) -> Value {
    let mut doc = api::tv_badge_defaults();
    if rev < 26 {
        let items = doc["items"].as_object_mut().unwrap();
        if let Some(item) = items.remove("resolution_hdr_audio") {
            items.insert("resolution_hdr".into(),item.clone());
            items.insert("audio".into(),item);
            if let Some(order) = doc["order"].as_array_mut() {
                if let Some(i) = order.iter().position(|k| k == "resolution_hdr_audio") {
                    order.splice(i..=i,[Value::from("resolution_hdr"),Value::from("audio")]);
                }
            }
        }
        if rev < 25 { doc.as_object_mut().unwrap().remove("style"); }
        for &(name,_,since) in api::TECHNICAL {
            if rev < since {
                doc["items"].as_object_mut().unwrap().remove(name);
                doc["order"].as_array_mut().unwrap().retain(|v| v != name);
            }
        }
    }
    doc
}

impl State {
    fn tv_badges(&self) -> bool {
        self.values.get(OVERLAYS).is_some_and(Value::is_null)
            && self.overlay_config.as_ref().is_some_and(|c| c["defaults"].is_null())
    }

    fn badge_save(&self,key: &'static str,doc: Value) -> Action {
        let save = Action::Save(key,doc);
        if key == OVERLAYS && self.tv_badges() {
            Action::Confirm("Save layout to profile?",
                "This saves the entire TV badge layout to your Silo profile. It may also change badges on your other devices.",
                "Save layout",Box::new(save))
        } else { save }
    }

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
            if doc.is_null() {
                doc = tv_layout(self.badge_revision());
            }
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
        for (key, label) in [(OVERLAYS, "Media Info and metadata"), (CUSTOM, "Custom badges")] {
            if self.badge_document(key).is_some() {
                rows.push(Row::value(key, label, "", Action::BadgeOptions(key)));
            }
        }
        if let Some(doc) = self.badge_document(OVERLAYS) {
            for &(id,key,title) in FIELDS {
                if self.badge_revision() < 25 && key != "preset" { continue }
                let value = if key == "preset" { &doc[key] } else { &doc["style"][key] };
                let display = options(key,self.badge_revision()).into_iter()
                    .find(|(_,v)| v == value || (v.is_number() && v.as_f64() == value.as_f64()))
                    .map(|(name,_)| name).unwrap_or_else(|| value.as_str().unwrap_or("Custom").to_owned());
                rows.push(Row::value(id,title,&display,Action::BadgeField(key)));
            }
            rows.push(Row::value("badge-layout","Badge order and placement","",Action::BadgeList(OVERLAYS)));
        }
        if self.badge_document(CUSTOM).is_some() {
            rows.push(Row::value("badge-custom-layout","Custom badge placement","",Action::BadgeList(CUSTOM)));
        }
        rows
    }

    fn badge_revision(&self) -> u64 {
        self.contract.as_ref().and_then(|c| c["revision"].as_u64()).unwrap_or(1)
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
            if item.is_null() { *item = if key == CUSTOM { json!({}) } else { json!({"position":position(id,s.badge_revision())}) }; }
            if !item.is_object() { return }
            item["enabled"] = (!enabled).into();
            normalize(&mut next,s.badge_revision());
            rows.push((Choice::new(label, id), enabled, s.badge_save(key, next)));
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

const FIELDS: &[(&str,&str,&str)] = &[
    ("badge-preset","preset","Style"), ("badge-size","size","Size"),
    ("badge-shape","shape","Shape"), ("badge-weight","fontWeight","Weight"),
    ("badge-case","uppercase","Letters"), ("badge-shadow","shadow","Shadow"),
    ("badge-fill","background","Fill"), ("badge-text","textColor","Text"),
    ("badge-border","borderColor","Border"), ("badge-stroke","borderWidth","Border width"),
];

fn position(id: &str, rev: u64) -> &'static str {
    match api::badge_position(id) {
        "left-edge" if rev < 25 => "bottom-left",
        "right-edge" if rev < 25 => "bottom-right",
        other => other,
    }
}

fn normalize(doc: &mut Value, rev: u64) {
    if rev >= 25 {
        if let Some(items) = doc["items"].as_object_mut() {
            for item in items.values_mut() {
                if item["position"] == "top-right" { item["position"] = "right-edge".into(); }
            }
        }
    }
}

fn options(key: &str, rev: u64) -> Vec<(String,Value)> {
    let mut choices = Vec::new();
    if key != "preset" { choices.push(("Style default".to_owned(),Value::Null)); }
    let values: &[(&str,&str)] = match key {
        "preset" => &[("Minimal","minimal"),("Classic","classic"),("Vibrant","vibrant"),("Pill","pill"),
            ("Square","square"),("Plate","plate"),("Edge band","band")],
        "shape" => &[("Pill","pill"),("Rounded","rounded"),("Square","square")],
        "fontWeight" => &[("Regular","regular"),("Semibold","semibold"),("Extra bold","extrabold")],
        "background" | "borderColor" => &[("Translucent black","#00000099"),("Slate","#1F2937CC"),
            ("Black","#000000FF"),("White","#FFFFFFFF"),("Transparent","#00000000")],
        "textColor" | "accentColor" => &[("Black","#000000"),("White","#FFFFFF"),("Gold","#FACC15"),("Silver","#CBD5E1")],
        _ => &[],
    };
    for &(label,v) in values {
        if rev >= 25 || !matches!(v,"band"|"plate") { choices.push((label.into(),v.into())); }
    }
    match key {
        "size" => for n in (75..=200).step_by(5) { choices.push((format!("{n}%"),(n as f64/100.0).into())); },
        "borderWidth" => for n in 0..=3 { choices.push((format!("{n} px"),n.into())); },
        "uppercase" | "shadow" | "showIcon" => {
            let (on,off) = match key {
                "uppercase" => ("Capitals","As written"),
                "shadow" => ("Shadow","No shadow"),
                _ => ("Show icon","Hide icon"),
            };
            choices.extend([(on.into(),true.into()),(off.into(),false.into())]);
        }
        _ => {}
    }
    choices
}

fn assign(obj: &mut Value,key: &str,v: Value) {
    if v.is_null() {
        if let Some(map) = obj.as_object_mut() { map.remove(key); }
    } else {
        if !obj.is_object() { *obj = json!({}); }
        obj[key] = v;
    }
}

impl Editor {
    pub(super) fn badge_field(&self, field: &'static str) {
        let s = self.state.borrow();
        let Some(doc) = s.badge_document(OVERLAYS) else { return };
        let rev = s.badge_revision();
        if rev < 25 && field != "preset" { return }
        let Some(&(_,_,title)) = FIELDS.iter().find(|(_,key,_)| *key == field) else { return };
        let rows = options(field,rev).into_iter().map(|(name,v)| {
            let mut next = doc.clone();
            let target = if field == "preset" { &mut next } else { &mut next["style"] };
            let choice = Choice::new(name,v.clone());
            let on = choice.matches(&target[field]);
            assign(target,field,v);
            // The local Square preset includes its own paint. Carry only the
            // size to a different preset. Existing Silo overrides are explicit.
            if field == "preset" && !on && s.tv_badges() && rev >= 25 {
                next["style"] = json!({"size":doc["style"]["size"]});
            }
            if next["style"].is_null() || next["style"].as_object().is_some_and(|m| m.is_empty()) {
                next.as_object_mut().unwrap().remove("style");
            }
            normalize(&mut next,rev);
            (choice,on,s.badge_save(OVERLAYS,next))
        }).collect();
        drop(s);
        self.pick(title,rows);
    }

    pub(super) fn badge_list(&self,key: &'static str) {
        let s = self.state.borrow();
        let Some(doc) = s.badge_document(key) else { return };
        let mut ids = Vec::new();
        if key == CUSTOM {
            let Some(config) = &s.overlay_config else { return };
            for def in list(&config["custom_overlays"]).iter().take(32) {
                let id = text(&def["id"]);
                if id.starts_with("custom:") { ids.push((id,text(&def["name"]))); }
            }
        } else {
            for &(id,name,since) in api::TECHNICAL {
                if s.badge_revision() >= since { ids.push((id,name)); }
            }
        }
        ids.sort_by_key(|(id,_)| list(&doc["order"]).iter().position(|v| v == *id).unwrap_or(usize::MAX));
        let rows = ids.into_iter().map(|(id,name)| {
            (Choice::new(name,id),false,Action::BadgeItem(key,id.to_owned()))
        }).collect();
        drop(s);
        self.pick("Badge order and placement",rows);
    }

    pub(super) fn badge_item(&self,key: &'static str,id: &str) {
        let s = self.state.borrow();
        let Some(mut doc) = s.badge_document(key) else { return };
        let rev = s.badge_revision();
        let mut rows = vec![];
        if list(&doc["order"]).len() < 64 || list(&doc["order"]).iter().any(|v| v == id) {
            let mut first = vec![Value::from(id)];
            first.extend(list(&doc["order"]).iter().filter(|v| v.as_str() != Some(id)).cloned());
            doc["order"] = first.into();
            normalize(&mut doc,rev);
            rows.push((Choice::new("Move to first",id),false,s.badge_save(key,doc)));
        }
        for (field,label) in [("position","Position"),("accentColor","Accent"),("showIcon","Icon"),("image","Badge image")] {
            if key == CUSTOM && field == "showIcon" { continue }
            if field == "image" && (rev < 25 || s.overlay_config.as_ref().is_none_or(|c| list(&c["images"]).is_empty())) { continue }
            rows.push((Choice::new(label,field),false,Action::BadgeSelect(key,id.to_owned(),field)));
        }
        drop(s);
        self.pick("Badge appearance",rows);
    }

    pub(super) fn badge_select(&self,key: &'static str,id: &str,field: &'static str) {
        let s = self.state.borrow();
        let Some(doc) = s.badge_document(key) else { return };
        let rev = s.badge_revision();
        let mut entries = options(field,rev);
        if field == "position" {
            if key != CUSTOM { entries.clear(); }
            for (label,v) in [("Top left","top-left"),("Bottom left","bottom-left"),("Bottom right","bottom-right"),
                              ("Left edge","left-edge"),("Right edge","right-edge")] {
                if rev >= 25 || !v.ends_with("-edge") { entries.push((label.into(),v.into())); }
            }
        } else if field == "image" {
            let Some(config) = &s.overlay_config else { return };
            for image in list(&config["images"]).iter().take(256) {
                if let (Some(name),Some(reference)) = (image["name"].as_str(),image["ref"].as_str()) {
                    entries.push((name.to_owned(),reference.into()));
                }
            }
        }
        let clearable = key == CUSTOM && matches!(field,"accentColor" | "image");
        if clearable { entries.push(("None".into(), Value::Null)); }
        let mut rows = Vec::new();
        for (name,v) in entries {
            let mut next = doc.clone();
            let item = &mut next["items"][id];
            if item.is_null() {
                *item = if key == CUSTOM { json!({}) } else {
                    json!({"enabled":api::badge_on(&doc,id),"position":position(id,rev)})
                };
            }
            if !item.is_object() { return }
            let clear = clearable && name == "None";
            let on = if clear { item.get(field).is_some_and(Value::is_null) }
                else if v.is_null() { item.get(field).is_none() } else { item[field] == v };
            if clear { item[field] = Value::Null; } else { assign(item,field,v.clone()); }
            normalize(&mut next,rev);
            rows.push((Choice::new(name,v),on,s.badge_save(key,next)));
        }
        drop(s);
        self.pick("Badge appearance",rows);
    }
}
