//! Resolve the picture before asking for a stream. The file, track map,
//! receiver choice and range declaration must all describe that same copy.
use super::{id, json, list, num, order, p7, pick, text, yes, Parts, Value};

pub(in crate::silo) fn codec(file: &Value) -> &str {
    let stream = text(&file["video_tracks"][0]["codec"]);
    if stream.is_empty() { text(&file["codec_video"]) } else { stream }
}

/// WebM uses our Matroska reader, but the panel must take this picture.
/// Don't advertise every codec a different WebM file might contain.
fn native_webm(open: &Value, file: &Value) -> bool {
    let video = &open["video"];
    if video["detected"] != true || !text(&file["container"]).eq_ignore_ascii_case("webm") { return false }
    let track = &file["video_tracks"][0];
    let depth = track["bit_depth"].as_u64().unwrap_or(8);
    if !matches!(depth, 8 | 10) { return false }
    let name = codec(file).to_ascii_lowercase();
    let raster = &video["raster"][&name];
    if ["width", "height"].iter().enumerate().any(|(i, &key)| {
        raster[i].as_u64().is_some_and(|limit| limit > 0 && track[key].as_u64().is_some_and(|n| n > limit))
    }) { return false }
    match name.as_str() {
        "vp9" => video["vp9"] == true && depth <= video["vp9Bits"].as_u64().unwrap_or(8),
        "av1" => video["av1"] == true,
        _ => false,
    }
}

/// The release reader has no AVI demuxer. Its raw H.264 probe can find a
/// picture inside the file but not its audio stream or presentation clock.
pub(super) fn needs_delivery_change(open: &Value, file: &Value) -> bool {
    let container = text(&file["container"]);
    container.eq_ignore_ascii_case("avi")
        || container.eq_ignore_ascii_case("webm") && !native_webm(open, file)
}

/// Dolby Vision needs verified configuration beyond transport framing.
fn unframed(file: &Value) -> bool {
    (num(&file["video_tracks"][0]["dv_profile"]).is_some_and(|p| p > 0.0) || file["dynamic_range"] == "dolby_vision")
        && codec(file).eq_ignore_ascii_case("hevc")
        && matches!(text(&file["container"]).to_ascii_lowercase().as_str(), "ts" | "mpegts" | "m2ts" | "mts")
}

fn playable(open: &Value, file: &Value) -> bool {
    !needs_delivery_change(open, file) && picture_supported(open, file)
}

fn picture_supported(open: &Value, file: &Value) -> bool {
    if order::needs_another(open, file) || unframed(file) { return false }
    let track = &file["video_tracks"][0];
    let name = codec(file).to_ascii_lowercase();
    let bounds = &open["video"]["raster"][&name];
    let over = |value: &Value, limit: &Value| num(limit).is_some_and(|cap| cap > 0.0 && num(value) > Some(cap));
    if over(&track["width"],&bounds[0]) || over(&track["height"],&bounds[1])
        || num(&track["height"]).is_none() && over(&pick::resolution(file).into(),&bounds[1]) { return false }
    match name.as_str() {
        "h264" => {}
        "hevc" if open["video"]["hevc"] != false => {}
        "av1" if open["video"]["av1"] == true => {}
        "vp9" if open["video"]["vp9"] == true => {}
        "" if list(&file["audio_tracks"]).is_empty() => {}
        _ => return false,
    }
    !p7::known(file, &Value::Null) || p7::plausible(file) && !p7::failed() && p7::kept()
}

// Retain the selected mix and captions exactly or decline the switch.
fn remap(from: &Value, to: &Value, choices: &Value) -> Option<Value> {
    let mut next = choices.clone();
    if !choices["audioIndex"].is_null() {
        let n = choices["audioIndex"].as_i64()?;
        next["audioIndex"] = pick::exact_sound(from, to, n)?.into();
    }
    if !choices["subtitleIndex"].is_null() && !yes(&choices["subtitleOff"]) {
        let n = choices["subtitleIndex"].as_i64()?;
        if n >= 0 { next["subtitleIndex"] = pick::exact_subtitle(from, to, n)?.into(); }
    }
    next["fileId"] = to["file_id"].clone();
    Some(next)
}

pub(crate) fn version<'a>(open: &Value, watch: &'a Value, choices: &mut Value) -> Option<&'a Value> {
    decision(open, watch, choices).map(|(file, _)| file)
}

