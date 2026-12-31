//! Play exactly the transport selected by Luge. Only Luge may request conversion.
use super::plan::{audio_declaration, audio_direct_plays_track_with, dp_sibling, embedded_subtitle_renderable, frozen_dv_decision, video_feed_supported};
use super::{CarriedAudio, DirectPlayMode, ForcedFailure, Plan, PlayVerdict, TrackContext, UpNext};
use crate::spool::{key, File};
use plx_data::metadata::{audio_ordinal, sub_render_ordinal, two_letter_code, Chapter, Dovi, Marker, MarkerKind, NowPlaying, PlayingItem, Stream};
use plx_os::devcaps::{dv::DvCapability, Caps};
use plx_plex::plex::{session::DolbyVisionMode, QueueRow, ServerId};
use spool_handoff::{Delivery, MarkerKind as Kind, Order, SubtitleSource};

/// Tracks an order doesn't mention still count when the file's are numbered. Past this many it is
/// a mistake.
const TRACKS: u32 = spool_handoff::TRACK_LIMIT;
const SUBTITLES_FROM: i64 = 10_001;
/// A credits marker this close to the end runs to the end.
const END_SLACK_MS: u64 = 2_000;

/// What this television takes.
pub struct Television<'a> {
    /// With the receiver, when there is one that takes sound whole ([`super::Sound`]).
    pub caps: &'a Caps,
    pub dolby_vision: DvCapability,
    pub dolby_vision_mode: DolbyVisionMode,
}

/// The player's number for the order's audio track `i`.
fn audio_id(i: usize) -> i64 {
    i as i64 + 1
}

/// The order's own name of the audio track the player calls `id`.
pub fn audio_name(order: &Order, id: i64) -> Option<String> {
    Some(order.audio.get(audio_place(id)?)?.id.clone())
}

/// Its place in the order.
pub(crate) fn audio_place(id: i64) -> Option<usize> {
    usize::try_from(id.checked_sub(1)?).ok()
}

/// The player's number for the subtitle at this place in a Luge order.
pub(crate) fn subtitle_id(place: usize) -> i64 { SUBTITLES_FROM + place as i64 }

/// The order's own name of the subtitle the player calls `id`, `None` for off.
pub fn subtitle_name(order: &Order, id: i64) -> Option<String> {
    Some(order.subtitles.get(subtitle_place(id)?)?.id.clone())
}

/// Its place in the order.
pub(crate) fn subtitle_place(id: i64) -> Option<usize> {
    usize::try_from(id.checked_sub(SUBTITLES_FROM)?).ok()
}

/// The tracks the order asks for by its own names. The sound is the file's own choice when it names
/// none.
pub fn ordered_tracks(order: &Order) -> (Option<String>, Option<String>) {
    let tracks = audio(order);
    let sound = wanted_audio(&tracks, order).and_then(|i| audio_name(order, tracks[i].id));
    (sound, order.selected_subtitle.clone().filter(|name| order.subtitles.iter().any(|s| s.id == *name)))
}

/// The player's number for the order's subtitle `name`, if the player can show it. 0 for off.
pub fn subtitle_to_show(order: &Order, item: &PlayingItem, name: Option<&str>) -> Option<i64> {
    let Some(name) = name else { return Some(0) };
    let id = subtitle_id(order.subtitles.iter().position(|s| s.id == name)?);
    let s = item.subs.iter().find(|s| s.id == id)?;
    (s.sidecar_renderable() || !s.external && embedded_subtitle_renderable(&s.codec)).then_some(id)
}

/// Luge can save an acknowledged choice. The standalone player also accepts
/// best-effort orders where the host expects to learn which mix actually plays.
#[derive(Clone, Copy)]
pub enum MixRequest { Exact, Compatible }

pub fn sound_to_play(ps: &super::PlaybackSession, order: &Order, item: &PlayingItem,
    name: &str, request: MixRequest) -> Option<i64> {
    let id = audio_id(order.audio.iter().position(|a| a.id == name)?);
    let wanted = item.audio.iter().position(|s| s.id == id)?;
    let track = &item.audio[wanted];
    if !super::decision::carrier_allows_pick(ps, &track.codec, track.channels, track.sampling_rate,
        track.has_dts_extension()) { return None }
    if matches!(request, MixRequest::Compatible) && !order.keep_audio
        && !super::decision::carrier_required(ps, &track.codec) {
        return playable(&item.audio, wanted, &ps.attempt_caps()).map(|i| item.audio[i].id)
    }
    playable(std::slice::from_ref(track), 0, &ps.attempt_caps()).map(|_| id)
}

