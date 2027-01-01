//! Optional linked or embedded upper text track. One worker owns the file and libass
//! instance. Selection and clock are overwrite slots, never queues.
use super::{ass, ass_source, ass_timing::Validity, text_ass::{self, TextDialect, TextScript}, text_style::TextStyle};
use crate::{route, spool};
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard};

use std::sync::atomic::{AtomicBool, Ordering};
use super::sidecar::{linked_text, LinkedText};

mod retention;
use retention::{Edit, Retained};

struct Pick {
    upper: Option<(plx_playback_contract::AttemptId, i32)>,
    generation: Option<u64>,
    cancelled: AtomicBool,
    order: String,
    primary: i64,
    stream: i64,
    key: String,
    dialect: TextDialect,
}

impl Pick {
    fn same_track(&self, other: &Self) -> bool {
        self.upper == other.upper && self.generation == other.generation && self.order == other.order && self.primary == other.primary && self.stream == other.stream
            && self.key == other.key && self.dialect == other.dialect
    }

    fn new(order: &str, primary: i64, stream: i64, key: &str, codec: &str) -> Option<Self> {
        let index = route::silo::subtitle_place(stream)?;
        route::silo::subtitle_place(primary)?;
        if order.is_empty() || stream == primary || key != spool::key(order, spool::File::Subtitle(index)) {
            return None;
        }
        let dialect = match codec.to_ascii_lowercase().as_str() {
            "srt" | "subrip" => TextDialect::Srt,
            "vtt" | "webvtt" => TextDialect::WebVtt,
            _ => return None,
        };
        Some(Self { upper: None, generation: None, cancelled: AtomicBool::new(false), order: order.into(), primary, stream, key: key.into(), dialect })
    }
}

fn decode(bytes: Vec<u8>, dialect: TextDialect) -> Option<TextScript> {
    if bytes.is_empty() || bytes.len() > plx_plex::plex::SIDECAR_MAX_BYTES { return None }
    let text = super::sub_charset::subtitle_text_whole(&bytes, &super::sub_charset::TrackCharset::unknown());
    let text = text.trim_start_matches('\u{feff}');
    if text.contains('\0') || text.lines().any(|l| l.trim().eq_ignore_ascii_case("[Events]")) { return None }
    let script = text_ass::upper_script(text, dialect);
    (script.cues != 0 && script.events.len() <= super::ass_script::WINDOW_BYTES).then_some(script)
}

/// A snapshot for one selection, independent of the embedded demux generation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Adjustment {
    pub generation: u64,
    pub stream: i64,
    pub delay_ms: i32,
    pub style: TextStyle,
}

#[derive(Clone, Copy)]
struct Target { upper: Option<(u64, u64)>, revision: u64, source: Option<u64>, ms: i64, style: TextStyle }

struct Picture {
    at: Target,
    validity: Validity,
    frame: Arc<ass::Frame>,
}

impl Picture {
    fn covers(&self, t: Target) -> bool {
        self.at.upper == t.upper && self.at.revision == t.revision && self.at.source == t.source && self.at.style == t.style && (self.at.ms == t.ms || !self.validity.animated && self.validity.contains(t.ms))
    }
}

/// A film allocation is unique per open, even when all visible IDs recur.
/// A seek can change the source but must not change this producer identity.
#[derive(Clone, Debug)]
pub struct Binding {
    film: spool::EmbeddedOrder,
    attempt: plx_playback_contract::AttemptId,
    generation: Option<u64>,
}

impl PartialEq for Binding {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.film, &other.film) && self.attempt == other.attempt
            && self.generation == other.generation
    }
}
impl Eq for Binding {}

impl Binding {
    pub(crate) fn matches(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.film, &other.film) && self.attempt == other.attempt
            && self.generation.zip(other.generation).is_none_or(|(a, b)| a == b)
    }
}

// One explicit order/phone request. Never treated as an active track.
struct Restore {
    binding: Binding,
    order: String,
    primary: i64,
    stream: i64,
    key: String,
    codec: String,
}

#[derive(Default)]
struct State {
    retained: Retained,
    edit: Option<Edit>,
    generation: u64,
    revision: u64,
    delay_ms: i32,
    style: TextStyle,
    pending: Option<Arc<Restore>>,
    running: bool,
    pick: Option<Arc<Pick>>,
    failure: Option<(String, i64)>,
    clock: ass_source::Clock,
    anchor: Option<(i64, bool)>,
    upper: Option<Arc<ass::Source>>,
    target: Option<Target>,
    picture: Option<Picture>,
    missed: u8,
}

impl State {
    fn reset(&mut self) {
        if let Some(pick) = &self.pick { pick.cancelled.store(true, Ordering::Release); }
        // A selection ends here. The film's preferences survive Off.
        let retained = std::mem::take(&mut self.retained);
        *self = Self { retained, generation: self.generation, running: self.running, ..Self::default() };
    }

    // Called only after reset, and never for a same-track no-op.
    fn install(&mut self, pick: Arc<Pick>) -> bool {
        let Some(next) = self.generation.checked_add(1) else { return false };
        self.generation = next;
        if let Some((style, delay)) = self.retained.seed(&pick) {
            self.style = style;
            self.delay_ms = delay;
        }
        self.pick = Some(pick);
        true
    }

    fn snapshot(&self, pick: &Arc<Pick>) -> Option<Adjustment> {
        (self.pending.is_none() && self.current(pick)).then_some(Adjustment {
            generation: self.generation,
            stream: pick.stream,
            delay_ms: self.delay_ms,
            style: self.style,
        })
    }

    fn change(&mut self, pick: &Arc<Pick>, expected: Adjustment, delay_ms: i32, style: TextStyle)
        -> Option<Adjustment>
    {
        if self.snapshot(pick)? != expected || !(-60_000..=60_000).contains(&delay_ms)
        { return None }
        let wire = retention::encode(style)?;
        if self.delay_ms == delay_ms && self.style == style { return Some(expected) }

        // Even A -> B -> A cannot authorize a render still in flight for A.
        self.revision = self.revision.checked_add(1)?;
        self.picture = None;
        if let Some(t) = &mut self.target {
            // Recover the undelayed sample, including a paused or projected clock.
            t.ms = t.ms.saturating_add(i64::from(self.delay_ms)).saturating_sub(i64::from(delay_ms));
            t.style = style;
            t.revision = self.revision;
        }
        self.delay_ms = delay_ms;
        self.style = style;
        let next = self.snapshot(pick)?;
        if self.retained.record(pick, next) {
            self.edit.get_or_insert_with(Edit::default).merge(expected, next, wire);
        }
        Some(next)
    }

