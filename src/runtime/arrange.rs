//! Arrange Home page. The catalogue still owns layout migration, merging and storage.
use serde_json::{json, Value};
use std::collections::HashMap;

const READ: &str = "Can't load these sections. Check the connection to Silo and try again.";
const SAVE: &str = "Couldn't save the changes. Showing the last confirmed layout.";
const CONFLICT: &str = "The layout changed on another device. Review the sections and try again.";

#[derive(Default)]
pub(super) struct Arrange {
    serial: u64,
    menu: Option<u64>,
    libraries: Vec<Value>,
    current: Option<Page>,
    // A save and the presses queued behind it outlive the editor, but never the viewer.
    detached: Vec<Page>,
}

#[derive(Clone, Copy)]
enum Request {
    Layout,
    Rails,
    Save,
    Recover,
}

#[derive(Default)]
struct Page {
    library: Option<i64>,
    needs_layout: bool,
    request: Option<(u64, Request)>,
    failed: bool,
    notice: &'static str,
    rails: Option<Vec<Rail>>,
    confirmed: Value,
    rows: Vec<Value>,
    pending: Option<Value>,
}

struct Rail {
    id: String,
    title: String,
    count: usize,
}

fn next(serial: &mut u64) -> u64 {
    *serial += 1;
    *serial
}

impl Arrange {
    pub(super) fn editable_scope(&self) -> Option<Option<i64>> {
        self.current.as_ref().filter(|page| page.can_reset()).map(|page| page.library)
    }

    pub(super) fn custom_to_delete(&self, id: &str) -> Option<(Option<i64>, String)> {
        let page = self.current.as_ref().filter(|page| page.can_reset())?;
        let row = page.rows.iter().find(|row| row["id"] == id && row["custom"] == true)?;
        Some((page.library,row["title"].as_str()?.into()))
    }

    pub(super) fn handle(&mut self, e: &Value) -> Vec<Value> {
        match e["op"].as_str() {
            Some("show") => self.open(None, e),
            Some("leave") => {
                self.leave();
                vec![]
            }
            Some("forget") => {
                *self = Self {
                    serial: self.serial,
                    ..Self::default()
                };
                vec![]
            }
            Some("reply") => self.reply(e),
            Some("arrangePage") => {
                let Some(page) = &self.current else {
                    return vec![];
                };
                // Only an explicit zero selects Home. A stale library index
                // must never redirect subsequent edits to a different scope.
                let library = match e["arg"].as_u64() {
                    Some(0) => None,
                    Some(n) if page.rails.is_none() => {
                        let Some(id) = usize::try_from(n - 1).ok()
                            .and_then(|i| self.libraries.get(i))
                            .and_then(|lib| lib["id"].as_i64())
                        else { return vec![] };
                        Some(id)
                    }
                    _ => return vec![],
                };
                if page.library == library && !page.failed {
                    return vec![];
                }
                self.open(library, e)
            }
            Some("arrangeAdd") => {
                let Some(page) = self.current.as_mut().filter(|page| page.can_reset()) else {
                    return vec![];
                };
                page.pending = Some(json!({"add_collection":e["pick"],"hidden":{}}));
                let save = page.start(Request::Save, &mut self.serial);
                vec![page.draw(&self.libraries,&e["local"],&e["cached"]), save]
            }
            Some("arrangeDelete") => {
                let Some(id) = e["arg"].as_str() else { return vec![] };
                if self.custom_to_delete(id).is_none() { return vec![] }
                let page = self.current.as_mut().unwrap();
                page.pending = Some(json!({"delete":id,"hidden":{}}));
                let save = page.start(Request::Save, &mut self.serial);
                vec![page.draw(&self.libraries,&e["local"],&e["cached"]), save]
            }
            Some("arrangeReset") => {
                let Some(page) = self.current.as_mut().filter(|page| page.can_reset()) else {
                    return vec![];
                };
                page.pending = Some(json!({"reset":true}));
                let save = page.start(Request::Save, &mut self.serial);
                vec![page.draw(&self.libraries,&e["local"],&e["cached"]), save]
            }
            Some("arrangeShow" | "arrangeMove" | "arrangePlace") => {
                let Some(page) = &mut self.current else {
                    return vec![];
                };
                page.edit(e, &self.libraries, &mut self.serial)
            }
            _ => vec![],
        }
    }

