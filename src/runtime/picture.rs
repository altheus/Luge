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
        video["hevc"] = caps.hevc.into();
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
    match display().hdr {
        Some(true) => "The TV confirms HDR10. Auto uses it for compatible video when Dolby Vision isn’t available.",
        Some(false) => "The TV reports no HDR10 support. Auto looks for a compatible version.",
        None => "The TV hasn’t confirmed HDR10. Auto won’t assume it can display an HDR10 track.",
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
