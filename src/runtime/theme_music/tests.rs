use super::*;
use crate::runtime::{client::fixture::{viewer, Fixture, HOME}, Work};

fn expires(now: OffsetDateTime) -> String {
    let end = now + time::Duration::minutes(2);
    format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        end.year(), u8::from(end.month()), end.day(), end.hour(), end.minute(), end.second())
}

#[test]
fn signed_theme_grants_reject_expiry_unsafe_links_and_unsupported_audio() {
    let now = OffsetDateTime::now_utc();
    let audio_path = "/api/v2/catalog/items/movie/themes/1/audio";
    let path = format!("{audio_path}?token=synthetic");
    let good = |url: &str| json!({"url":url,"delivery":"original","content_type":"audio/mpeg",
        "expires_at":expires(now)});
    assert!(Grant::read(&good(&path), HOME, audio_path, Delivery::Local, now).is_some());
    for url in ["//other.test/x?token=synthetic", "file:///tmp/theme",
        "https://silo.test:8443@other.test/a?token=synthetic", "http://other.test/x?token=synthetic",
        "https://other.test/a?token=synthetic#x", "https://other.test/a",
        "https://other.test/a?token=synthetic\\x"] {
        assert!(Grant::read(&good(url), HOME, audio_path, Delivery::Routed, now).is_none());
    }
    assert!(Grant::read(&good("/api/v2/catalog/items/other/themes/1/audio?token=synthetic"), HOME, audio_path, Delivery::Local, now).is_none());
    let proxy = good("https://proxy.test/stream/theme/synthetic");
    assert!(Grant::read(&proxy, HOME, audio_path, Delivery::Local, now).is_none());
    assert!(Grant::read(&proxy, HOME, audio_path, Delivery::Routed, now).is_some());
    let mut invalid = good(&path);
    invalid["delivery"] = json!("converted");
    assert!(Grant::read(&invalid, HOME, audio_path, Delivery::Local, now).is_none());
    invalid["delivery"] = json!("original");
    invalid["content_type"] = json!("audio/mp4");
    assert!(Grant::read(&invalid, HOME, audio_path, Delivery::Local, now).is_none());
    assert!(Grant::read(&good(&path), HOME, audio_path, Delivery::Local, now + time::Duration::minutes(2)).is_none());
}

#[test]
fn only_a_confirmed_available_theme_capability_is_accepted() {
    for data in [json!({}), json!({"state":"available","allowed":false,"delivery":"routed"}),
        json!({"state":"available","allowed":"true","delivery":"routed"}),
        json!({"state":"unavailable","allowed":true,"delivery":"routed"}),
        json!({"state":"available","allowed":true,"delivery":"unsupported"})] {
        assert!(Delivery::read(&data).is_none());
    }
    assert!(matches!(Delivery::read(&json!({"state":"available","allowed":true,"delivery":"routed"})), Some(Delivery::Routed)));
}

fn take_request(f: &Fixture, verb: &str, path: &str) -> u64 {
    let (id, work) = f.fetch();
    let Work::Fetch { method, url, heads, body } = work else { unreachable!() };
    assert_eq!(method, verb);
    assert!(url.contains(path), "{url}");
    assert!(heads.lines().any(|head| head == "x-profile-id: one"));
    if verb == "POST" {
        assert_eq!(serde_json::from_str::<Value>(&body).unwrap(), json!({
            "accepted_formats":[{"container":"mp3","audio_codec":"mp3"}]
        }));
    }
    id
}

fn start(f: &mut Fixture, ui: &Ui) {
    ui.begin_page("film", "movie");
    let who = ui.session().unwrap();
    ui.set_theme_music(ThemeRequest::new(ui, &who, "movie", "owner", "1"));
    f.tasks.drain();
}

fn prefs(f: &mut Fixture, enabled: bool, repeat: bool) {
    let id = take_request(f, "GET", "/settings/values/effective");
    f.answer(id, 200, json!({"items":[{"key":ENABLED,"value":enabled},{"key":REPEAT,"value":repeat}]}));
}

fn capability(f: &mut Fixture, allowed: bool) {
    let id = take_request(f, "GET", "/catalog/themes/capabilities");
    f.answer(id, 200, json!({"state":"available","allowed":allowed,"delivery":"local_direct_play"}));
}

