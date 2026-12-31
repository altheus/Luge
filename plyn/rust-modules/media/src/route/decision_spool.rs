//! Starting a Spool order: [`super::request_play_with_queue`] without a request, a server or a
//! worker, because the whole plan is there already.
use super::*;
use crate::route::resolve_mailbox::{MailboxFx, MailboxInput, PlayLanding};
use plx_os::tv::sound::{self, ReceiverOffer};
use plx_os::tv::receiver::{self, Link, Output};
use plx_plex::plex::session::{PlaybackQuality, ReceiverAudio, UriEngine};
use std::sync::mpsc::{sync_channel, Receiver, TryRecvError};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The viewer's setting for sound that goes out as it is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Passthrough {
    Off,
    /// What the television and the receiver report.
    #[default]
    Auto,
    /// Require the DTS-HD route when selected.
    Dts,
    /// Require the DTS-HD and TrueHD routes when selected.
    DtsTrueHd,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioStart {
    Ready,
    Probing,
    Unavailable,
}

/// What a receiver takes whole. Empty: nothing, and the television plays what it can.
#[derive(Default)]
struct Sound {
    admission: plx_os::devcaps::ReceiverAdmission,
    pref: ReceiverAudio,
    output: String,
    offer: ReceiverOffer,
    hbr_ready: bool,
    output_mismatch: bool,
    link: Link,
    // Keep late device results tied to this output watch. Dropping the watch
    // or changing the preference discards any outstanding answer.
    pending_hbr: Option<Receiver<(bool, Link)>>,
    // Scoped to this watch. Replacing the receiver retires the worker's
    // answer even if it arrives after the new output has become active.
    sample: Option<(Instant, Receiver<(Link, Option<&'static str>)>)>,
    spell: receiver::Spell,
    loss: Option<LinkLoss>,
    sample_due: Option<Instant>,
    sample_request: u32,
    /// Optical core passthrough is not a substitute for forced HBR.
    forced: bool,
    /// The watch on the television's sound output. It ends with this answer, not with a film.
    watch: Option<Watch>,
}

struct LinkLoss {
    track: Option<(i64, &'static str, i64)>,
    since: Instant,
    negatives: u32,
}

/// The television tells of every change of its sound output until this is dropped.
struct Watch(u64);

impl Drop for Watch {
    fn drop(&mut self) {
        sound::stop_watch(self.0);
    }
}

impl Sound {
    /// Asks the television. Blocks: for a worker. Every check of an ordinary play stands, only the
    /// profile's setting doesn't count. Keep refusals distinct from a service still starting.
    fn ask(offer: ReceiverOffer, token: u64, setting: Passthrough, read: fn() -> Link) -> Result<Sound, sound::WatchStart> {
        let forced = matches!(setting, Passthrough::Dts | Passthrough::DtsTrueHd);
        // An external provider can make a newer route available on an
        // older stack. A preference or a model alone never proves access.
        let request = receiver::request();
        let ready = route_ready();
        let pref = if setting == Passthrough::Dts { ReceiverAudio::HbrDts } else { ReceiverAudio::Hbr };
        let mut asked = Sound { pref, offer, forced, ..Sound::default() };
        asked.watch = Some(Watch(token));
        let output = match sound::start_watch(token) {
            sound::WatchStart::Active(output) => output,
            other => return Err(other),
        };
        asked.sample_request = request;
        asked.apply_probe(output, ready, read());
        Ok(asked)
    }

    fn apply_probe(&mut self, output: String, ready: bool, link: Link) {
        // An eARC provider must not change the legacy optical path.
        let arc = sound::arc_output(&output);
        if self.forced || (ready && arc) {
            self.offer = ReceiverOffer::DtsCoreAndHbr;
        }
        self.output_mismatch = arc && link.left_arc();
        self.link = if arc == matches!(link.output, Output::Arc | Output::ArcPending | Output::Earc) {
            link
        } else { Link::default() };
        self.hbr_ready = ready && self.offer.supports_hbr();
        self.hear(output);
    }

    /// The sound goes to `output` now.
    fn hear(&mut self, output: String) {
        use crate::route::receiver::{admit_from_watch, AdmissionGates};
        let gates = AdmissionGates {
            pref: self.pref,
            offer: self.offer,
            uri_engine: UriEngine::Off,
            feed_original_eligible: true,
            is_live: false,
            is_preview: false,
            direct_play_mode: receiver_mode(DirectPlayMode::Forced),
            quality: PlaybackQuality::Original,
            rate_permille: plx_playback_contract::RATE_NORMAL,
            hbr_ready: self.hbr_ready && self.link.ready(),
        };
        let previous = self.admission;
        (self.admission, _) = admit_from_watch(gates, &sound::WatchStart::Active(output.clone()));
        self.admission.truehd &= self.link.true_hd > 0;
        if self.forced || self.offer.supports_hbr() {
            self.admission.dts_core = false;
        }
        if self.output != output || previous != self.admission {
            crate::player::log(&format!("spool: receiver takes {:?} on {}", self.admission, output));
        }
        self.output = output;
    }

    /// The film's own copy, for as long as it plays.
    fn receiver(&self, plan: &Plan) -> crate::route::receiver::ReceiverState {
        use crate::route::receiver::{plan as receiver_plan, PlanInput, ReceiverState};
        if self.admission == plx_os::devcaps::ReceiverAdmission::NONE || plan.url.is_empty() {
            return ReceiverState::Off;
        }
        let (codec, channels, sample_rate, dts_extension) = plan.audio.as_ref()
            .map_or((plan.acodec.as_str(), 0, 0, false), |a| (a.codec.as_str(), a.channels, a.sample_rate, a.dts_extension));
        let plan = receiver_plan(PlanInput {
            pref: self.pref,
            offer: self.offer,
            hbr_admitted: self.admission.hbr && self.link.supports(codec, channels),
            output: Some(&self.output),
            feed_engine: true,
            direct_play: true,
            direct_play_mode: receiver_mode(plan.direct_play_mode),
            rate_permille: plx_playback_contract::RATE_NORMAL,
            codec,
            channels,
            sample_rate,
            dts_extension,
        });
        ReceiverState::Planned { plan, output: self.output.clone(), pref: self.pref, offer: self.offer, hbr_admitted: self.admission.hbr, watch_token: None }
    }
}

/// What the keeper heard of the sound output since the film was ordered, for that film.
static NEWS: Mutex<Vec<sound::WatchStatus>> = Mutex::new(Vec::new());

fn route_ready() -> bool {
    sound::earc_route_writable() && sound::kadp_feed_available()
}

fn news() -> std::sync::MutexGuard<'static, Vec<sound::WatchStatus>> {
    NEWS.lock().unwrap_or_else(|e| e.into_inner())
}

/// What became of the sound output, for the film that plays. A Spool film has no watch of its own.
pub fn receiver_news() -> sound::WatchStatus {
    if !crate::spool::on() {
        return sound::poll_watch();
    }
    let mut news = news();
    if news.is_empty() { sound::WatchStatus::Unchanged } else { news.remove(0) }
}

#[cfg(test)]
pub fn set_receiver_news_for_test(heard: sound::WatchStatus) {
    *news() = vec![heard];
}

/// A short check for this order, scoped to the current output watch.
struct StartCheck {
    // None asks only for Dolby Digital on a decode order.
    want: Option<(&'static str, i64)>,
    until: Instant,
    next: Option<Instant>,
    spell: receiver::Spell,
}

/// Menus can show cached evidence. Play and each new carrier need a fresh
/// answer, while an active film can only lose admission, never gain it.
pub struct SoundKeeper {
    setting: Option<Passthrough>,
    sound: Sound,
    asked: Option<Receiver<Result<Sound, sound::WatchStart>>>,
    offer: fn() -> ReceiverOffer,
    read: fn() -> Link,
    changed: bool,
    request: u32,
    published: Option<(receiver::Status, u32)>,
    retry: Option<(Instant, u8)>,
    reconnect_available: bool,
    // Previous success buys time for a fresh read, never permission to play.
    known: std::collections::HashMap<String, Link>,
    last_output: String,
    start_check: Option<StartCheck>,
}

impl Default for SoundKeeper {
    fn default() -> SoundKeeper {
        SoundKeeper { setting: None, sound: Sound::default(), asked: None, offer: sound::current_offer,
            read: receiver::read, changed: false, request: 0, published: None, retry: None, reconnect_available: false,
            known: Default::default(), last_output: String::new(), start_check: None }
    }
}

impl SoundKeeper {
    // A check begun on the menus may finish after Play takes the screen.
    // Finish it without initiating any probes during playback.
    fn accept_hbr_probe(&mut self) {
        let Some(rx) = &self.sound.pending_hbr else { return };
        let result = match rx.try_recv() {
            Err(TryRecvError::Empty) => return,
            result => result,
        };
        self.sound.pending_hbr = None;
        if let Ok((ready, link)) = result {
            self.sound.apply_probe(self.sound.output.clone(), ready, link);
        }
    }

    // The sound service and device can appear after the first probe.
    // Retry only from the menus, without blocking Play or replacing a live
    // output subscription. No permission changes or forced admission.
    fn retry_startup(&mut self, now: Instant) {
        let Some((due, left)) = self.retry else { return };
        if self.asked.is_some() { return; }
        self.accept_hbr_probe();
        if self.sound.pending_hbr.is_some() { return; }
        if left == 0 || (self.sound.watch.is_some() && (!sound::arc_output(&self.sound.output)
            || (self.sound.hbr_ready && self.sound.link.ready()))) {
            self.retry = None;
            return;
        }
        if now < due { return; }
        self.retry = Some((now + Duration::from_secs(3), left - 1));
        if self.sound.watch.is_none() {
            self.refresh();
            return;
        }
        self.probe();
    }

    fn probe(&mut self) {
        let (tell, answer) = sync_channel(1);
        let read = self.read;
        if plx_base::task::spawn_small("spool-hbr", move || {
            let _ = tell.send((route_ready(), read()));
        }) {
            self.sound.pending_hbr = Some(answer);
        }
    }

    /// Follow the viewer's setting while the menus are in front.
    pub fn follow(&mut self, setting: Passthrough) {
        if self.setting.replace(setting) == Some(setting) {
            let request = receiver::request();
            if (self.changed || request != self.request) && self.asked.is_none() {
                self.changed = false;
                if setting != Passthrough::Off {
                    self.retry = Some((Instant::now() + Duration::from_secs(1), 4));
                }
                self.request = request;
                self.refresh();
            }
            if self.retry.is_some() { self.retry_startup(Instant::now()); }
            return;
        }
        self.start_check = None;
        if setting == Passthrough::Off && self.sound.admission.hbr {
            self.sound.spell.note(Instant::now(), "pass-through off");
            self.withdraw(Instant::now());
        }
        crate::player::log(&format!("spool: passthrough {setting:?}"));
        self.changed = false;
        self.request = receiver::request();
        self.asked = None;
        self.retry = None;
        self.reconnect_available = setting != Passthrough::Off;
        match setting {
            Passthrough::Off => self.sound = Sound::default(),
            Passthrough::Auto | Passthrough::Dts | Passthrough::DtsTrueHd => {
                self.sound = Sound::default();
                self.retry = Some((Instant::now() + Duration::from_secs(1), 4));
                self.refresh();
            }
        }
    }

    /// The new subscription retires the previous one before its first answer.
    pub fn refresh(&mut self) {
        self.start_check = None;
        let Some(setting) = self.setting else { return };
        if setting == Passthrough::Off || self.asked.is_some() {
            return;
        }
        let (tell, answer) = sync_channel(1);
        // Taken here: of two askers the later one's watch stays.
        let (offer, token) = (self.offer, sound::next_watch_token());
        // An answer nobody waits for ends its watch by itself.
        let read = self.read;
        self.sound = Sound::default();
        if plx_base::task::spawn_small("spool-sound", move || drop(tell.send(Sound::ask(offer(), token, setting, read)))) {
            self.asked = Some(answer);
        }
    }

    /// A receiver may be replaced without changing the HDMI output name.
    pub fn prepare(&mut self, order: &spool_handoff::Order) {
        self.start_check = None;
        let track = super::super::silo::ordered_sound(order);
        let want = track.as_ref().and_then(|a| match plx_os::devcaps::audio_codec_id(&a.codec).as_ref() {
            "truehd" => Some(("truehd", a.channels)),
            "dts" if a.has_dts_extension() => Some(("dts", a.channels)),
            _ => None,
        });
        if order.local_audio && (order.stereo_only || want.is_none()) { return }
        if order.audio.iter().any(|a| {
            matches!(plx_os::devcaps::audio_codec_id(&a.codec).as_ref(), "dts" | "truehd")
                || a.channels > 2 && (plx_os::devcaps::is_pcm_codec(&a.codec) || a.codec == "aac")
        }) {
            // Even an unfinished menu query predates this order. A new
            // token supersedes its watch and its reply has no receiver.
            self.asked = None;
            self.changed = false;
            self.retry = None;
            self.refresh();
            let supported = self.known.get(&self.last_output).is_some_and(|link| {
                if order.local_audio { link.dolby_surround() }
                else { want.is_some_and(|(codec, width)| link.supports(codec, width)) }
            });
            if supported && self.asked.is_some() {
                self.start_check = Some(StartCheck {
                    want: if order.local_audio { None } else { want },
                    until: Instant::now() + receiver::WINDOW, next: None, spell: Default::default(),
                });
            }
        }
    }

    fn check_start(&mut self, now: Instant) {
        let Some(check) = self.start_check.as_mut() else { return };
        let local = check.want.is_none();
        let stage = if local { "decode" } else { "play" };
        let link = self.sound.link;
        let waiting = self.asked.is_some() || self.sound.pending_hbr.is_some();
        let changed = self.asked.is_none() && (self.sound.watch.is_none() || self.sound.output_mismatch
            || self.last_output != self.sound.output || link.left_arc());
        let ready = !waiting && check.want.map_or_else(
            || link.dolby_surround() && link.output != Output::ArcPending,
            |(codec, width)| self.sound.admission.hbr && link.supports(codec, width));
        if ready || changed || now >= check.until {
            if !ready && (changed || waiting) {
                check.spell.note(now, if link.left_arc() { link.reason(None) }
                    else if changed { "output changed or refused" } else { "late" });
            }
            if ready {
                check.spell.recovered(now, stage, if local { "Dolby Digital available" } else { "kept original" });
            } else {
                check.spell.finish(now, stage, if link.dolby_surround() { "Dolby Digital available" } else { "no confirmed surround" });
            }
            self.start_check = None;
            self.sound.pending_hbr = None;
            return
        }
        if waiting { return }
        if let Some(next) = check.next {
            if now >= next {
                check.next = None;
                self.probe();
            }
        } else {
            check.spell.note(now, if !local && !self.sound.hbr_ready { "route device" }
                else if local && link.ready() { "no Dolby Digital" }
                else { link.reason(check.want.map(|t| t.0)) });
            check.next = Some(now + receiver::RECHECK);
        }
    }

    /// Recheck after a seek or resume. An in-flight negative still counts.
    /// A positive sample started before this event cannot defer the next one.
    pub fn recheck_active(&mut self) {
        self.sound.sample_due = None;
    }

    /// Settings changes and receiver replacements need not change LG's
    /// output name. During HBR admission sample the link off the frame
    /// thread. Never open a second device or acquire a lease here.
    pub fn monitor(&mut self, now: Instant, ps: &PlaybackSession) {
        if !self.sound.admission.hbr || self.sound.watch.is_none() { return }
        let request = receiver::request();
        if self.sound.sample_request != request {
            self.sound.sample_request = request;
            self.changed = true;
            self.recheck_active();
        }
        let result = if let Some((deadline, rx)) = &self.sound.sample {
            match rx.try_recv() {
                Err(TryRecvError::Empty) if now < *deadline => return,
                Ok((link, _)) if link.left_arc() => Ok(link),
                _ if now >= *deadline => Err("late"),
                Ok((_, Some(problem))) => Err(problem),
                Ok((link, None)) if !matches!(link.output, Output::Unknown | Output::ArcPending) => Ok(link),
                _ => Err("unreadable"),
            }
        } else {
            if self.sound.sample_due.is_some_and(|due| now < due) { return }
            let (send, rx) = sync_channel(1);
            let read = self.read;
            if plx_base::task::spawn_small("spool-link", move || {
                let fresh = read();
                let _ = send.send((fresh, sound::route_failure()));
            }) {
                self.sound.sample_due = Some(now + Duration::from_secs(2));
                self.sound.sample = Some((now + Duration::from_millis(750), rx));
                return
            }
            Err("unreadable")
        };
        self.sound.sample = None;
        let track = ps.cur_audio.as_ref().and_then(|a| match plx_os::devcaps::audio_codec_id(&a.codec).as_ref() {
            "truehd" => Some((a.sid, "truehd", a.channels)),
            "dts" if a.dts_extension => Some((a.sid, "dts", a.channels)),
            _ => None,
        });
        if self.sound.loss.as_ref().is_some_and(|loss| loss.track != track) { self.sound.loss = None; }
        let reason = match result {
            Ok(link) if track.map_or_else(|| link.ready(), |(_, codec, width)| link.supports(codec, width)) => {
                if link != self.sound.link {
                    if self.sound.loss.is_none() {
                        self.sound.spell.note(now, "changed field");
                        self.sound.spell.finish(now, "playing", "kept original");
                    }
                    self.sound.link = link;
                    self.sound.admission.truehd &= link.true_hd > 0;
                }
                self.sound.loss = None;
                self.sound.spell.recovered(now, "playing", "kept original");
                return
            }
            Ok(link) => link.reason(track.map(|t| t.1)),
            Err(reason) => reason,
        };
        self.sound.spell.note(now, reason);
        match result {
            Ok(link) if link.left_arc() => return self.withdraw(now),
            Err("late" | "unreadable") => {}
            _ => {
                // Unknown samples are neutral. Only fresh negatives for this track count.
                let loss = self.sound.loss.get_or_insert(LinkLoss { track, since: now, negatives: 0 });
                loss.negatives += 1;
                if loss.negatives >= 3 && now.duration_since(loss.since) >= receiver::WINDOW {
                    return self.withdraw(now)
                }
            }
        }
        self.sound.sample_due = Some(now + receiver::RECHECK);
    }

    fn withdraw(&mut self, now: Instant) {
        self.sound.spell.finish(now, "playing", "withdrew carrier");
        self.sound.hbr_ready = false;
        self.sound.pending_hbr = None;
        self.sound.link = Link::default();
        self.sound.hear(self.sound.output.clone());
        self.changed = true;
        news().push(sound::WatchStatus::Disconnected);
    }

    fn disconnected(&mut self) {
        self.sound = Sound::default();
        if self.retry.is_none() && self.reconnect_available {
            self.reconnect_available = false;
            self.retry = Some((Instant::now() + Duration::from_secs(1), 1));
        }
    }

    /// Once a frame. Never waits.
    pub fn frame(&mut self) {
        self.poll();
        self.check_start(Instant::now());
        if !self.sound.output.is_empty() && self.last_output != self.sound.output {
            self.last_output.clone_from(&self.sound.output);
        }
        let status = receiver::Status { link: self.sound.link, device: self.sound.hbr_ready,
            dts_core: self.sound.admission.dts_core,
            checking: self.start_check.is_some() || self.asked.is_some() || self.sound.pending_hbr.is_some() };
        if self.published != Some((status, self.request)) {
            if !status.checking && self.sound.admission.hbr && status.link.ready() {
                self.known.insert(self.sound.output.clone(), status.link);
            }
            self.published = Some((status, self.request));
            receiver::publish(status, self.request);
        }
    }

    fn poll(&mut self) {
        use sound::WatchStatus;
        self.accept_hbr_probe();
        let mut heard = WatchStatus::Unchanged;
        if let Some(asked) = &self.asked {
            let answer = asked.try_recv();
            if matches!(answer, Err(TryRecvError::Empty)) { return }
            self.asked = None;
            heard = match answer {
                Ok(Ok(sound)) => {
                    self.sound = sound;
                    WatchStatus::Active(self.sound.output.clone())
                }
                Ok(Err(sound::WatchStart::Refused)) => {
                    // Starting a replacement retired the old subscription.
                    // An explicit refusal must also retire its admission.
                    self.sound = Sound::default();
                    self.retry = None;
                    WatchStatus::Refused
                }
                Ok(Err(_)) | Err(_) => {
                    self.disconnected();
                    WatchStatus::Disconnected
                }
            };
        }
        // The output may have changed while the worker was checking the
        // device. Drain the watch before Play can read its initial answer.
        if self.sound.watch.is_some() {
            let latest = sound::poll_watch();
            let reason = match &latest {
                WatchStatus::Active(output) if self.sound.output != *output => Some("output changed"),
                WatchStatus::Refused => Some("watch refused"),
                WatchStatus::Disconnected => Some("watch disconnected"),
                _ => None,
            };
            if let Some(reason) = reason.filter(|_| self.sound.admission.hbr) {
                let now = Instant::now();
                self.sound.spell.note(now, reason);
                self.sound.spell.finish(now, "playing", "withdrew carrier");
            }
            match &latest {
                WatchStatus::Unchanged => {}
                WatchStatus::Active(output) => {
                    if self.sound.output != *output {
                        self.sound.link = Link::default();
                        self.sound.sample = None;
                        self.sound.sample_due = None;
                        self.sound.hbr_ready = false;
                        self.sound.pending_hbr = None;
                        self.changed = true;
                    }
                    self.sound.hear(output.clone());
                }
                WatchStatus::Refused => {
                    self.sound = Sound::default();
                    self.retry = None;
                }
                WatchStatus::Disconnected => self.disconnected(),
            }
            if latest != WatchStatus::Unchanged { heard = latest; }
        }
        if heard != WatchStatus::Unchanged { news().push(heard); }
    }

    /// What an order is planned with: `caps`, and the receiver.
    pub fn caps(&self, caps: &plx_os::devcaps::Caps) -> plx_os::devcaps::Caps {
        let mut next = caps.clone().with_receiver_admission(self.sound.admission);
        next.receiver_link = (self.sound.offer.supports_hbr() || self.sound.link.dolby_surround()).then_some(self.sound.link);
        next
    }

    /// The requested mode survives even when no watch could be opened.
    fn forces(&self, codec: &str, dts_extension: bool) -> Option<&'static str> {
        match plx_os::devcaps::audio_codec_id(codec).as_ref() {
            _ if !matches!(self.setting, Some(Passthrough::Dts | Passthrough::DtsTrueHd)) => None,
            "dts" if dts_extension => Some("DTS-HD"),
            // Plain DTS has no eARC carrier here. It goes to the TV, where DTS Enabler
            // can pass it on (dts_restore_plus #112), so it is never refused.
            "truehd" if self.setting == Some(Passthrough::DtsTrueHd) => Some("TrueHD"),
            _ => None,
        }
    }

    /// A refused carrier can still have a confirmed Dolby Digital route.
    /// Keep only that evidence, never passthrough admission or a failed encoder.
    pub fn local_decode(&self, order: &spool_handoff::Order) -> Self {
        let mut local = Self::default();
        let link = self.sound.link;
        if order.local_audio && !order.stereo_only && link.dolby_surround()
            && super::super::silo::ordered_sound(order).is_some_and(|track| {
                let codec = plx_os::devcaps::audio_codec_id(&track.codec);
                codec == "truehd" || codec == "dts" && track.has_dts_extension()
            }) {
            local.sound.link = Link {
                output: link.output, pass_through: link.pass_through,
                ac3_51: link.ac3_51, ..Link::default()
            };
        }
        local
    }

    /// A working device alone cannot make core DTS a high-bitrate carrier.
    /// Even with a ready receiver, never start a substitute or decoded mix
    /// in place of a track whose passthrough the viewer required.
    pub fn missing_forced_carrier(&self, order: &spool_handoff::Order, plan: &Plan) -> bool {
        if order.local_audio || plan.url.is_empty() { return false }
        let Some(track) = super::super::silo::ordered_sound(order) else { return false };
        self.forces(&track.codec, track.has_dts_extension()).is_some()
            && (plan.audio.as_ref().is_none_or(|a| a.sid != track.id)
                || !self.sound.receiver(plan).plan().declares_hbr_carrier())
    }

    /// Check the requested track before the planner can substitute another one.
    /// A cold service gets a short nonblocking window, never an indefinite spinner.
    pub fn audio_start(&self, order: &spool_handoff::Order, elapsed_ms: u32) -> AudioStart {
        if self.start_check.is_some() && elapsed_ms < receiver::WINDOW.as_millis() as u32 {
            return AudioStart::Probing
        }
        if order.local_audio && !order.stereo_only && self.asked.is_some() && elapsed_ms < 500 {
            return AudioStart::Probing
        }
        if order.local_audio || matches!(self.setting, None | Some(Passthrough::Off)) {
            return AudioStart::Ready;
        }
        let Some(track) = super::super::silo::ordered_sound(order) else { return AudioStart::Ready };
        let force = self.forces(&track.codec, track.has_dts_extension()).is_some();
        if !force && !matches!(plx_os::devcaps::audio_codec_id(&track.codec).as_ref(), "dts" | "truehd")
            && !(track.codec == "aac" && track.channels == 6)
            && !plx_os::devcaps::downmix_pcm(&track.codec,track.channels,track.sampling_rate) {
            return AudioStart::Ready;
        }
        if (self.asked.is_some() || self.sound.pending_hbr.is_some()) && elapsed_ms < 500 {
            return AudioStart::Probing;
        }
        if force && (self.asked.is_some() || !self.sound.admission.hbr || !self.sound.link.supports(&track.codec, track.channels)) {
            return AudioStart::Unavailable
        }
        if self.forces(&track.codec, track.has_dts_extension()).is_some()
            && (!(1..=8).contains(&track.channels)
                || plx_os::devcaps::audio_codec_id(&track.codec) == "dts"
                    && (!track.has_dts_extension() || !matches!(track.sampling_rate, 48_000 | 96_000 | 192_000))) {
            return AudioStart::Unavailable
        }
        AudioStart::Ready
    }
}

fn sound_name(track: &spool_handoff::Audio) -> String {
    let profile = track.profile.to_ascii_uppercase();
    match plx_os::devcaps::audio_codec_id(&track.codec).as_ref() {
        "truehd" if track.atmos => "TrueHD Atmos".into(),
        "truehd" => "TrueHD".into(),
        "dts" if profile.contains("DTS:X") => "DTS:X".into(),
        "dts" if !profile.is_empty() && profile != "DTS" => "DTS-HD".into(),
        "dts" => "DTS".into(),
        "eac3" if track.atmos => "Dolby Digital Plus Atmos".into(),
        "eac3" => "Dolby Digital Plus".into(),
        "ac3" => "Dolby Digital".into(),
        other => other.to_ascii_uppercase(),
    }
}

fn layout(channels: u32) -> String {
    match channels { 1 => "mono".into(), 2 => "stereo".into(), 6 => "5.1".into(), 7 => "6.1".into(), 8 => "7.1".into(), n => format!("{n} channels") }
}

fn whole(track: &spool_handoff::Audio) -> bool {
    matches!(plx_os::devcaps::audio_codec_id(&track.codec).as_ref(), "truehd" | "flac" | "alac" | "pcm")
        || matches!(sound_name(track).as_str(), "DTS-HD" | "DTS:X")
}

/// What this play loses against its own file, in the viewer's words. A change
/// that loses nothing says nothing: a minimal layer in 8.1, or FLAC as PCM.
/// `start`: the film has just begun, so a track other than the order's is not
/// the viewer's choice.
pub fn quality_lost(ps: &PlaybackSession, order: &spool_handoff::Order, keeper: &SoundKeeper, start: bool) -> Option<String> {
    let lost = [order.picture_notice.clone(), picture_lost(order), sound_lost(ps, order, keeper, start)];
    let words = lost.into_iter().flatten().collect::<Vec<_>>().join("\n");
    (!words.is_empty()).then_some(words)
}

fn picture_lost(order: &spool_handoff::Order) -> Option<String> {
    use spool_handoff::Layer;
    if !order.local_p81 { return None }
    let layer = order.video.dolby_vision.as_ref().and_then(|d| d.layer);
    let nothing = layer == Some(Layer::Mel)
        || layer.is_none() && plx_base::fel::outcome() == plx_base::fel::Outcome::NoFullLayer;
    (!nothing).then(|| "Playing in Dolby Vision 8.1, without the full enhancement layer’s extra detail.".into())
}

fn sound_lost(ps: &PlaybackSession, order: &spool_handoff::Order, keeper: &SoundKeeper, start: bool) -> Option<String> {
    let playing = ps.cur_audio.as_ref()?;
    let track = |sid| order.audio.iter().find(|t| super::super::silo::audio_name(order, sid).as_deref() == Some(t.id.as_str()));
    let now = track(playing.sid)?;
    if start && !order.local_audio {
        if let Some(asked) = super::super::silo::ordered_sound(order).filter(|t| t.id != playing.sid).and_then(|t| track(t.id)) {
            if whole(asked) && !whole(now) || now.channels < asked.channels {
                return Some(format!("{} can’t play on this setup. You’re hearing {} in {}.", sound_name(asked), sound_name(now), layout(now.channels)))
            }
        }
    }
    if ps.receiver.plan().declares_hbr_carrier() { return None }
    let id = plx_os::devcaps::audio_codec_id(&now.codec);
    // "Decode on TV" is the viewer's own choice, and the menu says what it costs.
    if keeper.setting == Some(Passthrough::Off) && matches!(id.as_ref(), "truehd" | "dts") { return None }
    let core = || (id == "dts" && whole(now)).then(|| format!("{} is playing as standard DTS.", sound_name(now)));
    if ps.receiver.plan().is_passthrough() { return core() }
    if stream_surround(ps).is_some() {
        let target = "Dolby Digital";
        let rate = if matches!(now.sample_rate,44100|96000) {
            format!(", from {} kHz to 48 kHz",f64::from(now.sample_rate)/1000.0)
        } else { String::new() };
        let loss = if now.atmos { " without Atmos" } else if now.profile.to_ascii_lowercase().contains("dts:x") { " without DTS:X" } else { "" };
        return Some(format!("{} {} is playing as {target} 5.1{loss}{rate}.",sound_name(now),layout(now.channels)))
    }
    match stream_pcm(ps) {
        Some(Ok(pcm)) if now.channels > pcm.channels =>
            Some(format!("{} is playing in {}, not {}.", sound_name(now), layout(pcm.channels), layout(now.channels))),
        Some(Ok(pcm)) if now.sample_rate > pcm.sample_rate =>
            Some(format!("{} is playing at {} kHz, not {} kHz.", sound_name(now), f64::from(pcm.sample_rate) / 1000.0, f64::from(now.sample_rate) / 1000.0)),
        // Lossless in every channel, but the height objects have no PCM form.
        Some(Ok(pcm)) if now.atmos => Some(format!("{} is playing as {} without Atmos.", sound_name(now), layout(pcm.channels))),
        Some(_) => None,
        None => core(),
    }
}

fn begin_resolve(resume_ns: Option<i64>) -> u32 {
    let mut gen = 0;
    for fx in step_mailbox(MailboxInput::BeginResolve { is_preview: false, resume_ns }) {
        match fx {
            MailboxFx::RetirePlan(plan) => retire_abandoned_plan(plan),
            MailboxFx::Accepted { gen: accepted, .. } => gen = accepted,
            MailboxFx::DeliverLanding { .. } | MailboxFx::ResumeArmed(_) => {}
        }
    }
    gen
}

/// Shows the player connecting until an order comes.
pub fn await_order(ps: &mut PlaybackSession) {
    clear_play_verdict(ps);
    ps.resolve_failed = false;
    begin_resolve(None);
}

/// Starts the film of `plan` at `start_ns`. The engine of the film before it has been stopped.
/// `caps` are the television's own, without the receiver. False while a change of route is still
/// under way: ask again on a later frame.
pub fn play_order(
    ps: &mut PlaybackSession, meta: &mut plx_data::stores::metadata::MetadataStore,
    caps: std::sync::Arc<plx_os::devcaps::Caps>, sound: &SoundKeeper, mut plan: Plan, title: &str, sub: &str, start_ns: i64,
) -> bool {
    let Some(contract_revision) = begin_playback_request() else { return false };
    ps.finished = false;
    let request = crate::player::backend::LogicalRequestId::new(contract_revision);
    let origin = crate::player::report::AttemptOrigin::Fresh;
    ps.pending_metric_lifecycle.push(crate::player::backend::RequestLifecycle::Begin { request, origin: local_attempt_origin(origin) });
    ps.metric_request = Some(request);
    let trace_generation = crate::player::report::requested(ps, ServerId::UNSET, origin);
    let mut attempt = (*caps).clone();
    attempt.receiver_link = (sound.sound.offer.supports_hbr() || sound.sound.link.dolby_surround()).then_some(sound.sound.link);
    ps.begin_attempt(std::sync::Arc::new(attempt));
    if matches!(sound.setting, Some(Passthrough::Dts | Passthrough::DtsTrueHd)) {
        // The preference also applies to a later track pick when no
        // receiver was present at the start of this ordinary AC-3 film.
        ps.receiver.require_hbr(sound.setting == Some(Passthrough::DtsTrueHd));
    }
    ps.attempt_origin = local_attempt_origin(origin);
    // The picture, place and tracks of the film before would pass for this one's until it is open.
    ps.attempt_view = crate::player::attempt_view::AttemptView::EMPTY;
    // Nothing can be asked again on a server's account: a new order is the only retry there is.
    ps.request = None;
    ps.backend_policy = None;
    ps.requested_resume_ns = start_ns.max(0);
    // SAFETY: both are fixed C buffers, and the lengths are their own.
    unsafe {
        set_c(ps.title.as_mut_ptr(), ps.title.len(), title);
        set_c(ps.ctxline.as_mut_ptr(), ps.ctxline.len(), sub);
    }
    begin_track_selection(ps, None);
    ps.cur_enhancement = EnhancementOutcome::Off;
    ps.up_next = None;
    ps.queue = Vec::new();
    ps.pending_queue = None;
    ps.play_verdict = None;
    ps.pms_decline = None;
    ps.uri_recovery_pending = None;
    ps.jail_load_blocked = false;
    ps.native_start_refused = None;
    ps.engine_failure = None;
    ps.failure = None;
    ps.resolve_failed = false;
    ps.resolved_as_preview = false;
    meta.run(plx_data::stores::metadata::MetadataCmd::RetirePlayingItem);
    ps.requested_rate_permille = plx_playback_contract::RATE_NORMAL;
    crate::player::route_fx::reset_play_rate(ps);
    crate::player::route_fx::reset_audio_track(ps);
    crate::player::reset_subtitle();
    let rk = plan.playing.as_ref().map(|p| p.rk.clone()).unwrap_or_default();
    let gen = begin_resolve((start_ns > 0).then_some(start_ns));
    // What was heard before this is in the answer already.
    news().clear();
    plan.receiver_state = sound.sound.receiver(&plan);
    let landing = PlayLanding { gen, trace_generation, contract_revision, candidate_purpose: CandidatePurpose::NewCandidate, plan, rk };
    for fx in step_mailbox(MailboxInput::Publish { landing }) {
        if let MailboxFx::RetirePlan(plan) = fx {
            retire_abandoned_plan(plan);
        }
    }
    true
}

/// Says `message` on the screen in place of a film.
pub fn show_refusal(ps: &mut PlaybackSession, meta: &mut plx_data::stores::metadata::MetadataStore, message: &str) -> bool {
    let caps = ps.attempt_caps();
    play_order(ps, meta, caps, &SoundKeeper::default(), crate::route::silo::message(message), "", "", 0)
}

#[cfg(test)]
#[path = "decision_spool_tests.rs"]
mod tests;
