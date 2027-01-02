//! Home section settings and raw overrides are separate reads. The caller
//! serializes reads and writes by home_rails_key, including library pages.
use super::{home::HomeCache, home_rails_key, list, strings, temporary, text};
use crate::store::Store;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

pub(crate) const FLAGS: &str = "/profile/sections/flags";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scope {
    Home,
    Library(i64),
}

impl Scope {
    pub(crate) fn path(self, settings: bool) -> String {
        let suffix = if settings { "/settings" } else { "" };
        let query = match self {
            Self::Home => "scope=home".to_owned(),
            Self::Library(id) => format!("scope=library&library_id={id}"),
        };
        format!("/profile/sections{suffix}?{query}")
    }

    pub(crate) fn local_fallback(self, load_status: u16) -> bool {
        self == Self::Home && load_status == 404
    }
}

pub(crate) fn settings(reply: &Value) -> Result<Vec<Value>, &'static str> {
    reply["items"].as_array().ok_or("Missing sections")?.iter().map(|row| {
        let id = match &row["id"] {
            Value::String(s) if !s.is_empty() => s.clone(),
            Value::Number(n) if n.as_f64() != Some(0.0) => n.to_string(),
            _ => return Err("Missing section identifier"),
        };
        let title = row["title"].as_str().filter(|s| !s.is_empty()).unwrap_or("Silo");
        let position = row["position"].as_i64().unwrap_or(0);
        let mut item = json!({"id":id, "title":title, "position":position, "hidden":row["hidden"] == true,
                  "custom":row["is_custom"] == true, "customized":row["customized"] == true});
        if matches!(text(&row["section_type"]),"collection" | "user_collection" | "library_collection") {
            for field in ["user_collection_id","library_collection_id"] {
                if let Some(id) = row["config"][field].as_str().filter(|id| !id.is_empty()) {
                    item[field] = id.into();
                }
            }
        }
        Ok(item)
    }).collect()
}

pub(crate) fn layout(flags: &Value, reply: &Value) -> Result<Value, &'static str> {
    let rows = settings(reply)?;
    Ok(json!({"scoped":flags["scoped_override_replace"] == true, "rows":rows}))
}

pub(crate) fn layout_key(who: &Value) -> String {
    // The old server.profile record cannot prove who wrote it. Leave it
    // intact for rollback, never adopt it for the first account to sign in.
    format!("luge-home-sections-v2|{}", home_rails_key(who))
}

fn parse_layout(raw: &str) -> Option<Value> {
    let value: Value = serde_json::from_str(raw).ok()?;
    for field in ["order", "hidden"] {
        if !value[field].as_array()?.iter().all(Value::is_string) { return None }
    }
    Some(value)
}

fn local_owner(who: &Value) -> bool {
    !temporary(who) && !text(&who["serverUrl"]).is_empty() && !text(&who["userId"]).is_empty()
}

pub(crate) fn read_local(store: &Store, who: &Value) -> Value {
    local_owner(who).then(|| store.get(&layout_key(who))).flatten().as_deref().and_then(parse_layout)
        .unwrap_or_else(|| json!({"order":[], "hidden":[]}))
}

pub(crate) fn write_local(store: &mut Store, who: &Value, local: &Value) {
    if local_owner(who) { store.set(layout_key(who), local.to_string()); }
}

fn id(row: &Value) -> &str { text(&row["id"]) }

// Place known rows only in known slots, preserving new rows at their positions.
fn reorder<'a>(ids: &[&'a str], desired: impl Iterator<Item = &'a str>) -> Vec<&'a str> {
    let active: HashSet<_> = ids.iter().copied().collect();
    let mut known = HashSet::new();
    let order: Vec<_> = desired.filter(|key| active.contains(key) && known.insert(*key)).collect();
    let mut sequence = order.into_iter();
    ids.iter().map(|&key| {
        if known.contains(key) { sequence.next().unwrap_or(key) } else { key }
    }).collect()
}

