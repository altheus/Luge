//! In-play caption actions are local to the film. A page press is consumed
//! once. A manual selection immediately detaches the live text as well as
//! any in-flight prompt, even on a re-selection of the same stream.
use super::film;
use crate::player::{ass, live_text::LiveText, text_style::TextStyle};
use spool_handoff::{Event, LiveUpdate};
pub use spool_handoff::{CaptionMenu, CaptionRow};
use std::sync::Arc;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CaptionOffer {
    pub order_id: String,
    pub menu: Arc<CaptionMenu>,
    pub pending: bool,
}

#[derive(Default)]
pub(super) struct Captions {
    epoch: u64,
    dismissed: bool,
    revision: u64,
    menu: Option<Arc<CaptionMenu>>,
    pending: bool,
    action: Option<u16>,
    last: u64,
    live: Option<(u64, LiveText)>,
}

impl Captions {
    pub(super) fn new(page: Option<&CaptionMenu>) -> Self {
        let mut state = Self::default();
        state.page(0, page.cloned());
        state
    }

    fn page(&mut self, epoch: u64, menu: Option<CaptionMenu>) -> bool {
        if self.epoch != epoch || self.dismissed { return false }
        if let Some(page) = &menu {
            if page.revision <= self.revision || page.rows.len() > u16::MAX as usize { return false }
            self.revision = page.revision;
        } else {
            self.live = None;
        }
        self.menu = menu.map(Arc::new);
        self.pending = false;
        self.action = None;
        true
    }

    fn choose(&mut self, offer: &CaptionOffer, index: usize) -> bool {
        if self.pending || offer.pending || !self.menu.as_ref().is_some_and(|m| Arc::ptr_eq(m, &offer.menu))
            || !offer.menu.rows.get(index).is_some_and(|row| row.enabled) { return false }
        let Ok(row) = u16::try_from(index) else { return false };
        self.pending = true;
        self.action = Some(row);
        true
    }

    fn dismiss(&mut self) {
        if self.menu.is_none() && self.live.is_none() { return }
        self.epoch = self.epoch.saturating_add(1);
        self.dismissed = true;
        self.menu = None;
        self.live = None;
        self.action = None;
        self.pending = false;
    }

    fn take(&mut self, order: &str, at_ms: u64) -> Option<Event> {
        if std::mem::take(&mut self.dismissed) {
            return Some(Event::CaptionDismissed { order_id: order.into(), epoch: self.epoch })
        }
        let row = self.action.take()?;
        Some(Event::CaptionTool { order_id: order.into(), epoch: self.epoch, revision: self.revision, row, at_ms })
    }

    // A lower bitmap and the transient text share the primary position.
    // Leave the selected caption up until the first live batch arrives.
    fn replaces_primary(&self) -> bool {
        self.live.as_ref().is_some_and(|(_, text)| text.has_cues())
    }

    fn update(&mut self, epoch: u64, instance: u64, update: LiveUpdate) -> bool {
        if self.epoch != epoch || self.menu.is_none() { return false }
        match update {
            LiveUpdate::Begin if instance > self.last => {
                self.last = instance;
                self.live = Some((instance, LiveText::default()));
            }
            LiveUpdate::Begin => return false,
            LiveUpdate::Clear => {
                if instance < self.last { return false }
                self.last = instance;
                self.live = None;
            }
            LiveUpdate::Append { cues } => {
                let Some((id, text)) = &mut self.live else { return false };
                if *id != instance { return false }
                if !text.append(cues.into_iter().map(|c| (c.start_ms, c.end_ms, c.text.0))) {
                    self.dismiss();
                }
            }
        }
        true
    }
}

/// This is the last check before the player queues a new order. A newer
/// selection invalidates the epoch immediately, before the next report.
pub fn accepts_saved(order: &str, epoch: u64) -> bool {
    film().as_ref().is_some_and(|f| !f.closed && f.id == order
        && f.captions.epoch == epoch && !f.captions.dismissed && f.captions.menu.is_some())
}

pub fn caption_menu() -> Option<CaptionOffer> {
    let owner = film();
    let f = owner.as_ref().filter(|f| !f.closed)?;
    let menu = f.captions.menu.clone()?;
    Some(CaptionOffer { order_id: f.id.clone(), menu, pending: f.captions.pending })
}

pub fn choose_caption(offer: &CaptionOffer, index: usize) -> bool {
    film().as_mut().filter(|f| !f.closed && f.id == offer.order_id)
        .is_some_and(|f| f.captions.choose(offer, index))
}

pub fn caption_event(order: &str, at_ms: u64) -> Option<Event> {
    film().as_mut().filter(|f| !f.closed && f.id == order)?.captions.take(order, at_ms)
}

pub fn caption_page(order: &str, epoch: u64, menu: Option<CaptionMenu>) -> bool {
    film().as_mut().filter(|f| !f.closed && f.id == order)
        .is_some_and(|f| f.captions.page(epoch, menu))
}

