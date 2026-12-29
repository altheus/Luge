//! Device-local audio setup. Neither a server preference, a phone request nor
//! the mere presence of a track can give permission to change this television.
use super::{account::profile, client::Session, prefs::local, ui::Ui};
use crate::store::Save;
use plx_os::tv::{lossless::{self, Action, Outcome, Problem}, receiver::{self, Link, Output, Status}};
use serde_json::{json, Value};
use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
    sync::{atomic::{AtomicBool, Ordering}, mpsc::{sync_channel, TryRecvError}, Arc},
    time::{Duration, Instant},
};

const RECORD: &str = "luge-lossless-consent-v1";
pub(super) const TITLE: &str = "Enable lossless audio?";
pub(super) const PROMPT: &str = "Homebrew Channel uses root for eARC setup, checks and auto repair. It may download a verified kernel driver that runs until restart.";
pub(super) const REVOKE: &str = "Remove access in Playback → Advanced.";
pub(super) const DETAILS: &str = "Homebrew Channel will use root to set up, check and automatically repair Luge’s eARC access. If needed, it will download and load a verified kernel driver that runs until the TV restarts. You can remove access in Playback → Advanced.";
pub(super) const ACCEPT: &str = "Enable lossless audio";
pub(super) const LATER: &str = "Maybe later";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Consent { Ask, Later, Approved, Cleanup }

pub(crate) fn restore_audio_permission(store: &crate::store::Store) {
    receiver::hold_access(Consent::parse(store.get(RECORD).as_deref()) == Consent::Cleanup);
}

impl Consent {
    fn parse(value: Option<&str>) -> Self {
        match value {
            Some("approved") => Self::Approved,
            Some("later") => Self::Later,
            None => Self::Ask,
            _ => Self::Cleanup,
        }
    }

    fn word(self) -> &'static str {
        match self {
            Self::Approved => "approved",
            Self::Later => "later",
            Self::Cleanup => "cleanup",
            Self::Ask => "ask",
        }
    }

    // A restart can expose an approval whose rename succeeded but whose
    // directory sync failed. Never infer durability from that read alone.
    fn authorise_repair(self, persist: impl FnOnce(Self) -> Save) -> Result<(), &'static str> {
        if self != Self::Approved { return Err(words(Problem::Consent)) }
        if persist(self) != Save::Durable {
            return Err("Couldn’t confirm saved permission. Repair hasn’t started. Check Playback settings after restart.")
        }
        Ok(())
    }
}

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

pub(super) fn status() -> Status { receiver::current() }

pub(super) async fn prerequisites(ui: &Ui, current: impl Fn() -> bool) -> Result<(),Problem> {
    let (tx,rx) = sync_channel(1);
    if !plx_base::task::spawn_small("audio-support", move || { let _ = tx.send(lossless::prerequisites_now()); }) {
        return Err(Problem::Unavailable)
    }
    for _ in 0..45 {
        if !current() { return Err(Problem::Cancelled) }
        match rx.try_recv() {
            Ok(answer) => return answer,
            Err(TryRecvError::Disconnected) => return Err(Problem::Unavailable),
            Err(TryRecvError::Empty) => ui.delay(100).await,
        }
    }
    Err(Problem::Unavailable)
}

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
        Output::Arc => "HDMI ARC".into(),
        Output::Earc if !link.pass_through => "eARC · Pass Through off".into(),
        Output::Earc => {
            let codecs = match (link.dts_hd > 0, link.true_hd > 0) {
                (true, true) => "DTS-HD + TrueHD",
                (true, false) => "DTS-HD",
                (false, true) => "TrueHD",
                _ => "no lossless formats",
            };
            format!("eARC · {codecs}")
        }
    }
}

