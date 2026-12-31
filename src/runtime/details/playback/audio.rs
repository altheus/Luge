//! Options uses a catalog ordinal, the player a live track index. Both
//! write the same viewer preference, independent of file and library.
use super::{text, titles, Result, Session, Shared, Ui, Value, Watches};
use std::rc::Rc;

pub(crate) const FAILED: &str = "Couldn't save audio. Choose audio again in Options.";

// The catalog owns the scope. A Watch may confirm it but never redirect it.
pub(crate) fn key(item: &Value) -> &str {
    match text(&item["Type"]) {
        "Movie" | "Series" => text(&item["Id"]),
        "Episode" => text(&item["SeriesId"]),
        _ => "",
    }
}

fn matches_id(value: &Value, id: &str) -> bool {
    !id.is_empty() && (value == id || (value.is_number() && value.to_string() == id))
}

pub(crate) fn matches_watch(item: &Value, watch: &Value) -> bool {
    if !matches_id(&watch["content_id"], text(&item["Id"])) { return false }
    let series = &watch["series_id"];
    let absent = series.is_null() || series == "";
    match text(&item["Type"]) {
        "Movie" => absent && text(&item["SeriesId"]).is_empty(),
        "Episode" => !key(item).is_empty() && (absent || matches_id(series, key(item))),
        _ => false,
    }
}

pub(crate) enum Status {
    Saving(Shared<Result<()>>),
    Failed,
}

pub(super) struct Lane {
    owner: Session,
    id: String,
    done: Shared<Result<()>>,
    failed: bool,
}

impl Lane {
    fn matches(&self, who: &Session, id: &str) -> bool {
        if self.id != id { return false }
        if self.owner.temporary() || who.temporary() { return self.owner.same_login(who) }
        self.owner.server() == who.server() && self.owner.fields()["userId"] == who.fields()["userId"]
            && self.owner.fields()["profileId"] == who.fields()["profileId"]
    }
}

impl Watches {
    pub(crate) fn audio_status(&self, who: &Session, id: &str) -> Option<Status> {
        self.audio.borrow().iter().find(|lane| lane.matches(who, id)).map(|lane| {
            if lane.failed { Status::Failed } else { Status::Saving(lane.done.clone()) }
        })
    }

    // A prior login can order the next write, but its progress and failure
    // are not UI state for a replacement session.
    pub(crate) fn audio_label(&self, who: &Session, id: &str) -> Option<&'static str> {
        self.audio.borrow().iter().find(|lane| lane.id == id && lane.owner.same_page_scope(who))
            .map(|lane| if lane.failed { "Not saved" } else { "Saving…" })
    }

    pub(crate) fn audio_refusal(&self, who: &Session, item: &Value) -> Option<&'static str> {
        self.audio_status(who, key(item)).map(|status| match status {
            Status::Failed => FAILED,
            Status::Saving(_) => "Audio is still saving. Try Play again shortly.",
        })
    }

    pub(crate) fn audio_blocked(&self, ui: &Ui, who: &Session, item: &Value) -> bool {
        let Some(words) = self.audio_refusal(who, item) else { return false };
        ui.notice(words);
        true
    }

    pub(crate) fn forget_audio(&self, loan: Option<&Session>) {
        // An already dispatched write still orders a new sign-in to the same
        // profile. The old session cannot dispatch again or report an error.
        self.audio.borrow_mut().retain(|lane| !lane.failed || loan.is_some_and(|who| !lane.owner.same_login(who)));
    }

    // Reserve the tail at the press, before spawning. A later choice may
    // supersede an error, but cannot overtake the actual server request.
    pub(crate) fn write_audio(self: &Rc<Self>, ui: &Ui, who: &Session, id: &str,
        choice: Option<(Value, i64)>) -> Shared<Result<()>>
    {
        self.audio_revision.set(self.audio_revision.get().wrapping_add(1));
        let done = Shared::default();
        let previous = {
            let mut lanes = self.audio.borrow_mut();
            let previous = lanes.iter().position(|lane| lane.matches(who, id)).map(|i| lanes.swap_remove(i).done);
            lanes.push(Lane { owner: who.clone(), id: id.into(), done: done.clone(), failed: false });
            previous
        };
        let (cache, client, owner, id, signal) = (self.clone(), ui.client().clone(), who.clone(), id.to_owned(), done.clone());
        ui.spawn(async move {
            if let Some(previous) = previous { let _ = previous.wait().await; }
            let result = match choice {
                Some((track, index)) => titles::save_series_audio(&client, &owner, &id, &track, index).await,
                None => titles::clear_series_audio(&client, &owner, &id).await,
            }.map(|_| ());
            let mut lanes = cache.audio.borrow_mut();
            if let Some(i) = lanes.iter().position(|lane| lane.done.same(&signal)) {
                if result.is_err() && client.check(&owner).is_ok() {
                    lanes[i].failed = true;
                } else {
                    let finished = lanes.swap_remove(i);
                    // A retired session reports Changed even when the server
                    // committed. Refresh any read made under the same profile.
                    for entries in cache.titles.borrow_mut().values_mut() {
                        for entry in entries.values_mut() {
                            if finished.matches(&entry.owner, &entry.audio_key) { entry.stale_audio = true; }
                        }
                    }
                }
            }
            signal.finish(result);
        });
        done
    }
}

