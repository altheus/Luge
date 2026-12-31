//! The only owner of the screen controllers. A core turn completes every
//! ready job and the effects it generates before the next external input.
#[cfg(test)]
mod tests;

use super::{
    browse::Browse, client::{AccountEvent, Client, Saved}, details::Details,
    entry::Entry, host::{Links, Native}, layout::Layout, phone::Phone, play::Play,
    settings::Settings, tasks::Tasks, transport::Transport, ui::{Effect, Ui},
};
use crate::{action::Action, view::{Message, Open}};
use serde_json::Value;
use std::{rc::Rc, sync::mpsc::Sender};

pub(super) struct Controllers {
    pub entry: Entry,
    pub browse: Browse,
    pub details: Details,
    pub play: Rc<Play>,
    pub phone: Rc<Phone>,
    pub settings: Rc<Settings>,
    layout: Layout,
}

pub(crate) struct Driver {
    owners: Rc<Controllers>,
    tasks: Tasks,
    ui: Ui,
    pub io: Transport,
    out: Sender<Message>,
}

impl Driver {
    pub fn new(native: Native, out: Sender<Message>) -> Self {
        let tasks = Tasks::default();
        let io = Transport::default();
        let saved = Rc::new(Saved::new(native.store.clone()));
        let client = Client::new(io.clone(), tasks.spawner.clone(), saved.clone());
        let ui = Ui::new(io.clone(), tasks.spawner.clone(), client, saved);
        let owners = Rc::new_cyclic(|weak| {
            let entry = Entry::new(ui.clone());
            let browse = Browse::new(ui.clone());
            let details = Details::with_browse(ui.clone(),browse.clone());
            let links = Rc::new(Links {
                owners: weak.clone(), ui: ui.clone(), native,
                entry: entry.clone(), browse: browse.clone(), details: details.clone(),
            });
            Controllers {
                settings: Settings::new(ui.clone(), links.clone()),
                phone: Phone::new(ui.clone(), links.clone()),
                play: Play::new(ui.clone(), links),
                layout: Layout::new(ui.clone(), browse.clone()),
                entry, browse, details,
            }
        });
        ui.bind_room_player(&owners.play);
        let home = Rc::downgrade(&owners);
        ui.bind_recent(move |who| home.upgrade().map(|o| o.browse.recent_home_rails(who)).unwrap_or_default());
        Self { owners, tasks, ui, io, out }
    }

    pub fn show(&self, (kind, id): &Open, depth: usize, returning: bool) {
        let c = &self.owners;
        c.entry.on_show(kind);
        c.phone.on_show(kind);
        c.settings.on_show(kind);
        c.browse.on_show(kind);
        c.layout.on_show(kind);
        self.ui.begin_level(kind, id, depth, returning);
        // Title restoration reads the destination depth and Back flag.
        c.details.on_show(kind);
        if kind == "settings" {
            c.settings.show();
        } else if !(c.entry.show(kind, id) || c.browse.show(kind, id) ||
                    c.details.show(kind, id) || c.layout.show(kind, id)) {
            self.ui.failed(kind, id, "This page couldn't be loaded.");
        }
    }

    /// The renderer can only select a page action. Only the native phone
    /// and film channels below can supply device or playback events.
    pub fn action(&self, action: Action) {
        let c = &self.owners;
        let name = action.name.as_str();
        let args = action.args.as_slice();
        match name {
            "choose" => {
                if let [revision, index] = args {
                    if let (Some(r), Some(i)) = (revision.as_u64(), index.as_u64().and_then(|n| n.try_into().ok())) {
                        self.ui.choose(r, i);
                    }
                }
            }
            "panelBack" => if let [revision] = args {
                if let Some(r) = revision.as_u64() { self.ui.panel_back(r); }
            },
            _ => {
                if !(c.entry.action(name, args) || c.browse.action(name, args) ||
                    c.details.action(name, args) || c.settings.action(name, args) ||
                    c.layout.action(name, args) || c.phone.action(name, args)) {
                    crate::say("core: unknown page action");
                }
            }
        }
    }

    pub fn background(&self) {
        self.ui.cancel_room();
        #[cfg(feature = "player")]
        self.owners.settings.cancel_homebrew();
    }

    pub fn wire(&self, message: &Value) { self.owners.phone.wire(message); }

    pub fn film(&self, message: &Value) {
        if message["is"] == "devices" { self.owners.phone.devices(message); }
        else { self.owners.play.event(message); }
    }

    fn account(&self, event: AccountEvent) {
        let c = &self.owners;
        match event {
            AccountEvent::UnsavedRenewal => self.ui.notice("Couldn't save this sign-in. You may need to sign in again after closing Luge."),
            AccountEvent::UnsavedExpiry => self.ui.notice("This sign-in expired. Luge couldn't update the saved account."),
            AccountEvent::Expired { server, user } => {
                c.phone.expired(&server, &user);
                c.entry.expired(&server, &user);
            }
            AccountEvent::ForgetHomeRails { server, user } => c.browse.forget_home_rails(&server, &user),
        }
    }

    fn effect(&self, effect: Effect) {
        let c = &self.owners;
        match effect {
            Effect::Page(kind, id, data) => {
                let message = Message::read(&kind, id.clone(), &data.to_string()).unwrap_or_else(|_| {
                    crate::say("core: invalid page message");
                    Message::Failed((kind, id), "This page couldn't be loaded.".into())
                });
                let _ = self.out.send(message);
            }
            Effect::Failed(kind, id, words) => { let _ = self.out.send(Message::Failed((kind, id), words)); }
            Effect::Notice(words) => { let _ = self.out.send(Message::Notice(words)); }
            Effect::Show(kind, id) => {
                let again = self.ui.at(&kind, &id);
                let depth = if again { self.ui.depth() } else { 1 };
                self.show(&(kind, id), depth, again);
            }
            Effect::Action(name, args) => self.action(Action { name, args }),
            Effect::Play(who, item, start, choices) => c.play.start(who, item, start, choices),
            Effect::PlayReady(who, item, start, choices, watch) => c.play.start_ready(who, item, start, choices, watch),
            Effect::ShuffleReady(who, pick, watch, count) => c.play.start_shuffle(who, pick, watch, count),
            Effect::Language(choice) => { let _ = self.out.send(Message::Language(choice)); }
            Effect::Forget => {
                let _ = self.out.send(Message::Language(None));
                self.ui.cancel_room();
                c.entry.forget();
                c.phone.forget();
                c.play.forget();
                c.settings.forget();
                c.browse.forget();
                c.layout.forget();
                c.details.forget();
            }
            Effect::Bar => c.browse.bar(),
            Effect::RestrictViewer => {
                crate::perf::reset();
                c.entry.restrict_viewer();
            }
            Effect::PhonesAway => c.phone.away(),
            Effect::PhonesFor => {
                if c.entry.allows_phone_rebind() { c.phone.viewer_for(); }
                else { c.phone.away(); }
            }
            Effect::DropPlay => c.play.drop_play(false),
            Effect::Youtube(key) => crate::youtube(&key),
        }
    }

    pub fn drain(&mut self) {
        // A task can cause expiry and draw a page in the same poll. Resolve
        // account changes first, so an obsolete page can never leave Ui.
        loop {
            self.tasks.drain();
            if let Some(event) = self.ui.saved().event() { self.account(event); }
            else if let Some(effect) = self.ui.take() { self.effect(effect); }
            else { return }
        }
    }
}
