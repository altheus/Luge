//! A single, original-first fallback. Never change the selected file or
//! advertise source codecs as formats the segmented reader can consume.
use super::{id, low, text};
use serde_json::{json, Value};

pub fn allowed(file: &Value, settings: &Value) -> bool {
    let only = match text(&settings["player.direct_play"]) {
        "only" => true,
        "auto" | "prefer" => false,
        _ => settings["player.direct_play_only"] == true,
    };
    !only && !id(&file["file_id"]).is_empty()
}

// Use original quality so Silo may copy the streams before considering
// an encode. The capability ceiling still constrains every returned plan.
fn ceiling(cap: u32) -> (&'static str, u64, u64) {
    match cap {
        0..=480 => ("480p",854,480), 481..=720 => ("720p",1280,720),
        721..=2159 => ("1080p",1920,1080), _ => ("2160p",3840,2160),
    }
}

fn formats(open: &Value) -> (Value, Value, u64, Value) {
    let v = &open["video"];
    let hevc = v["detected"] == true && v["hevc"] == true && open["h264Only"] != true;
    let mut audio = vec!["aac"];
    for name in ["ac3","eac3"] {
        if v["hlsAudio"][name] == true { audio.push(name); }
    }
    let channels = if v["hlsAudio"]["surround"] == true { 6 } else { 2 };
    let hdr = hevc && v["hdr"] == true;
    (if hevc { json!(["hevc","h264"]) } else { json!(["h264"]) }, json!(audio), channels,
        json!({"hdr10":hdr && v["hdr10"] == true,"hlg":hdr && v["hlg"] == true,
            "hdr10_plus":false,"dolby_vision_profiles":[]}))
}

pub fn request(body: &mut Value, cap: u32, open: &Value) {
    if body.get("file_id").is_some() { body["allow_alternate_versions"] = false.into(); }
    let (video,audio,channels,range) = formats(open);
    body["quality_preference"] = "original".into();
    let caps = &mut body["client_capabilities"];
    caps["codecs_video"] = video.clone();
    // LG exposes width, height and frame rate per decoder, without a
    // profile/level enumeration. This is Silo's platform_attested tier.
    let mut decoders = Vec::new();
    for codec in super::list(&video) {
        let name = text(codec);
        let row = &open["video"]["raster"][name];
        let fps = &open["video"]["maxFps"][name];
        if let (Some(w),Some(h),Some(hz)) = (row[0].as_u64(),row[1].as_u64(),fps.as_u64()) {
            if w > 0 && h > 0 && hz > 0 {
                decoders.push(json!({"codec":name,"hardware":true,"max_width":w,"max_height":h,"max_frame_rate":hz}));
            }
        }
    }
    if decoders.len() == super::list(&video).len() {
        caps["video_evidence"] = "platform_attested".into();
        caps["codecs_video_hardware"] = video.clone();
        caps["video_decode"] = decoders.into();
    }
    caps["codecs_audio"] = audio.clone();
    caps["max_resolution"] = ceiling(cap).0.into();
    caps["hdr"] = (range["hdr10"] == true || range["hlg"] == true).into();
    let ctx = &mut body["client_playback_context"];
    ctx["output"]["display"]["hdr_evidence"] = "exact".into();
    ctx["output"]["display"]["hdr_types"] = range.clone();
    ctx["output"]["hdr_details"] = range;
    let ways = &mut ctx["deliveries"];
    ways["original_http"] = ways["progressive"].clone();
    ways["original_http"]["failure_reason"] = "direct_play_failed".into();
    ways["hls"] = json!({
        "enabled":true, "supported_on_device":true, "containers":["hls","mpegts"],
        "video_codecs":video, "audio_decode_codecs":audio, "max_channels":channels,
        "audio_passthrough_codecs":[], "features":["hls_copy_mpegts_v1"],
        "validated_claims":[], "transformations":[], "auth_header_refresh":false,
        "subtitles":{"sidecar_text":true}
    });
}

fn picture_range(source: &Value, file: &Value) -> &'static str {
    let track = &file["video_tracks"][0];
    let ranges = [text(&source["dynamic_range"]), text(&file["dynamic_range"])];
    if ranges.contains(&"dolby_vision") || super::num(&source["dolby_vision_profile"]).is_some_and(|p| p > 0.0)
        || super::num(&track["dv_profile"]).is_some_and(|p| p > 0.0) {
        return "Dolby Vision"
    }
    if track["hdr10_plus"] == true || ranges.iter().any(|r| matches!(*r, "hdr10_plus" | "hdr10+")) {
        return "HDR10+"
    }
    for range in ranges {
        match range {
            "hlg" => return "HLG",
            "hdr10" => return "HDR10",
            "sdr" => return "SDR",
            _ => {}
        }
    }
    if file["hdr"] == true { "HDR" } else { "" }
}

