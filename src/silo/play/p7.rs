//! A compatible original can lose its enhancement layer only for this play.
use super::*;

const UNAVAILABLE: &str = "Luge couldn’t play this Dolby Vision Profile 7 version. Choose another version.";

#[cfg(test)]
std::thread_local! {
    pub(crate) static TEST_FAILED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    // Existing synthetic original-play trials model a working parser.
    pub(crate) static TEST_PARSER: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
}

pub(super) fn failed() -> bool {
    #[cfg(test)]
    { TEST_FAILED.with(|p| p.get()) }
    #[cfg(not(test))]
    { plx_base::fel::failed() }
}

pub(super) fn kept() -> bool {
    #[cfg(test)]
    { TEST_PARSER.with(|p| p.get()) }
    #[cfg(all(not(test), feature = "sim"))]
    { false }
    #[cfg(all(not(test), not(feature = "sim")))]
    { plx_base::fel::kept() }
}

/// A new title starts clean. A retry of this play keeps its own failure.
pub(super) fn rearm() {
    #[cfg(not(test))]
    plx_base::fel::rearm()
}

pub(super) fn known(file: &Value, source: &Value) -> bool {
    source7(file, source) && !minimal(file, source)
}

// Retain the encoded profile for demux framing, independently of presentation.
pub(super) fn source7(file: &Value, source: &Value) -> bool {
    num(&file["video_tracks"][0]["dv_profile"]) == Some(7.0)
        || num(&source["dolby_vision_profile"]) == Some(7.0)
}

/// A minimal enhancement layer holds no picture detail, and its dynamic metadata
/// carries over to 8.1. Such a film plays as 8.1, never through the parser.
pub(crate) fn minimal(file: &Value, source: &Value) -> bool {
    let layer = text(&file["video_tracks"][0]["dv_enhancement_layer"]);
    (if layer.is_empty() { text(&source["dv_enhancement_layer"]) } else { layer }).eq_ignore_ascii_case("mel")
}

// Silo also lists client-side recipes on original_http. Advertise only
// the authorised one, even on renewal. Keep client-managed original range.
pub(super) fn limit_request(body: &mut Value, local: bool) {
    if let Some(recipes) = body["client_playback_context"]["deliveries"]["original_http"]["transformations"].as_array_mut() {
        recipes.retain(|r| local && r["executor"] == "client" && r["name"] == "client_dv7_to_dv81");
    }
}

// Missing fields can be supplied by the playback plan. Explicit conflicting
// metadata disqualifies this copy before comparison or advertisement.
pub(super) fn plausible(file: &Value) -> bool {
    let track = &file["video_tracks"][0];
    let base = &track["dv_bl_compat_id"];
    (base.is_null() || matches!(num(base), Some(1.0 | 6.0)))
        && (track["dv_el_present"].is_null() || track["dv_el_present"] == true)
        && [&track["codec"], &file["codec_video"]].into_iter()
            .all(|c| c.is_null() || c.as_str().is_some_and(|s| s.is_empty() || s.eq_ignore_ascii_case("hevc")))
        && !text(&file["dynamic_range"]).eq_ignore_ascii_case("sdr")
}

pub(super) fn compatible(file: &Value, plan: &Value) -> bool {
    let v = order::video(plan, file);
    let t = &file["video_tracks"][0];
    let s = &plan["source"];
    let Some(d) = v.dolby_vision else { return false };
    plausible(file) && v.codec == "hevc" && d.profile == 7 && d.enhancement_layer && matches!(d.bl_compat_id, 1 | 6)
        && [&t["dv_profile"], &s["dolby_vision_profile"]].into_iter()
            .all(|p| p.is_null() || num(p) == Some(7.0))
        && [&t["dv_bl_compat_id"], &s["dv_bl_compat_id"]].into_iter()
            .all(|p| p.is_null() || num(p) == Some(f64::from(d.bl_compat_id)))
        && [&t["dv_el_present"], &s["dv_el_present"]].into_iter().all(|p| p.is_null() || p == true)
        && [&t["codec"], &s["video_codec"], &file["codec_video"]].into_iter()
            .all(|c| text(c).is_empty() || text(c).eq_ignore_ascii_case("hevc"))
        && !text(&s["dynamic_range"]).eq_ignore_ascii_case("sdr")
        && !text(&plan["effective_recipe"]["dynamic_range"]).eq_ignore_ascii_case("sdr")
        && list(&plan["transformations"]).iter().all(|r| r["executor"] == "client" && r["name"] == "client_dv7_to_dv81")
}