    fn take_edit(&mut self, pick: &Arc<Pick>, secondary: &str) -> Option<Edit> {
        if self.pending.is_some() || !self.current(pick) || !self.retained.matches(pick, secondary) { return None }
        self.edit.take().filter(|edit| edit.generation == self.generation)
    }

    // Keep signed time for later edits. Clamping to zero would show a cue
    // starting at zero before its positive delay has elapsed.
    fn render_target(&self) -> Option<Target> {
        self.target.filter(|t| t.ms >= 0)
    }

    fn render_failed(&mut self, pick: &Arc<Pick>, at: Target) -> bool {
        if !self.current(pick) || !self.render_target().is_some_and(|t|
            t.upper == at.upper && t.revision == at.revision && t.source == at.source && t.ms == at.ms)
        { return false }
        self.fail(pick);
        true
    }

    // A lost primary ends the pair without blaming the secondary. A matching
    // pending primary keeps the selection but cannot authorise drawing.
    fn keep_primary(&mut self, pick: &Arc<Pick>, status: LinkedText) -> bool {
        if !self.current(pick) { return false }
        match status {
            LinkedText::Ready => true,
            LinkedText::Pending => false,
            LinkedText::Failed => {
                self.reset();
                false
            }
        }
    }

    fn owns(&self, request: &Arc<Restore>) -> bool {
        self.pending.as_ref().is_some_and(|p| Arc::ptr_eq(p, request))
    }

    fn current(&self, pick: &Arc<Pick>) -> bool {
        self.pick.as_ref().is_some_and(|p| Arc::ptr_eq(p, pick))
    }

    fn selected(&self, order: &str, primary: i64) -> Option<i64> {
        self.pick.as_ref().filter(|p| p.order == order && p.primary == primary).map(|p| p.stream)
    }

    fn fail(&mut self, pick: &Arc<Pick>) {
        if self.current(pick) {
            self.reset();
            self.failure = Some((pick.order.clone(), pick.primary));
        }
    }

    fn take_failure(&mut self, order: &str, primary: i64) -> bool {
        self.failure.take_if(|(o, p)| o == order && *p == primary).is_some()
    }

    fn sample(&mut self, pos: Option<i64>, now: u32, running: bool, source: Option<u64>) {
        // A linked lower has no source id. Fence the upper's own seek
        // independently, even when the paused clock has not moved yet.
        let upper = stamp(self.upper.as_deref());
        if self.target.is_some_and(|t| t.source != source || t.upper.map(|s| s.0) != upper.map(|s| s.0)) {
            self.clock = ass_source::Clock::default();
            self.picture = None;
        }
        let Some(pos) = pos else {
            self.clock = ass_source::Clock::default();
            self.anchor = None;
            self.target = None;
            self.picture = None;
            return;
        };
        self.anchor = Some((pos, running));
        let ms = self.clock.sample(pos, now, running);
        self.target = Some(Target {
            upper, revision: self.revision, source, ms: ms.saturating_sub(i64::from(self.delay_ms)), style: self.style,
        });
    }

    // A paused player has no next clock tick to repair a contended
    // snapshot. Give this pick a few more chances, never spin indefinitely
    // and never use the previous picture as proof of current ownership.
    fn retry(&mut self, pick: &Arc<Pick>) -> bool {
        if !self.current(pick) || self.pending.is_some() || self.missed >= 3 { return false }
        self.missed += 1;
        true
    }

    fn ready(&self) -> Option<&Picture> {
        let target = self.render_target()?;
        self.picture.as_ref().filter(|p| p.covers(target))
    }

    fn publish(&mut self, pick: &Arc<Pick>, picture: Picture) -> bool {
        if !self.current(pick) || !self.render_target().is_some_and(|t| picture.covers(t)) { return false }
        self.picture = Some(picture);
        true
    }
}

static STATE: LazyLock<Mutex<State>> = LazyLock::new(|| Mutex::new(State::default()));
static WORK: Condvar = Condvar::new();

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

// Missing inventory cannot authorize a fetch. A quiet registered SubRip
// track remains eligible between cues. Linked loading retains its old policy.
#[derive(Clone, Copy)]
enum Primary {
    Linked(LinkedText),
    Pending,
    Embedded { generation: u64, source: u64 },
    Upper { generation: u64, attempt: plx_playback_contract::AttemptId, ordinal: i32, lower: LinkedText, source: Option<u64> },
    Failed,
}

impl Primary {
    fn status(self, generation: Option<u64>) -> LinkedText {
        match self {
            Self::Linked(status) if generation.is_none() => status,
            Self::Pending => LinkedText::Pending,
            Self::Upper { generation: current, lower, .. } if generation == Some(current) => lower,
            Self::Embedded { generation: current, .. } if generation == Some(current) => LinkedText::Ready,
            _ => LinkedText::Failed,
        }
    }

    fn eligible(self) -> bool {
        matches!(self, Self::Linked(LinkedText::Pending | LinkedText::Ready) | Self::Embedded { .. } | Self::Upper { .. })
    }
}

fn stamp(source: Option<&ass::Source>) -> Option<(u64, u64)> {
    source.map(|s| (s.id, s.revision))
}

// None is unavailable. A binding without a source means contention only.
// Never change the selected demux ordinal or consult the primary ASS mailbox
// for an upper track owned by the independent renderer.
pub(crate) fn upper_probe(ps: &route::PlaybackSession, film: spool::EmbeddedOrder, ordinal: i32, index: i32)
    -> Option<(Binding, Option<Arc<ass::Source>>)>
{
    let view = ps.attempt_view();
    if view.backend() != Some(super::attempt_view::Backend::Feed)
        || route::is_transcoding(ps) || route::subtitles_burned(ps) { return None }
    let attempt = view.attempt()?.contract_id();
    let mut busy = false;
    let snapshot = ass_source::mixed_snapshot(&film, ordinal, index, attempt, &mut busy).ok()?;
    match snapshot {
        Some((generation, source)) if source.origin.is_text()
            && matches!(&source.content, ass::Content::Embedded { .. }) =>
            Some((Binding { film, attempt, generation: Some(generation) }, Some(source))),
        None if busy => Some((Binding { film, attempt, generation: None }, None)),
        _ => None,
    }
}

