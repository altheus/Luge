//! Settings describes the paths available to a normal-speed original.
//! Only the player can commit a route for an actual track.
use super::{audio, Editor, Sheet};
use plx_os::devcaps::Caps;
use plx_os::tv::receiver::{self, Output, Status, declarations::{Codec, Formats, Report}};
use serde_json::json;

fn names(set: Formats) -> String {
    use Codec::*;
    let list: Vec<_> = Codec::ALL.into_iter().filter_map(|id| {
        let n = set.get(id)?;
        let name = match id {
            Pcm => "PCM", Aac => "AAC", Flac => "FLAC", Alac => "ALAC", Opus => "Opus",
            Dd => "DD", Ddp => "DD+", Mat => "MAT", TrueHd => "TrueHD", Dts => "DTS", DtsHd => "DTS-HD",
            DtsX => "DTS:X", Atmos => "Atmos",
        };
        Some(if n > 0 { format!("{name} {n} ch") } else { name.into() })
    }).collect();
    if list.is_empty() { "Unknown".into() } else { list.join(", ") }
}

fn preference(mode: &str) -> &'static str {
    match mode {
        "auto" => "Automatic", "dts" => "Always DTS-HD and DTS:X", "dts_truehd" => "Always, All Formats",
        _ => "Decode on TV",
    }
}

fn aligned(status: Status, mode: &str, sampled: Option<Report>) -> (Status, Formats) {
    if mode == "off" {
        return (Status::default(),sampled.map(|r| r.receiver).unwrap_or_default())
    }
    if !status.checking {
        if let Some(sample) = sampled {
            if status.link.output == Output::Unknown || sample.link.output == Output::Unknown {
                return (Status { link: sample.link, ..Status::default() },sample.receiver)
            }
        }
    }
    if status.checking || sampled.is_some_and(|s| s.link != status.link) {
        return (Status { checking: true, ..Status::default() }, Formats::default())
    }
    (status,sampled.map(|r| r.receiver).unwrap_or_default())
}

struct Carrier {
    channels: u8,
    why: &'static str,
    ask: bool,
}

impl Carrier {
    fn new(status: Status, mode: &str, dts: bool, guarded: bool) -> Self {
        let link = status.link;
        let width = if dts { link.dts_hd } else { link.true_hd };
        let forced = mode == "dts_truehd" || dts && mode == "dts";
        let why = if mode == "off" { "passthrough off" }
            else if !dts && mode == "dts" { "DTS only" }
            else if dts && guarded { "TV compatibility limit" }
            else if status.checking { "checking output" }
            else if link.output == Output::Unknown { "output unknown" }
            else if link.output != Output::Earc { "needs eARC" }
            else if !link.pass_through { "needs LG Pass Through" }
            else if !(6..=8).contains(&width) { "receiver limit unconfirmed" }
            else if !status.device { "Luge needs audio access" }
            else { "" };
        Self { channels: if why.is_empty() { width } else { 0 }, why, ask: forced }
    }

    fn route(&self, fallback: &str, reported: Option<u8>) -> String {
        if self.ask && self.channels == 8 {
            if let Some(n @ 1..=7) = reported {
                let limit = if n == 6 { "5.1".into() } else { format!("{n} ch") };
                return format!("Always · try 7.1 (receiver reports {limit})")
            }
        }
        if self.channels > 0 { return format!("Pass through up to {} channels",self.channels) }
        format!("{fallback} ({})",self.why)
    }

    fn objects(&self) -> &'static str {
        if self.channels > 0 { "Carrier eligible · object rendering unknown" }
        else { "No passthrough on this route" }
    }
}

fn tv(caps: &Caps, code: &str, channels: i64, declared: Option<u8>) -> String {
    if !caps.native_audio_track(code,channels,48_000,true) {
        return match caps.native_ceiling.get(code) {
            Some(n) => format!("Unavailable at this width · TV limit {n} ch"),
            None => "Unavailable on this TV path".into(),
        }
    }
    if let Some(limit) = caps.native_ceiling.get(code) {
        return format!("TV handling · limit {limit} ch")
    }
    match declared {
        Some(n) if i64::from(n) >= channels => format!("TV handling · declares {n} ch"),
        Some(n) if n > 0 => format!("TV lists {n} ch · full width unconfirmed"),
        _ => "TV handling unconfirmed".into(),
    }
}

