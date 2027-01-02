//! Which of a title's files plays, and which subtitle it starts with: the rules Silo's own clients share.
use super::{id, list, low, num, text, yes};
use serde_json::Value;

/// A resolution as Silo writes it, in lines. 0: unknown.
pub fn lines(resolution: &Value) -> u32 {
    let word = low(resolution);
    match word.as_str() { "4k" | "uhd" => return 2160, "8k" => return 4320, _ => {} }
    word.match_indices('p').find_map(|(at, _)| { let head = &word[..at]; head[head.trim_end_matches(|c: char| c.is_ascii_digit()).len()..].parse().ok().filter(|n| *n >= 100) }).unwrap_or(0)
}
pub fn is_4k(file: &Value) -> bool {
    let picture = &file["video_tracks"][0];
    lines(&file["resolution"]) >= 1800 || num(&picture["width"]) >= Some(3200.0) || num(&picture["height"]) >= Some(1800.0)
}

/// One cut of a title. `id`: its key, else its name; "" for one without either.
pub struct Edition<'a> {
    pub id: String,
    pub label: String,
    pub files: Vec<&'a Value>,
    /// The ids of its files in every part.
    pub all: Vec<String>,
    /// The server supplied presentation order (`playback_variants`).
    pub ordered: bool,
}
impl<'a> Edition<'a> {
    /// Prefer the highest playable resolution and then the highest rate
    /// within this cut. The server's order breaks exact ties.
    pub fn auto(&self, cap: u32) -> Option<&'a Value> {
        self.files.iter().copied().min_by_key(|file| rank(file, cap))
    }
    /// 0 for a standard cut, 1 for a theatrical one, 2 for any other.
    fn special(&self) -> u8 {
        let names = [self.id.to_lowercase(), self.files.first().map_or(String::new(), |f| low(&f["edition_raw"]))];
        let mut names = names.iter().filter(|n| !n.is_empty()).peekable();
        if names.peek().is_none() { return 0 }
        let names: Vec<_> = names.collect();
        if names.iter().any(|n| *n == "default" || n.split(' ').next() == Some("standard") || n.ends_with(" standard")) { 0 } else if names.iter().any(|n| n.contains("theatrical")) { 1 } else { 2 }
    }
}
/// Watch reports video lines for most copies. Cropped movies can lack the
/// label, so use the frame dimensions before treating a copy as unknown.
pub(super) fn resolution(file: &Value) -> u32 {
    let stated = lines(&file["resolution"]);
    if stated > 0 { return stated }
    let track = &file["video_tracks"][0];
    let dimension = |field: &str| num(&track[field])
        .filter(|n| (1.0..=65535.0).contains(n) && n.fract() == 0.0).unwrap_or(0.0) as u32;
    let width = dimension("width");
    let height = dimension("height");
    height.max(match width {
        7680.. => 4320, 3840.. => 2160, 2560.. => 1440, 1920.. => 1080,
        1280.. => 720, _ => 0,
    })
}

pub(super) fn resolution_label(lines: u32) -> String {
    match lines {
        0 => String::new(),
        4320 => "8K".into(),
        2160 => "4K".into(),
        n => format!("{n}p"),
    }
}

fn rate(value: &Value) -> Option<f64> {
    num(value).filter(|n| *n > 0.0 && *n <= u32::MAX as f64)
}

/// Silo stores scanner rates in kbps. Compare before formatting Mbps.
/// A large file is not necessarily a higher rate than a shorter one.
pub(crate) fn file_rate(file: &Value) -> Option<f64> {
    rate(&file["bitrate"]).or_else(|| rate(&file["video_tracks"][0]["bitrate"])).or_else(|| {
        let bytes = num(&file["file_size"]).filter(|n| *n > 0.0)?;
        let seconds = num(&file["duration_seconds"]).filter(|n| *n > 0.0)?;
        let kbps = bytes * 0.008 / seconds;
        (kbps > 0.0 && kbps <= 10_000_000.0).then_some(kbps)
    })
}

// Lower is better. Preserve the server's encounter order on exact ties.
fn rank(file: &Value, cap: u32) -> (u8, u32, std::cmp::Reverse<u64>) {
    let h = resolution(file);
    let (class, distance) = if h == 0 { (2, 0) }
        else if h <= cap { (0, cap - h) } else { (1, h - cap) };
    // Only positive finite IEEE-754 values remain, so their bits sort
    // identically to the numbers without rounding close rates.
    (class, distance, std::cmp::Reverse(file_rate(file).unwrap_or(0.0).to_bits()))
}

fn label(raw: &str, key: &str) -> String {
    if !raw.is_empty() { return raw.into() }
    let word = |w: &str| if w.eq_ignore_ascii_case("imax") { "IMAX".into() } else { let mut c = w.chars(); c.next().map_or(String::new(), |first| first.to_uppercase().chain(c).collect()) };
    key.split(['_', '-']).filter(|w| !w.is_empty()).map(word).collect::<Vec<String>>().join(" ")
}
/// The entry of `key`, made where it is new, in the order they come.
fn group<T: Default>(all: &mut Vec<(String, T)>, key: String) -> &mut T {
    let at = all.iter().position(|(k, _)| *k == key).unwrap_or_else(|| { all.push((key, T::default())); all.len() - 1 });
    &mut all[at].1
}
fn named(of: &Value) -> (String, String) {
    let (raw, key) = (text(&of["edition_raw"]), text(&of["edition_key"]));
    let label = label(raw, key);
    (if key.is_empty() { label.clone() } else { key.into() }, label)
}
fn or_standard(label: String) -> String { if label.is_empty() { "Standard".into() } else { label } }

// Older Watch replies number the originals directly. A file with no
// part metadata can still be an ordinary, independently playable copy.
fn first_original(file: &Value) -> bool {
    num(&file["presentation_part_index"]).is_none_or(|n| n == 0.0 || n == 1.0)
}
fn ungrouped(watch: &Value, file: &Value) -> bool {
    let name = id(&file["file_id"]);
    !list(&watch["playback_variants"]).iter().flat_map(|v| list(&v["parts"]))
        .flat_map(|p| list(&p["versions"])).any(|v| id(&v["file_id"]) == name)
}

