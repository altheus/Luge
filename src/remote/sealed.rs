//! SiloControl's "sealed" transport (the Roku service, version 1).
//! The Android sender writes a public key ID and fresh challenge first.
//! Only the handshake is JSON on the wire. Everything after it, including
//! hello, ping, errors and close, is authenticated in its own direction.
use aes::cipher::{block_padding::Pkcs7, BlockDecryptMut, BlockEncryptMut, KeyIvInit};
use base64::{engine::general_purpose::{URL_SAFE, URL_SAFE_NO_PAD}, Engine};
use data_encoding::BASE32_NOPAD;
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

const PROTOCOL: &[u8] = b"silo-cast-sealed-1";
const IN: u8 = 1;
const OUT: u8 = 2;
const TAG: usize = 32;
const IV: usize = 16;
const HEAD: usize = 8 + IV;
const MAX_HELLO: usize = 512;

type Key = Zeroizing<[u8; 16]>;
type Auth = Hmac<Sha256>;

#[derive(Clone)]
pub(crate) struct Pairing(Key);
impl Pairing {
    pub fn generate() -> Option<Self> {
        let mut key = Key::default();
        getrandom::fill(key.as_mut()).ok()?;
        Some(Self(key))
    }
    pub fn read(s: &str) -> Option<Self> {
        if s.len() != 26 { return None }
        let mut key = Key::default();
        BASE32_NOPAD.decode_mut(s.as_bytes(), key.as_mut()).ok()?;
        Some(Self(key))
    }
    pub fn encoded(&self) -> Zeroizing<String> { Zeroizing::new(BASE32_NOPAD.encode(self.0.as_ref())) }
    pub fn id(&self) -> String {
        Sha256::digest(self.0.as_ref())[..4].iter().map(|b| format!("{b:02x}")).collect()
    }
    pub(super) fn answer(&self, frame: &[u8]) -> Option<(Value, Channel)> {
        if frame.len() > MAX_HELLO { return None }
        let hello: Value = serde_json::from_slice(frame).ok()?;
        let id = self.id();
        if hello["type"] != "sealed_hello" || hello["v"] != 1 || !id.eq_ignore_ascii_case(hello["keyId"].as_str()?) { return None }
        let from = hello["nonce"].as_str()?;
        let phone: [u8; 16] = URL_SAFE_NO_PAD.decode(from).or_else(|_| URL_SAFE.decode(from)).ok()?.try_into().ok()?;
        let mut tv = [0;16];
        getrandom::fill(&mut tv).ok()?;
        let keys = Channel::new(self, &phone, &tv)?;
        Some((json!({"type":"sealed_hello","v":1,"keyId":id,"nonce":URL_SAFE_NO_PAD.encode(tv)}), keys))
    }
}

