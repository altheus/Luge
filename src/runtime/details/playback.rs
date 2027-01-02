//! Watch is shared by the page, Browse and Play. The native selector owns
//! the start decision and file ranking, including multipart presentations.
use super::{list, text, Error, Result, Session, Ui, Value};
use crate::runtime::{catalog::episodes::{with_title_read, WatchMark}, prefs::tracks, tasks::Shared, titles};
use serde_json::json;
use std::{cell::RefCell, collections::HashMap, rc::Rc, time::Instant};

pub(crate) mod audio;

type Pending = Shared<Result<Value>>;

#[derive(Clone, Eq, PartialEq, Hash)]
struct Scope {
    server: String,
    user: String,
    profile: Option<String>,
    library: Option<String>,
}

struct Entry {
    start: f64,
    visit: u64,
    series: Option<String>,
    owner: Session,
    audio_key: String,
    stale_audio: bool,
    read: Pending,
}

// An episode card may learn its parent only after the preview has begun.
// Its old Watch was outside that series' audio invalidation scope.
fn watch_audio_key(item: &Value) -> &str {
    if item["Type"] == "Episode" { audio::key(item) } else { text(&item["Id"]) }
}

pub(crate) struct Watches {
    origin: Instant,
    audio: RefCell<Vec<audio::Lane>>,
    audio_revision: std::cell::Cell<u64>,
    titles: RefCell<HashMap<String, HashMap<Scope, Entry>>>,
}

impl Default for Watches {
    fn default() -> Self {
        Self { origin: Instant::now(), audio: RefCell::default(), audio_revision: Default::default(), titles: RefCell::default() }
    }
}

impl Watches {
    // Subtitle acknowledgments and Watch reads must share one monotonic clock.
    pub(super) fn elapsed(&self) -> f64 { self.origin.elapsed().as_secs_f64() * 1000.0 }

    pub(crate) fn invalidate(&self, id: Option<&str>) {
        if let Some(id) = id.filter(|s| !s.is_empty()) {
            self.titles.borrow_mut().remove(id);
        } else {
            self.titles.borrow_mut().clear();
        }
    }

    // An older confirmation must never retire a Watch a later visit is
    // using for Play, even for the same title, library and profile.
    pub(crate) fn invalidate_mark(&self, who: &Session, visit: u64, change: &WatchMark) {
        self.titles.borrow_mut().retain(|id, entries| {
            entries.retain(|_, entry| entry.visit > visit || !entry.owner.same_page_scope(who)
                || !change.includes(id, entry.series.as_deref()));
            !entries.is_empty()
        });
    }

    pub(super) fn current(&self, id: &str, read: &Pending) -> bool {
        self.titles.borrow().get(id).is_some_and(|entries|
            entries.values().any(|entry| entry.read.same(read)))
    }

    pub(super) fn check_start_audio(&self, who: &Session, item: &Value, read: &Pending) -> Result<()> {
        if let Some(words) = self.audio_refusal(who, item) { return Err(Error::Plain(words)) }
        self.check_read(who, item, read)
    }

    fn check_read(&self, who: &Session, item: &Value, read: &Pending) -> Result<()> {
        if !who.temporary() && !self.titles.borrow().get(text(&item["Id"])).is_some_and(|entries|
            entries.values().any(|entry| entry.read.same(read) && !entry.stale_audio
                && entry.audio_key == watch_audio_key(item))) {
            return Err(Error::Plain("The title changed. Try Play again."));
        }
        Ok(())
    }

    fn failed(&self, id: &str, scope: &Scope, finished: &Pending) {
        let mut titles = self.titles.borrow_mut();
        let Some(reads) = titles.get_mut(id) else { return };
        if reads.get(scope).is_some_and(|entry| entry.read.same(finished)) {
            reads.remove(scope);
            if reads.is_empty() { titles.remove(id); }
        }
    }

