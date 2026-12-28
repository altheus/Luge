//! Native Opening owns the initial delay and cadence. Supply up to 12
//! distinct captions from the shared vocabulary in weighted random order.
use super::{list, text, BTreeMap, Value};
use serde::Deserialize;
use std::sync::OnceLock;

#[derive(Deserialize)]
struct Words {
    genres: BTreeMap<String, Vec<String>>,
    genre_names: BTreeMap<String, Vec<String>>,
    quiet_genres: Vec<String>,
    eras: Vec<Era>,
    other: Other,
    weights: Weights,
}
#[derive(Deserialize)]
struct Era { from: i64, to: i64, verbs: Vec<String> }
#[derive(Deserialize)]
struct Other { series: Vec<String>, runtime_over_180: Vec<String>, runtime_under_40: Vec<String> }
#[derive(Deserialize)]
struct Weights { genre: f64, era: f64, other: f64 }

fn vocabulary() -> &'static Words {
    static DATA: OnceLock<Words> = OnceLock::new();
    DATA.get_or_init(|| serde_json::from_str(include_str!("loadingVerbs.json")).expect("loading words"))
}

fn groups(item: &Value, child: bool) -> Vec<(f64, Vec<&'static str>)> {
    let data = vocabulary();
    let names: Vec<_> = list(&item["Genres"]).iter().map(|g| text(g).trim().to_lowercase()).collect();
    let quiet = names.iter().any(|g| data.quiet_genres.contains(g));
    let mut genre = vec![];
    if !quiet {
        for name in &names {
            let aliases = data.genre_names.get(name).map(Vec::as_slice).unwrap_or(std::slice::from_ref(name));
            for alias in aliases {
                if alias == "default" || (child && !matches!(alias.as_str(), "animation" | "family")) { continue }
                if let Some(words) = data.genres.get(alias) {
                    for word in words {
                        if !genre.contains(&word.as_str()) { genre.push(word.as_str()); }
                    }
                }
            }
        }
    }
    if genre.is_empty() { genre.extend(data.genres["default"].iter().map(String::as_str)); }
    let mut groups = vec![(data.weights.genre, genre)];
    if quiet || child { return groups }
    let episode = item["Type"] == "Episode";
    if let Some(year) = item["ProductionYear"].as_i64().filter(|&y| y != 0 && !episode) {
        if let Some(era) = data.eras.iter().find(|e| (e.from..=e.to).contains(&year)) {
            groups.push((data.weights.era, era.verbs.iter().map(String::as_str).collect()));
        }
    }
    let minutes = item["RunTimeTicks"].as_f64().unwrap_or_default() / 600_000_000.0;
    let other = if episode || item["Type"] == "Series" { &data.other.series }
        else if minutes > 180.0 { &data.other.runtime_over_180 }
        else if minutes > 0.0 && minutes < 40.0 { &data.other.runtime_under_40 }
        else { return groups };
    groups.push((data.weights.other, other.iter().map(String::as_str).collect()));
    groups
}

fn choose(item: &Value, child: bool, mut random: impl FnMut() -> f64) -> Vec<String> {
    let mut groups = groups(item, child);
    let mut picked = vec![];
    while picked.len() < 12 {
        groups.retain(|(_, words)| !words.is_empty());
        if groups.is_empty() { break }
        let mut at = random() * groups.iter().map(|g| g.0).sum::<f64>();
        let index = groups.iter().position(|(weight, _)| { at -= weight; at < 0.0 }).unwrap_or(groups.len() - 1);
        let words = &mut groups[index].1;
        let word = words.remove((random() * words.len() as f64) as usize);
        let caption = format!("{word}…");
        if !picked.contains(&caption) { picked.push(caption); }
    }
    picked
}

pub(super) fn words(item: &Value, child: bool) -> Vec<String> {
    choose(item, child, || {
        let mut bytes = [0; 4];
        if getrandom::fill(&mut bytes).is_err() { return 0.0 }
        u32::from_ne_bytes(bytes) as f64 / 4_294_967_296.0
    })
}

#[test]
fn quiet_and_child_titles_omit_era_and_runtime_jokes() {
    use serde_json::json;
    let mut item = json!({"Genres":["Horror"], "ProductionYear":1985, "RunTimeTicks":120000000000_i64});
    let safe = choose(&item, true, || 0.0);
    assert_eq!(safe, ["Dimming the lights…", "Rolling the reel…", "Finding your seat…", "Raising the curtain…"]);
    item["Genres"] = json!(["History", "Adventure"]);
    assert_eq!(choose(&item, false, || 0.0), safe);
    item["Genres"] = json!(["Kids", "Horror"]);
    assert_eq!(choose(&item, true, || 0.0)[0], "Building a blanket fort…");
    item["Genres"] = json!(["sci-fi & fantasy", "sci-fi", "drama"]);
    let all = choose(&item, false, || 0.0);
    assert_eq!(all.len(), 12);
    assert_eq!(all.iter().collect::<std::collections::BTreeSet<_>>().len(), 12);
    assert_eq!(choose(&item, false, || 0.99)[0], "Packing snacks…");
}
