//! Manager verification never changes the active profile. It is valid
//! only within this chooser, for its original primary profile.
#[path = "allowances.rs"]
mod allowances;
mod editor;
mod exclusions;
mod save;
mod limits;

use super::*;
use crate::runtime::{account::access::{self, Limits}, catalog::browse, tasks::Shared};

#[derive(Default)]
pub(super) struct Management {
    pub(super) allowances: bool,
    proof: Option<Value>,
    mode: Mode,
    form: Option<Form>,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Mode {
    #[default]
    Off,
    List,
    Loading,
    Preview,
    RefreshingAvatars,
    Avatar,
}

#[derive(Default)]
struct Form {
    id: Option<String>,
    name: String,
    avatar: Option<String>,
    loaded_avatar: Option<String>,
    image: Option<String>,
    groups: Vec<Value>,
    category: Option<String>,
    category_shown_at: u64,
    last_avatar_refresh: u64,
    caps: Option<limits::Edit>,
    access: Limits,
    loaded: Limits,
    pin_on: bool,
    had_pin: bool,
    pin: String,
    profiles: Vec<Value>,
    requests: bool,
    tags: Option<Vec<String>>,
    loaded_tags: Vec<String>,
    libraries: Option<Vec<Value>>,
    error: String,
    busy: bool,
    at: usize,
}

impl Form {
    fn load(&mut self, found: &Value) -> Result<()> {
        self.name = text(found,"name").into();
        self.avatar = found["avatarEmoji"].as_str().filter(|s| !s.is_empty()).map(str::to_owned);
        self.loaded_avatar = self.avatar.clone();
        self.image = found["avatarUrl"].as_str().map(str::to_owned);
        self.pin_on = found["hasPin"].as_bool().ok_or_else(Error::invalid)?;
        self.had_pin = self.pin_on;
        self.access.is_child = found["isChild"].as_bool().ok_or_else(Error::invalid)?;
        self.access.rating = found["maxContentRating"].as_str().map(str::to_owned);
        self.access.restricted = found["libraryRestrictionsEnabled"].as_bool().ok_or_else(Error::invalid)?;
        self.access.allowed = found["allowedLibraryIds"].as_array().ok_or_else(Error::invalid)?.iter()
            .map(|v| v.as_u64().ok_or_else(Error::invalid)).collect::<Result<_>>()?;
        self.access.requests = found["requestsAllowed"].as_bool().ok_or_else(Error::invalid)?;
        if self.tags.is_some() {
            // A missing list on an existing profile cannot safely be replaced.
            self.tags = found["excludedTags"].as_array().and_then(|items|
                items.iter().map(|item| item.as_str().map(str::to_owned)).collect());
            self.loaded_tags = self.tags.clone().unwrap_or_default();
        }
        self.loaded = self.access.clone();
        Ok(())
    }
}

impl Entry {
    fn primary(&self) -> Option<Value> {
        profile::household_primary(&self.state.borrow().people).cloned()
    }

    fn manager(&self) -> Option<(Session, Value)> {
        if self.family_limited() { return None; }
        let who = self.chooser()?;
        let first = self.primary()?;
        let proof = self.state.borrow().managing.proof.clone()?;
        if proof["id"] != first["id"] || (first["hasPin"] == true && text(&proof, "token").is_empty()) {
            return None;
        }
        Some((who, proof))
    }

    pub(super) fn manage(&self, add: bool) {
        if self.family_limited() { return; }
        self.leave(if add { "add a profile" } else { "manage profiles" }, move |app| {
            let Some(first) = app.primary().filter(|_| app.chooser().is_some()) else {
                return app.choose("Select the primary profile to manage this household.");
            };
            if app.manager().is_some() {
                if add { app.edit(None); } else { app.management_list(""); }
                return;
            }
            app.state.borrow_mut().managing = Default::default();
            if first["hasPin"] == true { app.profile_pin(first, Some(add), ""); }
            else { app.unlock(&first, None, add); }
        });
    }

    pub(super) fn unlock(&self, first: &Value, token: Option<String>, add: bool) {
        if self.chooser().is_none() || self.primary().as_ref() != Some(first) { return; }
        let mut manager = json!({"id":first["id"]});
        if first["hasPin"] == true {
            let Some(token) = token.filter(|s| !s.is_empty()) else { return };
            manager["token"] = token.into();
        }
        self.state.borrow_mut().managing.proof = Some(manager);
        if add { self.edit(None); } else { self.management_list(""); }
    }

    fn management_list(&self, error: &str) {
        let Some((who,_)) = self.manager() else { return self.choose("") };
        self.advance();
        let people = {
            let mut s = self.state.borrow_mut();
            s.managing.mode = Mode::List;
            s.managing.form = None;
            profiles::tiles(who.server(), &s.people)
        };
        self.draw(json!({"kind":"profiles","title":"Manage Profiles","text":"Select a profile to change.",
            "error":error,"people":people,"actions":[["Done","doneManaging"],["Add profile","addProfile"]]}));
    }

    pub(super) fn management_pick(&self, id: &str) -> bool {
        let mode = self.state.borrow().managing.mode;
        match mode {
            Mode::Off => return false,
            Mode::List => {
                if self.state.borrow().people.iter().any(|p| p["id"] == id) { self.edit(Some(id.into())); }
            }
            Mode::Loading | Mode::RefreshingAvatars => {}
            Mode::Preview => self.editor(false),
            Mode::Avatar => self.set_avatar(Some(id)),
        }
        true
    }

