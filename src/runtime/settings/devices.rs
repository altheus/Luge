//! Only the acting profile's registry and the signed-in account's own sessions.
//! Keep targets and cursors in the editor, never in the display document.
use super::*;
use crate::runtime::library::segment;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind { Registry, Sessions }

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Target {
    kind: Kind,
    id: String,
    label: String,
    cursor: String,
    custom: bool,
    rename: bool,
    keyed: bool,
}

#[derive(Clone)]
pub(super) enum Change { Name(Option<String>), Clear, Forget, End }

#[derive(Clone)]
pub(super) enum Command {
    List(Kind, String),
    Options(Rc<Target>),
    Name(Rc<Target>, String),
    Confirm(Rc<Target>, Change),
    Apply(Rc<Target>, Change),
    Current,
}

use Command::*;
use Kind::*;

pub(super) fn allowed(who: &Session, state: &State) -> bool {
    state.adult && !who.temporary() && who.fields()["profileIsChild"] == false
        && !text(&who.fields()["profileId"]).is_empty()
}

pub(super) fn group() -> Group {
    Group::new("Devices", vec![
        Row::value("settings-devices", "Settings Devices", "This profile",
            Action::Devices(List(Registry, String::new()))),
        Row::value("signed-in-devices", "Signed-in Devices", "This account",
            Action::Devices(List(Sessions, String::new()))),
    ])
}

fn choice(label: &str, detail: &str, command: Command) -> (Choice, bool, Action) {
    (Choice::new(label, Value::Null).detail(detail), false, Action::Devices(command))
}

fn identifier(value: &Value) -> Option<&str> {
    let id = value.as_str()?;
    (!id.is_empty() && id.len() <= 128 && !matches!(id, "." | "..")
        && !id.chars().any(|c| c.is_control() || matches!(c, '/' | '\\' | '%'))).then_some(id)
}

fn display_name(row: &Value, registry: bool) -> String {
    let reported = text(&row["device_name"]);
    let custom = text(&row["custom_name"]);
    let name = if registry && !custom.trim().is_empty() { custom } else { reported };
    let name = name.trim();
    if name.is_empty() || name.chars().any(|c| c.is_control() || matches!(c,
        '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')) ||
        ["id", "device_id", "device_key_id", "ip_address", "profile_id"].iter().any(|key|
            row[*key].as_str().is_some_and(|id| name == id || (id.len() >= 6 && name.contains(id)))) {
        return "Unnamed device".into()
    }
    name.chars().take(120).collect()
}

struct Listing {
    rows: Vec<(Choice, bool, Action)>,
    targets: Vec<Rc<Target>>,
}

impl Editor {
    fn managing(&self, revision: u64) -> bool {
        self.visible() && self.sheet_revision.get() == revision && allowed(&self.who, &self.state.borrow())
    }

    pub(super) fn devices(&self, command: Command) {
        if !self.visible() || !allowed(&self.who, &self.state.borrow()) { return self.draw() }
        match command {
            List(kind, cursor) => self.device_task(kind, cursor, None),
            Current => {
                if let Some(account) = self.current_account() { self.sign_out(account); }
            }
            Options(t) => {
                let mut rows = vec![];
                if t.rename {
                    rows.push(choice("Rename", "For this profile", Name(t.clone(), String::new())));
                    if t.custom {
                        rows.push(choice("Remove custom name", "Use the reported name",
                            Confirm(t.clone(), Change::Name(None))));
                    }
                }
                rows.push(choice("Clear settings", "Keep this device listed", Confirm(t.clone(), Change::Clear)));
                rows.push(choice("Forget device", "Keep it signed in", Confirm(t.clone(), Change::Forget)));
                self.pick(&t.label, rows);
            }
            Name(t, name) => self.device_name(t, name),
            Confirm(t, change) => {
                let (title, words, yes) = match &change {
                    Change::Name(Some(name)) => ("Rename device?", format!("Show {} as {name} for this profile?", t.label), "Rename"),
                    Change::Name(None) => ("Remove custom name?", format!("Use the name reported by {}?", t.label), "Remove"),
                    Change::Clear => ("Clear device settings?", format!("Reset this profile’s settings on {}. It stays listed and signed in.", t.label), "Clear"),
                    Change::Forget => ("Forget device?", format!("Remove {} from this profile, including its settings and direct access. It stays signed in.", t.label), "Forget"),
                    Change::End => ("Sign out device?", format!("End the sign-in on {}.{}", t.label,
                        if t.keyed { " Its app key can sign it in again." } else { " Its device settings will remain." }), "Sign out"),
                };
                self.ask(title, &words, yes, Action::Devices(Apply(t, change)));
            }
            Apply(t, change) => self.device_task(t.kind, t.cursor.clone(), Some((t, change))),
        }
    }

