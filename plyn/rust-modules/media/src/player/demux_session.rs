//! The caption half of the physical demux worker's session. The clock, the adaptive actuator, the
//! callback observer and the effect sink are the Feed's own (`plx_play_feed::demux_clock`); what
//! stays here is what touches media's common stores: the cue and ASS inventory behind
//! `DemuxSubtitle` ([`PlayerDemuxSubtitle`]) and the two functions the Feed's session takes as its
//! media hooks, the telemetry class a demux fault is latched as ([`demux_exit_latch`]) and the
//! common `SHARED.track_names` write ([`replace_track_names`]). The application composes them into
//! the session the adapter captures per attempt ([`super::adapter::DemuxSessionProvider`]).
//! Construction captures no globals.

use super::SHARED;
use plx_playback_contract::demux::{DemuxFault, DemuxObserver, DemuxSubtitle};
use plx_playback_contract::subtitle::{DecodeKind, Manifest, RawCue, TrackInfo};
use plx_playback_contract::tracks::TrackNames;
use plx_telemetry::telemetry::classes::DemuxExitClass;
use std::sync::Arc;
use std::sync::atomic::Ordering;

/// The session of one demux attempt over the real Feed, as the host tests capture it: what the
/// application composes (`plx_media::player::adapter::DemuxSessionProvider`), with this module's
/// own hooks. Safe on the main thread: pause cursors and the native clock are sampled only after the
/// worker explicitly begins a lane.
#[cfg(test)]
pub fn capture(attempt: plx_playback_contract::AttemptId, native_epoch: u32)
    -> Box<dyn plx_playback_contract::demux::DemuxSession> {
    use plx_play_feed::demux_clock::{DemuxMediaHooks, FeedDemuxSession};
    FeedDemuxSession::capture(
        attempt, native_epoch,
        DemuxMediaHooks { exit_latch: demux_exit_latch, replace_track_names },
        PlayerDemuxSubtitle::new)
}

/// The caption half of a demux attempt's session: the cue and ASS inventory the demuxer's subtitle
/// tracks feed, addressed through the session's observer.
pub struct PlayerDemuxSubtitle {
    observer: Arc<dyn DemuxObserver>,
    subtitle_tracks: Option<super::subtitle_cue::SideTracks>,
    original: Option<crate::spool::EmbeddedOrder>,
    subtitle_indices: Vec<i32>,
    bitmap_generation: Option<u64>,
    /// Where a remux's one carried track belongs: the film's own track number and the display base
    /// its cues move by. `(0, 0)` for a stream that is the film itself.
    placement: (i32, i64),
}

impl PlayerDemuxSubtitle {
    pub fn new(observer: Arc<dyn DemuxObserver>) -> Self {
        Self {
            observer,
            original: None,
            subtitle_tracks: None, subtitle_indices: Vec::new(),
            bitmap_generation: None,
            placement: (0, 0),
        }
    }
}

impl DemuxSubtitle for PlayerDemuxSubtitle {
    fn plan(&mut self, tracks: &[TrackInfo]) -> Vec<DecodeKind> {
        let presentation = super::subtitle_cue::SideTracks::new(tracks);
        let plan = presentation.decode_plan();
        self.subtitle_indices = tracks.iter().map(|track| track.stream_index).collect();
        self.subtitle_tracks = Some(presentation);
        let mut generation = None;
        self.observer.with_active(&mut || generation = Some(SHARED.bitmap_generation.load(Ordering::Acquire)));
        self.bitmap_generation = generation;
        self.original = crate::spool::embedded_order().filter(|_| {
            let mut seen = std::collections::BTreeSet::new();
            tracks.iter().all(|t| t.stream_index >= 0 && seen.insert(t.stream_index))
        });
        self.placement = (0, 0);
        plan
    }

    fn plan_carried(&mut self, track: &TrackInfo, ordinal: i32, display_base_ns: i64) -> Vec<DecodeKind> {
        let plan = self.plan(std::slice::from_ref(track));
        self.original = None; // Even a carried ordinal zero is not the original file.
        self.placement = (ordinal, display_base_ns);
        plan
    }

    fn max_header_bytes(&self) -> usize { super::ass_source::MAX_HEADER_BYTES }

