//! The few libcurl calls used, loaded from whatever the system ships. Everything here exists in
//! libcurl 7.28 and later, so the C1's own copy (7.61, OpenSSL 1.1.1) will do.
use std::ffi::{c_char, c_int, c_long, c_void, CStr, CString};
use std::sync::OnceLock;

extern "C" {
    fn dlopen(name: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(lib: *mut c_void, name: *const c_char) -> *mut c_void;
}

#[repr(C)]
pub struct WaitFd {
    pub fd: c_int,
    pub events: i16,
    pub revents: i16,
}
/// `data` is a union of a pointer and a CURLcode.
#[repr(C)]
pub struct Msg {
    pub msg: c_int,
    pub easy: *mut c_void,
    pub data: *mut c_void,
}

pub struct Curl {
    pub easy_init: unsafe extern "C" fn() -> *mut c_void,
    pub setopt: unsafe extern "C" fn(*mut c_void, c_int, ...) -> c_int,
    pub getinfo: unsafe extern "C" fn(*mut c_void, c_int, ...) -> c_int,
    pub easy_reset: unsafe extern "C" fn(*mut c_void),
    pub easy_cleanup: unsafe extern "C" fn(*mut c_void),
    pub easy_perform: unsafe extern "C" fn(*mut c_void) -> c_int,
    pub slist_append: unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void,
    pub slist_free: unsafe extern "C" fn(*mut c_void),
    pub multi_init: unsafe extern "C" fn() -> *mut c_void,
    pub multi_add: unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int,
    pub multi_remove: unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int,
    pub multi_perform: unsafe extern "C" fn(*mut c_void, *mut c_int) -> c_int,
    pub multi_wait: unsafe extern "C" fn(*mut c_void, *mut WaitFd, u32, c_int, *mut c_int) -> c_int,
    pub multi_info: unsafe extern "C" fn(*mut c_void, *mut c_int) -> *mut Msg,
    pub multi_cleanup: unsafe extern "C" fn(*mut c_void) -> c_int,
    pub version: String,
}

pub const WRITEDATA: c_int = 10001;
pub const URL: c_int = 10002;
pub const RANGE: c_int = 10007;
pub const WRITEFUNCTION: c_int = 20011;
pub const USERAGENT: c_int = 10018;
pub const HTTPHEADER: c_int = 10023;
pub const HEADERDATA: c_int = 10029;
pub const CAINFO: c_int = 10065;
pub const CONNECTTIMEOUT: c_int = 78;
pub const HEADERFUNCTION: c_int = 20079;
pub const HTTP_VERSION: c_int = 84;
pub const BUFFERSIZE: c_int = 98;
pub const NOSIGNAL: c_int = 99;
pub const TCP_NODELAY: c_int = 121;
pub const INFO_REDIRECT_URL: c_int = 0x100000 + 31;

static CURL: OnceLock<Option<Curl>> = OnceLock::new();

pub fn curl() -> Option<&'static Curl> {
    CURL.get_or_init(|| unsafe { load() }).as_ref()
}

unsafe fn load() -> Option<Curl> {
    let lib = [c"libcurl.so.5", c"libcurl.so.4", c"libcurl.4.dylib"]
        .iter()
        .map(|n| dlopen(n.as_ptr(), 2))
        .find(|p| !p.is_null())?;
    macro_rules! sym {
        ($n:literal) => {{
            let p = dlsym(lib, $n.as_ptr());
            if p.is_null() {
                return None;
            }
            std::mem::transmute(p)
        }};
    }
    let global_init: unsafe extern "C" fn(c_long) -> c_int = sym!(c"curl_global_init");
    if global_init(3) != 0 {
        return None;
    }
    let version: unsafe extern "C" fn() -> *const c_char = sym!(c"curl_version");
    Some(Curl {
        easy_init: sym!(c"curl_easy_init"),
        setopt: sym!(c"curl_easy_setopt"),
        getinfo: sym!(c"curl_easy_getinfo"),
        easy_reset: sym!(c"curl_easy_reset"),
        easy_cleanup: sym!(c"curl_easy_cleanup"),
        easy_perform: sym!(c"curl_easy_perform"),
        slist_append: sym!(c"curl_slist_append"),
        slist_free: sym!(c"curl_slist_free_all"),
        multi_init: sym!(c"curl_multi_init"),
        multi_add: sym!(c"curl_multi_add_handle"),
        multi_remove: sym!(c"curl_multi_remove_handle"),
        multi_perform: sym!(c"curl_multi_perform"),
        multi_wait: sym!(c"curl_multi_wait"),
        multi_info: sym!(c"curl_multi_info_read"),
        multi_cleanup: sym!(c"curl_multi_cleanup"),
        version: CStr::from_ptr(version()).to_string_lossy().into_owned(),
    })
}