/// The files by cut: as the server orders them where it does, else as they come.
pub fn editions(watch: &Value) -> Vec<Edition<'_>> {
    let files = list(&watch["versions"]);
    let mut cuts: Vec<(String, Vec<&Value>)> = Vec::new();
    for variant in list(&watch["playback_variants"]) { group(&mut cuts, named(variant).0).push(variant) }
    let ordered: Vec<Edition> = cuts.into_iter().filter_map(|(key, cut)| {
        let (mut first, mut all) = (Vec::<&Value>::new(), Vec::new());
        for variant in &cut {
            let mut parts: Vec<_> = list(&variant["parts"]).iter().collect();
            // Some variants count from zero, others from one. The lowest
            // remaining index isn't necessarily the beginning of the title.
            let indexed = parts.iter().any(|p| num(&p["part_index"]).is_some());
            let base = if parts.iter().any(|p| num(&p["part_index"]) == Some(0.0)) { 0.0 } else { 1.0 };
            parts.sort_by_key(|p| num(&p["part_index"]).unwrap_or(0.0) as i64);
            for (n, part) in parts.into_iter().enumerate() {
                let opening = if indexed { num(&part["part_index"]) == Some(base) } else { n == 0 };
                for entry in list(&part["versions"]) {
                    let name = id(&entry["file_id"]);
                    if name.is_empty() { continue }
                    let Some(file) = files.iter().find(|f| id(&f["file_id"]) == name) else { continue };
                    if opening && first_original(entry) && first_original(file) && !first.iter().any(|f| id(&f["file_id"]) == name) { first.push(file) }
                    if !all.contains(&name) { all.push(name) }
                }
            }
        }
        let raw = cut.iter().map(|v| text(&v["edition_raw"])).find(|r| !r.is_empty()).unwrap_or("");
        (!first.is_empty()).then(|| Edition { label: or_standard(label(raw, &key)), id: key, files: first, all, ordered: true })
    }).collect();
    if !ordered.is_empty() { return ordered }
    let mut groups: Vec<(String, Vec<&Value>)> = Vec::new();
    // A broken variant cannot become a flat movie. Unrelated originals
    // in the same Watch remain eligible even if that variant is incomplete.
    for file in files.iter().filter(|f| ungrouped(watch, f)) { group(&mut groups, named(file).0).push(file) }
    groups.into_iter().filter_map(|(id, originals)| {
        let all = originals.iter().map(|f| super::id(&f["file_id"])).collect();
        let files: Vec<_> = originals.into_iter().filter(|f| super::parts::initial_original(files, f)).collect();
        let label = or_standard(named(files.first()?).1);
        Some(Edition { id, label, all, files, ordered: false })
    }).collect()
}

/// The file Play starts: the one the viewer chose, else the best one of the cut they chose, saw last, or are to see first.
pub fn version<'a>(watch: &'a Value, choices: &Value, cap: u32) -> Option<&'a Value> {
    let chosen = id(&choices["fileId"]);
    let cuts = editions(watch);
    if !chosen.is_empty() {
        if let Some(file) = cuts.iter().flat_map(|cut| cut.files.iter().copied()).find(|f| id(&f["file_id"]) == chosen) { return Some(file) }
        // An explicitly requested original may be outside the ordered cuts.
        if let Some(file) = list(&watch["versions"]).iter().find(|f| id(&f["file_id"]) == chosen && ungrouped(watch, f) && super::parts::initial_original(list(&watch["versions"]), f)) { return Some(file) }
    }
    // A suggested file may disappear. A version the viewer picked is mandatory.
    if yes(&choices["pinsVersion"]) { return None }
    let (seen, last) = (&watch["user_data"], id(&watch["user_data"]["last_file_id"]));
    // "" is the name of the cut without one, so a missing name is told apart.
    let by = |name: &Value| name.as_str().and_then(|n| cuts.iter().find(|e| e.id == n.trim()));
    let cut = by(&choices["editionId"]).or_else(|| by(&seen["last_edition_key"])).or_else(|| cuts.iter().find(|e| e.all.contains(&last))).or_else(|| if cuts.first()?.ordered { cuts.first() } else { opening(&cuts, cap) })?;
    cut.auto(cap)
}
/// The cut to see first: a standard one before a longer one in better quality, then by what its best file is.
fn opening<'a, 'b>(cuts: &'b [Edition<'a>], cap: u32) -> Option<&'b Edition<'a>> {
    let plainest = cuts.iter().map(Edition::special).min()?;
    cuts.iter().filter(|e| e.special() == plainest).min_by_key(|e| {
        e.auto(cap).map(|file| rank(file, cap))
    })
}

// ---- Subtitles (contracts/playback/subtitle-selection-conformance.json)

/// Generated from Silo Android ba1894e0 SubtitleLanguage.kt (AGPL-3.0).
/// Group ISO 639-2 aliases by their 639-1 primary, in primary order.
fn two(word: &str) -> &str {
    match word {
        "aar" => "aa", "abk" => "ab", "ave" => "ae", "afr" => "af", "aka" => "ak", "amh" => "am", "arg" => "an",
        "ara" => "ar", "asm" => "as", "ava" => "av", "aym" => "ay", "aze" => "az", "bak" => "ba", "bel" => "be",
        "bul" => "bg", "bih" => "bh", "bis" => "bi", "bam" => "bm", "ben" => "bn", "tib" | "bod" => "bo",
        "bre" => "br", "bos" => "bs", "cat" => "ca", "che" => "ce", "cha" => "ch", "cos" => "co", "cre" => "cr",
        "cze" | "ces" => "cs", "chu" => "cu", "chv" => "cv", "wel" | "cym" => "cy", "dan" => "da",
        "ger" | "deu" => "de", "div" => "dv", "dzo" => "dz", "ewe" => "ee", "gre" | "ell" => "el", "eng" => "en",
        "epo" => "eo", "spa" => "es", "est" => "et", "baq" | "eus" => "eu", "per" | "fas" => "fa", "ful" => "ff",
        "fin" => "fi", "fij" => "fj", "fao" => "fo", "fre" | "fra" => "fr", "fry" => "fy", "gle" => "ga",
        "gla" => "gd", "glg" => "gl", "grn" => "gn", "guj" => "gu", "glv" => "gv", "hau" => "ha", "heb" => "he",
        "hin" => "hi", "hmo" => "ho", "hrv" => "hr", "hat" => "ht", "hun" => "hu", "arm" | "hye" => "hy",
        "her" => "hz", "ina" => "ia", "ind" => "id", "ile" => "ie", "ibo" => "ig", "iii" => "ii", "ipk" => "ik",
        "ido" => "io", "ice" | "isl" => "is", "ita" => "it", "iku" => "iu", "jpn" => "ja", "jav" => "jv",
        "geo" | "kat" => "ka", "kon" => "kg", "kik" => "ki", "kua" => "kj", "kaz" => "kk", "kal" => "kl",
        "khm" => "km", "kan" => "kn", "kor" => "ko", "kau" => "kr", "kas" => "ks", "kur" => "ku", "kom" => "kv",
        "cor" => "kw", "kir" => "ky", "lat" => "la", "ltz" => "lb", "lug" => "lg", "lim" => "li", "lin" => "ln",
        "lao" => "lo", "lit" => "lt", "lub" => "lu", "lav" => "lv", "mlg" => "mg", "mah" => "mh",
        "mao" | "mri" => "mi", "mac" | "mkd" => "mk", "mal" => "ml", "mon" => "mn", "mar" => "mr",
        "may" | "msa" => "ms", "mlt" => "mt", "bur" | "mya" => "my", "nau" => "na", "nob" => "nb", "nde" => "nd",
        "nep" => "ne", "ndo" => "ng", "dut" | "nld" => "nl", "nno" => "nn", "nor" => "no", "nbl" => "nr",
        "nav" => "nv", "nya" => "ny", "oci" => "oc", "oji" => "oj", "orm" => "om", "ori" => "or", "oss" => "os",
        "pan" => "pa", "pli" => "pi", "pol" => "pl", "pus" => "ps", "por" => "pt", "que" => "qu", "roh" => "rm",
        "run" => "rn", "rum" | "ron" => "ro", "rus" => "ru", "kin" => "rw", "san" => "sa", "srd" => "sc",
        "snd" => "sd", "sme" => "se", "sag" => "sg", "sin" => "si", "slo" | "slk" => "sk", "slv" => "sl",
        "smo" => "sm", "sna" => "sn", "som" => "so", "alb" | "sqi" => "sq", "srp" => "sr", "ssw" => "ss",
        "sot" => "st", "sun" => "su", "swe" => "sv", "swa" => "sw", "tam" => "ta", "tel" => "te", "tgk" => "tg",
        "tha" => "th", "tir" => "ti", "tuk" => "tk", "tgl" => "tl", "tsn" => "tn", "ton" => "to", "tur" => "tr",
        "tso" => "ts", "tat" => "tt", "twi" => "tw", "tah" => "ty", "uig" => "ug", "ukr" => "uk", "urd" => "ur",
        "uzb" => "uz", "ven" => "ve", "vie" => "vi", "vol" => "vo", "wln" => "wa", "wol" => "wo", "xho" => "xh",
        "yid" => "yi", "yor" => "yo", "zha" => "za", "chi" | "zho" => "zh", "zul" => "zu",
        _ => word,
    }
}
/// "eng", "en" and "en-GB" are all "en". None: not said.
pub fn language(of: &Value) -> Option<String> {
    let word = low(of);
    let first = word.split(['-', '_']).next().unwrap_or("");
    (!first.is_empty() && first != "und").then(|| two(first).into())
}
fn words(name: &str) -> impl Iterator<Item = &str> { name.split(|c: char| !c.is_ascii_alphanumeric()) }
/// The words of a commentary, not of the film. The French "comment" (how) is no such word.
pub fn commentary(name: &Value) -> bool { words(&low(name)).any(|w| w.len() > 7 && w.starts_with("comment")) }
/// By its mark or its name: many tracks say it only there.
fn impaired(mark: &Value, name: &Value) -> bool {
    let name = low(name);
    yes(mark) || name.contains("closed caption") || name.contains("hearing impaired") || name.contains("hearing-impaired") || words(&name).any(|w| w == "cc" || w == "sdh")
}
fn pictures(track: &Value) -> bool { let codec = low(&track["codec"]).replace('_', ""); ["pgs", "vobsub", "dvdsub", "dvbsub"].iter().any(|p| codec.contains(p)) }
/// A name that is only the language's code says nothing.
fn own_name(name: &Value, language: &Value) -> String { let (name, code) = (low(name), low(language)); if two(&name) == two(&code) { String::new() } else { name } }