fn indexed<'a>(rails: impl Iterator<Item = &'a Value>) -> (Vec<&'a str>, HashMap<&'a str, &'a Value>) {
    let mut keys = vec![];
    let mut by_id = HashMap::new();
    for rail in rails {
        if by_id.insert(id(rail), rail).is_none() { keys.push(id(rail)); }
    }
    (keys, by_id)
}

pub(crate) fn arrange_home_rails(rails: &[Value], local: &Value, all: bool) -> Vec<Value> {
    let (keys, mut by_id) = indexed(rails.iter().filter(|r| !list(&r["items"]).is_empty()));
    let hidden: HashSet<_> = strings(&local["hidden"]).collect();
    strings(&local["order"]).chain(keys)
        .filter(|key| all || !hidden.contains(key))
        .filter_map(|key| by_id.remove(key).cloned()).collect()
}

pub(crate) fn project(rails: &[Value], rows: &[Value]) -> Vec<Value> {
    let (mut keys, by_id) = indexed(rails.iter());
    let hidden: HashSet<_> = rows.iter().filter(|r| r["hidden"] == true).map(id).collect();
    keys.retain(|key| !hidden.contains(key));
    reorder(&keys, rows.iter().map(id)).into_iter().map(|key| by_id[key].clone()).collect()
}

fn is_empty(edit: &Value) -> bool {
    list(&edit["order"]).is_empty() && edit["hidden"].as_object().is_none_or(|m| m.is_empty())
}

fn with_edit(rows: &[Value], edit: &Value) -> Vec<Value> {
    let ranks: HashMap<_, _> = strings(&edit["order"]).enumerate().map(|(i, key)| (key, i)).collect();
    let mut next = rows.to_vec();
    for row in &mut next {
        if let Some(&rank) = ranks.get(id(row)) { row["position"] = json!(rank); }
        if let Some(hide) = edit["hidden"][id(row)].as_bool() { row["hidden"] = json!(hide); }
    }
    if !ranks.is_empty() { next.sort_by_key(|r| r["position"].as_i64().unwrap_or(0)); }
    next
}

fn order_matches(rows: &[Value], order: &[Value]) -> bool {
    let keys: HashSet<_> = order.iter().filter_map(Value::as_str).collect();
    rows.iter().map(id).filter(|key| keys.contains(key)).take(order.len())
        .eq(order.iter().filter_map(Value::as_str))
}

fn deletions(edit: &Value) -> impl Iterator<Item = &str> {
    edit["delete"].as_str().into_iter().chain(strings(&edit["delete"]))
}

pub(crate) fn landed(rows: &[Value], edit: &Value) -> bool {
    let hidden: HashMap<_, _> = rows.iter().map(|row| (id(row), row["hidden"] == true)).collect();
    edit["hidden"].as_object().is_some_and(|changes| changes.iter().all(|(key, value)| {
        hidden.get(key.as_str()).is_some_and(|&hide| value == hide)
    })) && order_matches(rows, list(&edit["order"]))
        && deletions(edit).all(|deleted| !rows.iter().any(|row| id(row) == deleted))
        && (edit["add_collection"].is_null() || collection_row(rows,&edit["add_collection"]).is_some())
}

fn collection_field(source: &Value) -> Option<&'static str> {
    match source.as_str()? {
        "user" => Some("user_collection_id"),
        "library" => Some("library_collection_id"),
        _ => None,
    }
}

fn collection_rows<'a>(rows: &'a [Value], pick: &Value) -> impl Iterator<Item = &'a Value> {
    let identity = collection_field(&pick["source"]).zip(pick["id"].as_str().filter(|id| !id.is_empty()))
        .map(|(field,id)| (field,id.to_owned()));
    rows.iter().filter(move |row| identity.as_ref().is_some_and(|(field,id)| row[*field] == id.as_str()))
}

fn collection_row<'a>(rows: &'a [Value], pick: &Value) -> Option<&'a Value> {
    collection_rows(rows,pick).next()
}

