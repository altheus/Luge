//! Luge's TV lock is independent of Silo's per-profile PIN.
use super::{address, commit, profile, registry::recovery_slot, temporary, text, Error, Registry, Result};
use crate::store::Store;
use data_encoding::BASE64;
use hmac::digest::CtOutput;
use serde_json::{json, Value};
use sha2::Sha256;
use zeroize::Zeroizing;

const PIN: &str = "silo-webos-child-pin-v1";
const TRIES: &str = "silo-webos-child-pin-tries-v1";
const HELD: &str = "silo-webos-child-held-v1";
const OFFER: &str = "silo-webos-child-pin-offered-v1";
const ROUNDS: u32 = 100_000;
pub(crate) const PIN_LENGTH: usize = 4;

pub(crate) fn valid_pin(input: &str) -> bool {
    input.len() == PIN_LENGTH && input.bytes().all(|b| b.is_ascii_digit())
}

pub(crate) fn pin_set(store: &Store) -> bool {
    store.get(PIN).is_some()
}

/// Only carry restrictions forward from an independently private location.
/// The legacy account, phone approvals and destinations never enter Store.
#[cfg(any(test, feature = "tv"))]
pub(crate) fn retained_pin(bytes: &[u8]) -> Option<std::collections::BTreeMap<String, String>> {
    #[derive(serde::Deserialize)]
    struct Lock {
        #[serde(rename = "silo-webos-child-pin-v1")]
        pin: String,
        #[serde(rename = "silo-webos-child-pin-tries-v1")]
        tries: Option<String>,
    }
    let lock: Lock = serde_json::from_slice(bytes).ok()?;
    // A readable older PIN remains a lock even if new PINs are created
    // with different parameters. Use the same verifier as begin_check.
    proof(&lock.pin)?;
    let mut values = std::collections::BTreeMap::from([(PIN.into(), lock.pin)]);
    if let Some(tries) = lock.tries { values.insert(TRIES.into(), tries); }
    Some(values)
}

// An opaque snapshot distinguishes an absent PIN from any stored value.
// Never put this in a page, a callback argument to native code or a log.
#[derive(PartialEq, Eq)]
pub(crate) struct PinState(Option<Zeroizing<String>>);

impl PinState {
    pub(crate) fn capture(store: &Store) -> Self {
        Self(store.get(PIN).map(Zeroizing::new))
    }
}

pub(crate) fn clear_pin(store: &mut Store) -> Result<()> {
    commit(store, &[(PIN, None), (TRIES, None)])
}

pub(crate) fn wait_after(count: u64) -> u64 {
    match count {
        0..=4 => 0,
        5 => 30_000,
        6 => 60_000,
        7 => 300_000,
        8 => 900_000,
        9 => 1_800_000,
        _ => 3_600_000,
    }
}

fn attempts(store: &Store, now: u64) -> (u64, u64) {
    let Some(value) = store.get(TRIES).and_then(|s| serde_json::from_str::<Value>(&s).ok()) else {
        return (0, 0);
    };
    let (Some(count), Some(at)) = (value["count"].as_u64(), value["at"].as_f64()) else {
        return (0, 0);
    };
    let age = (now as f64 - at).max(0.0) as u64;
    if count > 0 && count <= 9_007_199_254_740_991 && age < 86_400_000 {
        (count, age)
    } else {
        (0, 0)
    }
}