type Rank = Vec<i64>;
// SubtitleLanguage.kt folds Chinese regions into scripts. A regional
// preference breaks ties within a track class, never ahead of full dialogue.
pub(super) fn variant(tag: &Value) -> String {
    let tag = low(tag).replace('_', "-");
    let (base, suffix) = tag.split_once('-').unwrap_or((&tag, ""));
    if two(base) == "zh" {
        for part in suffix.split('-') {
            match part {
                "tw" | "hk" | "mo" | "hant" => return "hant".into(),
                "cn" | "sg" | "hans" => return "hans".into(),
                _ => {}
            }
        }
    }
    suffix.into()
}

fn plain(t: &Value, wanted: &Value) -> Rank {
    let source = match text(&t["source"]) { "external" => 1, "downloaded" => 2, _ => 0 };
    // AutoSubtitleResolverTest: the native player mounts embedded PGS.
    // Keep sidecar and other bitmap fallbacks behind text.
    let native_pgs = source == 0 && matches!(low(&t["codec"]).as_str(), "pgs" | "pgssub" | "hdmv_pgs_subtitle" | "sup");
    vec![
        commentary(&t["title"]) as i64,
        (pictures(t) && !native_pgs) as i64,
        yes(&t["forced"]) as i64,
        impaired(&t["hearingImpaired"], &t["title"]) as i64,
        // With no target language there is no preferred regional variant.
        (language(wanted).is_some() && variant(&t["language"]) != variant(wanted)) as i64,
        source,
    ]
}
/// How much of the track chosen last (`last`) this one has, in the marks and names beside its language.
fn likeness(t: &Value, last: &Value) -> [bool; 5] {
    [low(&last["source"]) == low(&t["source"]), yes(&last["forced"]) == yes(&t["forced"]), impaired(&last["hearing_impaired"], &last["label"]) == impaired(&t["hearingImpaired"], &t["title"]),
        low(&last["codec"]) == low(&t["codec"]), own_name(&last["label"], &last["language"]) == own_name(&t["title"], &t["language"])]
}
fn is_last(t: &Value, last: &Value) -> bool {
    let [source, forced, impaired, codec, name] = likeness(t, last);
    let nameless = own_name(&last["label"], &last["language"]).is_empty();
    source && forced && impaired && codec && (if nameless { !commentary(&t["title"]) } else { name })
        && (low(&last["language"]) == low(&t["language"]) || language(&last["language"]).is_some_and(|l| Some(l) == language(&t["language"])))
}

/// The track to start with, by its `selectionIndex`. `by`: the viewer's language (null: not set, "": none), `mode` (off, auto, always),
/// `showForced`, the sound's language, and the `signature` of the track chosen last for the series.
pub fn subtitle(tracks: &[Value], by: &Value) -> Option<i64> {
    let can: Vec<&Value> = tracks.iter().filter(|t| !yes(&t["unplayable"])).collect();
    let within = |lang: &Option<String>, forced: bool| -> Vec<&Value> { can.iter().copied().filter(|t| lang.is_some() && language(&t["language"]) == *lang && (!forced || yes(&t["forced"]))).collect() };
    let forced = |tag: &Value| {
        if !yes(&by["showForced"]) { return None }
        within(&language(tag), true).into_iter().min_by_key(|t| plain(t, tag))
    };
    let (mode, sound, last) = (low(&by["mode"]), language(&by["audioLanguage"]), &by["signature"]);
    let found = (|| {
        // Off still shows what the film itself translates.
        if mode == "off" { return forced(&by["audioLanguage"]) }
        if last.is_object() {
            let saved = variant(&last["language"]);
            let exact = can.iter().copied().filter(|t| is_last(t, last)).min_by_key(|t| {
                (variant(&t["language"]) != saved, !own_name(&t["title"], &t["language"]).is_empty())
            });
            if exact.is_some() { return exact }
        }
        if by["preferredLanguage"].as_str().is_some_and(|l| l.trim().is_empty()) { return None }
        let wanted = language(&by["preferredLanguage"]);
        if wanted.is_none() && mode != "always" { return forced(&by["audioLanguage"]) }
        if mode != "always" && sound == wanted { return forced(&by["preferredLanguage"]) }
        // A series seen with SDH keeps it where the very track is missing, and none moves to a commentary by itself.
        let rank = |t: &Value, tag: &Value| -> Rank {
            if !last.is_object() { return plain(t, tag) }
            let [source, forced, impaired, codec, name] = likeness(t, last).map(i64::from);
            [vec![(commentary(&t["title"]) != commentary(&last["label"])) as i64, -(4 * source + 2 * forced + 2 * impaired + codec + name)], plain(t, tag)].concat()
        };
        // Always without a language still requests full dialogue. An explicit
        // blank above disables automatic selection for this title.
        let preferred: Vec<_> = can.iter().copied()
            .filter(|t| wanted.is_none() || language(&t["language"]) == wanted).collect();
        let fallback_tag = &by["fallbackLanguage"];
        let fallback = language(fallback_tag);
        if wanted.is_some() && fallback.is_some() && wanted != fallback
            && (mode == "always" || sound != fallback)
            && preferred.iter().all(|t| yes(&t["forced"])) {
            let best = within(&fallback, false).into_iter()
                .filter(|t| preferred.is_empty() || !yes(&t["forced"]))
                .min_by_key(|t| rank(t, fallback_tag));
            if best.is_some() { return best }
        }
        preferred.into_iter().min_by_key(|t| rank(t, &by["preferredLanguage"]))
            .or_else(|| forced(&by["audioLanguage"]))
    })()?;
    num(&found["selectionIndex"]).map(|n| n as i64)
}