pub(crate) fn collection_is_pinned(rows: &Value, pick: &Value) -> bool {
    collection_rows(list(rows),pick).any(|row| row["hidden"] != true)
}

pub(crate) struct Migration {
    owner: String,
    raw: String,
    edit: Value,
}

// A partial import would make the missing rows look configured on their return.
pub(crate) fn begin_import(
    store: &mut Store, who: &Value, scope: Scope, layout: &Value,
) -> Option<Migration> {
    if scope != Scope::Home || !local_owner(who) || text(&who["profileId"]).is_empty() { return None }
    let key = layout_key(who);
    let raw = store.get(&key)?;
    let local = parse_layout(&raw)?;
    let ids: Vec<_> = list(&layout["rows"]).iter().map(id).collect();
    if strings(&local["order"]).chain(strings(&local["hidden"])).any(|key| !ids.contains(&key)) {
        return None;
    }
    let mut edit = json!({"hidden":{}});
    let order = reorder(&ids, strings(&local["order"]));
    if order != ids { edit["order"] = json!(order); }
    for key in strings(&local["hidden"]) { edit["hidden"][key] = json!(true); }
    if is_empty(&edit) {
        store.remove(&key);
        return None;
    }
    Some(Migration { owner: home_rails_key(who), raw, edit })
}

// Preserve newer choices per row, and never replace an existing ranking.
fn unconfigured(mut edit: Value, rows: &[Value], saved: &[Value]) -> Value {
    let mut configured: HashSet<_> = saved.iter().map(|r| {
        if r["section_id"].is_null() { id(r) } else { text(&r["section_id"]) }
    }).collect();
    for row in rows {
        if row["custom"] == true || row["customized"] == true || row["hidden"] == true {
            configured.insert(id(row));
        }
    }
    if let Some(hidden) = edit["hidden"].as_object_mut() {
        hidden.retain(|key, _| !configured.contains(key.as_str()));
    }
    if saved.iter().any(|r| !r["position"].is_null()) || rows.iter().any(|r| r["custom"] == true) {
        edit.as_object_mut().unwrap().remove("order");
    }
    edit
}

pub(crate) enum Change {
    Save(Value),
    Import(Migration),
}

pub(crate) struct Plan {
    pub(crate) body: Option<Value>,
    pub(crate) refresh_custom: bool,
    owner: String,
    scope: Scope,
    legacy: Option<String>,
    outcome: &'static str,
    edit: Value,
    rows: Vec<Value>,
}

pub(crate) fn plan(
    who: &Value, scope: Scope, layout: &Value, change: Change,
    settings_reply: &Value, raw: &Value, allocate: impl FnMut() -> String,
) -> Result<Plan, &'static str> {
    let owner = home_rails_key(who);
    let rows = settings(settings_reply)?;
    let mut saved = raw["items"].as_array().ok_or("Missing overrides")?.clone();
    for record in &mut saved {
        let fields = record.as_object_mut().ok_or("Invalid override")?;
        fields.remove("created_at");
        fields.remove("updated_at");
    }
    let (mut edit, legacy) = match change {
        Change::Save(edit) => (edit, None),
        Change::Import(m) => {
            if scope != Scope::Home || m.owner != owner || temporary(who) {
                return Err("Layout owner changed");
            }
            (unconfigured(m.edit, &rows, &saved), Some(m.raw))
        }
    };
    if edit["pin_collection"].is_object() {
        let collection = edit["pin_collection"].clone();
        if edit["pin_visible"] == true {
            let mut matching = collection_rows(&rows,&collection);
            if let Some(row) = matching.next() {
                if row["hidden"] == true && !matching.any(|row| row["hidden"] != true) {
                    edit["hidden"][id(row)] = false.into();
                }
            } else { edit["add_collection"] = collection; }
        } else {
            let mut custom = Vec::new();
            for row in collection_rows(&rows,&collection).filter(|row| row["hidden"] != true) {
                if row["custom"] == true { custom.push(id(row)); }
                else { edit["hidden"][id(row)] = true.into(); }
            }
            edit["delete"] = json!(custom);
        }
    }
    let mut plan = Plan {
        owner, scope, edit, rows, legacy, outcome: "changed-elsewhere",
        refresh_custom: false, body: None,
    };
    if plan.legacy.is_some() && is_empty(&plan.edit) {
        plan.outcome = "already-configured";
    } else if (plan.edit["pin_collection"].is_object() && plan.edit["add_collection"].is_null()
        || plan.edit["add_collection"].is_object() && collection_row(&plan.rows,&plan.edit["add_collection"]).is_some())
        && deletions(&plan.edit).next().is_none() && plan.edit["hidden"].as_object().is_some_and(|m| m.is_empty()) {
        plan.outcome = "saved";
    } else if let Some((next, body)) = prepare(&plan.rows, &saved, layout, &plan.edit, allocate) {
        plan.refresh_custom = next.iter().any(|row| row["custom"] == true);
        plan.body = Some(body);
        plan.rows = next;
        plan.outcome = "saved";
    }
    Ok(plan)
}

