//! The trial: the pages, in front of the player's films in the player's own window (`inside.rs`),
//! or, with --script, alone in a window of their own. `main.rs` is the program for the Mac and Linux; for the
//! television this library is linked into the player's own program (`tv.rs`, build-tv.sh).
//!
//! native-home <storage.json> [--script]: with --script the keys come from standard input, one order a line:
//! key <Left|Right|Up|Down|Ok|Back>, wait <ms>, rest (until nothing moves or is on its way), shot <file.png>, stats, quit.
/// The app's name; it and every picture of it are in brand/ (brand/make.sh).
pub const APP: &str = include_str!("../brand/name");
pub(crate) const TITLE_LOGO_WIDTH: u32 = 880;
mod action;
mod localize;
mod arrange;
mod bar;
mod calendar;
mod core;
mod runtime;
mod draw;
mod film;
mod grid;
mod home;
mod http;
#[cfg(feature = "player")]
mod inside;
mod pages;
mod panel;
mod perf;
mod phones;
mod pick;
mod pictures;
mod prompt;
mod remote;
mod settings;
mod silo;
mod socket;
mod start;
mod store;
#[cfg(feature = "tv")]
mod tv;
mod upper;
mod view;
mod voice;

use plx_base::task::MainThread;
use plx_gfx::{gfx, text};
use plx_shell_sdl::{event, init, window};
use std::io::BufRead;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};
use pages::App;

pub fn say(words: &str) { println!("{words}"); }

/// What the threads spent.
pub struct Stats { core_us: AtomicU64, pictures: AtomicU64, decode_us: AtomicU64, make_us: AtomicU64 }
pub static STATS: Stats = Stats { core_us: AtomicU64::new(0), pictures: AtomicU64::new(0), decode_us: AtomicU64::new(0), make_us: AtomicU64::new(0) };
impl Stats {
    fn core(&self, busy: Duration) { self.core_us.store(busy.as_micros() as u64, Relaxed) }
    fn picture(&self, read: Duration, all: Duration) { self.pictures.fetch_add(1, Relaxed); self.decode_us.fetch_add(read.as_micros() as u64, Relaxed); self.make_us.fetch_add(all.as_micros() as u64, Relaxed); }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Key { Left, Right, Up, Down, Ok, Back }
enum Order { Key(Key), Wait(u64), Rest, Shot(String), Stats, Quit }

fn orders() -> Receiver<Order> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            let (word, rest) = line.trim().split_once(' ').unwrap_or((line.trim(), ""));
            let order = match (word, rest) {
                ("key", k) => match k { "Left" => Order::Key(Key::Left), "Right" => Order::Key(Key::Right), "Up" => Order::Key(Key::Up), "Down" => Order::Key(Key::Down), "Ok" => Order::Key(Key::Ok), "Back" => Order::Key(Key::Back), _ => { say(&format!("no key {k}")); continue } },
                ("wait", ms) => Order::Wait(ms.parse().unwrap_or(0)),
                ("rest", _) => Order::Rest,
                ("shot", file) => Order::Shot(file.into()),
                ("stats", _) => Order::Stats,
                ("quit", _) => Order::Quit,
                _ => continue,
            };
            if tx.send(order).is_err() { return }
        }
        let _ = tx.send(Order::Quit);
    });
    rx
}

#[cfg(target_arch = "arm")]
const KIND: (init::SdlFlavor, init::GlProfile) = (init::SdlFlavor::Lg, init::GlProfile::Es2);
#[cfg(not(target_arch = "arm"))]
const KIND: (init::SdlFlavor, init::GlProfile) = (init::SdlFlavor::Stock, init::GlProfile::Core41);

/// The television's OpenGL ES 2 has nothing of the kind.
#[cfg(target_arch = "arm")]
unsafe fn after_context() {}
/// A desktop core profile draws nothing without a vertex array of its own (the player's desktop platform does the same).
#[cfg(not(target_arch = "arm"))]
unsafe fn after_context() {
    extern "C" {
        fn glGetString(name: u32) -> *const u8;
        fn glGenVertexArrays(n: i32, arrays: *mut u32);
        fn glBindVertexArray(array: u32);
    }
    let version = glGetString(0x1F02);
    if version.is_null() || std::ffi::CStr::from_ptr(version.cast()).to_bytes().starts_with(b"OpenGL ES") { return }
    let mut vao = 0;
    glGenVertexArrays(1, &mut vao);
    glBindVertexArray(vao);
}

