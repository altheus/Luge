//! What Spool's Stats for nerds is made of: one look at the player a second while the panel shows, and the stalls,
//! which are counted from the start of the film, open or not. The words are `player_hud::web_stats`.
use plx_appkit::player_hud::web_stats::{self, Facts, Row, Sound, Vision};
use plx_data::metadata::{DvPresentation, MetadataView};
use plx_machine::machine::Measure;
use plx_media::player::adapter::PlayerAdapter;
use plx_media::player::{Diag, PlaybackState};
use plx_media::route::{self, PlaybackSession};
use plx_media::spool::About;
use plx_playback_contract::feed::ReceiverAudioPlan;
use plx_ui::Painter;
use std::cell::Cell;
mod signal;
#[cfg(test)]
mod video_signal_tests;
use std::collections::VecDeque;
use std::sync::Arc;

const EVERY_MS: u32 = 1_000;
/// How long the speed is measured over, and the least that says anything of the link.
const WINDOW_MS: u32 = 20_000;
const LEAST_MS: u32 = 4_000;

/// Times the picture stopped to wait for more film. A start, a seek and the viewer's own pause don't count.
#[derive(Default)]
struct Stalls {
    count: u32,
    ms: u32,
    since: Option<u32>,
    /// The picture has moved since the start or the last seek.
    moved: bool,
}

impl Stalls {
    fn frame(&mut self, state: PlaybackState, waits: bool, paused: bool, now: u32) {
        let stalled = waits && self.moved && !paused && state != PlaybackState::Seeking;
        match (stalled, self.since) {
            (true, None) => {
                self.count += 1;
                self.since = Some(now);
            }
            (false, Some(since)) => {
                self.ms += now.wrapping_sub(since);
                self.since = None;
            }
            _ => {}
        }
        match state {
            PlaybackState::Playing => self.moved = true,
            PlaybackState::Buffering | PlaybackState::Paused if waits || paused => {}
            _ => self.moved = false,
        }
    }

    fn so_far(&self, now: u32) -> (u32, u32) {
        (self.count, self.ms + self.since.map_or(0, |since| now.wrapping_sub(since)))
    }
}

/// How fast the film comes, from the bytes that came.
#[derive(Default)]
struct Arrival(VecDeque<(u32, i64)>);

impl Arrival {
    fn sample(&mut self, now: u32, bytes: i64) {
        if self.0.back().is_some_and(|(_, last)| bytes < *last) {
            self.0.clear();
        }
        self.0.push_back((now, bytes));
        while self.0.len() > 2 && now.wrapping_sub(self.0[0].0) > WINDOW_MS {
            self.0.pop_front();
        }
    }

    fn kbps(&self) -> Option<i64> {
        let (&(from, first), &(to, last)) = (self.0.front()?, self.0.back()?);
        let ms = to.wrapping_sub(from);
        (ms >= LEAST_MS).then(|| (last - first) * 8 / i64::from(ms))
    }
}

#[derive(Default)]
pub(crate) struct Stats {
    film: Option<Arc<About>>,
    signal: signal::Panel,
    video: bool,
    stalls: Stalls,
    arrival: Arrival,
    shown: bool,
    next: u32,
    rows: Vec<Vec<Row>>,
    timed: Option<plx_base::diag::timing::Ticket>,
    /// Measured at the first draw of the rows.
    place: Cell<Option<web_stats::Layout>>,
}

pub(super) fn vision(ps: &PlaybackSession) -> Vision {
    let dovi = route::stream_dovi(ps);
    declared_vision(dovi, route::stream_dv_presentation(ps), ps.readout().raw().load.parser_paired)
}

fn declared_vision(dovi: plx_data::metadata::Dovi, declared: DvPresentation, paired: bool) -> Vision {
    if !dovi.present {
        return Vision::Whole;
    }
    match declared {
        DvPresentation::Declare(d) if dovi.profile == 7 && dovi.el_present && d.profile_id == 7 && paired => Vision::BothLayers,
        DvPresentation::Declare(d) if dovi.profile == 7 && dovi.el_present && d.profile_id == 8 => Vision::WithoutEnhancement,
        DvPresentation::Declare(_) => Vision::Whole,
        DvPresentation::NotDv | DvPresentation::Refuse(_) => Vision::BaseOnly,
    }
}