// ---- The same tracks in another file of the title

// A track ID is local to one file. Compare catalog metadata first and
// use the ordinal only to disambiguate genuinely identical rows.
pub(super) fn audio_row(file: &Value, at: i64) -> Option<(usize, &Value)> {
    let mut rows = list(&file["audio_tracks"]).iter().enumerate()
        .filter(|(n, t)| super::index(t, *n) == at);
    let (n, t) = rows.next()?;
    (rows.next().is_none() && t.is_object() && (0..=9_007_199_254_740_991).contains(&at)
        && (t["index"].is_null() || t["index"].as_f64() == Some(at as f64))).then_some((n, t))
}

fn comments(t: &Value) -> bool {
    commentary(&t["title"]) || commentary(&t["embedded_title"])
        || yes(&t["commentary"]) || yes(&t["is_commentary"])
}

pub(super) const ROLES: &[&str] = &["audio_description", "is_audio_description", "descriptive", "is_descriptive",
    "hearing_impaired", "is_hearing_impaired", "visual_impaired", "visually_impaired", "commentary", "is_commentary"];

fn main_mix(track: &Value) -> bool {
    !yes(&track["unplayable"]) && !ROLES.iter().any(|key| yes(&track[*key]))
        && !["title", "embedded_title", "label"].iter().any(|key| {
            let name = low(&track[*key]);
            commentary(&track[*key]) || name.contains("descripti") || name.contains("described audio")
                || name.contains("described video")
                || words(&name).any(|s| s == "ad")
        })
}

// Do not put an unavailable decoder first in a start request. The actual
// room and the current channel limits are checked later by the player.
pub(super) fn candidate_codec(track: &Value) -> bool {
    #[cfg(any(feature = "player", test))]
    {
        use plx_os::devcaps::{audio_codec_id, audio_track_fits, APP_DECODED, DP_AUDIO_CODECS};
        let channels = num(&track["channels"]).unwrap_or(0.0);
        let sample = num(&track["sample_rate"]).unwrap_or(0.0);
        if !(0.0..=8.0).contains(&channels) || channels.fract() != 0.0
            || sample < 0.0 || sample.fract() != 0.0 || sample > u32::MAX as f64
            || !audio_track_fits(text(&track["codec"]), channels as i64, sample as i64) { return false }
        let codec = audio_codec_id(text(&track["codec"]));
        DP_AUDIO_CODECS.split(',').any(|name| name == codec)
            || APP_DECODED.iter().any(|entry| entry.id == codec)
    }
    #[cfg(not(any(feature = "player", test)))]
    { known(track) }
}

/// None means Watch supplied no inventory. An empty set means it did
/// supply one, but no addressable main mix qualifies. When no language
/// was requested the server can choose among the eligible tracks.
struct MainAudio { ids: Vec<i64>, choose: bool }

fn main_audio(file: &Value, original: bool, confirmed: Option<i64>) -> Option<MainAudio> {
    ranked_audio(file, original, confirmed, None)
}

fn ranked_audio(file: &Value, original: bool, confirmed: Option<i64>, language_hint: Option<&Value>) -> Option<MainAudio> {
    let tracks = list(&file["audio_tracks"]);
    if tracks.is_empty() { return None }
    let effective = confirmed.or_else(|| num(&file["effective_audio_track_index"])
        .filter(|n| n.fract() == 0.0).map(|n| n as i64))
        .and_then(|n| audio_row(file, n)).map(|(i, _)| i);
    let default = tracks.iter().position(|t| yes(&t["default"]));
    let anchor = effective.or(default).unwrap_or(0);
    let lang = language_hint.unwrap_or(&file["effective_audio_language"]);
    let wanted = if language(lang).is_some() { lang } else { &tracks[anchor]["language"] };
    let base = language(wanted);
    // A wholly untagged inventory has no language boundary to cross. A
    // mixed inventory without an anchor must keep the server's choice.
    let declared = effective.is_some() || default.is_some() || language(lang).is_some();
    let mixed = base.is_none() && tracks.iter().any(|t| spoken(t).is_some());
    let known_codecs = tracks.iter().any(known);
    let region = variant(wanted);
    let mut ranked = Vec::new();
    let mut one_language = true;
    let limit = spool_handoff::TRACK_LIMIT as usize;
    // Keep at most one entry per addressable stream. A duplicate anywhere
    // in the inventory makes its server ID ambiguous, even after the limit.
    let mut rows = std::collections::HashMap::new();
    for (n, track) in tracks.iter().enumerate() {
        let at = super::index(track,n);
        if n < limit {
            rows.entry(at).and_modify(|row| *row = None).or_insert(Some(n));
        } else if let Some(row) = rows.get_mut(&at) {
            *row = None;
        }
    }
    for (n, track) in tracks.iter().take(limit).enumerate() {
        let matches_base = spoken(track) == base;
        one_language &= matches_base;
        if !track.is_object() || !main_mix(track) || original && known_codecs && !candidate_codec(track) { continue }
        let at = super::index(track,n);
        if rows.get(&at) != Some(&Some(n)) || !(0..=9_007_199_254_740_991).contains(&at)
            || !track["index"].is_null() && track["index"].as_f64() != Some(at as f64) { continue }
        let tag = variant(&track["language"]);
        let comparable = matches_base && (region.is_empty() || tag.is_empty() || tag == region);
        if declared && !mixed && !comparable { continue }
        let kbps = rate(&track["bitrate"]);
        // A missing measurement cannot establish that the main default
        // is worse. Keep it, or the effective mix if there is no default.
        // Compare the remaining known rates without guessing from a codec.
        let preserve = kbps.is_none() && Some(n) == default.or(effective);
        let priority = (!region.is_empty() && tag != region, !preserve,
            std::cmp::Reverse(kbps.map(f64::to_bits)), !yes(&track["default"]), Some(n) != effective);
        ranked.push((priority,at,comparable));
    }
    let choose = !mixed && (declared || one_language);
    ranked.sort_by_key(|&(priority,_,_)| priority);
    let ids = ranked.into_iter().filter_map(|(_,at,comparable)| {
        (!choose || comparable).then_some(at)
    }).collect();
    Some(MainAudio { ids, choose })
}

