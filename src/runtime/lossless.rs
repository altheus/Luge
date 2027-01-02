//! Show local receiver evidence. DTS Enabler owns driver configuration.
use super::{account::profile, client::Session, prefs::local, ui::Ui};
use plx_os::devcaps::Caps;
use plx_os::tv::receiver::{self, Output, Status};
use serde_json::{json, Value};
use std::{cell::{Cell, RefCell}, rc::Weak};

pub(super) fn adult(who: &Session) -> bool {
    !who.temporary() && !profile::childs_app(who.fields())
        && who.fields()["profileIsChild"] == false
        && who.fields()["profileId"].as_str().is_some_and(|s| !s.trim().is_empty())
}

pub(super) fn owner(who: &Session, rows: &[Value]) -> bool {
    adult(who) && profile::household_primary(rows).is_some_and(|p|
        p["isPrimary"] == true && p["id"] == who.fields()["profileId"])
        && rows.iter().filter(|row| row["id"] == who.fields()["profileId"]).count() == 1
        && profile::reported_child(rows, who.fields()["profileId"].as_str().unwrap_or_default()) == Some(false)
}

pub(super) fn current(ui: &Ui, who: &Session) -> bool {
    adult(who) && ui.client().check(who).is_ok()
        && ui.session().is_ok_and(|s| s.same_login(who) && adult(&s)
            && s.fields()["profileId"] == who.fields()["profileId"])
}

pub(super) fn status() -> Status { receiver::menu_status() }

pub(super) fn output(status: Status, mode: &str) -> String {
    if mode == "off" { return "Passthrough off".into() }
    if status.checking { return "Checking…".into() }
    let link = status.link;
    match link.output {
        Output::Unknown => "Unconfirmed".into(),
        Output::Speakers => "TV speakers".into(),
        Output::Bluetooth => "Bluetooth".into(),
        Output::Optical => "Optical".into(),
        Output::Other => "Other output".into(),
        Output::Arc | Output::ArcPending => "HDMI ARC".into(),
        Output::Earc if !link.pass_through => "eARC · Pass Through off".into(),
        Output::Earc if !status.device => "eARC · unavailable".into(),
        Output::Earc => {
            let codecs = match (link.dts_hd > 0, mode != "dts" && link.true_hd > 0) {
                (true, true) => "DTS-HD + TrueHD",
                (true, false) => "DTS-HD",
                (false, true) => "TrueHD",
                _ => "no lossless formats",
            };
            format!("eARC · {codecs}")
        }
    }
}

/// The same output and decoder checks as stream_surround. Track eligibility
/// (channels, sample rate and the selected mix) is decided at Play.
pub(super) fn surround(caps: &Caps, status: Status, mode: &str) -> bool {
    mode != "off" && !status.checking && status.link.dolby_surround()
        && caps.native_audio_track("ac3", 6, 48_000, false)
}

pub(super) fn tv_dts(caps: &Caps, guarded: bool) -> bool {
    !guarded && caps.native_audio_track("dts", 6, 48_000, true)
}

/// Each family of formats and where its sound goes now. Dolby Digital and DD+
/// go to the TV untouched, and LG's own Pass Through setting decides from there.
/// Plain DTS goes to the TV too. DTS Enabler's decoder can pass it on as DTS
/// (dts_restore_plus #112), which Luge can't confirm, so name the owner instead.
pub(super) fn formats(status: Status, mode: &str, caps: &Caps, guarded: bool) -> [(&'static str, String); 5] {
    let link = status.link;
    let decoded = if status.checking { "Checking…" }
        else if surround(caps, status, mode) { "Dolby Digital 5.1" }
        else { "Stereo" };
    let route = |width: u8, wanted: bool, fallback: &str| {
        if wanted && !status.checking && link.ready() && status.device && width > 0 {
            format!("Passthrough · up to {width} ch")
        } else { fallback.to_owned() }
    };
    let core = mode == "auto" && status.dts_core && !guarded;
    let native = tv_dts(caps, guarded);
    let extension = if status.checking { "Checking…" }
        else if core { "DTS core · 5.1" }
        else if native { "DTS core · TV" }
        else { decoded };
    let dolby = if status.checking { "Checking…" }
        else if link.pass_through && matches!(link.output, Output::Arc | Output::ArcPending | Output::Earc | Output::Optical) { "LG Pass Through" }
        else { "LG sound settings" };
    [
        ("Dolby Digital, DD+ and DD+ Atmos", dolby.into()),
        ("TrueHD and TrueHD Atmos", route(link.true_hd, matches!(mode, "auto" | "dts_truehd"), decoded)),
        ("DTS-HD and DTS:X", route(link.dts_hd, mode != "off" && !guarded, extension)),
        ("DTS", if status.checking { "Checking…" }
            else if core { "Passthrough · 5.1" }
            else if native {
                if caps.dts_restored { "DTS Enabler" } else { "TV sound settings" }
            } else { decoded }.into()),
        ("Multichannel FLAC, ALAC and PCM", decoded.into()),
    ]
}

pub(super) fn reason(status: Status, mode: &str) -> &'static str {
    if mode == "off" { return "Passthrough is off. Luge will play a compatible track or decode the sound." }
    if status.checking { return "Checking the audio output and receiver…" }
    if status.link.output == Output::Unknown {
        return "Audio output unconfirmed. Check DTS Enabler and Luge’s eARC access, then press OK to check again."
    }
    if status.link.output != Output::Earc {
        return "For lossless passthrough, connect a compatible receiver and turn on eARC in LG Sound settings."
    }
    if !status.link.pass_through { return "Set Digital Sound Output to Pass Through in LG Sound settings." }
    if !status.link.ready() { return "The receiver hasn’t confirmed a supported lossless format. Auto uses compatible audio." }
    if !status.device {
        return match plx_os::tv::sound::route_problem() {
            plx_os::tv::sound::RouteProblem::Settings => "The TV’s eARC driver has a setting that lossless audio can’t use. Turn DTS Enabler off and on again.",
            _ => "Luge can’t reach the TV’s eARC driver. Check that DTS Enabler is on, then restart the TV.",
        }
    }
    if matches!(mode, "dts" | "dts_truehd") && receiver::assumed() {
        return "Always tries up to 7.1 even if the receiver reports fewer channels or hasn’t confirmed the format."
    }
    match mode {
        "dts" if status.link.dts_hd == 0 => "DTS-HD passthrough is unavailable on this connection.",
        "dts" => "Luge sends DTS-HD to the receiver and uses compatible audio for other tracks.",
        "dts_truehd" if status.link.dts_hd == 0 => "Luge can send TrueHD. DTS-HD passthrough is unavailable.",
        "dts_truehd" if status.link.true_hd == 0 => "Luge can send DTS-HD. TrueHD passthrough is unavailable.",
        "dts_truehd" => "Luge sends DTS-HD and TrueHD to the receiver.",
        _ => "Auto sends each supported mix to the receiver and uses compatible audio for other tracks.",
    }
}