    fn device_name(&self, target: Rc<Target>, name: String) {
        let mut rows = vec![];
        if name.is_empty() {
            for preset in ["Living Room", "Bedroom", "Kitchen", "Office", "Tablet", "Phone"] {
                rows.push(choice(preset, "", Confirm(target.clone(), Change::Name(Some(preset.into())))));
            }
        } else {
            rows.push(choice("Use this name", "", Confirm(target.clone(), Change::Name(Some(name.trim().into())))));
            let mut shorter = name.clone();
            shorter.pop();
            rows.push(choice("Delete last character", "", Name(target.clone(), shorter)));
        }
        if name.len() < 120 {
            for c in "abcdefghijklmnopqrstuvwxyz0123456789 -".chars() {
                if c == ' ' && (name.is_empty() || name.ends_with(' ')) { continue }
                let c = if name.is_empty() || name.ends_with(' ') { c.to_ascii_uppercase() } else { c };
                let label = if c == ' ' { "Space".into() } else { c.to_string() };
                rows.push(choice(&label, "", Name(target.clone(), format!("{name}{c}"))));
            }
        }
        self.pick(if name.is_empty() { "Choose or spell a name" } else { &name }, rows);
    }

    fn device_task(&self, kind: Kind, cursor: String, edit: Option<(Rc<Target>, Change)>) {
        let title = if kind == Registry { "Settings Devices" } else { "Signed-in Devices" };
        self.pick(if edit.is_some() { "Checking device…" } else { "Loading devices…" },
            vec![(Choice::new("Close", Value::Null), false, Action::Close)]);
        let rev = self.sheet_revision.get();
        self.spawn(move |e| async move {
            if !e.managing(rev) { return }
            let listing = if let Some((target, change)) = edit {
                let result = e.change_device(rev, &target, change).await;
                if !e.managing(rev) { return }
                if result.is_err() {
                    e.pick("Change not confirmed", vec![choice("Reload devices", "Check the device before trying again",
                        List(kind, String::new()))]);
                    return
                }
                e.ui.notice("Device updated.");
                e.read_devices(rev, kind, "").await
            } else { e.read_devices(rev, kind, &cursor).await };
            if !e.managing(rev) { return }
            match listing {
                Ok(list) => e.pick(title, list.rows),
                Err(_) => e.pick("Devices unavailable", vec![choice("Try again", "", List(kind, String::new()))]),
            }
        });
    }

