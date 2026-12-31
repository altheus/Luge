//! Keep a separate draft for each mode. Compare unfiltered library ids
//! before restricting an edited list to libraries assignable from this TV.
use serde_json::{json, Value};
use std::collections::BTreeSet;

pub(crate) const RATINGS: [&str; 9] = ["G", "6", "PG", "12", "PG-13", "15", "16", "R", "NC-17"];
pub(crate) const CHOOSE_LIBRARY: &str = "Choose a library this profile can use.";

#[derive(Clone)]
pub(crate) struct Limits {
    pub(crate) is_child: bool,
    pub(crate) rating: Option<String>,
    pub(crate) restricted: bool,
    pub(crate) allowed: BTreeSet<u64>,
    pub(crate) requests: bool,
    rating_touched: bool,
    libraries_touched: bool,
    requests_touched: bool,
    other: Option<Box<Limits>>,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            is_child: false, rating: None, restricted: false, allowed: BTreeSet::new(),
            requests: true, rating_touched: false, libraries_touched: false,
            requests_touched: false, other: None,
        }
    }
}

impl Limits {
    pub(crate) fn set_child(&mut self, child: bool) {
        if self.is_child == child {
            return;
        }
        let mut next = if let Some(other) = self.other.take() {
            *other
        } else if child {
            let mut next = self.clone();
            next.is_child = true;
            if !self.rating_touched && self.rating.is_none() {
                next.rating = Some("PG".into());
            }
            if !self.libraries_touched && !self.restricted {
                next.restricted = true;
                next.allowed.clear();
            }
            if !self.requests_touched {
                next.requests = false;
            }
            next
        } else {
            Self::default()
        };
        next.other = Some(Box::new(std::mem::take(self)));
        *self = next;
    }

    pub(crate) fn set_rating(&mut self, rating: Option<String>) {
        self.rating = rating;
        self.rating_touched = true;
    }

    pub(crate) fn set_restricted(&mut self, enabled: bool) {
        self.restricted = enabled;
        self.libraries_touched = true;
    }

    pub(crate) fn set_library(&mut self, id: u64, allowed: bool) {
        if allowed {
            self.allowed.insert(id);
        } else {
            self.allowed.remove(&id);
        }
        self.libraries_touched = true;
    }

    pub(crate) fn set_requests(&mut self, allowed: bool) {
        self.requests = allowed;
        self.requests_touched = true;
    }

    fn libraries(&self, available: Option<&[u64]>) -> Vec<String> {
        self.allowed.iter().filter(|id| self.restricted && available.map_or(true, |v| v.contains(id)))
            .map(u64::to_string).collect()
    }

    fn changed(&self, before: &Self) -> bool {
        self.restricted != before.restricted || (self.restricted && self.allowed != before.allowed)
    }

    pub(crate) fn needs_library(&self, before: Option<&Self>, available: Option<&[u64]>) -> bool {
        self.restricted && before.map_or(true, |old| self.changed(old))
            && self.libraries(available).is_empty()
    }

    pub(crate) fn create_fields(&self, requests_supported: bool) -> Value {
        let mut fields = json!({});
        if self.rating.as_ref().is_some_and(|s| !s.is_empty()) {
            fields["max_content_rating"] = json!(self.rating);
        }
        if self.is_child {
            fields["is_child"] = json!(true);
        }
        if requests_supported {
            fields["requests_allowed"] = json!(self.requests);
        }
        if self.restricted {
            fields["library_restrictions_enabled"] = json!(true);
            fields["allowed_library_ids"] = json!(self.libraries(None));
        }
        fields
    }

    pub(crate) fn profile_fields(&self, before: &Self, requests_supported: bool) -> Value {
        let mut fields = json!({"is_child": self.is_child});
        if self.rating != before.rating {
            fields["max_content_rating"] = json!(self.rating);
        }
        if requests_supported && self.requests != before.requests {
            fields["requests_allowed"] = json!(self.requests);
        }
        fields
    }

    pub(crate) fn update_fields(&self, before: &Self, available: Option<&[u64]>, requests_supported: bool) -> Value {
        let mut fields = self.profile_fields(before,requests_supported);
        if self.restricted != before.restricted {
            fields["library_restrictions_enabled"] = json!(self.restricted);
        }
        if self.changed(before) {
            fields["allowed_library_ids"] = json!(self.libraries(available));
        }
        fields
    }
}

pub(crate) fn has_profile_named(profiles: &[Value], name: &str, except: Option<&str>) -> bool {
    let name = name.trim().to_lowercase();
    profiles.iter().any(|p| p["id"].as_str() != except
        && p["name"].as_str().is_some_and(|n| n.trim().to_lowercase() == name))
}

pub(crate) fn rating_caption(rating: Option<&str>) -> String {
    match rating {
        Some(s) if !s.is_empty() => format!("Highest permitted rating: {s}"),
        _ => "No rating limit.".into(),
    }
}