fn parts(caps: &Caps, table: Formats, now: Status, mode: &str, report: Option<Report>, guarded: bool) -> Vec<[String;3]> {
    let (mut status, receiver) = aligned(now,mode,report);
    if guarded { status.link.dts_hd = 0; }
    let hd = Carrier::new(status,mode,true,guarded);
    let mat = Carrier::new(status,mode,false,guarded);
    let dts_native = audio::tv_dts(caps,guarded);
    let can_decode = caps.app_decodes_lossy_track("dts",6,48_000,true);
    let surround = audio::surround(caps,status,mode);
    let decoded = |forced: bool| match (status.checking, surround, forced) {
        (true, ..) => "Checking output",
        (_, true, _) => "Dolby Digital 5.1",
        (_, _, true) => "Decoded instead · stereo",
        _ => "Decode to stereo",
    };
    let core = if dts_native && matches!(table.get(Codec::Dts),Some(1..=5)) { "TV lists fewer than 6 ch · full width unconfirmed" }
        else if dts_native && caps.dts_restored { "TV · DTS Enabler can pass it on" }
        else if dts_native { "TV handles up to 5.1" }
        else if can_decode { decoded(false) }
        else { "Requires another track" };
    let pass_core = mode == "auto" && !guarded && !status.checking && status.dts_core;
    let extensions = if pass_core {
        if dts_native { "Only a valid 48 kHz core can pass · otherwise TV handles DTS" }
        else if can_decode && surround { "Only a valid 48 kHz core can pass · otherwise Dolby Digital 5.1" }
        else if can_decode { "Only a valid 48 kHz core can pass · otherwise stereo" }
        else { "Only a valid 48 kHz core can pass · otherwise change tracks" }
    } else if dts_native { "Use DTS core" } else if can_decode { decoded(hd.ask) } else { core };
    let core = if pass_core {
        format!("Pass through at 48 kHz · Fallback · {core}")
    } else if mode == "auto" && !guarded && !status.checking && matches!(status.link.output,Output::Optical|Output::Arc|Output::Unknown) {
        format!("Passthrough unconfirmed · {core}")
    } else { core.to_string() };
    let truehd = if caps.app_decodes_lossy_track("truehd",8,48_000,true) { decoded(mat.ask) }
        else { "Requires another track" };
    let mut groups = Vec::new();
    let mut section = |name:String,body:String| groups.push([name,body,String::new()]);
    let advice = if !status.checking && status.link.output == Output::Unknown && mode != "off" {
        "Current output unknown. Check the TV sound settings."
    } else { audio::reason(status,mode) };
    section(audio::output(status,mode),format!("{advice}\nOriginal speed · Scroll for TV and receiver details"));
    section("Receiver formats".into(),format!(
        "TrueHD · {}\nDTS-HD MA · {}\nDTS-HD HR · {}\nDTS core · {}",
        mat.route(truehd, receiver.get(Codec::TrueHd)),
        hd.route(extensions, receiver.get(Codec::DtsHd)),
        hd.route(extensions, receiver.get(Codec::DtsHd)),core));
    let atmos_dd = if caps.native_audio_track("eac3",8,48_000,true) {
        match table.get(Codec::Ddp) {
            Some(1..=7) => "TV lists fewer than 8 ch · object rendering unknown",
            _ => "TV handling possible · object rendering unknown",
        }
    } else { "7.1 unavailable on this TV path" };
    section("Immersive audio".into(),format!(
        "Atmos over TrueHD · {}\nAtmos over DD+ · {atmos_dd}\nDTS:X · {}",
        mat.objects(),hd.objects()));
    let opus = (1..=8).rev().find(|&n| caps.native_audio_track("opus",n,48_000,true))
        .map_or_else(|| "Unavailable".to_string(),|n| format!("TV path can try up to {n} ch"));
    let aac = caps.native_ceiling.get("aac").map_or_else(|| table.get(Codec::Aac).unwrap_or(0) as u32,|n| *n);
    let aac = tv(caps,"aac",i64::from(aac.max(1)),table.get(Codec::Aac));
    section("TV audio up to 48 kHz".into(),format!(
        "Dolby Digital 5.1 · {}\nDolby Digital Plus 7.1 · {}\nAAC · {aac}\nOpus · {opus}",
        tv(caps,"ac3",6,table.get(Codec::Dd)),tv(caps,"eac3",8,table.get(Codec::Ddp))));
    let pcm = |code| if caps.native_audio_track(code,2,48_000,true) {
        "Luge decodes to mono or stereo"
    } else { "Unavailable on this path" };
    let multi = if status.checking { "Checking output" }
        else if surround { "Dolby Digital 5.1 for compatible tracks" }
        else { "Stereo" };
    section("App decoding".into(),format!(
        "PCM · {} (16, 24 or 32-bit integer)\nFLAC · {}\nALAC · {}\nMultichannel · {multi}\nHigher sample rates are converted to 44.1 or 48 kHz.",
        pcm("pcm"),pcm("flac"),pcm("alac")));
    let inputs = report.map(|r| r.inputs).unwrap_or_default();
    section("What devices advertise".into(),format!(
        "TV decoder table at startup · {}\nReceiver · {}\nHDMI inputs · {}\nThe HDMI list shows agreements across reported inputs. TV apps have separate audio paths.",
        names(table),names(receiver),names(inputs)));
    let access = match (mode, status.checking, status.link.ready(), status.device) {
        ("off", ..) => "Off",
        (_,true,_,_) => "Checking",
        (_,_,true,true) => "Available",
        (_,_,true,false) => "Unavailable",
        _ => "Unknown",
    };
    let restoration = if caps.dts_restored { "TV restoration indicators detected. Provider unknown." }
        else { "Unknown. Check the app for its active settings." };
    let restriction = if guarded { "\nDTS on this TV uses app decoding for compatibility." } else { "" };
    section("Settings and access".into(),format!(
        "Luge preference · {}\nLuge eARC access · {access}\nDTS Enabler · {restoration}\nFactory declarations · Unknown\nExternal overrides · Unknown{restriction}",
        preference(mode)));
    section("At Play".into(),
        "Luge checks the output and the selected track again. Auto can choose another compatible track before converting sound. DTS-HD needs a 48, 96 or 192 kHz stream. Channel limits describe the signal. Speaker layout depends on your equipment.".into());
    groups
}