    fn open(&mut self, library: Option<i64>, e: &Value) -> Vec<Value> {
        self.detach();
        if e["op"] == "show" {
            self.libraries.clear();
        }
        let page = Page {
            library,
            needs_layout: true,
            ..Page::default()
        };
        let mut effects = vec![page.draw(&self.libraries, &e["local"], &e["cached"])];
        if e["op"] == "show" {
            let ticket = next(&mut self.serial);
            self.menu = Some(ticket);
            effects.push(json!({"op":"libraries", "ticket":ticket}));
        }
        self.current = Some(page);
        self.load_if_ready(&mut effects);
        effects
    }

    // The catalogue serializes individual calls. A read queued during a save
    // could otherwise run before the next edit, which still lives in Rust.
    fn load_if_ready(&mut self, effects: &mut Vec<Value>) {
        let Some(page) = &mut self.current else {
            return;
        };
        if page.needs_layout && !self.detached.iter().any(|p| p.library == page.library) {
            page.needs_layout = false;
            effects.push(page.start(Request::Layout, &mut self.serial));
        }
    }

    fn leave(&mut self) {
        self.menu = None;
        self.detach();
    }

    fn detach(&mut self) {
        if let Some(page) = self.current.take() {
            if matches!(page.request, Some((_, Request::Save | Request::Recover))) {
                self.detached.push(page);
            }
        }
    }

    fn reply(&mut self, e: &Value) -> Vec<Value> {
        let Some(ticket) = e["ticket"].as_u64() else {
            return vec![];
        };
        if self.menu == Some(ticket) {
            self.menu = None;
            if e["error"] == true {
                return vec![];
            }
            self.libraries = list(&e["result"]).to_vec();
        } else if let Some(i) = self.detached.iter().position(|p| p.waiting(ticket)) {
            if let Some(task) = self.detached[i].accept(e, &mut self.serial) {
                return vec![task];
            }
            let words = self.detached.swap_remove(i).notice;
            let mut effects = vec![];
            if !words.is_empty() {
                effects.push(json!({"op":"notice", "words":words}));
            }
            self.load_if_ready(&mut effects);
            return effects;
        } else {
            let Some(page) = self.current.as_mut().filter(|p| p.waiting(ticket)) else {
                return vec![];
            };
            if let Some(task) = page.accept(e, &mut self.serial) {
                if matches!(page.request, Some((_, Request::Recover))) {
                    return vec![page.draw(&self.libraries, &e["local"], &e["cached"]), task];
                }
                return vec![task];
            }
        }
        self.current
            .iter()
            .map(|p| p.draw(&self.libraries, &e["local"], &e["cached"]))
            .collect()
    }
}

impl Page {
    fn can_reset(&self) -> bool {
        !self.failed && self.request.is_none() && self.confirmed["rows"].is_array()
    }

    fn waiting(&self, ticket: u64) -> bool {
        self.request.is_some_and(|(id, _)| id == ticket)
    }

    fn start(&mut self, request: Request, serial: &mut u64) -> Value {
        let ticket = next(serial);
        self.request = Some((ticket, request));
        let op = match request {
            Request::Layout | Request::Recover => "layout",
            Request::Rails => "rails",
            Request::Save => "save",
        };
        let mut effect = json!({"op":op, "ticket":ticket});
        if let Some(id) = self.library.filter(|_| !matches!(request, Request::Rails)) {
            effect["library"] = json!(id);
        }
        if matches!(request, Request::Save) {
            effect["layout"] = self.confirmed.clone();
            effect["edit"] = self.pending.take().expect("save requires an edit");
        }
        effect
    }