pub(super) fn downmix(track: &Value) -> bool {
    #[cfg(any(feature = "player", test))]
    {
        plx_os::devcaps::downmix_pcm(text(&track["codec"]), track["channels"].as_i64().unwrap_or(0),
            track["sample_rate"].as_i64().unwrap_or(0))
    }
    #[cfg(not(any(feature = "player", test)))]
    { let _ = track; false }
}

/// Only resolve a surround source against a lower-channel alternative
/// inside one verified main-language set. Never include a role track.
pub(super) fn surround_main(file: &Value) -> Option<i64> {
    let rows = main_audio(file, false, None)?;
    if !rows.choose { return None }
    let at = *rows.ids.first()?;
    let (_,track) = audio_row(file,at)?;
    if !downmix(track) { return None }
    let width = num(&track["channels"])?.min(6.0);
    (!rows.ids.iter().any(|&id| audio_row(file,id).is_some_and(|(_,other)|
        candidate_codec(other) && (yes(&other["atmos"]) || num(&other["channels"]) >= Some(width))))).then_some(at)
}

pub(super) fn main_available(file: &Value) -> bool {
    main_audio(file, true, None).is_none_or(|a| !a.ids.is_empty())
}

/// Without a language hint, the server can supply one from a validated
/// original. Do not rank across languages or send excluded siblings to the
/// receiver. An untagged selection in a mixed file has no safe siblings.
pub(super) fn confirmed_sounds(file: &Value, at: i64) -> Vec<i64> {
    let Some(rows) = main_audio(file, true, Some(at)) else { return vec![] };
    if !rows.ids.contains(&at) { return vec![] }
    if rows.choose { rows.ids } else { vec![at] }
}

pub(super) fn auto_sounds(file: &Value) -> Vec<i64> {
    if list(&file["audio_tracks"]).len() < 2 { return vec![] }
    main_audio(file, true, None).filter(|a| a.choose).map_or_else(Vec::new,|a| a.ids)
}

/// A conversion embeds one track. If the original is incompatible, the
/// server may convert the same main mix, but never guess an excluded role.
pub(super) fn consent_mix(file: &Value) -> Result<Option<i64>, ()> {
    let Some(mut rows) = main_audio(file, true, None) else { return Ok(None) };
    if rows.ids.is_empty() {
        rows = main_audio(file, false, None).ok_or(())?;
    }
    if rows.ids.is_empty() { return Err(()) }
    if rows.choose || rows.ids.len() == 1 { return Ok(Some(rows.ids[0])) }
    if rows.ids.len() != list(&file["audio_tracks"]).len() { return Err(()) }
    Ok(None)
}

// Older replies sometimes only name the effective ordinal. Preserve
// their start shape, then protect that track on the confirmed original.
pub(super) fn request_mix(file: &Value) -> Option<i64> {
    let rows = auto_sounds(file);
    let at = *rows.first()?;
    let (_,track) = audio_row(file,at)?;
    let legacy = rows.len() == 1 && num(&file["effective_audio_track_index"]) == Some(at as f64)
        && language(&file["effective_audio_language"]).is_none() && !yes(&track["default"])
        && track["index"].is_null() && rate(&track["bitrate"]).is_none();
    (!legacy).then_some(at)
}

fn known(t: &Value) -> bool { !matches!(low(&t["codec"]).as_str(), "" | "unknown") }

fn spoken(t: &Value) -> Option<String> {
    language(&t["language"]).filter(|s| !matches!(s.as_str(), "mul" | "mis" | "zxx"))
}

fn identical(a: &Value, b: &Value) -> bool {
    spoken(a) == spoken(b) && variant(&a["language"]) == variant(&b["language"])
        && comments(a) == comments(b) && ROLES.iter().all(|&key| a[key] == b[key])
        && ["title", "embedded_title", "layout", "codec"].iter().all(|&k| low(&a[k]) == low(&b[k]))
        && num(&a["channels"]).unwrap_or_default() == num(&b["channels"]).unwrap_or_default()
}

// Automatic picture selection cannot make the best-effort substitutions
// used by a manual quality switch. Both ends must identify one unique mix.
pub(super) fn exact_sound(from: &Value, to: &Value, at: i64) -> Option<i64> {
    let (_, was) = audio_row(from, at)?;
    if !known(was) || spoken(was).is_none() || !num(&was["channels"]).is_some_and(|n| n > 0.0) {
        return None
    }
    let unique = |file: &Value| {
        let mut rows = list(&file["audio_tracks"]).iter().enumerate().filter(|(_, row)|
            identical(was,row) && ["profile", "sample_rate", "label"].iter().all(|&k| row[k] == was[k]));
        let (n, row) = rows.next()?;
        let index = super::index(row, n);
        (rows.next().is_none() && audio_row(file,index).is_some_and(|(i,_)| i == n)).then_some(index)
    };
    if unique(from)? != at { return None }
    unique(to)
}

pub(super) fn exact_subtitle(from: &Value, to: &Value, at: i64) -> Option<i64> {
    let was = numbered(from).into_iter().find(|(i,_)| *i == at)?.1;
    spoken(was)?;
    if text(&was["codec"]).is_empty() && text(&was["format"]).is_empty() { return None }
    let unique = |file: &Value| {
        let mut rows = numbered(file).into_iter().filter(|(_, row)|
            ["language", "label", "title", "embedded_title", "codec", "format", "external",
                "forced", "hearing_impaired", "sdh", "commentary", "is_commentary"].iter()
                .all(|&k| row[k] == was[k]));
        let n = rows.next()?.0;
        rows.next().is_none().then_some(n)
    };
    if unique(from)? != at { return None }
    unique(to)
}

fn resolve(was: &Value, row: usize, to: &Value) -> Option<i64> {
    let tracks = list(&to["audio_tracks"]);
    let known_only = tracks.iter().any(known);
    let lang = spoken(was);
    let name = |t: &Value| {
        let title = own_name(&t["title"], &t["language"]);
        let name = if title.is_empty() { low(&t["embedded_title"]) } else { title };
        if name == "main" { String::new() } else { name }
    };
    let title = name(was);
    let mut best = None;
    let mut tied = false;
    for (n, t) in tracks.iter().enumerate() {
        if known_only && !known(t) || comments(was) != comments(t) || spoken(t) != lang { continue }
        let exact = identical(was, t);
        if !exact && (lang.is_none() || !comments(was) && title != name(t)) { continue }
        let rank = (!exact, variant(&was["language"]) != variant(&t["language"]),
            title != name(t), low(&was["codec"]) != low(&t["codec"]),
            !text(&was["profile"]).is_empty() && low(&was["profile"]) != low(&t["profile"]), num(&was["channels"]) != num(&t["channels"]),
            low(&was["layout"]) != low(&t["layout"]), exact && row != n);
        match best {
            Some((prior, _)) if prior < rank => continue,
            Some((prior, _)) if prior == rank => tied = true,
            _ => { best = Some((rank, super::index(t, n))); tied = false; }
        }
    }
    let (_, at) = best?;
    if tied { return None }
    audio_row(to, at).map(|_| at)
}

