//! Evidence from the current sound system, separate from the TV's decoder table.
use serde_json::Value;
use std::sync::Mutex;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Output {
    #[default]
    Unknown,
    Speakers,
    Optical,
    Bluetooth,
    Other,
    Arc,
    Earc,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Link {
    pub output: Output,
    pub pass_through: bool,
    pub dts_hd: u8,
    pub true_hd: u8,
}

impl Link {
    pub fn from_replies(settings: &Value, arc: &Value) -> Self {
        Self::for_tv(settings, arc, super::device::device())
    }

    fn for_tv(settings: &Value, arc: &Value, tv: &super::device::Hardware) -> Self {
        if settings["returnValue"] != true { return Self::default() }
        let settings = &settings["settings"];
        let mut link = Self {
            output: match settings["soundOutput"].as_str() {
                Some("tv_speaker") => Output::Speakers,
                Some("external_optical" | "lgSoundSync") => Output::Optical,
                Some("bt_soundbar") => Output::Bluetooth,
                Some(name) if super::sound::arc_output(name) => Output::Arc,
                Some(name) if !name.is_empty() => Output::Other,
                _ => Output::Unknown,
            },
            pass_through: settings["soundOutputDigital"] == "passThrough",
            ..Self::default()
        };
        if link.output != Output::Arc || arc["returnValue"] != true
            || !arc["arcActivation"].as_str().is_some_and(|s| s.eq_ignore_ascii_case("eARC")) {
            return link
        }
        link.output = Output::Earc;
        if let Some(rows) = arc["advancedEarcCapability"].as_array() {
            for row in rows {
                let Some(n @ 6..=8) = row["maxChannelNumber"].as_u64() else { continue };
                let channels = match row["audioCodingType"].as_str() {
                    // A receiver can advertise DTS-HD even when the TV cannot
                    // safely carry DTS. Apply this before Auto or Force sees it.
                    Some("DTS-HD" | "DTSHD" | "DTS-HD MA") if !tv.lm21u => &mut link.dts_hd,
                    Some("TrueHD") => &mut link.true_hd,
                    _ => continue,
                };
                *channels = (*channels).max(n as u8);
            }
        }
        link
    }

    pub fn ready(self) -> bool {
        self.output == Output::Earc && self.pass_through && (self.dts_hd > 0 || self.true_hd > 0)
    }

    pub fn supports(self, codec: &str, channels: i64) -> bool {
        if !self.ready() || channels <= 0 { return false }
        let limit = match crate::devcaps::audio_codec_id(codec).as_ref() {
            "dts" => self.dts_hd,
            "truehd" => self.true_hd,
            _ => 0,
        };
        channels <= i64::from(limit)
    }
}

pub fn read() -> Link { (super::services().sound.receiver_info)() }

/// No addresses, receiver names, media information or raw service replies leave the worker.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Status {
    pub link: Link,
    pub device: bool,
    pub checking: bool,
}

/// Take a new sample at local Play. A short follow-up is useful only
/// while an HDMI link is still negotiating eARC.
pub fn inspect() -> Status {
    inspect_with(read, || std::thread::sleep(std::time::Duration::from_millis(120)),
        || !held() && super::sound::earc_route_writable())
}

fn inspect_with(read_link: impl Fn() -> Link, settle: impl Fn(), access: impl Fn() -> bool) -> Status {
    let mut link = read_link();
    if link.output == Output::Arc || (link.output == Output::Earc && link.pass_through && !link.ready()) {
        settle();
        link = read_link();
    }
    Status { link, device: link.ready() && access(), checking: false }
}

static CURRENT: Mutex<Option<Status>> = Mutex::new(None);
// A half-completed setup or withdrawal can leave a node visible. It is
// evidence for the verifier only, never permission to start a new carrier.
static HELD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub fn held() -> bool { HELD.load(std::sync::atomic::Ordering::Acquire) }
pub fn hold_access(hold: bool) {
    if HELD.swap(hold, std::sync::atomic::Ordering::AcqRel) != hold { refresh() }
}
static REFRESH: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub fn refresh() { REFRESH.store(true, std::sync::atomic::Ordering::Release); }
pub fn take_refresh() -> bool { REFRESH.swap(false, std::sync::atomic::Ordering::AcqRel) }
pub fn publish(status: Status) {
    *CURRENT.lock().unwrap_or_else(|e| e.into_inner()) = Some(status);
}
pub fn current() -> Status {
    let mut status = CURRENT.lock().unwrap_or_else(|e| e.into_inner()).unwrap_or_default();
    status.device &= !held();
    status
}

fn matches_load(before: Status, fresh: Link, after: Status) -> bool {
    before.device && !before.checking && before.link.ready() && before.link == fresh && before == after
}