// Even the same file ID may be reindexed during a prompt. Carry only the
// chosen mix's identity through the local callback, never a URL or link.
pub(super) fn mix(file: &Value, at: Option<i64>) -> Value {
    let Some((_, track)) = at.and_then(|n| pick::audio_row(file, n)) else { return Value::Null };
    json!([track["codec"], track["profile"], track["channels"], track["layout"],
        track["language"], track["title"], track["embedded_title"], track["sample_rate"], track["label"],
        pick::ROLES.iter().map(|&key| &track[key]).collect::<Vec<_>>()])
}

impl Play {
    pub(super) fn p7(&self) -> bool {
        if minimal(&self.file, self.active.as_ref().map_or(&Value::Null, |a| &a.plan["source"])) { return false }
        known(&self.file, self.active.as_ref().map_or(&Value::Null, |a| &a.plan["source"]))
            || self.ordered_file == id(&self.file["file_id"])
                && self.order.as_ref().and_then(|o| o.video.dolby_vision).is_some_and(|d| d.profile == 7)
            || self.open.get("localP81").is_some()
    }

    fn local_allowed(&self, desk: &Desk) -> bool {
        !self.converting()
            && self.open["video"]["hdr"] != false
            && self.open["video"]["dolbyVision"] != false
            && (self.local_only() || transcode::allowed(&self.file, &desk.kept))
    }

    // A MEL original needs the demuxer's 8.1 framing on its very first open.
    // A lossy FEL retry remains bound to one file.
    pub(super) fn local_p81(&self, desk: &Desk, plan: &Value) -> bool {
        if !self.converting() && minimal(&self.file, &plan["source"]) && compatible(&self.file, plan) {
            return self.open["video"]["dolbyVision"] != false && self.open["video"]["hdr"] != false
        }
        self.open.get("localP81").is_some() && (self.local_only() || self.pinned()) && self.local_allowed(desk) && compatible(&self.file, plan)
            && self.open["localP81"].as_str() == Some(id(&self.file["file_id"]).as_str())
            && (self.local_only() || id(&self.open["choices"]["fileId"]) == id(&self.file["file_id"]))
            && id(&plan["effective_media_file_id"]) == id(&self.file["file_id"])
    }