#[derive(Debug, PartialEq)]
pub(crate) enum Replay {
    Auto,
    Saved(Value, i64),
    Fallback { file: Value, track: Option<i64>, notice: String },
}

// A fresh Watch only gives us the server's default. Reopen a saved pick
// using its probe signature and ordinal when that default can be ambiguous.
// The catalog, never the Watch response, supplies the preference scope.
pub(crate) async fn replay(ui: &Ui, who: &Session, item: &Value, watch: &Value,
    choices: &Value, opening: &Value) -> Result<Replay>
{
    use super::Error;
    let cache = ui.watches();
    let id = key(item);
    if let Some(words) = cache.audio_refusal(who, item) { return Err(Error::Plain(words)) }
    if !choices["audioIndex"].is_null() || who.temporary() || !matches_watch(item, watch) {
        return Ok(Replay::Auto)
    }
    let Some(file) = crate::silo::automatic_version(opening, watch, &mut choices.clone()) else { return Ok(Replay::Auto) };
    if !crate::silo::needs_audio_preference(file) { return Ok(Replay::Auto) }
    if matches!(id, "" | "." | "..") || id.chars().any(char::is_control) { return Err(Error::invalid()) }
    let revision = cache.audio_revision.get();
    let path = format!("/audio-prefs/{}", crate::silo::encoded(id));
    let reply = ui.client().get(who, path).await;
    ui.client().check(who)?;
    if revision != cache.audio_revision.get() { return Err(Error::Changed) }
    let fallback = |track: Option<(i64, &Value)>| {
        let notice = match track {
            Some((_, row)) => format!("Your saved audio isn't in this version. Playing {}.",
                crate::runtime::prefs::labels::playback_audio(row)),
            None => "Saved audio unavailable. Using automatic audio selection.".into(),
        };
        Ok(Replay::Fallback { file: file["file_id"].clone(), track: track.map(|(at, _)| at), notice })
    };
    let pref = match reply {
        Ok(pref) => pref,
        Err(e) if e.answered(404) => return Ok(Replay::Auto),
        Err(Error::Changed) => return Err(Error::Changed),
        Err(_) => return fallback(None),
    };
    if !matches_id(&pref["series_id"], id) || !matches_id(&pref["profile_id"], text(&who.fields()["profileId"])) {
        return fallback(None)
    }
    if pref["audio_track_index"] == -1 { return Ok(Replay::Auto) }
    // A bare ordinal from another episode is not a stream ID on this one.
    let signature = &pref["track_signature"];
    if pref["audio_track_index"].as_u64().is_none() || !crate::silo::valid_signature(signature) {
        return fallback(None)
    }
    match crate::silo::saved_sound(file, &pref) {
        Some(at) => Ok(Replay::Saved(file["file_id"].clone(), at)),
        None => fallback(crate::silo::fallback_sound(file, signature)),
    }
}