pub fn same_sound(from: &Value, to: &Value, at: Option<i64>) -> Option<i64> {
    let (row, was) = audio_row(from, at?)?;
    resolve(was, row, to)
}

// Watch exposes the server's effective default, which loses an explicit
// ordinal among duplicates. Consult the profile only for ambiguous copies.
pub(crate) fn needs_audio_preference(file: &Value) -> bool {
    let rows = list(&file["audio_tracks"]);
    let mut languages = std::collections::HashSet::new();
    rows.iter().any(|t| !main_mix(t) || !languages.insert(spoken(t))
        || spoken(t).is_none() && rows.len() > 1 && !file["effective_audio_track_index"].is_null())
}

// Never reuse an ordinal across copies. A language is a hint for the
// normal main-track ranking, including its role and duplicate-ID guards.
pub(crate) fn fallback_sound<'a>(file: &'a Value, signature: &Value) -> Option<(i64, &'a Value)> {
    let base = Value::String(spoken(signature)?);
    let at = *ranked_audio(file, true, None, Some(&base))?.ids.first()?;
    Some((at, audio_row(file, at)?.1))
}

pub(crate) fn valid_signature(signature: &Value) -> bool {
    let strings = ["language", "codec", "title", "embedded_title", "layout", "label", "profile"];
    let numbers = ["channels", "sample_rate"];
    strings.iter().all(|&k| signature[k].is_null() || signature[k].is_string())
        && numbers.iter().all(|&k| signature[k].is_null() || signature[k].as_u64().is_some_and(|n| n > 0))
        && ROLES.iter().all(|&k| signature[k].is_null() || signature[k].is_boolean())
        && (strings.iter().any(|&k| !text(&signature[k]).trim().is_empty())
            || numbers.iter().any(|&k| !signature[k].is_null()))
}

pub(crate) fn saved_sound(file: &Value, pref: &Value) -> Option<i64> {
    let signature = &pref["track_signature"];
    if signature.as_object().is_none_or(|fields| fields.is_empty()) { return None }
    let row = usize::try_from(pref["audio_track_index"].as_u64()?).ok()?;
    // The preference endpoint stores a smaller signature than Watch. Filter
    // by everything it returned before using the episode's original ordinal.
    // Two otherwise identical rows can differ in role or receiver format.
    let tracks = list(&file["audio_tracks"]);
    let known_only = tracks.iter().any(known);
    let mut selected: Option<(usize, &Value)> = None;
    let mut duplicate = false;
    for (n, track) in tracks.iter().enumerate() {
        if (known_only && !known(track)) || spoken(signature) != spoken(track)
            || variant(&signature["language"]) != variant(&track["language"])
            || ["codec", "profile", "layout", "title", "embedded_title", "label"].iter()
                .any(|&k| !text(&signature[k]).is_empty() && low(&signature[k]) != low(&track[k]))
            || ["channels", "sample_rate"].iter().any(|&k| !signature[k].is_null()
                && (num(&signature[k]).is_none() || num(&signature[k]) != num(&track[k])))
            || ROLES.iter().any(|&k| !signature[k].is_null() && signature[k] != track[k]) {
            continue
        }
        if let Some((_, first)) = selected {
            if !identical(first, track)
                || ["profile", "sample_rate", "label"].iter().any(|&k| first[k] != track[k]) {
                return None
            }
            duplicate = true;
        }
        if selected.is_none() || n == row { selected = Some((n, track)); }
    }
    let (n, track) = selected?;
    if (duplicate && n != row) || comments(signature) != comments(track) { return None }
    let at = super::index(track, n);
    (audio_row(file, at)?.0 == n).then_some(at)
}

/// The file's subtitles by the numbers a session gives them: those beside the file first, then those in it.
pub(super) fn numbered(file: &Value) -> Vec<(i64, &Value)> {
    let (beside, within): (Vec<_>, Vec<_>) = list(&file["subtitle_tracks"]).iter().partition(|t| yes(&t["external"]));
    beside.into_iter().chain(within).enumerate().map(|(n, t)| (n as i64, t)).collect()
}
pub fn same_subtitle(from: &Value, to: &Value, at: Option<i64>) -> Option<i64> {
    let was = numbered(from).into_iter().find(|(n, _)| Some(*n) == at)?.1;
    let lang = language(&was["language"])?;
    numbered(to).into_iter().filter(|(_, t)| language(&t["language"]).as_ref() == Some(&lang) && yes(&t["forced"]) == yes(&was["forced"])).min_by_key(|(_, t)| pictures(t)).map(|(n, _)| n)
}