fn picture_change(plan: &Value, file: &Value) -> Option<String> {
    let source = &plan["source"];
    let r = &plan["effective_recipe"];
    let before = picture_range(source, file);
    let after = match text(&r["dynamic_range"]) {
        "hdr10" => "HDR10", "hlg" => "HLG", "sdr" => "SDR", _ => "",
    };
    if plan["delivery"] == "server_remux_hls" {
        return match (before, after) {
            ("Dolby Vision", "HDR10" | "HLG" | "SDR") => Some(format!("Playing in {after} without Dolby Vision.")),
            ("HDR10+", "HDR10") => Some("HDR10+ scene adjustments are unavailable in HDR10.".into()),
            ("HLG" | "HDR10+" | "HDR10" | "HDR", "SDR") => Some(format!("Playing in SDR without {before}.")),
            _ => None,
        }
    }
    if plan["delivery"] != "server_transcode_hls" { return None }
    let mut lines = super::pick::resolution(file);
    if lines == 0 { lines = super::pick::resolution(&json!({"video_tracks":[source]})); }
    let size = super::pick::resolution_label(lines);
    let from = [size.as_str(), before].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ");
    let from = if from.is_empty() { "the picture".to_owned() } else { format!("the {from} picture") };
    let codec = low(&r["video_codec"]).to_uppercase();
    let range = if after.is_empty() { "SDR" } else { after };
    let height = r["height"].as_u64().filter(|&n| n > 0).map(|n| format!(" at {n}p")).unwrap_or_default();
    Some(format!("Silo converted {from} to {codec} {range}{height}."))
}

pub fn notice(plan: &Value, file: &Value, sound: Option<i64>) -> Option<String> {
    let r = &plan["effective_recipe"];
    let track = sound.and_then(|n| super::sound(file,n)).unwrap_or(&file["audio_tracks"][0]);
    let mut words = picture_change(plan, file).into_iter().collect::<Vec<_>>();
    let original = low(&track["codec"]);
    let target = low(&r["audio_codec"]);
    let width = r["audio_channels"].as_u64().unwrap_or(2);
    if original != target || track["channels"].as_u64().is_some_and(|n| n > width)
        || super::list(&plan["transformations"]).iter().any(|t| text(&t["name"]).starts_with("audio_to_")) {
        let layout = match width { 6 => "5.1", 1 => "mono", _ => "stereo" };
        let name = if original.is_empty() { "Audio".into() } else { original.to_uppercase() };
        let objects = if track["atmos"] == true || low(&track["profile"]).contains("atmos") { " without Atmos" }
            else if low(&track["profile"]).contains("dts:x") { " without DTS:X" } else { "" };
        words.push(format!("{name} is playing as {} {layout}{objects}.",target.to_uppercase()));
    }
    (!words.is_empty()).then(|| words.join("\n"))
}

pub fn hls(plan: &Value) -> bool {
    matches!(text(&plan["delivery"]), "server_transcode_hls" | "server_remux_hls")
}

pub fn valid_url(url: &str) -> bool {
    let Some((host, path)) = url.strip_prefix("https://").and_then(|s| s.split_once('/')) else { return false };
    !host.is_empty() && !host.contains(['@', '?']) && !url.contains(['#', '\\'])
        && !url.bytes().any(|b| b <= 32 || b == 127)
        && path.split('?').next().is_some_and(|p| p.ends_with(".m3u8"))
        && read_ahead::same_origin(url, url)
}

#[cfg(test)]
fn accepts(plan: &Value, file: &Value, cap: u32) -> bool {
    accepts_for(plan,file,cap,&Value::Null)
}