    pub(super) fn begin(self: &Rc<Self>, ui: &Ui, who: &Session, item: &Value, reload: bool) -> Result<Pending> {
        ui.client().check(who)?;
        let start = self.elapsed();
        let id = item["Id"].as_str().filter(|s| !s.is_empty()).ok_or_else(Error::invalid)?.to_owned();
        let scope = Scope {
            server: who.server().into(),
            user: text(&who.fields()["userId"]).into(),
            profile: who.fields()["profileId"].as_str().map(String::from),
            library: item["LibraryId"].as_str().map(String::from),
        };
        let read = Pending::default();
        // Two independent loans may carry the same public profile identity.
        // Neither the answer nor its failure belongs in the TV's cache.
        if !who.temporary() {
            let mut titles = self.titles.borrow_mut();
            let reads = titles.entry(id.clone()).or_default();
            if let Some(entry) = reads.get_mut(&scope) {
                if !reload && !entry.stale_audio && entry.audio_key == watch_audio_key(item)
                    && entry.start + 60_000.0 > start && entry.owner.same_login(who)
                    && ui.client().check(&entry.owner).is_ok() {
                    entry.visit = ui.visit();
                    return Ok(entry.read.clone());
                }
            }
            reads.insert(scope.clone(), Entry {
                start, visit: ui.visit(), series: item["SeriesId"].as_str().map(str::to_owned),
                owner: who.clone(), read: read.clone(), stale_audio: false,
                audio_key: watch_audio_key(item).to_owned(),
            });
        }
        let (client, who, cache, done) = (ui.client().clone(), who.clone(), self.clone(), read.clone());
        ui.spawn(async move {
            let result = async {
                client.check(&who)?;
                let device = client.device_id()?;
                let mut watch = titles::read_watch(&client, &who, &id, scope.library.as_deref(), &device).await?;
                // Legacy ordinary reads can omit identity. Never publish an
                // explicit mismatch to the page, Play or another waiter.
                if !watch.is_object()
                    || (watch.get("content_id").is_some() && !normalize_content_id(&mut watch, &id)) {
                    return Err(Error::invalid());
                }
                watch["readAt"] = start.into();
                Ok(watch)
            }.await;
            if result.is_err() && !who.temporary() { cache.failed(&id, &scope, &done); }
            done.finish(result);
        });
        Ok(read)
    }
}

// Catalog IDs are strings. Compare integer replies exactly, without a
// floating-point conversion, and give downstream consumers the same ID.
fn normalize_content_id(watch: &mut Value, id: &str) -> bool {
    match &watch["content_id"] {
        Value::String(value) => value == id,
        Value::Number(value) if value.is_u64() && value.to_string() == id => {
            watch["content_id"] = id.into();
            true
        }
        _ => false,
    }
}

pub(crate) async fn get_watch_detail(ui: &Ui, who: &Session, item: &Value, reload: bool) -> Result<Value> {
    let read = ui.watches().begin(ui, who, item, reload)?;
    let result = read.wait().await;
    ui.client().check(who)?;
    if result.is_ok() { ui.watches().check_start_audio(who, item, &read)?; }
    result
}

/// A prepared switch must still own the exact Watch read at commit.
#[cfg(feature = "player")]
pub(crate) struct ShelfWatch {
    read: Pending,
    owner: Session,
    item: Value,
    watch: Value,
    file: Value,
    choices: Value,
}

#[cfg(feature = "player")]
impl ShelfWatch {
    pub(crate) async fn prepare(ui: &Ui, who: &Session, item: &Value) -> Option<Self> {
        Self::prepare_for(ui, who, item, None).await
    }

    pub(crate) async fn prepare_for(ui: &Ui, who: &Session, item: &Value,
        origin: Option<(&str, &str, f64)>) -> Option<Self> {
        if who.temporary() { return None }
        let read = ui.watches().begin(ui, who, item, true).ok()?;
        let watch = read.wait().await.ok()?;
        if !audio::matches_watch(item, &watch) { return None }
        let choices = if let Some((file, edition, at)) = origin {
            let entry = crate::silo::Films::return_entry(&watch, file, edition, at)?;
            let cuts = playback_editions(&watch, ui.resolution_for(who));
            if !cuts.iter().any(|cut| cut["id"] == edition && list(&cut["fileIds"]).iter().any(|v|
                v == file || v.as_u64().is_some_and(|id| id.to_string() == file))) { return None }
            json!({"fileId":entry, "editionId":edition, "pinsVersion":true})
        } else { json!({}) };
        let file = select_playback_version(&watch, &choices, ui.resolution_for(who))?["file_id"].clone();
        if file.is_null() { return None }
        let receipt = Self { read, owner: who.clone(), item: item.clone(), watch, file, choices };
        receipt.valid(ui, who, item).then_some(receipt)
    }