pub(super) fn decision<'a>(open: &Value, watch: &'a Value, choices: &mut Value)
    -> Option<(&'a Value, Option<super::Reason>)> {
    let cap = num(&open["cap"]).map_or(2160, |n| n as u32);
    let first = pick::version(watch, choices, cap)?;
    let key = id(&first["file_id"]);
    if open["video"]["detected"] != true || yes(&choices["pinsVersion"])
        || key.is_empty() || open.get("localP81").is_some() || open.get("localAudio").is_some()
        || open["remote"].is_object() || !open["room"].is_null() || yes(&open["convert"])
        || yes(&open["shuffle"]) || choices.get("storedSubtitle").is_some()
        || Parts::of(watch, first).is_some()
        || !choices["audioIndex"].is_null() && !id(&choices["fileId"]).is_empty()
            && id(&choices["fileId"]) != key {
        return Some((first, None))
    }
    let Some(mut cut) = pick::editions(watch).into_iter()
        .find(|cut| cut.files.iter().any(|f| id(&f["file_id"]) == key)) else { return Some((first, None)) };
    let usable = |f: &Value| playable(open,f) && (!choices["audioIndex"].is_null() || pick::main_available(f));
    let keep = usable(first);
    if keep && (range(first) != 1 || open["video"]["hdr"] != true) { return Some((first, None)) }
    // Silo can repackage AVC or HEVC without changing the picture. Prefer
    // an equivalent native copy, but don't trade away 4K just for its
    // container. Direct Play Only explicitly rules out that server route.
    let repack = open["directOnly"] != true && needs_delivery_change(open, first)
        && picture_supported(open, first)
        && matches!(codec(first).to_ascii_lowercase().as_str(), "h264" | "hevc");
    cut.files.retain(|file| {
        let name = id(&file["file_id"]);
        !name.is_empty() && name != key && Parts::of(watch, file).is_none()
            && usable(file) && remap(first, file, choices).is_some()
            && (!repack || pick::resolution(file) >= pick::resolution(first)
                && range(file) >= range(first) && pick::file_rate(file) >= pick::file_rate(first))
    });
    let candidate = if keep { first } else if let Some(best) = cut.auto(cap) { best } else { return Some((first, None)) };
    let best = prefer_hdr(open, &mut cut, candidate, cap);
    if id(&best["file_id"]) == key { return Some((first, None)) }
    *choices = remap(first, best, choices)?;
    let reason = if keep { super::Reason::Fidelity }
        else if repack { super::Reason::NativeCopy }
        else { super::Reason::Incompatible };
    Some((best, Some(reason)))
}

// Only break an SDR choice at the same resolution. Among intact HDR
// formats the ordinary bitrate order still decides.
fn prefer_hdr<'a>(open: &Value, cut: &mut pick::Edition<'a>, candidate: &'a Value, cap: u32) -> &'a Value {
    let height = pick::resolution(candidate);
    let video = &open["video"];
    if height == 0 || height > cap || range(candidate) != 1 || video["hdr"] != true { return candidate }
    cut.files.retain(|f| pick::resolution(f) == height && match range(f) {
        2 => video["hdr10"] == true,
        3 => video["dolbyVision"] == true,
        _ => false,
    });
    cut.auto(cap).unwrap_or(candidate)
}

/// Account for the actual selected edition only. Never report an exact
/// bitrate, a title, an edition label or a server identifier.
pub(super) fn selection_step(open: &Value, watch: &Value, selected: &Value, override_reason: Option<super::Reason>) -> super::Step {
    use super::{Reason, Step};
    let files = list(&watch["versions"]);
    let key = id(&selected["file_id"]);
    let ordinal = files.iter().position(|f| id(&f["file_id"]) == key);
    let known = !key.is_empty() && files.iter().filter(|f| id(&f["file_id"]) == key).count() == 1;
    let copy = ordinal.and_then(|i| u16::try_from(i + 1).ok()).filter(|_| known).unwrap_or(0);
    let copies = u16::try_from(files.len()).unwrap_or(0);
    let why = || {
        let choices = &open["choices"];
        if copy == 0 || copies == 0 { return None }
        if yes(&choices["pinsVersion"]) && id(&choices["fileId"]) == key { return Some(Reason::ViewerPick) }
        let cap = num(&open["cap"]).map_or(2160, |n| n as u32);
        if override_reason.is_some() { return override_reason }
        if !id(&choices["fileId"]).is_empty() { return None }
        let first = selected;
        let cut = pick::editions(watch).into_iter().find(|c| c.files.contains(&first))?;
        if cut.auto(cap)? != selected { return None }
        if cut.files.len() == 1 { return Some(Reason::OnlyCopy) }
        let mut peers = cut.files.iter().filter(|f| **f != first && pick::resolution(f) == pick::resolution(first));
        if let Some(peer) = peers.next() {
            let rate = pick::file_rate(first)?;
            if std::iter::once(peer).chain(peers).all(|f| pick::file_rate(f).is_some_and(|r| r < rate)) {
                return Some(Reason::Bitrate)
            }
            return None;
        }
        (pick::resolution(first) > 0).then_some(Reason::Resolution)
    };
    Step::Choice { copy, copies, reason: why().unwrap_or(Reason::Unknown) }
}

pub(super) fn try_fel(open: &mut Value, file: &Value) {
    let v = &mut open["video"];
    if v["always7"] == true && v["dvUnconfirmed"] == true && v["hevc"] != false
        && v["hdrOff"] != true && v["dolbyVisionOff"] != true
        && p7::known(file, &Value::Null) && p7::plausible(file)
        && text(&file["video_tracks"][0]["dv_enhancement_layer"]).eq_ignore_ascii_case("fel") {
        v["hdr"] = true.into();
        v["dolbyVision"] = true.into();
    }
}