/// What a short skip back shows while subtitles are off: the words being said, else those in the viewer's language.
pub fn moment<'a>(tracks: impl Iterator<Item = &'a Value>, sound: &Value, own: &Value) -> Option<&'a Value> {
    let can: Vec<&Value> = tracks.filter(|t| !commentary(&t["label"])).collect();
    let best = |lang: &Value, forced: bool| {
        let lang = language(lang)?;
        can.iter().copied().filter(|t| yes(&t["forced"]) == forced && language(&t["language"]).as_ref() == Some(&lang)).min_by_key(|t| yes(&t["hearing_impaired"]))
    };
    best(sound, false).or_else(|| best(own, false)).or_else(|| best(sound, true))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_saved_mix_never_degrades_into_a_similar_track() {
        let wanted = json!({"codec":"truehd","profile":"Atmos","channels":8,"language":"en-US",
            "title":"Main","layout":"7.1","audio_description":false});
        let pref = json!({"audio_track_index":0,"track_signature":wanted});
        let mut track = wanted;
        track["index"] = 6.into();
        track["codec"] = "TrueHD".into();
        assert_eq!(saved_sound(&json!({"audio_tracks":[track]}), &pref), Some(6));
        for (field, wrong) in [("codec",json!("ac3")), ("profile",json!("Core")), ("channels",json!(6)),
            ("language",json!("en-GB")), ("layout",json!("5.1")), ("audio_description",json!(true)),
            ("title",json!("Commentary"))] {
            let mut other = track.clone();
            other[field] = wrong;
            assert_eq!(saved_sound(&json!({"audio_tracks":[other]}), &pref), None, "{field}");
        }
    }

    #[test]
    fn silos_own_cases_for_the_first_subtitle() {
        let all: Value = serde_json::from_str(include_str!("../../tests/subtitle-selection-conformance.json")).unwrap();
        assert!(list(&all["cases"]).len() > 10);
        for case in list(&all["cases"]) {
            let tracks: Vec<Value> = list(&case["tracks"]).iter().map(|t| json!({
                "selectionIndex": t["index"], "language": t["language"], "codec": t["codec"], "title": t["title"], "forced": t["forced"], "hearingImpaired": t["hearing_impaired"], "source": t["source"], "unplayable": t["unplayable"],
            })).collect();
            let by = json!({ "preferredLanguage": case["preferred_language"], "mode": case["mode"], "showForced": case["show_forced"], "audioLanguage": case["audio_language"], "signature": case["track_signature"] });
            assert_eq!(subtitle(&tracks, &by), case["expected_index"].as_i64(), "{}", case["name"]);
        }
    }
    #[test]
    fn remembered_region_breaks_a_signature_tie() {
        let tracks = [
            json!({"language":"pt-PT","selectionIndex":7,"source":"embedded","codec":"srt"}),
            json!({"language":"por_BR","selectionIndex":3,"source":"embedded","codec":"srt"})
        ];
        let by = json!({"mode":"auto","signature":{"language":"pt-BR","source":"embedded","codec":"srt"}});
        assert_eq!(subtitle(&tracks, &by), Some(3));
        assert_eq!(subtitle(&tracks[..1], &by), Some(7));
    }

    #[test]
    fn always_without_a_target_keeps_the_file_order_across_variants() {
        let mut tracks = [
            json!({"selectionIndex":7,"language":"pt-BR","source":"embedded","codec":"srt"}),
            json!({"selectionIndex":3,"language":"en","source":"embedded","codec":"srt"})
        ];
        let by = json!({"mode":"always", "preferredLanguage":null});
        assert_eq!(subtitle(&tracks, &by), Some(7));
        tracks.reverse();
        assert_eq!(subtitle(&tracks, &by), Some(3));
    }

    #[test]
    fn always_ranks_playable_dialogue_when_language_is_unset() {
        let tracks = [
            json!({"selectionIndex":0,"language":"en","unplayable":true}),
            json!({"selectionIndex":1,"language":"fr","forced":true}),
            json!({"selectionIndex":4,"language":"de"})
        ];
        let mut by = json!({"mode":"always", "showForced":false});
        assert_eq!(subtitle(&tracks, &by), Some(4));
        by["preferredLanguage"] = "".into();
        assert_eq!(subtitle(&tracks, &by), None);
    }

    #[test]
    fn auto_without_a_language_shows_only_what_the_film_translates() {
        let tracks = [json!({ "selectionIndex": 0, "language": "eng", "forced": true }), json!({ "selectionIndex": 1, "language": "en" })];
        let by = |language: Value| json!({ "preferredLanguage": language, "mode": "always", "showForced": true, "audioLanguage": "en-GB" });
        assert_eq!(subtitle(&tracks, &json!({"mode":"auto","showForced":true,"audioLanguage":"en-GB"})), Some(0));
        assert_eq!(subtitle(&tracks, &by(Value::Null)), Some(1));
        assert_eq!(subtitle(&tracks, &by("".into())), None);
        assert_eq!(subtitle(&tracks, &by("en".into())), Some(1));
    }
    // Independent fixtures for Silo Android AutoSubtitleResolverTest.
    #[test]
    fn language_aliases_variants_and_native_image_tracks() {
        for (tag, primary) in [("fre", "fr"), ("fra", "fr"), ("POR_BR", "pt"), ("tib", "bo"), ("bod", "bo"), ("gle", "ga")] {
            assert_eq!(language(&json!(tag)).as_deref(), Some(primary));
        }
        let pick = |tag, tracks: Value| subtitle(list(&tracks), &json!({"preferredLanguage":tag, "mode":"always"}));
        let tracks = json!([
            {"selectionIndex":4,"language":"pt-PT","source":"embedded","codec":"subrip"},
            {"selectionIndex":0,"language":"por_BR","source":"external","codec":"srt"},
            {"selectionIndex":5,"language":"zh-CN","source":"embedded"},
            {"selectionIndex":6,"language":"zh-TW","source":"embedded"},
            {"selectionIndex":7,"language":"en","source":"external","codec":"srt"},
            {"selectionIndex":9,"language":"eng","source":"embedded","codec":"hdmv_pgs_subtitle"}
        ]);
        assert_eq!(pick("pt-BR", tracks.clone()), Some(0));
        assert_eq!(pick("zh-Hant", tracks.clone()), Some(6));
        assert_eq!(pick("en", tracks.clone()), Some(9));
        let mut forced = tracks;
        forced[1]["forced"] = true.into();
        assert_eq!(pick("pt-BR", forced), Some(4));
    }

    #[test]
    fn fallback_subtitles_respect_the_wanted_language_audio_and_playable_tracks() {
        let tracks = [
            json!({"selectionIndex":0,"language":"fr","forced":true}),
            json!({"selectionIndex":1,"language":"fra","source":"embedded","codec":"srt"}),
            json!({"selectionIndex":2,"language":"pt-PT","source":"embedded"}),
            json!({"selectionIndex":3,"language":"por_BR","source":"external"}),
            json!({"selectionIndex":4,"language":"pt-BR","unplayable":true}),
            json!({"selectionIndex":5,"language":"en","forced":true}),
        ];
        let mut context = json!({"preferredLanguage":"fr","fallbackLanguage":"pt-BR","audioLanguage":"en",
            "showForced":true,"mode":"always"});
        assert_eq!(subtitle(&tracks,&context),Some(1));
        let without_full: Vec<_> = tracks.iter().filter(|row| row["selectionIndex"] != 1).cloned().collect();
        assert_eq!(subtitle(&without_full,&context),Some(3));
        // Only Auto drops the fallback for matching sound.
        context["audioLanguage"] = "pt-PT".into();
        assert_eq!(subtitle(&without_full,&context),Some(3));
        context["mode"] = "auto".into();
        assert_eq!(subtitle(&without_full,&context),Some(0));
        context["audioLanguage"] = "fra".into();
        assert_eq!(subtitle(&without_full,&context),Some(0));
        context["mode"] = "off".into();
        context["audioLanguage"] = "en".into();
        assert_eq!(subtitle(&without_full,&context),Some(5));
        context["mode"] = "always".into();
        context["signature"] = json!({"language":"en","forced":true});
        assert_eq!(subtitle(&without_full,&context),Some(5));
        context["signature"] = Value::Null;
        context["preferredLanguage"] = "".into();
        assert_eq!(subtitle(&without_full,&context),None);
    }

    fn film() -> Value {
        json!({ "versions": [
            { "file_id": "1", "resolution": "1080p", "file_size": 9 }, { "file_id": "2", "resolution": "4K", "hdr": true }, { "file_id": "3", "resolution": "2160p" },
            { "file_id": "4", "resolution": "2160p", "hdr": true, "edition_key": "extended_cut" }, { "file_id": "5" },
        ] })
    }
    fn picked(watch: &Value, choices: Value, cap: u32) -> String { version(watch, &choices, cap).map(|f| id(&f["file_id"])).unwrap_or_default() }
    #[test]
    fn the_best_file_within_the_resolution_plays() {
        let film = film();
        assert_eq!(picked(&film, json!({}), 2160), "2");
        assert_eq!(picked(&film, json!({}), 1080), "1");
        assert_eq!(picked(&film, json!({}), 480), "1", "the nearest above");
        assert_eq!(picked(&film, json!({ "fileId": 5 }), 2160), "5", "a number is the same id");
        assert_eq!(picked(&film, json!({ "editionId": "extended_cut" }), 1080), "4");
        assert_eq!(picked(&json!({ "versions": [{ "file_id": 7 }] }), json!({}), 2160), "7");
        assert_eq!(picked(&json!({}), json!({}), 2160), "");
    }
    #[test]
    fn the_cut_seen_last_goes_on() {
        let mut film = film();
        film["user_data"] = json!({ "last_file_id": 4 });
        assert_eq!(picked(&film, json!({}), 2160), "4");
        film["user_data"] = json!({ "last_file_id": 4, "last_edition_key": "" });
        assert_eq!(picked(&film, json!({}), 2160), "2");
    }
    #[test]
    fn the_servers_order_counts_where_it_gives_one() {
        let mut film = film();
        film["playback_variants"] = json!([
            { "edition_key": "extended_cut", "parts": [{ "part_index": 0, "versions": [{ "file_id": 4 }] }] },
            { "parts": [{ "part_index": 1, "versions": [{ "file_id": "5" }] }, { "part_index": 0, "versions": [{ "file_id": "3" }, { "file_id": "2" }, { "file_id": "1" }] }] },
        ]);
        let cuts = editions(&film);
        assert_eq!(cuts.iter().map(|e| (e.label.as_str(), e.all.join(","))).collect::<Vec<_>>(), [("Extended Cut", "4".into()), ("Standard", "5,3,2,1".to_string())].map(|(l, a): (&str, String)| (l, if l == "Standard" { "3,2,1,5".into() } else { a })));
        assert_eq!(picked(&film, json!({}), 2160), "4", "its first cut");
        assert_eq!(picked(&film, json!({ "editionId": "" }), 2160), "3", "its first file");
    }
    #[test]
    fn multipart_sound_keeps_the_chosen_codec_among_duplicate_languages_and_titles() {
        for codec in ["truehd", "dts", "ac3"] {
            for title in [None, Some("Main")] {
                let from = json!({"audio_tracks":[{"index":7,"language":"eng","title":title,"codec":codec}]});
                let other = if codec == "ac3" { "truehd" } else { "ac3" };
                let same = if title.is_some() { codec.to_uppercase() } else { codec.to_owned() };
                let to = json!({"audio_tracks":[
                    {"index":8,"language":"fr","title":title,"codec":codec},
                    {"index":7,"language":"en","title":title,"codec":other},
                    {"index":13,"language":"en","title":title,"codec":same}
                ]});
                assert_eq!(same_sound(&from, &to, Some(7)), Some(13), "{codec} {title:?}");
            }
        }
    }

    #[test]
    fn multipart_sound_keeps_commentary_and_distinct_mix_names_ahead_of_codec() {
        let from = json!({"audio_tracks":[
            {"language":"en","codec":"truehd"},
            {"language":"en","codec":"ac3","title":"Director commentary"},
            {"language":"en","codec":"ac3","title":"Original mono"}
        ]});
        let to = json!({"audio_tracks":[
            {"language":"eng","codec":"truehd","title":"Commentary"},
            {"language":"eng","codec":"ac3"},
            {"language":"eng","codec":"dts","title":"Original mono"}
        ]});
        assert_eq!(same_sound(&from, &to, Some(0)), Some(1));
        assert_eq!(same_sound(&from, &to, Some(1)), Some(0));
        assert_eq!(same_sound(&from, &to, Some(2)), Some(2));
    }

    #[test]
    fn tracks_are_found_again_in_another_file() {
        let a = json!({ "audio_tracks": [{ "language": "en", "title": "Director" }, { "language": "de" }], "subtitle_tracks": [{ "language": "en" }, { "language": "de", "external": true }] });
        let b = json!({ "audio_tracks": [{ "index": 3, "language": "eng" }, { "index": 4, "language": "eng", "title": "Director" }], "subtitle_tracks": [{ "language": "eng", "codec": "pgs" }, { "language": "eng", "codec": "subrip" }] });
        assert_eq!((same_sound(&a, &b, Some(0)), same_sound(&a, &b, Some(1)), same_sound(&a, &b, None)), (Some(4), None, None));
        assert_eq!((same_subtitle(&a, &b, Some(1)), same_subtitle(&a, &b, Some(0))), (Some(1), None));
    }
}