    fn valid(&self, ui: &Ui, who: &Session, item: &Value) -> bool {
        !who.temporary() && self.owner.same_page_scope(who) && self.item == *item
            && ui.client().check(who).is_ok()
            && ui.watches().check_start_audio(who, item, &self.read).is_ok()
            && select_playback_version(&self.watch, &self.choices, ui.resolution_for(who))
                .is_some_and(|file| file["file_id"] == self.file)
    }

    pub(crate) fn finish(self, ui: &Ui, who: &Session, item: &Value) -> Option<Value> {
        self.finish_for(ui, who, item).map(|(watch, _)| watch)
    }

    pub(crate) fn finish_for(self, ui: &Ui, who: &Session, item: &Value) -> Option<(Value, Value)> {
        self.valid(ui, who, item).then_some((self.watch, self.choices))
    }
}

// A retry with an exact mix does not consult the saved preference, but
// still requires the current viewer's valid, unchanged title read.
pub(crate) async fn retry_watch(ui: &Ui, who: &Session, item: &Value) -> Result<Value> {
    let read = ui.watches().begin(ui, who, item, false)?;
    let watch = read.wait().await?;
    ui.client().check(who)?;
    ui.watches().check_read(who, item, &read)?;
    Ok(watch)
}

pub(crate) async fn watch_start(ui: &Ui, who: &Session, item: &Value) -> Result<Option<(Value, Value, Value)>> {
    let read = ui.watches().begin(ui, who, item, true)?;
    // A series target already came from the catalog. A movie can still
    // start from its original card when only the optional title read fails.
    let detail = if item["Type"] == "Movie" {
        let (client, owner, card) = (ui.client().clone(), who.clone(), item.clone());
        let logo_width = ui.library(who).is_ok_and(|api| api.knows_logo_width());
        let reply = Shared::default();
        let done = reply.clone();
        ui.spawn(async move {
            let result = titles::get_catalog_item_with_logo_width(&client, &owner, text(&card["Id"]), card["LibraryId"].as_str(), logo_width).await;
            // Optional metadata must not redirect an already chosen movie.
            done.finish(result.ok().filter(|detail| detail["Id"] == card["Id"] && detail["Type"] == card["Type"]));
        });
        Some(reply)
    } else { None };
    let watch = read.wait().await?;
    let detail = match detail { Some(reply) => reply.wait().await, None => None };
    ui.client().check(who)?;
    // An audio change can finish while the optional movie read is pending.
    ui.watches().check_start_audio(who, item, &read)?;
    if select_playback_version(&watch, &json!({}), ui.resolution()).is_none() { return Ok(None) }
    let item = detail.map_or_else(|| item.clone(), |mut more| {
        crate::runtime::library::cards::preserve_names(&mut more, item);
        with_title_read(item, &more)
    });
    let start = title_start(&item, Some(&watch), &json!({}), ui.resolution());
    Ok(Some((item, start["startPosition"].clone(), watch)))
}

pub(super) fn select(op: &str, input: &Value) -> Value {
    serde_json::from_str(&crate::silo::asked(op, &input.to_string())).unwrap_or_default()
}

// A file ID can also come from a saved pin. Never turn a later part
// into an entry point, even when it is the only part in an ordered cut.
fn startable(watch: &Value, file: &Value) -> bool {
    let later = |value: &Value| value.as_f64().or_else(|| text(value).parse().ok()).is_some_and(|n| n > 1.0);
    if later(&file["presentation_part_index"]) { return false }
    let id = &file["file_id"];
    let same = |other: &Value| id == other
        || (id.is_number() && id.to_string() == text(other))
        || (other.is_number() && other.to_string() == text(id));
    let mut found = false;
    for part in list(&watch["playback_variants"]).iter().flat_map(|variant| list(&variant["parts"])) {
        for entry in list(&part["versions"]).iter().filter(|v| same(&v["file_id"])) {
            found = true;
            if !later(&part["part_index"]) && !later(&entry["presentation_part_index"]) { return true }
        }
    }
    !found
}

