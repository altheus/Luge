//! Exercise the real page, client, cache and worker queue with synthetic replies.
use super::*;
use crate::runtime::{
    client::fixture::{viewer, Fixture, HOME},
    transport::Work,
    ui::Effect,
};

mod calendar;
mod editor;

struct Tv {
    f: Fixture,
    app: Layout,
}

impl Tv {
    fn new() -> Self {
        let f = Fixture::new(viewer());
        let ui = Ui::fixture(&f);
        let app = Layout::new(ui.clone(), Browse::new(ui));
        Self { f, app }
    }

    fn visit(&mut self, kind: &str) {
        self.app.on_show(kind);
        self.app.ui.begin_page(kind, "");
        assert_eq!(self.app.show(kind, ""), matches!(kind, "calendar" | "arrange"));
        self.f.tasks.drain();
    }

    fn act(&mut self, name: &str, args: &[Value]) {
        assert!(self.app.action(name, args));
        self.f.tasks.drain();
    }

    fn page(&self) -> Value {
        let Some(Effect::Page(kind, id, data)) = self.app.ui.take() else { panic!("expected page") };
        assert_eq!(kind, self.app.ui.open().0);
        assert!(id.is_empty());
        assert!(crate::view::Message::read(&kind, id, &data.to_string()).is_ok());
        data
    }

    fn get(&self, path: &str) -> u64 {
        let (id, work) = self.f.fetch();
        assert!(matches!(work, Work::Fetch { method:"GET", url, .. } if url == format!("{HOME}/api/v2{path}")));
        id
    }

    fn answer(&mut self, path: &str, data: Value) {
        let id = self.get(path);
        self.f.answer(id, 200, data);
    }

    fn idle(&self) {
        assert!(self.app.ui.take().is_none());
        assert!(self.f.io.take().is_none());
    }
}