/// Every native Load, including a return to 1x or an audio switch, must
/// still match the active connection. Only called on the Load worker.
pub(super) fn verified_for_load() -> bool {
    let before = *CURRENT.lock().unwrap_or_else(|e| e.into_inner());
    // Other players which never publish Spool evidence retain their own
    // watch contract. Spool publishes even when no receiver was found.
    let Some(before) = before else { return !held() };
    if held() || !before.device || !before.link.ready() || before.checking { return false }
    matches_load(before, read(), current())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn a_fresh_load_requires_unchanged_channel_limits_and_digital_mode() {
        let receiver = Link { output: Output::Earc, pass_through: true, dts_hd: 8, true_hd: 8 };
        let live = Status { link: receiver, device: true, checking: false };
        assert!(matches_load(live,receiver,live));
        for link in [Link { dts_hd: 6, ..receiver }, Link { pass_through: false, ..receiver },
            Link { true_hd: 0, ..receiver }, Link::default()] {
            assert!(!matches_load(live,link,live));
            assert!(!matches_load(live,receiver,Status { link, ..live }));
        }
        assert!(!matches_load(live,receiver,Status { device: false, ..live }));
        assert!(!matches_load(live,receiver,Status { checking: true, ..live }));
    }

    #[test]
    fn play_samples_a_receiver_that_finishes_handshaking_without_a_name_change() {
        let ready = Link { output: Output::Earc, pass_through: true, true_hd: 8, dts_hd: 8 };
        let count = std::cell::Cell::new(0);
        for first in [Link { output: Output::Arc, ..Link::default() },
            Link { output: Output::Earc, pass_through: true, ..Link::default() }] {
            count.set(0);
            let measured = inspect_with(|| {
                count.set(count.get()+1);
                if count.get()==1 { first } else { ready }
            }, || {}, || false);
            assert_eq!(measured,Status {link:ready, device:false, checking:false});
            assert_eq!(count.get(),2);
        }
        assert!(inspect_with(|| ready, || panic!("already ready"), || true).device);
        assert!(!inspect_with(|| Link::default(), || panic!("not HDMI"), || panic!("no access check")).device);
    }

    #[test]
    fn lm21u_rejects_all_dts_carriers_without_losing_truehd() {
        use crate::tv::device::Hardware;
        let affected = Hardware { lm21u: true, ..Hardware::default() };
        let settings = json!({"returnValue":true,"settings":{"soundOutput":"external_arc","soundOutputDigital":"passThrough"}});
        for codec in ["DTS", "DTS-HD", "DTSHD", "DTS-HD MA"] {
            let mut arc = json!({"returnValue":true,"arcActivation":"eARC","advancedEarcCapability":[
                {"audioCodingType":codec,"maxChannelNumber":8}]});
            let first = Link::for_tv(&settings, &arc, &Hardware::default());
            assert_eq!(first.supports("dts", 8), codec != "DTS");
            assert!(!first.supports("truehd", 6));
            assert!(!Link::for_tv(&settings, &arc, &affected).ready());
            arc["advancedEarcCapability"].as_array_mut().unwrap()
                .push(json!({"audioCodingType":"TrueHD","maxChannelNumber":6}));
            let mixed = Link::for_tv(&settings, &arc, &affected);
            assert!(!mixed.supports("dts", 6));
            assert!(mixed.supports("truehd", 6));
            assert!(!mixed.supports("truehd", 8));
        }
    }

    #[test]
    fn only_a_current_receiver_can_admit_its_own_codecs_and_channels() {
        let settings = json!({"returnValue":true,"settings":{"soundOutput":"external_arc","soundOutputDigital":"passThrough"}});
        let mut arc = json!({"returnValue":true,"arcActivation":"eARC","advancedEarcCapability":[
            {"audioCodingType":"TrueHD","maxChannelNumber":6},{"audioCodingType":"DTS","maxChannelNumber":8},
            {"audioCodingType":"DTS-HD","maxChannelNumber":"8"},{"audioCodingType":"MAT2PCM","maxChannelNumber":8}]});
        let first = Link::from_replies(&settings, &arc);
        assert!(first.supports("truehd", 6));
        assert!(!first.supports("truehd", 8) && !first.supports("dts", 6));
        arc["advancedEarcCapability"] = json!([{"audioCodingType":"DTS-HD","maxChannelNumber":8}]);
        let second = Link::from_replies(&settings, &arc);
        assert!(second.supports("dca", 8));
        assert!(!second.supports("truehd", 6) && !second.supports("dts", 0));
        for (key, wrong) in [("soundOutput","tv_speaker"),("soundOutput","external_optical"),
            ("soundOutput","tv_speaker_optical_arc"),("soundOutputDigital","pcm"),("soundOutputDigital","auto")] {
            let mut s = settings.clone();
            s["settings"][key] = json!(wrong);
            assert!(!Link::from_replies(&s,&arc).ready());
        }
        for (key, wrong) in [("returnValue",json!(false)),("arcActivation",json!("ARC")),
            ("advancedEarcCapability",json!([{"audioCodingType":"DTS-HD","maxChannelNumber":9}])),
            ("advancedEarcCapability",Value::Null)] {
            let mut a = arc.clone();
            a[key] = wrong;
            assert!(!Link::from_replies(&settings,&a).ready());
        }
        assert!(!Link::from_replies(&Value::Null,&arc).ready());
    }
}