#[derive(Default)]
struct Sampling {
    #[cfg(all(feature = "tv", not(test)))]
    live: Live,
    #[cfg(all(feature = "tv", not(test)))]
    change: Change,
}

/// A read-only second opinion can revoke a stale path. It can never grant
/// receiver access. Ask the player's normal watcher to recheck a changed
/// route once, even when the new sink reuses the same HDMI output name.
#[cfg(any(test, feature = "tv"))]
#[derive(Default)]
struct Change {
    disputed: Option<receiver::Link>,
}

#[cfg(any(test, feature = "tv"))]
impl Change {
    fn reconcile(&mut self, status: Status, report: Option<Report>, failed: bool, refresh: impl FnOnce()) -> Status {
        if status.checking { return status }
        // No reply is not the same as a pending first reading. Retire
        // access until a fresh report agrees with the sound watch.
        if failed {
            if self.disputed.is_none() { refresh(); }
            self.disputed = Some(receiver::Link::default());
            return Status::default()
        }
        if let Some(sample) = report {
            if sample.link == status.link {
                self.disputed = None;
                return status
            }
            if self.disputed != Some(sample.link) && sample.link.output != Output::Unknown {
                self.disputed = Some(sample.link);
                refresh();
                return Status { checking: true, ..Status::default() }
            }
            self.disputed = Some(sample.link);
        }
        if self.disputed.is_some() { Status::default() } else { status }
    }
}

#[cfg(any(test, feature = "tv"))]
#[derive(Default)]
struct Live {
    waiting: Option<std::sync::mpsc::Receiver<Option<Report>>>,
    observed: Option<Report>,
    failed: bool,
    began: Option<std::time::Instant>,
    basis: Option<(u32,Status)>,
}