pub fn live_text(order: &str, epoch: u64, instance: u64, update: LiveUpdate) -> bool {
    film().as_mut().filter(|f| !f.closed && f.id == order)
        .is_some_and(|f| f.captions.update(epoch, instance, update))
}

pub fn previewing() -> bool {
    film().as_ref().is_some_and(|f| !f.closed && f.captions.live.is_some())
}

/// Invoked at the point of manual selection, before a new stream is ready.
pub fn dismiss_captions() {
    if let Some(f) = film().as_mut() { f.captions.dismiss() }
}

pub(crate) fn replaces_primary() -> bool {
    film().as_ref().is_some_and(|f| !f.closed && f.captions.replaces_primary())
}

pub(crate) fn live_source() -> Option<Arc<ass::Source>> {
    // Style reads the same film. Do not retain its lock across that call.
    if !previewing() { return None }
    let style = TextStyle::current();
    let mut owner = film();
    let f = owner.as_mut().filter(|f| !f.closed)?;
    let (_, text) = f.captions.live.as_mut()?;
    text.source(style)
}

#[cfg(test)]
mod tests {
    use super::*;
    use spool_handoff::{LiveCue, Secret};

    fn menu(revision: u64) -> CaptionMenu {
        let row = |enabled| CaptionRow { label: "Option".into(), detail: String::new(), enabled };
        CaptionMenu { revision, title: "Captions".into(), rows: vec![row(true), row(false)] }
    }

    fn offer(c: &Captions) -> CaptionOffer {
        CaptionOffer { order_id: "one".into(), menu: c.menu.clone().unwrap(), pending: c.pending }
    }

    fn append(text: &str) -> LiveUpdate {
        LiveUpdate::Append { cues: vec![LiveCue { start_ms: 10, end_ms: 20, text: Secret(text.into()) }] }
    }

    #[test]
    fn caption_press_is_enabled_current_exact_and_consumed_once() {
        let mut c = Captions::new(Some(&menu(1)));
        let old = offer(&c);
        let other_film = offer(&Captions::new(Some(&menu(1))));
        assert!(!c.choose(&other_film, 0));
        assert!(!c.choose(&old, 1));
        assert!(!c.choose(&old, 2));
        assert!(c.choose(&old, 0));
        assert!(!c.choose(&old, 0));
        assert!(matches!(c.take("one", 123), Some(Event::CaptionTool { row: 0, at_ms: 123, revision: 1, epoch: 0, .. })));
        assert!(c.take("one", 125).is_none());
        assert!(!c.choose(&old, 0));
        assert!(!c.page(0, Some(menu(1))));
        assert!(c.page(0, Some(menu(2))));
        assert!(!c.choose(&old, 0));
        assert!(c.choose(&offer(&c), 0));
        c.dismiss();
        assert_eq!(c.take("one", 124), Some(Event::CaptionDismissed { order_id: "one".into(), epoch: 1 }));
        assert!(c.take("one", 125).is_none());
        assert!(!c.page(0, Some(menu(3))));
        assert!(c.page(1, Some(menu(3))));
    }

    #[test]
    fn caption_live_hides_bitmap_only_after_first_batch_and_restores_it_on_clear() {
        let mut c = Captions::new(Some(&menu(1)));
        assert!(c.update(0, 1, LiveUpdate::Begin));
        assert!(!c.replaces_primary());
        assert!(c.update(0, 1, append("first")));
        assert!(c.replaces_primary());
        assert!(c.update(0, 1, LiveUpdate::Clear));
        assert!(!c.replaces_primary());
        assert!(c.update(0, 2, LiveUpdate::Begin));
        assert!(c.update(0, 2, append("second")));
        c.dismiss();
        assert!(!c.replaces_primary());
    }

    #[test]
    fn caption_live_cannot_return_after_off_or_a_newer_intent() {
        let mut c = Captions::new(Some(&menu(1)));
        assert!(!c.update(0, 1, append("early")));
        assert!(c.update(0, 1, LiveUpdate::Begin));
        assert!(c.update(0, 1, append("first")));
        assert!(c.update(0, 1, LiveUpdate::Clear));
        assert!(!c.update(0, 1, LiveUpdate::Begin));
        assert!(c.update(0, 2, LiveUpdate::Begin));
        assert!(!c.update(0, 1, LiveUpdate::Clear));
        assert!(!c.update(0, 1, append("late")));
        assert!(c.update(0, 2, append("second")));
        c.dismiss();
        assert!(c.live.is_none());
        assert!(c.take("one", 1).is_some());
        assert!(c.page(1, Some(menu(2))));
        assert!(!c.update(0, 3, LiveUpdate::Begin));
        assert!(!c.update(1, 2, append("stale")));
        assert!(c.update(1, 3, LiveUpdate::Begin));
        assert!(c.update(1, 3, append(&"x".repeat(8193))));
        assert!(c.live.is_none());
        assert!(matches!(c.take("one", 1), Some(Event::CaptionDismissed { epoch: 2, .. })));
    }
}
