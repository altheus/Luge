//! The core owns one page theme. The worker receives only a signed media
//! grant and cancellation flag. The independent SDL sink owns its device.
use super::{client::{root, Request, Session}, prefs::settings, tasks::Shared,
    ui::{theme::{ThemeMode, ThemeMusic, ThemeRequest}, Ui}};
use plx_shell_sdl::{audio::ThemeAudioSink, SdlFlavor};
use serde_json::{json, Value};
use std::{cell::RefCell, future::{poll_fn, Future}, pin::pin, rc::{Rc, Weak},
    sync::{atomic::{AtomicBool, Ordering}, mpsc, Arc}, task::Poll};
use time::{format_description::well_known::Rfc3339, OffsetDateTime};

const FILM_THEME_CLOSE_LIMIT: std::time::Duration = std::time::Duration::from_millis(500);
const ENABLED: &str = "ui.theme_music_enabled";
const REPEAT: &str = "ui.theme_music_loop";
const CAPS: &str = "/catalog/themes/capabilities";

#[derive(Clone, Copy)]
enum Delivery { Local, Routed }

impl Delivery {
    fn read(value: &Value) -> Option<Self> {
        if value["state"] != "available" || value["allowed"] != true {
            return None;
        }
        match value["delivery"].as_str()? {
            "local_direct_play" => Some(Self::Local),
            "routed" => Some(Self::Routed),
            _ => None,
        }
    }
}

/// A private, ephemeral URL. No Debug implementation or serialisation.
struct Grant {
    url: String,
    expires: OffsetDateTime,
}

impl Grant {
    fn read(value: &Value, server: &str, audio_path: &str, delivery: Delivery, now: OffsetDateTime) -> Option<Self> {
        if value["delivery"] != "original" || value["content_type"] != "audio/mpeg" {
            return None;
        }
        let expires = OffsetDateTime::parse(value["expires_at"].as_str()?, &Rfc3339).ok()?;
        if expires <= now || expires - now > time::Duration::minutes(6) {
            return None;
        }
        let raw = value["url"].as_str()?;
        if raw.len() > 8192 || raw.contains(['#', '\\']) || !raw.bytes().all(|b| b.is_ascii_graphic()) {
            return None;
        }
        let url = if raw.starts_with('/') && !raw.starts_with("//") {
            format!("{}{raw}", root(server).ok()?)
        } else {
            raw.to_owned()
        };
        let (base, query) = url.split_once('?').map_or((url.as_str(), ""), |pair| pair);
        root(base).ok()?;
        let path = base.split_once("://")?.1.split_once('/')?.1;
        if path.split('/').any(|p| matches!(p.to_ascii_lowercase().replace("%2e", ".").as_str(), "." | "..")) {
            return None;
        }
        let local_route = read_ahead::same_origin(server, &url)
            && base.ends_with(audio_path)
            && query.split('&').any(|kv| kv.strip_prefix("token=").is_some_and(|t| !t.is_empty()));
        let proxy_route = matches!(delivery, Delivery::Routed) && url.starts_with("https://")
            && path.strip_prefix("stream/theme/").is_some_and(|token| !token.is_empty()
                && token.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.')))
            && query.is_empty();
        (local_route || proxy_route).then_some(Self { url, expires })
    }

    fn current(&self) -> bool { OffsetDateTime::now_utc() < self.expires }
}

#[derive(Clone, Default)]
struct Cancel {
    ended: Shared<()>,
    media: Arc<AtomicBool>,
}

impl Cancel {
    fn stop(&self) {
        self.media.store(true, Ordering::Release);
        self.ended.finish(());
    }

    fn active(&self) -> bool { !self.media.load(Ordering::Acquire) }
}

type Pcm = Arc<[u8]>;
type AudioReply = mpsc::Receiver<Option<Pcm>>;
type FetchAudio = fn((Grant, Arc<AtomicBool>)) -> Option<AudioReply>;

pub(super) struct Controller {
    me: Weak<Self>,
    ui: Ui,
    sink: RefCell<ThemeAudioSink>,
    active: RefCell<Option<Cancel>>,
    fetch: FetchAudio,
    available: fn() -> bool,
}

impl Controller {
    pub fn bind(ui: &Ui) -> Rc<dyn ThemeMusic> {
        let flavor = if cfg!(feature = "tv") { SdlFlavor::Lg } else { SdlFlavor::Stock };
        let controller: Rc<dyn ThemeMusic> = Self::new(ui, ThemeAudioSink::sdl(flavor), fetch_audio,
            plxnative_modules::host::theme_mp3_available);
        ui.bind_theme_music(&controller);
        controller
    }

    fn new(ui: &Ui, sink: ThemeAudioSink, fetch: FetchAudio, available: fn() -> bool) -> Rc<Self> {
        Rc::new_cyclic(|me| Self { me: me.clone(), ui: ui.clone(), sink: RefCell::new(sink),
            active: RefCell::default(), fetch, available })
    }

