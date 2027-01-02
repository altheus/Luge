//! Browse pages share an account, card projections and library discovery.
//! A page visit also owns its pending reads, choices and queued actions.
mod bar;
mod grid;
mod menu;
mod pick;
mod rails;
mod requests;
#[cfg(test)]
mod tests;

use crate::runtime::{
    account::profile::childs_app,
    catalog::episodes::WatchMark,
    client::{Error, Result, Session},
    tasks::Shared,
    titles,
    ui::Ui,
};
use serde_json::{json, Value};
use std::{cell::RefCell, collections::HashMap, future::{poll_fn, Future}, pin::pin, rc::Rc, task::Poll};

#[derive(Default)]
struct State {
    identity: Rc<()>,
    owner: Option<Session>,
    generation: u64,
    bar: bar::Bar,
    rails: rails::Rails,
    grids: HashMap<String, grid::Handle>,
    removing_history: bool,
    search: grid::Search,
    pick: pick::Pick,
    requests: requests::Requests,
}

#[derive(Clone)]
pub(crate) struct Browse {
    ui: Ui,
    state: Rc<RefCell<State>>,
    pub(super) layout_writes: Rc<RefCell<HashMap<String, Shared<()>>>>,
}

/// Season offers use a separate catalog mapping. A status refusal still
/// applies to every Requests surface for this viewer and permission epoch.
#[derive(Clone)]
pub(crate) struct SeasonAccess {
    owner: Browse,
    page: Page,
    epoch: u64,
}

impl SeasonAccess {
    pub(crate) fn current(&self) -> bool {
        self.owner.current(&self.page) && self.owner.request_epoch() == self.epoch
            && !self.owner.requests_denied()
    }

    pub(crate) fn check_status(&self, reply: &Result<Value>) {
        if requests::denied(reply) { self.owner.revoke_requests(&self.page,self.epoch); }
    }

    pub(crate) fn check_write(&self, reply: &Result<()>) {
        if reply.as_ref().is_err_and(|e| e.status() == Some(403)) {
            self.owner.revoke_requests(&self.page,self.epoch);
        }
    }
}

#[derive(Clone)]
struct Page {
    identity: Rc<()>,
    who: Session,
    generation: u64,
    visit: u64,
}

fn text(v: &Value) -> &str { v.as_str().unwrap_or_default() }
fn list(v: &Value) -> &[Value] { v.as_array().map(Vec::as_slice).unwrap_or_default() }
fn key(v: &Value) -> String {
    if let Value::Number(n) = v { n.to_string() } else { text(v).into() }
}
fn index(v: &Value) -> Option<usize> { key(v).parse().ok() }

// Independent reads start on the same core turn. A refused required read
// cancels its sibling, including a sibling still waiting on the transport.
async fn pair<A, B>(a: impl Future<Output = Result<A>>, b: impl Future<Output = Result<B>>) -> Result<(A, B)> {
    let (mut a, mut b) = (pin!(a), pin!(b));
    let (mut left, mut right) = (None, None);
    poll_fn(|cx| {
        if left.is_none() {
            if let Poll::Ready(value) = a.as_mut().poll(cx) { left = Some(value?); }
        }
        if right.is_none() {
            if let Poll::Ready(value) = b.as_mut().poll(cx) { right = Some(value?); }
        }
        if left.is_some() && right.is_some() {
            Poll::Ready(Ok((left.take().unwrap(), right.take().unwrap())))
        } else { Poll::Pending }
    }).await
}

impl Browse {
    pub(crate) fn new(ui: Ui) -> Self {
        let state = Rc::new(RefCell::new(State::default()));
        let weak = Rc::downgrade(&state);
        ui.on_watched(move |who, change| {
            let Some(state) = weak.upgrade() else { return };
            let mut state = state.borrow_mut();
            if !state.owner.as_ref().is_some_and(|owner| owner.same_page_scope(who)) { return }
            for grid in state.grids.values() { grid.borrow_mut().mark(change); }
            state.rails.mark(who, change);
        });
        let browse = Self { ui, state, layout_writes:Rc::default() };
        browse.bind_home_mark();
        browse
    }

    pub(crate) fn forget(&self) { self.state.replace(State::default()); }

    pub(crate) fn on_show(&self, _kind: &str) {
        super::inbox::dismiss(&self.ui);
        let mut state = self.state.borrow_mut();
        state.pick.interrupt();
        for grid in state.grids.values() { grid.borrow_mut().interrupt(); }
    }

