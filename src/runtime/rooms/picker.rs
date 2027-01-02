//! A host choosing or replacing what a lobby will watch: one page of recently added movies.
use super::*;
use std::{ future::{ Future, poll_fn }, pin::Pin, task::Poll };

/// One choice in progress, for the selection it was opened on.
pub(super) struct Picking { about: Chosen, stage: Stage }

/// Everything that names what a room has staged.
pub(super) type Chosen = [Value; 4];

pub(super) fn chosen(r: &Value) -> Chosen {
    ["selection_revision", "selected_content_id", "selected_file_id", "selected_library_id"].map(|key|r[key].clone())
}

enum Stage {
    Listing,
    /// No titles to show. Only the host asks again.
    Failed,
    Listed(Vec<Value>),
    Checking(Value),
    /// The proposed title, as the room stood when it was shown.
    Confirming(Proposal),
    /// Confirmed, and waiting for the service to say how the room stands now.
    Reading(Proposal),
    Saving { item: Value, file: String, deadline: u64 },
    /// The service kept another file; it is checked before it can be started.
    Verifying { deadline: u64 }
}

#[derive(Clone)]
struct Proposal { item: Value, file: String, generation: Value }

/// How long a sent choice may go unanswered before it is called unconfirmed.
#[cfg(not(test))]
const SAVE_WAIT: u64 = 10_000;
// Short enough for a test to sit out.
#[cfg(test)]
const SAVE_WAIT: u64 = 500;
pub(super) const UNCONFIRMED: &str = "Room update unconfirmed.";

/// The read or write a choice is waiting for. It is polled beside the socket.
pub(super) type Job<'a> = Pin<Box<dyn Future<Output = Result<Value>> + 'a>>;

/// Only a host-pick lobby's title can be staged from here. Nothing that is playing is replaced.
pub(super) fn may_choose(r: &Value, caps: &Value) -> bool {
    caps["staged_selection"] == true && host(r) && r["phase"] == "lobby" && r["selection_mode"] == "host_pick"
}

pub(super) fn staged(r: &Value) -> bool { !id(&r["selected_content_id"]).is_empty() }

type Send = mpsc::SyncSender<(Value, Action)>;

impl Owner {
    pub(super) async fn movies(&self) -> Result<Vec<Value>> {
        self.check()?;
        let library = self.ui.library(&self.who).map_err(|_|LOST)?;
        let options = json!({"type": "Movie", "sort": "added_at", "order": "desc", "limit": 24});
        let page = library.get_library_items_page(None, &options).await.map_err(|_|LOST)?;
        self.check()?;
        Ok(page["items"].as_array().into_iter().flatten()
            .filter(|item|item["Type"] == "Movie" && !id(&item["Id"]).is_empty()).cloned().collect())
    }

    /// Keeps a way back to the lobby on screen, except while a write is out.
    fn waiting(&self, r: &Value, words: Key, send: Option<&Send>) {
        let language = self.ui.language();
        let cancel = send.map(|send| {
            let (view, send) = (r.clone(), send.clone());
            Rc::new(move || { let _ = send.try_send((view.clone(), Action::PickBack)); }) as Rc<dyn Fn()>
        });
        let lines = if cancel.is_some() { vec![json!({"label": language.word(Key::CommonCancel) })] } else { vec![] };
        let chosen = cancel.clone();
        self.panel.set(self.ui.panel(json!({"title": "Watch Together", "caption": language.word(Key::WatchPartyPickerWatchTogether),
            "text": language.word(words), "lines": lines }),
            move |_| { if let Some(run) = &chosen { run() } }, Some(cancel.unwrap_or_else(||Rc::new(||{})))));
    }

    /// A panel about the choice, whose Back returns to the lobby.
    fn offer(&self, r: &Value, title: &str, caption: Key, text: String, lines: Vec<Value>, send: &Send) {
        let language = self.ui.language();
        let (view, chosen) = (r.clone(), send.clone());
        let (left, back) = (r.clone(), send.clone());
        self.panel.set(self.ui.panel(json!({"title": title, "caption": language.word(caption), "text": text, "at": 0, "lines": lines }),
            move |i| { let _ = chosen.try_send((view.clone(), Action::Pick(i))); },
            Some(Rc::new(move || { let _ = back.try_send((left.clone(), Action::PickBack)); }))));
    }

    fn titles(&self, r: &Value, items: &[Value], send: &Send) {
        let language = self.ui.language();
        let mut lines: Vec<_> = items.iter().map(|item|json!({"label": item["Name"], "value": id(&item["ProductionYear"]) })).collect();
        lines.push(json!({"label": language.word(Key::LugeRoomsClose) }));
        let heading = if staged(r) { Key::LugeRoomsChange } else { Key::LugeRoomsChoose };
        self.offer(r, "Choose a title", heading, language.word(Key::LugeRoomsRecentMovies).into(), lines, send);
    }

