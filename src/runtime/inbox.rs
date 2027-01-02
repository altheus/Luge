//! An inbox lives only in the active profile menu panel. The panel revision
//! retires every press and response on Back, replacement or viewer change.
mod model;
#[cfg(test)]
mod tests;

use super::{
    account::profile::childs_app,
    client::{Error, Request, Result, Session},
    library::{cards::catalog_card, segment},
    ui::Ui,
};
use model::Page;
use serde_json::{json, Value};
use std::rc::Rc;

const TITLE: &str = "Notifications";
const LIMIT: usize = 20;

pub(super) fn available(fields: &Value) -> bool {
    !childs_app(fields) && fields["temporary"] != true
        && fields["profileId"].as_str().is_some_and(|s| !s.trim().is_empty())
}

pub(super) fn dismiss(ui: &Ui) {
    if ui.panel_is(TITLE) { ui.close(); }
}

pub(super) fn open(ui: &Ui) {
    let Ok(who) = ui.session() else { return };
    if !available(who.fields()) || ui.current_panel() != 0 { return }
    let inbox = Rc::new(Inbox { ui: ui.clone(), who, visit: ui.visit() });
    inbox.start(Page::default(), Action::Refresh);
}

struct Inbox {
    ui: Ui,
    who: Session,
    visit: u64,
}

#[derive(Copy, Clone)]
enum Action { Refresh, Older, Newer, All, Select(usize), Close }

impl Inbox {
    fn live(&self) -> bool {
        self.ui.visit() == self.visit && self.ui.client().check(&self.who).is_ok()
            && self.ui.session().is_ok_and(|s| s.same_page_scope(&self.who) && available(s.fields()))
    }

    fn current(&self, revision: u64) -> bool {
        if self.ui.current_panel() != revision { return false }
        if self.live() { return true }
        self.ui.close();
        false
    }

    fn draw(self: &Rc<Self>, page: Page, message: &str, focus: usize) {
        let mut actions = Vec::new();
        let mut lines = Vec::new();
        let mut add = |line, action| { lines.push(line); actions.push(action); };
        if page.rows.iter().any(|r| r.unread) {
            add(json!({"label":"Mark all read"}), Action::All);
        }
        if !page.cursors.is_empty() {
            add(json!({"label":"Newer notifications"}), Action::Newer);
        }
        for (i, row) in page.rows.iter().enumerate() { add(row.line(), Action::Select(i)); }
        if page.next.is_some() { add(json!({"label":"Older notifications"}), Action::Older); }
        add(json!({"label":"Refresh"}), Action::Refresh);
        add(json!({"label":"Close"}), Action::Close);
        let text = if !message.is_empty() { message }
            else if page.rows.is_empty() { "No notifications yet." }
            else { "Press OK to mark a notification as read and open its title if available." };
        let ui = self.ui.clone();
        let this = self.clone();
        ui.panel(json!({"title":TITLE,"text":text,"lines":lines,"at":focus,"resetFocus":true}), move |n| {
            if !this.live() { this.ui.close(); return }
            if let Some(&action) = actions.get(n) { this.start(page.clone(), action); }
        }, None);
    }