    // Keep optimistic presses visible while saving. Recovery announces the pending check immediately.
    fn accept(&mut self, e: &Value, serial: &mut u64) -> Option<Value> {
        let (_, request) = self.request.take()?;
        let result = &e["result"];
        let error = e["error"] == true;
        match request {
            Request::Layout if self.library.is_none() && !error && result.is_null() => {
                return Some(self.start(Request::Rails, serial));
            }
            Request::Layout => {
                self.failed = error || !result["rows"].is_array();
                if !self.failed {
                    self.confirmed = result.clone();
                }
            }
            Request::Rails => {
                self.failed = error || !result.is_array();
                if !self.failed {
                    self.rails = Some(list(result).iter().filter_map(Rail::populated).collect());
                }
            }
            Request::Save => {
                if error || !result["rows"].is_array() {
                    return Some(self.start(Request::Recover, serial));
                }
                self.confirmed["rows"] = result["rows"].clone();
                if result["outcome"] != "saved" {
                    self.notice = CONFLICT;
                } else if self.pending.is_some() {
                    return Some(self.start(Request::Save, serial));
                }
            }
            Request::Recover => {
                if !error && result["rows"].is_array() {
                    self.confirmed = result.clone();
                }
                self.notice = SAVE;
            }
        }
        // Later edits may depend on rows which were never saved.
        self.pending = None;
        self.rows = list(&self.confirmed["rows"]).to_vec();
        None
    }

    fn edit(&mut self, e: &Value, libraries: &[Value], serial: &mut u64) -> Vec<Value> {
        let Some(id) = e["arg"].as_str() else {
            return vec![];
        };
        // Edits based on an unconfirmed layout cannot be replayed safely.
        if matches!(self.request, Some((_, Request::Recover))) {
            return vec![self.draw(libraries, &e["local"], &e["cached"])];
        }
        let moving = matches!(e["op"].as_str(),Some("arrangeMove" | "arrangePlace"));
        if let Some(rails) = &self.rails {
            let mut local = e["local"].clone();
            if moving {
                let mut ids: Vec<_> = ordered(rails, &local).iter().map(|r| json!(r.id)).collect();
                let Some(at) = ids.iter().position(|v| v == id) else {
                    return vec![];
                };
                let Some(to) = destination(at, ids.iter(), e) else {
                    return vec![];
                };
                let moved = ids.remove(at);
                ids.insert(to, moved);
                // Empty rows may return. Keep their remembered IDs after the active ones.
                for old in list(&local["order"]) {
                    if !ids.contains(old) {
                        ids.push(old.clone());
                    }
                }
                local["order"] = Value::Array(ids);
            } else {
                if !rails.iter().any(|rail| rail.id == id) {
                    return vec![];
                }
                let mut hidden = list(&local["hidden"]).to_vec();
                if hidden.iter().any(|v| v == id) {
                    hidden.retain(|v| v != id);
                } else {
                    hidden.push(json!(id));
                }
                local["hidden"] = Value::Array(hidden);
            }
            return vec![
                json!({"op":"local", "value":local}),
                self.draw(libraries, &local, &e["cached"]),
            ];
        }

        let Some(at) = self.rows.iter().position(|r| r["id"] == id) else {
            return vec![];
        };
        if moving {
            let Some(to) = destination(at, self.rows.iter().map(|row| &row["id"]), e) else {
                return vec![];
            };
            let moved = self.rows.remove(at);
            self.rows.insert(to, moved);
            let order: Vec<_> = self.rows.iter().map(|r| &r["id"]).collect();
            self.pending.get_or_insert_with(empty_edit)["order"] = json!(order);
        } else {
            let hidden = self.rows[at]["hidden"] != true;
            self.rows[at]["hidden"] = json!(hidden);
            self.pending.get_or_insert_with(empty_edit)["hidden"][id] = json!(hidden);
        }
        self.notice = "";
        let save = self.request.is_none().then(|| self.start(Request::Save, serial));
        let mut effects = vec![self.draw(libraries, &e["local"], &e["cached"])];
        effects.extend(save);
        effects
    }