    // Series and Arrange can read Home before the next Browse visit.
    // The same profile ID can have a new login or newly restricted access.
    fn bind_viewer(&self, who: &Session) {
        let generation = self.ui.viewer();
        let owner = self.state.borrow().owner.clone();
        if self.state.borrow().generation != generation ||
            owner.as_ref().is_none_or(|old| !who.same_page_scope(old) || self.ui.client().check(old).is_err()) {
            self.state.replace(State { owner:Some(who.clone()), generation, ..State::default() });
        }
    }

    pub(crate) fn season_access(&self, who: &Session) -> Option<SeasonAccess> {
        let page = self.page().ok()?;
        if !page.who.same_page_scope(who) || childs_app(page.who.fields()) || self.requests_denied() {
            return None
        }
        Some(SeasonAccess { owner:self.clone(), page, epoch:self.request_epoch() })
    }

    fn page(&self) -> Result<Page> {
        let who = self.ui.session()?;
        self.bind_viewer(&who);
        let generation = self.ui.viewer();
        Ok(Page { identity:self.state.borrow().identity.clone(), who, generation, visit:self.ui.visit() })
    }

    fn live(&self, p: &Page) -> bool {
        self.ui.viewer() == p.generation && Rc::ptr_eq(&self.state.borrow().identity, &p.identity)
            && self.ui.client().check(&p.who).is_ok()
    }

    fn current(&self, p: &Page) -> bool { self.ui.visit() == p.visit && self.live(p) }

    pub(crate) fn show(&self, kind: &str, id: &str) -> bool {
        if !matches!(kind, "rails" | "grid" | "pick") { return false }
        let Ok(page) = self.page() else { return true };
        let (this, kind, id) = (self.clone(), kind.to_owned(), id.to_owned());
        self.ui.spawn(async move {
            if !this.current(&page) { return }
            let result = match kind.as_str() {
                "rails" if id == "requests" => this.requests_page(&page).await,
                "rails" => this.load_rails(&page, &id).await,
                "grid" => this.grid_page(&page, &id).await,
                _ => this.pick_page(&page),
            };
            if let Err(error) = result {
                if error != Error::Changed && this.current(&page) {
                    this.ui.failed(&kind, &id, &error.text("This page couldn't be loaded."));
                }
            }
        });
        true
    }

    pub(crate) fn action(&self, name: &str, args: &[Value]) -> bool {
        let arg = args.first().unwrap_or(&Value::Null);
        match name {
            "devicesChanged" => if let Ok(p) = self.page() { self.draw_bar(&p); },
            "focusedPlay" => {
                let Ok(p) = self.page() else { return true };
                let Ok(cards) = self.ui.cards(&p.who) else { return true };
                let library = args.get(1).and_then(Value::as_str);
                let item = cards.borrow().item(text(arg), library).ok().flatten().cloned();
                if let Some(item) = item.filter(|i| matches!(text(&i["Type"]), "Movie" | "Series" | "Episode")
                    && !i["Id"].as_str().is_none_or(|id| id.is_empty() || id.starts_with("request:"))
                    && !i["BoxSet"].is_object() && !i["CollectionCard"].is_object()) {
                    self.play_card(&p, item);
                }
            }
            "titleMenu" => self.title_menu(text(arg), args.get(1)),
            "cardMenu" => self.card_menu(text(arg), args.get(1).map(text).unwrap_or_default(), args.get(2).and_then(Value::as_str)),
            "request" => self.request(text(arg)),
            "requestHold" => if let [key, record] = args { self.request_hold(text(key),text(record)); },
            "openInbox" if args.is_empty() => super::inbox::open(&self.ui),
            "openWatchTogether" if args.is_empty() => super::rooms::hub(&self.ui),
            "panelText" => {
                if let [revision, value] = args {
                    if let (Some(revision), Some(value)) = (revision.as_u64(), value.as_str()) {
                        self.ui.submit_panel_text(revision, value);
                    }
                }
            }
            "railsRetry" if args.is_empty() => {
                let (kind, id) = self.ui.open();
                if kind == "rails" && matches!(id.as_str(), "home" | "foryou") { self.retry_rails(id); }
            }
            "pickBack" | "pickDo" => self.pick_action(name, index(arg)),
            "gridType" | "gridRetry" | "gridMore" | "gridLetter" | "gridClearWords" |
            "gridTab" | "gridPill" => self.grid_action(name, arg),
            _ => return false,
        }
        true
    }
}