    fn begin_sources(&mut self, media_key: &str, manifest: Manifest) -> Option<u64> {
        let tracks = self.subtitle_tracks.as_ref()?;
        let inventory = super::subtitle_cue::source_inventory(media_key, tracks.kinds(), self.placement.0, manifest);
        let owner = self.original.as_ref().map(|order| super::ass_source::Original {
            order: order.clone(), observer: self.observer.clone(),
            indices: Arc::from(self.subtitle_indices.as_slice()),
        });
        loop {
            let candidate = super::ass_source::prepare_begin(&inventory, owner.clone());
            let mut prepared = Some(candidate);
            let mut committed = None;
            // `commit_prepared` consumes the candidate, so the `FnMut` closure takes it out once.
            if !self.observer.with_active(&mut || {
                committed = prepared.take().map(super::ass_source::commit_prepared);
            }) {
                return None;
            }
            match committed {
                Some(Ok((generation, old))) => {
                    drop(old); // retired fonts and event maps are released outside NativeGate
                    return Some(generation);
                }
                Some(Err(stale)) => {
                    drop(stale); // release candidate events outside NativeGate
                    continue; // a concurrent cue or style change: rebase the inventory
                }
                None => return None,
            }
        }
    }

    fn record_tracks(&self) {
        let Some(tracks) = self.subtitle_tracks.as_ref() else { return; };
        if self.subtitle_indices.is_empty() { return; }
        let desc: Vec<String> = self.subtitle_indices.iter().zip(tracks.kinds()).map(|(index, kind)| {
            let name = match kind {
                super::subtitle_cue::PresentationTrack::Ass => "ass",
                super::subtitle_cue::PresentationTrack::Text(super::text_ass::TextDialect::MovText) => "mov_text",
                super::subtitle_cue::PresentationTrack::Text(_) => "text",
                super::subtitle_cue::PresentationTrack::Bitmap => "image",
            };
            format!("#{index}:{name}")
        }).collect();
        super::log(&format!("ff: sub tracks=[{}] selected={}", desc.join(","), super::desired_sub_idx()));
    }

    fn selected_track(&self) -> i32 { super::desired_sub_idx() }
    fn seek_text_tracks(&self, generation: u64) -> [i32; 2] {
        if self.original.is_none() { return [-1; 2] }
        [self.selected_track(), super::secondary::seek_track(generation).unwrap_or(-1)]
    }
    fn bitmap_budget(&self) -> usize { super::SUB_BITMAP_BUDGET }

    fn emit(&mut self, generation: u64, raw: RawCue) {
        let Some(retention) = self.observer.caption_retention() else { return; };
        let Some(tracks) = self.subtitle_tracks.as_ref() else { return; };
        let Some(bitmap_generation) = self.bitmap_generation else { return; };
        let (first_track, base_ns) = self.placement;
        let cue = tracks.decode(raw).renumbered(first_track).shifted(base_ns);
        cue.push_addressed(generation, bitmap_generation, retention);
    }

    fn seek(&mut self, generation: u64) {
        super::ass_source::seek(generation);
    }
}

/// Publish container-reported track names into the common store and hand back what it held (the
/// caller drops it after the native barrier and this lock are released: old container strings may
/// own large allocations). The one common write a demux effect makes.
pub fn replace_track_names(names: TrackNames) -> TrackNames {
    let mut slot = SHARED.track_names_lenient();
    let previous = std::mem::replace(&mut *slot, names);
    SHARED.track_names_stamp.fetch_add(1, Ordering::Release);
    previous
}

/// The byte the demuxer's exit latch stores for a fault.
pub fn demux_exit_latch(fault: DemuxFault) -> u8 { demux_exit_class(fault).latch() }

