//! Silo's profile-scoped Remote directory. Bodies never contain credentials,
//! delivery URLs, or LAN phone identifiers. The server chooses all destinations.
use super::super::{Access, Client, Profile, Request, Result, id, list, num, text, valid_id, yes};
use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub(in crate::silo) enum Operation {
    DeviceCall { access: String, profile: Profile, route: Route, body: Value },
}
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub(in crate::silo) enum Route { Capabilities, Sync, Operations, Responses }
impl Client<'_> {
    pub(in crate::silo) fn device_call(&self, op: Operation) -> Result<Value> {
        let Operation::DeviceCall { access, profile, route, body } = op;
        let path = match route {
            Route::Capabilities => "/playback/capabilities",
            Route::Sync => "/playback/remote/sync",
            Route::Operations => "/playback/remote/operations",
            Route::Responses => "/playback/remote/responses",
        };
        let request = if route == Route::Capabilities { Request::Get } else { Request::Post(body) };
        self.json(path, path, request, Access::Viewer(&access, &profile))
    }
}

/// A server may offer any subset during an upgrade.
#[derive(Clone, Copy, Default)]
pub(super) struct Support {
    pub samples: bool, pub launch: bool, pub moves: bool, pub groups: bool,
}
impl Support {
    pub fn read(data: &Value) -> Option<Self> {
        let offers = |name: &str| list(&data["features"]).iter().any(|f| f == name);
        if !offers("remote_devices_v1") || data["allowed"] == false { return None }
        Some(Self { samples: offers("remote_sample_time_v1"), launch: offers("playback_launch_v1"),
            moves: offers("playback_move_v1"), groups: offers("playback_group_v1") })
    }
    pub fn allows(&self, operation: &str) -> bool {
        match operation {
            "launch" => self.launch,
            "move" => self.moves,
            "add" | "remove" | "only" | "stop_all" | "next" | "save_group" | "delete_group" => self.groups,
            "pause" | "play" | "seek" => true,
            _ => false,
        }
    }
}

pub(in crate::silo) fn uuid(value: &Value) -> bool {
    let Some(s) = value.as_str() else { return false };
    s.len() == 36 && s.bytes().enumerate().all(|(i, b)| {
        if matches!(i, 8 | 13 | 18 | 23) { b == b'-' } else { b.is_ascii_hexdigit() }
    })
}

pub(super) fn file_id(file: &str) -> bool {
    file.parse::<i64>().ok().is_some_and(|n| n > 0 && n.to_string() == file)
}

pub(super) fn track(file: &str, kind: &str, index: i64) -> String {
    format!("file:{file}:{kind}:{index}")
}

/// An instruction in the directory becomes an ordinary local order. Validate
/// the association before asking for a catalog item, including on a restore.
pub(super) fn start(command: &Value) -> Option<Value> {
    let content = command["content_id"].as_str()?;
    let file = command["file_id"].as_str()?;
    let position = command["position"].as_f64()?;
    if !matches!(text(&command["action"]), "start" | "restore") || !uuid(&command["playback_attempt_id"]) ||
        !valid_id(content) || content.len() > 512 || !file_id(file) || !position.is_finite() || position < 0.0 { return None }
    let off = yes(&command["subtitles_off"]);
    let mut choices = json!({"fileId":file, "subtitleOff":off});
    for (field, kind, key) in [("audio_track_id","audio","audioIndex"), ("subtitle_track_id","subtitle","subtitleIndex")] {
        if command[field].is_null() || command[field] == "" { continue }
        let value = command[field].as_str()?;
        let index = value.rsplit(':').next()?.parse::<i32>().ok()?;
        if index < 0 || (kind == "subtitle" && off) || value != track(file, kind, index as i64) { return None }
        choices[key] = index.into();
    }
    Some(json!({"item":content, "position":position, "choices":choices, "remote":{
        "id":command["id"], "attempt":command["playback_attempt_id"], "paused":command["paused"].as_bool()?,
    }}))
}

/// A command is addressed to one live session. Content and file are also
/// checked when supplied. A quality switch or Next can change them first.
pub(super) fn mounted(command: &Value, sample: &Value) -> bool {
    let session = text(&command["session_id"]);
    !session.is_empty() && session == sample["session_id"] &&
        ["content_id","file_id"].into_iter().all(|k| id(&command[k]).is_empty() || id(&command[k]) == id(&sample[k]))
}

pub(super) fn valid_snapshot(snapshot: &Value) -> bool {
    valid_id(text(&snapshot["self_id"])) && snapshot["server_ms"].as_u64().is_some_and(|ms| ms > 0) &&
        snapshot["revision"].is_u64() && ["devices","commands","operations","groups"].into_iter().all(|k| snapshot[k].is_array())
}

pub(super) fn device<'a>(snapshot: &'a Value, who: &str) -> Option<&'a Value> {
    list(&snapshot["devices"]).iter().find(|d| d["id"] == who && !who.is_empty())
}

pub(super) fn paused(sample: &Value) -> bool { sample["paused"] == true }
pub(super) fn group(me: &Value) -> &str { text(&me["group_id"]) }
pub(super) fn ms(sample: &Value) -> Option<u64> {
    num(&sample["position"]).filter(|p| *p >= 0.0).map(|p| (p * 1000.0).round() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_complete_instruction_names_a_file_and_its_tracks() {
        let good = json!({"id":"a","action":"restore","playback_attempt_id":"12345678-9abc-4def-abcd-000000000001",
            "content_id":"episode:1", "file_id":"77", "position":0, "paused":true,
            "audio_track_id":"file:77:audio:0", "subtitle_track_id":"file:77:subtitle:2"});
        let read = start(&good).unwrap();
        assert_eq!(read["choices"], json!({"fileId":"77","audioIndex":0,"subtitleIndex":2,"subtitleOff":false}));
        assert_eq!(read["position"], 0.0);
        assert!(read["remote"]["paused"] == true);
        for (k,v) in [("action",json!("offer")), ("file_id",json!("077")), ("file_id",json!("0")),
            ("position",json!(-1)), ("position",Value::Null), ("content_id",json!("..")),
            ("paused",json!("true")), ("audio_track_id",json!("file:7:audio:0")), ("subtitles_off",json!(true)),
            ("playback_attempt_id",json!("bad")), ("subtitle_track_id",json!("file:77:subtitle:-1"))] {
            let mut bad = good.clone(); bad[k] = v;
            assert!(start(&bad).is_none(), "{k}");
        }
    }
    #[test]
    fn nothing_from_another_file_or_session_controls_this_player() {
        let sample = json!({"session_id":"A","content_id":"x","file_id":"7"});
        assert!(mounted(&sample, &sample));
        for key in ["session_id", "content_id", "file_id"] {
            let mut other = sample.clone();
            other[key] = "other".into();
            assert!(!mounted(&other, &sample));
        }
        assert!(!mounted(&Value::Null, &Value::Null));
    }
}