    fn draw(&self, libraries: &[Value], local: &Value, cached: &Value) -> Value {
        let library = libraries.iter().find(|l| l["id"].as_i64() == self.library);
        let mut pages = vec![];
        if self.rails.is_none() && (self.failed || !libraries.is_empty()) {
            pages.push(json!({"name":"Home", "on":self.library.is_none()}));
            pages.extend(
                libraries
                    .iter()
                    .map(|l| json!({"name":l["name"], "on":l["id"].as_i64() == self.library})),
            );
        }
        let mut note = "This layout follows your profile across devices.";
        let mut rows = vec![];
        let message = if let Some(rails) = &self.rails {
            note = "Your server doesn’t sync this layout. Changes stay on this TV.";
            for rail in ordered(rails, local) {
                let shown = !list(&local["hidden"])
                    .iter()
                    .any(|id| id == rail.id.as_str());
                rows.push(json!({"id":rail.id, "title":rail.title, "shown":shown, "detail":items(rail.count)}));
            }
            "Home rows will appear here when they have titles."
        } else if !self.confirmed.is_null() {
            for row in &self.rows {
                let shown = row["hidden"] != true;
                let detail = if !shown {
                    "Hidden".to_owned()
                } else if self.library.is_some() {
                    "Visible".to_owned()
                } else {
                    let count = list(cached)
                        .iter()
                        .find(|r| r["id"] == row["id"])
                        .map(count)
                        .unwrap_or(0);
                    if count > 0 {
                        items(count)
                    } else {
                        "Shown when it has something in it".to_owned()
                    }
                };
                let mut shown = json!({"id":row["id"],"title":row["title"],"shown":shown,"detail":detail});
                if row["custom"] == true && self.can_reset() { shown["custom"] = true.into(); }
                rows.push(shown);
            }
            "No rows are available yet."
        } else if self.failed {
            READ
        } else {
            "Loading Home sections..."
        };
        let title = library.and_then(|l| l["name"].as_str()).unwrap_or("Home");
        let about = if library.is_some() {
            "Show, hide or move Recommended rows."
        } else {
            "Show, hide or move Home rows."
        };
        let notice = match self.request {
            Some((_, Request::Save)) => "Saving changes…",
            Some((_, Request::Recover)) => "Checking the last saved layout…",
            _ => self.notice,
        };
        json!({"op":"draw", "data":{"pages":pages, "title":title, "about":about, "rows":rows,
              "message":message, "notice":notice, "note":note}})
    }
}

fn empty_edit() -> Value {
    json!({"hidden":{}})
}

fn destination<'a>(at: usize, order: impl ExactSizeIterator<Item = &'a Value>, e: &Value) -> Option<usize> {
    if e["op"] == "arrangePlace" {
        let draft = &e["by"];
        let rows = draft["order"].as_array()?;
        if order.len() != rows.len() || !order.eq(rows.iter()) { return None }
        return rows.iter().position(|row| row == &draft["through"]).filter(|to| *to != at);
    }
    let by = isize::try_from(e["by"].as_i64()?).ok()?;
    at.checked_add_signed(by).filter(|to| *to < order.len() && *to != at)
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn items(n: usize) -> String {
    format!("{n} item{}", if n == 1 { "" } else { "s" })
}

fn count(rail: &Value) -> usize {
    rail["items"]
        .as_u64()
        .map_or_else(|| list(&rail["items"]).len(), |n| n as usize)
}

impl Rail {
    fn populated(rail: &Value) -> Option<Self> {
        let count = count(rail);
        if count == 0 {
            return None;
        }
        Some(Self {
            id: rail["id"].as_str()?.into(),
            title: rail["title"].as_str()?.into(),
            count,
        })
    }
}

// As in arrangeHomeRails(all = true), the last populated copy wins at its first slot.
fn ordered<'a>(rails: &'a [Rail], local: &Value) -> Vec<&'a Rail> {
    let mut by_id: HashMap<_, _> = rails.iter().map(|r| (r.id.as_str(), r)).collect();
    list(&local["order"])
        .iter()
        .filter_map(Value::as_str)
        .chain(rails.iter().map(|r| r.id.as_str()))
        .filter_map(|id| by_id.remove(id))
        .collect()
}

#[cfg(test)]
mod tests;
