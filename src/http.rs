//! One request at a time a thread, over the system's own libcurl as the player's films are read (`read-ahead`): https with the
//! television's own roots, compressed answers, and a connection that stays open for the thread's next request.
use read_ahead::{curl, raw, same_origin, Curl, HOPS};
use std::ffi::{c_char, c_int, c_long, c_void, CString};
use std::cell::RefCell;
use std::time::{Duration, Instant};

// SiloUserAgentTest: no installation details follow a redirect off-server.
const PRODUCT: &str = include_str!("../brand/name");
// The version file is a text line. Its line ending must never enter HTTP.
static AGENT: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
    let version = include_str!("../brand/version").trim();
    format!("{PRODUCT}/{version} (LG webOS TV)")
});
/// No answer of Silo's and no picture comes near it.
const MOST: usize = 32 << 20;

const POSTFIELDS: c_int = 10015;
const POSTFIELDSIZE: c_int = 60;
const CUSTOMREQUEST: c_int = 10036;
const ACCEPT_ENCODING: c_int = 10102;
const LOW_SPEED_LIMIT: c_int = 19;
const LOW_SPEED_TIME: c_int = 20;
const NOBODY: c_int = 44;
const FRESH_CONNECT: c_int = 74;
const TIMEOUT_MS: c_int = 155;
const TOO_SLOW: c_int = 28;
const RESPONSE_CODE: c_int = 0x20_0002;

pub struct Answer {
    pub status: u16,
    pub heads: Vec<(String, String)>,
    pub body: Vec<u8>,
}

