use serde_json::{json, Value};
use std::collections::HashSet;

pub(crate) fn preset_ref(id: &str) -> String {
    format!("preset:{id}")
}

pub(crate) fn farm_path(id: &str) -> Option<String> {
    let name = id.strip_prefix("farm-")?;
    if name.split('-').any(|part| part.is_empty()
        || !part.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())) {
        return None;
    }
    Some(format!("/profile-avatars/{id}.png"))
}

fn revision<'a>(id: &str, url: Option<&'a str>) -> Option<&'a str> {
    let url = url?;
    let tail = url.strip_prefix(&format!("/api/v2/profile-avatars/{id}."))?;
    let (version, query) = tail.split_once(".png?")?;
    if version.is_empty() || !version.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        || query.is_empty() || query.chars().any(|c| c.is_whitespace() || matches!(c, '#' | '\\')) {
        return None;
    }
    Some(url)
}

// The server expires a signed Farm link at the start of its exp second.
// Opaque older queries and public paths have no known renewal deadline.
fn expiry(id: &str, image: Option<&str>) -> Option<u64> {
    farm_path(id)?;
    let (_, query) = revision(id, image)?.split_once('?')?;
    let mut exp = None;
    let mut signed = false;
    for field in query.split('&') {
        match field.split_once('=')? {
            ("exp", value) if exp.is_none() => exp = Some(value.parse().ok()?),
            ("sig", value) if !signed && !value.is_empty() => signed = true,
            ("exp" | "sig", _) => return None,
            _ => {}
        }
    }
    exp.filter(|_| signed)
}

pub(crate) fn expires_at(item: &Value) -> Option<u64> {
    expiry(item["id"].as_str()?, item["imageUrl"].as_str())
}

// A preview needs a new catalog only after both of its signed sources expire.
pub(crate) fn preview_expires_at(avatar: Option<&str>, image: Option<&str>, groups: &[Value]) -> Option<u64> {
    let id = clean(avatar).and_then(preset)?;
    let profile = expiry(id, image)?;
    let tile = groups.iter().flat_map(|g| g["presets"].as_array().into_iter().flatten())
        .find(|p| p["id"] == id)?;
    Some(profile.max(expires_at(tile)?))
}

fn current_images(groups: &[Value], now: u64) -> impl Iterator<Item = (&str, &str)> {
    groups.iter().flat_map(|g| g["presets"].as_array().into_iter().flatten()).filter_map(move |p| {
        let id = p["id"].as_str()?;
        let image = p["imageUrl"].as_str()?;
        (expiry(id, Some(image))? > now).then_some((id, image))
    })
}

// A fresh catalog may reorder or remove presets. Keep the editor's exact
// choices and any cached fallback, changing only expired links by preset ID.
pub(crate) fn renew_images(groups: &mut [Value], catalog: &Value, now: u64) {
    let fresh = picker_categories(catalog);
    let links: std::collections::HashMap<_,_> = current_images(&fresh, now).collect();
    for group in groups {
        for item in group["presets"].as_array_mut().into_iter().flatten() {
            if !expires_at(item).is_some_and(|end| end <= now) { continue }
            if let Some(image) = item["id"].as_str().and_then(|id| links.get(id)) {
                item["imageUrl"] = json!(image);
            }
        }
    }
}

pub(crate) fn preview_image<'a>(avatar: Option<&str>, image: Option<&'a str>, groups: &'a [Value],
                                now: u64) -> Option<&'a str> {
    let Some(id) = clean(avatar).and_then(preset) else { return image };
    if expiry(id, image).is_some_and(|end| end <= now) {
        return current_images(groups, now).find(|(key,_)| *key == id).map(|(_,url)| url).or(image);
    }
    image
}

pub(crate) fn bundled_categories() -> Vec<Value> {
    [
        ("animals", "Animals", "Cow Hen Pig Sheep Horse Sheepdog Cat Duck Goat Donkey Rabbit Alpaca"),
        ("farmers", "Farmers", "Bea Otis June Kit Dev Rosa Max Malik Hana Samir Lou Amina Tala Luis Mei Arun"),
        ("harvest", "Harvest", "Corn Pumpkin Apple Carrot"),
        ("buildings", "Buildings", "Barn Silo Windmill Farmhouse"),
        ("machines", "Machines", "Tractor Harvester Pickup Loader"),
    ].into_iter().map(|(id, label, names)| {
        let presets: Vec<_> = names.split_whitespace().map(|name| {
            json!({"id":format!("farm-{}", name.to_lowercase()), "label":name})
        }).collect();
        json!({"id":id, "label":label, "presets":presets})
    }).collect()
}