    pub(super) fn check_p7(&mut self, desk: &mut Desk, now: u64, plan: &Value) -> bool {
        if self.converting() {
            // The caller already validated this separately approved HLS recipe.
            return self.open.get("localP81").is_none()
        }
        let local = self.local_p81(desk, plan);
        let original = !failed() && kept();
        // Loading the approved stream may restore native capability. A link
        // renewal still belongs to the existing order and its chosen route.
        let continuing = self.ordered_file == id(&self.file["file_id"])
            && self.order.as_ref().is_some_and(|o| o.local_p81);
        if compatible(&self.file, plan)
            && (local || list(&plan["transformations"]).is_empty())
            && (original && self.open.get("localP81").is_none() || local && (!original || continuing)) {
            return true
        }
        // The server already supplied this original. A guest or a transfer
        // cannot open another login or replay the move to obtain it again.
        if !original && (self.local_only() || self.needs_same_session()) && self.local_allowed(desk)
            && self.open.get("localP81").is_none() && self.open["recoveryUsed"] != true
            && self.job.as_ref().is_some_and(|j| matches!(j.then, Then::First))
            && self.order.is_none() && plan["delivery"] == "original_http"
            && list(&plan["transformations"]).is_empty() && compatible(&self.file, plan)
            && id(&plan["effective_media_file_id"]) == id(&self.file["file_id"]) {
            self.bind_local(LocalRetry::BaseLayer);
            return true
        }
        let session = id(&plan["session_id"]);
        if self.active.as_ref().is_none_or(|a| a.session() != session) {
            desk.stop_session(&self.who, session, None, now);
        }
        if !original && !self.local_only() && !self.needs_same_session() && self.open["recoveryUsed"] != true
            && self.local_allowed(desk) && compatible(&self.file, plan)
            && self.open.get("localP81").is_none() && !self.started
            && self.job.as_ref().is_some_and(|j| matches!(j.then, Then::First)) {
            let selected = plan["selected_tracks"]["audio"]["index"].as_i64();
            self.offer_p81(desk, now, self.sound.or(selected));
        } else {
            self.leave(desk, now, Some(UNAVAILABLE));
        }
        false
    }

    // The failed layer already had a compatible base. Never reopen that
    // layer or pick the same sibling again, even before the first picture.
    pub(super) fn base_after_sibling(&mut self, desk: &mut Desk, now: u64, was: Was) {
        let sound = self.sound.and_then(|at| pick::exact_sound(&self.file, &was.file, at));
        if self.sound.is_some() && sound.is_none() {
            return self.leave(desk, now, Some(super::super::phone::NO_MIX))
        }
        self.file = was.file;
        self.sound = sound.or(was.sound);
        self.state = State::Buffering;
        if !self.local_allowed(desk) { return self.leave(desk, now, Some(UNAVAILABLE)) }
        self.offer_p81(desk, now, self.sound)
    }

    fn offer_p81(&mut self, desk: &mut Desk, now: u64, sound: Option<i64>) {
        let mix = mix(&self.file, sound);
        if mix.is_null() && (sound.is_some() || !list(&self.file["audio_tracks"]).is_empty()) {
            return self.leave(desk, now, Some(super::super::phone::NO_MIX))
        }
        let at = self.pending_seek.as_ref().map_or_else(|| self.seconds(now), |seek| seek.target as f64 / 1000.0);
        let recovery_used = self.started || self.open["recoveryUsed"] == true;
        let mut offer = json!({"is":"over","n":self.who.n,"how":"back","at":at,
            "recoveryUsed":recovery_used, "offerP81":id(&self.file["file_id"]), "sound":sound,"p81Mix":mix,
            "localAudio":self.open.get("localAudio").is_some()});
        self.retry_state(desk, &mut offer);
        self.finish(desk, now, Player::Stops);
        desk.page(offer);
    }

    pub(super) fn p7_failed(&mut self, desk: &mut Desk, now: u64) {
        // The parser can refuse after the first picture was reported.
        if self.open["recoveryUsed"] != true && (failed() || !kept()) && self.open.get("localP81").is_none()
            && self.local_allowed(desk)
            && self.active.as_ref().is_some_and(|a| compatible(&self.file, &a.plan)) {
            if self.local_only() || self.needs_same_session() {
                if !self.retry_in_place(desk, now, LocalRetry::BaseLayer) {
                    self.leave(desk, now, Some(UNAVAILABLE));
                }
                return
            }
            if plx_base::fel::outcome() != plx_base::fel::Outcome::NoFullLayer {
                if let Some(file) = picture::intact_sibling(&self.open, &self.watch, &self.file, self.sound) {
                    if self.switch_copy(desk, now, file, true).is_ok() { return }
                }
            }
            return self.offer_p81(desk, now, self.sound.or_else(|| self.active.as_ref().and_then(Active::sound)))
        }
        self.leave(desk, now, Some(UNAVAILABLE))
    }
}