// A failed FEL must not cost detail if another intact copy at this size exists.
pub(super) fn intact_sibling(open: &Value, watch: &Value, file: &Value, sound: Option<i64>) -> Option<Value> {
    let choices = &open["choices"];
    if open["video"]["detected"] != true || yes(&choices["pinsVersion"]) || choices.get("storedSubtitle").is_some()
        || !choices["subtitleIndex"].is_null() || yes(&open["shuffle"]) { return None }
    let key = id(&file["file_id"]);
    let height = pick::resolution(file);
    if height == 0 || height > num(&open["cap"]).unwrap_or(2160.0) as u32 { return None }
    let mut cut = pick::editions(watch).into_iter().find(|c| c.files.iter().any(|f| id(&f["file_id"]) == key))?;
    cut.files.retain(|f| {
        let other = id(&f["file_id"]);
        !other.is_empty() && other != key && pick::resolution(f) == height
            && !p7::known(f, &Value::Null) && playable(open, f) && Parts::of(watch, f).is_none()
            && sound.map_or_else(|| pick::main_available(f), |n| pick::exact_sound(file, f, n).is_some())
    });
    let best = cut.auto(height)?;
    Some(prefer_hdr(open, &mut cut, best, height).clone())
}

fn range(file: &Value) -> u8 {
    if num(&file["video_tracks"][0]["dv_profile"]).is_some_and(|n| n > 0.0) { 3 } else if yes(&file["hdr"]) { 2 } else { 1 }
}

/// What the viewer misses from the best copy of this cut: its resolution, or
/// its range. Settings they turned off, and a copy they picked, are no surprise.
#[cfg(test)]
fn lost(open: &Value, watch: &Value, file: &Value) -> Option<String> {
    lost_on_source(open,watch,file,&Value::Null)
}

pub(super) fn lost_on_source(open: &Value, watch: &Value, file: &Value, source: &Value) -> Option<String> {
    let video = &open["video"];
    if video["detected"] != true || yes(&open["convert"]) { return None }
    let key = id(&file["file_id"]);
    let cap = num(&open["cap"]).map_or(2160, |n| n as u32);
    let best = if yes(&open["choices"]["pinsVersion"]) { file } else {
        pick::editions(watch).into_iter().find(|cut| cut.files.iter().any(|f| id(&f["file_id"]) == key))
            .and_then(|cut| cut.auto(cap)).unwrap_or(file)
    };
    let mut words = Vec::new();
    if video["hdr"] == true && video["hdr10"] == true && video["hdr10Plus"] != true
        && (file["video_tracks"][0]["hdr10_plus"] == true
            || matches!(text(&file["dynamic_range"]), "hdr10_plus" | "hdr10+")
            || matches!(text(&source["dynamic_range"]), "hdr10_plus" | "hdr10+")) {
        // A Dolby Vision stream can carry HDR10+ metadata on its base.
        // Resolve the profile and base from the same fields as the play order.
        let hdr10 = match order::video(&json!({"source":source}), file).dolby_vision {
            Some(dv) => video["dolbyVision"] != true && matches!((dv.profile, dv.bl_compat_id), (7, 1 | 6) | (8, 1)),
            None => !matches!(text(&file["dynamic_range"]), "hlg" | "sdr" | "dolby_vision")
                && !matches!(text(&source["dynamic_range"]), "hlg" | "sdr" | "dolby_vision"),
        };
        if hdr10 {
            words.push("Playing in HDR10 without HDR10+ scene adjustments.".into());
        }
    }
    let (full, now) = (pick::resolution(best), pick::resolution(file));
    if now > 0 && full > now && full <= cap {
        words.push(format!("The {} version can’t play on this TV. You’re watching {}.",
            pick::resolution_label(full), pick::resolution_label(now)));
    }
    // The parser may have recovered since selection. Describe the copies
    // actually compared, independently of the parser's current health.
    let replaced = full <= cap && id(&best["file_id"]) != key
        && video["hdrOff"] != true && video["dolbyVisionOff"] != true;
    let full_layer = |f: &Value| p7::known(f, &Value::Null)
        && text(&f["video_tracks"][0]["dv_enhancement_layer"]).eq_ignore_ascii_case("fel");
    let lost_layer = replaced && full_layer(best) && !full_layer(file);
    if lost_layer {
        words.push("This copy plays without the original Dolby Vision full enhancement layer.".into());
    }
    if replaced && full == now && now > 0
        && (lost_layer || !playable(open,best) || !pick::main_available(best))
        && pick::file_rate(best).zip(pick::file_rate(file)).is_some_and(|(higher,chosen)| higher > chosen) {
        words.push("This copy has the same resolution at a lower bitrate.".into());
    }
    let wanted = range(best).min(if video["hdrOff"] == true { 1 } else if video["dolbyVisionOff"] == true { 2 } else { 3 });
    let shown = range(file).min(if video["hdr"] == true && video["dolbyVision"] == true { 3 } else if video["hdr10"] == true || (video["hlg"] == true &&
        (file["dynamic_range"] == "hlg" || file["video_tracks"][0]["dv_bl_compat_id"] == 4)) { 2 } else { 1 });
    if wanted > shown {
        let name = |range| match range { 3 => "Dolby Vision", 2 => "HDR", _ => "SDR" };
        words.push(format!("This title has {}. You’re watching in {}.", name(wanted), if shown == 2 && file["video_tracks"][0]["dv_bl_compat_id"] == 4 { "HLG" }
            else if shown == 2 { "HDR10" } else { name(shown) }));
    }
    (!words.is_empty()).then(|| words.join("\n"))
}