pub(super) fn reason(status: Status, mode: &str) -> &'static str {
    if mode == "off" { return "Passthrough is off. Luge will play a compatible track or decode the sound." }
    if receiver::held() { return "Lossless audio is unavailable until Luge’s setup or removal finishes." }
    if status.checking { return "Checking the selected output and the receiver’s supported formats." }
    if status.link.output != Output::Earc { return "No active eARC receiver detected. Luge will avoid lossless passthrough." }
    if !status.link.pass_through { return "LG Digital Sound Output must be set to Pass Through. Luge won’t change TV settings." }
    if !status.link.ready() { return "The receiver hasn’t confirmed a supported lossless format. Auto will use compatible audio." }
    if !status.device { return "The receiver is ready. Luge still needs access on this TV to send lossless audio." }
    match mode {
        "dts" => "DTS passthrough is required. Other formats will use compatible audio.",
        "dts_truehd" => "DTS and TrueHD passthrough are required. Luge will ask before decoding instead.",
        _ => "Auto sends each supported mix to the receiver and uses compatible audio for other tracks.",
    }
}

pub(super) fn mode(ui: &Ui) -> &'static str {
    local::local_force_audio_passthrough(&ui.saved().store.borrow())
}

/// Offer assistance only for a matching mix on the local film page. The player
/// makes its own fresh decision at Play, including when setup is declined.
pub(super) fn eligible(file: &Value, choices: &Value, mode: &str, link: Link) -> bool {
    if !link.ready() || !matches!(mode, "" | "auto" | "dts" | "dts_truehd") { return false }
    let track = crate::silo::setup_audio(file, choices);
    track.is_some_and(|row| candidate(row, mode) && link.supports(
        row["codec"].as_str().unwrap_or_default(), row["channels"].as_i64().unwrap_or_default()))
}

pub(super) fn candidate(row: &Value, mode: &str) -> bool {
    let codec = row["codec"].as_str().unwrap_or_default();
    if !matches!(row["channels"].as_i64(), Some(1..=8)) { return false }
    match plx_os::devcaps::audio_codec_id(codec).as_ref() {
        "truehd" => matches!(mode, "" | "auto" | "dts_truehd"),
        "dts" => matches!(mode, "" | "auto" | "dts" | "dts_truehd")
            && matches!(row["sample_rate"].as_u64(), Some(48_000 | 96_000 | 192_000))
            && plx_os::devcaps::has_dts_extension(codec, row["profile"].as_str().unwrap_or_default()),
        _ => false,
    }
}

type Active = Rc<RefCell<Option<(Action, Arc<AtomicBool>)>>>;

// Reserve synchronously at the local button press. A delayed profiles reply
// must never create a new Enable request after an intervening withdrawal.
pub(super) struct Request {
    slot: Active,
    action: Action,
    token: Arc<AtomicBool>,
    recorded: Save,
}

impl Request {
    fn current(&self) -> bool {
        self.token.load(Ordering::Acquire) && self.owns_slot()
    }

    fn owns_slot(&self) -> bool {
        self.slot.borrow().as_ref().is_some_and(|(_,token)| Arc::ptr_eq(token, &self.token))
    }
}

impl Drop for Request {
    fn drop(&mut self) {
        if self.action != Action::Remove { self.token.store(false, Ordering::Release); }
        if self.owns_slot() { self.slot.take(); }
    }
}

#[derive(Default)]
pub(super) struct Controller {
    inflight: Active,
    approved_check: RefCell<Option<lossless::Approval>>,
    // A login lifetime and profile, never a copy of the account credentials.
    authority: RefCell<Option<(Weak<()>, String)>>,
    revoked: Cell<u64>,
    withdrawn: Cell<bool>,
    attempted: Cell<bool>,
}

impl Controller {
    pub fn end_viewer(&self) {
        self.approved_check.take();
        self.authority.take();
        // A returning owner must acquire a new live check. Durable opt-outs
        // and pending removal still suppress any automatic work.
        self.attempted.set(false);
        self.revoked.set(self.revoked.get().wrapping_add(1));
        self.cancel();
    }

    pub fn local_viewing(&self, ui: &Ui, who: &Session) -> Option<lossless::Viewing> {
        if self.state(ui) != Consent::Approved || !self.primary(ui, who) || mode(ui) == "off" {
            return None
        }
        self.approved_check.borrow().as_ref().map(lossless::Approval::viewing)
    }