fn language(code: &str) -> String {
    const NAMES: &[(&str, &str)] = &[
        ("ar", "Arabic"), ("bg", "Bulgarian"), ("ca", "Catalan"), ("cs", "Czech"), ("da", "Danish"), ("de", "German"),
        ("el", "Greek"), ("en", "English"), ("es", "Spanish"), ("et", "Estonian"), ("eu", "Basque"), ("fa", "Persian"),
        ("fi", "Finnish"), ("fr", "French"), ("he", "Hebrew"), ("hi", "Hindi"), ("hr", "Croatian"), ("hu", "Hungarian"),
        ("id", "Indonesian"), ("is", "Icelandic"), ("it", "Italian"), ("ja", "Japanese"), ("ko", "Korean"),
        ("lt", "Lithuanian"), ("lv", "Latvian"), ("ms", "Malay"), ("nb", "Norwegian"), ("nl", "Dutch"), ("no", "Norwegian"),
        ("pl", "Polish"), ("pt", "Portuguese"), ("ro", "Romanian"), ("ru", "Russian"), ("sk", "Slovak"), ("sl", "Slovenian"),
        ("sr", "Serbian"), ("sv", "Swedish"), ("ta", "Tamil"), ("te", "Telugu"), ("th", "Thai"), ("tr", "Turkish"),
        ("uk", "Ukrainian"), ("vi", "Vietnamese"), ("zh", "Chinese"),
    ];
    let two = two_letter_code(code);
    match NAMES.iter().find(|(c, _)| two.as_deref() == Some(c)) {
        Some((_, name)) => (*name).into(),
        None if matches!(code, "" | "und") => "Unknown".into(),
        None => code.to_uppercase(),
    }
}

fn stream(id: i64, ordinal: u32, codec: &str, lang: &str, title: &str) -> Stream {
    let regional = lang.contains(['-', '_']).then(|| lang.to_string()).unwrap_or_default();
    Stream {
        id,
        index: ordinal.into(),
        codec: codec.to_ascii_lowercase(),
        lang: language(lang),
        lang_code: lang.into(),
        language_tag: regional,
        title: title.into(),
        ..Default::default()
    }
}

/// The player counts a file's tracks by their place in its list, so a track the order leaves out
/// gets a line of its own that can't be played.
fn fill_gaps(tracks: &mut Vec<Stream>, id: i64) {
    let last = tracks.iter().filter(|t| !t.external).map(|t| t.index).max().unwrap_or(-1);
    for n in 0..last {
        if !tracks.iter().any(|t| !t.external && t.index == n) {
            tracks.push(stream(id - n, n as u32, "unknown", "", ""));
        }
    }
}

fn audio(order: &Order) -> Vec<Stream> {
    let mut out: Vec<Stream> = Vec::new();
    for (i, a) in order.audio.iter().enumerate() {
        if a.ordinal >= TRACKS || out.iter().any(|t| t.index == i64::from(a.ordinal)) {
            continue;
        }
        let mut profile = a.profile.to_lowercase();
        if a.atmos && !profile.contains("atmos") {
            profile.push_str(" + dolby atmos");
        }
        let layout = match a.channels {
            1 => "mono",
            2 => "stereo",
            6 => "5.1",
            7 => "6.1",
            8 => "7.1",
            _ => "",
        };
        out.push(Stream {
            channels: a.channels.into(),
            layout: layout.into(),
            bitrate: a.bitrate_kbps.into(),
            sampling_rate: a.sample_rate.into(),
            profile,
            default: a.default,
            ..stream(audio_id(i), a.ordinal, &a.codec, &a.language, &a.title)
        });
    }
    fill_gaps(&mut out, -1);
    out
}

