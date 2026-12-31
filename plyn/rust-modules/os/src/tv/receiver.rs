//! Evidence from the current sound system, separate from the TV's decoder table.
pub mod declarations;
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
    /// Exact six-channel Dolby declaration from this eARC negotiation.
    pub ac3_51: bool,
}

impl Link {
    pub fn from_replies(settings: &Value, arc: &Value) -> Self {
        Self::chosen(settings, arc, super::device::device())
    }

    /// What the TV reports, with the viewer's Always choice applied.
    fn chosen(settings: &Value, arc: &Value, tv: &super::device::Hardware) -> Self {
        let link = Self::for_tv(settings, arc, tv);
        let forced = link.insist(INSISTED.load(std::sync::atomic::Ordering::Acquire), tv.lm21u);
        ASSUMED.store(forced != link, std::sync::atomic::Ordering::Release);
        forced
    }

    /// The viewer said to send it. An eARC link that reports neither Pass Through
    /// nor the format is unconfirmed, not impossible. Anything but eARC cannot
    /// carry the format, and a TV that cannot carry DTS safely never gets it.
    fn insist(mut self, formats: u8, lm21u: bool) -> Self {
        if formats == 0 || self.output != Output::Earc { return self }
        if self.dts_hd == 0 && !lm21u { self.dts_hd = 8; }
        if formats > 1 && self.true_hd == 0 { self.true_hd = 8; }
        self.pass_through |= self.dts_hd > 0 || self.true_hd > 0;
        self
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
                if matches!(row["audioCodingType"].as_str(),Some("AC3" | "AC-3" | "DD" | "Dolby Digital")) {
                    link.ac3_51 = link.pass_through;
                }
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

    pub fn dolby_surround(self) -> bool {
        // Legacy digital links expose the chosen pass-through mode but no
        // eARC descriptor. Never claim these as negotiated HBR capabilities.
        self.pass_through && match self.output {
            Output::Earc => self.ac3_51,
            Output::Arc | Output::Optical => true,
            _ => false,
        }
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

static INSISTED: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
static ASSUMED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Follow the viewer's Always choice: none, DTS-HD, or DTS-HD and TrueHD.
pub fn insist(dts: bool, true_hd: bool) {
    INSISTED.store(if true_hd { 2 } else { u8::from(dts) }, std::sync::atomic::Ordering::Release);
}
/// Whether the last reading relies on that choice instead of the receiver's report.
pub fn assumed() -> bool { ASSUMED.load(std::sync::atomic::Ordering::Acquire) }

pub fn read() -> Link { (super::services().sound.receiver_info)() }

/// No addresses, receiver names, media information or raw service replies leave the worker.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Status {
    pub link: Link,
    pub device: bool,
    pub checking: bool,
    /// Legacy 48 kHz core carrier admission from the current sound watch.
    pub dts_core: bool,
}

/// Take a new sample at local Play. A short follow-up is useful only
/// while an HDMI link is still negotiating eARC.
pub fn inspect() -> Status {
    inspect_with(read, || std::thread::sleep(std::time::Duration::from_millis(120)),
        || super::sound::earc_route_writable() && super::sound::kadp_feed_available())
}

fn inspect_with(read_link: impl Fn() -> Link, settle: impl Fn(), access: impl Fn() -> bool) -> Status {
    let mut link = read_link();
    if link.output == Output::Arc || (link.output == Output::Earc && link.pass_through && !link.ready()) {
        settle();
        link = read_link();
    }
    Status { link, device: link.ready() && access(), checking: false, dts_core: false }
}

// Only a sample started after the most recent request can answer Settings.
// Keep the playback lease separate from a pending menu refresh.
static CURRENT: Mutex<(Option<Status>, u32)> = Mutex::new((None, 0));
static REQUEST: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
pub fn refresh() { REQUEST.fetch_add(1, std::sync::atomic::Ordering::AcqRel); }
pub fn request() -> u32 { REQUEST.load(std::sync::atomic::Ordering::Acquire) }
pub fn publish(status: Status, request: u32) {
    *CURRENT.lock().unwrap_or_else(|e| e.into_inner()) = (Some(status), request);
}
pub fn current() -> Status {
    CURRENT.lock().unwrap_or_else(|e| e.into_inner()).0.unwrap_or_default()
}
pub fn menu_status() -> Status {
    let (value, sample) = *CURRENT.lock().unwrap_or_else(|e| e.into_inner());
    if sample != request() { return Status { checking: true, ..Status::default() } }
    value.unwrap_or_default()
}

fn matches_load(before: Status, fresh: Link, after: Status) -> bool {
    before.device && !before.checking && before.link.ready() && before.link == fresh && before == after
}

/// Every native Load, including a return to 1x or an audio switch, must
/// still match the active connection. Only called on the Load worker.
pub(super) fn verified_for_load() -> bool {
    let before = CURRENT.lock().unwrap_or_else(|e| e.into_inner()).0;
    // Other players which never publish Spool evidence retain their own
    // watch contract. Spool publishes even when no receiver was found.
    let Some(before) = before else { return true };
    if !before.device || !before.link.ready() || before.checking { return false }
    matches_load(before, read(), current())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn a_fresh_load_requires_unchanged_channel_limits_and_digital_mode() {
        let receiver = Link { output: Output::Earc, pass_through: true, dts_hd: 8, true_hd: 8, ac3_51: false };
        let live = Status { link: receiver, device: true, checking: false, dts_core: false };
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
        let ready = Link { output: Output::Earc, pass_through: true, true_hd: 8, dts_hd: 8, ac3_51: false };
        let count = std::cell::Cell::new(0);
        for first in [Link { output: Output::Arc, ..Link::default() },
            Link { output: Output::Earc, pass_through: true, ..Link::default() }] {
            count.set(0);
            let measured = inspect_with(|| {
                count.set(count.get()+1);
                if count.get()==1 { first } else { ready }
            }, || {}, || false);
            assert_eq!(measured,Status {link:ready, device:false, checking:false,dts_core:false});
            assert_eq!(count.get(),2);
        }
        assert!(inspect_with(|| ready, || panic!("already ready"), || true).device);
        assert!(!inspect_with(|| Link::default(), || panic!("not HDMI"), || panic!("no access check")).device);
    }

    #[test]
    fn an_always_choice_overrides_only_what_an_earc_link_leaves_unconfirmed() {
        let quiet = Link { output: Output::Earc, ..Link::default() };
        assert_eq!(quiet.insist(0, false), quiet);
        let dts = quiet.insist(1, false);
        assert!(dts.supports("dts", 8) && !dts.supports("truehd", 6));
        let both = quiet.insist(2, false);
        assert!(both.supports("dts", 8) && both.supports("truehd", 8));
        assert!(!quiet.insist(1, true).ready());
        assert!(!quiet.insist(2, true).supports("dts", 6));
        let known = Link { dts_hd: 6, true_hd: 6, pass_through: true, ..quiet };
        assert!(!known.insist(0, false).supports("truehd", 8), "Automatic keeps a reported limit");
        assert!(!known.insist(1, false).supports("truehd", 8), "DTS only does not override TrueHD");
        assert!(known.insist(1, false).supports("dts", 8));
        assert!(known.insist(2, false).supports("truehd", 8));
        assert!(!known.insist(2, false).supports("truehd", 9));
        assert!(!known.insist(2, false).dolby_surround(), "a wider attempt never invents AC-3 support");
        for output in [Output::Arc, Output::Optical, Output::Speakers, Output::Unknown] {
            let other = Link { output, ..Link::default() };
            assert_eq!(other.insist(2, false), other);
        }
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
