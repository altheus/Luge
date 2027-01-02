//! All I/O is addressed by fixture request ID. Keep queued replies across
//! visits to test real out-of-order transport and viewer changes.
use super::*;
use crate::runtime::{
    client::fixture::{viewer, Fixture, HOME},
    transport::{Reply, Work},
    ui::Effect,
};

mod grid;
mod home;
mod pick;
mod requests;

fn capture(name: &str, data: &Value) {
    if let Some(folder) = std::env::var_os("LUGE_CAPTURE_HOLDS") {
        let path = std::path::PathBuf::from(folder).join(format!("{name}-runtime.json"));
        std::fs::write(path,data.to_string()).unwrap();
    }
}

struct Tv {
    f: Fixture,
    app: Browse,
    queue: Vec<(u64,Work)>,
}

impl Tv {
    fn new() -> Self { Self::as_viewer(viewer()) }

    fn as_viewer(session: Value) -> Self {
        let f = Fixture::new(session);
        f.saved.store.borrow_mut().set("silo-webos-device-id".into(),"synthetic-device".into());
        let app = Browse::new(Ui::fixture(&f));
        Self { f, app, queue:vec![] }
    }

    fn show(&mut self, kind: &str, id: &str) {
        self.app.on_show(kind);
        self.app.ui.begin_page(kind,id);
        assert!(self.app.show(kind,id));
        self.f.tasks.drain();
    }

    fn act(&mut self, name: &str, args: &[Value]) {
        assert!(self.app.action(name,args));
        self.f.tasks.drain();
    }

    fn choose(&mut self, n: usize) {
        let rev = self.app.ui.current_panel();
        assert_ne!(rev,0);
        self.app.ui.choose(rev,n);
        self.f.tasks.drain();
    }

    fn back(&mut self) {
        let rev = self.app.ui.current_panel();
        assert_ne!(rev,0);
        self.app.ui.panel_back(rev);
        self.f.tasks.drain();
    }

    fn drain(&mut self) {
        self.f.tasks.drain();
        while let Some(work) = self.f.io.take() { self.queue.push(work); }
    }

    fn work(&mut self, select: impl Fn(&Work) -> bool) -> (u64,Work) {
        self.drain();
        let n = self.queue.iter().position(|(_,w)| select(w)).expect("expected synthetic operation");
        self.queue.remove(n)
    }

    fn fetch(&mut self, path: &str) -> u64 {
        let prefix = format!("{HOME}/api/v2{path}");
        self.work(|w| matches!(w,Work::Fetch { url,.. } if url.starts_with(&prefix))).0
    }

    fn answer(&mut self, path: &str, data: Value) {
        let id = self.fetch(path);
        self.f.answer(id,200,data);
    }

    fn native(&mut self, op: &str) -> u64 {
        self.work(|w| matches!(w,Work::Silo { command,.. } if command["op"] == op)).0
    }

    fn reply(&mut self, op: &str, data: Value) {
        let id = self.native(op);
        self.f.reply(id,json!({"ok":data}));
    }

    fn elapse(&mut self, ms: u128) {
        let id = self.work(|w| matches!(w,Work::Timer(d) if d.as_millis() == ms)).0;
        self.f.io.deliver(id,Reply::Elapsed);
        self.f.tasks.drain();
    }

    fn pages(&self, kind: &str) -> Vec<Value> {
        let mut pages = vec![];
        while let Some(effect) = self.app.ui.take() {
            if let Effect::Page(k,id,data) = effect {
                if matches!(k.as_str(),"grid" | "rails" | "pick" | "bar" | "go" | "lead" | "leave") {
                    assert!(crate::view::Message::read(&k,id,&data.to_string()).is_ok(), "invalid {k} message");
                }
                if k == kind { pages.push(data); }
            }
        }
        pages
    }

    fn last(&self, kind: &str) -> Value {
        self.pages(kind).pop().expect("expected page")
    }

    fn switch(&mut self) {
        self.app.ui.forget();
        self.app.forget();
        let mut new = viewer();
        new["profileId"] = "two".into();
        self.f.replace(new);
        self.f.tasks.drain();
        self.pages("");
    }

    fn request_unwatch(&mut self, id: &str) -> u64 {
        self.act("titleMenu", &[json!(id)]);
        assert_eq!(self.last("panel")["lines"][0]["label"], "Mark as Unwatched");
        self.choose(0);
        self.pages("");
        let (ticket, Work::Silo { command, .. }) = self.work(|w| matches!(w,
            Work::Silo { command, .. } if command["op"] == "setWatched")) else { unreachable!() };
        assert_eq!(command["id"], id);
        assert_eq!(command["enabled"], false);
        ticket
    }

    fn redraw_after_unwatch(&mut self) {
        while let Some(effect) = self.app.ui.take() {
            if let Effect::Show(kind, id) = effect {
                assert!(self.app.ui.at(&kind, &id));
                self.app.on_show(&kind);
                self.app.ui.begin_level(&kind, &id, self.app.ui.depth(), true);
                assert!(self.app.show(&kind, &id));
                self.f.tasks.drain();
                return
            }
        }
        panic!("expected a redraw after the confirmed change")
    }
}

#[test]
fn for_you_retains_rows_on_outage_but_clears_after_access_loss() {
    let mut tv = Tv::new();
    let path = "/recommendations/for-you/rows";
    tv.show("rails","foryou");
    tv.answer("/images/capabilities",json!({}));
    tv.answer(path,json!({"items":[{"type":"top","title":"Top","items":[
        {"content_id":"a","type":"movie","title":"First"}]}]}));
    assert_eq!(tv.last("rails")["rows"][0]["cards"][0]["id"],"a");
    let saved = tv.f.saved.active().unwrap();
    for code in [503,403] {
        tv.show("rails","foryou");
        let read = tv.fetch(path);
        tv.f.answer(read,code,json!({}));
        let frame = tv.last("rails");
        if code == 503 { assert_eq!(frame["rows"][0]["cards"][0]["id"],"a"); }
        else { assert_eq!(frame["rows"],json!([])); }
    }
    assert_eq!(tv.f.saved.active().unwrap(),saved);
    tv.show("rails","foryou");
    assert!(tv.pages("rails").is_empty());
}

#[test]
fn for_you_initial_failure_is_scoped_to_the_current_page() {
    for stale in [false,true] {
        let mut tv = Tv::new();
        tv.show("rails","foryou");
        tv.answer("/images/capabilities",json!({}));
        let read = tv.fetch("/recommendations/for-you/rows");
        if stale { tv.switch(); }
        tv.f.answer(read,503,json!({}));
        let mut failed = false;
        while let Some(effect) = tv.app.ui.take() {
            if let Effect::Page(kind,id,data) = effect {
                assert_eq!((kind.as_str(),id.as_str()),("rails","foryou"));
                assert!(list(&data["rows"]).is_empty());
                assert_eq!(data["empty"]["settings"],false);
                assert!(!text(&data["empty"]["title"]).is_empty());
                failed = true;
            }
        }
        assert_eq!(failed,!stale);
    }
}

mod title_art;