fn subtitles(order: &Order) -> Vec<Stream> {
    let mut out: Vec<Stream> = Vec::new();
    for (i, s) in order.subtitles.iter().enumerate() {
        let ordinal = match &s.source {
            SubtitleSource::File { ordinal } => Some(*ordinal),
            SubtitleSource::Link { .. } => None,
        };
        if ordinal.is_some_and(|o| o >= TRACKS || out.iter().any(|t| !t.external && t.index == i64::from(o))) {
            continue;
        }
        out.push(Stream {
            external: ordinal.is_none(),
            key: if ordinal.is_none() { key(&order.id, File::Subtitle(i)) } else { String::new() },
            forced: s.forced,
            default: s.default,
            sdh: s.hearing_impaired,
            ..stream(subtitle_id(i), ordinal.unwrap_or(0), &s.codec, &s.language, &s.title)
        });
    }
    fill_gaps(&mut out, -1_000);
    out
}

/// A part of the order's film as the player's own. `None` for one that can't be skipped.
pub fn marker(order: &Order, m: &spool_handoff::Marker) -> Option<Marker> {
    let kind = match m.kind {
        Kind::Intro => MarkerKind::Intro,
        Kind::Recap => MarkerKind::Recap,
        Kind::Credits => MarkerKind::Credits,
        Kind::Unknown => return None,
    };
    let last = order.duration_ms.is_some_and(|d| m.end_ms + END_SLACK_MS >= d);
    let part = Marker { kind, start_ms: m.start_ms as i64, end_ms: m.end_ms as i64, final_seg: kind == MarkerKind::Credits && last };
    (m.end_ms > m.start_ms).then_some(part)
}

fn markers(order: &Order) -> Vec<Marker> {
    order.markers.iter().filter_map(|m| marker(order, m)).collect()
}

fn item(order: &Order) -> PlayingItem {
    let v = &order.video;
    let dovi = v.dolby_vision.map_or(Dovi::NONE, |d| Dovi {
        present: true,
        profile: d.profile.into(),
        bl_compat: d.bl_compat_id.into(),
        el_present: d.enhancement_layer,
        level: d.level.into(),
        version: (1, 0),
        bl_present: true,
        rpu_present: true,
    });
    let has_picture = |link: &Option<spool_handoff::Link>, file| if link.is_some() { key(&order.id, file) } else { String::new() };
    PlayingItem {
        sid: ServerId::UNSET,
        rk: order.id.clone(),
        show_rk: String::new(),
        kind: if order.previous.is_some() || order.next.is_some() { "episode" } else { "movie" }.into(),
        duration_ms: order.duration_ms,
        audio: audio(order),
        subs: subtitles(order),
        video_fps: v.fps,
        width: v.width.into(),
        height: v.height.into(),
        bitrate: order.bitrate_kbps.into(),
        video_kbps: 0,
        video_bit_depth: None,
        dovi,
        markers: markers(order),
        chapters: order.chapters.iter().enumerate().map(|(i, c)| Chapter {
            index: i as i64 + 1,
            start_ms: c.start_ms as i64,
            title: c.title.clone(),
            thumb: has_picture(&c.image, File::Chapter(i)),
        }).collect(),
        hdr: v.hdr || dovi.present,
        sub_choice: Default::default(),
        versions: Vec::new(),
    }
}

/// What the Info card and the controls say about the film.
pub fn now_playing(order: &Order) -> NowPlaying {
    let episode = order.previous.is_some() || order.next.is_some();
    NowPlaying {
        // Not "a real episode": that one draws its own season and number, which `sub` already says.
        is_episode: false,
        is_real_episode: false,
        is_movie: !episode,
        title: order.title.main.clone(),
        ep_title: order.title.sub.clone(),
        season: 0,
        index: 0,
        summary: order.title.overview.clone(),
        year: 0,
        dur_ms: order.duration_ms.unwrap_or(0) as i64,
        rating: String::new(),
        thumb: if order.title.poster.is_some() { key(&order.id, File::Poster) } else { String::new() },
        detail_rk: String::new(),
    }
}

/// The item before, this one and the one after, as the player's Previous and Next want them.
fn queue(order: &Order) -> (Vec<QueueRow>, Option<UpNext>) {
    let row = |item_id, rk: String, title: &spool_handoff::Title, file| QueueRow {
        item_id,
        sid: ServerId::UNSET,
        rk,
        kind: "episode".into(),
        title: title.sub.clone(),
        show_title: title.main.clone(),
        thumb: if title.poster.is_some() { key(&order.id, file) } else { String::new() },
        ..Default::default()
    };
    let mut rows = Vec::new();
    if let Some(p) = &order.previous {
        rows.push(row(PREVIOUS_ITEM, format!("{}:previous", order.id), &p.title, File::Previous));
    }
    rows.push(row(THIS_ITEM, order.id.clone(), &order.title, File::Poster));
    let mut up_next = None;
    if let Some(n) = &order.next {
        let next = row(NEXT_ITEM, format!("{}:next", order.id), &n.title, File::Next);
        up_next = super::plan::up_next_of(&next);
        rows.push(next);
    }
    (rows, up_next)
}
const PREVIOUS_ITEM: i64 = 1;
const THIS_ITEM: i64 = 2;
const NEXT_ITEM: i64 = 3;

