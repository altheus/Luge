//! Read-only declarations for Settings. Never used to authorize playback.
//! Only known format IDs and bounded channel counts cross the worker boundary.
use super::{Link, Output};
use crate::tv::device::Hardware;
use serde_json::Value;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Codec { Pcm, Aac, Flac, Alac, Opus, Dd, Ddp, Mat, TrueHd, Dts, DtsHd, DtsX, Atmos }

impl Codec {
    pub const ALL: [Self; 13] = [
        Self::Pcm, Self::Aac, Self::Flac, Self::Alac, Self::Opus, Self::Dd, Self::Ddp,
        Self::Mat, Self::TrueHd, Self::Dts, Self::DtsHd, Self::DtsX, Self::Atmos,
    ];

    fn parse(name: &str) -> Option<Self> {
        if name.len() > 40 || !name.is_ascii() { return None }
        Some(match name.trim().to_ascii_lowercase().as_str() {
            "pcm" | "lpcm" => Self::Pcm,
            "aac" | "he-aac" => Self::Aac,
            "flac" => Self::Flac,
            "alac" => Self::Alac,
            "opus" => Self::Opus,
            "ac3" | "ac-3" | "dd" | "dolby digital" => Self::Dd,
            "eac3" | "e-ac-3" | "e-ac3" | "dd+" | "ddp" | "dolby digital plus" => Self::Ddp,
            "mat" | "mat2pcm" | "mlp" => Self::Mat,
            "truehd" | "dolby truehd" => Self::TrueHd,
            "dts" => Self::Dts,
            "dts-hd" | "dtsh" | "dtshd" | "dts-hd ma" | "dtshdma" | "dts_hd_ma" => Self::DtsHd,
            "dtsx" | "dts:x" | "dtsx_p1" | "dts_x_p1" | "dts:x_p1" | "dtsxp1" => Self::DtsX,
            "atmos" | "dolby atmos" => Self::Atmos,
            _ => return None,
        })
    }
}

/// None means no positive declaration. Some(0) means declared without a usable width.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Formats([Option<u8>; Codec::ALL.len()]);

impl Formats {
    pub fn get(self, id: Codec) -> Option<u8> { self.0[id as usize] }

    fn record(&mut self, id: Codec, channels: u8) {
        let slot = &mut self.0[id as usize];
        *slot = Some(slot.unwrap_or(0).max(channels));
    }