#[cfg(test)]
mod startable_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_missing_first_disc_is_not_a_flat_movie_or_a_pinnable_file() {
        for parts in [
            json!([{"part_index":2,"versions":[{"file_id":22}]}]),
            json!([{"part_index":1,"versions":[{"file_id":11}]},{"part_index":2,"versions":[{"file_id":22}]}]),
            json!([{"part_index":0,"versions":[]},{"part_index":1,"versions":[{"file_id":22}]}]),
        ] {
            let mut watch = json!({"versions":[{"file_id":"22"}],"playback_variants":[{"parts":parts}]});
            let pin = json!({"fileId":22,"pinsVersion":true});
            assert!(editions(&watch).is_empty());
            assert!(version(&watch, &json!({}), 2160).is_none());
            assert!(version(&watch, &pin, 2160).is_none());
            watch["versions"].as_array_mut().unwrap().push(json!({"file_id":33}));
            assert_eq!(version(&watch, &json!({}), 2160).unwrap()["file_id"], 33);
            assert!(version(&watch, &pin, 2160).is_none());
        }
    }

    #[test]
    fn both_index_bases_keep_later_discs_for_progression_only() {
        for first in [0, 1] {
            let watch = json!({"versions":[{"file_id":11},{"file_id":22},{"file_id":33}],
                "playback_variants":[{"parts":[
                    {"part_index":first+1,"versions":[{"file_id":22}]},
                    {"part_index":first,"versions":[{"file_id":"11"}]}
                ]}], "user_data":{"last_file_id":"22"}});
            let cuts = editions(&watch);
            assert_eq!(cuts[0].all.join(","), "11,22");
            assert_eq!(cuts[0].files.len(), 1);
            assert_eq!(version(&watch, &json!({}), 2160).unwrap()["file_id"], 11);
            assert!(version(&watch, &json!({"fileId":22, "pinsVersion":true}), 2160).is_none());
            for chosen in [11,33] {
                assert_eq!(version(&watch, &json!({"fileId":chosen, "pinsVersion":true}), 2160).unwrap()["file_id"], chosen);
            }
        }
    }

    #[test]
    fn older_originals_without_variants_keep_their_part_numbers() {
        let mut watch = json!({"versions":[{"file_id":22,"presentation_part_index":2,"resolution":"4k"}]});
        assert!(editions(&watch).is_empty());
        watch["versions"].as_array_mut().unwrap().push(json!({"file_id":11,"presentation_part_index":1}));
        let cuts = editions(&watch);
        assert_eq!(cuts[0].all.join(","), "22,11");
        assert_eq!(cuts[0].files.len(), 1);
        assert_eq!(version(&watch, &json!({}), 2160).unwrap()["file_id"], 11);
        assert!(version(&watch, &json!({"fileId":22,"pinsVersion":true}), 2160).is_none());
    }
}
