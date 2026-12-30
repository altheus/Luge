//! Use the installed helper as the only authority for CX/GX state. Server
//! selection is provisional until Silo issues a fresh, renewable sign-in.
//! Sign-out replaces the same document, including any local restrictions.

use std::{io, path::{Path, PathBuf}};
use super::{Store, files};
use crate::store::Save;
use plx_os::storage::{
    client::{self, Load, Snapshot, Transport},
    state::{Applied, Expected, Generation, Mutation, PublicPayload, ReceiptVerification, Status},
    wire::{FallbackReason, AuthLoad, CommitStatus, ProtectionClass, ProtectionOutcome, ProtectionRequest, ReconcileStatus,
        Request, Response, SecretString, WireMutation},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use zeroize::Zeroizing;


const SCHEMA: &str = "luge-account-store-1";
// Allow room for the previous record and a pending replacement inside
// Plyn's 256 KiB logical limit, including JSON escaping and the ledger.
const MAX_PAYLOAD: usize = 64 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    format: String,
    values: BTreeMap<String, String>,
}

struct Version {
    revision: String,
    expected: Expected,
    operation: Generation,
    applied: Applied,
    protection: ProtectionOutcome,
}

struct Initial {
    media: PathBuf,
    restriction: Option<BTreeMap<String, String>>,
}

pub(crate) struct Vault {
    service: Box<dyn Transport + Send>,
    version: Option<Version>,
    initial: Option<Initial>,
    pub(crate) failed: bool,
}

fn class(snapshot: &Snapshot) -> Option<ProtectionClass> {
    let state = &snapshot.state;
    let proof = snapshot.protection.as_ref()?;
    let encoded = state.auth_envelope.as_deref()?;
    let data: serde_json::Value = serde_json::from_str(encoded).ok()?;
    if data["context"] != serde_json::to_value(state.auth_context()).ok()? { return None }
    let paired = match (proof.fallback, proof.fallback_context) {
        (None, None) => data.get("fallback").is_none() && data.get("fallback_context").is_none(),
        (Some(cause), Some(info)) if info.reason == FallbackReason::FreshLogin =>
            proof.class == ProtectionClass::Db8AclOnly && data["fallback"] == serde_json::to_value(cause).ok()?
                && data["fallback_context"] == serde_json::to_value(info).ok()?,
        _ => false,
    };
    if !paired { return None }
    match (data["format"].as_str()?, proof.class) {
        ("keymanager3-aes256-gcm-v1", ProtectionClass::Keymanager)
            if data["key_name"] == state.auth_generation.key_name() => Some(proof.class),
        ("db8-acl-only-v1", ProtectionClass::Db8AclOnly)
            if data["plaintext"].is_string() => Some(proof.class),
        _ => None,
    }
}

fn unpack(snapshot: Snapshot) -> Option<(Version, Zeroizing<String>)> {
    let _ = class(&snapshot)?;
    let protection = snapshot.protection?;
    let state = snapshot.state;
    let last = state.operations.last()?;
    let receipt = Applied { revision: state.revision, epoch: state.epoch,
        auth_generation: state.auth_generation };
    if snapshot.db_rev == "0" || state.status != Status::Active || state.pending_auth.is_some()
        || state.public != PublicPayload::default() || state.auth_envelope.is_none()
        || last.result != receipt
        || !matches!(last.verification, Some(ReceiptVerification::Auth { plaintext_digest: Some(_) })) {
        return None
    }
    let AuthLoad::Plaintext { payload } = snapshot.auth else { return None };
    let text = Zeroizing::new(payload.0);
    if text.len() > MAX_PAYLOAD { return None }
    let version = Version { revision: snapshot.db_rev, expected: state.expected(),
        operation: last.id, applied: receipt, protection };
    Some((version, text))
}

impl Vault {
    pub(crate) fn provisional(&self) -> bool { self.initial.is_some() }

    pub(crate) fn retained(&self) -> bool {
        self.initial.as_ref().is_some_and(|first| first.restriction.is_some())
    }

    fn load(&mut self) -> io::Result<Option<Zeroizing<String>>> {
        let reply = client::load_spool_with(&mut *self.service).map_err(|_| invalid())?;
        let Load::Present(mut snapshot) = reply else { return Ok(None) };
        let original = class(&snapshot).ok_or_else(invalid)?;
        // Only a strict Keymanager renewal can stage a pending replacement.
        // Never resume the previous session over a pending sign-out.
        if let Some(pending) = &snapshot.state.pending_auth {
            if original != ProtectionClass::Keymanager ||
                !matches!(&pending.operation.mutation, Mutation::ReplaceAuth { auth_envelope, .. }
                    if serde_json::from_str::<serde_json::Value>(auth_envelope).is_ok_and(|v|
                        v["format"] == "keymanager3-aes256-gcm-v1")) { return Err(invalid()) }
            let id = pending.operation.id;
            let operation_id = id.0.iter().map(|b| format!("{b:02x}")).collect();
            let digest = pending.operation.digest.clone();
            let result = self.service.transact(Request::Reconcile { operation_id, digest });
            let Ok(Response::Reconcile { status: ReconcileStatus::Applied, db_rev: Some(rev),
                applied: Some(receipt), protection }) = result else { return Err(invalid()) };
            let Ok(Load::Present(current)) = client::load_spool_with(&mut *self.service)
                else { return Err(invalid()) };
            if protection != current.protection || class(&current) != Some(original)
                || current.db_rev != rev || !current.state.operations.last()
                .is_some_and(|last| last.id == id && last.result == receipt) {
                return Err(invalid())
            }
            snapshot = current;
        }
        let (version, text) = unpack(snapshot).ok_or(invalid())?;
        self.version = Some(version);
        Ok(Some(text))
    }