    pub(crate) fn table<'a>(rows: impl Iterator<Item = (&'a str,u32)>) -> Self {
        let mut result = Self::default();
        for (name,width) in rows {
            let Some(id) = Codec::parse(name) else { continue };
            let n = if (1..=32).contains(&width) { width as u8 } else { 0 };
            // Match the player's conservative merge of duplicate decoder limits.
            let old = result.get(id).unwrap_or(0);
            result.0[id as usize] = Some(if old == 0 || n == 0 { old.max(n) } else { old.min(n) });
        }
        result
    }

    fn receiver(arc: &Value) -> Self {
        let mut result = Self::default();
        let detailed = arc["advancedEarcCapability"].as_array();
        let rows = match detailed {
            Some(rows) if !rows.is_empty() => rows,
            _ => match arc["earcCapability"].as_array() {
                Some(rows) => rows,
                None => return result,
            }
        };
        if rows.len() > 128 { return result }
        for row in rows {
            let (name,width) = if detailed.is_some_and(|r| !r.is_empty()) {
                let width = row["maxChannelNumber"].as_u64().filter(|n| (1..=32).contains(n));
                (row["audioCodingType"].as_str(),width.unwrap_or(0) as u8)
            } else { (row.as_str(),0) };
            if let Some(id) = name.and_then(Codec::parse) { result.record(id,width); }
        }
        result
    }

    fn intersect(&mut self, other: Self) {
        for (a,b) in self.0.iter_mut().zip(other.0) {
            *a = match (*a,b) {
                (Some(n),Some(m)) => Some(if n == m { n } else { 0 }),
                _ => None,
            };
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub link: Link,
    pub receiver: Formats,
    pub inputs: Formats,
}

const SOUND: &str = "luna://com.webos.settingsservice/getSystemSettings";
const ARC: &str = "luna://com.webos.service.arccontroller/getARCState";
const CONFIG: &str = "luna://com.webos.service.config/getConfigs";
const HDMI: &str = "luna://com.webos.service.arccontroller/getARCEDIDInfo";

/// Decode the audio descriptors of one HDMI input. Some firmware includes
/// the CTA audio data block header. Reject a malformed block as a whole.
fn descriptors(raw: &str) -> Option<Formats> {
    if raw.len() > 768 { return None }
    let mut bytes = Vec::<u8>::new();
    let mut high: Option<u8> = None;
    for c in raw.chars() {
        if c.is_ascii_whitespace() || c == ':' || c == ',' { continue }
        let nibble = c.to_digit(16)? as u8;
        if let Some(first) = high.take() { bytes.push(first << 4 | nibble) }
        else { high = Some(nibble); }
    }
    if high.is_some() || bytes.is_empty() { return None }
    let payload = if bytes.len() % 3 == 1 && bytes[0] >> 5 == 1
        && usize::from(bytes[0] & 31) + 1 == bytes.len() { &bytes[1..] } else { &bytes[..] };
    if payload.is_empty() || payload.len() % 3 != 0 { return None }
    let mut out = Formats::default();
    for row in payload.chunks_exact(3) {
        if row[0] & 128 != 0 || row[1] & 127 == 0 { return None }
        let format = match row[0] >> 3 {
            0 => return None,
            1 => Codec::Pcm,
            2 => Codec::Dd,
            6 => Codec::Aac,
            7 => Codec::Dts,
            10 => Codec::Ddp,
            11 => {
                if row[2] & 2 != 0 { out.record(Codec::DtsX,0) }
                Codec::DtsHd
            }
            12 => Codec::Mat,
            _ => continue,
        };
        out.record(format,(row[0] & 7) + 1);
    }
    Some(out)
}

fn inputs(edid: &Value) -> Option<Formats> {
    if edid["returnValue"] != true { return None }
    let ports = edid["edidInfo"].as_array()?;
    if ports.len() > 32 { return None }
    let mut shared: Option<Formats> = None;
    let mut seen = 0u8;
    for port in ports {
        if port["inputType"].as_str()? != "hdmi" { continue }
        let n = port["port"].as_u64().filter(|n| (1..=4).contains(n))?;
        if seen & (1 << n) != 0 { return None }
        seen |= 1 << n;
        let current = descriptors(port["SADs"].as_str()?)?;
        if let Some(previous) = &mut shared { previous.intersect(current); }
        else { shared = Some(current); }
    }
    shared
}

pub fn collect(tv: &Hardware, mut get: impl FnMut(&str,&str) -> Value) -> Report {
    let settings = get(SOUND,r#"{"category":"sound","keys":["soundOutput","soundOutputDigital"]}"#);
    let arc = if Link::for_tv(&settings,&Value::Null,tv).output == Output::Arc {
        get(ARC,"{}")
    } else { Value::Null };
    let link = Link::chosen(&settings,&arc,tv);
    let receiver = if link.output == Output::Earc { Formats::receiver(&arc) } else { Formats::default() };
    let config = get(CONFIG,r#"{"configNames":["tv.model.hdmiSwitchType"]}"#);
    // HAWK2 requires another source. Never replace missing port data with
    // policy settings, or treat EDID policy as a negotiated eARC link.
    let supported = config["returnValue"] == true
        && config["configs"]["tv.model.hdmiSwitchType"].as_str()
            .is_some_and(|s| !s.trim().is_empty() && !s.trim().eq_ignore_ascii_case("HAWK2"));
    let inputs = if supported { inputs(&get(HDMI,"{}")).unwrap_or_default() }
        else { Formats::default() };
    Report { link, receiver, inputs }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Codec::*;
    use serde_json::json;

    fn sample(arc: Value, ports: Value, switch: &str, blocked: bool) -> Report {
        let tv=super::super::super::device::Hardware { lm21u:blocked, ..Default::default() };
        collect(&tv, |uri,body| {
            assert!(uri.contains("/get"));
            match uri {
                SOUND => {
                    assert_eq!(serde_json::from_str::<Value>(body).unwrap()["keys"],json!(["soundOutput","soundOutputDigital"]));
                    json!({"returnValue":true,"settings":{"soundOutput":"external_arc","soundOutputDigital":"passThrough"}})
                }
                ARC => arc.clone(),
                CONFIG => json!({"returnValue":true,"configs":{"tv.model.hdmiSwitchType":switch}}),
                HDMI => {
                    assert_ne!(switch,"HAWK2");
                    assert!(!switch.is_empty());
                    json!({"returnValue":true,"eARC":true,"edidInfo":ports})
                }
                _ => panic!("unexpected source"),
            }
        })
    }

    #[test]
    fn c1_arc_preflight_requests_state_and_never_grants_hbr_on_error() {
        let mut asked = false;
        let report = collect(&Hardware::default(), |uri, _| match uri {
            SOUND => json!({"returnValue":true,"settings":{
                "soundOutput":"external_arc","soundOutputDigital":"passThrough"}}),
            ARC => { asked = true; Value::Null }
            _ => Value::Null,
        });
        assert!(asked && report.link.dolby_surround());
        assert!(!report.link.ready() && !report.link.supports("truehd", 6));
    }

    #[test]
    fn advertisements_do_not_grant_an_audio_route_or_imply_objects() {
        let reply=json!({"returnValue":true,"arcActivation":"eARC","advancedEarcCapability":[
            {"audioCodingType":"LPCM","maxChannelNumber":2},
            {"audioCodingType":"DD","maxChannelNumber":6},{"audioCodingType":"DD+","maxChannelNumber":8},
            {"audioCodingType":"MAT2PCM","maxChannelNumber":8},{"audioCodingType":"DTS-HD MA","maxChannelNumber":6},
            {"audioCodingType":"DTS-HD","maxChannelNumber":8},
            {"audioCodingType":"TrueHD","maxChannelNumber":"8"},
            {"audioCodingType":"My receiver name","maxChannelNumber":4}
        ]});
        let s=sample(reply.clone(),Value::Null,"HAWK2",true);
        assert_eq!(s.receiver.get(Pcm),Some(2));
        assert_eq!(s.receiver.get(Dd),Some(6));
        assert_eq!(s.receiver.get(Ddp),Some(8));
        assert_eq!(s.receiver.get(Mat),Some(8));
        assert_eq!(s.receiver.get(TrueHd),Some(0));
        assert_eq!(s.receiver.get(DtsHd),Some(8));
        assert_eq!(s.receiver.get(DtsX),None);
        assert_eq!(s.receiver.get(Atmos),None);
        assert_eq!(s.link.dts_hd,0);
        assert_eq!(s.link.true_hd,0);
        assert!(!s.link.ready());
        let normal=sample(reply,Value::Null,"",false);
        assert_eq!(normal.link.dts_hd,8);
        assert_eq!(normal.link.true_hd,0);
    }

    #[test]
    fn negotiated_link_controls_the_receiver_even_if_hdmi_policy_says_earc() {
        let mut reply=json!({"returnValue":true,"arcActivation":"ARC",
            "earcCapability":["DD+", "DTSX_P1","TRUEHD", "Dolby Atmos","DTS-HD"]});
        assert_eq!(sample(reply.clone(),Value::Null,"TEST",false).receiver,Formats::default());
        reply["arcActivation"]="eARC".into();
        let state=sample(reply.clone(),Value::Null,"TEST",false);
        assert_eq!(state.receiver.get(Mat),None);
        for id in [Ddp,DtsX,TrueHd,Atmos,DtsHd] {
            assert_eq!(state.receiver.get(id),Some(0));
        }
        assert!(!state.link.ready());
        reply["returnValue"]=false.into();
        assert_eq!(sample(reply,Value::Null,"TEST",false).receiver,Formats::default());
    }

    #[test]
    fn hdmi_formats_require_matching_valid_input_declarations() {
        let port=|n,data:&str|json!({"inputType":"hdmi","port":n,"SADs":data});
        let one=port(1,"29 09 07 07 15 07 01 5f 04 02");
        let two=port(2,"09:07:07,5d:04:00");
        let result=|rows:Value|sample(Value::Null,rows,"TEST",false).inputs;
        let family=result(json!([port(1,"67 04 00")]));
        assert_eq!(family.get(Mat),Some(8));
        assert_eq!(family.get(TrueHd),None);
        let shared=result(json!([one,two]));
        assert_eq!(shared.get(Pcm),Some(2));
        assert_eq!(shared.get(DtsHd),Some(0));
        assert_eq!(shared.get(Dd),None);
        assert_eq!(shared.get(DtsX),None);
        let all=result(json!([one,port(2,"5f 04 02")]));
        assert_eq!(all.get(DtsHd),Some(8));
        assert_eq!(all.get(DtsX),Some(0));
        for other in [port(1,"09 07 07"),port(2,"000"),port(2,"09g0707"),
            port(2,"09 07 07 00 07 07"),json!(null),port(0,"09 07 07")] {
            assert_eq!(result(json!([one,other])),Formats::default());
        }
        assert_eq!(sample(Value::Null,json!([one]),"HAWK2",false).inputs,Formats::default());
        assert_eq!(sample(Value::Null,json!([one]),"",false).inputs,Formats::default());
    }

    #[test]
    fn absent_inactive_or_refused_links_leave_no_stale_facts() {
        for active in [json!(false),json!("tv_speaker"),json!(null),json!("bt_soundbar")] {
            let state=collect(&Default::default(),|uri,_| match uri {
                SOUND=>json!({"returnValue":true,"settings":{"soundOutput":active}}),
                CONFIG=>json!({"returnValue":false,"configs":{"tv.model.hdmiSwitchType":"TEST"}}),
                _=>panic!("unused service contacted")
            });
            assert_eq!(state.receiver,Formats::default());
            assert_eq!(state.inputs,Formats::default());
        }
        assert_eq!(collect(&Default::default(),|_,_| Value::Null),Report::default());
    }
}
