//! A disposable single-account TV for exercising the real registry, core
//! queue and service adapters. All records and all responses are synthetic.
use super::*;
use crate::runtime::tasks::Tasks;
use std::future::Future;

pub(crate) const HOME: &str = "https://silo.test:8443/Media";
const REGISTRY: &str = "silo-webos-servers-v1";

pub(crate) fn viewer() -> Value {
    json!({"userId":"reader","serverUrl":HOME,"username":"Reader","profileId":"one",
        "profileToken":"profile-one","accessToken":"initial","refreshToken":"before","profileIsChild":false})
}

pub(crate) fn as_loan(mut data: Value) -> Value {
    data["temporary"] = true.into();
    data["accessToken"] = "synthetic-guest".into();
    data["refreshToken"] = "synthetic-guest-rotation".into();
    data["profileToken"] = "synthetic-guest-proof".into();
    data
}

pub(crate) fn seed(store: &mut Store, session: Value) {
    let row = json!({"id":"local","name":"Server","url":session["serverUrl"].as_str().unwrap().trim_end_matches('/'),
        "activeAccountId":"a","accounts":[{"id":"a","userId":session["userId"],"session":session}]});
    store.set(REGISTRY.into(), json!([row]).to_string());
    store.set("silo-webos-active-server-v1".into(), "local".into());
}

pub(crate) fn account(session: Value) -> Rc<Saved> {
    let mut store = Store::default();
    seed(&mut store, session);
    Rc::new(Saved::new(Rc::new(RefCell::new(store))))
}

struct Directory(std::path::PathBuf);

impl Drop for Directory {
    fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
}

pub(crate) struct Fixture {
    _disk: Option<Directory>,
    pub io: Transport,
    pub tasks: Tasks,
    pub saved: Rc<Saved>,
    pub client: Client,
}

pub(crate) struct Outcome<T>(Rc<RefCell<Option<T>>>);

impl<T> Outcome<T> {
    pub fn pending(&self) -> bool { self.0.borrow().is_none() }
    pub fn take(self) -> T { self.0.borrow_mut().take().expect("expected an answer") }
}

impl Fixture {
    pub fn new(session: Value) -> Self {
        let saved = account(session);
        let io = Transport::default();
        let tasks = Tasks::default();
        let client = Client::new(io.clone(), tasks.spawner.clone(), saved.clone());
        Self { io, tasks, saved, client, _disk: None }
    }

    /// The memory-only fixture intentionally rejects durable account writes.
    /// Give tests that replace a login a real, independent preferences file.
    pub fn writable(session: Value) -> Self {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("saved-login-{}-{id}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let mut f = Self::new(session.clone());
        let mut store = Store::open(vec![dir.join("prefs")]);
        f._disk = Some(Directory(dir));
        seed(&mut store, session);
        f.saved.store.replace(store);
        f
    }

    pub fn launch<T: 'static, F>(&mut self, f: impl FnOnce(Client) -> F) -> Outcome<T>
    where F: Future<Output = T> + 'static {
        let out = Rc::new(RefCell::new(None));
        let result = out.clone();
        let job = f(self.client.clone());
        self.tasks.spawner.spawn(async move { result.replace(Some(job.await)); });
        self.tasks.drain();
        Outcome(out)
    }

    pub fn operation(&self, name: &str) -> (u64, Value) {
        let Some((id, Work::Silo { server: _, command, .. })) = self.io.take() else {
            panic!("expected native operation")
        };
        assert!(command["op"] == name);
        (id, command)
    }

    pub fn fetch(&self) -> (u64, Work) {
        let item = self.io.take().expect("expected HTTP request");
        assert!(matches!(item.1, Work::Fetch { .. }));
        item
    }

    pub fn reply(&mut self, id: u64, data: Value) {
        self.io.deliver(id, Reply::Native(Rc::new(data)));
        self.tasks.drain();
    }

    pub fn answer(&mut self, id: u64, status: u16, data: Value) {
        let response = Answer { status, heads: vec![("Content-Type".into(), "application/json; charset=utf-8".into())],
            body: data.to_string().into_bytes() };
        self.io.deliver(id, Reply::Http(Some(Rc::new(response))));
        self.tasks.drain();
    }

    pub fn replace(&self, session: Value) { seed(&mut self.saved.store.borrow_mut(), session); }
}