pub fn accepts_for(plan: &Value, file: &Value, cap: u32, open: &Value) -> bool {
    let (_,width,height) = ceiling(cap);
    let (video,audio,channels,range) = formats(open);
    let fits = |v: &Value, max: u64| v.is_null() || v.as_u64().is_some_and(|n| n > 0 && n <= max);
    let recipe = &plan["effective_recipe"];
    let stream = &plan["stream"];

    let name = text(&recipe["video_codec"]);
    let bounds = &open["video"]["raster"][name];
    let limit = |v:&Value, ceiling:u64| v.as_u64().filter(|n| *n>0).unwrap_or(ceiling).min(ceiling);
    let max_fps = super::num(&open["video"]["maxFps"][name]).unwrap_or_default();
    let fps = super::order::rate(&recipe["frame_rate"]);
    let url = text(&stream["url"]);
    hls(plan) && id(&plan["effective_media_file_id"]) == id(&file["file_id"])
        // Silo transcode.go videoUsesFMP4 always packages encoded HEVC
        // as fMP4. Only a copied HEVC stream can have TS framing.
        && !(plan["delivery"] == "server_transcode_hls" && recipe["video_codec"] == "hevc")
        && fits(&recipe["width"], limit(&bounds[0], width))
        && fits(&recipe["height"], limit(&bounds[1], height))
        && (recipe["frame_rate"].is_null() || fps > 0.0 && (max_fps <= 0.0 || fps <= max_fps))
        && fits(&recipe["audio_channels"], channels)
        && (recipe["audio_channels"].is_null() || matches!(recipe["audio_channels"].as_u64(),Some(1|2|6)))
        && (recipe["dolby_vision_profile"].is_null() || recipe["dolby_vision_profile"] == 0)
        && (file["video_tracks"][0]["dv_profile"] != 5 && plan["source"]["dolby_vision_profile"] != 5
            || plan["delivery"] == "server_transcode_hls" && super::list(&plan["transformations"]).iter()
                .any(|t| t["name"] == "hdr_to_sdr_tonemap" && t["executor"] == "server" && recipe["dynamic_range"] == "sdr"))
        && super::list(&video).contains(&recipe["video_codec"]) && super::list(&audio).contains(&recipe["audio_codec"])
        && (recipe["audio_codec"] == "aac" || plan["delivery"] == "server_remux_hls" && recipe["audio_channels"].is_number())
        && (recipe["segment_container"] == "mpegts" || (plan["delivery"] == "server_transcode_hls" && recipe["segment_container"].is_null()))
        && (recipe["dynamic_range"].is_null() || recipe["dynamic_range"] == "sdr"
            || recipe["video_codec"] == "hevc" && range[text(&recipe["dynamic_range"])] == true)
        && ["stream_origin_seconds", "timeline_offset_seconds"].iter().all(|&key| plan["timeline"][key].is_null() || plan["timeline"][key].as_f64() == Some(0.0))
        && url.split('?').next().is_some_and(|p| p.ends_with(".m3u8"))
        && (stream["headers"].is_null() || stream["headers"].as_object().is_some_and(|h| h.is_empty()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verify_the_returned_stream_before_passing_it_to_the_player() {
        let file = json!({"file_id":7});
        let mut plan = json!({"delivery":"server_transcode_hls","effective_media_file_id":7,
            "stream":{"url":"/master.m3u8?st=fixture"},
            "effective_recipe":{"video_codec":"h264","height":720,"audio_codec":"aac"}});
        for (channels, allowed) in [(1,true),(2,true),(6,false),(0,false)] {
            plan["effective_recipe"]["audio_channels"] = channels.into();
            assert_eq!(accepts(&plan,&file,720), allowed);
        }
        plan["effective_recipe"]["audio_channels"] = 2.into();
        assert!(!accepts(&plan,&file,480));
        plan["effective_recipe"]["height"] = 1080.into();
        assert!(!accepts(&plan,&file,720));
        assert!(accepts(&plan,&file,1080));
        plan["delivery"] = "server_remux_hls".into();
        assert!(!accepts(&plan,&file,1080));
        plan["effective_recipe"]["segment_container"] = "mpegts".into();
        assert!(accepts(&plan,&file,1080));
        plan["timeline"] = json!({"stream_origin_seconds":"malformed"});
        assert!(!accepts(&plan,&file,1080));
        plan["timeline"] = Value::Null;
        for bad in [json!("unexpected"), json!([]), json!({"Authorization":"forbidden"})] {
            plan["stream"]["headers"] = bad;
            assert!(!accepts(&plan,&file,1080));
        }
        assert!(valid_url("https://silo.test/path/master.m3u8?st=fixture"));
        for bad in ["http://silo.test/master.m3u8", "https:///master.m3u8", "https://x@y/master.m3u8"] {
            assert!(!valid_url(bad));
        }
    }
}