fn native_mix(s: &Stream, caps: &Caps) -> bool {
    caps.receiver_takes(&s.codec, s.channels, s.sampling_rate, s.has_dts_extension())
        || caps.native_audio_track(&s.codec, s.channels, s.sampling_rate, true)
}

fn decoded_mix(s: &Stream, caps: &Caps) -> bool {
    if plx_os::devcaps::downmix_pcm(&s.codec, s.channels, s.sampling_rate) { return true }
    audio_direct_plays_track_with(caps, DirectPlayMode::Forced, &s.codec, s.channels, s.sampling_rate, false)
}

// Luge has resolved the language, role and priority against this exact
// original. Only the player knows which of its tracks can play intact
// on the current route. Preserve the existing last-resort PCM policy.
fn auto_mix(order: &Order, tracks: &[Stream], wanted: usize, caps: &Caps) -> Option<usize> {
    if order.delivery != Delivery::File || order.auto_audio.first() != order.selected_audio.as_ref()
        || order.auto_audio.len() > order.audio.len()
        || order.auto_audio.len() > TRACKS as usize { return None }
    let mut decoded = None;
    let mut narrower = None;
    let original = &tracks[wanted];
    let surround = caps.receiver_link.is_some_and(|link| link.dolby_surround())
        && caps.native_audio_track("ac3", 6, 48_000, false)
        && (3..=8).contains(&original.channels)
        && matches!(original.sampling_rate, 44_100 | 48_000 | 96_000)
        && decoded_mix(original,caps)
        && (plx_os::devcaps::is_pcm_codec(&original.codec)
            || matches!(plx_os::devcaps::audio_codec_id(&original.codec).as_ref(),"dts"|"truehd"));
    for (n, name) in order.auto_audio.iter().enumerate() {
        let row = order.audio.iter().position(|a| a.id == *name)?;
        let at = tracks.iter().position(|s| s.id == audio_id(row))?;
        if n == 0 && at != wanted { return None }
        if native_mix(&tracks[at], caps) {
            if n == 0 || !surround || tracks[at].has_atmos() || tracks[at].channels >= original.channels.min(6) {
                return Some(at)
            }
            narrower.get_or_insert(at);
        }
        if decoded.is_none() && decoded_mix(&tracks[at], caps) { decoded = Some(at); }
    }
    decoded.or(narrower)
}

/// The track that plays when `wanted` is asked for: that one if a receiver takes it whole or the
/// television has a decoder for it, else one like it (the same language, and a commentary only for a
/// commentary) that does, else that one mixed down to stereo in here.
pub(super) fn playable(tracks: &[Stream], wanted: usize, caps: &Caps) -> Option<usize> {
    let whole = |s: &Stream| native_mix(s, caps);
    let decoded = |s: &Stream| decoded_mix(s, caps);
    let one_that = |plays: &dyn Fn(&Stream) -> bool| plays(&tracks[wanted]).then_some(wanted).or_else(|| dp_sibling(tracks, wanted, plays));
    one_that(&whole).or_else(|| one_that(&decoded))
}

/// The track the order asks for, else the file's own choice.
fn wanted_audio(tracks: &[Stream], order: &Order) -> Option<usize> {
    let asked = order.selected_audio.as_ref().and_then(|name| order.audio.iter().position(|a| a.id == *name)).map(audio_id);
    tracks.iter().position(|s| Some(s.id) == asked)
        .or_else(|| tracks.iter().position(|s| s.default))
        .or_else(|| (!tracks.is_empty()).then_some(0))
}

/// The same as a track of the player's.
pub(super) fn ordered_sound(order: &Order) -> Option<Stream> {
    let mut tracks = audio(order);
    wanted_audio(&tracks, order).map(|i| tracks.swap_remove(i))
}