fn inspect_pair(ps: &route::PlaybackSession, order: &str, primary: i64, stream: i64,
                binding: &mut Option<Binding>, snapshot: &mut Option<Arc<ass::Source>>) -> Primary {
    let lower = inspect(ps, order, primary, binding);
    let (film, ordinal, index) = match spool::upper_kind(order, primary, stream) {
        Some(spool::PrimaryKind::Linked) => return lower,
        Some(spool::PrimaryKind::Embedded(film, ordinal, index)) => (film, ordinal, index),
        None => return Primary::Failed,
    };
    let (status, source) = match lower {
        Primary::Linked(status @ (LinkedText::Pending | LinkedText::Ready)) => (status, None),
        Primary::Embedded { source, .. } => (LinkedText::Ready, Some(source)),
        Primary::Pending if binding.is_some() => (LinkedText::Pending, None),
        _ => return Primary::Failed,
    };
    let Some((mut upper, input)) = upper_probe(ps, film, ordinal, index) else { return Primary::Failed };
    if let Some(old) = binding.as_ref() {
        if !old.matches(&upper) { return Primary::Failed }
        upper.generation = upper.generation.or(old.generation);
    }
    let attempt = upper.attempt;
    let generation = upper.generation;
    *binding = Some(upper);
    if input.is_none() || matches!(lower, Primary::Pending) { return Primary::Pending }
    *snapshot = input;
    Primary::Upper { generation: generation.expect("validated demux snapshot"), attempt, ordinal, lower: status, source }
}

fn inspect_pick(ps: &route::PlaybackSession, pick: &Pick, input: &mut Option<Arc<ass::Source>>) -> Primary {
    let mut binding = None;
    let owner = inspect_pair(ps, &pick.order, pick.primary, pick.stream, &mut binding, input);
    if let Some((attempt, ordinal)) = pick.upper {
        if matches!(owner, Primary::Upper { ordinal: other, .. } if other != ordinal) { return Primary::Failed }
        if !matches!(owner, Primary::Upper { .. } | Primary::Pending)
            || binding.is_none_or(|b| b.attempt != attempt || b.generation.is_some() && b.generation != pick.generation)
        { return Primary::Failed }
    } else if matches!(owner, Primary::Upper { .. }) { return Primary::Failed }
    owner
}

// A binding accompanies only a proven embedded source or a contended probe.
fn inspect(ps: &route::PlaybackSession, order: &str, primary: i64, binding: &mut Option<Binding>) -> Primary {
    if route::cur_sub_sid(ps) != primary { return Primary::Failed }
    let (owner, ordinal, index) = match spool::primary_kind(order, primary) {
        Some(spool::PrimaryKind::Linked) => return Primary::Linked(linked_text(order, primary)),
        Some(spool::PrimaryKind::Embedded(owner, ordinal, index)) => (owner, ordinal, index),
        None => return Primary::Failed,
    };
    let view = ps.attempt_view();
    let Some(attempt) = view.attempt() else { return Primary::Pending };
    if view.backend() != Some(super::attempt_view::Backend::Feed) || route::is_transcoding(ps)
        || route::embedded_subtitle_drawn_by_app(ps) != Some((primary, ordinal))
        || super::desired_sub_idx() != ordinal || super::sidecar::selected()
    { return Primary::Failed }
    let mut busy = false;
    let attempt = attempt.contract_id();
    let result = ass_source::mixed_probe(&owner, ordinal, index, attempt, &mut busy);
    let mut stamp = Binding { film: owner, attempt, generation: None };
    match result {
        Ok(Some((generation, source))) => {
            stamp.generation = Some(generation);
            *binding = Some(stamp);
            match ass::source_failed(source) {
                Some(false) => Primary::Embedded { generation, source },
                Some(true) => Primary::Failed,
                None => Primary::Pending,
            }
        }
        Ok(None) => {
            if busy { *binding = Some(stamp); }
            Primary::Pending
        }
        Err(()) => Primary::Failed,
    }
}

pub(crate) fn offer(ps: &route::PlaybackSession, order: &str, primary: i64)
    -> Option<(Option<Binding>, bool)>
{
    let mut binding = None;
    let status = inspect(ps, order, primary, &mut binding);
    let busy = matches!(status, Primary::Pending) && binding.is_some();
    (status.eligible() || busy).then_some((binding, busy))
}

pub(crate) fn select(ps: &route::PlaybackSession, order_id: &str, primary: i64,
                     stream_id: i64, key: &str, codec: &str, ordered: bool) -> bool {
    let mut binding = None;
    let owner = inspect_pair(ps, order_id, primary, stream_id, &mut binding, &mut None);
    if ordered && matches!(owner, Primary::Pending) {
        let Some(mut binding) = binding else { return false };
        if Pick::new(order_id, primary, stream_id, key, codec).is_none() { return false }
        let mut s = state();
        if s.failure.as_ref().is_some_and(|(o,p)| o == order_id && *p == primary) { return false }
        if s.failure.is_some() || s.pick.as_ref().is_some_and(|p| p.order != order_id || p.primary != primary) {
            // A late sample or worker failure from a different primary must
            // not consume the new primary's restore.
            s.reset();
            WORK.notify_one();
        }
        if let Some(p) = s.pick.as_ref().filter(|p| p.order == order_id && p.primary == primary) {
            if binding.generation.zip(p.generation).is_some_and(|(a,b)| a != b) { return false }
            binding.generation = binding.generation.or(p.generation);
        }
        s.picture = None;
        s.target = None;
        s.edit = None;
        s.pending = Some(Arc::new(Restore {
            binding, order: order_id.into(), primary, stream: stream_id, key: key.into(), codec: codec.into(),
        }));
        return true;
    }
    if !owner.eligible() { return false }
    if activate(owner, order_id, primary, stream_id, key, codec, None) { launch(); }
    true
}

pub fn restoring() -> bool { state().pending.is_some() }

pub fn cancel_restore() {
    if state().pending.take().is_some() { WORK.notify_one(); }
}

pub fn abandon_restore() {
    let mut s = state();
    if s.pending.is_some() {
        s.reset();
        WORK.notify_one();
    }
}

/// Poll once per presentation tick. Revalidate the live owner outside STATE.
/// Neither a worker fault nor a newer command may be overwritten by this poll.
pub fn retry(ps: &route::PlaybackSession, order: &str, primary: i64) -> bool {
    if let Some((request, owner)) = ready_restore(ps, order, primary) {
        if activate(owner, order, primary, request.stream, &request.key, &request.codec, Some(&request)) {
            launch();
        }
    }
    restoring()
}

