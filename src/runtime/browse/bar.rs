use super::*;
use crate::runtime::{
    account::{avatars, profile::hidden_from_child},
    catalog::{browse::library_kind, pick::{Offers, PROBE}},
};
use std::collections::HashSet;

#[derive(Default)]
pub(super) struct Bar {
    turn: u64,
    libraries: Option<Shared<Result<Value>>>,
    no_collections: HashSet<u64>,
    last: Vec<Value>,
    asks: bool,
    request_epoch: u64,
    request_denied: bool,
    offers: Offers,
}

fn of_type<'a>(section: &str, rows: &'a [Value]) -> Vec<&'a Value> {
    rows.iter().filter(|row| {
        let kind = library_kind(text(&row["type"]));
        if section == "series" { matches!(kind.as_str(), "series" | "show" | "shows" | "tv" | "mixed") }
        else { matches!(kind.as_str(), "movie" | "movies" | "mixed") }
    }).collect()
}

fn link(label: &str, icon: &str, kind: &str, id: &str) -> Value {
    json!({"label":label,"icon":icon,"show":[kind,id]})
}

impl Bar {
    fn parts(&self, section: &str, row: &Value) -> Vec<Value> {
        let id = key(&row["id"]);
        let mut parts = vec![
            link("Recommended", "sparkles", "rails", &format!("{section}:{id}")),
            link("Browse", "grid", "grid", &format!("browse:{section}:{id}")),
        ];
        if !row["id"].as_u64().is_some_and(|n| self.no_collections.contains(&n)) {
            parts.push(link("Collections", "collections", "grid", &format!("collections:{section}:{id}")));
        }
        parts
    }

    fn items(&self, who: &Value) -> Vec<Value> {
        let mut items = vec![link("", "search", "grid", "search"), link("Home", "", "rails", "home")];
        for (section, label, icon) in [("movies","Movies","film"), ("series","Series","series")] {
            let some = of_type(section, &self.last);
            let more = match some.as_slice() {
                [] => continue,
                [one] => self.parts(section, one),
                _ => some.iter().map(|one| {
                    let mut entry = link(text(&one["name"]), icon, "rails", &format!("{section}:{}", key(&one["id"])));
                    entry["more"] = json!(self.parts(section, one));
                    entry
                }).collect(),
            };
            items.push(json!({"label":label,"icon":"","show":["rails",section],"more":more}));
        }
        let mut more = vec![
            link("Recommendations","sparkles","rails","foryou"),
            link("Favorites","heart","grid","favorites"),
            link("Watchlist","bookmark","grid","watchlist"),
        ];
        if self.offers.offered(who) { more.push(link("Pick Something for Us","film","pick","")); }
        items.push(json!({"label":"For You","icon":"","show":["rails","foryou"],"more":more}));
        if !childs_app(who) || !hidden_from_child("calendar") {
            items.push(link("Calendar","","calendar",""));
        }
        items
    }
}

fn picture(who: &Value, people: Option<&[Value]>) -> String {
    let server = text(&who["serverUrl"]);
    if let Some(person) = people.and_then(|rows| rows.iter().find(|person| person["id"] == who["profileId"])) {
        return avatars::url(server, person["avatarEmoji"].as_str(), person["avatarUrl"].as_str());
    }
    let avatar = who["profileAvatar"].as_str();
    if people.is_none() && avatar.is_some_and(|s| s.starts_with("preset:")) { return String::new() }
    avatars::url(server, avatar, None)
}

fn hostname(server: &str) -> &str {
    let Some((_, rest)) = server.split_once("://") else { return "Silo" };
    let host = rest.split('/').next().unwrap_or_default();
    if let Some(n) = host.find(']') { &host[..=n] } else { host.split(':').next().unwrap_or("Silo") }
}

impl Browse {
    pub(crate) fn profile_picture(&self, who: &Value) -> String {
        picture(who, self.ui.profiles_of(who).as_deref())
    }

