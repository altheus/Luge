//! A compatible original can lose its enhancement layer only for this play.
use super::*;

const UNAVAILABLE: &str = "This TV can’t play this Dolby Vision Profile 7 version. Choose another version.";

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

pub(super) fn known(file: &Value, source: &Value) -> bool {
    num(&file["video_tracks"][0]["dv_profile"]) == Some(7.0)
        || num(&source["dolby_vision_profile"]) == Some(7.0)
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
        track["language"], track["title"], track["embedded_title"], track["commentary"], track["is_commentary"],
        track["sample_rate"], track["audio_description"], track["descriptive"], track["is_descriptive"],
        track["hearing_impaired"], track["label"]])
}

impl Play {
    pub(super) fn p7(&self) -> bool {
        known(&self.file, self.active.as_ref().map_or(&Value::Null, |a| &a.plan["source"]))
            || self.ordered_file == id(&self.file["file_id"])
                && self.order.as_ref().and_then(|o| o.video.dolby_vision).is_some_and(|d| d.profile == 7)
            || self.open.get("localP81").is_some()
    }

    fn local_allowed(&self, desk: &Desk) -> bool {
        !self.converting() && !self.who.temporary && !self.open["remote"].is_object()
            && self.open["room"].is_null() && self.open["video"]["hdr"] != false
            && self.open["video"]["dolbyVision"] != false
            && Parts::of(&self.watch, &self.file).is_none()
            && transcode::allowed(&self.file, &desk.kept)
    }

    // Only the explicit, file-pinned re-entry can arm the demuxer. No grant
    // survives a copy change or a server-converted run.
    pub(super) fn local_p81(&self, desk: &Desk, plan: &Value) -> bool {
        self.open.get("localP81").is_some() && self.pinned() && self.local_allowed(desk) && compatible(&self.file, plan)
            && self.open["localP81"].as_str() == Some(id(&self.file["file_id"]).as_str())
            && id(&self.open["choices"]["fileId"]) == id(&self.file["file_id"])
            && id(&plan["effective_media_file_id"]) == id(&self.file["file_id"])
    }

    pub(super) fn check_p7(&mut self, desk: &mut Desk, now: u64, plan: &Value) -> bool {
        if self.converting() {
            // The caller already validated this separately approved HLS recipe.
            return self.open.get("localP81").is_none()
        }
        let local = self.local_p81(desk, plan);
        let original = kept();
        // Loading the approved stream may restore native capability. A link
        // renewal still belongs to the existing order and its chosen route.
        let continuing = self.ordered_file == id(&self.file["file_id"])
            && self.order.as_ref().is_some_and(|o| o.local_p81);
        if compatible(&self.file, plan)
            && (local || list(&plan["transformations"]).is_empty())
            && (original && self.open.get("localP81").is_none() || local && (!original || continuing)) {
            return true
        }
        let session = id(&plan["session_id"]);
        if self.active.as_ref().is_none_or(|a| a.session() != session) {
            desk.stop_session(&self.who, session, None, now);
        }
        if !original && self.local_allowed(desk) && compatible(&self.file, plan)
            && self.open.get("localP81").is_none() && !self.started
            && self.job.as_ref().is_some_and(|j| matches!(j.then, Then::First)) {
            let selected = plan["selected_tracks"]["audio"]["index"].as_i64();
            self.offer_p81(desk, now, self.sound.or(selected));
        } else {
            self.leave(desk, now, Some(UNAVAILABLE));
        }
        false
    }

    fn offer_p81(&mut self, desk: &mut Desk, now: u64, sound: Option<i64>) {
        let mix = mix(&self.file, sound);
        if mix.is_null() && (sound.is_some() || !list(&self.file["audio_tracks"]).is_empty()) {
            return self.leave(desk, now, Some(super::super::phone::NO_MIX))
        }
        let at = self.seconds(now);
        self.finish(desk, now, Player::Stops);
        desk.page(json!({"is":"over","n":self.who.n,"how":"back","at":at,
            "offerP81":id(&self.file["file_id"]), "sound":sound,"p81Mix":mix}));
    }

    pub(super) fn p7_failed(&mut self, desk: &mut Desk, now: u64) {
        if !self.started && !kept() && self.open.get("localP81").is_none()
            && self.local_allowed(desk)
            && self.active.as_ref().is_some_and(|a| compatible(&self.file, &a.plan)) {
            return self.offer_p81(desk, now, self.sound.or_else(|| self.active.as_ref().and_then(Active::sound)))
        }
        self.leave(desk, now, Some(UNAVAILABLE))
    }
}