/// A connection owns the counters. Any invalid input closes the socket.
pub(super) struct Channel {
    enc: Key,
    mac: Zeroizing<[u8;32]>,
    rx: u64,
    tx: u64,
}
impl Channel {
    fn new(pair: &Pairing, phone: &[u8;16], tv: &[u8;16]) -> Option<Self> {
        let mut salt = [0;32];
        salt[..16].copy_from_slice(phone);
        salt[16..].copy_from_slice(tv);
        let hk = Hkdf::<Sha256>::new(Some(&salt), pair.0.as_ref());
        let mut enc = Key::default();
        let mut mac = Zeroizing::new([0;32]);
        hk.expand_multi_info(&[PROTOCOL, b" enc"], enc.as_mut()).ok()?;
        hk.expand_multi_info(&[PROTOCOL, b" mac"], mac.as_mut()).ok()?;
        Some(Self { enc, mac, rx:0, tx:0 })
    }
    fn authentication(&self, direction: u8, signed: &[u8]) -> Option<Auth> {
        let mut mac = Auth::new_from_slice(self.mac.as_ref()).ok()?;
        mac.update(PROTOCOL);
        mac.update(&[direction]);
        mac.update(signed);
        Some(mac)
    }
    fn seal(&self, direction: u8, seq: u64, iv: &[u8;IV], data: &[u8]) -> Option<Vec<u8>> {
        let enc = cbc::Encryptor::<aes::Aes128>::new_from_slices(self.enc.as_ref(), iv).ok()?;
        let mut frame = Vec::with_capacity(HEAD + data.len() + IV + TAG);
        frame.extend(seq.to_be_bytes());
        frame.extend(iv);
        frame.extend(enc.encrypt_padded_vec_mut::<Pkcs7>(data));
        let auth = self.authentication(direction, &frame)?;
        frame.extend_from_slice(&auth.finalize().into_bytes());
        Some(frame)
    }
    pub(super) fn send(&mut self, data: &[u8]) -> Option<Vec<u8>> {
        let mut iv = [0;IV];
        getrandom::fill(&mut iv).ok()?;
        let frame = self.seal(OUT, self.tx, &iv, data)?;
        self.tx = self.tx.checked_add(1)?;
        Some(frame)
    }
    pub(super) fn receive(&mut self, data: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
        if data.len() < HEAD + IV + TAG || (data.len() - HEAD - TAG) % IV != 0 { return None }
        let (signed, tag) = data.split_at(data.len() - TAG);
        self.authentication(IN, signed)?.verify_slice(tag).ok()?;
        if signed[..8] != self.rx.to_be_bytes() { return None }
        let dec = cbc::Decryptor::<aes::Aes128>::new_from_slices(self.enc.as_ref(), &signed[8..HEAD]).ok()?;
        let plain = Zeroizing::new(dec.decrypt_padded_vec_mut::<Pkcs7>(&signed[HEAD..]).ok()?);
        self.rx = self.rx.checked_add(1)?;
        Some(plain)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn channel() -> Channel {
        let block = |start: u8| std::array::from_fn(|i| start + i as u8);
        Channel::new(&Pairing(Zeroizing::new(block(0))), &block(16), &block(32)).unwrap()
    }
    #[test]
    fn encrypted_ping_matches_the_silo_android_and_roku_vector() {
        // Public SiloCastSealedTest test vector. Only the digest of the wire
        // frame is kept here. The runtime generates a fresh IV for each write.
        let iv = [227,201,200,227,41,203,166,217,49,127,110,4,66,162,29,217];
        let frame = channel().seal(OUT,0,&iv,br#"{"type":"ping","v":2}"#).unwrap();
        assert_eq!(format!("{:x}", Sha256::digest(frame)), "8e789adc778e08fd8d27ecd9e8cce3908efc43f2d517ceff01b6614904157df5");
    }
    #[test]
    fn the_pairing_key_round_trips_and_invalid_storage_never_creates_one() {
        let pair = Pairing::generate().unwrap();
        assert_eq!(pair.encoded().len(),26);
        assert!(Pairing::read(&pair.encoded()).unwrap().0 == pair.0);
        for bad in ["", "invalid", "AAAAAAAAAAAAAAAAAAAAAAAAA1", "AAAAAAAAAAAAAAAAAAAAAAAAAB"] {
            assert!(Pairing::read(bad).is_none());
        }
    }
    #[test]
    fn the_handshake_is_fresh_and_only_accepts_the_right_version_and_key_id() {
        let pair = Pairing::generate().unwrap();
        let mut request = json!({"type":"sealed_hello","v":1,"keyId":pair.id(),"nonce":URL_SAFE_NO_PAD.encode([7;16])});
        let answer = |req: &Value| pair.answer(req.to_string().as_bytes());
        let a = answer(&request).unwrap().0;
        assert!(a["nonce"] != answer(&request).unwrap().0["nonce"]);
        assert!(a.get("key").is_none());
        for (field, value) in [("keyId",json!("unknown")),("v",json!(2)),("type",json!("hello")),("nonce",json!("AA"))] {
            let old = std::mem::replace(&mut request[field],value);
            assert!(answer(&request).is_none());
            request[field] = old;
        }
    }
    #[test]
    fn accept_only_the_next_authenticated_phone_frame_on_this_connection() {
        let mut c = channel();
        let original = c.seal(IN,0,&[8;16],b"hello").unwrap();
        for n in [0,8,24,original.len()-1] {
            let mut other = original.clone();
            other[n] ^= 1;
            assert!(c.receive(&other).is_none());
        }
        let other = c.send(b"hello").unwrap();
        assert!(c.receive(&other).is_none());
        let next = c.seal(IN,1,&[9;16],b"one").unwrap();
        assert!(c.receive(&next).is_none());
        for size in 0..original.len() { assert!(c.receive(&original[..size]).is_none()) }
        assert!(c.receive(&original).unwrap().as_slice() == b"hello");
        assert!(c.receive(&original).is_none());
        assert!(c.receive(&next).unwrap().as_slice() == b"one");
        assert!(c.rx == 2 && c.tx == 1);
    }
}