    fn failed_titles(&self, r: &Value, why: Key, send: &Send) {
        let language = self.ui.language();
        let lines = vec![json!({"label": language.word(Key::LugeRoomsRetry) }), json!({"label": language.word(Key::LugeRoomsClose) })];
        self.offer(r, "Choose a title", Key::LugeRoomsChoose, language.word(why).into(), lines, send);
    }

    /// Shows what is chosen now beside what would replace it. Cancel has the focus.
    fn confirm_title(&self, r: &Value, current: &str, proposed: &Value, send: &Send) {
        let language = self.ui.language();
        let heading = if staged(r) { Key::LugeRoomsChange } else { Key::LugeRoomsChoose };
        let text = if staged(r) { format!("{}: {current}", language.word(Key::LugeRoomsCurrent)) } else { String::new() };
        let lines = vec![json!({"label": language.word(Key::CommonCancel) }),
            json!({"label": language.word(Key::LugeRoomsConfirm), "under": proposed["Name"] })];
        self.offer(r, "Confirm title", heading, text, lines, send);
    }

    fn list(&self, lobby: &mut Lobby, r: &Value, send: &Send) {
        lobby.picking = Some(Picking { about: chosen(r), stage: Stage::Listing });
        self.waiting(r, Key::LugeRoomsLoading, Some(send));
    }

    pub(super) fn choose_title(&self, lobby: &mut Lobby, r: &Value, caps: &Value, send: &Send) {
        if may_choose(r, caps) { self.list(lobby, r, send) }
    }

    /// A row of whichever choice panel is up.
    pub(super) fn picked(&self, lobby: &mut Lobby, r: &Value, row: usize, send: &Send) {
        let Some(picking) = lobby.picking.as_mut() else { return };
        match &picking.stage {
            Stage::Listed(items) => {
                let Some(item) = items.get(row).cloned() else {
                    if row == items.len() { self.leave_titles(lobby) }
                    return
                };
                picking.stage = Stage::Checking(item);
                self.waiting(r, Key::LugeRoomsLoading, Some(send));
            }
            Stage::Failed if row == 0 => self.list(lobby, r, send),
            Stage::Failed => self.leave_titles(lobby),
            Stage::Confirming(proposal) if row == 1 => {
                picking.stage = Stage::Reading(proposal.clone());
                self.waiting(r, Key::LugeRoomsLoading, Some(send));
            }
            Stage::Confirming(_) => self.leave_titles(lobby),
            _ => {}
        }
    }

    pub(super) fn leave_titles(&self, lobby: &mut Lobby) {
        // A write already sent is seen through.
        if lobby.picking.as_ref().is_some_and(|p|matches!(p.stage, Stage::Saving { .. } | Stage::Verifying { .. })) { return }
        lobby.picking = None;
        lobby.drawn = Value::Null;
    }

    /// Drops a choice the room has moved on from.
    pub(super) fn check_titles(&self, lobby: &mut Lobby, r: &Value, caps: &Value) {
        let stale = lobby.picking.as_ref().is_some_and(|p| match &p.stage {
            // Our own write changes the selection before its reply arrives.
            Stage::Saving { .. } => !host(r),
            Stage::Confirming(shown) | Stage::Reading(shown) if shown.generation != r["generation"] => true,
            _ => !may_choose(r, caps) || p.about != chosen(r),
        });
        if !stale { return }
        // A title being confirmed is taken away with a word about why.
        if lobby.picking.as_ref().is_some_and(|p|matches!(p.stage, Stage::Confirming(_) | Stage::Reading(_))) {
            self.ui.notice(words(self.ui.language(), CHANGED_ROOM));
        }
        lobby.picking = None;
        lobby.drawn = Value::Null;
    }