    pub(super) fn management_back(&self) -> bool {
        let mode = self.state.borrow().managing.mode;
        match mode {
            Mode::Off => return false,
            Mode::List | Mode::Loading => self.choose(""),
            Mode::Preview => self.management_list(""),
            Mode::RefreshingAvatars => self.show_editor(true),
            Mode::Avatar => self.editor(true),
        }
        true
    }

    fn edit(&self, id: Option<String>) {
        let Some((who,_)) = self.manager() else { return };
        let Some(login) = self.account_lifetime() else { return };
        let step = self.advance();
        {
            let mut s = self.state.borrow_mut();
            s.managing.mode = Mode::Loading;
            s.managing.form = None;
        }
        self.wait(if id.is_some() { "Loading profile" } else { "New profile" });
        let libraries = Shared::default();
        let (reader, viewer, list) = (self.clone(), who.clone(), libraries.clone());
        self.ui.spawn(async move {
            let current = || step == reader.step() && reader.manager().is_some();
            let reply = reader.ui.client().guarded(&viewer, "assignableLibraries", json!({}), &current).await;
            let filtered = match reply {
                Ok(Value::Array(rows)) => Some(rows.into_iter()
                    .filter(|v| !browse::is_tv_hidden_media_type(text(v, "type"))).collect::<Vec<_>>()),
                _ => None,
            };
            list.finish(filtered);
        });
        let app = self.clone();
        self.ui.spawn(async move {
            let current = || step == app.step() && app.manager().is_some();
            let mut form = Form { id, ..Default::default() };
            let result = app.ui.client().guarded(&who, "editableProfiles", json!({}), &current).await;
            if !current() { return; }
            match result {
                Ok(data) => {
                    form.profiles = rows(&data["profiles"]).to_vec();
                    let Some(live) = observe_profiles(&app.ui, &who, &login, &form.profiles) else { return };
                    if live.fields()["profileIsChild"] != who.fields()["profileIsChild"] {
                        // This editor was authorized before the restriction.
                        // Retire its proof and return to the chooser.
                        app.advance();
                        let mut people = app.state.borrow().people.clone();
                        for person in &mut people {
                            if person["id"] == live.fields()["profileId"] { person["isChild"] = true.into(); }
                        }
                        return app.present_profiles(live, login, people, true, "");
                    }
                    if let (Some(id), Some((_, proof))) = (&form.id, app.manager()) {
                        form.caps = limits::Edit::read(&data, &proof, id, live.fields(), live.temporary() || app.locked());
                    }
                    form.requests = data["requestsAllowedSupported"] == true;
                    if data["excludedTagsSupported"] == true { form.tags = Some(vec![]); }
                    if data["farmAvatarsSupported"] == true {
                        let found = app.ui.client().guarded(&who, "avatarCatalog", json!({}), &current).await;
                        if !current() { return; }
                        form.groups = found.as_ref().map(avatars::picker_categories).unwrap_or_default();
                        if form.groups.is_empty() { form.groups = avatars::bundled_categories(); }
                    }
                }
                Err(e) if form.id.is_some() => return app.management_list(&e.text("Couldn't load this profile.")),
                Err(_) => {}
            }
            form.libraries = libraries.wait().await;
            if !current() { return; }
            let editing = form.id.is_some();
            if let Some(id) = &form.id {
                let Some(found) = form.profiles.iter().find(|p| p["id"] == id.as_str()).cloned()
                    else { return app.management_list("Profile not found") };
                if form.load(&found).is_err() { return app.management_list("Couldn't load this profile."); }
            }
            app.state.borrow_mut().managing.form = Some(form);
            // The initial load already requested the catalog.
            if editing { app.show_editor(true); } else { app.rename(true); }
        });
    }

    // These callbacks only transform local fields. Release the borrow
    // before navigation, dispatch, or returning to the async event loop.
    fn form<T>(&self, f: impl FnOnce(&mut Form) -> T) -> Option<T> {
        self.manager()?;
        self.state.borrow_mut().managing.form.as_mut().map(f)
    }

    #[cfg(test)]
    pub(super) fn age_avatar_tile(&self, id: &str, image: &str, shown_at: u64) {
        assert!(self.state.borrow().managing.mode == Mode::Avatar);
        self.form(|form| {
            let item = form.groups.iter_mut().flat_map(|g| g["presets"].as_array_mut().unwrap())
                .find(|p| p["id"] == id).unwrap();
            item["imageUrl"] = json!(image);
            form.category_shown_at = shown_at;
        }).unwrap();
    }

    #[cfg(test)]
    pub(super) fn age_avatar_preview(&self, profile: &str, catalog: &str) {
        assert!(self.state.borrow().front["kind"] == "type");
        self.form(|form| {
            let id = form.avatar.as_deref().unwrap().strip_prefix("preset:").unwrap();
            let item = form.groups.iter_mut().flat_map(|g| g["presets"].as_array_mut().unwrap())
                .find(|p| p["id"] == id).unwrap();
            item["imageUrl"] = json!(catalog);
            form.image = Some(profile.into());
        }).unwrap();
    }

    fn change(&self, f: impl FnOnce(&mut Form), redraw: bool) {
        self.form(|form| { form.error.clear(); f(form); });
        self.editor(redraw);
    }
}