fn ready_restore(ps: &route::PlaybackSession, order: &str, primary: i64) -> Option<(Arc<Restore>, Primary)> {
    let request = state().pending.clone()?;
    let mut binding = None;
    let owner = inspect_pair(ps, order, primary, request.stream, &mut binding, &mut None);
    let same = request.order == order && request.primary == primary;
    let mut s = state();
    if !s.owns(&request) { return None }
    if same && binding.as_ref().is_some_and(|b| request.binding.matches(b)) {
        match owner {
            Primary::Pending => {
                if request.binding.generation.is_none() && binding.as_ref()?.generation.is_some() {
                    // Tighten the identity once the demux is readable, even
                    // if the renderer mailbox is still busy.
                    drop(request);
                    if let Some(r) = s.pending.as_mut().and_then(Arc::get_mut) {
                        r.binding = binding?;
                    }
                }
                return None;
            }
            Primary::Embedded { .. } | Primary::Upper { .. } => return Some((request, owner)),
            _ => {}
        }
    }
    s.reset();
    WORK.notify_one();
    if same { s.failure = Some((order.into(), primary)); }
    None
}

#[cfg(test)]
pub(super) fn retry_for_test(ps: &route::PlaybackSession, order: &str, primary: i64) -> Option<i64> {
    let (request, owner) = ready_restore(ps, order, primary)?;
    // Take the production transition up to, but excluding, worker launch.
    let new = selected(order, primary) != Some(request.stream);
    let would_start = activate(owner, order, primary, request.stream, &request.key, &request.codec, Some(&request));
    if would_start { state().running = false; }
    assert_eq!(would_start, new, "a repeated selection must reuse its worker");
    selected(order, primary)
}

fn activate(owner: Primary, order_id: &str, primary: i64, stream_id: i64, key: &str,
            codec: &str, expected: Option<&Arc<Restore>>) -> bool {
    let mut pick = Pick::new(order_id, primary, stream_id, key, codec);
    if let (Primary::Upper { generation, attempt, ordinal, .. }, Some(p)) = (owner, &mut pick) {
        p.generation = Some(generation);
        p.upper = Some((attempt, ordinal));
    }
    if let (Primary::Embedded { generation, .. }, Some(p)) = (owner, &mut pick) {
        p.generation = Some(generation);
    }
    let mut s = state();
    if expected.is_some_and(|r| !s.owns(r)) { return false }
    s.pending = None;
    if s.pick.as_ref().zip(pick.as_ref()).is_some_and(|(old, new)| old.same_track(new)) {
        WORK.notify_one();
        return false;
    }
    s.reset();
    let launch = pick.is_some() && !s.running;
    if let Some(pick) = pick {
        if !s.install(Arc::new(pick)) { WORK.notify_one(); return false }
        s.running = true;
    } else {
        s.failure = Some((order_id.into(), primary));
    }
    drop(s);
    WORK.notify_one();
    plx_machine::present::wake_from_worker();
    launch
}

fn launch() {
    if plx_base::task::spawn("second-text", worker).is_none() {
        let mut s = state();
        s.running = false;
        if let Some(active) = s.pick.clone() { s.fail(&active); }
        drop(s);
        plx_machine::present::wake_from_worker();
    }
}

/// Missing or wrong-owner selections are unavailable. A matching in-flight
/// first load is still eligible, even if it has no cues to present yet.
pub fn primary_failed(ps: &route::PlaybackSession, order_id: &str, primary: i64) -> bool {
    let Some(pick) = state().pick.clone() else { return true };
    pick.order != order_id || pick.primary != primary
        || inspect_pick(ps, &pick, &mut None).status(pick.generation) == LinkedText::Failed
}

pub fn selected(order_id: &str, primary: i64) -> Option<i64> {
    state().selected(order_id, primary)
}

// Snapshot the Arc before consulting the film and route. No secondary lock
// across those calls. Recheck the exact Arc under lock before reading or writing.
fn active_pick(ps: &route::PlaybackSession, order: &str, primary: i64) -> Option<Arc<Pick>> {
    let pick = state().pick.clone()?;
    authorized(ps, order, primary, &pick).then_some(pick)
}

fn authorized(ps: &route::PlaybackSession, order: &str, primary: i64, pick: &Pick) -> bool {
    pick.order == order && pick.primary == primary && !route::subtitles_burned(ps)
        && spool::owns_secondary(order, primary, pick.stream)
        && inspect_pick(ps, pick, &mut None).status(pick.generation) == LinkedText::Ready
}

pub fn adjustment(ps: &route::PlaybackSession, order: &str, primary: i64) -> Option<Adjustment> {
    let pick = active_pick(ps, order, primary)?;
    state().snapshot(&pick)
}

/// Positive delay displays the upper cue later. The primary keeps its own clock and look.
pub fn adjust(ps: &route::PlaybackSession, order: &str, primary: i64, expected: Adjustment,
              delay_ms: i32, style: TextStyle) -> Option<Adjustment> {
    let pick = active_pick(ps, order, primary)?;
    let next = state().change(&pick, expected, delay_ms, style)?;
    if next != expected {
        WORK.notify_one();
        plx_machine::present::wake_from_worker();
    }
    Some(next)
}

// Build and release the inventory outside the selection lock. Even a new
// film with identical public IDs starts with its own clean set of seeds.
pub(crate) fn begin_order(order: &spool_handoff::Order, candidates: &[usize]) {
    replace_order(Retained::new(order, candidates));
}

pub(crate) fn end_order() {
    replace_order(Retained::default());
}

fn replace_order(retained: Retained) {
    let mut s = state();
    let changed = s.pick.is_some();
    s.reset();
    let old = std::mem::replace(&mut s.retained, retained);
    drop(s);
    drop(old);
    WORK.notify_one();
    if changed { plx_machine::present::wake_from_worker(); }
}

/// Drain only after watch has reported these exact tracks. Contention
/// leaves the edit in place. Off and replacement discard it in reset().
pub fn take_adjustment(ps: &route::PlaybackSession, order: &str, primary: i64,
                       subtitle: &str, secondary: &str) -> Option<spool_handoff::Event> {
    // No film/renderer probe on the ordinary frame path without an edit.
    let pick = {
        let s = STATE.try_lock().ok()?;
        s.edit?;
        s.pick.clone()?
    };
    if !authorized(ps, order, primary, &pick) { return None }
    let about = spool::about()?;
    if about.id != order || about.subtitles.get(route::silo::subtitle_place(primary)?)?.id != subtitle
        || about.subtitles.get(route::silo::subtitle_place(pick.stream)?)?.id != secondary
    { return None }
    let edit = STATE.try_lock().ok()?.take_edit(&pick, secondary)?;
    Some(edit.event(order, subtitle, secondary))
}

pub fn clear() {
    let mut s = state();
    let changed = s.pick.is_some();
    s.reset();
    drop(s);
    WORK.notify_one();
    if changed { plx_machine::present::wake_from_worker(); }
}