fn refused(item: PlayingItem, verdict: PlayVerdict) -> Plan {
    Plan { direct_play_mode: DirectPlayMode::Forced, source_decodable: true, playing: Some(item), verdict: Some(verdict), ..Default::default() }
}

/// A landing that only says `message` on the screen.
pub(super) fn message(message: &str) -> Plan {
    Plan {
        direct_play_mode: DirectPlayMode::Forced,
        source_decodable: true,
        verdict: Some(PlayVerdict::Server(message.into(), Default::default())),
        ..Default::default()
    }
}

// A renewed address or a restarted feed must declare the same approved
// conversion, even if the native parser has recovered since the original.
fn local_p81_declaration(dovi: Dovi, presentation: &mut plx_data::metadata::DvPresentation) -> bool {
    use plx_data::metadata::DvPresentation;
    if !dovi.present || dovi.profile != 7 || !dovi.el_present || !matches!(dovi.bl_compat, 1 | 6) {
        return false
    }
    let DvPresentation::Declare(info) = presentation else { return false };
    if !matches!(info.profile_id, 7 | 8) { return false }
    info.profile_id = 8;
    info.track_type = "single";
    true
}

#[test]
fn p7load_renewal_declares_only_the_approved_compatible_layer() {
    use plx_data::metadata::{DolbyHdrInfo, DvPresentation};
    let dovi = Dovi { present: true, profile: 7, el_present: true, bl_compat: 6, ..Dovi::NONE };
    let declare = |profile_id| DvPresentation::Declare(DolbyHdrInfo {
        profile_id, track_type: "single", encryption_type: "clear",
    });
    for profile in [7, 8] {
        let mut presentation = declare(profile);
        assert!(local_p81_declaration(dovi, &mut presentation));
        assert_eq!(presentation, declare(8));
    }
    assert!(!local_p81_declaration(dovi, &mut DvPresentation::NotDv));
    assert!(!local_p81_declaration(dovi, &mut declare(5)));
    for source in [Dovi::NONE, Dovi { el_present: false, ..dovi }, Dovi { bl_compat: 0, ..dovi }] {
        assert!(!local_p81_declaration(source, &mut declare(7)));
    }
}