fn demux_exit_class(fault: DemuxFault) -> DemuxExitClass {
    match fault {
        DemuxFault::HttpsReserveFailed => DemuxExitClass::HttpsReserveFailed,
        DemuxFault::HttpsOpenFailed => DemuxExitClass::HttpsOpenFailed,
        DemuxFault::HttpOpenFailed => DemuxExitClass::HttpOpenFailed,
        DemuxFault::OpenInputFailed => DemuxExitClass::OpenInputFailed,
        DemuxFault::FindStreamInfoFailed => DemuxExitClass::FindStreamInfoFailed,
        DemuxFault::NoVideoStream => DemuxExitClass::NoVideoStream,
        DemuxFault::NoFraming => DemuxExitClass::NoFraming,
        DemuxFault::LoadMismatch => DemuxExitClass::LoadMismatch,
        DemuxFault::NoAudioAu => DemuxExitClass::NoAudioAu,
        DemuxFault::NoUsableVideo => DemuxExitClass::NoUsableVideo,
        DemuxFault::DtsCoreMissing => DemuxExitClass::DtsCoreMissing,
        DemuxFault::HlsFailed => DemuxExitClass::HlsFailed,
        DemuxFault::HlsNotReady => DemuxExitClass::HlsNotReady,
        DemuxFault::DemuxPanicked => DemuxExitClass::DemuxPanicked,
        DemuxFault::NoAccessUnits => DemuxExitClass::NoAccessUnits,
        DemuxFault::ReceiverPackRefused => DemuxExitClass::ReceiverPackRefused,
        DemuxFault::ReceiverLeaseRefused => DemuxExitClass::ReceiverLeaseRefused,
        DemuxFault::ReceiverSeamUnavailable => DemuxExitClass::ReceiverSeamUnavailable,
        DemuxFault::SeekUnavailable => DemuxExitClass::SeekUnavailable,
        DemuxFault::Other => DemuxExitClass::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use plx_play_feed::shared::FEED_SHARED;
    use plx_playback_contract::AttemptId;
    use plx_playback_contract::subtitle::{BitmapDisplay, IndexedRect};

    struct ResetSession;
    impl Drop for ResetSession {
        fn drop(&mut self) { crate::player::reset_session_for_test(); }
    }

    #[test]
    fn mixed_busy_demux_is_pending_without_waiting_for_conversion() {
        let _serial = plx_base::testlock::serial();
        let _reset = ResetSession;
        crate::player::reset_session_for_test();
        // Keep the lock until the query returns. The long timeout only
        // bounds a regression, it is not a frame-time estimate.
        let busy = crate::player::SHARED.ass_sources.lock().unwrap_or_else(|e| e.into_inner());
        let (send, receive) = std::sync::mpsc::channel();
        let reader = std::thread::spawn(move || {
            let result = crate::player::ass_source::mixed_source(
                &crate::spool::EmbeddedOrder::default(), 0, 0, AttemptId::new(9, 2));
            let _ = send.send(result);
        });
        let result = receive.recv_timeout(std::time::Duration::from_secs(2));
        drop(busy);
        reader.join().unwrap();
        assert_eq!(result, Ok(Ok(None)));
    }

    #[test]
    fn embedded_upper_uses_the_verified_cache_for_both_primary_kinds() {
        use crate::{player::{ass_source, secondary, sidecar}, route, spool};
        use spool_handoff::{EmbeddedPrimary, Secret, SubtitleSource};
        let _serial = plx_base::testlock::serial();
        let _reset = ResetSession;
        crate::player::reset_session_for_test();
        let spool_handoff::Command::Play { mut order } =
            serde_json::from_str(include_str!("../../../../../handoff/examples/order.json")).unwrap()
        else { panic!("expected play") };
        order.media.url = Secret("fixture".into());
        let mut linked = order.subtitles[1].clone();
        linked.id = "s3".into();
        order.subtitles.push(linked);
        for i in 0..2 {
            order.subtitles[i].source = SubtitleSource::File { ordinal: i as _ };
            order.subtitles[i].codec = "subrip".into();
        }
        order.embedded_primaries = vec![
            EmbeddedPrimary { id: "s1".into(), stream_index: 4 },
            EmbeddedPrimary { id: "s2".into(), stream_index: 7 },
        ];
        order.embedded_secondaries = vec!["s2".into()];
        order.secondary_candidates = vec!["s3".into()];
        spool::open(&order);
        let epoch = FEED_SHARED.begin_native_session().unwrap();
        let address = route::RouteStartAttempt::fixture();
        let mut session = capture(address.contract_id(), epoch);
        let sub = session.subtitle();
        let track = |stream_index, codec: &str| TrackInfo {
            stream_index, codec_name: codec.into(), language: None,
        };
        let manifest = || Manifest { headers: vec![None; 2], fonts: vec![], font_bytes: 0 };
        let key = plx_plex::plex::StreamUrl::parse(spool::FILM_URL).to_url();
        let mut ps = route::PlaybackSession::default();
        ps.begin_attempt_view(address, crate::player::attempt_view::Backend::Feed);
        route::commit_subtitle_selection(&mut ps, 0, 10_001, true);
        let offered = |primary| spool::secondary_choices(&ps, primary).unwrap().rows
            .into_iter().map(|r| r.stream_id).collect::<Vec<_>>();
        for (index, codec) in [(6, "subrip"), (7, "webvtt"), (7, "ass"), (7, "hdmv_pgs_subtitle")] {
            let _ = sub.plan(&[track(4, "subrip"), track(index, codec)]);
            sub.begin_sources(&key, manifest()).unwrap();
            assert_eq!(offered(10_001), [10_003], "the linked alternative survives");
            assert!(!spool::choose_secondary(&ps, &order.id, 10_001, Some(10_002)));
            assert_eq!(crate::player::desired_sub_idx(), 0);
        }
        let _ = sub.plan(&[track(4, "subrip"), track(7, "subrip")]);
        let generation = sub.begin_sources(&key, manifest()).unwrap();
        assert_eq!(offered(10_001), [10_002, 10_003]);
        assert!(!spool::choose_secondary(&ps, &order.id, 10_001, Some(10_001)));
        let read = |ps: &route::PlaybackSession| {
            secondary::upper_probe(ps, spool::embedded_order().unwrap(), 1, 7).unwrap().1.unwrap()
        };
        let before = read(&ps);
        ass_source::push_text(generation, 1, 1_003_000_000, 2_007_000_000, "Upper", 13,
            plx_playback_contract::subtitle::CaptionRetention { playhead_ns: None, seek_target_ns: None });
        let input = read(&ps);
        assert_eq!(input.id, before.id);
        assert_ne!(input.revision, before.revision);
        let crate::player::ass::Content::Embedded { events, .. } = &input.content else { panic!() };
        assert_eq!((events.first().unwrap().start_ms, events.first().unwrap().end_ms()), (1003, 2007));

        // Queue with the source store held, then commit up to the worker boundary.
        // This takes the real authorized path without a link or a native thread.
        let restore = |ps: &route::PlaybackSession, primary, name: &str| {
            let held = crate::player::SHARED.ass_sources.lock().unwrap_or_else(|e| e.into_inner());
            let ok = spool::ordered_secondary(ps, &order, primary, Some(name), Some("s2"));
            drop(held);
            assert!(ok && secondary::restoring());
            assert_eq!(secondary::retry_for_test(ps, &order.id, primary), Some(10_002));
            let original = secondary::adjustment(ps, &order.id, primary).unwrap();
            let edited = secondary::adjust(ps, &order.id, primary, original, 400, original.style).unwrap();
            assert_eq!(edited.delay_ms, 400);
            edited
        };
        let mut stale = order.clone();
        stale.embedded_primaries[1].stream_index = 6;
        assert!(!spool::ordered_secondary(&ps, &stale, 10_001, Some("s1"), Some("s2")));
        stale = order.clone();
        stale.embedded_secondaries.clear();
        assert!(!spool::ordered_secondary(&ps, &stale, 10_001, Some("s1"), Some("s2")));
        let old = restore(&ps, 10_001, "s1");
        assert!(!sidecar::selected() && crate::player::desired_sub_idx() == 0);
        sub.seek(generation);
        assert_ne!(input.id, read(&ps).id);
        assert_eq!(secondary::adjustment(&ps, &order.id, 10_001), Some(old));
        assert!(spool::choose_secondary(&ps, &order.id, 10_001, None));
        assert!(secondary::selected(&order.id, 10_001).is_none());
        assert!(secondary::adjust(&ps, &order.id, 10_001, old, 0, old.style).is_none());

        route::commit_subtitle_selection(&mut ps, -1, 10_003, true);
        sidecar::linked_for_pair_test(&order.id, 10_003);
        let menu = spool::secondary_choices(&ps, 10_003).unwrap();
        assert_eq!(menu.rows.len(), 1);
        assert_eq!(menu.rows[0].stream_id, 10_002);
        let fresh = restore(&ps, 10_003, "s3");
        assert_ne!(fresh.generation, old.generation);
        let linked_input = read(&ps);
        sub.seek(generation);
        let sought = read(&ps);
        assert_ne!(linked_input.id, sought.id);
        ass_source::push_text(generation, 1, 74_000_000_000, 75_000_000_000, "New", 14,
            plx_playback_contract::subtitle::CaptionRetention {
                playhead_ns: Some(44_000_000_000), seek_target_ns: Some(74_000_000_000),
            });
        let latest = read(&ps);
        assert_eq!(latest.id, sought.id);
        assert!(latest.revision > sought.revision);
        assert_eq!(secondary::adjustment(&ps, &order.id, 10_003), Some(fresh));
        assert!(sidecar::selected() && route::cur_sub_sid(&ps) == 10_003);
        assert!(!spool::choose_secondary(&ps, &order.id, 10_003, Some(10_001)));
        spool::temporary_subtitle(&order.id, true);
        assert!(secondary::adjustment(&ps, &order.id, 10_003).is_none());
        spool::temporary_subtitle(&order.id, false);
        ps.begin_attempt_view(address, crate::player::attempt_view::Backend::Uri);
        assert!(spool::secondary_choices(&ps, 10_003).is_none());
        ps.begin_attempt_view(address, crate::player::attempt_view::Backend::Feed);
        sub.begin_sources(&key, manifest()).unwrap();
        assert!(secondary::primary_failed(&ps, &order.id, 10_003));
        spool::open(&order);
        assert!(secondary::selected(&order.id, 10_003).is_none());
        assert!(spool::secondary_choices(&ps, 10_003).is_none());
        let _ = sub.plan(&[track(4, "subrip"), track(7, "subrip")]);
        sub.begin_sources(&key, manifest()).unwrap();
        let replacement = read(&ps);
        let crate::player::ass::Content::Embedded { events, .. } = &replacement.content else { panic!() };
        assert!(events.is_empty());
        sidecar::deselect();
        assert!(FEED_SHARED.retire_native_session(epoch));
        assert!(spool::Retirement::default().stop(|| true));
    }

    #[test]
    fn mixed_subrip_requires_the_exact_live_original_inventory() {
        use crate::{player::ass_source::mixed_source, spool};
        use spool_handoff::{EmbeddedPrimary, Secret, SubtitleSource};
        let _serial = plx_base::testlock::serial();
        let _reset = ResetSession;
        crate::player::reset_session_for_test();
        let spool_handoff::Command::Play { mut order } =
            serde_json::from_str(include_str!("../../../../../handoff/examples/order.json")).unwrap()
        else { panic!("expected play") };
        order.media.url = Secret("fixture".into());
        let mut linked = order.subtitles[1].clone();
        linked.id = "s3".into();
        order.subtitles.push(linked);
        order.secondary_candidates = vec!["s3".into()];
        order.subtitles[1].source = SubtitleSource::File { ordinal: 1 };
        order.embedded_primaries.push(EmbeddedPrimary { id: "s2".into(), stream_index: 5 });
        spool::open(&order);
        let owner = spool::embedded_order().unwrap();
        let epoch = FEED_SHARED.begin_native_session().unwrap();
        let address = crate::route::RouteStartAttempt::fixture();
        let attempt = address.contract_id();
        let mut ps = crate::route::PlaybackSession::default();
        ps.begin_attempt_view(address, crate::player::attempt_view::Backend::Feed);
        crate::route::commit_subtitle_selection(&mut ps, 1, 10_002, true);
        assert!(spool::secondary_choices(&ps, 10_002).is_none());
        let mut session = capture(attempt, epoch);
        let track = |stream_index, name: &str| TrackInfo {
            stream_index, codec_name: name.into(), language: None,
        };
        let manifest = |n| Manifest { headers: vec![None; n], fonts: vec![], font_bytes: 0 };
        let read = || mixed_source(&owner, 1, 5, attempt);
        assert_eq!(read(), Ok(None));
        let sub = session.subtitle();
        let _ = sub.plan(&[track(4, "hdmv_pgs_subtitle"), track(5, "subrip")]);
        // Use the physical Feed opener's transport spelling, including
        // the stream parser's implicit port, just as a real demux does.
        let film_key = plx_plex::plex::StreamUrl::parse(spool::FILM_URL).to_url();
        let generation = sub.begin_sources(&film_key, manifest(2)).unwrap();
        let (g, id) = read().unwrap().unwrap(); // Valid even before the first line.
        assert_eq!(g, generation);
        let menu = spool::secondary_choices(&ps, 10_002).unwrap();
        assert_eq!(menu.rows.len(), 1);
        assert_eq!(menu.rows[0].stream_id, 10_003);
        // Deliberately hold the source mailbox on this thread. Release it
        // before reporting a failure so this cannot poison the renderer.
        let offer = crate::player::ass::with_busy_primary_for_test(|| {
            spool::secondary_choices(&ps, 10_002)
        });
        assert!(offer.is_none(), "renderer status was unavailable");
        let refused = crate::player::ass::with_busy_primary_for_test(|| {
            !spool::choose_secondary(&ps, &order.id, 10_002, Some(10_003))
        });
        assert!(refused);
        // A busy mailbox can retain this exact page, never grant a new one.
        let busy = crate::player::ass::with_busy_primary_for_test(|| {
            spool::poll_secondary(&ps, 10_002, Some(&menu))
        }).unwrap();
        assert!(busy.busy && busy.rows == menu.rows);
        let restore = || spool::ordered_secondary(&ps, &order, 10_002, Some("s2"), Some("s3"));
        use crate::player::secondary;
        let (queued, waiting) = crate::player::ass::with_busy_primary_for_test(|| {
            (restore(), secondary::retry(&ps, &order.id, 10_002))
        });
        assert!(queued && waiting && secondary::restoring());
        assert_eq!(secondary::selected(&order.id, 10_002), None);
        // Inspect the ready transition without spawning the network worker.
        assert_eq!(secondary::retry_for_test(&ps, &order.id, 10_002), Some(10_003));
        assert!(!secondary::restoring());
        assert_eq!(secondary::selected(&order.id, 10_002), Some(10_003));
        let queued_again = crate::player::ass::with_busy_primary_for_test(restore);
        assert!(queued_again && secondary::restoring());
        assert!(!secondary::visible(&ps, 1));
        assert_eq!(secondary::selected(&order.id, 10_002), Some(10_003));
        // Reconfirming an active pair consumes the queued wish without a new fetch.
        assert_eq!(secondary::retry_for_test(&ps, &order.id, 10_002), Some(10_003));
        assert!(!secondary::restoring());
        assert_eq!(secondary::selected(&order.id, 10_002), Some(10_003));
        assert_eq!(secondary::retry_for_test(&ps, &order.id, 10_002), None);
        secondary::clear();
        let held = crate::player::SHARED.ass_sources.lock().unwrap_or_else(|e| e.into_inner());
        let retained = spool::poll_secondary(&ps, 10_002, Some(&menu));
        let queued = restore();
        drop(held);
        assert!(retained.unwrap().busy && queued);
        assert!(spool::choose_secondary(&ps, &order.id, 10_002, None));
        assert_eq!(secondary::retry_for_test(&ps, &order.id, 10_002), None);
        assert!(crate::player::ass::with_busy_primary_for_test(restore));
        assert!(spool::secondary_choices(&ps, 10_002).is_some());
        assert!(spool::secondary_choices(&ps, 10_001).is_none());
        ps.begin_attempt_view(address, crate::player::attempt_view::Backend::Uri);
        assert!(spool::secondary_choices(&ps, 10_002).is_none());
        assert!(!secondary::retry(&ps, &order.id, 10_002));
        assert!(!secondary::restoring() && secondary::take_failure(&order.id, 10_002));
        ps.begin_attempt_view(address, crate::player::attempt_view::Backend::Feed);
        crate::route::commit_subtitle_selection(&mut ps, -1, 0, false);
        assert!(spool::secondary_choices(&ps, 10_002).is_none());
        assert!(mixed_source(&owner, 0, 5, attempt).is_err());
        assert!(mixed_source(&owner, 1, 4, attempt).is_err());
        assert!(mixed_source(&owner, 1, 5, AttemptId::new(9, 2)).is_err());
        sub.seek(generation);
        assert_ne!(read().unwrap().unwrap().1, id);
        for bad in ["ass", "hdmv_pgs_subtitle", "webvtt"] {
            let _ = sub.plan(&[track(4, "subrip"), track(5, bad)]);
            sub.begin_sources(&film_key, manifest(2)).unwrap();
            assert!(read().is_err());
        }
        let _ = sub.plan_carried(&track(5, "subrip"), 0, 0);
        sub.begin_sources(&film_key, manifest(1)).unwrap();
        assert!(mixed_source(&owner, 0, 5, attempt).is_err());
        let _ = sub.plan(&[track(4, "subrip"), track(5, "subrip")]);
        for wrong in ["other", "http://spool.invalid:80/film", "http://spool.invalid:32400/film2"] {
            sub.begin_sources(wrong, manifest(2)).unwrap();
            assert!(read().is_err());
        }
        sub.begin_sources(&film_key, manifest(2)).unwrap();
        assert!(read().unwrap().is_some());
        spool::open(&order);
        // Even with the same IDs and an unavailable demux, a new allocation is not the old picker.
        ps.begin_attempt_view(address, crate::player::attempt_view::Backend::Feed);
        crate::route::commit_subtitle_selection(&mut ps, 1, 10_002, true);
        let held = crate::player::SHARED.ass_sources.lock().unwrap_or_else(|e| e.into_inner());
        let stale = spool::poll_secondary(&ps, 10_002, Some(&menu));
        drop(held);
        assert!(stale.is_none());
        assert!(mixed_source(&spool::embedded_order().unwrap(), 1, 5, attempt).is_err());
        assert!(FEED_SHARED.retire_native_session(epoch));
        assert!(read().is_err());
        assert!(sub.begin_sources(&film_key, manifest(2)).is_none());
        assert!(spool::Retirement::default().stop(|| true));
    }

    #[test]
    fn late_bitmap_cue_cannot_populate_successor_store() {
        let _serial = plx_base::testlock::serial();
        let _reset = ResetSession;
        crate::player::reset_session_for_test();
        let first_epoch = FEED_SHARED.begin_native_session().expect("first native epoch");
        let mut first = capture(AttemptId::new(7, 1), first_epoch);
        let track = || TrackInfo {
            stream_index: 4, codec_name: "hdmv_pgs_subtitle".into(), language: None,
        };
        first.subtitle().plan(&[track()]);
        let first_generation = first.subtitle().begin_sources("first", Manifest {
            headers: vec![None], fonts: Vec::new(), font_bytes: 0,
        }).expect("first subtitle source");
        crate::player::reset_session_for_test();
        let next_epoch = FEED_SHARED.begin_native_session().expect("successor native epoch");
        let mut next = capture(AttemptId::new(7, 2), next_epoch);
        next.subtitle().plan(&[track()]);
        let next_generation = next.subtitle().begin_sources("next", Manifest {
            headers: vec![None], fonts: Vec::new(), font_bytes: 0,
        }).expect("next subtitle source");
        let cue = |pts| RawCue::Bitmap {
            track: 0, pts,
            display: BitmapDisplay::Set {
                cw: 1920, ch: 1080, total_rects: 1, shown_ms: None,
                rects: vec![IndexedRect {
                    x: 0, y: 0, w: 1, h: 1, index: vec![1],
                    palette: Box::new([[0; 4]; 256]),
                }],
            },
        };
        first.subtitle().emit(first_generation, cue(100));
        next.subtitle().emit(next_generation, cue(200));
        let bitmaps = SHARED.sub_bitmaps.lock().unwrap();
        assert_eq!(bitmaps.len(), 1, "retired pixels must not enter the successor store");
        assert_eq!(bitmaps[0].start_ns, 200);
    }

    #[test]
    fn replace_track_names_recovers_from_poisoned_mutex() {
        let _serial = plx_base::testlock::serial();
        struct ClearPoison;
        impl Drop for ClearPoison {
            fn drop(&mut self) {
                SHARED.track_names.clear_poison();
                crate::player::reset_session_for_test();
            }
        }
        let _guard = ClearPoison;
        crate::player::reset_session_for_test();
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _g = SHARED.track_names.lock().unwrap();
            panic!("poison SHARED.track_names");
        }));
        assert!(SHARED.track_names.is_poisoned());
        let stamp_before = SHARED.track_names_stamp.load(Ordering::Acquire);
        let prev = replace_track_names(TrackNames {
            audio: vec!["Commentary".into()],
            subs: vec!["Forced".into()],
        });
        assert!(prev.audio.is_empty());
        assert_eq!(SHARED.track_names_lenient().audio, vec!["Commentary"]);
        assert_eq!(SHARED.track_names_lenient().subs, vec!["Forced"]);
        assert_ne!(SHARED.track_names_stamp.load(Ordering::Acquire), stamp_before);
    }

}