pub fn take_failure(order_id: &str, primary: i64) -> bool {
    state().take_failure(order_id, primary)
}

// Sample the pick before IO. The caller never holds this lock while
// seeking, reading packets or publishing to the caption store.
pub(super) fn seek_track(generation: u64) -> Option<i32> {
    let s = state();
    let pick = s.pick.as_ref()?;
    if pick.generation != Some(generation) || pick.cancelled.load(Ordering::Acquire) { return None }
    Some(pick.upper?.1)
}

// An unselected demux track may fill after the paused player has gone
// idle. No wait on the presentation mutex and no demux lock across wake.
pub(super) fn upper_packet(generation: u64, ordinal: i32) {
    // A racing sample may have just observed the previous revision. A
    // redundant tick is safe (position revalidates ownership), a lost
    // last packet leaves a paused viewer with no further clock tick.
    let wake = STATE.try_lock().map_or(true, |s| s.pick.as_ref().is_some_and(|p|
        p.generation == Some(generation) && p.upper.is_some_and(|(_, track)| track == ordinal)));
    if wake { plx_machine::present::wake_from_worker(); }
}

fn worker() {
    loop {
        let pick = {
            let mut s = state();
            while s.pick.is_some() && s.pending.is_some() {
                s = WORK.wait(s).unwrap_or_else(|e| e.into_inner());
            }
            let Some(pick) = s.pick.clone() else { s.running = false; return };
            pick
        };
        // No selection lock during network, conversion, rendering or native teardown.
        let script = if pick.upper.is_some() {
            None
        } else {
            let bytes = spool::read_secondary(&pick.order, &pick.key, &pick.cancelled);
            if !state().current(&pick) { continue }
            let Some(script) = bytes.and_then(|b| decode(b, pick.dialect)) else {
                state().fail(&pick);
                plx_machine::present::wake_from_worker();
                continue;
            };
            Some(script)
        };
        let mut renderer = ass::UpperRenderer::default();
        loop {
            let (at, input) = {
                let mut s = state();
                while s.current(&pick) && (s.render_target().is_none() || s.ready().is_some()) {
                    s = WORK.wait(s).unwrap_or_else(|e| e.into_inner());
                }
                if !s.current(&pick) { break }
                (s.render_target().expect("a render was requested"), s.upper.clone())
            };
            let rendered = match (&script, input) {
                (Some(script), None) => Some(renderer.render(script, at.style, at.ms)),
                (None, Some(source)) => renderer.embedded(&source, at.style, at.ms),
                _ => None,
            };
            let Some((frame, validity)) = rendered else {
                if state().render_failed(&pick, at) {
                    plx_machine::present::wake_from_worker();
                    break;
                }
                continue;
            };
            if frame.error.is_some() {
                if state().render_failed(&pick, at) {
                    plx_machine::present::wake_from_worker();
                    break;
                }
                // An obsolete native fault may be sticky. Retry the current
                // request with the retained script and a fresh engine.
                renderer = ass::UpperRenderer::default();
                continue;
            }
            if state().publish(&pick, Picture { at, validity, frame }) {
                plx_machine::present::wake_from_worker();
            }
        }
    }
}

struct Position {
    ns: i64,
    lower: Option<u64>,
    upper: Option<Arc<ass::Source>>,
}

fn position(ps: &route::PlaybackSession, pick: &Arc<Pick>) -> Option<Position> {
    if pick.generation.is_some() && route::cur_sub_sid(ps) != pick.primary {
        state().keep_primary(pick, LinkedText::Failed);
        WORK.notify_one();
        return None;
    }
    if !matches!(super::state(ps), super::PlaybackState::Playing | super::PlaybackState::Paused)
        || route::subtitles_burned(ps) || route::cur_sub_sid(ps) != pick.primary
        || spool::about()?.id != pick.order { return None }
    // Never hold the secondary lock while inspecting the primary loader.
    let mut upper = None;
    let owner = inspect_pick(ps, pick, &mut upper);
    let status = owner.status(pick.generation);
    if !state().keep_primary(pick, status) {
        if status == LinkedText::Failed { WORK.notify_one(); }
        if matches!(owner, Primary::Pending) && state().retry(pick) {
            plx_machine::present::wake_from_worker();
        }
        return None;
    }
    let lower = match owner {
        Primary::Embedded { source, .. } => Some(source),
        Primary::Upper { source, .. } => source,
        _ => None,
    };
    let ns = super::playpos_ns(ps)?;
    let ns = if upper.is_some() { ns } else { super::sidecar_clock_ns(ps, ns) };
    Some(Position { ns, lower, upper })
}

/// A command can land after Tick. Recheck the live owner and clock before drawing.
pub fn visible(ps: &route::PlaybackSession, serial: u64) -> bool {
    let Some(pick) = state().pick.clone() else { return false };
    let pos = position(ps, &pick);
    let running = super::is_playing(ps);
    let mut s = state();
    if !s.current(&pick) { return false }
    if pos.is_some_and(|pos| s.anchor == Some((pos.ns, running))
        && s.target.is_some_and(|t| t.source == pos.lower && t.upper == stamp(pos.upper.as_deref())))
        && s.ready().is_some_and(|p| p.frame.serial == serial)
    {
        s.missed = 0;
        return true;
    }
    // A draw rejected after tick cannot be acknowledged as visible. A
    // fresh sample must validate the source and clock again before upload.
    if s.retry(&pick) {
        s.sample(None, 0, false, None);
        drop(s);
        plx_machine::present::wake_from_worker();
    }
    false
}