pub(crate) fn select_playback_version<'a>(watch: &'a Value, choices: &Value, cap: u32) -> Option<&'a Value> {
    let input = tracks::version_input(watch, choices, cap)?;
    tracks::selected_version(watch, &select("version", &input)).filter(|file| startable(watch, file))
}

pub(crate) fn playback_editions(watch: &Value, cap: u32) -> Vec<Value> {
    let Some(mut input) = tracks::version_input(watch, &json!({}), cap) else { return vec![] };
    input["watch"].as_object_mut().unwrap().remove("user_data");
    list(&select("editions", &input)).iter().map(|cut| {
        let files = |key: &str| list(&cut[key]).iter()
            .filter_map(|id| tracks::selected_version(watch, id)).collect::<Vec<_>>();
        let originals: Vec<_> = files("files").into_iter().filter(|file| startable(watch, file)).collect();
        let mut edition = json!({
            "id":cut["id"], "label":cut["label"], "serverOrdered":cut["ordered"],
            "fileIds":files("all").iter().map(|file| &file["file_id"]).collect::<Vec<_>>(),
            "versions":originals
        });
        if let Some(auto) = tracks::selected_version(watch, &cut["auto"]).filter(|file|
            originals.iter().any(|other| other["file_id"] == file["file_id"])) {
            edition["auto"] = auto.clone();
        } else if let Some(auto) = select_playback_version(&edition, &json!({}), cap).cloned() {
            edition["auto"] = auto;
        }
        edition
    }).filter(|e| !list(&e["versions"]).is_empty()).collect()
}

pub(crate) fn title_start(item: &Value, watch: Option<&Value>, choices: &Value, cap: u32) -> Value {
    let seconds = |value: &Value| value.as_f64().unwrap_or_default() / 1e7;
    let mut input = json!({"cap":cap,"choices":choices,
        "position":seconds(&item["UserData"]["PlaybackPositionTicks"]), "duration":seconds(&item["RunTimeTicks"])});
    if let Some(watch) = watch { input["watch"] = tracks::selection_watch(watch); }
    select("start", &input)
}

pub(crate) fn save_audio_preference(ui: &Ui, who: &Session, id: &str, track: &Value)
    -> impl std::future::Future<Output = Result<()>> + 'static
{
    let data = tracks::audio_preference(id, track, &track["index"]);
    let index = data["index"].as_i64().unwrap_or(-1);
    let done = ui.watches().write_audio(ui, who, id, Some((track.clone(), index)));
    async move { done.wait().await }
}

// Read outside the shared cache. Only the same page can accept the answer
// and only while its original Watch is still the exact cached read.
impl Watches {
    pub(super) async fn refresh_after_download(&self, ui: &Ui, who: &Session, item: &Value,
        previous: f64, accept: impl Fn() -> bool) -> Option<Value> {
        let id = item["Id"].as_str()?;
        let library = item["LibraryId"].as_str();
        let original = {
            let titles = self.titles.borrow();
            let (_, entry) = titles.get(id)?.iter().find(|(scope, entry)|
                scope.library.as_deref() == library && entry.owner.same_page_scope(who)
                    && entry.start == previous)?;
            entry.read.clone()
        };
        let start = self.elapsed();
        let device = ui.client().device_id().ok()?;
        let mut watch = titles::read_watch(ui.client(), who, id, library, &device).await.ok()?;
        if !normalize_content_id(&mut watch, id) || !watch["versions"].is_array()
            || ui.client().check(who).is_err() || !accept() { return None }
        watch["readAt"] = start.into();
        let mut titles = self.titles.borrow_mut();
        let entry = titles.get_mut(id)?.values_mut().find(|e|
            e.read.same(&original) && e.start == previous && e.owner.same_page_scope(who))?;
        let replacement = Pending::default();
        replacement.finish(Ok(watch.clone()));
        entry.read = replacement;
        entry.start = start;
        Some(watch)
    }
}