    pub fn observe(&self, ui: &Ui, who: &Session, rows: &[Value]) {
        if !current(ui, who) { return }
        let login = ui.saved().edit(|registry,store| registry.selected_lifetime(store));
        if let Some(login) = login.filter(|_| owner(who, rows)) {
            if !self.primary(ui,who) { self.end_viewer(); }
            self.authority.replace(Some((login, who.fields()["profileId"].as_str().unwrap_or_default().into())));
        } else {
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

    // Neither a sidebar cache nor an editor's earlier response grants authority
    // to change audio access. Superseded evidence cancels the outstanding job.
    async fn confirm_owner(&self, ui: &Ui, who: &Session, visible: &dyn Fn() -> bool) -> bool {
        let revision = self.revoked.get();
        let live = || visible() && revision == self.revoked.get() && self.primary(ui, who);
        if !live() { return false }
        let Some(login) = ui.saved().edit(|registry,store| registry.selected_lifetime(store)) else { return false };
        let Ok(Value::Array(rows)) = ui.client().guarded(who,"profiles",json!({}),&live).await else { return false };
        if !live() { return false }
        crate::runtime::entry::observe_profiles(ui,who,&login,&rows).is_some() && live() && owner(who,&rows)
    }

    pub fn busy(&self) -> bool { self.inflight.borrow().is_some() }
    pub fn removing(&self) -> bool { matches!(*self.inflight.borrow(), Some((Action::Remove, _))) }

    pub fn state(&self, ui: &Ui) -> Consent {
        if self.withdrawn.get() { return Consent::Cleanup }
        Consent::parse(ui.saved().store.borrow().get(RECORD).as_deref())
    }

    fn save(&self, ui: &Ui, consent: Consent) -> Save {
        if consent == Consent::Cleanup {
            self.approved_check.take();
            receiver::hold_access(true);
        }
        let saved = ui.saved().store.borrow_mut().save_audio_approval(RECORD, consent.word());
        if saved == Save::Durable {
            self.withdrawn.set(false);
            receiver::hold_access(consent == Consent::Cleanup);
        } else if consent != Consent::Later || receiver::held() {
            self.withdrawn.set(true);
            receiver::hold_access(true);
        }
        saved
    }

    pub fn postpone(&self, ui: &Ui) {
        if !self.busy() && self.state(ui) == Consent::Ask {
            self.attempted.set(true);
            self.save(ui, Consent::Later);
        }
    }

    pub fn opportunity(&self, ui: &Ui) -> Option<Action> {
        if self.busy() || self.attempted.get() || mode(ui) == "off" { return None }
        match self.state(ui) {
            Consent::Ask => Some(Action::Enable),
            Consent::Approved => Some(Action::Repair),
            Consent::Cleanup | Consent::Later => None,
        }
    }

    pub fn cancel(&self) {
        if let Some((Action::Enable | Action::Repair, token)) = self.inflight.borrow().as_ref() {
            token.store(false, Ordering::Release);
        }
    }

    fn reserve(&self, action: Action) -> Option<Request> {
        if self.removing() || self.busy() && action != Action::Remove { return None }
        self.cancel();
        let token = Arc::new(AtomicBool::new(true));
        self.inflight.replace(Some((action, token.clone())));
        Some(Request { slot: self.inflight.clone(), token, action, recorded: Save::Durable })
    }

    pub fn request(&self, ui: &Ui, who: &Session, action: Action) -> Option<Request> {
        if !self.primary(ui, who) { return None }
        let mut request = self.reserve(action)?;
        // The current local owner can stop automatic repair immediately.
        // Privileged removal still requires a fresh owner check below.
        if action == Action::Remove {
            self.withdrawn.set(true);
            request.recorded = self.save(ui, Consent::Cleanup);
        }
        Some(request)
    }

    /// The caller attests a current local owner before starting the job. Restrict
    /// further work if the owner, page, or consent changes during a blocking call.
    pub async fn run(&self, ui: &Ui, who: &Session, request: Request, visible: &dyn Fn() -> bool) -> &'static str {
        let action = request.action;
        let local = || request.current() && visible();
        if !self.confirm_owner(ui, who, &local).await {
            if action == Action::Remove { return removal_pending(request.recorded) }
            if !request.current() { return words(Problem::Cancelled) }
            return "Couldn’t confirm the primary adult profile. Audio setup hasn’t changed."
        }
        if !local() { return words(Problem::Cancelled) }
        let state = self.state(ui);
        match action {
            Action::Enable if !matches!(state, Consent::Ask | Consent::Later) => return words(Problem::Consent),
            // The owner can explicitly remove an older installation's
            // receipt even if reinstalling Luge erased its local preferences.
            _ => {}
        }
        if action != Action::Remove && mode(ui) == "off" { return words(Problem::Cancelled); }
        if action == Action::Repair {
            if let Err(message) = state.authorise_repair(|approved| self.save(ui, approved)) {
                return message
            }
        }
        // Persist a non-repairing state *before* enable or removal. Even a crash
        // or a late service reply can then only leave cleanup pending.
        if action == Action::Enable {
            self.withdrawn.set(true);
            if self.save(ui, Consent::Cleanup) != Save::Durable {
                return "Can’t confirm saved permission on this TV. Setup hasn’t started. Check Advanced before trying again.";
            }
        }
        self.attempted.set(true);
        let allowed = || request.current() && (action == Action::Remove || (self.primary(ui, who) && visible() && mode(ui) != "off"));
        let result = worker(ui, request.token.clone(), action, &allowed).await;
        if !request.owns_slot() { return words(Problem::Cancelled) }
        let result = if action != Action::Remove && !allowed() {
            Err(Problem::Cancelled)
        } else { result };
        match result {
            Ok((Outcome::Removed, _)) => {
                if self.save(ui, Consent::Later) == Save::Durable {
                    "Luge’s setup was removed. Other providers and shared drivers can stay active."
                } else { "Luge’s setup was removed. Couldn’t confirm the saved change. Check Advanced after restart." }
            }
            Ok((Outcome::Ready, check)) => {
                let saved = if action == Action::Repair { Save::Durable } else { self.save(ui, Consent::Approved) };
                match saved {
                    Save::Durable => {
                        self.approved_check.replace(check);
                        "Lossless audio is ready for supported mixes."
                    }
                    Save::VisibleUnconfirmed => "Couldn’t confirm saved permission. Automatic repair may remain enabled after restart. Choose Remove in Advanced to withdraw it.",
                    Save::Rejected => "Permission wasn’t saved. Audio access is blocked. Choose Remove in Advanced before trying again.",
                }
            }
            Ok((Outcome::Existing, _)) => {
                let saved = if action == Action::Enable { self.save(ui, Consent::Later) } else { Save::Durable };
                unchanged_provider(saved, None)
            }
            Err(p) => {
                if action == Action::Enable && matches!(p, Problem::Unsupported | Problem::NoRoot |
                    Problem::Unavailable | Problem::Receiver | Problem::OtherProvider | Problem::Download |
                    Problem::Integrity | Problem::Busy) {
                    return unchanged_provider(self.save(ui, Consent::Later), Some(p))
                }
                if action == Action::Repair && p == Problem::Consent {
                    self.withdrawn.set(true);
                    self.save(ui, Consent::Cleanup);
                    return "The saved approval no longer matches. Remove Luge’s audio access in Advanced before enabling it again."
                }
                if action == Action::Remove { removal_pending(request.recorded) }
                else { words(p) }
            }
        }
    }
}

fn removal_pending(recorded: Save) -> &'static str {
    match recorded {
        Save::Durable => "Automatic repair is off. Cleanup is pending. Try Remove again in Advanced.",
        Save::VisibleUnconfirmed => "Couldn’t confirm saved changes or removal. Repair may resume after restart. Try Remove again in Advanced.",
        Save::Rejected => "Couldn’t save the change or confirm removal. Repair may resume after restart. Try Remove again before closing Luge.",
    }
}