pub(super) fn mode(ui: &Ui) -> &'static str {
    local::local_force_audio_passthrough(&ui.saved().store.borrow())
}

// A login lifetime and profile, never a copy of the account credentials.
// A new profile must not inherit a pending Settings confirmation.
#[derive(Default)]
pub(super) struct Controller {
    authority: RefCell<Option<(Weak<()>, String)>>,
    revoked: Cell<u64>,
}

impl Controller {
    pub fn end_viewer(&self) {
        self.authority.take();
        self.revoked.set(self.revoked.get().wrapping_add(1));
    }

    pub fn observe(&self, ui: &Ui, who: &Session, rows: &[Value]) {
        if !current(ui, who) { return }
        let login = ui.saved().edit(|registry,store| registry.selected_lifetime(store));
        if let Some(login) = login.filter(|_| owner(who, rows)) {
            if !self.primary(ui,who) { ui.end_debug(); self.end_viewer(); }
            self.authority.replace(Some((login, who.fields()["profileId"].as_str().unwrap_or_default().into())));
        } else {
            ui.end_debug();
            self.end_viewer();
        }
    }

    pub fn primary(&self, ui: &Ui, who: &Session) -> bool {
        if !current(ui, who) { return false }
        let active = ui.saved().edit(|registry,store| registry.selected_lifetime(store));
        self.authority.borrow().as_ref().is_some_and(|(login,id)| {
            active.is_some_and(|a| a.ptr_eq(login)) && who.fields()["profileId"] == id.as_str()
        })
    }

    pub async fn confirm_owner(&self, ui: &Ui, who: &Session, visible: &dyn Fn() -> bool) -> bool {
        let revision = self.revoked.get();
        let live = || visible() && revision == self.revoked.get() && self.primary(ui, who);
        if !live() { return false }
        let Some(login) = ui.saved().edit(|registry,store| registry.selected_lifetime(store)) else { return false };
        let Ok(Value::Array(rows)) = ui.client().guarded(who,"profiles",json!({}),&live).await else { return false };
        if !live() { return false }
        crate::runtime::entry::observe_profiles(ui,who,&login,&rows).is_some() && live() && owner(who,&rows)
    }

}

#[cfg(test)]
mod tests {
    use super::*;
    use std::rc::Rc;
    use crate::runtime::client::fixture::{viewer, Fixture};

    #[test]
    fn a_late_child_restriction_retires_authority_even_if_saving_fails() {
        for writable in [false, true] {
            let f = if writable { Fixture::writable(viewer()) } else { Fixture::new(viewer()) };
            let ui = Ui::fixture(&f);
            let who = ui.session().unwrap();
            let login = f.saved.edit(|reg,s| reg.selected_lifetime(s)).unwrap();
            let c = ui.lossless();
            c.observe(&ui,&who,&[json!({"id":"one","isChild":false,"hasPin":true,"isPrimary":true})]);
            let before = c.revoked.get();
            let rows = [json!({"id":"one","isChild":true})];
            let stale = Rc::new(());
            use crate::runtime::entry::observe_profiles;
            assert!(observe_profiles(&ui,&who,&Rc::downgrade(&stale),&rows).is_none());
            assert!(c.primary(&ui,&who));
            assert_eq!(before,c.revoked.get());
            observe_profiles(&ui,&who,&login,&rows);
            assert_eq!(f.saved.active().unwrap()["profileIsChild"],true);
            assert!(c.authority.borrow().is_none());
            assert_ne!(before,c.revoked.get());
            assert!(!c.primary(&ui,&who));
        }
    }
}
