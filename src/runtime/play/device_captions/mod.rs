//! Take one optional snapshot alongside the existing order extras.
use crate::runtime::{client::Session, prefs::local, ui::Ui};
use serde_json::Value;
use std::{sync::mpsc, time::{Duration, Instant}};

const READ_BUDGET: Duration = Duration::from_millis(180);
// The native package, firmware and region must be qualified on the C1 first.
const QUALIFIED: bool = false;

#[derive(Default)]
pub(in crate::runtime) struct CaptionCache {
    current: Option<(Session, CaptionSnapshot)>,
}

impl CaptionCache {
    fn scope(&mut self, who: &Session, opted_in: bool) -> Option<&mut CaptionSnapshot> {
        if !opted_in {
            self.current = None;
            return None;
        }
        if !self.current.as_ref().is_some_and(|(owner, _)| owner.same_page_scope(who)) {
            self.current = Some((who.clone(), CaptionSnapshot::default()));
        }
        self.current.as_mut().map(|(_, style)| style)
    }
}

#[derive(Default)]
struct CaptionSnapshot {
    last: Option<Value>,
    pending: Option<PendingStyle>,
}

impl CaptionSnapshot {
    fn snapshot(&mut self) -> Option<Value> {
        if let Some(pending) = &self.pending {
            match pending.rx.try_recv() {
                Ok((finished, style)) => {
                    self.last = style.filter(|_| finished <= pending.deadline);
                    self.pending = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.last = None;
                    self.pending = None;
                }
                Err(mpsc::TryRecvError::Empty) if Instant::now() >= pending.deadline => {
                    self.last = None;
                    self.pending = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        self.last.clone()
    }
}

impl Ui {
    pub fn follow_tv_caption_style_available(&self) -> bool {
        cfg!(feature = "tv") && QUALIFIED
    }

    pub fn follows_tv_caption_style(&self, who: &Session) -> bool {
        self.follow_tv_caption_style_available()
            && local::device_caption_choice(&self.saved().store.borrow(), who)
    }

    pub fn set_follow_tv_caption_style(&self, who: &Session, enabled: bool) -> bool {
        if !self.follow_tv_caption_style_available() || who.temporary()
            || !self.session().is_ok_and(|live| live.same_page_scope(who)) {
            return false;
        }
        local::write_device_caption_choice(&mut self.saved().store.borrow_mut(), who, enabled);
        self.refresh_device_caption_style();
        true
    }

    pub(in crate::runtime) fn refresh_device_caption_style(&self) {
        if !self.follow_tv_caption_style_available() { return }
        if let Ok(who) = self.session() {
            self.device_caption_style_at_open(&who);
        } else {
            self.clear_device_caption_style();
        }
    }

    pub(in crate::runtime) fn clear_device_caption_style(&self) {
        *self.device_caption_cache().borrow_mut() = CaptionCache::default();
    }

    pub(super) fn device_caption_style_at_open(&self, who: &Session) -> Option<Value> {
        let opted_in = self.follows_tv_caption_style(who)
            && self.session().is_ok_and(|live| live.same_page_scope(who));
        let mut cache = self.device_caption_cache().borrow_mut();
        let style = cache.scope(who, opted_in)?;
        let first = style.snapshot();
        if style.pending.is_none() {
            style.pending = PendingStyle::start();
        }
        first
    }
}

struct PendingStyle {
    rx: mpsc::Receiver<(Instant, Option<Value>)>,
    deadline: Instant,
}

impl PendingStyle {
    fn start() -> Option<Self> {
        let (tx, rx) = mpsc::sync_channel(1);
        let deadline = Instant::now() + READ_BUDGET;
        let launched = plx_base::task::spawn_small("caption-style", move || {
            let budget = deadline.saturating_duration_since(Instant::now());
            let style = if budget.is_zero() { None } else { read(budget) };
            let _ = tx.send((Instant::now(), style));
        });
        launched.then_some(Self { rx, deadline })
    }
}

fn read(_budget: Duration) -> Option<Value> {
    #[cfg(feature = "tv")]
    return crate::runtime::prefs::style::caption_style(&plx_platform_webos::caption_style_reply(_budget)?);
    #[cfg(not(feature = "tv"))]
    None
}

pub(crate) fn apply_style(look: &mut Value, patch: Value) {
    if let (Value::Object(look), Value::Object(patch)) = (look, patch) {
        look.extend(patch);
    }
}

#[cfg(test)]
mod tests;
