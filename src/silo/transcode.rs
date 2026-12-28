//! A single, original-first fallback. Never change the selected file or
//! advertise source codecs as formats the segmented reader can consume.
use super::{id, low, num, text};
use serde_json::{json, Value};

pub fn allowed(file: &Value, settings: &Value) -> bool {
    let only = match text(&settings["player.direct_play"]) {
        "only" => true,
        "auto" | "prefer" => false,
        _ => settings["player.direct_play_only"] == true,
    };
    !only && !id(&file["file_id"]).is_empty()
}

pub fn request(body: &mut Value, cap: u32) {
    if body.get("file_id").is_some() { body["allow_alternate_versions"] = false.into(); }
    let quality = match cap { 0..=480 => "480p", 481..=720 => "720p", _ => "1080p" };
    body["quality_preference"] = quality.into();
    let caps = &mut body["client_capabilities"];
    caps["codecs_video"] = json!(["h264"]);
    caps["codecs_audio"] = json!(["aac"]);
    caps["max_resolution"] = quality.into();
    caps["hdr"] = false.into();
    let ctx = &mut body["client_playback_context"];
    ctx["output"]["display"]["hdr_evidence"] = "exact".into();
    ctx["output"]["display"]["hdr_types"] = json!({});
    ctx["output"]["hdr_details"] = json!({});
    let ways = &mut ctx["deliveries"];
    ways["original_http"] = ways["progressive"].clone();
    ways["original_http"]["failure_reason"] = "direct_play_failed".into();
    ways["hls"] = json!({
        "enabled":true, "supported_on_device":true, "containers":["hls","mpegts"],
        "video_codecs":["h264"], "audio_decode_codecs":["aac"], "max_channels":2,
        "audio_passthrough_codecs":[], "features":["hls_copy_mpegts_v1"],
        "validated_claims":[], "transformations":[], "auth_header_refresh":false,
        "subtitles":{"sidecar_text":true}
    });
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

pub fn accepts(plan: &Value, file: &Value, cap: u32) -> bool {
    let (width, height) = match cap { 0..=480 => (854,480), 481..=720 => (1280,720), _ => (1920,1080) };
    let fits = |v: &Value, max: u64| v.is_null() || v.as_u64().is_some_and(|n| n > 0 && n <= max);
    let recipe = &plan["effective_recipe"];
    let stream = &plan["stream"];

    let url = text(&stream["url"]);
    hls(plan) && id(&plan["effective_media_file_id"]) == id(&file["file_id"])
        && fits(&recipe["width"], width)
        && fits(&recipe["height"], height)
        && fits(&recipe["audio_channels"], 2)
        && num(&recipe["dolby_vision_profile"]) != Some(7.0)
        && low(&recipe["video_codec"]) == "h264" && low(&recipe["audio_codec"]) == "aac"
        && (recipe["segment_container"] == "mpegts" || (plan["delivery"] == "server_transcode_hls" && recipe["segment_container"].is_null()))
        && matches!(text(&recipe["dynamic_range"]), "" | "sdr")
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
