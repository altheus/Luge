//! A connection owned by the pages. The player's network is sealed in this app.
//! No HTTP request, redirect, or proxy credentials. Only the subsequent upgrade
//! knows the ticket. libcurl verifies the peer against the system trust store.
use plx_net::net::{connect_only::{Io, OpenError}, Tls};
use read_ahead::{curl, raw, Curl};
use std::ffi::{c_int, c_long, c_void, CString};
use std::sync::OnceLock;

// Optional functions on the very library that created the easy handle. The
// ordinary reader owns that handle to libcurl for the lifetime of the process.
type SendFn = unsafe extern "C" fn(*mut c_void, *const c_void, usize, *mut usize) -> c_int;
type RecvFn = unsafe extern "C" fn(*mut c_void, *mut c_void, usize, *mut usize) -> c_int;
fn operations(curl: &Curl) -> Option<(SendFn, RecvFn)> {
    static OPS: OnceLock<Option<(SendFn, RecvFn)>> = OnceLock::new();
    *OPS.get_or_init(|| unsafe {
        let mut info: libc::Dl_info = std::mem::zeroed();
        if libc::dladdr(curl.easy_init as *const c_void, &mut info) == 0 || info.dli_fname.is_null() { return None }
        let lib = libc::dlopen(info.dli_fname, libc::RTLD_NOW | libc::RTLD_NOLOAD);
        if lib.is_null() { return None }
        let send = libc::dlsym(lib, c"curl_easy_send".as_ptr());
        let recv = libc::dlsym(lib, c"curl_easy_recv".as_ptr());
        libc::dlclose(lib);
        if send.is_null() || recv.is_null() { return None }
        Some((std::mem::transmute::<*mut c_void, SendFn>(send), std::mem::transmute::<*mut c_void, RecvFn>(recv)))
    })
}

const CONNECT_ONLY: c_int = 141;
const SSL_VERIFY_PEER: c_int = 64;
const SSL_VERIFY_HOST: c_int = 81;
const PROTOCOLS: c_int = 181;
const ACTIVE_SOCKET: c_int = 0x50_0000 + 44;
const AGAIN: c_int = 81;
const PROXY: c_int = 10004;

pub struct Stream {
    curl: &'static Curl,
    easy: *mut c_void,
    socket: c_int,
    send: SendFn,
    recv: RecvFn,
}

impl Drop for Stream {
    fn drop(&mut self) { unsafe { (self.curl.easy_cleanup)(self.easy) } }
}

pub fn connect(_: &plx_base::task::OffFrame, authority: &str, tls: Option<Tls<'_>>) -> Result<Stream, OpenError> {
    let (scheme, protocols) = match tls {
        Some(Tls::Ca) => ("https", 2),
        None => ("http", 1),
        _ => return Err(OpenError::Refused("trust")),
    };
    let url = CString::new(format!("{scheme}://{authority}/")).map_err(|_| OpenError::Address)?;
    let curl = curl().ok_or(OpenError::Unavailable)?;
    let (send, recv) = operations(curl).ok_or(OpenError::Unavailable)?;
    // This handle never leaves its worker. No pointers to caller data outlive the call.
    unsafe {
        let easy = (curl.easy_init)();
        if easy.is_null() { return Err(OpenError::Unavailable) }
        let mut stream = Stream { curl, easy, socket: -1, send, recv };
        for (option, value) in [(CONNECT_ONLY, 1), (PROTOCOLS, protocols), (SSL_VERIFY_PEER, 1), (SSL_VERIFY_HOST, 2),
                                (raw::HTTP_VERSION, 2), (raw::NOSIGNAL, 1), (raw::CONNECTTIMEOUT, 10)] {
            if (curl.setopt)(easy, option, value as c_long) != 0 { return Err(OpenError::Refused("socket options")) }
        }
        if (curl.setopt)(easy, PROXY, c"".as_ptr()) != 0 || (curl.setopt)(easy, raw::URL, url.as_ptr()) != 0 { return Err(OpenError::Address) }
        let rc = (curl.easy_perform)(easy);
        if rc != 0 { return Err(OpenError::Connect { rc, why: None }) }
        if (curl.getinfo)(easy, ACTIVE_SOCKET, &mut stream.socket as *mut c_int) != 0 || stream.socket < 0 { return Err(OpenError::NoSocket) }
        Ok(stream)
    }
}

impl plx_net::ws::Stream for Stream {
    fn fd(&self) -> c_int { self.socket }
    fn send(&mut self, data: &[u8]) -> Io {
        let mut n = 0;
        match unsafe { (self.send)(self.easy, data.as_ptr().cast(), data.len(), &mut n) } {
            0 if n > 0 => Io::Moved(n),
            0 | AGAIN => Io::Again,
            rc => Io::Failed(rc),
        }
    }
    fn recv(&mut self, data: &mut [u8]) -> Io {
        let mut n = 0;
        match unsafe { (self.recv)(self.easy, data.as_mut_ptr().cast(), data.len(), &mut n) } {
            0 if n > 0 => Io::Moved(n),
            0 => Io::Closed,
            AGAIN => Io::Again,
            rc => Io::Failed(rc),
        }
    }
}