    fn start(self: &Rc<Self>, page: Page, action: Action) {
        if matches!(action, Action::Close) { self.ui.close(); return }
        let ui = self.ui.clone();
        let text = match action {
            Action::All => "Marking all as read…",
            Action::Select(_) => "Checking notification…",
            _ => "Loading notifications…",
        };
        let revision = self.ui.panel(json!({"title":TITLE,"text":text,"resetFocus":true,
            "lines":[{"label":"Close"}]}), move |_| ui.close(), None);
        let this = self.clone();
        self.ui.spawn(async move {
            if !this.current(revision) { return }
            let result = this.run(revision, page.clone(), action).await;
            if !this.current(revision) { return }
            match result {
                Ok((page, focus)) => this.draw(page, "", focus),
                Err(Error::Changed) => this.ui.close(),
                Err(error) if !page.rows.is_empty() && (error == Error::Network
                    || matches!(error.status(), Some(500..=599))) => {
                    // A transport failure can leave a receipt in doubt. Keep
                    // same-viewer text for reference but retire every action.
                    let mut lines = vec![json!({"label":"Refresh"}), json!({"label":"Close"})];
                    for row in &page.rows {
                        let mut line = row.line();
                        line["more"] = false.into();
                        lines.push(line);
                    }
                    let owner = this.clone();
                    this.ui.panel(json!({"title":TITLE,"resetFocus":true,"lines":lines,
                        "text":"Offline or unavailable. These notifications may be out of date."}),
                        move |index| match index {
                            0 if owner.live() => owner.start(Page::default(), Action::Refresh),
                            0 | 1 => owner.ui.close(),
                            _ => {}
                        }, None);
                }
                Err(error) => {
                    // Drop stale rows, cursors and mutation authority together.
                    let text = match error.status() {
                        Some(401 | 403) => "This profile can’t access these notifications.",
                        Some(400 | 404 | 409 | 410 | 422) => "This inbox has changed. Refresh to see the latest notifications.",
                        _ if matches!(action, Action::All | Action::Select(_)) =>
                            "Couldn’t confirm the update. Refresh to check what changed.",
                        _ => "Couldn’t load notifications. Choose Refresh to try again.",
                    };
                    this.draw(Page::default(), text, 0);
                }
            }
        });
    }

    async fn send(&self, revision: u64, request: Request) -> Result<Value> {
        let retired = || !self.current(revision);
        let response = self.ui.client().response(&self.who, &request, &retired).await?;
        if retired() { return Err(Error::Changed) }
        let expected = if request.method == "GET" { 200 } else { 204 };
        if response.status != expected {
            return Err(if (200..300).contains(&response.status) { Error::invalid() }
                else { Error::http(&response) })
        }
        request.json(&response)
    }

    async fn run(&self, revision: u64, mut page: Page, action: Action) -> Result<(Page, usize)> {
        match action {
            Action::Refresh => page = Page::default(),
            Action::Older => page.cursors.push(page.next.take().ok_or_else(Error::invalid)?),
            Action::Newer => { page.cursors.pop(); }
            Action::All => {
                let body = json!({"through":page.through});
                self.send(revision, Request::write("POST", "/notifications/read-all", Some(&body))
                    .without_replay()).await?;
                for row in &mut page.rows { row.unread = false; }
                return Ok((page, 0))
            }
            Action::Select(i) => {
                let row = page.rows.get_mut(i).ok_or_else(Error::invalid)?;
                if row.unread {
                    let path = format!("/notifications/{}/read", segment(&row.id));
                    self.send(revision, Request::write("POST", path, None).without_replay()).await?;
                    row.unread = false;
                }
                if let Some(id) = &row.target {
                    let current = || self.current(revision);
                    let args = json!({"id":id,"profile":self.who.profile()});
                    let raw = self.ui.client().guarded(&self.who, "catalogItem", args, &current).await?;
                    if !current() { return Err(Error::Changed) }
                    let mut card = catalog_card(&raw);
                    if raw["library_id"].is_string() || raw["library_id"].is_number() {
                        card["LibraryId"] = raw["library_id"].as_str().map(String::from)
                            .unwrap_or_else(|| raw["library_id"].to_string()).into();
                    }
                    let kind = match card["Type"].as_str() {
                        Some("Series") => "series",
                        Some("Movie" | "Episode") => "film",
                        _ => return Err(Error::invalid()),
                    };
                    if card["Id"].as_str() != Some(id.as_str()) { return Err(Error::invalid()) }
                    self.ui.close();
                    self.ui.go_verified(&self.who, kind, id, card);
                }
                let focus = i + usize::from(!page.cursors.is_empty())
                    + usize::from(page.rows.iter().any(|r| r.unread));
                return Ok((page, focus))
            }
            Action::Close => return Err(Error::Changed),
        }
        let mut path = format!("/notifications?limit={LIMIT}&status=all");
        if let Some(cursor) = page.cursors.last() {
            path.push_str("&cursor=");
            path.push_str(&segment(cursor));
        }
        let data = self.send(revision, Request::get(path)).await?;
        let profile = self.who.fields()["profileId"].as_str().ok_or(Error::Changed)?;
        let next = Page::parse(&data, profile, page.cursors, &page.through).ok_or_else(Error::invalid)?;
        Ok((next, 0))
    }
}
