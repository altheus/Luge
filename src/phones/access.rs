//! A Silo phone scans one TV-wide key. Changing or retiring it revokes
//! every approval, loan, pending question and connection from the old key.
//! Page controllers see only the QR modules and public status.
use super::{Allowed, Phones, TV, KEY, wire};
use crate::{remote::{self, Pairing}, silo::encoded, store::Store};
use zeroize::Zeroizing;

pub const SECRET: &str = "luge-remote-sealed-v1";

#[derive(Default)]
pub(super) enum Access {
    #[default]
    Plain,
    Encrypted(Pairing),
    Damaged,
}
impl Phones {
    pub fn from_store(store: &Store, now: std::time::Instant) -> Self {
        let mut phones = Self::new(store.get(KEY).as_deref(), now);
        phones.access = match store.get(SECRET) {
            None => Access::Plain,
            Some(s) => Pairing::read(&Zeroizing::new(s)).map_or(Access::Damaged, Access::Encrypted),
        };
        phones
    }

    pub fn pairing(&self) -> Option<&Pairing> {
        if let Access::Encrypted(key) = &self.access { Some(key) } else { None }
    }

    fn adult(&self) -> bool {
        self.tv.as_ref().is_some_and(|tv| tv.open && tv.adult && !tv.locked && tv.profile.is_some()) && self.player.is_none()
    }
    pub fn security(&self) -> &'static str {
        if !self.adult() { return "hidden" }
        match self.access {
            Access::Plain => "plain",
            Access::Damaged => "damaged",
            Access::Encrypted(_) => "sealed",
        }
    }

    /// Only confirm Forget once a restart will also refuse the phone.
    /// Sealed phones share a key and must be revoked together by rotating it.
    pub fn forget_phone(&mut self, store: &mut Store, device: &str) -> bool {
        if !self.adult() || !matches!(self.access, Access::Plain) || !self.allowed.has(device) { return false }
        let mut next = self.allowed.clone();
        next.forget(device);
        if !store.save_approvals(KEY, next.json()) { return false }
        self.allowed = next;
        self.revoke(device);
        true
    }

    /// Explicit Forget and eviction at the approval limit have the same effect.
    pub(super) fn revoke(&mut self, device: &str) {
        for id in self.phones.iter().filter(|(_, p)| p.device() == device).map(|(id, _)| id.clone()).collect::<Vec<_>>() { self.drop(&id, "unauthorized") }
        // A reconnect proof from before revocation carries no further permission.
        for key in self.lent.iter().filter(|l| l.device == device).map(|l| l.key).collect::<Vec<_>>() { self.end(key, true) }
    }

    pub fn configure(&mut self, store: &mut Store, change: &str) -> bool {
        if !self.adult() { return false }
        let next = match (change, &self.access) {
            ("enable", Access::Plain) | ("rotate", Access::Encrypted(_) | Access::Damaged) => {
                let Some(key) = Pairing::generate() else { return false };
                Access::Encrypted(key)
            }
            ("disable", Access::Encrypted(_)) => Access::Plain,
            _ => return false,
        };
        let secret = match &next { Access::Encrypted(k) => Some(k.encoded()), _ => None };
        if !store.replace_phone_access(SECRET, secret.as_ref().map(|s| s.as_str()), KEY) { return false }
        let mut tv = self.off().unwrap();
        self.allowed = Allowed::default();
        self.refused.clear();
        self.access = next;
        let identity = std::mem::take(&mut tv.identity);
        self.tv = Some(tv);
        self.open(identity);
        true
    }

    pub fn code(&self) -> Option<Vec<String>> {
        if !self.adult() { return None }
        let tv = self.tv.as_ref()?;
        let key = self.pairing()?;
        let port = self.port?;
        let mut host = remote::own();
        // The isolated simulator and its test phone share a loopback interface.
        if cfg!(feature="sim") && host.is_none() { host = Some(std::net::Ipv4Addr::LOCALHOST) }
        let host = host?;
        if host.is_unspecified() || host.is_multicast() || tv.device.is_empty() { return None }
        let link = Zeroizing::new(format!(
            "silo://cast?v=2&host={host}&port={port}&id={}&name={}&server={}&security=sealed&key={}",
            encoded(&tv.device), encoded(TV), encoded(&wire::server_id(&tv.origin)), key.encoded().as_str()));
        Some(crate::core::qr(&link))
    }
}
