//! What the viewer says into the remote, written down by the television's own recogniser: LG's keyboard asks the same one.
//! If LG refuses either Search or Mic, its own keyboard still offers typing and a microphone.
use crate::say;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Clone, PartialEq, Debug)]
pub enum Ear {
    Shut,
    Opening,
    /// How loud it is.
    Listening(u32),
    Thinking,
}
enum Came { Words(String), Nothing(&'static str) }
/// The time it is asked for: what an earlier one still says is nobody's. Then what it does, and what came of it.
struct State { turn: u32, ear: Ear, came: Option<Came> }
static STATE: Mutex<State> = Mutex::new(State { turn: 0, ear: Ear::Shut, came: None });
/// Something above is new.
static NEWS: AtomicBool = AtomicBool::new(false);
/// LG's keyboard is wanted on the screen.
static KEYBOARD: AtomicBool = AtomicBool::new(false);

fn state() -> std::sync::MutexGuard<'static, State> { STATE.lock().unwrap_or_else(|e| e.into_inner()) }
pub fn ear() -> Ear { state().ear.clone() }
pub fn busy() -> bool { ear() != Ear::Shut }
pub fn news() -> bool { NEWS.swap(false, Relaxed) }
pub fn keyboard() -> bool { KEYBOARD.load(Relaxed) }
/// True: it was up, and whoever pressed something meant that.
pub fn no_keyboard() -> bool { KEYBOARD.swap(false, Relaxed) }
pub fn stop() {
    let mut s = state();
    KEYBOARD.store(false, Relaxed);
    if s.ear == Ear::Shut && s.came.is_none() { return }
    (s.turn, s.ear, s.came) = (s.turn + 1, Ear::Shut, None);
    NEWS.store(true, Relaxed);
}
/// The words that came, or why none did.
pub fn take() -> Option<Result<String, &'static str>> {
    Some(match state().came.take()? { Came::Words(w) => Ok(w), Came::Nothing(why) => Err(why) })
}

/// What one answer of the recogniser means.
#[derive(PartialEq, Debug)]
enum Heard { Ear(Ear), Words(String), Refused, Failed(&'static str), Nothing }
fn heard(answer: &str) -> Heard {
    let a: serde_json::Value = serde_json::from_str(answer).unwrap_or_default();
    let code = || a["errorCode"].as_str().map(str::to_owned).unwrap_or_else(|| a["errorCode"].to_string());
    if a["returnValue"] == false || a["event"] == "sttError" {
        return match code().as_str() {
            "6027" | "6045" => Heard::Failed("Nothing was understood. Try again."),
            "6020" => Heard::Failed("The remote's microphone didn't answer."),
            "6021" | "6022" | "6023" | "6032" | "6034" | "6035" | "6036" => Heard::Failed("The TV's voice service didn't answer."),
            "6038" => Heard::Failed("Accept LG's voice terms in the TV's settings first."),
            _ => Heard::Refused,
        };
    }
    match a["event"].as_str() {
        Some("sessionEnd") => Heard::Failed("Nothing was understood. Try again."),
        Some("sttStart") => Heard::Ear(Ear::Listening(0)),
        Some("sttVoiceLevel") => Heard::Ear(Ear::Listening(a["level"].as_f64().unwrap_or(0.0).max(0.0) as u32)),
        Some("sttConnecting") => Heard::Ear(Ear::Thinking),
        Some("sttResult") => match a["text"][0].as_str().map(str::trim) { Some(w) if !w.is_empty() => Heard::Words(w.into()), _ => Heard::Failed("Nothing was understood. Try again.") },
        _ => Heard::Nothing,
    }
}

/// Search and the Mic key make the same request.
pub fn listen() {
    let turn = { let mut s = state(); (s.turn, s.ear, s.came) = (s.turn + 1, Ear::Opening, None); s.turn };
    KEYBOARD.store(false, Relaxed);
    NEWS.store(true, Relaxed);
    std::thread::spawn(move || {
        let started = Instant::now();
        let answered = ask(&mut |answer| {
            let mut s = state();
            if s.turn != turn { return false }
            // A subscription can stay open even after the recogniser goes quiet.
            let found = if started.elapsed() >= Duration::from_secs(20) {
                Heard::Failed("The TV's voice service didn't answer.")
            } else if let Some(answer) = answer { heard(answer) } else { return true };
            NEWS.store(true, Relaxed);
            match found {
                // The level goes on for a moment after the words are on their way.
                Heard::Ear(Ear::Listening(_)) if s.ear == Ear::Thinking => return true,
                Heard::Ear(ear) => { if s.ear == Ear::Opening { say("voice: listening") } s.ear = ear; return true }
                Heard::Nothing => return true,
                Heard::Words(words) => { say("voice: understood"); s.came = Some(Came::Words(words)) }
                Heard::Failed(why) => { say(&format!("voice: {why}")); s.came = Some(Came::Nothing(why)) }
                // A refusal may echo a ticket or the viewer's words.
                Heard::Refused => { say("voice: refused"); KEYBOARD.store(true, Relaxed) }
            }
            s.ear = Ear::Shut;
            false
        });
        let mut s = state();
        if s.turn != turn { return }
        // A subscription can close without sending a terminal event. Back or a
        // change of page has already invalidated this turn if the viewer left.
        if !answered || s.ear != Ear::Shut {
            say("voice: no answer");
            KEYBOARD.store(true, Relaxed);
        }
        s.ear = Ear::Shut;
        NEWS.store(true, Relaxed);
    });
}

type Say<'a> = &'a mut dyn FnMut(Option<&str>) -> bool;
#[cfg(feature = "tv")]
fn ask(say: Say) -> bool {
    // plyn/rust-modules/platform-webos/src/webos.rs, `listen`.
    extern "Rust" { fn spool_listen(say: &mut dyn FnMut(Option<&str>) -> bool) -> bool; }
    unsafe { spool_listen(say) }
}
/// On a computer a file stands in for the television: an answer a line, or a number of milliseconds without one.
#[cfg(not(feature = "tv"))]
fn ask(say: Say) -> bool {
    let Some(all) = std::env::var_os("LUGE_VOICE").and_then(|f| std::fs::read_to_string(f).ok()) else { return false };
    for line in all.lines() {
        match line.parse::<u64>() {
            Ok(ms) => for _ in 0..ms.div_ceil(20) { if !say(None) { return true } std::thread::sleep(std::time::Duration::from_millis(20)) },
            Err(_) => if !say(Some(line)) { return true },
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_recognisers_answers_are_understood() {
        assert_eq!(heard(r#"{"event":"sttStart","voiceTicket":"a","returnValue":true}"#), Heard::Ear(Ear::Listening(0)));
        assert_eq!(heard(r#"{"event":"sttVoiceLevel","level":12}"#), Heard::Ear(Ear::Listening(12)));
        assert_eq!(heard(r#"{"event":"sttConnecting"}"#), Heard::Ear(Ear::Thinking));
        assert_eq!(heard(r#"{"event":"sttResult","text":[" Dune ","June"]}"#), Heard::Words("Dune".into()));
        assert!(matches!(heard(r#"{"event":"sttResult","text":[]}"#), Heard::Failed(_)));
        assert!(matches!(heard(r#"{"event":"sttError","errorCode":"6027"}"#), Heard::Failed(_)));
        assert!(matches!(heard(r#"{"returnValue":false,"errorCode":6022}"#), Heard::Failed(_)));
        assert_eq!(heard(r#"{"returnValue":false,"errorCode":-1,"errorText":"Denied method call"}"#), Heard::Refused);
        assert!(matches!(heard(r#"{"event":"sessionEnd"}"#), Heard::Failed(_)));
        assert_eq!(heard(r#"{"returnValue":true,"subscribed":true}"#), Heard::Nothing);
    }
}
