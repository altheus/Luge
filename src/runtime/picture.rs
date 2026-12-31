//! A profile preference allows a format. The panel and the parser still have
//! to support it. Never write detected capabilities back to the profile.
use super::ui::VideoSettings;
use serde_json::{json, Value};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(super) struct Display {
    hdr: Option<bool>,
    pub(super) dv: Option<bool>,
}

pub(super) fn display() -> Display {
    #[cfg(feature = "tv")]
    {
        use plx_os::devcaps::dv::{self, DvCapability};
        Display {
            hdr: dv::hdr10(),
            dv: match dv::capability() {
                DvCapability::Supported => Some(true),
                DvCapability::Unsupported => Some(false),
                DvCapability::Unknown => None,
            },
        }
    }
    #[cfg(not(feature = "tv"))]
    { Display::default() }
}

#[cfg(any(feature = "tv", test))]
fn detected(saved: VideoSettings, display: Display) -> Value {
    let hdr10 = saved.hdr && display.hdr == Some(true);
    let dv = saved.hdr && saved.dolby_vision && display.dv == Some(true);
    json!({"detected":true, "hdr":hdr10 || dv, "hdr10":hdr10, "dolbyVision":dv})
}

// LG C1 HLG specification https://www.lg.com/uk/tvs/smart-tv/oled55c14lb/
// Unknown models keep the existing conservative route.
#[cfg(any(feature = "tv", test))]
fn c1(model: &str) -> bool {
    let model = model.trim().to_ascii_uppercase();
    let Some(rest) = model.strip_prefix("OLED") else { return false };
    matches!(rest.get(..4), Some("48C1" | "55C1" | "65C1" | "77C1" | "83C1"))
        && matches!(rest.len(),4|7) && rest.bytes().all(|c| c.is_ascii_alphanumeric())
}

pub(super) fn selection(saved: VideoSettings) -> Value {
    #[cfg(feature = "tv")]
    {
        let panel = display();
        let mut video = detected(saved, panel);
        video["dvUnconfirmed"] = (saved.hdr && saved.dolby_vision && panel.dv.is_none()).into();
        // The viewer's own choice is no surprise. Anything else is named at Play.
        video["hdrOff"] = (!saved.hdr).into();
        video["dolbyVisionOff"] = (!saved.hdr || !saved.dolby_vision).into();
        let caps = plx_os::devcaps::caps();
        video["av1"] = caps.av1.into();
        video["vp9"] = caps.vp9.into();
        video["vp9Bits"] = caps.vp9_bit_depth.into();
        video["hevc"] = caps.hevc.into();
        let hlg = saved.hdr && caps.hevc && c1(&plx_os::tv::device::device().model);
        video["hlg"] = hlg.into();
        if hlg { video["hdr"] = true.into(); }
        video["maxFps"]["h264"] = caps.h264_row.2.into();
        video["maxFps"]["hevc"] = caps.hevc_row.2.into();
        video["localDownmix"] = true.into();
        let surround = plx_os::tv::receiver::current().link.dolby_surround()
            && caps.native_audio_track("ac3",6,48_000,false);
        video["localSurround"] = surround.into();
        for codec in ["ac3","eac3"] {
            video["hlsAudio"][codec] = caps.native_audio_track(codec,6,48_000,false).into();
        }
        video["hlsAudio"]["surround"] = caps.native_audio_track("aac",6,48_000,false).into();
        for codec in ["h264", "hevc", "av1", "vp9"] {
            video["raster"][codec] = json!(caps.raster_bound(codec));
        }
        video
    }
    // A simulator has no panel. Keep its explicit, fixture-defined routes.
    #[cfg(not(feature = "tv"))]
    { json!({"hdr":saved.hdr,"dolbyVision":saved.dolby_vision}) }
}

pub(super) fn label(saved: VideoSettings) -> &'static str {
    let caps = display();
    if !saved.hdr { return "SDR · HDR off" }
    if saved.dolby_vision && caps.dv == Some(true) { return "Auto · Dolby Vision" }
    if caps.hdr == Some(true) { return "Auto · HDR10" }
    if caps.hdr.is_none() { return "HDR unconfirmed" }
    "Auto · SDR"
}

pub(super) fn hdr_help(saved: VideoSettings) -> &'static str {
    if !saved.hdr { return "HDR is off for this profile. Luge looks for an SDR version of the same cut." }
    #[cfg(feature = "tv")]
    if c1(&plx_os::tv::device::device().model) {
        return "This LG C1 supports HLG. Auto uses HDR10 when the TV confirms it."
    }
    match display().hdr {
        Some(true) => "The TV confirms HDR10. HLG is unconfirmed on this model.",
        Some(false) => "The TV reports no HDR10 support. HLG is unconfirmed on this model.",
        None => "HDR10 and HLG are unconfirmed on this model. Auto looks for a compatible version.",
    }
}

pub(super) fn dv_help(saved: VideoSettings) -> &'static str {
    if !saved.hdr { return "HDR is off. Your Dolby Vision preference is saved." }
    if !saved.dolby_vision { return "Dolby Vision is off. Luge looks for a compatible HDR or SDR picture." }
    match display().dv {
        Some(true) => "The TV supports Dolby Vision. Luge checks the Profile 7 enhancement layer at Play.",
        Some(false) => "The TV reports no Dolby Vision support. Auto looks for compatible HDR or SDR.",
        None => "The TV hasn’t confirmed Dolby Vision. Luge won’t play a Profile 5 file with incorrect colours.",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn permission_and_panel_must_both_allow_the_format() {
        for hdr in [None, Some(true), Some(false)] {
            for dv in [None, Some(true), Some(false)] {
                for h in [false,true] {
                    for d in [false,true] {
                        let saved = VideoSettings { hdr: h, dolby_vision: d };
                        let picture = detected(saved, Display { hdr, dv });
                        assert_eq!(picture["hdr10"], h && hdr == Some(true));
                        assert_eq!(picture["dolbyVision"], h && d && dv == Some(true));
                        assert_eq!(picture["hdr"], h && (hdr == Some(true) || d && dv == Some(true)));
                    }
                }
            }
        }
    }
}

#[test]
fn hlg_evidence_is_limited_to_c1_models() {
    for name in ["OLED48C1","OLED55C14LB","OLED65C1PUB","OLED77C1AUB","OLED83C1PLA"] {
        assert!(c1(name),"{name}");
    }
    for name in ["","TV","LG C1","OLED55C2","OLED55C10","OLED55C1-fake","OLED55B1"] {
        assert!(!c1(name),"{name}");
    }
}