    async fn read_devices(&self, rev: u64, kind: Kind, cursor: &str) -> Result<Listing> {
        let retired = || !self.managing(rev);
        let registry = kind == Registry;
        let (cap, base) = if registry {
            ("/settings/contract/capabilities", "/devices?scope=profile&limit=30")
        } else { ("/auth/sessions/capabilities", "/auth/sessions?limit=30") };
        let info = self.request_until(Request::get(cap).television(), &retired).await?;
        if info["state"] != "available" || info.get("allowed").is_some_and(|v| v != true) || (!registry && info["available"] != true) {
            return Err(Error::invalid())
        }
        let mut path = base.to_owned();
        if !cursor.is_empty() { path.push_str(&format!("&cursor={}", segment(cursor))); }
        let data = self.request_until(Request::get(path).television(), &retired).await?;
        let local = self.ui.client().device_id()?;
        let mut rows = vec![];
        let mut targets = vec![];
        let current = &data["current_session"];
        let current_id = if registry { "" } else {
            if current["current"] != true { return Err(Error::invalid()) }
            rows.push(choice("This TV", "Sign out of this account", Current));
            identifier(&current["id"]).ok_or_else(Error::invalid)?
        };
        let mut seen = HashSet::new();
        let restricted = !registry && info["revoke_other_sessions"] != true;
        if !restricted {
            for item in data["items"].as_array().ok_or_else(Error::invalid)? {
                if registry && item["profile_id"] != self.who.fields()["profileId"] { continue }
                let Some(id) = identifier(&item[if registry { "device_id" } else { "id" }]) else { continue };
                if !seen.insert(id) { return Err(Error::invalid()) }
                let here = item["device_id"] == local;
                let name = display_name(item, registry);
                if registry {
                    if here || item["is_current_device"] == true {
                        rows.push((Choice::new("This TV", Value::Null).detail("Manage in Settings"), false, Action::Close));
                        continue
                    }
                    if item["is_current_device"] != false { continue }
                } else {
                    if id == current_id { continue }
                    if item["current"] != false || here || text(&item["device_name"]).is_empty() { continue }
                }
                // The picker truncates long names. Keep the time on its own
                // line and retain it in the full confirmation and recheck.
                let (label, detail) = if registry {
                    (name.clone(), format!("{} settings", item["changed_count"].as_u64().unwrap_or_default()))
                } else if let Ok(date) = time::OffsetDateTime::parse(text(&item["created_at"]),
                    &time::format_description::well_known::Rfc3339) {
                    let utc = date.to_offset(time::UtcOffset::UTC);
                    let when = format!("{} {:02}:{:02}:{:02} UTC", utc.date(), utc.hour(), utc.minute(), utc.second());
                    (format!("{name} · {when}"), format!("Signed in {when} · Sign out"))
                } else { (name.clone(), "Sign out".into()) };
                let t = Rc::new(Target { kind, id:id.into(), label, cursor:cursor.into(),
                    custom:registry && !text(&item["custom_name"]).is_empty(),
                    rename:registry && info["supports_device_rename"] == true,
                    keyed:!registry && !item["device_key_id"].is_null() });
                let action = if registry { Options(t.clone()) } else { Confirm(t.clone(), Change::End) };
                rows.push(choice(&name, &detail, action));
                targets.push(t);
            }
            if data["page"]["has_more"] == true {
                let next = text(&data["page"]["next_cursor"]);
                if next.is_empty() || next == cursor || next.len() > 4096 { return Err(Error::invalid()) }
                rows.push(choice("Next page", "", List(kind, next.into())));
            }
        }
        if !cursor.is_empty() { rows.push(choice("First page", "", List(kind, String::new()))); }
        if rows.is_empty() { rows.push((Choice::new("No devices", Value::Null), false, Action::Close)); }
        Ok(Listing { rows, targets })
    }

    async fn change_device(&self, rev: u64, target: &Target, change: Change) -> Result<()> {
        let current = || self.managing(rev);
        if !current() { return Err(Error::Changed) }
        let profiles = self.ui.client().guarded(&self.who, "profiles", json!({}), &|| self.live()).await?;
        let rows = profiles.as_array().ok_or_else(Error::invalid)?;
        self.observe_viewer(rows).ok_or(Error::Changed)?;
        let profile = text(&self.who.fields()["profileId"]);
        if !current() { return Err(Error::Changed) }
        if crate::runtime::account::profile::reported_child(rows, profile) != Some(false) {
            let mut state = self.state.borrow_mut();
            state.adult = false;
            state.over = None;
            drop(state);
            self.draw();
            return Err(Error::Changed)
        }
        // Confirm the same row is still offered under fresh capabilities. A
        // reordered page, newly local target or changed name must not retarget.
        let fresh = self.read_devices(rev, target.kind, &target.cursor).await?;
        if !fresh.targets.iter().any(|t| **t == *target) { return Err(Error::Changed) }
        let id = segment(&target.id);
        let request = match (target.kind, change) {
            (Registry, Change::Name(name)) if target.rename =>
                Request::write("PATCH", format!("/devices/{id}"), Some(&json!({"custom_name":name}))),
            (Registry, Change::Clear) => Request::write("DELETE", format!("/devices/{id}/settings"), None),
            (Registry, Change::Forget) => Request::write("DELETE", format!("/devices/{id}"), None),
            (Sessions, Change::End) => Request::write("DELETE", format!("/auth/sessions/{id}"), None),
            _ => return Err(Error::Changed),
        }.television().without_replay();
        let reply = self.ui.client().response(&self.who, &request, &|| !current()).await?;
        if request.method == "PATCH" {
            let item = request.json(&reply)?;
            if reply.status != 200 || item["device_id"] != target.id || item["profile_id"] != profile {
                return Err(Error::invalid())
            }
        } else if reply.status != 204 { return Err(Error::invalid()) }
        Ok(())
    }
}
