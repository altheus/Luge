use super::{address, avatars, child, registry::forget_profile, temporary, text, Error, Registry, Result};
use crate::store::Store;
use serde_json::{json, Value};

const POLICY: &str = "silo-webos-profile-launch";
const SINCE: &str = "silo-webos-profile-away-since";
const OFFER: &str = "silo-webos-profile-launch-offer";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Launch {
    Automatic,
    EveryTime,
    AfterHour,
    AfterTwelveHours,
}

impl Launch {
    pub(crate) fn read(store: &Store) -> Self {
        match store.get(POLICY).as_deref() {
            Some("askEveryLaunch") => Self::EveryTime,
            Some("afterOneHour") => Self::AfterHour,
            Some("afterTwelveHours") => Self::AfterTwelveHours,
            _ => Self::Automatic,
        }
    }

    pub(crate) fn write(self, store: &mut Store) {
        let value = match self {
            Self::Automatic => "automatic",
            Self::EveryTime => "askEveryLaunch",
            Self::AfterHour => "afterOneHour",
            Self::AfterTwelveHours => "afterTwelveHours",
        };
        store.set(POLICY.into(), value.into());
        store.remove(OFFER);
        if self == Self::Automatic {
            clear_backgrounded(store);
        }
    }
}

pub(crate) fn arm_launch_offer(store: &mut Store) {
    if store.get(POLICY).is_none() && !child::pin_set(store) && child::held_by(store).is_none() {
        store.set(OFFER.into(),"pending".into());
        store.save();
    }
}

pub(crate) fn launch_offer_pending(store: &Store) -> bool {
    store.get(OFFER).as_deref() == Some("pending") && store.get(POLICY).is_none()
        && !child::pin_set(store) && child::held_by(store).is_none()
}

pub(crate) fn answer_launch_offer(store: &mut Store, remember: bool) -> Result<()> {
    if !launch_offer_pending(store) { return Err(Error::Changed) }
    let policy = if remember { Launch::Automatic } else { Launch::EveryTime };
    policy.write(store);
    clear_backgrounded(store);
    store.save();
    Ok(())
}

pub(crate) fn clear_backgrounded(store: &mut Store) {
    store.remove(SINCE);
}

pub(crate) fn requires_selection(store: &Store, now: u64, cold: bool) -> bool {
    let policy = Launch::read(store);
    if cold && policy == Launch::EveryTime {
        return true;
    }
    let Some(start) = store.get(SINCE).and_then(|s| s.trim().parse::<f64>().ok())
        .filter(|n| n.is_finite() && *n > 0.0) else { return false };
    elapsed_requires_selection(policy, now as f64 - start)
}

fn elapsed_requires_selection(policy: Launch, elapsed: f64) -> bool {
    match policy {
        Launch::Automatic => false,
        Launch::EveryTime => true,
        Launch::AfterHour => elapsed >= 3_600_000.0,
        Launch::AfterTwelveHours => elapsed >= 43_200_000.0,
    }
}

// Setup can consume several absences before the policy is known. Any
// completed absence can require a choice. A player return is still pending
// until pages regain control, just as in Visibility::update.
#[cfg(any(test, feature = "tv"))]
#[derive(Default)]
pub(crate) struct SetupVisibility {
    pub seen: bool,
    pub away: Option<u64>,
    pub longest: u64,
}

#[cfg(any(test, feature = "tv"))]
impl SetupVisibility {
    pub(crate) fn note(&mut self, state: crate::core::Availability, at: u64) {
        use crate::core::Availability::*;
        match state {
            Hidden if self.seen => { self.away.get_or_insert(at); }
            Hidden => {}
            Player => self.seen = true,
            Pages { .. } => {
                self.seen = true;
                if let Some(start) = self.away.take() {
                    self.longest = self.longest.max(at.saturating_sub(start));
                }
            }
        }
    }
}

#[derive(Default)]
pub(crate) struct Visibility {
    seen: bool,
    away: bool,
}

impl Visibility {
    #[cfg(any(test, feature = "tv"))]
    pub(crate) fn restore(&mut self, store: &mut Store, history: SetupVisibility) {
        self.seen = history.seen;
        if let Some(start) = history.away { self.update(store, false, false, start); }
    }

    // True requests a warm chooser. The caller checks that a profile is
    // open and no question or start screen is in front before navigating.
    pub(crate) fn update(&mut self, store: &mut Store, visible: bool, free: bool, now: u64) -> bool {
        if !visible {
            if self.seen && !self.away {
                if Launch::read(store) != Launch::Automatic {
                    store.set(SINCE.into(), now.to_string());
                }
                self.away = true;
            }
            return false;
        }
        self.seen = true;
        if !self.away || !free {
            return false;
        }
        self.away = false;
        if requires_selection(store, now, false) {
            return true;
        }
        clear_backgrounded(store);
        false
    }
}