#[cfg(any(test, feature = "tv"))]
impl Live {
    fn sample(&mut self, now: std::time::Instant, request: u32, status: Status,
        start: impl FnOnce() -> Option<std::sync::mpsc::Receiver<Option<Report>>>) -> Option<Report> {
        use std::{sync::mpsc::TryRecvError,time::Duration};
        let basis = (request,status);
        if self.basis != Some(basis) {
            *self = Self { basis: Some(basis), ..Self::default() };
        }
        if status.checking { return None }
        if let Some(rx) = &self.waiting {
            let time = self.began.map(|t| now.saturating_duration_since(t)).unwrap_or_default();
            if time >= Duration::from_millis(1600) {
                self.waiting = None;
                self.observed = None;
                self.failed = true;
            } else {
                match rx.try_recv() {
                    Err(TryRecvError::Empty) => (),
                    reply => {
                        self.observed = reply.ok().flatten();
                        self.failed = self.observed.is_none();
                        self.waiting = None;
                    }
                }
            }
        }
        if self.began.is_none_or(|t| now.saturating_duration_since(t) >= Duration::from_secs(3)) {
            // Preserve a current reading across an ordinary refresh, but
            // discard it if a suspended UI skipped the whole sampling window.
            if self.began.is_some_and(|t| now.saturating_duration_since(t) > Duration::from_secs(4)) {
                self.observed = None;
                self.failed = true;
            }
            self.began = Some(now);
            self.waiting = start();
            if self.waiting.is_none() { self.observed = None; self.failed = true; }
        }
        self.observed
    }
}

impl Sampling {
    #[cfg(all(feature = "tv", not(test)))]
    fn tick(&mut self, status: Status, mode: &str) -> (Status, Option<Report>) {
        let observed = self.live.sample(std::time::Instant::now(),receiver::request(),status,|| {
            let (send,recv) = std::sync::mpsc::sync_channel(1);
            std::thread::Builder::new().name("audio-report".into()).spawn(move || {
                let _ = send.send(plx_platform_webos::audio_report());
            }).ok()?;
            Some(recv)
        });
        let effective = if mode == "off" { status }
            else { self.change.reconcile(status,observed,self.live.failed,receiver::refresh) };
        (effective,observed)
    }

    #[cfg(any(not(feature = "tv"), test))]
    fn tick(&mut self, status: Status, _: &str) -> (Status,Option<Report>) { (status,None) }
}

fn sheet(status: Status, mode: &str, observed: Option<Report>) -> Sheet {
    let list = parts(&plxnative_modules::host::spool_audio_caps(),plx_os::devcaps::declared_audio(),
        status,mode,observed,plx_os::tv::device::device().lm21u);
    Sheet::new(json!({"kind":"read","title":format!("Audio output · {}",preference(mode)),
        "parts":list,"buttons":[]}), vec![])
}

