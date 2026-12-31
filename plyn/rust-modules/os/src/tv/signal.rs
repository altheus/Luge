//! Only the current app's MAIN decoder and a fixed set of picture settings.
//! The caller owns the playback generation. No bus payload escapes this module.

use serde_json::{json, Value};

const APP: &str = "io.github.altheus.luge";
const STATUS: &str = "luna://com.webos.service.videooutput/getStatus";
const SETTINGS: &str = "luna://com.webos.settingsservice/getSystemSettings";

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub rate: Option<f64>,
    pub range: Option<&'static str>,
    pub mode: Option<&'static str>,
    pub cinema: Option<&'static str>,
    pub motion: Option<&'static str>,
    pub judder: Option<u8>,
    pub blur: Option<u8>,
    pub pro: Option<&'static str>,
}

/// May block. Never call this on a playback or UI thread.
pub fn read() -> Option<Picture> {
    (super::services().system.signal_info)()
}

fn label(value: &Value, options: &[(&str, &'static str)]) -> Option<&'static str> {
    let v = value.as_str()?;
    options.iter().find(|(key, _)| *key == v).map(|&(_, name)| name)
}

fn main(status: &Value) -> Option<Picture> {
    if status["returnValue"] != true { return None }
    let rows = status["video"].as_array().filter(|v| v.len() <= 16)?;
    let mut decoders = rows.iter().filter(|v| v["sink"] == "MAIN");
    let v = decoders.next()?;
    if decoders.next().is_some() || v["connected"] != true ||
        v["connectedSource"] != "VDEC" || v["appId"] != APP {
        return None;
    }
    let dimension = |k: &str| v[k].as_u64().filter(|x| (1..=16384).contains(x)).map(|x| x as u32);
    Some(Picture {
        width: dimension("width")?,
        height: dimension("height")?,
        rate: v["frameRate"].as_f64().filter(|x| (0.01..=240.0).contains(x)),
        range: label(&v["videoInfo"]["hdrType"], &[
            ("DolbyVision", "Dolby Vision"), ("HDR10", "HDR10"), ("HDR10Plus", "HDR10+"),
            ("HLG", "HLG"), ("SDR", "SDR"),
        ]),
        ..Picture::default()
    })
}

fn picture_mode(v: &Value) -> Option<&'static str> {
    label(&v["pictureMode"], &[
        ("standard", "Standard"), ("vivid", "Vivid"), ("cinema", "Cinema"),
        ("cinemaHome", "Cinema Home"), ("eco", "Eco"), ("game", "Game"),
        ("sports", "Sports"), ("expert1", "Expert 1"), ("expert2", "Expert 2"),
        ("filmMaker", "Filmmaker"), ("filmmaker", "Filmmaker"),
        ("hdrCinema", "HDR Cinema"), ("hdrCinemaHome", "HDR Cinema Home"),
        ("hdrStandard", "HDR Standard"), ("hdrGame", "HDR Game"),
        ("hdrVivid", "HDR Vivid"), ("hdrFilmMaker", "HDR Filmmaker"),
        ("dolbyHdrCinema", "Dolby Cinema"), ("dolbyHdrCinemaHome", "Dolby Cinema Home"),
        ("dolbyHdrStandard", "Dolby Standard"), ("dolbyHdrGame", "Dolby Game"),
        ("dolbyHdrVivid", "Dolby Vivid"),
    ])
}

/// Reject snapshots spanning an app, picture mode or video change. Return no
/// motion settings when the TV cannot identify the current picture mode.
pub fn sample(app: &str, mut call: impl FnMut(&str, &str) -> Value) -> Option<Picture> {
    if app != APP { return None }
    let before = main(&call(STATUS, "{}"))?;
    let mut result = before;
    let mut settings = |keys: &[&str]| {
        let mut question = json!({"category":"picture","keys":keys});
        if keys == ["truMotionMode"] { question["app_id"] = json!(APP); }
        let mut reply = call(SETTINGS, &question.to_string());
        if reply["returnValue"] == true && reply["settings"].is_object() {
            reply["settings"].take()
        } else {
            Value::Null
        }
    };
    result.mode = picture_mode(&settings(&["pictureMode"]));
    if result.mode.is_some() {
        let switch = &[("on", "On"), ("off", "Off")];
        result.cinema = label(&settings(&["realCinema"])["realCinema"], switch);
        result.motion = label(&settings(&["truMotionMode"])["truMotionMode"], &[
            ("off", "Off"), ("cinemaClear", "Cinematic Movement"), ("natural", "Natural"),
            ("smooth", "Smooth"), ("clear", "Clear"), ("user", "User"),
        ]);
        if result.motion == Some("User") {
            let sliders = settings(&["truMotionJudder", "truMotionBlur"]);
            let level = |key: &str| sliders[key].as_u64().filter(|x| *x <= 10).map(|x| x as u8);
            result.judder = level("truMotionJudder");
            result.blur = level("truMotionBlur");
        }
        let oled = settings(&["motionProOLED"]);
        result.pro = if oled.get("motionProOLED").is_some() {
            label(&oled["motionProOLED"], &[
                ("off", "Off"), ("low", "Low"), ("medium", "Medium"),
                ("high", "High"), ("auto", "Auto"),
            ])
        } else {
            label(&settings(&["motionPro"])["motionPro"], switch)
        };
        if result.mode != picture_mode(&settings(&["pictureMode"])) { return None }
    }
    (main(&call(STATUS, "{}"))? == before).then_some(result)
}