    pub(super) async fn libraries(&self, p: &Page) -> Result<Value> {
        if !self.live(p) { return Err(Error::Changed) }
        let existing = self.state.borrow().bar.libraries.clone();
        let pending = existing.unwrap_or_else(|| {
            let pending = Shared::default();
            self.state.borrow_mut().bar.libraries = Some(pending.clone());
            let (this, p, reply) = (self.clone(), p.clone(), pending.clone());
            self.ui.spawn(async move {
                let result = titles::get_libraries(this.ui.client(), &p.who).await;
                if result.is_err() && this.live(&p) {
                    let mut state = this.state.borrow_mut();
                    if state.bar.libraries.as_ref().is_some_and(|s| s.same(&reply)) {
                        state.bar.libraries = None;
                    }
                }
                reply.finish(result);
            });
            pending
        });
        self.ui.library(&p.who)?.bind_libraries(pending.clone());
        pending.wait().await
    }

    pub(super) async fn selected_library(&self, p: &Page, section: &str, id: &str) -> Result<Option<Value>> {
        let rows = self.libraries(p).await?;
        let some = of_type(section, list(&rows));
        Ok(some.iter().find(|row| key(&row["id"]) == id).or_else(|| some.first()).map(|row| (**row).clone()))
    }

    pub(super) fn request_grant(&self, p: &Page) -> Option<u64> {
        if !self.live(p) || childs_app(p.who.fields()) { return None }
        let state = self.state.borrow();
        state.bar.asks.then_some(state.bar.request_epoch)
    }

    pub(super) fn request_epoch(&self) -> u64 { self.state.borrow().bar.request_epoch }

    pub(super) fn requests_denied(&self) -> bool { self.state.borrow().bar.request_denied }

    // One authorization boundary for the menu, search, details and queued
    // writes. A refusal must also invalidate an older pending menu probe,
    // without interrupting unrelated profile or library reads.
    pub(super) fn revoke_requests(&self, p: &Page, epoch: u64) {
        if !self.live(p) || self.request_epoch() != epoch { return }
        {
            let mut state = self.state.borrow_mut();
            state.bar.request_epoch += 1;
            state.bar.asks = false;
            state.bar.request_denied = true;
            state.requests = requests::Requests::default();
        }
        self.clear_request_hits(true);
        if self.ui.at("rails","requests") { self.ui.page("rails", "requests", json!({"rows":[]})); }
        self.draw_bar(p);
    }

    pub(super) fn requests_allowed(&self, status: Value) {
        let mut state = self.state.borrow_mut();
        state.bar.request_denied = false;
        state.requests.status = status;
    }

    pub(super) fn draw_bar(&self, p: &Page) {
        if !self.live(p) { return }
        let who = p.who.fields();
        let people = self.ui.profiles_of(who);
        let child = childs_app(who);
        let items = self.state.borrow().bar.items(who);
        let mut first = vec![];
        if self.request_grant(p).is_some() { first.push(link("Requests","requests","rails","requests")); }
        first.push(link("History","history","grid","history"));
        if crate::runtime::inbox::available(who) {
            first.push(json!({"label":"Notifications","icon":"requests","call":"openInbox"}));
        }
        if self.ui.room_player().is_some() && crate::runtime::rooms::offered(&self.ui, &p.who) {
            first.push(json!({"label":"Watch Together","icon":"screens","call":"openWatchTogether"}));
        }
        if self.ui.has_screens() {
            first.push(json!({"label":"Other Screens","icon":"screens","call":"openScreens"}));
        }
        let mut last = vec![if child { json!({"label":"Settings","icon":"settings","call":"openSettings"}) }
            else { link("Settings","settings","settings","") }];
        let limited = crate::runtime::account::child::limited(&self.ui.saved().store.borrow(),Some(who));
        if limited || people.as_ref().is_none_or(|rows| rows.len() > 1) {
            last.push(json!({"label":"Switch Profile","icon":"switch","call":"switchProfile"}));
        }
        if !limited {
        last.push(json!({"label":"Change Account","icon":"server","call":"changeAccount"}));
        last.push(json!({"label":"Sign Out","icon":"out","call":"signOut"}));
        }
        let name = text(&who["username"]);
        let image = picture(who, people.as_deref());
        let initial = avatars::avatar_text(if image.is_empty() { who["profileAvatar"].as_str() } else { None }, name);
        let server = self.ui.saved().selected().ok().flatten().unwrap_or_default();
        let place = server["name"].as_str().unwrap_or_else(|| hostname(p.who.server()));
        let kind = if child { "CHILD" } else { "PROFILE" };
        self.ui.page("bar", "", json!({"items":items,"menu":[first,last],"name":name,
            "under":format!("{kind} · {}",place.to_uppercase()),"image":image,"initial":initial}));
    }