impl Editor {
    pub(in crate::runtime::settings) fn show_audio_report(&self) {
        if !self.visible() { return }
        let mode = audio::mode(&self.ui);
        if mode != "off" { receiver::refresh(); }
        let initial = audio::status();
        self.over(sheet(initial,mode,None));
        let epoch = self.sheet_revision.get();
        self.spawn(move |e| async move {
            let mut last = (initial,None);
            let mut data = Sampling::default();
            while e.visible() && e.sheet_revision.get() == epoch && e.state.borrow().over.is_some()
                && audio::mode(&e.ui) == mode {
                let status = audio::status();
                let next = data.tick(status,mode);
                if next != last {
                    let info = sheet(next.0,mode,next.1);
                    e.state.borrow_mut().over = Some(info);
                    e.draw();
                    last = next;
                }
                e.ui.delay(if status.checking { 100 } else { 300 }).await;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use plx_os::tv::receiver::Link;

    fn known() -> Status {
        Status { link: Link { output:Output::Earc,pass_through:true,dts_hd:6,true_hd:8,ac3_51:false },
            device:true,checking:false,dts_core:false }
    }

    fn details(s: Status, mode: &str, sampled: Option<Report>) -> String {
        let caps = Caps::assumed().with_app_lossy_as_last_resort();
        parts(&caps, Formats::default(), s, mode, sampled, false)
            .into_iter().map(|[a,b,_]|format!("{a}\n{b}")).collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn auto_shows_real_limits_and_does_not_infer_immersive_support() {
        let s=known();
        let body=details(s,"auto",None);
        for line in ["TrueHD · Pass through up to 8 channels","DTS-HD MA · Pass through up to 6 channels",
            "DTS-HD HR · Pass through up to 6 channels","Atmos over TrueHD · Carrier eligible",
            "Atmos over DD+ · TV handling","DTS:X · Carrier eligible","object rendering unknown",
            "Factory declarations · Unknown","Receiver · Unknown"] {
            assert!(body.contains(line),"{line} in {body}");
        }
        let guard=parts(&Caps::assumed(),Formats::default(),s,"auto",None,true);
        assert!(!format!("{guard:?}").contains("DTS-HD MA · Pass"));
        assert!(format!("{guard:?}").contains("TrueHD · Pass"));
    }

    #[test]
    fn unavailable_output_access_and_changed_snapshots_revoke_both_carriers() {
        let s=known();
        let changed=Report{link:Link{output:Output::Speakers,..Default::default()},..Default::default()};
        for (now,sample,why) in [
            (Status{device:false,..s},None,"access"),
            (Status{checking:true,..s},None,"Checking"),
            (Status{link:Link {pass_through:false,..s.link},..s},None,"Pass Through"),
            (Status{link:Link{output:Output::Arc,..s.link},..s},None,"eARC"),
            (s,Some(changed),"Checking"),
        ] {
            let body=details(now,"auto",sample);
            assert!(!body.contains("· Pass through") && !body.contains("Carrier eligible"),"{body}");
            assert!(body.contains(why),"{body}");
        }
        let limit=Status{link:Link{true_hd:0,..s.link},..s};
        let body=details(limit,"auto",None);
        assert!(body.contains("TrueHD · Decode to stereo"));
        assert!(body.contains("DTS-HD HR · Pass through"));
        assert!(!body.contains("Atmos over TrueHD · Carrier eligible"));
    }

    #[test]
    fn force_is_distinct_from_actual_access_and_original_source_declarations() {
        let s=known();
        let dts=details(s,"dts",None);
        assert!(!dts.contains("TrueHD · Pass through"));
        assert!(dts.contains("DTS-HD MA · Pass through"));
        let disabled=details(s,"off",None);
        assert!(!disabled.contains("· Pass through"));
        let unavailable=details(Status{device:false,..s},"dts_truehd",None);
        assert!(unavailable.contains("Decoded instead"));
        assert!(!unavailable.contains("· Pass through"));
        assert!(unavailable.contains("Luge preference · Always, All Formats"));
        let mut caps=Caps::assumed();
        caps.dts_restored=true;
        caps.native_ceiling.insert("eac3".into(),6);
        let rows=parts(&caps,Formats::default(),s,"auto",None,false);
        let txt=format!("{rows:?}");
        assert!(txt.contains("Dolby Digital Plus 7.1 · Unavailable"));
        assert!(txt.contains("restoration indicators") && txt.contains("Provider unknown"));
        assert!(!txt.contains("Atmos over DD+ · TV handling"));
    }

    #[test]
    fn report_shows_learned_limits_ahead_of_advertised_width() {
        let mut caps=Caps::assumed();
        caps.native_ceiling.insert("aac".into(),2);
        assert!(tv(&caps,"aac",2,Some(8)).contains("limit 2 ch"));
        assert!(!tv(&caps,"aac",2,Some(8)).contains("8 ch"));
        caps.native_ceiling.insert("dts".into(),2);
        assert!(!tv(&caps,"dts",6,Some(8)).contains("TV handling"));
        assert!(tv(&caps,"eac3",8,Some(6)).contains("6 ch"));
        assert!(tv(&caps,"ac3",6,None).contains("unconfirmed"));
    }

    #[test]
    fn only_a_current_fresh_declaration_can_populate_the_sheet() {
        use std::{time::{Duration,Instant},sync::mpsc::sync_channel};
        let time=Instant::now();
        let at=|ms| time+Duration::from_millis(ms);
        let s=known();
        let report=Some(Report {link:s.link,..Report::default()});
        let mut live=Live::default();
        let never=|| panic!("unexpected worker");
        let (old,rx)=sync_channel(1);
        assert!(live.sample(at(0),11,s,|| Some(rx)).is_none());
        assert!(live.sample(at(10),11,s,never).is_none());
        assert!(live.sample(at(20),12,Status {checking:true,..s},never).is_none());
        assert!(old.send(report).is_err());
        let (send,rx)=sync_channel(1);
        assert!(live.sample(at(40),12,s,|| Some(rx)).is_none());
        send.send(report).unwrap();
        assert_eq!(live.sample(at(100),12,s,never),report);
        assert_eq!(live.sample(at(2980),12,s,never),report);
        let (late,rx)=sync_channel(1);
        assert!(live.sample(at(9000),12,s,|| Some(rx)).is_none(),"discard declarations after a suspended UI loop");
        late.send(report).unwrap();
        assert!(live.sample(at(10601),12,s,never).is_none());
        let (send,rx)=sync_channel(1);
        assert!(live.sample(at(12000),12,s,|| Some(rx)).is_none());
        drop(send);
        assert!(live.sample(at(12300),12,s,never).is_none());
        let (stale,rx)=sync_channel(1);
        assert!(live.sample(at(15000),12,s,|| Some(rx)).is_none());
        assert!(live.sample(at(15001),12,Status::default(),|| None).is_none());
        assert!(stale.send(report).is_err());
    }

    #[test]
    fn missing_or_inconsistent_primary_sound_watch_cannot_claim_receiver_access() {
        let s=known();
        let receiver=Report {link:s.link,..Report::default()};
        let no_watch=aligned(Status::default(),"auto",Some(receiver)).0;
        assert!(!no_watch.device && !no_watch.checking);
        assert_eq!(no_watch.link.output,Output::Earc);
        assert!(!details(Status::default(),"auto",Some(receiver)).contains("· Pass through"));
        let missing=aligned(s,"auto",Some(Report::default())).0;
        assert!(!missing.device && !missing.checking);
        assert_eq!(missing.link.output,Output::Unknown);
        assert!(!details(s,"auto",Some(Report::default())).contains("· Pass through"));
    }

    #[test]
    fn swapping_a_receiver_on_the_same_output_requests_one_new_check_and_withdraws_stale_access() {
        let s=known();
        let same=Some(Report {link:s.link,..Report::default()});
        let link=Link {true_hd:0,..s.link};
        let changed=Some(Report {link,..Report::default()});
        let mut gate=Change::default();
        let never=|| panic!("repeated request");
        assert_eq!(gate.reconcile(s,same,false,never),s);
        let mut called=false;
        assert!(gate.reconcile(s,changed,false,|| called=true).checking);
        assert!(called);
        assert!(!gate.reconcile(s,None,false,never).device);
        assert!(!gate.reconcile(s,changed,false,never).device);
        let fresh=Status {link,..s};
        assert_eq!(gate.reconcile(fresh,changed,false,never),fresh);
        assert_eq!(gate.reconcile(fresh,None,false,never),fresh);
        assert!(!gate.reconcile(s,Some(Report::default()),false,never).device);
        assert!(!gate.reconcile(s,None,false,never).device);
    }

    #[test]
    fn plain_dts_names_the_tv_handoff_without_claiming_the_receiver_decodes_it() {
        let mut caps=Caps::assumed().with_app_lossy_as_last_resort();
        caps.audio.push_str(",dts");
        caps.audio_channels.insert("dts".into(),6);
        caps.dts_restored=true;
        assert!(caps.native_audio_track("dts",6,48_000,true));
        for mode in ["auto","dts","dts_truehd"] {
            for s in [known(),Status{device:false,..known()}] {
                let rows=parts(&caps,Formats::default(),s,mode,None,false);
                let core=rows[1][1].lines().find(|line| line.starts_with("DTS core · ")).unwrap();
                assert!(core.contains("TV") && core.contains("DTS Enabler"),"{core}");
                assert!(!core.contains("decode") && !core.contains("Pass through"),"{core}");
                let guarded=parts(&caps,Formats::default(),s,mode,None,true);
                assert!(!guarded[1][1].contains("DTS Enabler"));
                assert!(guarded.iter().any(|r| r[1].contains("DTS on this TV uses app decoding")));
            }
        }
    }

    #[test]
    fn a_missing_hd_route_never_claims_that_plain_dts_must_be_decoded() {
        let s=known();
        let limit=Status{link:Link{dts_hd:0,..s.link},..s};
        for mode in ["dts","dts_truehd"] {
            assert!(!audio::reason(limit,mode).contains("DTS plays decoded"));
        }
    }

    #[test]
    fn receiver_and_app_details_follow_the_available_surround_output() {
        let s=known();
        let caps=Caps::assumed().with_app_lossy_as_last_resort();
        assert!(caps.native_audio_track("ac3",6,48_000,false));
        for output in [Output::Earc, Output::Arc, Output::Optical] {
            let link=Link { output, dts_hd:0, true_hd:0, ac3_51:true, pass_through:true };
            let current=Status { link, device:false, ..s };
            for mode in ["auto","dts","dts_truehd"] {
                let rows=parts(&caps,Formats::default(),current,mode,None,false);
                for name in ["DTS core","DTS-HD MA","TrueHD","DTS-HD HR"] {
                    let line=rows[1][1].lines().find(|line| line.starts_with(name)).unwrap();
                    assert!(line.contains("Dolby Digital 5.1") && !line.contains("stereo"),"{line}");
                }
                assert!(rows[4][1].contains("Multichannel") && rows[4][1].contains("Dolby Digital 5.1"));
            }
            for (now,mode) in [(current,"off"),(Status{checking:true,..current},"auto"),
                (Status{link:Link{pass_through:false,..link},..current},"auto")] {
                let rows=parts(&caps,Formats::default(),now,mode,None,false);
                for row in [1,4] { assert!(!rows[row][1].contains("Dolby Digital 5.1")); }
            }
            let mut narrow=caps.clone();
            narrow.native_ceiling.insert("ac3".into(),2);
            narrow.audio_channels.insert("ac3".into(),2);
            assert!(!narrow.native_audio_track("ac3",6,48_000,false));
            let rows=parts(&narrow,Formats::default(),current,"auto",None,false);
            for row in [1,4] { assert!(!rows[row][1].contains("Dolby Digital 5.1")); }
        }
        assert!(details(s,"auto",None).contains("Multichannel · Stereo"));
    }

    #[test]
    fn plain_dts_in_either_always_mode_plays_decoded_without_a_question() {
        for mode in ["dts","dts_truehd"] {
            for s in [known(),Status::default()] {
                let body=details(s,mode,None);
                assert!(body.contains("DTS core · Decode"),"{body}");
                assert!(!body.contains("Ask before") && !body.contains("After consent"),"{body}");
            }
        }
    }

    #[test]
    fn core_carrier_requires_a_current_admission_and_an_eligible_track() {
        let s=Status {link:Link{output:Output::Optical,..Link::default()},dts_core:true,..Status::default()};
        let body=details(s,"auto",None);
        assert!(body.contains("DTS core · Pass through at 48 kHz"),"{body}");
        for name in ["DTS-HD MA","DTS-HD HR"] {
            let prefix=format!("{name} · ");
            let line=body.lines().find(|line| line.starts_with(&prefix)).unwrap();
            assert!(line.contains("Only a valid 48 kHz core can pass"),"{body}");
            assert!(line.contains("otherwise stereo"),"{body}");
            for mode in ["off","dts","dts_truehd"] {
                let inactive=details(s,mode,None);
                assert!(!inactive.contains("48 kHz core can pass"));
                if mode!="off" { assert!(inactive.contains(&format!("{prefix}Decoded instead"))); }
            }
        }
        assert!(body.contains("Fallback · Decode to stereo"),"{body}");
        assert!(!body.contains("DTS-HD MA · Pass through"));
        assert!(!body.contains("DTS:X · Carrier eligible"));
        for mode in ["off","dts","dts_truehd"] {
            assert!(!details(s,mode,None).contains("DTS core · Pass through"));
        }
        let no=details(Status{dts_core:false,..s},"auto",None);
        assert!(no.contains("DTS core · Passthrough unconfirmed"),"{no}");
        assert!(!details(Status{checking:true,..s},"auto",None).contains("DTS core · Pass through"));
        let confirmed=Some(Report {link:s.link,..Report::default()});
        let arc=Status{link:Link{output:Output::Arc,..s.link},..s};
        assert!(details(arc,"auto",None).contains("DTS core · Pass through at 48 kHz"));
        assert!(!details(arc,"auto",confirmed).contains("DTS core · Pass through"));
    }

    #[test]
    fn always_explains_a_wider_attempt_without_changing_the_receiver_report() {
        let mut r = receiver::declarations::collect(&Default::default(), |uri, _| {
            if uri.ends_with("/getSystemSettings") {
                return json!({"returnValue":true,"settings":{"soundOutput":"external_arc","soundOutputDigital":"passThrough"}})
            }
            if uri.ends_with("/getARCState") {
                return json!({"returnValue":true,"arcActivation":"eARC","advancedEarcCapability":[
                    {"audioCodingType":"TrueHD","maxChannelNumber":6},{"audioCodingType":"DTS-HD","maxChannelNumber":6}]})
            }
            serde_json::Value::Null
        });
        let auto = details(Status {link:r.link,..known()}, "auto", Some(r));
        assert!(auto.contains("TrueHD · Pass through up to 6 channels") && !auto.contains("try 7.1"));
        r.link.true_hd = 8;
        r.link.dts_hd = 8;
        let live = Status {link:r.link,..known()};
        let always = details(live, "dts_truehd", Some(r));
        for label in ["TrueHD", "DTS-HD MA", "DTS-HD HR"] {
            assert!(always.contains(&format!("{label} · Always · try 7.1 (receiver reports 5.1)")), "{always}");
        }
        assert!(always.contains("TrueHD 6 ch") && !always.contains("TrueHD 8 ch"));
        let dts = details(live, "dts", Some(r));
        assert!(!dts.contains("TrueHD · Always") && dts.contains("DTS-HD MA · Always"));
        let absent = details(Status {device:false,..live}, "dts_truehd", Some(r));
        assert!(!absent.contains("try 7.1"));
    }

    #[test]
    fn mat_says_nothing_about_truehd_width_or_its_carrier() {
        for (explicit,text,admitted) in [(json!(6),"MAT 8 ch, TrueHD 6 ch",true),
            (json!("8"),"MAT 8 ch, TrueHD\n",false),(json!(null),"MAT 8 ch\n",false)] {
            let r=receiver::declarations::collect(&Default::default(),|uri,_| {
                if uri.ends_with("/getSystemSettings") {
                    return json!({"returnValue":true,"settings":{"soundOutput":"external_arc","soundOutputDigital":"passThrough"}})
                }
                if uri.ends_with("/getARCState") {
                    let mut rows=vec![json!({"audioCodingType":"MAT2PCM","maxChannelNumber":8})];
                    if !explicit.is_null() { rows.push(json!({"audioCodingType":"TrueHD","maxChannelNumber":explicit})); }
                    return json!({"returnValue":true,"arcActivation":"eARC","advancedEarcCapability":rows})
                }
                serde_json::Value::Null
            });
            let body=details(Status{link:r.link,..known()},"auto",Some(r));
            assert!(body.contains(&format!("Receiver · {text}")),"{body}");
            assert_eq!(body.contains("TrueHD · Pass through up to 6 channels"),admitted);
            assert!(!body.contains("TrueHD 8 ch"));
        }
    }

    #[test]
    fn loss_of_evidence_revokes_the_sheet_until_a_confirmed_recovery() {
        use std::{time::{Duration,Instant},sync::mpsc::sync_channel};
        for fault in ["denied","detached","timeout","spawn","suspend"] {
            let t=Instant::now();
            let at=|ms| t+Duration::from_millis(ms);
            let s=known();
            let item=Some(Report{link:s.link,..Report::default()});
            let mut gate=Change::default();
            let mut live=Live::default();
            let never=|| panic!("unexpected worker");
            let (send,recv)=sync_channel(1);
            live.sample(t,1,s,|| Some(recv));
            send.send(item).unwrap();
            let first=live.sample(at(100),1,s,never);
            let initial=gate.reconcile(s,first,live.failed,||panic!("no change"));
            assert!(details(initial,"auto",first).contains("eARC access · Available"));
            let (send,recv)=sync_channel(1);
            let start=if fault=="suspend" { 9000 } else { 3000 };
            live.sample(at(start),1,s,|| (fault!="spawn").then_some(recv));
            let mut seen=false;
            let delay=match fault {
                "denied"=>{ send.send(None).unwrap(); 100 },
                "detached"=>{ drop(send); 100 },
                "timeout"=>1601,
                _=>100,
            };
            let next=live.sample(at(start+delay),1,s,never);
            let withdrawn=gate.reconcile(s,next,live.failed,||seen=true);
            let body=details(withdrawn,"auto",next);
            assert!(!body.contains("· Pass through") && !body.contains("eARC access · Available"),"{fault} {body}");
            assert!(seen);
            let (send,recv)=sync_channel(1);
            let pending=live.sample(at(start+2000),2,s,|| Some(recv));
            assert!(!gate.reconcile(s,pending,live.failed,||panic!("one recheck")).device);
            send.send(item).unwrap();
            let fresh=live.sample(at(start+2200),2,s,never);
            let recovered=gate.reconcile(s,fresh,live.failed,||panic!("already recovered"));
            assert!(details(recovered,"auto",fresh).contains("eARC access · Available"));
        }
    }
}
