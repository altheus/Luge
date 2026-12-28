//! Server response bodies, URLs and command arguments are never display strings.
use crate::http::Answer;
use serde_json::Value;

pub(crate) type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Error {
    Changed,
    Network,
    Plain(&'static str),
    Api { status: u16, code: Option<String>, retry: Option<u32>, path: String, message: Option<&'static str> },
}

// A caller may debug a Result. Keep even a syntactically valid server code private.
impl std::fmt::Debug for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { f.write_str(self.reason()) }
}

pub(super) fn header<'a>(reply: &'a Answer, key: &str) -> Option<&'a str> {
    reply.heads.iter().find(|(k,_)| k.eq_ignore_ascii_case(key)).map(|(_,v)| v.trim())
}

fn code(text: Option<&str>) -> Option<String> {
    text.filter(|s| (1..=80).contains(&s.len()) &&
        s.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))).map(String::from)
}

impl Error {
    pub fn status(&self) -> Option<u16> {
        if let Self::Api { status, .. } = self { Some(*status) } else { None }
    }

    pub fn answered(&self, expected: u16) -> bool {
        matches!(self, Self::Api { status, path, .. } if *status == expected && path != "/auth/refresh")
    }

    pub fn code(&self) -> Option<&str> {
        if let Self::Api { code, .. } = self { code.as_deref() } else { None }
    }

    pub fn invalid() -> Self {
        Self::Api { status: 0, code: Some("not_json".into()), retry: None, path: String::new(), message: None }
    }

    pub fn expired() -> Self {
        Self::Api { status: 401, code: Some("auth_expired".into()), path: "/auth/refresh".into(), retry: None, message: None }
    }

    /// The native command handler owns these exact error texts. Never forward a wire message.
    pub(super) fn native(op: &str, data: &Value) -> Self {
        if data["network"] == true { return Self::Network }
        let status = data["status"].as_u64().and_then(|n| n.try_into().ok()).unwrap_or_default();
        let message = match data["message"].as_str() {
            Some("The PIN was not accepted.") => Some("The PIN was not accepted."),
            Some("Invalid invite code") => Some("Invalid invite code"),
            Some("Username or email already in use") => Some("Username or email already in use"),
            Some("Wrong username or password.") => Some("Wrong username or password."),
            Some("This account isn't allowed to sign in here.") => Some("This account isn't allowed to sign in here."),
            _ => None,
        };
        if let (Some(s), "signup" | "verifyPin") = (message, op) {
            return Self::Plain(s);
        }
        Self::Api {
            status, message, code: code(data["code"].as_str()),
            retry: data["retryAfterSeconds"].as_u64().and_then(|x| x.try_into().ok()),
            path: data["path"].as_str().unwrap_or_default().into(),
        }
    }

    pub fn http(reply: &Answer) -> Self {
        let data: Value = serde_json::from_slice(&reply.body).unwrap_or_default();
        let name = data["type"].as_str().filter(|s| *s != "about:blank")
            .and_then(|s| s.rsplit(['/', '#']).next()).filter(|s| !s.is_empty())
            .or_else(|| data["code"].as_str()).or_else(|| data["error"]["code"].as_str());
        Self::Api {
            status: reply.status, code: code(name), message: None, path: String::new(),
            retry: header(reply, "retry-after").filter(|s| s.bytes().all(|b| b.is_ascii_digit()))
                .and_then(|s| s.parse().ok()),
        }
    }

    pub fn reason(&self) -> &'static str {
        match self {
            Self::Network => "Check the TV network and the server address.",
            Self::Changed => "The profile changed.",
            Self::Plain(s) | Self::Api { message: Some(s), .. } => s,
            Self::Api { code, status, .. } => match (code.as_deref(), status) {
                (Some("auth_expired"), _) => "Sign in again to renew your session.",
                (Some("quota_exceeded"), _) => "You've reached your request limit.",
                (_, 401 | 403) => "This profile doesn't have access.",
                (_, 404 | 410) => "This is no longer available.",
                (_, 408) => "The request timed out. Try again.",
                (_, 409 | 412) => "The server has a newer copy. Refresh and try again.",
                (_, 429) => "Wait before retrying. The server has limited requests.",
                (_, 500..=599) => "The server couldn’t finish the request. Try again later.",
                (_, 0) => "Couldn't read the server's reply.",
                _ => "The server declined this request.",
            }
        }
    }

    pub fn text(&self, action: &str) -> String {
        match self {
            Self::Plain(_) | Self::Changed => self.reason().into(),
            _ => format!("{action} {}", self.reason()),
        }
    }

    pub fn refusal(&self, action: &str) -> String {
        if let Self::Api { path, code, .. } = self {
            if matches!(path.as_str(), "/profiles" | "/profiles/:id") {
                match code.as_deref() {
                    Some("profile_verification_required") => return "Verify the primary profile PIN to make changes.".into(),
                    Some("name_conflict") => return "A profile with this name already exists.".into(),
                    Some("validation_failed") => return "Check the profile details and try again.".into(),
                    _ => {}
                }
            }
        }
        self.text(action)
    }
}