fn grant(f: &mut Fixture) -> u64 {
    take_request(f, "POST", "/catalog/items/owner/themes/1/playback")
}

fn grant_reply(f: &mut Fixture, id: u64) {
    f.answer(id, 200, json!({"url":"/api/v2/catalog/items/owner/themes/1/audio?token=synthetic",
        "delivery":"original","content_type":"audio/mpeg",
        "expires_at":expires(OffsetDateTime::now_utc())}));
}

fn tick(f: &mut Fixture) {
    let (id, work) = f.io.take().expect("next theme poll");
    assert!(matches!(work, Work::Timer(_)));
    f.io.deliver(id, crate::runtime::Reply::Elapsed);
    f.tasks.drain();
}

fn bind(ui: &Ui) -> Rc<Controller> {
    let c = Controller::new(ui, ThemeAudioSink::stub(), |_| {
        let (tx, rx) = mpsc::sync_channel(1);
        tx.send(Some(Arc::from([0u8; 8]))).unwrap();
        Some(rx)
    }, || true);
    let bound: Rc<dyn ThemeMusic> = c.clone();
    ui.bind_theme_music(&bound);
    c
}

#[test]
fn theme_off_and_denied_do_not_request_audio() {
    let mut f = Fixture::new(viewer());
    let ui = Ui::fixture(&f);
    let c = bind(&ui);
    start(&mut f, &ui);
    prefs(&mut f, false, true);
    assert!(f.io.take().is_none());
    start(&mut f, &ui);
    prefs(&mut f, true, false);
    capability(&mut f, false);
    assert!(f.io.take().is_none());
    assert!(!c.sink.borrow().is_active());
}

#[test]
fn theme_once_stops_and_loop_requests_new_grant() {
    for repeat in [false, true] {
        let mut f = Fixture::new(viewer());
        let ui = Ui::fixture(&f);
        let c = bind(&ui);
        start(&mut f, &ui);
        prefs(&mut f, true, repeat);
        capability(&mut f, true);
        let id = grant(&mut f);
        grant_reply(&mut f, id);
        assert!(c.sink.borrow().is_active());
        c.sink.borrow_mut().step_stub_for_test(8);
        tick(&mut f);
        assert!(!c.sink.borrow().is_active());
        if repeat {
            prefs(&mut f, true, true);
            capability(&mut f, true);
            assert_ne!(grant(&mut f), id);
        } else {
            assert!(f.io.take().is_none());
        }
    }
}

#[test]
fn slow_theme_grants_do_not_restart_after_play_background_home_or_viewer_change() {
    for change in 0..5 {
        let mut f = Fixture::new(viewer());
        let ui = Ui::fixture(&f);
        let c = bind(&ui);
        start(&mut f, &ui);
        prefs(&mut f, true, true);
        capability(&mut f, true);
        let id = grant(&mut f);
        match change {
            0 => ui.set_theme_music(None),
            1 => ui.set_theme_foreground(false),
            2 => ui.begin_page("home", ""),
            3 => ui.forget(),
            4 => ui.begin_page("film", "movie"),
            _ => unreachable!(),
        }
        f.tasks.drain();
        grant_reply(&mut f, id);
        assert!(!c.sink.borrow().is_active());
        assert!(f.io.take().is_none());
    }
}


#[test]
fn active_theme_releases_its_sink_when_play_starts() {
    let mut f = Fixture::new(viewer());
    let ui = Ui::fixture(&f);
    let c = bind(&ui);
    start(&mut f, &ui);
    prefs(&mut f, true, true);
    capability(&mut f, true);
    let id = grant(&mut f);
    grant_reply(&mut f, id);
    assert!(c.sink.borrow().is_active());
    ui.set_theme_music(None);
    assert!(!c.sink.borrow().is_active());
    f.tasks.drain();
}

#[test]
fn background_page_cannot_submit_new_theme_until_foreground() {
    let f = Fixture::new(viewer());
    let ui = Ui::fixture(&f);
    let who = ui.session().unwrap();
    ui.set_theme_foreground(false);
    ui.begin_page("film", "movie");
    assert!(ThemeRequest::new(&ui, &who, "movie", "owner", "1").is_none());
    ui.set_theme_foreground(true);
    assert!(ThemeRequest::new(&ui, &who, "movie", "owner", "1").is_some());
}