pub(crate) fn pin_wait_left(store: &Store, now: u64) -> u64 {
    let (count, age) = attempts(store, now);
    wait_after(count).saturating_sub(age)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Check {
    Passed,
    Denied { wait_ms: u64 },
}

// Run the work off the event loop. No Store handle or callback leaves it.
// Keep the request id with the work and recheck it before applying a result.
pub(crate) struct PinWork {
    digits: Zeroizing<[u8; PIN_LENGTH]>,
    salt: Vec<u8>,
    rounds: u32,
    before: Option<String>,
    action: Action,
    request: Option<u64>,
}

enum Action {
    Set,
    Check { record: String, expected: [u8; 32], wait_ms: u64 },
}

pub(crate) struct PinReply {
    before: Option<String>,
    result: Outcome,
    request: Option<u64>,
}

enum Outcome {
    Set(String),
    Check { record: String, passed: bool, wait_ms: u64 },
}

pub(crate) enum StartCheck {
    Done(Check),
    Derive(PinWork),
}

fn digits(input: &str) -> Result<Zeroizing<[u8; PIN_LENGTH]>> {
    if !valid_pin(input) {
        return Err(Error::InvalidPin);
    }
    let mut digits = Zeroizing::new([0; PIN_LENGTH]);
    digits.copy_from_slice(input.as_bytes());
    Ok(digits)
}

pub(crate) fn begin_set(store: &Store, input: &str) -> Result<PinWork> {
    let digits = digits(input)?;
    let mut salt = vec![0; 16];
    getrandom::fill(&mut salt).map_err(|_| Error::Random)?;
    Ok(PinWork { digits, salt, rounds: ROUNDS, before: store.get(PIN), action: Action::Set, request: None })
}

fn proof(encoded: &str) -> Option<(Vec<u8>, u32, [u8; 32])> {
    let value: Value = serde_json::from_str(encoded).ok()?;
    let rounds = u32::try_from(value["iterations"].as_u64()?).ok()?;
    if rounds == 0 {
        return None;
    }
    let salt = BASE64.decode(value["salt"].as_str()?.as_bytes()).ok()?;
    let hash = BASE64.decode(value["hash"].as_str()?.as_bytes()).ok()?.try_into().ok()?;
    Some((salt, rounds, hash))
}

pub(crate) fn begin_check(store: &mut Store, input: &str, now: u64) -> Result<StartCheck> {
    let wait_ms = pin_wait_left(store, now);
    if wait_ms > 0 {
        return Ok(StartCheck::Done(Check::Denied { wait_ms }));
    }
    let Some(before) = store.get(PIN) else {
        return Ok(StartCheck::Done(Check::Passed));
    };
    let count = (attempts(store, now).0 + 1).min(9_007_199_254_740_991);
    let record = json!({"count":count, "at":now}).to_string();
    commit(store, &[(TRIES, Some(record.clone()))])?;
    let wait_ms = wait_after(count);
    let (Ok(digits), Some((salt, rounds, expected))) = (digits(input), proof(&before)) else {
        return Ok(StartCheck::Done(Check::Denied { wait_ms }));
    };
    Ok(StartCheck::Derive(PinWork {
        digits, salt, rounds, before: Some(before),
        action: Action::Check { record, expected, wait_ms }, request: None,
    }))
}

impl PinWork {
    pub(crate) fn run(self) -> PinReply {
        let hash = Zeroizing::new(pbkdf2::pbkdf2_hmac_array::<Sha256, 32>(
            &self.digits[..], &self.salt, self.rounds,
        ));
        let result = match self.action {
            Action::Set => Outcome::Set(json!({
                "iterations":self.rounds, "salt":BASE64.encode(&self.salt), "hash":BASE64.encode(&hash[..])
            }).to_string()),
            Action::Check { record, expected, wait_ms } => {
                let passed = CtOutput::<Sha256>::new((*hash).into()) == CtOutput::<Sha256>::new(expected.into());
                Outcome::Check { record, passed, wait_ms }
            }
        };
        PinReply { before: self.before, result, request: self.request }
    }
}

impl PinReply {
    pub(crate) fn finish_set(self, store: &mut Store) -> Result<()> {
        let Outcome::Set(encoded) = self.result else { return Err(Error::Changed) };
        if self.before != store.get(PIN) {
            return Err(Error::Changed);
        }
        commit(store, &[(PIN, Some(encoded)), (TRIES, None)])
    }

    pub(crate) fn finish_check(self, store: &mut Store) -> Result<Check> {
        if self.request.is_some() {
            return Err(Error::Changed);
        }
        self.apply_check(store)
    }

    fn apply_check(self, store: &mut Store) -> Result<Check> {
        let Outcome::Check { record, passed, wait_ms } = self.result else { return Err(Error::Changed) };
        if self.before != store.get(PIN) || store.get(TRIES).as_deref() != Some(record.as_str()) {
            return Err(Error::Changed);
        }
        if !passed {
            return Ok(Check::Denied { wait_ms });
        }
        commit(store, &[(TRIES, None)])?;
        Ok(Check::Passed)
    }
}

pub(crate) fn held_by(store: &Store) -> Option<Value> {
    let owner: Value = serde_json::from_str(&store.get(HELD)?).ok()?;
    text(&owner, "serverUrl")?;
    text(&owner, "userId")?;
    Some(owner)
}

// A marker change belongs to the same Store transaction as the profile
// or sign-in it describes. No observer can see a partially applied login.
pub(super) enum Hold {
    Keep,
    Set(String),
    Release,
    Recover,
}

impl Hold {
    pub(super) fn for_profile(session: &Value) -> Result<Self> {
        if temporary(session) {
            return Err(Error::Temporary);
        }
        if profile::childs_app(session) {
            let url = text(session, "serverUrl").ok_or(Error::InvalidIdentity)?;
            let user = text(session, "userId").ok_or(Error::InvalidIdentity)?;
            return Ok(Self::Set(json!({"serverUrl":url, "userId":user}).to_string()));
        }
        if text(session, "profileId").is_some() && session["profileIsChild"] == false {
            return Ok(Self::Release);
        }
        Ok(Self::Keep)
    }

    pub(super) fn append(&self, changes: &mut Vec<(&'static str, Option<String>)>) {
        match self {
            Self::Keep => (),
            Self::Set(owner) => changes.push((HELD, Some(owner.clone()))),
            Self::Release => changes.push((HELD, None)),
            Self::Recover => changes.extend([(HELD, None), (PIN, None), (TRIES, None)]),
        }
    }

    fn commit(&self, store: &mut Store) -> Result<()> {
        let mut changes = Vec::new();
        self.append(&mut changes);
        commit(store, &changes)
    }

    // A refused grant is already gone in memory. Keep the restriction
    // there too, until the next successful snapshot persists both.
    pub(super) fn defer_expiry(&self, store: &mut Store) {
        if let Self::Set(owner) = self {
            store.set(HELD.into(), owner.clone());
        }
    }
}

pub(crate) fn release_child(store: &mut Store) -> Result<()> {
    Hold::Release.commit(store)
}

pub(super) fn note_profile(store: &mut Store, session: &Value) -> Result<()> {
    Hold::for_profile(session)?.commit(store)
}

pub(crate) fn note_current_profile(registry: &mut Registry, store: &mut Store) -> Result<()> {
    let active = registry.active(store)?.ok_or(Error::Changed)?;
    note_profile(store, active.get("session").ok_or(Error::Changed)?)
}

// A first launch has neither a profile nor a held child account.
pub(crate) fn limited(store: &Store, session: Option<&Value>) -> bool {
    if pin_set(store) { return false; }
    match session {
        Some(s) if profile::childs_app(s) => true,
        Some(s) if text(s,"profileId").is_some() => false,
        _ => held_by(store).is_some(),
    }
}

pub(crate) fn leaving_needs_pin(store: &Store, session: Option<&Value>) -> bool {
    if !pin_set(store) {
        return false;
    }
    match session {
        Some(s) if profile::childs_app(s) => true,
        Some(s) if text(s, "profileId").is_some() => false,
        _ => store.get(HELD).is_some(),
    }
}

pub(crate) fn choosing_leaves_child(current: Option<&str>, target: &str) -> bool {
    current != Some(target)
}

pub(crate) fn clear_pin_without_accounts(registry: &mut Registry, store: &mut Store) -> Result<()> {
    if registry.saved_accounts(store)? == 0 {
        Hold::Recover.commit(store)?;
    }
    Ok(())
}

pub(crate) fn take_pin_offer(store: &mut Store) -> bool {
    if pin_set(store) || store.get(OFFER).is_some_and(|s| !s.is_empty()) {
        return false;
    }
    store.set(OFFER.into(), "1".into());
    true
}

// The held marker survives expiry. It identifies the account only in
// combination with the current selector and both durable local ids.
#[derive(PartialEq, Eq)]
pub(crate) struct Owner {
    server_id: String,
    account_id: String,
    server_url: String,
    user_id: String,
    proof: String,
}

impl Owner {
    pub(crate) fn capture(store: &Store, current: Option<&Value>) -> Option<Self> {
        let [server_id, url, account_id, user_id] = recovery_slot(store)?;
        let proof = store.get(PIN).filter(|s| !s.is_empty())?;
        let owner = Self {
            server_id, account_id, user_id, proof, server_url: address(&url).into(),
        };
        let held = match store.get(HELD) {
            Some(_) => Some(held_by(store)?),
            None => None,
        };
        if current.is_none() && held.is_none() {
            return None;
        }
        if current.is_some_and(|source| !owner.matches(source))
            || held.as_ref().is_some_and(|marker| !owner.matches(marker)) {
            return None;
        }
        Some(owner)
    }

    pub(crate) fn server_url(&self) -> &str {
        &self.server_url
    }

    pub(crate) fn matches(&self, login: &Value) -> bool {
        !temporary(login) && text(login, "userId") == Some(self.user_id.as_str())
            && text(login, "serverUrl").map(address) == Some(self.server_url())
    }
}

pub(super) fn validate_login(login: &Value) -> Result<()> {
    if temporary(login) {
        return Err(Error::Temporary);
    }
    if text(login, "accessToken").is_none() || profile::malformed_selection(login) {
        return Err(Error::InvalidIdentity);
    }
    Ok(())
}

// The caller holds a current, explicit PIN approval to change accounts.
// This move cannot clear the PIN or its attempt history.
pub(crate) fn install_approved_login(registry: &mut Registry, store: &mut Store,
                                     login: &Value, now: u64) -> Result<()> {
    validate_login(login)?;
    registry.install_verified(store, login, false, now)
}

// Call only for a current, freshly authenticated response. The coordinator
// discards stale steps and handles logout of any rejected grant.
pub(crate) fn install_login(registry: &mut Registry, store: &mut Store, login: &Value,
                            recovery: Option<&Owner>, now: u64) -> Result<()> {
    validate_login(login)?;
    let active = registry.active(store)?;
    let current = active.as_ref().and_then(|row| row.get("session"));
    if recovery.is_some() || leaving_needs_pin(store, current) {
        let owner = Owner::capture(store, current).ok_or(Error::Locked)?;
        if !owner.matches(login) || recovery.is_some_and(|expected| expected != &owner) {
            return Err(Error::Locked);
        }
    }
    registry.install_verified(store, login, recovery.is_some(), now)
}

#[derive(Default)]
pub(crate) struct Prompts {
    serial: u64,
    pending: Option<Request>,
}

pub(crate) struct Request {
    pub(crate) id: u64,
    pub(crate) can_forget: bool,
}

impl Prompts {
    pub(crate) fn current(&self) -> Option<&Request> {
        self.pending.as_ref()
    }

    // None means deny the second operation immediately. Never queue answers.
    // Entry owns the displayed question. Only its ticket can settle a check.
    pub(crate) fn ask(&mut self, can_forget: bool) -> Option<u64> {
        if self.pending.is_some() {
            return None;
        }
        self.serial = self.serial.checked_add(1)?;
        self.pending = Some(Request { id: self.serial, can_forget });
        Some(self.serial)
    }

    pub(crate) fn withdraw(&mut self, id: u64) -> bool {
        if self.current().map(|request| request.id) != Some(id) {
            return false;
        }
        self.pending = None;
        true
    }

    pub(crate) fn submit(&self, store: &mut Store, id: u64, input: &str, now: u64) -> Result<StartCheck> {
        if self.current().map(|request| request.id) != Some(id) || !pin_set(store) {
            return Err(Error::Changed);
        }
        let mut start = begin_check(store, input, now)?;
        if let StartCheck::Derive(work) = &mut start {
            work.request = Some(id);
        }
        Ok(start)
    }

    pub(crate) fn finish(&mut self, store: &mut Store, id: u64, reply: PinReply) -> Result<Check> {
        if reply.request != Some(id) || self.current().map(|request| request.id) != Some(id) {
            return Err(Error::Changed);
        }
        let result = reply.apply_check(store)?;
        if result == Check::Passed {
            self.pending = None;
        }
        Ok(result)
    }
}
