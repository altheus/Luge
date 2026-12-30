#[cfg(test)]
mod tests;

// During confirmation the ordinary driver is stopped or has not yet started.
// Only answers to the visible question are accepted.
use super::{In, Message, Receiver, Sender, Store, OPEN, SeqCst};
use crate::{start::{Kind, Step}, store::cxgx::Opening};
use std::{io, time::{SystemTime, UNIX_EPOCH}};
use zeroize::Zeroizing;

struct Setup<'a> {
    out: &'a Sender<Message>,
    rx: &'a Receiver<In>,
    revision: u64,
}

fn ask(title: &str, text: &str, next: Option<(&str, &str)>) -> Step {
    let mut actions = vec![("Close Luge".to_owned(), "closeStorage".to_owned())];
    if let Some((label, key)) = next { actions.push((label.into(), key.into())); }
    Step { kind: Kind::Ask, title: title.into(), text: text.into(), actions, ..Step::default() }
}

impl Setup<'_> {
    fn show(&mut self, mut page: Step) -> io::Result<Zeroizing<String>> {
        self.revision -= 1;
        page.revision = self.revision;
        let kind = page.kind;
        let next = page.actions.get(1).map(|a| a.1.clone());
        self.out.send(Message::Start(page)).map_err(|_| io::ErrorKind::BrokenPipe)?;
        while let Ok(event) = self.rx.recv() {
            if !matches!(event, In::Silo(_, _, true)) { OPEN.fetch_sub(1, SeqCst); }
            let In::Action(mut action) = event else { continue };
            if action.name != "startAction" || action.args.first().and_then(|v| v.as_u64()) != Some(self.revision) {
                continue;
            }
            let [_, name, tail @ ..] = &mut action.args[..] else { continue };
            let Some(name) = name.as_str() else { continue };
            match (kind, name, tail) {
                (Kind::Ask, "act", [serde_json::Value::String(s)]) if s == "closeStorage" => break,
                (Kind::Ask, "act", [serde_json::Value::String(s)]) if Some(&*s) == next.as_ref() =>
                    return Ok(Zeroizing::new(std::mem::take(s))),
                (Kind::Pin, "pin", [serde_json::Value::String(s)]) if !s.is_empty() =>
                    return Ok(Zeroizing::new(std::mem::take(s))),
                (Kind::Pin, "pinBack", [] | [_]) => break,
                _ => continue,
            }
        }
        Err(io::ErrorKind::Interrupted.into())
    }

    fn start(&mut self, mut opening: Opening, mut identify: impl FnMut() -> Option<String>,
             mut load: impl FnMut(&std::path::Path) -> io::Result<Store>) -> io::Result<Store> {
        let media = loop {
            match opening {
                Opening::Database(path) => break path,
                Opening::Identify { media, seed } => {
                    self.show(ask("Couldn’t identify this TV",
                        "Luge needs the TV model to open your saved accounts safely. Wait a moment and try again.",
                        Some(("Try again", "retry"))))?;
                    let reply = identify();
                    let mut store = Store::for_tv(&media, "io.github.altheus.luge", reply.as_deref(), &seed);
                    let Some(again) = store.opening.take() else { return Ok(store) };
                    opening = again;
                }
            }
        };
        let mut store = loop {
            match load(&media) {
                Ok(store) => break store,
                Err(_) => {
                    self.show(ask("Can’t open saved accounts",
                        "Check that TV storage is available and try again. Your previous sign-in files haven’t been changed.",
                        Some(("Try again", "retry"))))?;
                }
            }
        };
        if store.provisional() {
            let text = if store.retained_pin() {
                "Sign in to Silo, then enter your existing children’s PIN. Without encryption, webOS stores your sign-in in an access-controlled database."
            } else {
                "Sign in to Silo and set a new children’s PIN if needed. Without encryption, webOS stores your sign-in in an access-controlled database."
            };
            self.show(ask("Set up Luge on this TV", text, Some(("Sign in", "setup"))))?;
        }
        self.confirm(&mut store)?;
        // A past phone approval cannot choose a viewer on a new launch.
        store.remove(crate::phones::KEY);
        store.save();
        if store.fenced() { return Err(io::ErrorKind::Other.into()) }
        Ok(store)
    }

    fn confirm(&mut self, store: &mut Store) -> io::Result<()> {
        let mut error = String::new();
        while store.pin_required() {
            let input = self.show(Step { kind: Kind::Pin, title: "Children’s PIN".into(), secret: true,
                label: "Close Luge".into(), text: "Enter the existing PIN for this TV to continue.".into(),
                error, ..Step::default() })?;
            let now = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_| io::ErrorKind::Other)?.as_millis() as u64;
            if store.confirm_pin(&input, now)? { break }
            let wait = crate::runtime::cxgx_child::pin_wait_left(store, now).div_ceil(1000);
            error = if wait > 0 { format!("Try again in {wait} seconds.") } else { "Incorrect PIN. Try again.".into() };
        }
        Ok(())
    }
}

pub(super) fn confirm(store: &mut Store, out: &Sender<Message>, rx: &Receiver<In>) -> bool {
    let mut setup = Setup { out, rx, revision: u64::MAX / 3 };
    match setup.confirm(store) {
        Ok(()) => true,
        Err(_) if store.fenced() => false,
        Err(_) => { let _ = close(); false }
    }
}

fn close() -> Option<Store> {
    #[cfg(feature = "tv")]
    plx_base::process::exit_now(0);
    #[cfg(not(feature = "tv"))]
    None
}

pub(super) fn open(opening: Opening, out: &Sender<Message>, rx: &Receiver<In>) -> Option<Store> {
    let mut setup = Setup { out, rx, revision: u64::MAX };
    #[cfg(feature = "tv")]
    let identify = plx_platform_webos::system_model_and_sdk;
    #[cfg(not(feature = "tv"))]
    let identify = || None;
    match setup.start(opening, identify, Store::open_service) {
        Ok(store) => Some(store),
        Err(e) if matches!(e.kind(), io::ErrorKind::Interrupted | io::ErrorKind::BrokenPipe) => close(),
        Err(_) => {
            let _ = setup.show(ask("Can’t open saved accounts", "Close Luge and try again. Your previous sign-in files haven’t been changed.", None));
            close()
        }
    }
}

pub(super) fn failed(out: &Sender<Message>, rx: &Receiver<In>) {
    let mut setup = Setup { out, rx, revision: u64::MAX / 2 };
    let _ = setup.show(ask("Couldn’t confirm the save",
        "Close Luge and check again. If you were signing out, revoke this TV’s session in Silo. It may still be active.", None));
    close();
}