fn download(url: &str, size: usize) -> Option<Vec<u8>> {
    use plx_net::net::{request, Timeouts};
    let budget = Timeouts { connect_s: 4, total_s: 12, total_ms: 0, low_speed_bps: 64, low_speed_s: 4 };
    let reply = request(url, &[], "GET", None, budget, false, Some(size), None)?;
    (reply.status == 200).then_some(reply.body)
}

async fn worker(ui: &Ui, token: Arc<AtomicBool>, action: Action, allowed: &dyn Fn() -> bool)
    -> Result<(Outcome, Option<lossless::Approval>), Problem> {
    let (tx, rx) = sync_channel(1);
    let permit = token.clone();
    std::thread::Builder::new().name("lossless-setup".into()).stack_size(512 * 1024).spawn(move || {
        let _ = tx.send(lossless::run(action, || permit.load(Ordering::Acquire), download));
    }).map_err(|_| Problem::Unavailable)?;
    let start = Instant::now();
    loop {
        if !allowed() { token.store(false, Ordering::Release); }
        match rx.try_recv() {
            Ok(answer) => return answer,
            Err(TryRecvError::Disconnected) => return Err(Problem::Unconfirmed),
            Err(TryRecvError::Empty) => {}
        }
        if start.elapsed() > Duration::from_secs(90) {
            token.store(false, Ordering::Release);
            return Err(Problem::Unconfirmed);
        }
        ui.delay(100).await;
    }
}