/// The order as a plan. One without an address was refused, and its verdict says why.
pub fn plan(order: &Order, tv: &Television) -> Plan {
    let item = item(order);
    let hls = order.delivery == Delivery::Hls;
    // Older servers can return AVI against the declared container list.
    // The raw H.264 probe would otherwise report an empty film as finished.
    if !hls && order.container.eq_ignore_ascii_case("avi") {
        return refused(item, PlayVerdict::Forced(ForcedFailure::Video));
    }
    if hls && (!matches!(order.video.codec.as_str(),"h264"|"hevc")
        || order.video.hdr && order.video.codec != "hevc" || order.video.dolby_vision.is_some()
        || order.audio.len() != 1 || !matches!(order.audio[0].codec.as_str(),"aac"|"ac3"|"eac3")
        || !matches!(order.audio[0].channels,1|2|6)
        || !order.media.url.0.starts_with("https://") || !order.media.headers.is_empty()) {
        return Plan { playing: Some(item), ..message("Unsupported HLS stream.") };
    }
    let vcodec = order.video.codec.to_ascii_lowercase();
    // The demuxer still needs the encoded source profile and compatibility ID.
    // Plan the single-layer presentation without querying the dual-layer parser.
    let presentation = if order.local_p81 {
        Dovi { profile: 8, el_present: false, bl_compat: 1, ..item.dovi }
    } else { item.dovi };
    let force = order.try_fel && tv.dolby_vision == DvCapability::Unknown
        && order.delivery == Delivery::File && vcodec == "hevc"
        && order.settings.as_ref().is_some_and(|s| s.dolby_vision)
        && order.video.dolby_vision.is_some_and(|d| d.profile == 7 && d.enhancement_layer
            && d.layer == Some(spool_handoff::Layer::Fel) && matches!(d.bl_compat_id, 1 | 6));
    let mut dv = frozen_dv_decision(tv.dolby_vision_mode,
        if force { DvCapability::Supported } else { tv.dolby_vision }, presentation, &vcodec);
    dv.capability = tv.dolby_vision;
    if order.local_p81 && (order.delivery != Delivery::File || order.id.is_empty() || vcodec != "hevc"
        || order.settings.as_ref().is_some_and(|s| !s.dolby_vision)
        || !local_p81_declaration(item.dovi, &mut dv.presentation)) {
        return refused(item, PlayVerdict::Forced(ForcedFailure::Video));
    }
    if !video_feed_supported(&vcodec, dv.presentation, tv.caps) {
        return refused(item, PlayVerdict::Forced(ForcedFailure::Video));
    }
    let wanted = wanted_audio(&item.audio, order);
    // The viewer consented to decoding this mix once. A same-language
    // sibling would also look like a manual pick to the preference store.
    let picked = if order.local_audio || order.keep_audio {
        let Some(w) = wanted.filter(|&w| {
            order.delivery == Delivery::File && order.selected_audio.is_some()
                && audio_name(order, item.audio[w].id) == order.selected_audio
        }) else {
            return Plan { playing: Some(item), ..message("The selected audio track is unavailable.") };
        };
        let s = &item.audio[w];
        if order.local_audio {
            decoded_mix(s,tv.caps).then_some(w)
        } else {
            playable(std::slice::from_ref(s), 0, tv.caps).map(|_| w)
        }
    } else if !order.auto_audio.is_empty() {
        wanted.and_then(|w| auto_mix(order, &item.audio, w, tv.caps))
    } else {
        wanted.and_then(|w| playable(&item.audio, w, tv.caps))
    };
    if let (Some(w), None) = (wanted, picked) {
        let codec = plx_data::metadata::friendly_codec(&item.audio[w].codec);
        return refused(item, PlayVerdict::Forced(ForcedFailure::Audio { codec }));
    }
    let ordinal = picked.map(|i| audio_ordinal(&item.audio, i));
    let track = picked.map(|i| &item.audio[i]);
    let acodec = track.map(|t| t.codec.clone()).unwrap_or_default();
    let subtitle = order.selected_subtitle.as_ref()
        .and_then(|name| order.subtitles.iter().position(|s| s.id == *name))
        .and_then(|i| item.subs.iter().position(|s| s.id == SUBTITLES_FROM + i as i64));
    let (mut sub_sid, mut sub_ordinal, mut memory_sidecar) = (0, None, None);
    if let Some(s) = subtitle.map(|i| &item.subs[i]) {
        if s.sidecar_renderable() {
            memory_sidecar = Some(s.id);
        } else if !s.external && embedded_subtitle_renderable(&s.codec) {
            (sub_sid, sub_ordinal) = (s.id, subtitle.map(|i| sub_render_ordinal(&item.subs, i)));
        }
    }
    let (queue, up_next) = queue(order);
    Plan {
        direct_play_mode: DirectPlayMode::Forced,
        url: if hls { crate::spool::PLAYLIST_URL } else { crate::spool::FILM_URL }.into(),
        contract: if hls {
            plx_plex::plex::EncodeContract {
                delivery: plx_plex::plex::TranscodeDelivery::FixedHls { seconds_per_segment: 2 },
                ..Default::default()
            }
        } else { Default::default() },
        pq_item_id: THIS_ITEM.to_string(),
        acodec: audio_declaration(&acodec),
        src_acodec: audio_declaration(&acodec),
        src_vcodec: vcodec.clone(),
        vcodec,
        src_fps: order.video.fps,
        fps: order.video.fps,
        dovi: item.dovi,
        dv_decision: dv,
        src_dovi: item.dovi,
        src_dv_decision: dv,
        rpu_dv: if item.dovi.present { Default::default() } else { super::decision::RpuDv::Open { mode: tv.dolby_vision_mode } },
        immersive: track.is_some_and(|t| t.codec == "eac3" && t.has_atmos()),
        audio: track.zip(ordinal).map(|(t, o)| CarriedAudio::from_stream(t, o)),
        src_measure: (item.bitrate, item.width, item.height),
        transport_kbps: item.bitrate,
        source_decodable: true,
        feed_audio_ordinal: ordinal,
        sub_sid,
        sub_render_ordinal: sub_ordinal,
        memory_sidecar,
        track_ctx: Some(TrackContext::of_landing(&item, track.map_or("", |t| &t.lang_code), None)),
        playing: Some(item),
        up_next,
        queue,
        ..Default::default()
    }
}

#[cfg(test)]
#[path = "silo_tests.rs"]
mod tests;