fn shot(file: &str) {
    extern "C" { fn glReadPixels(x: i32, y: i32, w: i32, h: i32, format: u32, kind: u32, px: *mut u8); }
    let mut px = vec![0u8; 1920 * 1080 * 4];
    unsafe { glReadPixels(0, 0, 1920, 1080, 0x1908, 0x1401, px.as_mut_ptr()) };
    let mut im = image::RgbaImage::from_raw(1920, 1080, px).unwrap();
    image::imageops::flip_vertical_in_place(&mut im);
    if let Err(e) = image::DynamicImage::ImageRgba8(im).to_rgb8().save(file) { say(&format!("shot {file}: {e}")) }
}

/// This program's memory now, in MB (0 where /proc isn't).
fn memory() -> u64 {
    let all = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    all.lines().find_map(|l| l.strip_prefix("VmRSS:")).and_then(|v| v.trim().split(' ').next()?.parse::<u64>().ok()).unwrap_or(0) / 1024
}

pub fn main() {
    let began = Instant::now();
    let args: Vec<String> = std::env::args().collect();
    let store = store::Store::open(vec![args.get(1).expect("native-home <storage.json> [--script]").into()]);
    #[cfg(all(feature = "player", feature = "sim"))]
    if !args.iter().any(|a| a == "--script") { inside::run(store) }
    let script = args.iter().any(|a| a == "--script").then(orders);
    // Luge's code starts first and asks for Home while the window opens.
    let (tx, messages) = channel();
    let (orders, _nobody) = channel();
    http::ready();
    let core = core::Core::start(store, tx, orders);
    core.begin();
    // SAFETY: this is the program's first and only drawing thread.
    let mt = unsafe { MainThread::assume() };
    let hooks = init::InitHooks { steps: init::InitSteps { after_context, ..init::InitSteps::NONE }, flavor: KIND.0, gl: KIND.1, quit: init::SdlQuit::App };
    // SAFETY: called once, on that thread, with no step around SDL_Init.
    let win = unsafe {
        init::init(&mt, &hooks).expect("SDL");
        init::request_gl(&mt, hooks.gl);
        window::Window::open(&mt, &hooks, &window::OpenAsk { title: c"Luge trial", placement: window::Placement::Panel { size: (1920, 1080), fallback: None }, high_dpi: false }).expect("a window")
    };
    gfx::init_gl().expect("the drawing library");
    gfx::init_image().expect("pictures");
    text::init_text().expect("text");
    say(&format!("window after {:.0} ms", began.elapsed().as_secs_f64() * 1e3));

    let mut ui = draw::Ui::new();
    let mut app = App::new(core);
    let (mut dirty, mut whole) = (true, false);
    let (mut pressed, mut frames): (Option<Instant>, Vec<f64>) = (None, Vec::new());
    let mut waiting: Option<Order> = None;
    let mut wait_from = Instant::now();
    let mut minute = 0;
    loop {
        let now = Instant::now();
        let mut ev = [0u8; 128];
        while event::poll(&mut ev) {
            match event::decode(hooks.flavor, &ev) {
                Some(event::Decoded::Quit) => { app.core.shutdown_theme(); return }
                Some(event::Decoded::Key { state, sym, .. }) if state & 0xff == 1 => {
                    let key = match sym { 0x4000_0050 => Key::Left, 0x4000_004F => Key::Right, 0x4000_0052 => Key::Up, 0x4000_0051 => Key::Down, 13 => Key::Ok, 27 | 8 => Key::Back, _ => continue };
                    if app.key(key, now) { dirty = true; pressed = Some(now) }
                }
                Some(event::Decoded::Key { sym: 13, .. }) => dirty |= app.release(now),
                _ => {}
            }
        }
        for m in messages.try_iter().collect::<Vec<_>>() { app.take(m, now); dirty = true }
        dirty |= app.held(now) | app.hear(now);
        ui.now = now;
        app.prepare_art(&mut ui);
        ui.art.begin(now);
        let moving = app.moving(now) || ui.art.busy || draw::another_frame();
        // The clock on Home.
        let m = unsafe { libc::time(std::ptr::null_mut()) } / 60;
        if m != minute { minute = m; dirty = true }

        let mut save = None;
        if let Some(orders) = &script {
            if waiting.is_none() { waiting = orders.try_recv().ok(); wait_from = now }
            let done = match &waiting {
                None => false,
                Some(Order::Key(k)) => { if app.key(*k, now) | app.release(now) { dirty = true; pressed = Some(now) } true }
                Some(Order::Wait(ms)) => now - wait_from >= Duration::from_millis(*ms),
                Some(Order::Rest) => if moving || dirty || app.waiting() { wait_from = now; false } else { now - wait_from >= Duration::from_millis(250) },
                Some(Order::Shot(f)) => { save = Some(f.clone()); dirty = true; true }
                Some(Order::Stats) => {
                    frames.sort_by(f64::total_cmp);
                    let at = |p: f64| frames.get((frames.len() as f64 * p) as usize).copied().unwrap_or(0.0);
                    let ((n, b), (all, bytes)) = (ui.art.held(), gfx::tex_ledger::totals());
                    say(&format!("frames {} drawn; median {:.2} ms, 95 % {:.2} ms, worst {:.2} ms (drawing calls only)", frames.len(), at(0.5), at(0.95), frames.last().unwrap_or(&0.0)));
                    say(&format!("memory {} MB; core busy {:.0} ms in all; art {n} pictures {:.1} MB, all textures {all} {:.1} MB", memory(), STATS.core_us.load(Relaxed) as f64 / 1e3, b as f64 / 1e6, bytes as f64 / 1e6));
                    let made = STATS.pictures.load(Relaxed).max(1) as f64;
                    say(&format!("pictures {made} made, each {:.1} ms to decode and {:.1} ms with cutting and shade", STATS.decode_us.load(Relaxed) as f64 / made / 1e3, STATS.make_us.load(Relaxed) as f64 / made / 1e3));
                    frames.clear();
                    true
                }
                Some(Order::Quit) => { app.core.shutdown_theme(); return }
            };
            if done { waiting = None }
        }
        if !dirty && !moving { std::thread::sleep(Duration::from_millis(4)); continue }
        dirty = false;
        let at = Instant::now();
        text::begin_frame();
        app.draw(&mut ui);
        frames.push(at.elapsed().as_secs_f64() * 1e3);
        if let Some(f) = save { shot(&f) }
        win.swap();
        if perf::ticket() != 0 { perf::submitted(Instant::now(), None, false, false, false) }
        if let Some(p) = pressed.take() { say(&format!("key answered in {:.1} ms", p.elapsed().as_secs_f64() * 1e3)) }
        if app.mark_home(&mut whole) { say(&format!("Home drawn after {:.0} ms", began.elapsed().as_secs_f64() * 1e3)) }
        // Where the swap doesn't wait for a display.
        if let Some(rest) = Duration::from_micros(15_500).checked_sub(now.elapsed()) { std::thread::sleep(rest) }
    }
}

/// A trailer in the television's YouTube app; this program stays behind it, as with any other app.
fn youtube(key: &str) {
    say("a trailer goes to the YouTube app");
    #[cfg(feature = "tv")]
    {
        // plyn/rust-modules/platform-webos/src/webos.rs, `open_app`.
        extern "Rust" { fn spool_open_app(id: &str, params: &str) -> bool; }
        let what = serde_json::json!({ "contentTarget": format!("https://www.youtube.com/watch?v={key}") }).to_string();
        std::thread::spawn(move || {
            say(if unsafe { spool_open_app("youtube.leanback.v4", &what) } { "the YouTube app opens" } else { "the television refused the YouTube app" });
        });
    }
    #[cfg(not(feature = "tv"))]
    let _ = key;
}
