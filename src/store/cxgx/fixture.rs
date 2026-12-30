//! Run the real client and storage helper without a TV or an account.
//! Only the DB8 and key service replies are fixtures. These tests cover
//! access decisions, persistence and recovery, not device key protection.
use plx_os::storage::{client::{self, Transport}, wire::Response};
use std::collections::BTreeMap;
use plx_os::storage::{backend::Backend, keymanager::Rpc, wire::{ErrorCode, Request}};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

#[derive(Default)]
pub(crate) struct Database {
    pub(crate) object: Option<Value>,
    pub(crate) keys: BTreeMap<String, Value>,
    pub(crate) fail_readback: bool,
    key: String,
    decrypt: bool,
    pub(crate) unavailable: bool,
    pub(crate) no_key: bool,
    pub(crate) lose_reply: bool,
    pub(crate) interrupt: bool,
    pub(crate) reads: usize,
    pub(crate) writes: usize,
}

#[derive(Clone, Default)]
pub(crate) struct Peer(pub(crate) Arc<Mutex<Database>>);

impl Rpc for Peer {
    fn call(&mut self, uri: &str, data: &Value) -> Result<Value, ErrorCode> {
        let mut db = self.0.lock().unwrap();
        if db.unavailable { return Err(ErrorCode::Unavailable) }
        let flavor = plx_os::storage::state::Flavor::Spool;
        assert_eq!(flavor.object_id(), "plxstate.spool");
        assert_eq!(plx_base::paths::SPOOL_APP_ID, "io.github.altheus.luge");
        let kind = format!("{}.storage:1", plx_base::paths::SPOOL_APP_ID);
        match uri {
            "luna://com.palm.db/putKind" => {
                assert_eq!(data["id"], kind);
                assert_eq!(data["private"], true);
                assert_ne!(data["sync"], true);
                assert_eq!(data["owner"], format!("{}.storage", plx_base::paths::SPOOL_APP_ID));
            }
            "luna://com.palm.db/get" => {
                db.reads += 1;
                assert_eq!(data["ids"], json!([flavor.object_id()]));
                let results: Vec<_> = db.object.iter().collect();
                return Ok(json!({"returnValue":true,"results":results}))
            }
            "luna://com.palm.db/put" => {
                assert_eq!(data["objects"].as_array().unwrap().len(), 1);
                let mut next = data["objects"][0].clone();
                assert_eq!(next["_kind"], kind);
                assert_eq!(next["_id"], flavor.object_id());
                let rev = db.object.as_ref().and_then(|row| row["_rev"].as_u64());
                if next["_rev"].as_u64() != rev { return Ok(json!({"returnValue":false,"errorCode":-3961})) }
                next["_rev"] = json!(rev.unwrap_or(0) + 1);
                db.object = Some(next);
                db.writes += 1;
                if db.interrupt { db.unavailable = true; }
            }
            "luna://com.webos.service.keymanager3/generateKey" => {
                if db.no_key { return Err(ErrorCode::Capability) }
                assert!(db.keys.insert(data["name"].as_str().unwrap().into(), Value::Null).is_none());
            }
            "luna://com.webos.service.keymanager3/begin" => {
                db.key = data["name"].as_str().unwrap().into();
                if db.no_key || db.fail_readback && data["params"]["purpose"][0] == "decrypt" || !db.keys.contains_key(&db.key) { return Err(ErrorCode::Capability) }
                db.decrypt = data["params"]["purpose"][0] == "decrypt";
                return Ok(json!({"returnValue":true,"handle":"1","iv":"aXY="}))
            }
            "luna://com.webos.service.keymanager3/finish" => {
                let key = db.key.clone();
                if db.decrypt { return Ok(json!({"returnValue":true,"output":db.keys[&key]})) }
                db.keys.insert(key, data["data"].clone());
                return Ok(json!({"returnValue":true,"output":"AAAAAAAAAAAAAAAAAAAAAA=="}))
            }
            "luna://com.webos.service.keymanager3/removeKey" => { db.keys.remove(data["name"].as_str().unwrap()); }
            "luna://com.webos.service.keymanager3/abort" => {}
            _ => panic!("unexpected service method"),
        }
        Ok(json!({"returnValue":true}))
    }
}

impl Transport for Peer {
    fn transact(&mut self, request: Request) -> Result<Response, client::ClientError> {
        let mut backend = Backend::new(self.clone(), plx_os::storage::state::Flavor::Spool,
            format!("{}.storage", plx_base::paths::SPOOL_APP_ID));
        backend.setup().map_err(|_| client::ClientError::Unavailable)?;
        let commit = matches!(request, Request::Commit { .. });
        let result = backend.dispatch(request);
        if commit && std::mem::take(&mut self.0.lock().unwrap().lose_reply) {
            return Err(client::ClientError::Unavailable)
        }
        Ok(result)
    }
}

impl Peer {
    pub(crate) fn without_keys() -> Self {
        let peer = Self::default();
        peer.0.lock().unwrap().no_key = true;
        peer
    }
}