    /// Advances the choice by at most one reply. Failures leave the room open.
    pub(super) async fn title_step<'a>(&'a self, lobby: &mut Lobby, job: &mut Option<Job<'a>>, room: &mut Room, caps: &Value, send: &Send) -> Result<()> {
        let Some(picking) = lobby.picking.as_mut() else { *job = None; return Ok(()) };
        if job.is_none() {
            *job = match &picking.stage {
                Stage::Listing => Some(Box::pin(async move { self.movies().await.map(Value::Array) })),
                Stage::Checking(item) => {
                    let item = item.clone();
                    Some(Box::pin(async move {
                        let (file, _) = self.file(&item, &json!({})).await?;
                        Ok(Value::String(file))
                    }))
                }
                Stage::Reading(_) => Some(room.read_again(self)),
                _ => None
            };
        }
        let Some(running) = job.as_mut() else { return Ok(()) };
        let reply = match poll_fn(|cx|Poll::Ready(running.as_mut().poll(cx))).await {
            Poll::Ready(reply) => reply,
            // A write with no answer is given up on, never sent again.
            Poll::Pending if matches!(picking.stage, Stage::Saving { deadline, .. } | Stage::Verifying { deadline } if self.ui.now() >= deadline) => Err(LOST),
            Poll::Pending => return Ok(())
        };
        *job = None;
        let language = self.ui.language();
        let failed = match (&picking.stage, reply) {
            (Stage::Listing, Ok(Value::Array(items))) if !items.is_empty() => {
                self.titles(&room.view, &items, send);
                picking.stage = Stage::Listed(items);
                return Ok(())
            }
            (Stage::Listing, reply) => {
                self.check()?;
                self.failed_titles(&room.view, if reply.is_ok() { Key::LugeRoomsNothing } else { Key::LugeRoomsStartFailed }, send);
                picking.stage = Stage::Failed;
                return Ok(())
            }
            (Stage::Checking(item), Ok(file)) => {
                // The room may have changed while the title was read.
                if !may_choose(&room.view, caps) || picking.about != chosen(&room.view) { words(language, CHANGED_ROOM) } else {
                    let proposal = Proposal { item: item.clone(), file: id(&file), generation: room.view["generation"].clone() };
                    self.confirm_title(&room.view, &lobby.title, &proposal.item, send);
                    picking.stage = Stage::Confirming(proposal);
                    return Ok(())
                }
            }
            (Stage::Checking(_), Err(SOURCE)) => language.word(Key::LugeRoomsTitleUnavailable),
            (Stage::Reading(proposal), Ok(reply)) => {
                let proposal = proposal.clone();
                room.adopt(reply)?;
                let r = &room.view;
                if !may_choose(r, caps) || picking.about != chosen(r) || proposal.generation != r["generation"] { words(language, CHANGED_ROOM) } else {
                    let content = proposal.item["Id"].clone();
                    let mut body = json!({"content_id": content, "file_id": proposal.file });
                    if let Some(library) = number(&proposal.item["LibraryId"]) { body["library_id"] = library.into() }
                    *job = Some(room.stage(self, body));
                    picking.stage = Stage::Saving { item: proposal.item, file: proposal.file, deadline: self.ui.now() + SAVE_WAIT };
                    self.waiting(&room.view, Key::LugeRoomsSaving, None);
                    return Ok(())
                }
            }
            (Stage::Saving { item, file, .. }, Ok(reply)) => {
                let (item, file) = (item.clone(), file.clone());
                let ours = reply["room"]["selected_content_id"] == item["Id"];
                // An older reply leaves a newer snapshot in place.
                room.adopt(reply)?;
                let r = &room.view;
                if !ours || r["selected_content_id"] != item["Id"] { words(language, CHANGED_ROOM) } else {
                    let kept = id(&r["selected_file_id"]);
                    if kept == file {
                        lobby.picking = None;
                        lobby.drawn = Value::Null;
                        return Ok(())
                    }
                    // The service may keep another file, to resume where a member left off.
                    picking.about = chosen(r);
                    *job = Some(Box::pin(async move {
                        self.file(&item, &json!({"fileId": kept, "pinsVersion": true})).await?;
                        Ok(Value::Null)
                    }));
                    picking.stage = Stage::Verifying { deadline: self.ui.now() + SAVE_WAIT };
                    self.waiting(&room.view, Key::LugeRoomsLoading, None);
                    return Ok(())
                }
            }
            (Stage::Verifying { .. }, Ok(_)) => language.word(Key::LugeRoomsOtherVersion),
            (Stage::Verifying { .. }, _) => {
                lobby.unplayable = Some(picking.about.clone());
                language.word(Key::LugeRoomsTitleUnavailable)
            }
            (_, Err(CHANGED_ROOM)) => words(language, CHANGED_ROOM),
            (_, Err(DENIED)) => language.word(Key::LugeRoomsUnavailable),
            // It is not sent again; the next snapshot says what happened.
            (Stage::Saving { .. }, _) => words(language, UNCONFIRMED),
            _ => language.word(Key::LugeRoomsStartFailed),
        };
        self.check()?;
        self.ui.notice(failed);
        lobby.picking = None;
        lobby.drawn = Value::Null;
        Ok(())
    }
}