fn clean(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|s| !s.is_empty())
}

pub(crate) fn picker_categories(raw: &Value) -> Vec<Value> {
    let mut groups = Vec::new();
    let mut used = HashSet::new();
    for group in raw["categories"].as_array().into_iter().flatten() {
        if clean(group["id"].as_str()).is_none() || clean(group["label"].as_str()).is_none() {
            continue;
        }
        let mut presets = Vec::new();
        for item in group["presets"].as_array().into_iter().flatten() {
            let Some(id) = clean(item["id"].as_str()) else { continue };
            let Some(label) = clean(item["label"].as_str()) else { continue };
            let Some(path) = farm_path(id) else { continue };
            let image = revision(id, item["image_url"].as_str());
            if (image.is_none() && item["url"] != path) || !used.insert(id) {
                continue;
            }
            let mut preset = json!({"id":id, "label":label});
            if let Some(url) = image {
                preset["imageUrl"] = json!(url);
            }
            presets.push(preset);
        }
        if !presets.is_empty() {
            groups.push(json!({"id":group["id"], "label":group["label"], "presets":presets}));
        }
    }
    groups
}

pub(crate) fn shown_category<'a>(groups: &'a [Value], opened: Option<&str>, avatar: Option<&str>) -> Option<&'a Value> {
    if let Some(id) = opened {
        if let Some(group) = groups.iter().find(|group| group["id"] == id) {
            return Some(group);
        }
    }
    if let Some(id) = avatar.and_then(|s| s.strip_prefix("preset:")) {
        if let Some(group) = groups.iter().find(|group| group["presets"].as_array()
            .is_some_and(|items| items.iter().any(|item| item["id"] == id))) {
            return Some(group);
        }
    }
    groups.first()
}

fn preset(value: &str) -> Option<&str> {
    value.get(..7)?.eq_ignore_ascii_case("preset:").then(|| &value[7..])
}

fn image(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    lower.contains('/') || ["upload:", "preset:", "http:", "https:"].iter().any(|p| lower.starts_with(*p))
        || [".png", ".webp", ".gif", ".jpg", ".jpeg", ".avif", ".svg"].iter()
            .any(|ext| lower.ends_with(*ext) || lower.contains(&format!("{ext}?")))
}

pub(crate) fn on_server(server: &str, path: &str) -> String {
    let lower = path.to_ascii_lowercase();
    if lower.starts_with("https://") || lower.starts_with("http://") || lower.starts_with("data:image/") {
        return path.into();
    }
    format!("{}/{}", server.trim_end_matches('/'), path.trim_start_matches('/'))
}

pub(crate) fn url(server: &str, avatar: Option<&str>, url: Option<&str>) -> String {
    let reference = clean(avatar).unwrap_or("");
    if let Some(id) = preset(reference) {
        let Some(path) = farm_path(id) else { return String::new() };
        return on_server(server, revision(id, url).unwrap_or(&path));
    }
    let link = clean(url).unwrap_or(reference);
    let lower = link.to_ascii_lowercase();
    if !image(link) || lower.starts_with("upload:") || [".svg", "/svg"].iter()
        .any(|s| lower.ends_with(*s) || lower.contains(&format!("{s}?"))) {
        return String::new();
    }
    on_server(server, link)
}

pub(crate) fn saved<'a>(avatar: Option<&'a str>, url: Option<&'a str>) -> Option<&'a str> {
    let reference = clean(avatar);
    if reference.and_then(preset).is_some() { reference } else { clean(url).or(reference) }
}

pub(crate) fn avatar_text(avatar: Option<&str>, name: &str) -> String {
    if let Some(label) = clean(avatar).filter(|s| !image(s)) {
        return label.into();
    }
    name.trim().chars().next().unwrap_or('?').to_uppercase().collect()
}