    fn bar_current(&self, p: &Page, turn: u64) -> bool {
        self.live(p) && self.state.borrow().bar.turn == turn
    }

    pub(crate) fn bar(&self) {
        let Ok(page) = self.page() else { return };
        let turn = {
            let mut state = self.state.borrow_mut();
            state.bar.turn += 1;
            state.bar.asks = false;
            state.bar.request_epoch += 1;
            state.bar.last.clear();
            state.bar.turn
        };
        let epoch = self.request_epoch();
        self.clear_request_hits(false);
        self.ui.set_profiles(&page.who, vec![]);
        self.draw_bar(&page);
        if !childs_app(page.who.fields()) {
            let (this,p) = (self.clone(), page.clone());
            self.ui.spawn(async move {
                let Ok(api) = this.ui.library(&p.who) else { return };
                let current = || this.bar_current(&p, turn) && this.request_epoch() == epoch;
                let reply = api.requests_while(&current).get_requests_feature_status().await;
                if !this.bar_current(&p, turn) || this.request_epoch() != epoch { return }
                if requests::denied(&reply) {
                    this.revoke_requests(&p,epoch);
                } else if let Ok(status) = reply {
                    this.requests_allowed(status);
                    this.state.borrow_mut().bar.asks = true;
                    this.draw_bar(&p);
                }
            });
        }
        let probe = self.state.borrow_mut().bar.offers.begin(page.who.fields());
        if let Some(owner) = probe {
            let (this,p) = (self.clone(), page.clone());
            self.ui.spawn(async move {
                let status = match this.ui.client().get(&p.who, PROBE).await {
                    Ok(_) => Some(200), Err(error) => error.status(),
                };
                if !this.live(&p) { return }
                this.state.borrow_mut().bar.offers.finish(owner, status);
                if this.state.borrow().bar.offers.offered(p.who.fields()) { this.draw_bar(&p); }
            });
        }
        let (this,p) = (self.clone(), page.clone());
        let login = self.ui.saved().edit(|reg,s| reg.selected_lifetime(s));
        self.ui.spawn(async move {
            let Some(login) = login else { return };
            let current = || this.bar_current(&p, turn)
                && this.ui.saved().edit(|reg,s| reg.selected_lifetime(s)).is_some_and(|live| live.ptr_eq(&login));
            let Ok(Value::Array(rows)) = this.ui.client().guarded(&p.who, "profiles", json!({}), &current).await else { return };
            if current() {
                let Some(live) = crate::runtime::entry::observe_profiles(&this.ui, &p.who, &login, &rows) else { return };
                if live.fields()["profileIsChild"] != p.who.fields()["profileIsChild"] {
                    this.ui.restrict_viewer();
                    // An unclassified profile already has child access. Keep
                    // its current page and reads, but never a prior approval.
                    if !p.who.same_page_scope(&live) {
                        this.ui.bar();
                        this.ui.again();
                        return;
                    }
                }
                this.ui.set_profiles(&live, rows);
                this.draw_bar(&p);
            }
        });
        let this = self.clone();
        self.ui.spawn(async move {
            let mut wait = 2000;
            while this.bar_current(&page, turn) {
                if let Ok(rows) = this.libraries(&page).await {
                    if !this.bar_current(&page, turn) { return }
                    this.state.borrow_mut().bar.last = list(&rows).to_vec();
                    this.draw_bar(&page);
                    this.check_collections(&page, turn, list(&rows)).await;
                    return
                }
                if !this.bar_current(&page, turn) { return }
                this.ui.delay(wait).await;
                wait = (wait * 2).min(30_000);
            }
        });
    }

    async fn check_collections(&self, p: &Page, turn: u64, rows: &[Value]) {
        let mut pending = vec![];
        for id in rows.iter().filter_map(|row| row["id"].as_u64()) {
            let done = Shared::default();
            pending.push(done.clone());
            let (ui, who) = (self.ui.clone(), p.who.clone());
            self.ui.spawn(async move {
                let rows = titles::get_library_collections(ui.client(), &who, id).await;
                done.finish((id, matches!(rows, Ok(Value::Array(v)) if v.is_empty())));
            });
        }
        for read in pending {
            let (id, empty) = read.wait().await;
            if !self.bar_current(p, turn) { return }
            if empty { self.state.borrow_mut().bar.no_collections.insert(id); }
        }
        if self.bar_current(p, turn) { self.draw_bar(p); }
    }
}