fn unchanged_provider(saved: Save, failure: Option<Problem>) -> &'static str {
    match saved {
        Save::Durable => failure.map(words).unwrap_or("Luge already has access to a compatible audio provider."),
        Save::Rejected | Save::VisibleUnconfirmed =>
            "Couldn’t confirm the saved change. Lossless access is blocked for now. Choose Remove in Advanced before trying again.",
    }
}

pub(super) fn words(problem: Problem) -> &'static str {
    match problem {
        Problem::Cancelled => "Audio setup stopped. Check Playback settings before trying again.",
        Problem::Busy => "An audio setup is already in progress.",
        Problem::Unsupported => "This TV or firmware hasn’t been verified for lossless audio setup.",
        Problem::Receiver => "No compatible eARC receiver with Pass Through was detected.",
        Problem::Unavailable => "Homebrew Channel is unavailable. Luge can still decode audio.",
        Problem::NoRoot => "Lossless audio setup needs Homebrew Channel with root access.",
        Problem::OtherProvider => "An existing audio provider is incompatible. Luge left it unchanged.",
        Problem::Unconfirmed => "Couldn’t confirm audio setup. Check Playback settings before trying again.",
        Problem::Download => "Couldn’t download the audio driver. Try again in Playback settings.",
        Problem::Integrity => "The audio driver didn’t pass verification. Luge won’t load it.",
        Problem::Access => "Luge couldn’t verify audio access. Check Playback settings.",
        Problem::Consent => "Automatic repair needs a new approval in Playback settings.",
    }
}

pub(super) fn sheet() -> Value {
    json!({"kind":"ask","title":TITLE,"text":DETAILS,
        "buttons":[{"label":LATER,"danger":false},{"label":ACCEPT,"danger":false}]})
}