// A child row is a restriction even in a contradictory response.
// Adult authority requires exactly one explicit, matching answer.
pub(crate) fn reported_child(profiles: &[Value], id: &str) -> Option<bool> {
    if id.trim().is_empty() || id.chars().any(char::is_control) { return None }
    let mut matches = profiles.iter().filter(|row| row["id"] == id);
    let first = matches.next()?;
    if first["isChild"] == true { return Some(true) }
    let Some(second) = matches.next() else { return first["isChild"].as_bool() };
    (second["isChild"] == true || matches.any(|row| row["isChild"] == true)).then_some(true)
}

pub(crate) fn household_primary(profiles: &[Value]) -> Option<&Value> {
    // Older single-profile replies can omit isPrimary. Never reinterpret
    // an explicit denial, missing PIN flag or a child as a household manager.
    let mut candidates = profiles.iter().filter(|p| p["isPrimary"] == true);
    let primary = match candidates.next() {
        Some(p) if candidates.next().is_none() => p,
        None if profiles.len() == 1 && profiles[0].get("isPrimary").is_none() => &profiles[0],
        _ => return None,
    };
    let id = text(primary, "id")?;
    (!id.trim().is_empty() && !id.chars().any(char::is_control)
        && primary["isChild"] == false && primary["hasPin"].is_boolean()
        && !profiles.iter().any(|p| p["id"] == id && p["isChild"] == true)).then_some(primary)
}

// A damaged selected id is evidence of a profile, never evidence of adult
// permission. Keep the original value on disk and require a fresh selection.
pub(super) fn malformed_selection(session: &Value) -> bool {
    match session.get("profileId") {
        None | Some(Value::Null) => false,
        Some(Value::String(id)) => id.trim().is_empty() || id.chars().any(char::is_control),
        Some(_) => true,
    }
}

pub(crate) fn childs_app(session: &Value) -> bool {
    malformed_selection(session) || session["profileIsChild"] == true
        || (text(session, "profileId").is_some() && session["profileIsChild"] != false)
}

pub(crate) fn hidden_from_child(section: &str) -> bool {
    matches!(section, "requests" | "calendar")
}

pub(crate) fn child_trailers(items: &[Value]) -> Vec<Value> {
    items.iter().filter(|item| item["kind"] == "local" && text(item, "contentId").is_some())
        .cloned().collect()
}

pub(crate) fn child_facts(item: &Value, total: Option<u64>) -> Value {
    let fact = if item["Type"] == "Series" {
        total.or_else(|| item["SeasonCount"].as_u64()).filter(|n| *n > 0)
            .map(|n| format!("{n} Season{}", if n == 1 { "" } else { "s" }))
    } else {
        item["RuntimeMinutes"].as_f64().filter(|m| *m > 0.0).map(|minutes| {
            if minutes < 60.0 {
                format!("{minutes} min")
            } else {
                format!("{}h {}m", (minutes / 60.0).floor(), minutes % 60.0)
            }
        })
    };
    json!({"facts":fact.into_iter().collect::<Vec<_>>(), "ratings":[], "sources":[]})
}

// Old servers can return a string-encoded presentation.
pub(crate) const CARD_PRESENTATION: &str = "ui.card_presentation";

pub(crate) fn poster_size(value: &Value, source: Option<&str>, child: bool) -> &'static str {
    if child && !source.is_some_and(|s| s.starts_with("profile") || s.starts_with("device")) {
        return "large";
    }
    let parsed = value.as_str().and_then(|s| serde_json::from_str::<Value>(s).ok());
    match parsed.as_ref().unwrap_or(value)["poster_size"].as_str() {
        Some("large") => "large",
        Some("compact") => "compact",
        _ => "standard",
    }
}

impl Registry {
    // The event loop must also check its page ticket, including same-viewer
    // re-entry. Never apply metadata or a profile proof to a stale snapshot.
    fn current_viewer(&mut self, store: &Store, expected: &Value) -> Result<Value> {
        let active = self.active(store)?.ok_or(Error::Changed)?;
        let current = active.get("session").ok_or(Error::Changed)?;
        if temporary(expected) || expected != current {
            return Err(Error::Changed);
        }
        Ok(current.clone())
    }

    // Only the Silo verify-profile-PIN result for this tile supplies proof.
    pub(crate) fn select_profile(&mut self, store: &mut Store, expected: &Value, profile: &Value,
                                 proof: Option<&str>, now: u64) -> Result<()> {
        let mut next = self.current_viewer(store, expected)?;
        forget_profile(&mut next);
        next["profileId"] = json!(text(profile, "id").ok_or(Error::InvalidIdentity)?);
        if malformed_selection(&next) {
            return Err(Error::InvalidIdentity);
        }
        next["username"] = json!(text(profile, "name").ok_or(Error::InvalidIdentity)?);
        next["profileIsChild"] = json!(profile["isChild"].as_bool().ok_or(Error::InvalidIdentity)?);
        next["profileMetadataLoaded"] = json!(true);
        if profile["hasPin"].as_bool().ok_or(Error::InvalidIdentity)? {
            next["profileToken"] = json!(proof.filter(|s| !s.is_empty()).ok_or(Error::Locked)?);
        }
        if let Some(avatar) = avatars::saved(profile["avatarEmoji"].as_str(), profile["avatarUrl"].as_str()) {
            next["profileAvatar"] = json!(avatar);
        }
        self.replace_profile(store, expected, &next, now)?;
        clear_backgrounded(store);
        Ok(())
    }