    fn stop(&self) {
        if let Some(cancel) = self.active.take() {
            cancel.stop();
        }
        self.sink.borrow_mut().retire();
    }

    async fn job(&self, request: ThemeRequest, cancel: Cancel) -> Option<()> {
        let ui = &self.ui;
        let current = || request.current(ui) && cancel.active();
        loop {
            let mode = theme_mode(ui, &request.who, &current).await?;
            if !current() { return None }
            let caps = theme_capability(ui, &request.who, &current).await?;
            if !current() { return None }

            let path = format!("/catalog/items/{}/themes/{}/playback",
                crate::silo::encoded(&request.owner), crate::silo::encoded(&request.theme));
            let audio_path = format!("/api/v2{}/audio", path.trim_end_matches("/playback"));
            let grant = Request::write("POST", path,
                Some(&json!({"accepted_formats":[{"container":"mp3","audio_codec":"mp3"}]})));
            let value = ui.client().request_when(&request.who, grant, &current).await.ok()?;
            if !current() { return None }
            let grant = Grant::read(&value, request.who.server(), &audio_path, caps, OffsetDateTime::now_utc())?;
            let expires = grant.expires;
            let rx = (self.fetch)((grant, cancel.media.clone()))?;
            let pcm = loop {
                if !current() || OffsetDateTime::now_utc() >= expires { return None }
                match rx.try_recv() {
                    Ok(pcm) => break pcm?,
                    Err(mpsc::TryRecvError::Disconnected) => return None,
                    Err(mpsc::TryRecvError::Empty) => ui.delay(50).await,
                };
            };
            if !current() || !self.sink.borrow_mut().play(pcm) { return None }
            loop {
                ui.delay(100).await;
                if !current() { return None }
                if let Some(completed) = self.sink.borrow_mut().poll_completed() {
                    if !completed { return None }
                    break;
                }
            }
            if mode != ThemeMode::Loop { return Some(()) }
        }
    }
}

impl ThemeMusic for Controller {
    fn available(&self) -> bool { (self.available)() }

    fn wait_for_film(&self) {
        self.sink.borrow_mut().wait_for_retirement(FILM_THEME_CLOSE_LIMIT);
    }

    fn shutdown(&self) {
        self.stop();
        self.sink.borrow_mut().shutdown();
    }

    fn set_theme_music(&self, request: Option<ThemeRequest>) {
        self.stop();
        let Some(request) = request else { return };
        let Some(me) = self.me.upgrade() else { return };
        let cancel = Cancel::default();
        self.active.replace(Some(cancel.clone()));
        self.ui.spawn(async move {
            let mut end = pin!(cancel.ended.wait());
            let mut job = pin!(me.job(request, cancel.clone()));
            poll_fn(|cx| {
                if end.as_mut().poll(cx).is_ready() { Poll::Ready(()) }
                else { job.as_mut().poll(cx).map(|_| ()) }
            }).await;
            if cancel.active() {
                me.stop();
            }
        });
    }
}

async fn theme_mode(ui: &Ui, who: &Session, current: &dyn Fn() -> bool) -> Option<ThemeMode> {
    let retired = || !current();
    let mut read = ui.effective_until(who, &[ENABLED, REPEAT], &retired).await;
    if current() && matches!(&read, Err(e) if e.answered(400) || e.answered(422)) {
        read = ui.effective_until(who, &[ENABLED], &retired).await;
    }
    let rows = read.ok()?;
    match settings::theme_music_mode(rows[ENABLED]["value"] == true, rows[REPEAT]["value"] == true) {
        "once" => Some(ThemeMode::Once),
        "loop" => Some(ThemeMode::Loop),
        _ => None,
    }
}

async fn theme_capability(ui: &Ui, who: &Session, current: &dyn Fn() -> bool) -> Option<Delivery> {
    let value = ui.client().request_when(who, Request::get(CAPS), current).await.ok()?;
    Delivery::read(&value)
}

impl Ui {
    pub async fn theme_music_supported(&self, who: &Session) -> bool {
        let current = || self.theme_music_available()
            && self.session().is_ok_and(|session| session.same_page_scope(who));
        current() && theme_capability(self, who, &current).await.is_some() && current()
    }
}

fn fetch_audio((grant, cancel): (Grant, Arc<AtomicBool>)) -> Option<AudioReply> {
    let (tx, rx) = mpsc::sync_channel(1);
    plx_base::task::spawn_small("theme-download", move || {
        let decode = || {
            if cancel.load(Ordering::Acquire) || !grant.current() { return None }
            let mp3 = crate::http::theme_audio(&grant.url, &cancel)?;
            if cancel.load(Ordering::Acquire) || !grant.current() { return None }
            plxnative_modules::host::decode_theme_mp3(&mp3)
        };
        let _ = tx.send(decode());
    }).then_some(rx)
}

#[cfg(test)]
mod tests;