fn prepare(
    rows: &[Value], saved: &[Value], layout: &Value, edit: &Value, mut allocate: impl FnMut() -> String,
) -> Option<(Vec<Value>, Value)> {
    let original = layout["rows"].as_array()?;
    let ids: HashSet<_> = rows.iter().map(id).collect();
    let order = edit["order"].as_array();
    let mut targets: Vec<_> = strings(&edit["order"]).collect();
    if ids.len() != rows.len() { return None }
    if let Some(order) = order {
        if order.len() != rows.len() || targets.iter().copied().collect::<HashSet<_>>() != ids {
            return None;
        }
        if !order_matches(rows, order) && !original.iter().map(id).eq(rows.iter().map(id)) {
            return None;
        }
    }
    for (key, value) in edit["hidden"].as_object()? {
        if !value.is_boolean() || !ids.contains(key.as_str()) { return None }
        if !targets.contains(&key.as_str()) { targets.push(key.as_str()); }
    }
    let mut prior = HashMap::new();
    for (index, record) in saved.iter().enumerate() {
        let section = text(&record["section_id"]);
        let custom = section.is_empty();
        let key = if custom { id(record) } else { section };
        if !key.is_empty() { prior.insert((custom, key), index); }
    }
    let before: HashMap<_, _> = original.iter().map(|row| (id(row), &row["custom"])).collect();
    let lookup = |row: &Value| prior.get(&(row["custom"] == true, id(row))).copied();
    // Reject split reads, including a change from admin to custom with the same ID.
    for row in rows {
        let old = lookup(row).map(|i| &saved[i]);
        if old.is_some_and(|r| r["removed"] == true)
            || (row["custom"] == true && old.is_none())
            || old.is_some_and(|r| r["hidden"] == true) != (row["hidden"] == true)
            || old.is_some_and(|r| !r["position"].is_null() && r["position"] != row["position"])
            || (targets.contains(&id(row)) && before.get(id(row)).copied() != Some(&row["custom"]))
        {
            return None;
        }
    }
    let mut next = with_edit(rows, edit);
    let mut replaced = HashSet::new();
    for deleted in deletions(edit) {
        let row = rows.iter().find(|row| id(row) == deleted && row["custom"] == true)?;
        if before.get(deleted).copied() != Some(&Value::Bool(true)) { return None }
        let index = lookup(row)?;
        if saved[index]["is_user_added"] != true { return None }
        next.retain(|row| id(row) != deleted);
        targets.push(deleted);
        replaced.insert(index);
    }
    let mut changed = Vec::new();
    for row in &next {
        if !targets.contains(&id(row)) { continue }
        let mut record = if let Some(index) = lookup(row) {
            replaced.insert(index);
            saved[index].clone()
        } else if order.is_none() && row["hidden"] != true {
            continue;
        } else {
            json!({"section_id":id(row)})
        };
        if id(&record).is_empty() { record["id"] = json!(allocate()); }
        record["hidden"] = row["hidden"].clone();
        if order.is_some() { record["position"] = row["position"].clone(); }
        changed.push(record);
    }
    let custom = &edit["add_collection"];
    let mut created = None;
    if custom.is_object() && collection_row(rows,custom).is_none() {
        let field = collection_field(&custom["source"])?;
        let collection = custom["id"].as_str().filter(|s| !s.is_empty())?;
        let title = custom["title"].as_str().map(str::trim).filter(|s| !s.is_empty())?;
        let id = allocate();
        if id.is_empty() || ids.contains(id.as_str()) { return None }
        let position = rows.iter().filter_map(|row| row["position"].as_i64()).max().unwrap_or(-1).checked_add(1)?;
        changed.push(json!({"id":id,"section_id":"","position":position,"hidden":false,
            "is_user_added":true,"user_section_type":"collection","user_title":title,
            "user_config":{(field):collection},"item_limit":20}));
        next.push(json!({"id":id,"title":title,"position":position,"hidden":false,
            "custom":true,"customized":true,(field):collection}));
        created = Some(id);
    }
    targets.extend(created.as_deref());
    let body = if layout["scoped"] == true {
        json!({"listed_ids":targets, "overrides":changed})
    } else {
        let mut keep: Vec<_> = saved.iter().enumerate().filter(|(i, _)| !replaced.contains(i))
            .map(|(_, r)| r.clone()).collect();
        keep.extend(changed);
        json!({"overrides":keep})
    };
    Some((next, body))
}