/// How many redirects are followed.
pub const HOPS: usize = 5;

/// Scheme, host and port, in one spelling. Anything odd is not an origin, and so never the same as another.
fn origin(url: &str) -> Option<(String, String)> {
    let (scheme, rest) = url.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    let port = match scheme.as_str() { "https" => ":443", "http" => ":80", _ => return None };
    let host = rest.split(['/', '?', '#']).next()?.to_ascii_lowercase();
    if host.is_empty() || host.contains(['@', '\\']) {
        return None;
    }
    Some((scheme, host.strip_suffix(port).unwrap_or(&host).into()))
}

/// Whether `url` may be sent what was meant for `home`: a login goes to the server it belongs to,
/// never to where that server points.
pub fn same_origin(home: &str, url: &str) -> bool {
    origin(home).is_some_and(|o| origin(url) == Some(o))
}

/// Options shared by every request.
pub struct Request<'a> {
    pub url: &'a str,
    pub user_agent: &'a str,
    pub ca_file: Option<&'a str>,
    /// Sent to `url` as they are. Redirects aren't followed: see [`Curl::redirect`].
    pub headers: &'a [String],
}

impl Curl {
    /// Where the answer just received points, if it is a redirect that may be followed. curl isn't
    /// left to do it: it would take the headers along. A secure address never leads to a plain one.
    pub unsafe fn redirect(&self, e: *mut c_void, from: &str) -> Option<String> {
        let mut p: *const c_char = std::ptr::null();
        if (self.getinfo)(e, INFO_REDIRECT_URL, &mut p as *mut *const c_char) != 0 || p.is_null() {
            return None;
        }
        let to = CStr::from_ptr(p).to_str().ok()?.to_string();
        let plain = origin(&to)?.0 == "http";
        (!plain || origin(from)?.0 == "http").then_some(to)
    }

    /// Applies the common options and returns the header list, to free after the transfer.
    pub unsafe fn prepare(&self, e: *mut c_void, r: &Request) -> *mut c_void {
        let set = self.setopt;
        let s = |v: &str| CString::new(v).unwrap_or_default();
        set(e, URL, s(r.url).as_ptr());
        set(e, USERAGENT, s(r.user_agent).as_ptr());
        if let Some(ca) = r.ca_file {
            set(e, CAINFO, s(ca).as_ptr());
        }
        set(e, NOSIGNAL, 1 as c_long);
        set(e, TCP_NODELAY, 1 as c_long);
        // HTTP/2 would put every request on one connection, which defeats the point.
        set(e, HTTP_VERSION, 2 as c_long);
        set(e, CONNECTTIMEOUT, 10 as c_long);
        set(e, BUFFERSIZE, 262_144 as c_long);
        let mut list = (self.slist_append)(std::ptr::null_mut(), c"Accept-Encoding: identity".as_ptr());
        for h in r.headers {
            list = (self.slist_append)(list, s(h).as_ptr());
        }
        set(e, HTTPHEADER, list);
        list
    }
}

#[cfg(test)]
mod tests {
    use super::same_origin;

    #[test]
    fn a_login_stays_with_its_server() {
        let home = "https://films.test/a?b";
        for same in ["https://films.test/c", "HTTPS://Films.Test:443?x", "https://films.test"] {
            assert!(same_origin(home, same), "{same}");
        }
        for other in ["http://films.test/a", "https://films.test:8443/a", "https://cdn.films.test/a", "https://films.test.evil/a",
            "https://films.test@evil/a", "https://films.test\\@evil/a", "ftp://films.test/a", "films.test", ""] {
            assert!(!same_origin(home, other), "{other}");
        }
        assert!(!same_origin("odd", "odd"));
    }
}