#[cfg(test)]
mod tests {
    use super::*;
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
            let request = c.request(&ui,&who,Action::Repair).unwrap();
            let before = c.revoked.get();
            let rows = [json!({"id":"one","isChild":true})];
            let stale = Rc::new(());
            use crate::runtime::entry::observe_profiles;
            assert!(observe_profiles(&ui,&who,&Rc::downgrade(&stale),&rows).is_none());
            assert!(request.current() && c.primary(&ui,&who));
            assert_eq!(before,c.revoked.get());
            observe_profiles(&ui,&who,&login,&rows);
            assert_eq!(f.saved.active().unwrap()["profileIsChild"],true);
            assert!(!request.current());
            assert!(c.authority.borrow().is_none());
            assert_ne!(before,c.revoked.get());
            assert!(c.request(&ui,&who,Action::Repair).is_none());
        }
    }

    #[test]
    fn returning_primary_can_recheck_once_without_reusing_a_previous_viewing() {
        for consent in [Consent::Approved, Consent::Later, Consent::Cleanup] {
            let f = Fixture::writable(viewer());
            let ui = Ui::fixture(&f);
            let who = ui.session().unwrap();
            let c = ui.lossless();
            let primary = [json!({"id":"one","isChild":false,"hasPin":true,"isPrimary":true})];
            c.observe(&ui,&who,&primary);
            assert_eq!(f.saved.store.borrow_mut().save_audio_approval(RECORD,consent.word()),Save::Durable);
            c.attempted.set(true);
            c.observe(&ui,&who,&primary);
            assert_eq!(c.opportunity(&ui),None);
            c.observe(&ui,&who,&[]);
            assert!(c.request(&ui,&who,Action::Repair).is_none());
            c.observe(&ui,&who,&primary);
            assert!(c.primary(&ui,&who));
            assert!(c.local_viewing(&ui,&who).is_none());
            assert_eq!(c.opportunity(&ui),(consent == Consent::Approved).then_some(Action::Repair));
            c.attempted.set(true);
            assert_eq!(c.opportunity(&ui),None);
        }
    }

    #[test]
    fn repair_after_relaunch_requires_a_new_durable_save_of_an_existing_approval() {
        use crate::store::Store;
        for state in [Consent::Ask, Consent::Cleanup, Consent::Later] {
            assert!(state.authorise_repair(|_| panic!("must not promote consent")).is_err());
        }
        let media = std::env::temp_dir().join(format!("luge-repair-{}", std::process::id()));
        std::fs::create_dir_all(media.join("developer")).unwrap();
        let open = || Store::open_tv(&media, "test-repair");
        let mut store = open();
        assert_eq!(store.save_audio_approval(RECORD, "cleanup"), Save::Durable);
        assert_eq!(store.fail_audio_sync(RECORD, "approved"), Save::VisibleUnconfirmed);
        drop(store);

        let mut dispatches = 0;
        let mut reopened = open();
        let state = Consent::parse(reopened.get(RECORD).as_deref());
        assert_eq!(state, Consent::Approved);
        if state.authorise_repair(|c| reopened.fail_audio_sync(RECORD, c.word())).is_ok() { dispatches += 1 }
        if state.authorise_repair(|c| reopened.save_audio_approval(RECORD, c.word())).is_ok() { dispatches += 1 }
        assert_eq!(dispatches, 0, "neither a visible rename nor a rejected write permits repair");

        let mut recovered = open();
        let state = Consent::parse(recovered.get(RECORD).as_deref());
        if state.authorise_repair(|c| recovered.save_audio_approval(RECORD, c.word())).is_ok() { dispatches += 1 }
        assert_eq!(dispatches, 1);
        std::fs::remove_dir_all(media).unwrap();
    }

    #[test]
    fn existing_or_unchanged_access_is_never_promised_after_an_uncertain_save() {
        for saved in [Save::Rejected,Save::VisibleUnconfirmed] {
            for problem in [None, Some(Problem::Download), Some(Problem::NoRoot)] {
                let status = unchanged_provider(saved,problem);
                assert!(status.contains("blocked") && status.contains("Remove"));
            }
        }
        assert!(unchanged_provider(Save::Durable,None).contains("already has access"));
        assert_eq!(unchanged_provider(Save::Durable,Some(Problem::NoRoot)),words(Problem::NoRoot));
    }

    #[test]
    fn uncertain_removal_never_promises_a_durable_revocation() {
        for saved in [Save::Rejected, Save::VisibleUnconfirmed] {
            assert!(removal_pending(saved).contains("may resume"));
        }
        assert!(removal_pending(Save::Durable).contains("repair is off"));
    }

    #[test]
    fn removal_supersedes_earlier_owner_lookups_in_either_reply_order() {
        for action in [Action::Enable, Action::Repair] {
            for old_first in [true, false] {
                let c = Controller::default();
                let earlier = c.reserve(action).unwrap();
                assert!(earlier.current());
                assert!(c.reserve(Action::Enable).is_none());
                let remove = c.reserve(Action::Remove).unwrap();
                assert!(!earlier.current());
                assert!(remove.current() && c.removing());
                assert!(c.reserve(Action::Repair).is_none());
                if old_first {
                    drop(earlier);
                    assert!(remove.current());
                    drop(remove);
                } else {
                    drop(remove);
                    assert!(!earlier.current() && !c.busy());
                    let later = c.reserve(Action::Enable).unwrap();
                    drop(earlier);
                    assert!(later.current());
                }
                assert!(!c.busy());
            }
        }
    }

    #[test]
    fn no_implicit_consent_and_no_accidental_cancellation_of_removal() {
        assert_eq!(Consent::parse(None), Consent::Ask);
        assert_eq!(Consent::parse(Some("later")), Consent::Later);
        assert_eq!(Consent::parse(Some("approved")), Consent::Approved);
        for value in ["", "approved ", "unknown", "cleanup", "true"] {
            assert_eq!(Consent::parse(Some(value)),Consent::Cleanup);
        }
        let c = Controller::default();
        for action in [Action::Enable,Action::Repair,Action::Remove] {
            let token = Arc::new(AtomicBool::new(true));
            c.inflight.replace(Some((action, token.clone())));
            assert!(c.busy());
            assert_eq!(c.removing(), action == Action::Remove);
            c.cancel();
            assert_eq!(token.load(Ordering::Acquire),action == Action::Remove);
        }
    }

    #[test]
    fn setup_uses_the_players_unique_stream_on_the_opened_copy() {
        let link = Link { output:Output::Earc,pass_through:true,dts_hd:0,true_hd:8 };
        let mut file = json!({"file_id":11,"audio_tracks":[
            {"index":8.0,"codec":"truehd","channels":8,"default":true},
            {"index":0,"codec":"ac3","channels":6}]});
        let offer = |file:&Value,choices:Value| eligible(file,&choices,"auto",link);
        assert!(!offer(&file,json!({"audioIndex":0})));
        assert!(offer(&file,json!({"audioIndex":8.0})));
        assert!(!offer(&file,json!({"fileId":12,"audioIndex":8})));
        assert!(!offer(&file,json!({"audioIndex":0.5})));
        assert!(!offer(&file,json!({"audioIndex":"8"})));
        file["effective_audio_track_index"] = json!(0.0);
        assert!(!offer(&file,json!({})));
        file["audio_tracks"][0]["index"] = json!(0);
        assert!(!offer(&file,json!({"audioIndex":0})));
        assert!(!offer(&file,json!({})));
        file["audio_tracks"][1]["index"] = json!(4);
        file["audio_tracks"][0]["index"] = Value::Null;
        assert!(offer(&file,json!({"audioIndex":0})));
        file["audio_tracks"][0]["index"] = json!("invalid");
        assert!(!offer(&file,json!({"audioIndex":0})));
    }

    #[test]
    fn setup_checks_the_requested_mix_and_each_format_separately() {
        let mut link = Link { output:Output::Earc,pass_through:true,dts_hd:6,true_hd:0 };
        let movie = json!({"audio_tracks":[
            {"index":7,"codec":"aac","channels":2,"default":true},
            {"index":1,"codec":"dts","channels":6,"profile":"DTS-HD MA","sample_rate":48000},
            {"index":2,"codec":"truehd","channels":8},
            {"index":3,"codec":"dtsma","channels":8,"sample_rate":96000},
            {"index":5,"codec":"dts","profile":"Main","channels":6,"sample_rate":48000},
            {"index":6,"codec":"dtshd","channels":6,"sample_rate":44100},
            {"index":8,"codec":"dca-ma","channels":6,"sample_rate":192000}
        ]});
        let takes = |i,mode,link| eligible(&movie,&json!({"audioIndex":i}),mode,link);
        assert!(!eligible(&movie,&json!({}),"auto",link));
        assert!(!takes(1,"off",link));
        assert!(takes(1,"auto",link));
        assert!(!takes(2,"auto",link));
        assert!(!takes(3,"dts",link));
        assert!(!takes(4,"auto",link));
        assert!(!takes(5,"dts",link));
        assert!(!takes(6,"auto",link));
        assert!(takes(8,"dts_truehd",link));
        assert!(!takes(8,"unknown",link));
        link.true_hd = 8;
        assert!(takes(2,"auto",link));
        assert!(!takes(2,"dts",link));
        link.pass_through = false;
        assert!(!takes(2,"dts_truehd",link));
    }
}
