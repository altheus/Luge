use super::signal::sample;
use serde_json::{json, Value};

const APP: &str = "io.github.altheus.luge";

fn main_sink() -> Value {
    json!({"returnValue":true,"video":[{"sink":"MAIN","connected":true,
        "connectedSource":"VDEC","appId":APP,"width":3840,"height":2160,
        "frameRate":23.976,"videoInfo":{"hdrType":"HDR10"}}]})
}

fn fixture(uri: &str, body: &str) -> Value {
    let v: Value = serde_json::from_str(body).unwrap();
    if uri == "luna://com.webos.service.videooutput/getStatus" {
        assert_eq!(v,json!({}));
        return main_sink();
    }
    assert_eq!(uri,"luna://com.webos.settingsservice/getSystemSettings");
    assert_eq!(v["category"],"picture");
    assert_eq!(v.get("app_id").is_some(),v["keys"][0]=="truMotionMode");
    if let Some(id) = v.get("app_id") { assert_eq!(id,APP); }
    let table = json!({"pictureMode":"hdrCinema","realCinema":"on",
        "truMotionMode":"user","truMotionJudder":0,"truMotionBlur":10,
        "motionProOLED":"medium","motionPro":"on"});
    let mut reply=json!({"returnValue":true,"settings":{}});
    for k in v["keys"].as_array().unwrap() {
        let key = k.as_str().unwrap();
        assert!(table.get(key).is_some());
        reply["settings"][key]=table[key].clone();
    }
    reply
}

#[test]
fn video_signal_only_reports_the_matching_main_decoder() {
    let s=sample(APP,fixture).unwrap();
    assert_eq!((s.width,s.height,s.rate),(3840,2160,Some(23.976)));
    assert_eq!((s.range,s.mode),(Some("HDR10"),Some("HDR Cinema")));
    assert_eq!((s.cinema,s.motion,s.pro),(Some("On"),Some("User"),Some("Medium")));
    assert_eq!((s.judder,s.blur),(Some(0),Some(10)));
    assert!(sample("other",|_,_|panic!("wrong identity")).is_none());
    for (field,val) in [("connected",json!(false)),("appId",json!("other")),
        ("connectedSource",json!("HDMI")),("sink",json!("SUB")),("width",json!(0)),
        ("height",json!(1000000)),("connected",json!("true"))] {
        let mut bad=main_sink();
        bad["video"][0][field]=val;
        assert!(sample(APP,|_,_|bad.clone()).is_none(),"{field}");
    }
    let mut bad=main_sink();
    let duplicate = bad["video"][0].clone();
    bad["video"].as_array_mut().unwrap().push(duplicate);
    assert!(sample(APP,|_,_|bad.clone()).is_none());
    assert!(sample(APP,|_,_|Value::Null).is_none());
}

#[test]
fn video_signal_denied_unrecognised_and_absent_settings_stay_unknown() {
    let s=sample(APP,|uri,body|{
        let mut v=fixture(uri,body);
        if v["video"].is_array() {
            v["video"][0]["videoInfo"]["hdrType"]=json!("future");
            v["video"][0]["frameRate"]=json!(2500);
        } else {
            v["returnValue"]=json!(false);
        }
        v
    }).unwrap();
    assert_eq!((s.rate,s.range,s.mode,s.cinema,s.motion,s.pro),(None,None,None,None,None,None));
    let s=sample(APP,|uri,body|{
        assert!(!body.contains("truMotionJudder") && !body.contains("truMotionBlur"));
        let mut v=fixture(uri,body);
        if body.contains("truMotionMode") {v["settings"]["truMotionMode"]=json!("off");}
        if body.contains("motionProOLED") {return Value::Null;}
        v
    }).unwrap();
    assert_eq!((s.motion,s.judder,s.blur,s.pro),(Some("Off"),None,None,Some("On")));
    let s=sample(APP,|uri,body|{
        let mut v=fixture(uri,body);
        if body.contains("truMotionJudder") {
            v["settings"]["truMotionJudder"]=json!(11);
            v["settings"]["truMotionBlur"]=json!(-1);
        }
        v
    }).unwrap();
    assert_eq!((s.judder,s.blur),(None,None));
}

#[test]
fn video_signal_discards_mid_read_changes_and_never_relays_arbitrary_strings() {
    for selector in ["video","pictureMode","appId"] {
        let mut seen=false;
        let s=sample(APP,|uri,body|{
            let mut v=fixture(uri,body);
            if selector=="pictureMode" && body.contains("pictureMode") {
                if seen { v["settings"]["pictureMode"]=json!("standard"); }
                seen=true;
            } else if selector!="pictureMode" && v["video"].is_array() {
                if seen {
                    if selector=="appId" {v["video"][0]["appId"]=json!("other");}
                    else {v["video"][0]["videoInfo"]["hdrType"]=json!("DolbyVision");}
                }
                seen=true;
            }
            v
        });
        assert!(s.is_none(),"{selector}");
    }
    let s=sample(APP,|uri,body|{
        let mut v=fixture(uri,body);
        if body.contains("pictureMode") {v["settings"]["pictureMode"]=json!("private name");}
        v
    }).unwrap();
    assert_eq!(s.mode,None);
    assert!(!format!("{s:?}").contains("private"));
}