/// `profile`: what the file calls its track.
fn sound(plan: &ReceiverAudioPlan, payload: u8, profile: &str) -> Sound {
    match (plan, payload) {
        (_, 0) => Sound::None,
        (ReceiverAudioPlan::DtsCore { .. }, _) if !matches!(profile.trim().to_lowercase().as_str(), "" | "dts") => Sound::CoreToTheAmp,
        (ReceiverAudioPlan::DtsCore { .. } | ReceiverAudioPlan::HbrDts { .. } | ReceiverAudioPlan::HbrTrueHd { .. }, _) => Sound::ToTheAmp,
        (ReceiverAudioPlan::Standard, 5) => Sound::Decoded,
        (ReceiverAudioPlan::Standard, _) => Sound::AsItIs,
    }
}

impl Stats {
    pub(super) fn clear_signal(&mut self) {
        self.signal.clear();
        if self.video {
            self.video = false;
            self.rows.clear();
            self.timed = None;
            self.place.set(None);
        }
    }

    /// Every frame. True when the panel changed.
    pub(crate) fn update(&mut self, ps: &PlaybackSession, pa: &PlayerAdapter, meta: MetadataView<'_>, on: bool, paused: bool, now: u32) -> bool {
        let film = plx_media::spool::about();
        let replaced = match (&self.film, &film) {
            (Some(old), Some(new)) => !Arc::ptr_eq(old, new),
            (None, None) => false,
            _ => true,
        };
        if replaced {
            *self = Stats { film, ..Stats::default() };
        }
        let state = plx_media::player::state(ps);
        let stalled = plx_media::player::rebuffering(ps) == Some(true);
        self.stalls.frame(state, stalled, paused, now);
        let video = on && super::diagnostics::signal_enabled();
        let opened = on && (!self.shown || self.video != video);
        if self.video && !video { self.clear_signal(); }
        self.video = video;
        self.shown = on;
        let revoked = self.timed.is_some_and(|ticket| !on || video || !ticket.live());
        if revoked {
            self.timed = None;
            self.rows.clear();
            self.place.set(None);
        }
        if !on { return false }
        let snapshot = if video {
            self.signal.frame(ps, pa, paused || stalled || state != PlaybackState::Playing)
        } else { None };
        if opened || revoked {
            self.arrival = Arrival::default();
        } else if (now.wrapping_sub(self.next) as i32) < 0 && !self.signal.dirty() {
            return false;
        }
        self.next = now.wrapping_add(EVERY_MS);
        let d = plx_media::player::diag(ps, pa);
        let mut rows = if video {
            self.signal.rows(self.film.as_deref(), snapshot, &d)
        } else {
            self.arrival.sample(now, d.net_rx);
            self.look(ps, meta, &d, now)
        };
        self.timed = None;
        if !video {
            if let Some(ticket) = self.film.as_deref().and_then(About::timing) {
                if let Some(report) = ticket.report() {
                    rows.push(report);
                    self.timed = Some(ticket);
                }
            }
        }
        let changed = rows != self.rows;
        if changed {
            self.rows = rows;
            self.place.set(None);
        }
        changed || opened
    }

    fn look(&self, ps: &PlaybackSession, meta: MetadataView<'_>, d: &Diag, now: u32) -> Vec<Vec<Row>> {
        let sound_track = route::cur_audio_sid(ps);
        let about = self.film.as_deref();
        let subtitle = usize::try_from(plx_media::player::desired_sub_idx()).ok().and_then(|i| meta.playing()?.subs.get(i));
        web_stats::rows(&Facts {
            about,
            sound_track,
            subtitles: subtitle.map_or_else(String::new, |s| web_stats::subtitle(&s.lang, &s.title, &web_stats::subtitle_detail(&s.codec, s.sdh, s.forced))),
            vision: vision(ps),
            sound: sound(&route::receiver_plan(ps), d.load_a, about.and_then(|t| t.sound(sound_track)).map_or("", |a| a.profile.as_str())),
            buffer_ms: d.playable_buffer_ms,
            arriving_kbps: self.arrival.kbps(),
            stalls: self.stalls.so_far(now),
        })
    }