/// The legacy field and both v3 representations must agree. Never decorate
/// bodies which omit capabilities, and never broaden a conversion request.
pub(super) fn capabilities(open: &Value, file: &Value, body: &mut Value) {
    let video = &open["video"];
    if video["detected"] != true || yes(&open["convert"]) { return }
    if native_webm(open, file) {
        for path in ["/client_capabilities/containers", "/client_playback_context/deliveries/original_http/containers"] {
            if let Some(items) = body.pointer_mut(path).and_then(Value::as_array_mut) {
                if !items.iter().any(|v| v == "webm") { items.push("webm".into()); }
            }
        }
    }
    for path in ["/client_capabilities/codecs_video",
        "/client_playback_context/deliveries/original_http/video_codecs"] {
        if let Some(items) = body.pointer_mut(path).and_then(Value::as_array_mut) {
            if video["hevc"] == false { items.retain(|v| v != "hevc"); }
            for name in ["av1", "vp9"] {
                if video[name] == true && !items.iter().any(|v| v == name) { items.push(name.into()); }
            }
        }
    }
    let hdr10 = video["hdr"] == true && video["hdr10"] == true;
    let hlg = video["hdr"] == true && video["hlg"] == true;
    let dv = video["hdr"] == true && video["dolbyVision"] == true && video["hevc"] != false;
    let mut profiles = Vec::new();
    if dv {
        profiles.push(5);
        if p7::known(file, &Value::Null) && p7::plausible(file) && (!p7::failed() && p7::kept()
            || open["localP81"].as_str().is_some_and(|s| !s.is_empty() && s == id(&file["file_id"]))) {
            profiles.push(7);
        }
        profiles.push(8);
    }
    if let Some(flag) = body.pointer_mut("/client_capabilities/hdr") { *flag = (hdr10 || hlg || dv).into(); }
    for path in ["/client_playback_context/output/display/hdr_types", "/client_playback_context/output/hdr_details"] {
        if let Some(range) = body.pointer_mut(path) {
            *range = json!({"hdr10":hdr10, "hdr10_plus":false, "hlg":hlg, "dolby_vision_profiles":profiles});
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn panel(hdr10: bool, dv: bool) -> Value {
        json!({"video":{"detected":true, "hdr":hdr10 || dv, "hdr10":hdr10, "dolbyVision":dv}})
    }

    #[test]
    fn report_uses_the_winning_branch_and_refuses_ambiguous_ordinals() {
        use super::super::{Reason, Step};
        let mut open = panel(true, true);
        let mut file = json!({"file_id":1, "container":"avi", "codec_video":"h264",
            "resolution":"1080p", "bitrate":8000});
        let mut watch = json!({"versions":[file]});
        file["container"] = "mkv".into();
        file["file_id"] = 2.into();
        watch["versions"].as_array_mut().unwrap().push(file.clone());
        let report = |open: &Value, watch: &Value| {
            let (winner, change) = decision(open, watch, &mut open["choices"].clone()).unwrap();
            selection_step(open, watch, winner, change)
        };
        open["choices"] = json!({});
        assert_eq!(report(&open, &watch), Step::Choice { copy: 2, copies: 2, reason: Reason::NativeCopy });
        open["choices"] = json!({"fileId":2,"pinsVersion":true});
        assert_eq!(report(&open, &watch), Step::Choice { copy: 2, copies: 2, reason: Reason::ViewerPick });
        watch["versions"].as_array_mut().unwrap().push(file);
        assert_eq!(report(&open, &watch), Step::Choice { copy: 0, copies: 3, reason: Reason::Unknown });
    }

    #[test]
    fn a_container_change_never_displaces_an_equal_direct_copy_or_a_viewer_pin() {
        let mut open = panel(true, true);
        let first = json!({"file_id":1, "container":"avi", "codec_video":"h264",
            "resolution":"1080p", "bitrate":8000});
        let mut other = first.clone();
        other["container"] = "mkv".into();
        other["file_id"] = 2.into();
        let mut watch = json!({"versions":[first, other]});
        let pick = |open, watch:&Value, mut choices| version(&open, watch, &mut choices).unwrap()["file_id"].clone();
        assert_eq!(pick(open.clone(), &watch, json!({})), 2);
        assert_eq!(pick(open.clone(), &watch, json!({"fileId":1,"pinsVersion":true})), 1);
        watch["versions"][1]["bitrate"] = 4000.into();
        assert_eq!(pick(open.clone(), &watch, json!({})), 1);
        watch["versions"][1]["resolution"] = "720p".into();
        assert_eq!(pick(open.clone(), &watch, json!({})), 1);
        open["directOnly"] = true.into();
        assert_eq!(pick(open.clone(), &watch, json!({})), 2);
        let notice = lost(&open, &watch, &watch["versions"][1]).unwrap();
        assert!(notice.contains("1080p") && notice.contains("720p"));
        watch["versions"][1]["edition_key"] = "extended".into();
        assert_eq!(pick(open, &watch, json!({})), 1);
    }

    fn film() -> Value {
        json!({"versions":[
            {"file_id":1, "codec_video":"hevc", "resolution":"2160p", "hdr":true, "file_size":999,
                "video_tracks":[{"dv_profile":5}]},
            {"file_id":2, "codec_video":"hevc", "resolution":"2160p", "hdr":true, "file_size":990},
            {"file_id":3, "codec_video":"h264", "resolution":"1080p"},
            {"file_id":4, "codec_video":"hevc", "resolution":"2160p", "hdr":true,
                "video_tracks":[{"dv_profile":7, "dv_bl_compat_id":6, "dv_el_present":true, "dv_enhancement_layer":"FEL"}]},
            {"file_id":5, "codec_video":"hevc", "resolution":"2160p", "edition_key":"extended"}
        ]})
    }

    #[test]
    fn automatic_picture_respects_panel_range_cap_edition_and_manual_selection() {
        let watch = film();
        let selected = |open, mut choices| version(&open, &watch, &mut choices).unwrap()["file_id"].clone();
        let mut dv = panel(true, true);
        assert_eq!(selected(dv.clone(), json!({})), 1, "equal unknown rates keep presentation order");
        let mut higher = watch.clone();
        higher["versions"][3]["bitrate"] = 62000.into();
        assert_eq!(version(&dv, &higher, &mut json!({})).unwrap()["file_id"], 4);
        assert_eq!(selected(panel(true, false), json!({})), 2);
        assert_eq!(selected(panel(false, false), json!({})), 3);
        assert_eq!(selected(panel(false, false), json!({"fileId":1,"pinsVersion":true})), 1);
        assert_eq!(selected(panel(false, false), json!({"editionId":"extended"})), 5);
        assert_eq!(selected(panel(false, false), json!({"storedSubtitle":{"fileId":"1"}})), 1);
        dv["cap"] = 1080.into();
        assert_eq!(selected(dv, json!({})), 3);
        for key in ["room","localAudio","localP81","convert","shuffle","remote"] {
            let mut open = panel(false,false);
            open[key] = if key == "remote" { json!({}) } else { true.into() };
            assert_eq!(selected(open, json!({})), 1, "{key}");
        }
    }

    #[test]
    fn replacing_a_full_layer_copy_is_reported_even_if_the_parser_recovers() {
        let mut watch = film();
        watch["versions"][3]["bitrate"] = 90_000.into();
        watch["versions"][0]["bitrate"] = 50_000.into();
        let mut open = panel(true, true);
        p7::TEST_PARSER.with(|p| p.set(false));
        let picked = version(&open, &watch, &mut json!({})).unwrap();
        p7::TEST_PARSER.with(|p| p.set(true));
        assert_eq!(picked["file_id"], 1);
        let words = lost(&open, &watch, picked).unwrap_or_default();
        assert!(words.contains("full enhancement layer") && words.contains("lower bitrate"), "{words}");
        open["choices"] = json!({"pinsVersion":true,"fileId":1});
        assert_eq!(lost(&open, &watch, picked), None);
        open["choices"] = json!({});
        watch["versions"][3]["video_tracks"][0]["dv_enhancement_layer"] = "MEL".into();
        assert_eq!(lost(&open, &watch, &watch["versions"][3]), None);
    }

    #[test]
    fn automatic_lower_rate_is_named_only_with_evidence_and_no_viewer_pin() {
        let mut watch=film();
        watch["versions"][0]["bitrate"]=90_000.into();
        watch["versions"][1]["bitrate"]=55_000.into();
        let mut open=panel(true,false);
        let mut choices=json!({});
        let copy=version(&open,&watch,&mut choices).unwrap();
        assert_eq!(copy["file_id"],2);
        let notice=lost(&open,&watch,copy).unwrap();
        assert!(notice.contains("lower bitrate") && notice.contains("Dolby Vision"));
        open["choices"]=json!({"pinsVersion":true,"fileId":2});
        assert_eq!(lost(&open,&watch,copy),None);
        open["choices"]=json!({});
        watch["versions"][1]["bitrate"]=Value::Null;
        assert!(!lost(&open,&watch,&watch["versions"][1]).unwrap().contains("bitrate"));
    }

    #[test]
    fn a_lesser_picture_is_named_unless_the_viewer_chose_it() {
        let watch = film();
        let copy = |n: usize| &watch["versions"][n];
        assert_eq!(lost(&panel(true, true), &watch, copy(0)), None);
        assert_eq!(lost(&panel(true, true), &watch, copy(3)), None);
        let hdr10 = Some("This title has Dolby Vision. You’re watching in HDR10.".to_owned());
        assert_eq!(lost(&panel(true, false), &watch, copy(1)), hdr10);
        assert_eq!(lost(&panel(true, false), &watch, copy(3)), hdr10, "the base picture of the same file");
        assert_eq!(lost(&panel(false, false), &watch, copy(2)).unwrap(),
            "The 4K version can’t play on this TV. You’re watching 1080p.\nThis title has Dolby Vision. You’re watching in SDR.");
        let mut open = panel(true, false);
        open["video"]["dolbyVisionOff"] = true.into();
        assert_eq!(lost(&open, &watch, copy(1)), None, "Dolby Vision is off in Settings");
        let mut open = panel(true, true);
        open["cap"] = 1080.into();
        assert_eq!(lost(&open, &watch, copy(2)), None, "the viewer limited the resolution");
        let mut open = panel(true, true);
        open["choices"] = json!({"pinsVersion":true});
        assert_eq!(lost(&open, &watch, copy(2)), None, "the viewer picked this copy");
        open = panel(false, false);
        open["convert"] = true.into();
        assert_eq!(lost(&open, &watch, copy(2)), None, "conversion asks first");
    }

    #[test]
    fn both_modes_choose_the_best_intact_copy_and_honour_a_pin() {
        for always in [false, true] {
            let mut open = panel(true, true);
            open["video"]["always7"] = always.into();
            let chosen = |watch: &Value, mut choices: Value| version(&open, watch, &mut choices).unwrap()["file_id"].clone();
            for layer in ["MEL", "FEL"] {
                let mut watch = film();
                watch["versions"][3]["video_tracks"][0]["dv_enhancement_layer"] = layer.into();
                watch["versions"][0]["bitrate"] = 90000.into();
                watch["versions"][3]["bitrate"] = 70000.into();
                assert_eq!(chosen(&watch, json!({})), 1);
                watch["versions"][3]["bitrate"] = 95000.into();
                assert_eq!(chosen(&watch, json!({})), 4);
                assert_eq!(chosen(&watch, json!({"pinsVersion":true,"fileId":1})), 1);
                p7::TEST_FAILED.with(|p| p.set(true));
                assert_eq!(chosen(&watch, json!({})), if layer == "FEL" { 1 } else { 4 });
                assert_eq!(chosen(&watch, json!({"pinsVersion":true,"fileId":4})), 4);
                p7::TEST_FAILED.with(|p| p.set(false));
            }
        }
    }

    #[test]
    fn intact_hdr_beats_sdr_at_equal_resolution_but_bitrate_still_ranks_hdr_against_dv() {
        for hdr in [false, true] {
            let mut watch = film();
            watch["versions"][0]["bitrate"] = 70000.into();
            watch["versions"][1]["bitrate"] = 90000.into();
            watch["versions"][1]["hdr"] = hdr.into();
            let chosen = |open, mut choices| version(&open, &watch, &mut choices).unwrap()["file_id"].clone();
            assert_eq!(chosen(panel(true,true), json!({})), if hdr { 2 } else { 1 });
            assert_eq!(chosen(panel(true,true), json!({"pinsVersion":true,"fileId":2})), 2);
            if !hdr {
                assert_eq!(chosen(panel(false,false), json!({})), 2);
                assert_eq!(chosen(panel(true,false), json!({})), 2, "DV base is not intact HDR");
                watch["versions"][0]["video_tracks"] = json!([]);
                assert_eq!(version(&panel(true,false), &watch, &mut json!({})).unwrap()["file_id"], 1);
            }
        }
    }

    #[test]
    fn only_a_chosen_fel_can_override_an_unconfirmed_display() {
        for (always, unknown, layer, result) in [(true,true,"FEL",true), (false,true,"FEL",false),
            (true,false,"FEL",false), (true,true,"MEL",false)] {
            let mut open = panel(true,false);
            open["video"]["dvUnconfirmed"] = unknown.into();
            open["video"]["always7"] = always.into();
            let mut file = film()["versions"][3].clone();
            file["video_tracks"][0]["dv_enhancement_layer"] = layer.into();
            try_fel(&mut open, &file);
            assert_eq!(open["video"]["dolbyVision"], result);
        }
    }

    #[test]
    fn both_modes_skip_hevc_transport_streams_unless_pinned() {
        let mut watch = film();
        for (n, rate, kind) in [(0, 93991, "mpegts"), (1, 60000, "mkv"), (3, 89410, "mkv")] {
            watch["versions"][n]["bitrate"] = rate.into();
            watch["versions"][n]["container"] = kind.into();
        }
        for always in [false, true] {
            let mut open = panel(true, true);
            open["video"]["always7"] = always.into();
            let chosen = |mut choices: Value| version(&open, &watch, &mut choices).unwrap()["file_id"].clone();
            assert_eq!(chosen(json!({})), 4);
            assert_eq!(chosen(json!({"pinsVersion":true,"fileId":1})), 1);
        }
    }

    #[test]
    fn keep_the_same_mix_or_leave_the_original_for_a_prompt() {
        let mut watch = film();
        let open = panel(false, false);
        watch["versions"][0]["audio_tracks"] = json!([{"index":2, "language":"eng", "codec":"aac", "channels":2}]);
        let mut choices = json!({"audioIndex":2});
        assert_eq!(version(&open,&watch,&mut choices).unwrap()["file_id"], 1);
        assert_eq!(choices,json!({"audioIndex":2}));
        watch["versions"][2]["audio_tracks"] = json!([{"index":6, "language":"eng", "codec":"aac", "channels":2}]);
        assert_eq!(version(&open,&watch,&mut choices).unwrap()["file_id"], 3);
        assert_eq!(choices,json!({"audioIndex":6,"fileId":3}));
    }

    #[test]
    fn contradictory_p7_neither_displaces_a_playable_copy_nor_advertises_profile_7() {
        let open = panel(true,true);
        for (field, value) in [("dv_bl_compat_id",json!(0)),("dv_el_present",json!(false)),("codec",json!("avc"))] {
            let mut watch = film();
            watch["versions"][0]["video_tracks"] = json!([{"dv_profile":8,"dv_bl_compat_id":1}]);
            watch["versions"][3]["video_tracks"][0][field] = value;
            assert_eq!(version(&open,&watch,&mut json!({})).unwrap()["file_id"], 1);
            let mut body = json!({"client_playback_context":{"output":{"hdr_details":{}}}});
            capabilities(&open, &watch["versions"][3], &mut body);
            assert_eq!(body["client_playback_context"]["output"]["hdr_details"]["dolby_vision_profiles"],json!([5,8]));
        }
    }

    #[test]
    fn a_different_or_ambiguous_audio_or_subtitle_track_cannot_follow_a_picture_switch() {
        let original = json!({"file_id":1,
            "audio_tracks":[{"index":1,"codec":"dts","profile":"ma","channels":8,"language":"eng","title":"Full"}],
            "subtitle_tracks":[{"codec":"srt","language":"en","hearing_impaired":true,"label":"SDH"}]});
        let choices = json!({"audioIndex":1,"subtitleIndex":0});
        let mut target = original.clone();
        target["file_id"] = 2.into();
        assert!(remap(&original,&target,&choices).is_some());
        for (section,field,value) in [("audio_tracks","profile",json!("core")),("audio_tracks","title",json!("mono")),
            ("audio_tracks","channels",json!(6)),("subtitle_tracks","hearing_impaired",json!(false)),
            ("subtitle_tracks","label",json!("Lyrics"))] {
            let mut changed = target.clone();
            changed[section][0][field] = value;
            assert!(remap(&original,&changed,&choices).is_none());
            let mut tied = target.clone();
            let mut other = target[section][0].clone();
            other["index"] = 3.into();
            tied[section].as_array_mut().unwrap().push(other);
            assert!(remap(&original,&tied,&choices).is_none());
            assert!(remap(&tied,&original,&choices).is_none());
        }
    }

    #[test]
    fn a_profile_or_guest_cannot_override_missing_hardware() {
        let mut sdr = panel(false,false);
        sdr["temporary"] = true.into();
        let hdr = panel(true,false);
        for (profile,base,allowed_hdr,allowed_sdr) in [
            (5,0,false,false), (7,6,true,false), (8,1,true,false), (8,2,true,true),
            (8,4,false,false), (8,0,false,false), (10,1,false,false),
        ] {
            let file = json!({"video_tracks":[{"dv_profile":profile,"dv_bl_compat_id":base}]});
            let source = json!({"dynamic_range":"dolby_vision","dolby_vision_profile":profile});
            for (open,allowed) in [(&hdr,allowed_hdr),(&sdr,allowed_sdr)] {
                assert_eq!(!order::needs_another(open,&file),allowed);
                assert_eq!(!order::needs_another_source(open,&file,&source),allowed);
            }
        }
        assert!(order::needs_another_source(&hdr, &Value::Null, &json!({"dynamic_range":"hlg"})));
        assert!(order::needs_another_source(&sdr, &Value::Null, &json!({"dynamic_range":"hdr10"})));
    }

    #[test]
    fn legacy_and_modern_capabilities_agree_and_never_grant_a_conversion() {
        let mut request = json!({"client_capabilities":{"hdr":true},"client_playback_context":{
            "output":{"display":{"hdr_types":{}},"hdr_details":{}}}});
        let watch = film();
        let file = &watch["versions"][3];
        for (hdr,dv,kept,profiles) in [
            (true,true,true,json!([5,7,8])), (true,true,false,json!([5,8])),
            (true,false,true,json!([])), (false,false,true,json!([])),
        ] {
            p7::TEST_PARSER.with(|p| p.set(kept));
            let open = panel(hdr,dv);
            capabilities(&open, file, &mut request);
            p7::TEST_PARSER.with(|p| p.set(true));
            assert_eq!(request["client_capabilities"]["hdr"], hdr || dv);
            let output = &request["client_playback_context"]["output"];
            assert_eq!(output["display"]["hdr_types"],output["hdr_details"]);
            assert_eq!(output["hdr_details"]["dolby_vision_profiles"],profiles);
            assert_eq!(output["hdr_details"]["hdr10"],hdr);
            assert_eq!(output["hdr_details"]["hlg"],false);
        }
        let mut bare = json!({});
        capabilities(&panel(true,true),file,&mut bare);
        assert_eq!(bare,json!({}));
        let mut converted = panel(true,true);
        converted["convert"] = true.into();
        let old = request.clone();
        capabilities(&converted,file,&mut request);
        assert_eq!(request,old);
    }
}

#[test]
fn hlg_and_hdr10_plus_have_separate_capability_and_notice_rules() {
    let mut open=json!({"video":{"detected":true,"hdr":true,"hevc":true,"hlg":true,"hdr10":true}});
    let mut file=json!({"file_id":1,"codec_video":"hevc","dynamic_range":"hlg","hdr":true});
    assert!(playable(&open,&file));
    assert_eq!(lost(&open,&Value::Null,&file),None);
    open["video"]["hlg"]=false.into();
    assert!(!playable(&open,&file));
    file["dynamic_range"]="hdr10".into();
    assert_eq!(lost(&open,&Value::Null,&file),None);
    file["dynamic_range"]="hdr10_plus".into();
    assert_eq!(lost(&open,&Value::Null,&file).as_deref(),Some("Playing in HDR10 without HDR10+ scene adjustments."));
    file["dynamic_range"]="hdr10".into();
    assert_eq!(lost_on_source(&open,&Value::Null,&file,&json!({"dynamic_range":"hdr10_plus"})).as_deref(),
        Some("Playing in HDR10 without HDR10+ scene adjustments."));
    file["dynamic_range"]="hdr10_plus".into();
    open["video"]["hdr10Plus"]=true.into();
    assert_eq!(lost(&open,&Value::Null,&file),None);
}

#[cfg(test)]
mod hdr10_plus_output {
    use super::*;

    const NOTICE: &str = "Playing in HDR10 without HDR10+ scene adjustments.";

    fn output(dv: bool) -> Value {
        json!({"video":{"detected":true, "hdr":true, "hdr10":true, "hlg":true, "dolbyVision":dv}})
    }

    #[test]
    fn p7_fel_with_hdr10_plus_keeps_both_layers_without_an_hdr10_notice() {
        let file = json!({"file_id":1, "hdr":true, "codec_video":"hevc",
            "video_tracks":[{"dv_profile":7, "dv_bl_compat_id":6, "dv_enhancement_layer":"fel", "hdr10_plus":true}]});
        assert_eq!(lost_on_source(&output(true), &Value::Null, &file, &json!({"dynamic_range":"dolby_vision"})), None);
    }

    #[test]
    fn only_a_displayed_hdr10_base_reports_lost_scene_adjustments() {
        for (profile, base, hdr10_base) in [(5,0,false), (7,1,true), (7,6,true), (8,1,true), (8,2,false), (8,4,false)] {
            for source_only in [false, true] {
                let mut file = json!({"file_id":1, "hdr":true, "video_tracks":[{}]});
                let mut source = json!({"dynamic_range":"hdr10_plus"});
                if source_only {
                    source["dolby_vision_profile"] = profile.into();
                    source["dv_bl_compat_id"] = base.into();
                } else {
                    file["video_tracks"][0] = json!({"dv_profile":profile, "dv_bl_compat_id":base});
                }
                for dv in [true, false] {
                    let open = output(dv);
                    let message = lost_on_source(&open, &Value::Null, &file, &source).unwrap_or_default();
                    assert_eq!(message.contains(NOTICE), !dv && hdr10_base, "{profile}.{base} dv={dv} source_only={source_only}: {message}");
                    if !dv && hdr10_base && !source_only {
                        assert!(message.contains("This title has Dolby Vision. You’re watching in HDR10."));
                    }
                }
            }
        }
    }

    #[test]
    fn hdr10_plus_on_a_dv_capable_tv_depends_on_the_selected_picture() {
        let mut open = output(true);
        let mut file = json!({"file_id":1, "hdr":true, "dynamic_range":"hdr10+"});
        assert_eq!(lost(&open, &Value::Null, &file).as_deref(), Some(NOTICE));
        file["dynamic_range"] = "hdr10".into();
        assert_eq!(lost(&open, &Value::Null, &file), None);
        file["video_tracks"] = json!([{"hdr10_plus":true}]);
        assert_eq!(lost(&open, &Value::Null, &file).as_deref(), Some(NOTICE));
        for other in ["hlg", "sdr"] {
            file["dynamic_range"] = other.into();
            assert!(!lost(&open, &Value::Null, &file).unwrap_or_default().contains(NOTICE));
        }
        file["dynamic_range"] = "hdr10".into();
        open["video"]["hdr"] = false.into();
        assert!(!lost(&open, &Value::Null, &file).unwrap_or_default().contains(NOTICE));
    }
}

#[test]
fn p8_1_with_hdr10_plus_warns_only_when_dolby_vision_is_turned_off() {
    let file = json!({"file_id":1, "hdr":true, "dynamic_range":"hdr10_plus",
        "video_tracks":[{"dv_profile":8, "dv_bl_compat_id":1, "hdr10_plus":true}]});
    let mut open = json!({"video":{"detected":true, "hdr":true, "hdr10":true, "dolbyVision":true}});
    assert_eq!(lost(&open, &Value::Null, &file), None);
    open["video"]["dolbyVision"] = false.into();
    open["video"]["dolbyVisionOff"] = true.into();
    assert_eq!(lost(&open, &Value::Null, &file).as_deref(), Some("Playing in HDR10 without HDR10+ scene adjustments."));
}