pub fn sample(ps: &route::PlaybackSession, now: u32) -> Option<(Arc<ass::Frame>, ass::Origin)> {
    let pick = state().pick.clone()?;
    let position = position(ps, &pick);
    let running = super::is_playing(ps);
    let mut s = state();
    if !s.current(&pick) || s.pending.is_some() { return None }
    let Some(pos) = position else {
        s.upper = None;
        s.sample(None, now, running, None);
        return None;
    };
    s.upper = pos.upper;
    s.sample(Some(pos.ns), now, running, pos.lower);
    if let Some(p) = s.ready() { return Some((p.frame.clone(), ass::Origin::Text(p.at.style))) }
    WORK.notify_one();
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    use plx_plex::plex::session::{SubtitleBackground, SubtitleEdge, SubtitleFont, SubtitlePosition, SubtitleSize, SubtitleTone};

    fn custom() -> TextStyle {
        TextStyle {
            size: SubtitleSize::Large, tone: SubtitleTone::Yellow, font: SubtitleFont::Arimo,
            edge: SubtitleEdge::ThickOutline, background: SubtitleBackground::Translucent,
            ..TextStyle::default()
        }
    }

    fn seeded_order() -> spool_handoff::Order {
        let spool_handoff::Command::Play { mut order } =
            serde_json::from_str(include_str!("../../../../../handoff/examples/order.json")).unwrap()
        else { panic!("expected play") };
        order.id = "one".into();
        order.subtitles[1].id = "s42".into();
        let mut third = order.subtitles[1].clone();
        third.id = "s7".into();
        order.subtitles.push(third);
        order.secondary_settings = Some(spool_handoff::SecondarySettings {
            style: retention::encode(custom()),
            offsets_ms: [("s42".into(), -700), ("s7".into(), 1200), ("s2".into(), 99)].into(),
        });
        *order
    }

    #[test]
    fn upper_retention_is_per_film_and_exact_candidate_without_selecting() {
        let mut order = seeded_order();
        let mut s = State { retained: Retained::new(&order, &[1, 2]), ..State::default() };
        assert!(s.pick.is_none() && s.edit.is_none());
        let p = pick();
        assert!(s.install(p.clone()));
        let initial = s.snapshot(&p).unwrap();
        assert_eq!((initial.delay_ms, initial.style), (-700, custom()));
        assert!(s.edit.is_none());
        let plain = TextStyle::default();
        let edited = s.change(&p, initial, 0, plain).unwrap();
        s.reset();
        assert!(s.pick.is_none() && s.edit.is_none());
        let other = Arc::new(Pick::new("one", 10001, 10003,
            &spool::key("one", spool::File::Subtitle(2)), "srt").unwrap());
        assert!(s.install(other.clone()));
        assert_eq!((s.delay_ms, s.style), (1200, plain));
        s.reset();
        let again = pick();
        assert!(s.install(again.clone()));
        assert_eq!((s.delay_ms, s.style), (0, plain));
        assert!(s.change(&again, edited, 200, custom()).is_none());
        assert!(s.edit.is_none());
        let current = s.snapshot(&again).unwrap();
        s.change(&again, current, -400, custom()).unwrap();
        s.reset();
        order.secondary_settings = None;
        s.retained = Retained::new(&order, &[1, 2]);
        assert!(s.install(pick()));
        assert_eq!((s.delay_ms, s.style), (0, TextStyle::default()));
        assert!(s.edit.is_none());
    }

    #[test]
    fn upper_retention_rejects_bad_offsets_unknown_tracks_and_unrepresentable_styles() {
        let mut order = seeded_order();
        for bad in [i32::MIN, -60001, 60001, i32::MAX] {
            order.secondary_settings.as_mut().unwrap().offsets_ms.insert("s42".into(), bad);
            assert_eq!(Retained::new(&order, &[1]).seed(&pick()), Some((custom(), 0)));
        }
        assert!(Retained::new(&order, &[2]).seed(&pick()).is_none());
        for id in ["s042", "S42", "42", "s-1", "s", "s42 "] {
            order.subtitles[1].id = id.into();
            assert!(Retained::new(&order, &[1]).seed(&pick()).is_none());
        }
        order.id = "another".into();
        order.subtitles[1].id = "s42".into();
        assert!(Retained::new(&order, &[1]).seed(&pick()).is_none());
        let p = pick();
        let mut s = State { retained: Retained::new(&seeded_order(), &[1]), ..State::default() };
        assert!(s.install(p.clone()));
        let initial = s.snapshot(&p).unwrap();
        assert!(s.change(&p, initial, 0, TextStyle { size: SubtitleSize::from_px(38), ..custom() }).is_none());
        assert_eq!(s.snapshot(&p), Some(initial));
        assert!(s.edit.is_none());
    }

    #[test]
    fn upper_edit_coalesces_only_confirmed_fields_and_rejects_late_generations() {
        let mut s = State { retained: Retained::new(&seeded_order(), &[1]), ..State::default() };
        let p = pick();
        assert!(s.install(p.clone()));
        let start = s.snapshot(&p).unwrap();
        assert_eq!(s.change(&p, start, -700, custom()), Some(start));
        assert!(s.edit.is_none());
        let first = s.change(&p, start, 500, custom()).unwrap();
        assert!(s.change(&p, start, 0, TextStyle::default()).is_none());
        let offset = s.take_edit(&p, "s42").unwrap();
        assert_eq!((offset.delay_ms, offset.style), (Some(500), None));
        let plain = TextStyle::default();
        let second = s.change(&p, first, 500, plain).unwrap();
        let look = s.take_edit(&p, "s42").unwrap();
        assert_eq!((look.delay_ms, look.style), (None, retention::encode(plain)));
        let third = s.change(&p, second, 1000, custom()).unwrap();
        s.change(&p, third, 0, custom()).unwrap();
        assert!(s.take_edit(&p, "s7").is_none());
        assert!(s.take_edit(&pick(), "s42").is_none());
        let edit = s.take_edit(&p, "s42").unwrap();
        assert_eq!((edit.delay_ms, edit.style), (Some(0), retention::encode(custom())));
        assert_eq!(edit.event("one", "s1", "s42"), spool_handoff::Event::SecondaryAdjustment {
            order_id: "one".into(), subtitle: "s1".into(), secondary_subtitle: "s42".into(),
            delay_ms: Some(0), style: retention::encode(custom()),
        });
        assert!(s.take_edit(&p, "s42").is_none());
        s.reset();
        let next = pick();
        assert!(s.install(next.clone()));
        s.edit = Some(edit);
        assert!(s.take_edit(&next, "s42").is_none());
        let fresh = s.snapshot(&next).unwrap();
        s.change(&next, fresh, -100, plain).unwrap();
        s.fail(&next);
        assert!(s.edit.is_none() && s.pick.is_none());
    }

    #[test]
    fn upper_change_requires_exact_snapshot_and_resets_across_identical_ids() {
        let p = pick();
        let mut s = State::default();
        assert!(s.install(p.clone()));
        let initial = s.snapshot(&p).unwrap();
        let plain = initial.style;
        for invalid in [
            TextStyle { position: SubtitlePosition::HIGH, ..plain },
            TextStyle { tone: SubtitleTone::Grey, ..plain },
        ] {
            assert!(s.change(&p, initial, 0, invalid).is_none());
        }
        for ms in [-60_001, 60_001] {
            assert!(s.change(&p, initial, ms, plain).is_none());
        }
        for stale in [
            Adjustment { stream: 10003, ..initial },
            Adjustment { delay_ms: 1, ..initial },
            Adjustment { style: custom(), ..initial },
        ] {
            assert!(s.change(&p, stale, 1, plain).is_none());
        }
        let edited = s.change(&p, initial, 60_000, custom()).unwrap();
        assert_eq!(edited.style, custom());
        assert_eq!(edited.generation, initial.generation);
        assert!(s.change(&p, initial, 0, plain).is_none());
        s.reset();
        assert!(s.snapshot(&p).is_none());
        let next = pick();
        assert!(s.install(next.clone()));
        let fresh = s.snapshot(&next).unwrap();
        assert_ne!(fresh.generation, initial.generation);
        assert_eq!((fresh.delay_ms, fresh.style), (0, plain));
        assert!(s.change(&next, initial, 1, plain).is_none());
        assert!(s.change(&p, fresh, 1, plain).is_none());
        assert!(s.change(&next, fresh, -60_000, custom()).is_some());
        s.fail(&next);
        assert!(s.snapshot(&next).is_none() && s.target.is_none());
        assert_eq!((s.delay_ms, s.style), (0, plain));
    }

    #[test]
    fn upper_retimes_paused_seek_and_rejects_late_frames_and_faults() {
        for source in [None, Some(12)] {
            let p = pick();
            let mut s = State::default();
            assert!(s.install(p.clone()));
            s.sample(Some(1_200_000_000), 1, false, source);
            let before = s.render_target().unwrap();
            assert!(s.publish(&p, Picture { at: before, ..picture() }));
            let initial = s.snapshot(&p).unwrap();
            let late = s.change(&p, initial, 1500, initial.style).unwrap();
            assert!(s.ready().is_none() && s.render_target().is_none());
            s.sample(Some(1_500_000_000), 2, false, source);
            assert_eq!(s.render_target().unwrap().ms, 0);
            s.sample(Some(1_200_000_000), 3, false, source);
            let early = s.change(&p, late, -100, custom()).unwrap();
            let active = s.render_target().unwrap();
            assert_eq!((active.ms, active.style, active.source), (1300, custom(), source));
            assert!(s.publish(&p, Picture { at: active, ..picture() }));
            s.change(&p, early, 0, initial.style).unwrap();
            assert!(s.ready().is_none());
            assert!(!s.publish(&p, Picture { at: before, ..picture() }));
            assert!(!s.render_failed(&p, before));
            let current = s.render_target().unwrap();
            assert_eq!(current.ms, 1200);
            assert!(s.render_failed(&p, current));
            assert!(s.take_failure("one", 10001));
        }
    }

    #[test]
    #[ignore = "requires the pinned native host libass artifact and packaged fonts"]
    fn upper_native_retimes_and_restyles_retained_script() {
        let script = decode(b"1\n00:00:01,000 --> 00:00:02,000\nSecond\n".to_vec(), TextDialect::Srt).unwrap();
        let mut renderer = ass::UpperRenderer::default();
        let p = pick();
        let mut s = State::default();
        assert!(s.install(p.clone()));
        let mut controls = s.snapshot(&p).unwrap();
        s.sample(Some(1_000_000_000), 0, false, None);
        for (delay, style, visible) in [
            (0, controls.style, true), (250, controls.style, false),
            (0, custom(), true), (-999, custom(), true), (-1000, custom(), false),
            (0, controls.style, true),
        ] {
            controls = s.change(&p, controls, delay, style).unwrap();
            let t = s.render_target().unwrap();
            let (frame, validity) = renderer.render(&script, t.style, t.ms);
            assert!(frame.error.is_none());
            assert_eq!(!frame.rects.is_empty(), visible);
            if visible {
                assert!(frame.rects.iter().all(|r| frame.output_edges(r).3 < super::super::text_style::SCR_H * 0.5));
                let yellow = frame.rects.iter().any(|r| r.rgba.chunks_exact(4)
                    .any(|c| c[0] > 180 && c[1] > 180 && c[2] < 100));
                assert_eq!(yellow, style == custom());
            }
            assert!(s.publish(&p, Picture { at: t, validity, frame }));
        }
    }

    fn pick() -> Arc<Pick> {
        Arc::new(Pick::new("one", 10001, 10002, &spool::key("one", spool::File::Subtitle(1)), "srt").unwrap())
    }

    fn picture() -> Picture {
        Picture {
            at: Target { upper: None, revision: 0, source: None, ms: 1200, style: TextStyle::default() },
            validity: Validity { from_ms: 1000, until_ms: 2000, animated: false },
            frame: Arc::new(ass::Frame {
                source_id: 1, serial: 1, width: 1920, height: 1080,
                rects: vec![], scale: ass::RenderScale::Full, error: None,
            }),
        }
    }

    #[test]
    fn only_a_distinct_linked_text_key_of_this_order_is_eligible() {
        let p = pick();
        assert!(Pick::new("one", 10001, 10002, &p.key, "WebVTT").is_some());
        for codec in ["ass", "ssa", "pgs", "mov_text", ""] {
            assert!(Pick::new("one", 10001, 10002, &p.key, codec).is_none());
        }
        assert!(Pick::new("two", 10001, 10002, &p.key, "srt").is_none());
        assert!(Pick::new("one", 10001, 10003, &p.key, "srt").is_none());
        assert!(Pick::new("one", 10002, 10002, &p.key, "srt").is_none());
        assert!(Pick::new("one", 10001, 10002, "https://invalid.example", "srt").is_none());
    }

    #[test]
    fn linked_text_reuses_conversion_but_owns_its_upper_alignment() {
        for (dialect, file) in [
            (TextDialect::Srt, "1\n00:00:01,000 --> 00:00:02,000\n{\\an2}Second\n"),
            (TextDialect::WebVtt, "WEBVTT\n\n00:01.000 --> 00:02.000\nSecond\n"),
        ] {
            let script = decode(file.as_bytes().to_vec(), dialect).unwrap();
            assert_eq!(script.cues, 1);
            assert!(script.events.contains(",An8,") && script.events.contains("Second"));
        }
        assert!(decode(b"bad".to_vec(), TextDialect::Srt).is_none());
        assert!(decode(b"[Events]\nDialogue: bad".to_vec(), TextDialect::Srt).is_none());
        assert!(decode(vec![0; plx_plex::plex::SIDECAR_MAX_BYTES + 1], TextDialect::Srt).is_none());
    }

    #[test]
    fn primary_pending_waits_and_failure_cancels_only_its_own_pick() {
        let old = pick();
        let mut s = State { pick: Some(old.clone()), ..State::default() };
        assert!(!s.keep_primary(&old, LinkedText::Pending));
        assert_eq!(s.selected("one", 10001), Some(10002));
        assert!(!old.cancelled.load(Ordering::Acquire));
        assert!(s.keep_primary(&old, LinkedText::Ready));
        assert!(!s.keep_primary(&old, LinkedText::Failed));
        assert!(old.cancelled.load(Ordering::Acquire));
        assert!(s.selected("one", 10001).is_none());
        assert!(!s.take_failure("one", 10001));
        let new = pick();
        s.pick = Some(new.clone());
        assert!(!s.keep_primary(&old, LinkedText::Failed));
        assert!(s.current(&new) && !new.cancelled.load(Ordering::Acquire));
    }

    #[test]
    fn pending_off_reselect_and_late_failure_are_bound_to_one_pick() {
        let old = pick();
        let mut s = State { pick: Some(old.clone()), ..State::default() };
        assert_eq!(s.selected("one", 10001), Some(10002));
        assert_eq!(s.selected("two", 10001), None);
        assert_eq!(s.selected("one", 10003), None);
        s.reset();
        assert!(old.cancelled.load(Ordering::Acquire));
        assert_eq!(s.selected("one", 10001), None);
        let new = pick();
        s.pick = Some(new.clone());
        s.sample(Some(1_200_000_000), 20, false, None);
        assert!(!s.publish(&old, picture()));
        s.fail(&old);
        assert!(!s.take_failure("one", 10001));
        assert!(s.publish(&new, picture()));
        assert!(!new.cancelled.load(Ordering::Acquire));
        s.fail(&new);
        assert!(new.cancelled.load(Ordering::Acquire));
        assert!(s.ready().is_none() && s.selected("one", 10001).is_none());
        assert!(!s.take_failure("two", 10001));
        assert!(!s.take_failure("one", 10003));
        assert!(s.take_failure("one", 10001));
        assert!(!s.take_failure("one", 10001));
    }

    #[test]
    fn only_the_latest_intent_can_replace_the_active_pair() {
        let p = pick();
        let mut s = State { pick: Some(p.clone()), ..State::default() };
        let request = || Arc::new(Restore {
            binding: Binding { film: Default::default(), attempt: plx_playback_contract::AttemptId::new(1, 2),
                generation: Some(7) },
            order: "one".into(), primary: 10001, stream: 10003, codec: "srt".into(),
            key: spool::key("one", spool::File::Subtitle(2)),
        });
        let old = request();
        s.pending = Some(old.clone());
        assert_eq!(s.selected("one", 10001), Some(10002));
        let next = request();
        s.pending = Some(next.clone());
        assert!(!s.owns(&old) && s.owns(&next));
        assert!(!old.binding.matches(&next.binding));
        let mut owner = next.binding.clone();
        owner.generation = Some(8);
        assert!(!next.binding.matches(&owner));
        owner.generation = None;
        assert!(next.binding.matches(&owner));
        owner.attempt = plx_playback_contract::AttemptId::new(1, 3);
        assert!(!next.binding.matches(&owner));
        s.fail(&p);
        assert!(!s.owns(&next) && s.take_failure("one", 10001));
        s.pending = Some(old.clone());
        s.reset();
        assert!(!s.owns(&old));
    }

    #[test]
    fn upper_retries_contention_only_for_the_current_pick_and_stops() {
        let p = pick();
        let other = pick();
        let mut s = State { pick: Some(p.clone()), ..State::default() };
        assert!(!s.retry(&other));
        for _ in 0..3 { assert!(s.retry(&p)); }
        assert!(!s.retry(&p));
        s.reset();
        assert!(!s.retry(&p));
        assert!(s.install(other.clone()));
        assert!(s.retry(&other));
    }

    #[test]
    fn embedded_upper_rejects_old_packet_and_seek_pictures_while_paused() {
        let p = pick();
        let mut s = State { pick: Some(p.clone()), ..State::default() };
        let source = |id, revision| Arc::new(ass::Source {
            id, revision, origin: ass::Origin::Text(TextStyle::default()),
            content: ass::Content::Embedded {
                header: Arc::from([]), events: Default::default(), fonts: Default::default(),
            },
        });
        s.upper = Some(source(10, 1));
        s.sample(Some(1_200_000_000), 0, false, None);
        let at = s.target.unwrap();
        assert!(s.publish(&p, Picture { at, ..picture() }));
        for (id, revision) in [(10, 2), (11, 1)] {
            s.upper = Some(source(id, revision));
            s.sample(Some(1_200_000_000), 1, false, None);
            if id == 11 { assert!(s.picture.is_none()); }
            assert!(s.ready().is_none());
            assert!(!s.publish(&p, Picture { at, ..picture() }));
            assert!(!s.render_failed(&p, at));
        }
    }

    #[test]
    fn mixed_generation_and_seek_cannot_reuse_an_old_upper_picture() {
        let p = pick();
        let mut s = State { pick: Some(p.clone()), ..State::default() };
        let owner = Primary::Embedded { generation: 7, source: 12 };
        assert!(!Primary::Pending.eligible());
        assert_eq!(Primary::Pending.status(Some(7)), LinkedText::Pending);
        assert_eq!(owner.status(Some(7)), LinkedText::Ready);
        assert_eq!(owner.status(None), LinkedText::Failed);
        assert_eq!(Primary::Linked(LinkedText::Ready).status(Some(7)), LinkedText::Failed);
        s.sample(Some(1_200_000_000), 0, false, Some(12));
        let old = || Picture { at: Target { source: Some(12), ..picture().at }, ..picture() };
        assert!(s.publish(&p, old()));
        s.sample(Some(1_200_000_000), 1, false, Some(13));
        assert!(s.ready().is_none() && !s.publish(&p, old()));
        assert!(!s.keep_primary(&p, owner.status(Some(6))));
        assert!(p.cancelled.load(Ordering::Acquire) && s.pick.is_none());
    }

    #[test]
    fn paused_secondary_uses_default_style_zero_delay_and_drops_stale_seek_work() {
        let p = pick();
        let mut s = State { pick: Some(p.clone()), ..State::default() };
        s.sample(Some(1_200_000_000), 0, false, None);
        assert!(s.publish(&p, picture()));
        s.sample(Some(1_200_000_000), 6000, false, None);
        assert!(s.ready().is_some());
        let at = s.target.unwrap();
        assert_eq!(at.ms, 1200);
        assert_eq!(at.style, TextStyle::default());
        s.sample(None, 6020, false, None);
        assert!(!s.publish(&p, picture()));
        s.sample(Some(2_000_000_000), 6030, true, None);
        assert!(s.ready().is_none() && !s.publish(&p, picture()));
        s.sample(Some(1_000_000_000), 6040, true, None);
        assert!(s.publish(&p, picture()));
        s.reset();
        assert!(s.ready().is_none() && !s.publish(&p, picture()));
    }
}