struct Line { curl: &'static Curl, easy: *mut c_void }
impl Drop for Line { fn drop(&mut self) { unsafe { (self.curl.easy_cleanup)(self.easy) } } }
thread_local! { static LINE: RefCell<Option<Line>> = const { RefCell::new(None) }; }

/// Loads libcurl. Once, before any thread asks: its own start isn't safe on two at a time.
pub fn ready() -> bool { curl().is_some() }

unsafe extern "C" fn take(data: *const u8, size: usize, count: usize, into: *mut Vec<u8>) -> usize {
    let (into, n) = (&mut *into, size * count);
    if into.len() + n > MOST { return 0 }
    into.extend_from_slice(std::slice::from_raw_parts(data, n));
    n
}

unsafe extern "C" fn count(_: *const u8, size: usize, count: usize, into: *mut usize) -> usize { *into += size * count; size * count }

// A renewal already on the wire can become a reconnect. Bound the three
// planning requests, including any same-origin capabilities redirects, even
// when a peer sends just enough bytes to defeat the low-speed test.
pub(crate) const PLAN_TIMEOUT_MS: u64 = 10_000;

fn playback_path(url: &str) -> Option<&str> {
    let path = url.split(['?', '#']).next()?;
    Some(path.rsplit_once("/api/v2/playback/")?.1)
}

fn planning(method: &str, url: &str) -> bool {
    let Some(tail) = playback_path(url) else { return false };
    match method {
        "GET" => tail == "capabilities",
        "POST" => tail == "start" || tail.strip_suffix("/replan").is_some_and(|s| !s.is_empty() && !s.contains('/')),
        _ => false,
    }
}

fn theme_api(method: &str, url: &str) -> bool {
    let Some((_, route)) = url.split('?').next().and_then(|path| path.rsplit_once("/api/v2/catalog/"))
        else { return false };
    match method {
        "GET" => route == "themes/capabilities",
        "POST" => route.starts_with("items/") && route.contains("/themes/") && route.ends_with("/playback"),
        _ => false,
    }
}

/// `heads`: "name: value" lines. "COUNT" is a GET that keeps nothing: the body is how many bytes came in ten seconds at most. `None`: no whole answer. Never says an address or a header.
pub fn ask(method: &str, url: &str, heads: &str, body: &str) -> Option<Answer> {
    if !(url.starts_with("https://") || url.starts_with("http://")) { return None }
    LINE.with(|line| {
        let mut line = line.borrow_mut();
        if line.is_none() {
            let curl = curl()?;
            let easy = unsafe { (curl.easy_init)() };
            if easy.is_null() { return None }
            *line = Some(Line { curl, easy });
        }
        let Line { curl, easy } = line.as_ref()?;
        let mut to = url.to_string();
        let api = url.split('?').next()?.contains("/api/v2/") && method != "COUNT" && !heads.is_empty();
        let deadline = (planning(method, url) || theme_api(method, url)).then(|| Instant::now() + Duration::from_millis(PLAN_TIMEOUT_MS));
        let mut trusted = true;
        for _ in 0..=HOPS {
            // Do not accept another origin's JSON as the server's reply. A
            // media probe may redirect to a signed URL but cannot regain
            // credentials even if that node redirects back to this origin.
            trusted &= same_origin(url, &to);
            if api && !trusted { return None }
            let agent = if trusted { AGENT.as_str() } else { PRODUCT };
            let timeout = match deadline {
                // Zero disables libcurl's timeout, so never round a remaining fraction down to zero.
                Some(end) => Some(end.checked_duration_since(Instant::now())?.as_millis().max(1) as c_long),
                None => None,
            };
            let (answer, next) = unsafe { once(curl, *easy, method, &to, if trusted { heads } else { "" }, body, agent, timeout, None)? };
            match next { Some(next) if matches!(method, "GET" | "COUNT") => to = next, _ => return Some(answer) }
        }
        None
    })
}

/// Fetch a private theme without account headers, persistence or redirects.
#[cfg(feature = "player")]
pub(crate) fn theme_audio(url: &str, cancelled: &std::sync::atomic::AtomicBool) -> Option<Vec<u8>> {
    use std::sync::atomic::Ordering;
    if cancelled.load(Ordering::Acquire) { return None }
    let curl = curl()?;
    let easy = unsafe { (curl.easy_init)() };
    if easy.is_null() { return None }
    let line = Line { curl, easy };
    let (answer, _) = unsafe {
        once(line.curl, line.easy, "GET", url, "", "", PRODUCT, Some(12_000), Some(cancelled))
    }?;
    if answer.status != 200 || answer.body.is_empty() || cancelled.load(Ordering::Acquire)
        || !answer.heads.iter().any(|(key, value)| key == "content-type" && value == "audio/mpeg") {
        return None;
    }
    Some(answer.body)
}

const THEME_BYTES: usize = 8 * 1024 * 1024;

unsafe extern "C" fn take_theme(data: *const u8, size: usize, count: usize, into: *mut Vec<u8>) -> usize {
    let Some(n) = size.checked_mul(count) else { return 0 };
    if n > THEME_BYTES.saturating_sub((*into).len()) {
        return 0;
    }
    take(data, size, count, into)
}

unsafe extern "C" fn cancel_theme(ptr: *const std::sync::atomic::AtomicBool,
    _: i64, downloaded: i64, _: i64, _: i64) -> c_int {
    c_int::from((*ptr).load(std::sync::atomic::Ordering::Acquire) || downloaded > THEME_BYTES as i64)
}

unsafe fn once(curl: &Curl, easy: *mut c_void, method: &str, url: &str, heads: &str, body: &str, user_agent: &str, timeout: Option<c_long>, theme_cancel: Option<&std::sync::atomic::AtomicBool>) -> Option<(Answer, Option<String>)> {
    let set = curl.setopt;
    (curl.easy_reset)(easy); // keeps its open connections
    let unused = curl.prepare(easy, &read_ahead::Request { url, user_agent, ca_file: None, headers: &[] });
    let mut list = (curl.slist_append)(std::ptr::null_mut(), c"Expect:".as_ptr());
    for head in heads.lines().filter(|h| !h.is_empty()) {
        if let Ok(head) = CString::new(head) { list = (curl.slist_append)(list, head.as_ptr()) }
    }
    set(easy, raw::HTTPHEADER, list);
    set(easy, ACCEPT_ENCODING, c"".as_ptr()); // all it can read
    // Nothing for 30 s is a dead line; a slow answer may take its time.
    set(easy, LOW_SPEED_LIMIT, 1 as c_long);
    set(easy, LOW_SPEED_TIME, 30 as c_long);
    if let Some(ms) = timeout { set(easy, TIMEOUT_MS, ms); }
    // libcurl can replay a write when a reused socket closes without a reply.
    // Keep retries under the playback controller. A subtitle job can
    // spend quota or cancel someone else's work even if its reply is lost.
    let stop = method == "DELETE" && playback_path(url).is_some_and(|s| !s.is_empty() && !s.contains('/'));
    let job = url.split(['?', '#']).next().is_some_and(|s| s.contains("/api/v2/subtitles/ai/"));
    // A lost response must never repeat an account or device change.
    let device_write = matches!(method, "PATCH" | "DELETE") && url.split(['?', '#']).next()
        .is_some_and(|s| s.contains("/api/v2/devices/") || s.contains("/api/v2/auth/sessions/"));
    let trust_write = url.split(['?', '#']).next().and_then(|s| s.rsplit_once("/api/v2/"))
        .is_some_and(|(_, route)| match method {
            "POST" => matches!(route, "auth/login" | "auth/refresh" | "auth/device/poll" | "profiles")
                || (route.starts_with("profiles/") && route.ends_with("/verify-pin"))
                || (route.starts_with("auth/network/") && route.ends_with("/sign-in")),
            "PATCH" => route.starts_with("profiles/"),
            _ => false,
        });
    let collection_write = method == "PATCH" && url.split(['?', '#']).next()
        .and_then(|s| s.rsplit_once("/api/v2/"))
        .and_then(|(_, path)| path.strip_prefix("collections/"))
        .is_some_and(|id| !id.is_empty() && !id.contains('/'));
    if stop || device_write || trust_write || collection_write || (method == "POST" && (timeout.is_some() || job)) {
        set(easy, FRESH_CONNECT, 1 as c_long);
    }
    let counting = method == "COUNT";
    let method = if counting { "GET" } else { method };
    let how = CString::new(method).ok()?;
    if method == "HEAD" { set(easy, NOBODY, 1 as c_long); }
    if !body.is_empty() || !matches!(method, "GET" | "HEAD") {
        set(easy, POSTFIELDSIZE, body.len() as c_long);
        set(easy, POSTFIELDS, body.as_ptr() as *const c_char);
    }
    if method != "HEAD" { set(easy, CUSTOMREQUEST, how.as_ptr()); }
    if let Some(cancelled) = theme_cancel {
        const NOPROGRESS: c_int = 43;
        const XFERINFODATA: c_int = 10057;
        const XFERINFOFUNCTION: c_int = 20219;
        set(easy, XFERINFODATA, cancelled as *const _);
        let progress = cancel_theme as unsafe extern "C" fn(*const _, i64, i64, i64, i64) -> c_int;
        set(easy, XFERINFOFUNCTION, progress);
        set(easy, NOPROGRESS, 0 as c_long);
    }
    let (mut top, mut got) = (Vec::<u8>::new(), Vec::<u8>::new());
    let taker = take as unsafe extern "C" fn(*const u8, usize, usize, *mut Vec<u8>) -> usize;
    let writer = if theme_cancel.is_some() { take_theme } else { taker };
    set(easy, raw::WRITEFUNCTION, writer);
    set(easy, raw::WRITEDATA, &mut got as *mut Vec<u8>);
    let mut many = 0usize;
    if counting {
        let counter = count as unsafe extern "C" fn(*const u8, usize, usize, *mut usize) -> usize;
        set(easy, raw::WRITEFUNCTION, counter);
        set(easy, raw::WRITEDATA, &mut many as *mut usize);
        set(easy, TIMEOUT_MS, 10_000 as c_long);
    }
    set(easy, raw::HEADERFUNCTION, taker);
    set(easy, raw::HEADERDATA, &mut top as *mut Vec<u8>);
    let mut rc = (curl.easy_perform)(easy);
    if counting { if rc == TOO_SLOW && many > 0 { rc = 0 } got = many.to_string().into_bytes() }
    let mut status: c_long = 0;
    (curl.getinfo)(easy, RESPONSE_CODE, &mut status as *mut c_long);
    let next = if rc == 0 && theme_cancel.is_none() { curl.redirect(easy, url) } else { None };
    // The handle outlives what it points to here.
    (curl.easy_reset)(easy);
    (curl.slist_free)(list);
    (curl.slist_free)(unused);
    if rc != 0 {
        if theme_cancel.is_none() { crate::say(&format!("http: no whole answer, curl {rc}")); }
        return None;
    }
    Some((Answer { status: status as u16, heads: last_heads(&top), body: got }, next))
}

/// The headers of the last answer in `top`, which can begin with a proxy's or a "100 Continue".
fn last_heads(top: &[u8]) -> Vec<(String, String)> {
    let top = String::from_utf8_lossy(top);
    let from = top.rfind("\nHTTP/").map_or(0, |i| i + 1);
    top[from..].lines().filter_map(|l| l.split_once(':')).map(|(k, v)| (k.trim().to_lowercase(), v.trim().to_string())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    #[test]
    fn only_the_last_answers_headers_count() {
        let got = last_heads(b"HTTP/1.1 100 Continue\r\nx: 1\r\n\r\nHTTP/1.1 200 OK\r\nContent-Type: a: b\r\n\r\n");
        assert_eq!(got, [("content-type".to_string(), "a: b".to_string())]);
    }

    #[cfg(feature = "player")]
    #[test]
    fn theme_transfer_keeps_requests_anonymous_and_does_not_follow_redirects() {
        let cancelled = std::sync::atomic::AtomicBool::new(false);
        let (port, seen) = server(vec![String::from("HTTP/1.1 302 Found\r\nLocation: /retired\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")]);
        assert!(theme_audio(&format!("http://127.0.0.1:{port}/theme?token=synthetic"), &cancelled).is_none());
        let requests = seen.join().unwrap();
        assert_eq!(requests.len(), 1);
        let wire = requests[0].to_ascii_lowercase();
        assert!(wire.contains("get /theme?token=synthetic"));
        for header in ["authorization:", "x-profile-id:", "x-profile-token:", "cookie:"] {
            assert!(!wire.contains(header));
        }
    }

    /// Answers each connection's requests with `answers`, one after the other, and gives what was asked.
    fn server(answers: Vec<String>) -> (u16, std::thread::JoinHandle<Vec<String>>) {
        let door = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = door.local_addr().unwrap().port();
        (port, std::thread::spawn(move || {
            let (mut line, mut seen) = (door.accept().unwrap().0, Vec::new());
            for answer in answers {
                let (mut text, mut b) = (Vec::new(), [0; 4096]);
                loop {
                    let n = line.read(&mut b).unwrap();
                    text.extend_from_slice(&b[..n]);
                    let s = String::from_utf8_lossy(&text);
                    let Some(end) = s.find("\r\n\r\n") else { continue };
                    let length = s.to_lowercase().lines().find_map(|l| l.strip_prefix("content-length: ").and_then(|v| v.parse::<usize>().ok())).unwrap_or(0);
                    if text.len() >= end + 4 + length { break }
                }
                seen.push(String::from_utf8(text).unwrap());
                line.write_all(answer.as_bytes()).unwrap();
            }
            seen
        }))
    }

    #[test]
    fn a_line_is_used_again_and_nothing_of_one_request_is_in_the_next() {
        assert!(ready());
        let (port, asked) = server(vec!["HTTP/1.1 201 Created\r\nContent-Length: 2\r\nX-A: b\r\n\r\nok".into(), "HTTP/1.1 204 No Content\r\n\r\n".into(), "HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n".into()]);
        let at = format!("http://127.0.0.1:{port}");
        let a = ask("POST", &format!("{at}/one"), "Authorization: Bearer x\nContent-Type: application/json", "{\"a\":1}").unwrap();
        assert_eq!((a.status, a.body.as_slice()), (201, &b"ok"[..]));
        assert!(a.heads.contains(&("x-a".into(), "b".into())));
        assert_eq!(ask("DELETE", &format!("{at}/two"), "", "").unwrap().status, 204);
        assert_eq!(ask("GET", &format!("{at}/three"), "", "").unwrap().status, 200);
        let asked = asked.join().unwrap();
        assert!(asked[0].starts_with("POST /one ") && asked[0].contains("Authorization: Bearer x\r\n") && asked[0].ends_with("{\"a\":1}"));
        assert!(asked[1].starts_with("DELETE /two ") && !asked[1].contains("Bearer"));
        assert!(asked[2].starts_with("GET /three ") && !asked[2].to_lowercase().contains("content-length"));
    }

    #[test]
    fn page_requests_send_one_well_formed_user_agent_line() {
        assert!(ready());
        let (port, asked) = server(vec!["HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n".into()]);
        let url = format!("http://127.0.0.1:{port}/api/v2/home/layout");
        assert_eq!(ask("GET", &url, "Accept: application/json", "").unwrap().status, 200);
        let requests = asked.join().unwrap();
        let mut lines = requests[0].split("\r\n").filter(|line| line.starts_with("User-Agent:"));
        let version = include_str!("../brand/version").trim();
        assert_eq!(lines.next().unwrap(), format!("User-Agent: {PRODUCT}/{version} (LG webOS TV)"));
        assert_eq!(lines.next(), None);
    }

    #[test]
    fn only_playback_plan_requests_get_the_total_timeout() {
        let at = |method, tail| planning(method, &format!("https://silo.test/base/api/v2/playback/{tail}"));
        assert!(at("POST", "s1/replan") && at("POST", "start") && at("GET", "capabilities"));
        assert!(!at("POST", "s1/progress") && !at("DELETE", "s1") && !at("GET", "s1/replan"));
        assert!(!at("COUNT", "bandwidth-probe") && !at("POST", "extra/s1/replan"));
        assert!(!planning("GET", "https://silo.test/picture?url=/api/v2/playback/capabilities"));
    }

    #[test]
    fn one_replan_reaches_the_server_when_it_closes_without_replying() {
        one_write("POST", "playback/s1/replan");
    }

    #[test]
    fn one_stop_reaches_the_server_when_it_closes_without_replying() {
        one_write("DELETE", "playback/s1");
    }

    #[test]
    fn lost_job_receipt_never_replays_a_charge_or_a_cancellation() {
        one_write("POST", "subtitles/ai/translate");
        one_write("POST", "subtitles/ai/jobs/9007199254740995/cancel");
    }

    #[test]
    fn lost_device_change_receipts_do_not_repeat_writes() {
        one_write("PATCH", "devices/fixture");
        one_write("DELETE", "devices/fixture/settings");
        one_write("DELETE", "devices/fixture");
        one_write("DELETE", "auth/sessions/fixture");
    }

    #[test]
    fn lost_replies_never_repeat_network_login_or_profile_edits() {
        one_write("POST", "auth/network/5/sign-in");
        one_write("PATCH", "profiles/two");
    }

    #[test]
    fn lost_replies_never_repeat_login_refresh_or_profile_creation() {
        for route in ["auth/login", "auth/refresh", "auth/device/poll", "profiles"] { one_write("POST", route); }
    }

    #[test]
    fn trust_followup_profile_pin_uses_a_fresh_connection_once() {
        one_write("POST","profiles/child%20or%20adult/verify-pin");
    }

    #[test]
    fn curl_only_sends_a_collection_patch_once_when_the_reply_is_lost() {
        one_write("PATCH", "collections/fixture");
    }

    fn one_write(method: &'static str, path: &'static str) {
        use std::io::{BufRead, BufReader};
        use std::net::{TcpListener, TcpStream};
        use std::thread;

        fn request(line: &mut BufReader<TcpStream>) -> String {
            let mut first = String::new();
            if line.read_line(&mut first).unwrap() == 0 { return first }
            let mut header = String::new();
            while line.read_line(&mut header).unwrap() > 0 && header != "\r\n" { header.clear() }
            if !first.starts_with("GET ") {
                let mut body = [0; 2];
                line.read_exact(&mut body).unwrap();
                assert_eq!(&body, b"{}");
            }
            first
        }

        assert!(ready());
        let door = TcpListener::bind("127.0.0.1:0").unwrap();
        let at = format!("http://{}/api/v2", door.local_addr().unwrap());
        let client = thread::spawn(move || {
            assert_eq!(ask("GET", &format!("{at}/playback/capabilities"), "", "").unwrap().status, 204);
            assert!(ask(method, &format!("{at}/{path}"), "", "{}").is_none());
        });
        let mut warm = BufReader::new(door.accept().unwrap().0);
        assert!(request(&mut warm).starts_with("GET "));
        warm.get_mut().write_all(b"HTTP/1.1 204 No Content\r\n\r\n").unwrap();
        // Drain the reused connection independently. The client's thread exit
        // closes it if unused. Drop either write without sending any response.
        let reused = thread::spawn(move || request(&mut warm));
        door.set_nonblocking(true).unwrap();
        let fresh = loop {
            match door.accept() {
                Ok((line, _)) => {
                    line.set_nonblocking(false).unwrap();
                    break request(&mut BufReader::new(line))
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && !client.is_finished() =>
                    thread::sleep(Duration::from_millis(1)),
                Err(e) => panic!("missing fresh {method}: {e}"),
            }
        };
        client.join().unwrap();
        assert!(fresh.starts_with(&format!("{method} /api/v2/{path} ")));
        assert_eq!(reused.join().unwrap(), "");
    }

    #[test]
    fn trickling_replan_has_a_total_deadline() {
        assert!(ready());
        let door = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = door.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let mut line = door.accept().unwrap().0;
            let mut request = [0; 4096];
            assert!(line.read(&mut request).unwrap() > 0);
            line.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 48\r\n\r\n").unwrap();
            // Always above the one byte/s low-speed threshold. Without
            // an absolute deadline this completes successfully after 11.75 s.
            for _ in 0..48 {
                if line.write_all(b"x").is_err() { break }
                std::thread::sleep(std::time::Duration::from_millis(250));
            }
        });
        let at = std::time::Instant::now();
        let reply = ask("POST", &format!("http://127.0.0.1:{port}/base/api/v2/playback/s1/replan"), "Accept: application/json", "{}");
        let elapsed = at.elapsed();
        server.join().unwrap();
        assert!(reply.is_none(), "a trickle kept the request alive for {elapsed:?}");
        assert!(elapsed.as_secs() >= 9 && elapsed.as_secs() < 12, "{elapsed:?}");
    }

    #[test]
    fn a_counted_answer_is_its_length() {
        let (port, asked) = server(vec![format!("HTTP/1.1 200 OK\r\nContent-Length: 70000\r\n\r\n{}", "x".repeat(70000))]);
        assert_eq!(ask("COUNT", &format!("http://127.0.0.1:{port}/p"), "", "").unwrap().body, b"70000");
        assert!(asked.join().unwrap()[0].starts_with("GET /p "));
    }

    #[test]
    fn a_different_port_cannot_supply_a_json_reply() {
        let (there, second) = server(vec!["HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}".into()]);
        let (here, first) = server(vec![format!("HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:{there}/b\r\nContent-Length: 0\r\n\r\n")]);
        let path = format!("http://127.0.0.1:{here}/base/api/v2/catalog");
        assert!(ask("GET", &path, "Accept: application/json", "").is_none());
        assert_eq!(first.join().unwrap().len(), 1);
        // Verify the second server was reachable and received only our control.
        ask("GET", &format!("http://127.0.0.1:{there}/control"), "", "").unwrap();
        assert!(second.join().unwrap()[0].starts_with("GET /control "));
    }

    #[test]
    fn a_sign_in_stays_with_its_server_when_it_points_elsewhere() {
        let (there, asked) = server(vec!["HTTP/1.1 200 OK\r\nContent-Length: 1\r\n\r\ny".into()]);
        let (here, _first) = server(vec![format!("HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:{there}/b\r\nContent-Length: 0\r\n\r\n")]);
        assert_eq!(ask("GET", &format!("http://127.0.0.1:{here}/a"), "Authorization: Bearer x", "").unwrap().body, b"y");
        let redirected = asked.join().unwrap();
        assert!(!redirected[0].contains("Bearer") && !redirected[0].contains("LG webOS"));
        assert!(redirected[0].contains(PRODUCT));
        assert!(ask("GET", "file:///etc/passwd", "", "").is_none());
    }
}
