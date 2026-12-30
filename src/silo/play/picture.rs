//! Resolve the picture before asking for a stream. The file, track map,
//! receiver choice and range declaration must all describe that same copy.
use super::{id, json, list, num, order, p7, pick, text, yes, Parts, Value};

pub(super) fn codec(file: &Value) -> &str {
    let stream = text(&file["video_tracks"][0]["codec"]);
    if stream.is_empty() { text(&file["codec_video"]) } else { stream }
}

fn playable(open: &Value, file: &Value) -> bool {
    if order::needs_another(open, file) { return false }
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
    num(&track["dv_profile"]) != Some(7.0) || p7::plausible(file) && p7::kept() && !p7::failed()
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
        return Some(first)
    }
    let Some(mut cut) = pick::editions(watch).into_iter()
        .find(|cut| cut.files.iter().any(|f| id(&f["file_id"]) == key)) else { return Some(first) };
    let usable = |f: &Value| playable(open,f) && (!choices["audioIndex"].is_null() || pick::main_available(f));
    if usable(first) { return Some(first) }
    cut.files.retain(|file| {
        let name = id(&file["file_id"]);
        !name.is_empty() && name != key && Parts::of(watch, file).is_none()
            && usable(file) && remap(first, file, choices).is_some()
    });
    let Some(best) = cut.auto(cap) else {
        // Leave the original for the existing conversion or P7 prompt.
        return Some(first)
    };
    *choices = remap(first, best, choices)?;
    Some(best)
}

/// The legacy field and both v3 representations must agree. Never decorate
/// bodies which omit capabilities, and never broaden a conversion request.
pub(super) fn capabilities(open: &Value, file: &Value, body: &mut Value) {
    let video = &open["video"];
    if video["detected"] != true || yes(&open["convert"]) { return }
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
    let dv = video["hdr"] == true && video["dolbyVision"] == true && video["hevc"] != false;
    let mut profiles = Vec::new();
    if dv {
        profiles.push(5);
        if p7::known(file, &Value::Null) && p7::plausible(file) && (p7::kept() && !p7::failed()
            || open["localP81"].as_str().is_some_and(|s| !s.is_empty() && s == id(&file["file_id"]))) {
            profiles.push(7);
        }
        profiles.push(8);
    }
    if let Some(flag) = body.pointer_mut("/client_capabilities/hdr") { *flag = (hdr10 || dv).into(); }
    for path in ["/client_playback_context/output/display/hdr_types", "/client_playback_context/output/hdr_details"] {
        if let Some(range) = body.pointer_mut(path) {
            *range = json!({"hdr10":hdr10, "hdr10_plus":false, "hlg":false, "dolby_vision_profiles":profiles});
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn panel(hdr10: bool, dv: bool) -> Value {
        json!({"video":{"detected":true, "hdr":hdr10 || dv, "hdr10":hdr10, "dolbyVision":dv}})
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