// An import can still be waiting for absent rows. Retire only choices
// superseded by this confirmed write. Failed and conflicting saves leave
// the record alone.
fn retire_local(store: &mut Store, who: &Value, edit: &Value) {
    if !local_owner(who) { return }
    let key = layout_key(who);
    let Some(mut local) = store.get(&key).as_deref().and_then(parse_layout) else { return };
    let order: HashSet<_> = strings(&edit["order"]).collect();
    let deleted: HashSet<_> = deletions(edit).collect();
    local["order"].as_array_mut().unwrap().retain(|v| !order.contains(text(v)) && !deleted.contains(text(v)));
    local["hidden"].as_array_mut().unwrap().retain(|v| edit["hidden"].get(text(v)).is_none() && !deleted.contains(text(v)));
    if list(&local["order"]).is_empty() && list(&local["hidden"]).is_empty() {
        store.remove(&key);
    } else {
        write_local(store, who, &local);
    }
}

pub(crate) enum Confirmation<'a> {
    NoWrite,
    Saved(Option<&'a Value>),
    LostReply(&'a Value),
}

impl Plan {
    /// Discard the plan on failure. For a lost PUT response, check settings
    /// once. Only a confirmed import may consume the exact legacy record.
    pub(crate) fn finish(
        self, who: &Value, store: &mut Store, cache: &mut HomeCache, result: Confirmation<'_>,
    ) -> Option<Value> {
        if self.owner != home_rails_key(who) || (self.legacy.is_some() && temporary(who)) {
            return None;
        }
        let rows = match (self.body.is_some(), result) {
            (false, Confirmation::NoWrite) => self.rows,
            (true, Confirmation::Saved(reply)) => reply.filter(|_| self.refresh_custom)
                .and_then(|v| settings(v).ok()).unwrap_or(self.rows),
            (true, Confirmation::LostReply(check)) => {
                let current = settings(check).ok()?;
                if !landed(&current, &self.edit) { return None }
                current
            }
            _ => return None,
        };
        if self.scope == Scope::Home && (self.legacy.is_none() || self.outcome != "changed-elsewhere") {
            cache.update_synced(who, &rows);
            if let Some(raw) = self.legacy {
                let key = layout_key(who);
                if store.get(&key).as_ref() == Some(&raw) { store.remove(&key); }
            } else if self.outcome == "saved" {
                retire_local(store, who, &self.edit);
            }
        }
        Some(json!({"rows":rows, "outcome":self.outcome}))
    }
}