    pub(crate) fn clear_profile(&mut self, store: &mut Store, expected: &Value, now: u64) -> Result<()> {
        let mut next = self.current_viewer(store, expected)?;
        forget_profile(&mut next);
        self.replace_profile(store, expected, &next, now)
    }

    // Legacy selections are restricted until an explicit, current reply.
    pub(crate) fn learn_profile_kind(&mut self, store: &mut Store, expected: &Value,
                                     profiles: &[Value], now: u64) -> Result<bool> {
        let mut next = self.current_viewer(store, expected)?;
        let Some(id) = text(&next, "profileId") else { return Ok(false) };
        let Some(child) = reported_child(profiles, id) else { return Ok(false) };
        // A later list cannot promote a known child. An explicit selection
        // is separate, and can require the household PIN.
        if next["profileIsChild"] == true || (!child && next["profileIsChild"] == false) {
            return Ok(false);
        }
        next["profileIsChild"] = json!(child);
        next["profileMetadataLoaded"] = json!(true);
        let result = self.replace_profile(store, expected, &next, now);
        if child && result == Err(Error::Save) {
            self.defer_child(store, &next)?;
        }
        result?;
        Ok(true)
    }

    // Persist the downgrade before emitting the profile PATCH. A missing
    // reply must not silently return to adult permissions.
    pub(crate) fn restrict_before_edit(&mut self, store: &mut Store, expected: &Value,
                                       id: &str, now: u64) -> Result<()> {
        let mut next = self.current_viewer(store, expected)?;
        if text(&next, "profileId") == Some(id) && next["profileIsChild"] != true {
            next["profileIsChild"] = json!(true);
            self.replace_profile(store, expected, &next, now)?;
        }
        Ok(())
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Destination {
    Server,
    Accounts,
    SignIn,
    Profiles,
    Home,
}

impl Registry {
    #[cfg(test)]
    pub(crate) fn at_launch(&mut self, store: &Store, now: u64, has_notice: bool) -> Result<Destination> {
        self.at_launch_after(store, now, has_notice, 0)
    }

    pub(crate) fn at_launch_after(&mut self, store: &Store, now: u64, has_notice: bool, elapsed: u64) -> Result<Destination> {
        let count = self.saved_accounts(store)?;
        let Some(row) = self.active(store)? else {
            return Ok(if count == 0 { Destination::Server } else { Destination::Accounts });
        };
        let choose = requires_selection(store, now, true)
            || (elapsed > 0 && elapsed_requires_selection(Launch::read(store), elapsed as f64));
        let session = row.get("session");
        if !has_notice && count > 1 && choose && !child::leaving_needs_pin(store, session) {
            return Ok(Destination::Accounts);
        }
        let Some(session) = session else { return Ok(Destination::SignIn) };
        if choose || malformed_selection(session) || text(session, "profileId").is_none() {
            Ok(Destination::Profiles)
        } else {
            Ok(Destination::Home)
        }
    }

    // Only the account whose current session was actually cleared may
    // displace the active viewer or withdraw a pending household question.
    pub(crate) fn visible_expiry(&mut self, store: &Store, url: &str, user: &str) -> Result<bool> {
        let Some(row) = self.active(store)? else { return Ok(false) };
        let Some(id) = text(&row, "activeAccountId") else { return Ok(false) };
        Ok(row.get("session").is_none() && text(&row, "url").map(address) == Some(address(url))
            && row["accounts"].as_array().is_some_and(|accounts| {
                accounts.iter().any(|a| a["id"] == id && a["userId"] == user)
            }))
    }

    // A cancelled approval never creates a row. A repeated reply may
    // describe an existing login, including one on another server.
    pub(crate) fn should_discard_login(&mut self, store: &Store, login: &Value) -> Result<bool> {
        if temporary(login) {
            return Ok(false);
        }
        let url = text(login, "serverUrl").ok_or(Error::InvalidIdentity)?;
        let user = text(login, "userId").ok_or(Error::InvalidIdentity)?;
        let Some(saved) = self.session_for(store, url, user)? else { return Ok(true) };
        Ok(!["refreshToken", "accessToken"].iter()
            .any(|k| text(login, k).is_some_and(|v| text(&saved, k) == Some(v))))
    }
}