    pub(crate) fn draw(&self, measure: &dyn Measure) {
        if !self.shown || self.rows.is_empty() || self.timed.is_some_and(|ticket| !ticket.live()) {
            return;
        }
        let place = self.place.get().unwrap_or_else(|| web_stats::place(&self.rows, measure));
        self.place.set(Some(place));
        web_stats::draw(Painter::root(), place, &self.rows);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn order() -> About {
        let spool_handoff::Command::Play { order } = serde_json::from_str(include_str!("../../../../handoff/examples/order.json")).unwrap() else {
            panic!("the example is a film");
        };
        plx_media::spool::about_of(&order)
    }

    fn value(groups: &[Vec<Row>], name: &str) -> Option<String> {
        groups.iter().flatten().find(|(n, _)| *n == name).map(|(_, v)| v.clone())
    }

    #[test]
    fn a_blu_ray_film_in_plain_words() {
        let about = order();
        let f = Facts { about: Some(&about), sound_track: 1, vision: Vision::BothLayers, sound: Sound::ToTheAmp, buffer_ms: Some(12_340), arriving_kbps: Some(82_400), ..Facts::default() };
        let got = web_stats::rows(&f);
        for (name, want) in [
            ("Video", "HEVC"),
            ("Picture", "3840 × 2160 · 23.976 fps"),
            ("Range", "Dolby Vision Profile 7.6 · Level 6"),
            ("Layers", "Base picture (HDR10) + full enhancement layer (FEL) + dynamic metadata (RPU)"),
            ("Audio", "Dolby TrueHD + Dolby Atmos"),
            ("", "7.1 · 48 kHz"),
            ("Output", "Sent as it is, to the amp"),
            ("Subtitles", "Off"),
            ("File", "MKV · 72.0 GB · 80.0 Mbps average"),
            ("Route", "Direct play, file untouched · main server"),
            ("On the TV", "Plays with its enhancement layer"),
            ("Buffer", "12.3 s ahead"),
            ("Arriving", "82.4 Mbps"),
            ("Stalls", "None"),
        ] {
            assert_eq!(value(&got, name).as_deref(), Some(want), "{name}");
        }
    }

    #[test]
    fn a_stall_is_a_stop_nobody_asked_for() {
        use PlaybackState::{Buffering, Paused, Playing, Seeking};
        let mut s = Stalls::default();
        s.frame(Buffering, true, false, 0);
        assert_eq!(s.so_far(500), (0, 0), "a start");
        s.frame(Playing, false, false, 1_000);
        s.frame(Buffering, true, false, 2_000);
        assert_eq!(s.so_far(2_500), (1, 500));
        s.frame(Playing, false, false, 3_000);
        s.frame(Seeking, false, false, 4_000);
        s.frame(Buffering, true, false, 4_100);
        s.frame(Playing, false, false, 5_000);
        assert_eq!(s.so_far(5_000), (1, 1_000), "a seek");
        s.frame(Paused, true, true, 6_000);
        assert_eq!(s.so_far(9_000), (1, 1_000), "a pause");
    }

    #[test]
    fn the_speed_is_the_bytes_of_the_last_twenty_seconds() {
        let mut a = Arrival::default();
        a.sample(0, 0);
        a.sample(3_000, 3_000_000);
        assert_eq!(a.kbps(), None);
        a.sample(4_000, 4_000_000);
        assert_eq!(a.kbps(), Some(8_000));
        for s in 5..60 {
            a.sample(s * 1_000, 4_000_000);
        }
        assert_eq!(a.kbps(), Some(0));
        a.sample(60_000, 10);
        assert_eq!(a.kbps(), None, "another file");
    }

    #[test]
    fn the_original_sound_is_not_called_a_conversion() {
        let output = String::new;
        assert_eq!(sound(&ReceiverAudioPlan::HbrDts { output: output() }, 2, "DTS-HD MA"), Sound::ToTheAmp);
        assert_eq!(sound(&ReceiverAudioPlan::DtsCore { output: output() }, 5, "DTS-HD MA"), Sound::CoreToTheAmp);
        assert_eq!(sound(&ReceiverAudioPlan::DtsCore { output: output() }, 5, ""), Sound::ToTheAmp);
        assert_eq!(sound(&ReceiverAudioPlan::Standard, 5, "LC"), Sound::Decoded);
        assert_eq!(sound(&ReceiverAudioPlan::Standard, 2, ""), Sound::AsItIs);
    }
}

#[test]
fn p7load_stats_follow_the_presented_profile_and_observed_pair() {
    use plx_data::metadata::{Dovi,DolbyHdrInfo};
    let dovi=Dovi { present:true, profile:7, el_present:true, bl_compat:6, ..Dovi::NONE };
    let declare=|profile_id|DvPresentation::Declare(DolbyHdrInfo {
        profile_id, track_type:"single", encryption_type:"clear",
    });
    assert_eq!(declared_vision(dovi,declare(8),false), Vision::WithoutEnhancement);
    assert_eq!(declared_vision(dovi,declare(8),true), Vision::WithoutEnhancement);
    assert_eq!(declared_vision(dovi,declare(7),false), Vision::Whole);
    assert_eq!(declared_vision(dovi,declare(7),true), Vision::BothLayers);
    assert_eq!(declared_vision(dovi,DvPresentation::NotDv,true), Vision::BaseOnly);
}