    pub(crate) fn first_login(&mut self, values: &mut BTreeMap<String, String>) -> io::Result<()> {
        let first = self.initial.as_ref().ok_or_else(invalid)?;
        if files::internal_pin(&first.media)? != first.restriction { return Err(invalid()) }
        if let Some(pin) = &first.restriction {
            values.extend(pin.clone());
            values.insert(super::VERIFY.into(), "1".into());
        }
        Ok(())
    }

    pub(crate) fn save(&mut self, values: &str, fresh: bool) -> Save {
        if self.failed || fresh != self.provisional() { return Save::Rejected }
        self.failed = true;
        let Ok(operation) = Generation::random() else { return Save::Rejected };
        let result = self.replace(values, operation);
        if result == Save::Durable {
            self.initial = None;
            self.failed = false;
        }
        result
    }

    fn replace(&mut self, values: &str, operation: Generation) -> Save {
        if values.len() > MAX_PAYLOAD { return Save::Rejected }
        let text = Zeroizing::new(format!(r#"{{"format":"{SCHEMA}","values":{values}}}"#));
        if text.len() > MAX_PAYLOAD { return Save::Rejected }
        let expected = self.version.as_ref().map(|v| (v.revision.as_str(), v.expected));
        let Ok(public) = serde_json::to_value(PublicPayload::default()) else { return Save::Rejected };
        let mutation = WireMutation::ReplaceAuth { public, payload: SecretString(text.to_string()),
            protection: match self.version.as_ref().map(|v| v.protection.class) {
                None => ProtectionRequest::KeymanagerWithAclFallback,
                Some(ProtectionClass::Keymanager) => ProtectionRequest::KeymanagerRequired,
                Some(ProtectionClass::Db8AclOnly) => ProtectionRequest::Db8AclOnlyExplicit,
            } };
        let result = client::commit_with(&mut *self.service, expected, operation, mutation);
        let (rev, receipt, protection) = match result {
            Ok(Response::Commit { status: CommitStatus::Committed, db_rev: Some(rev),
                applied: Some(receipt), verified: true, protection, .. }) |
            Ok(Response::Reconcile { status: ReconcileStatus::Applied, db_rev: Some(rev),
                applied: Some(receipt), protection }) => (rev, receipt, protection),
            _ => return Save::VisibleUnconfirmed,
        };
        let Some(proof) = protection else { return Save::VisibleUnconfirmed };
        if let Some(old) = &self.version {
            if proof.class != old.protection.class || proof.fallback.is_some() || proof.fallback_context.is_some() {
                return Save::VisibleUnconfirmed
            }
        } else if proof.class == ProtectionClass::Db8AclOnly &&
            !(proof.fallback.is_some() && proof.fallback_context.is_some_and(|p| p.reason == FallbackReason::FreshLogin)) {
            return Save::VisibleUnconfirmed
        }
        // A replay receipt alone can refer to an older login. Re-read the
        // live revision, operation and entire protected document together.
        let Ok(Some(current)) = self.load() else { return Save::VisibleUnconfirmed };
        if !self.version.as_ref().is_some_and(|v| v.revision == rev && v.operation == operation
            && v.applied == receipt && v.protection == proof && current == text) { return Save::VisibleUnconfirmed }
        Save::Durable
    }
}

fn invalid() -> io::Error { io::ErrorKind::InvalidData.into() }

impl Store {
    pub(crate) fn open_service(media: &Path) -> io::Result<Self> {
        if plx_base::paths::app_id() != plx_base::paths::SPOOL_APP_ID || unsafe { libc::geteuid() } == 0 {
            return Err(io::ErrorKind::PermissionDenied.into())
        }
        Self::from_service(media, client::NativeTransport)
    }

    pub(crate) fn from_service(media: &Path, service: impl Transport + Send + 'static) -> io::Result<Self> {
        let mut vault = Vault { service: Box::new(service), version: None, initial: None, failed: false };
        let all = match vault.load()? {
            Some(text) => {
                let doc: Document = serde_json::from_str(&text).map_err(|_| invalid())?;
                if doc.format != SCHEMA || serde_json::to_string(&doc).ok().as_deref() != Some(text.as_str()) {
                    return Err(invalid())
                }
                doc.values
            }
            None => {
                vault.initial = Some(Initial { media: media.into(), restriction: files::internal_pin(media)? });
                BTreeMap::from([(crate::core::SETTINGS.into(), r#"{"player.native_player":true}"#.into())])
            }
        };
        let mut store = Store { all, vault: Some(vault), ..Store::default() };
        store.upgrade_preferences();
        Ok(store)
    }

    pub(crate) fn retained_pin(&self) -> bool {
        self.vault.as_ref().is_some_and(Vault::retained)
    }
}
