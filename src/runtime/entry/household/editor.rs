use super::*;
use crate::localize::{Language, Key};

#[derive(Clone, Copy)]
pub(super) enum Field {
    Name, Avatar, Pin, Child, Rating, Age, Require, Quality, Libraries, Exclusions, Requests, Save, Delete, Allowances,
}

impl Form {
    fn title(&self) -> &'static str {
        if self.id.is_some() { "Edit Profile" } else { "New Profile" }
    }

    fn preview(&self, server: &str, now: u64) -> Value {
        let name = self.name.trim();
        let link = avatars::preview_image(self.avatar.as_deref(), self.image.as_deref(), &self.groups, now);
        let image = avatars::url(server, self.avatar.as_deref(), link);
        let initial = avatars::avatar_text(self.avatar.as_deref(), &self.name);
        json!({"kind":"profiles","title":self.title(),"text":"Profile preview","people":[{
            "id":"tile","name":if name.is_empty() {"Your Name"} else {name},"image":image,"initial":initial}]})
    }

    fn tile(&self, id: &str) -> Option<&Value> {
        let group = avatars::shown_category(&self.groups, self.category.as_deref(), None)?;
        rows(&group["presets"]).iter().find(|p| avatars::preset_ref(text(p,"id")) == id)
    }

    fn libraries_label(&self) -> String {
        if !self.access.restricted { return "All".into(); }
        let names = self.access.allowed.iter().filter_map(|id| {
            let item = self.libraries.as_ref()?.iter().find(|row| row["id"] == *id)?;
            item["name"].as_str().filter(|s| !s.is_empty())
        }).collect::<Vec<_>>().join(", ");
        if names.is_empty() { "None chosen".into() } else { names }
    }

    pub(super) fn panel(&self, primary: &str, language: Language) -> (Value, Vec<Field>) {
        use Field::*;
        let mut lines = Vec::new();
        let mut fields = Vec::new();
        let mut add = |field, line| { fields.push(field); lines.push(line); };
        add(Name, json!({"label":"Name","value":self.name,"more":true}));
        if !self.groups.is_empty() { add(Avatar, json!({"label":"Avatar","value":"","more":true})); }
        let pin = if !self.pin_on { "Off" } else if self.pin.is_empty() { "On" } else { "New PIN" };
        add(Pin, json!({"label":"PIN","value":pin,"more":true}));
        if self.id.as_deref() != Some(primary) {
            add(Child, json!({"label":"Child Profile","on":self.access.is_child}));
        }
        add(Rating, json!({"label":"Maximum rating","value":self.access.rating.as_deref().unwrap_or("Any"),"more":true}));
        if self.id.as_deref() != Some(primary) {
            if let Some(edit) = &self.caps {
                let caps = if self.busy { edit.confirmed() } else { edit.draft };
                if let Some(age) = caps.age {
                    add(Age, json!({"limit":true,"label":language.word(Key::LugeLimitAge),"under":limits::label(language,age.into()),"more":!self.busy}));
                    if let Some(required) = caps.require.filter(|_| age > 0) {
                        add(Require, json!({"limit":true,"label":language.word(Key::LugeLimitRequireAge),"on":required}));
                    }
                }
                if let Some(q) = caps.quality {
                    add(Quality, json!({"limit":true,"label":language.word(Key::LugeLimitQuality),"under":limits::label(language,q),"more":!self.busy}));
                }
            }
            add(Libraries, json!({"label":"Libraries","value":self.libraries_label(),"more":true}));
        }
        if self.requests { add(Requests, json!({"label":"Allow requests","on":self.access.requests})); }
        if let Some(tags) = &self.tags {
            add(Exclusions, json!({"label":"Excluded tags","value":tags.len().to_string(),"more":true}));
        }
        let label = if self.busy { "Saving…" } else if self.id.is_some() { "Save Changes" } else { "Create Profile" };
        add(Save, json!({"label":label}));
        if self.id.as_deref().is_some_and(|id| id != primary) {
            add(Delete, json!({"label":"Delete Profile","danger":true}));
            if self.allowance_target(primary).is_some() {
                add(Allowances, json!({"label":"Allowed titles and collections","more":true}));
            }
        }
        (json!({"title":self.title(),"text":self.error,"at":self.at,"lines":lines}), fields)
    }
}

impl Entry {
    pub(in crate::runtime::entry) fn editor(&self, redraw: bool) {
        if redraw {
            let now = self.ui.now() / 1000;
            let stale = self.form(|f| avatars::preview_expires_at(f.avatar.as_deref(), f.image.as_deref(), &f.groups)
                .is_some_and(|end| f.last_avatar_refresh < end && end <= now));
            if stale == Some(true) {
                return self.refresh_avatars(|app| app.show_editor(true));
            }
        }
        self.show_editor(redraw);
    }

    pub(super) fn show_editor(&self, redraw: bool) {
        let Some((who, proof)) = self.manager() else { return };
        let Some((panel, fields)) = self.form(|f| f.panel(text(&proof,"id"), self.ui.language())) else { return };
        if redraw {
            self.advance();
            self.state.borrow_mut().managing.mode = Mode::Preview;
            if let Some(page) = self.form(|f| f.preview(who.server(), self.ui.now() / 1000)) { self.draw(page); }
        }
        self.panel(panel, move |app, n| {
            if app.form(|f| { f.at = n; f.busy }) != Some(false) { return; }
            match fields.get(n) {
                Some(Field::Name) => app.rename(false),
                Some(Field::Avatar) => app.avatar_picker(None),
                Some(Field::Pin) => app.edit_pin(),
                Some(Field::Child) => app.change(|f| f.access.set_child(!f.access.is_child), false),
                Some(Field::Age) => app.limit_picker(true),
                Some(Field::Quality) => app.limit_picker(false),
                Some(Field::Require) => app.change(|f| {
                    if let Some(edit) = &mut f.caps { edit.draft.require = edit.draft.require.map(|r| !r); }
                }, false),
                Some(Field::Rating) => app.ratings(),
                Some(Field::Libraries) => app.libraries(),
                Some(Field::Exclusions) => app.exclusions(""),
                Some(Field::Requests) => app.change(|f| f.access.set_requests(!f.access.requests), false),
                Some(Field::Save) => app.save(),
                Some(Field::Delete) => app.remove_profile(),
                Some(Field::Allowances) => app.allowance_menu(),
                None => {}
            }
        }, |app| { app.ui.close(); app.management_list(""); });
    }

    pub(super) fn rename(&self, first: bool) {
        let Some(page) = self.form(|f| json!({"title":f.title(),"text":"Profile name","value":f.name,"label":"Done"}))
            else { return };
        self.ui.close();
        self.type_line(page, move |app, answer| {
            if let Some(name) = answer {
                let mut units = 0;
                let name = name.chars().take_while(|c| { units += c.len_utf16(); units <= 50 }).collect();
                app.change(|f| f.name = name, true);
            } else if first { app.management_list(""); } else { app.editor(true); }
        });
    }

    fn edit_pin(&self) {
        if self.form(|f| f.pin_on) != Some(true) { return self.new_pin(); }
        self.panel(json!({"title":"Profile PIN","lines":[{"label":"New PIN","more":true},{"label":"Remove PIN"}]}),
            |app,n| {
                if n == 0 { app.new_pin(); }
                else { app.change(|f| { f.pin_on = false; f.pin.clear(); }, false); }
            }, |app| app.editor(false));
    }

    fn new_pin(&self) {
        self.ui.close();
        self.type_line(json!({"title":"Profile PIN","text":"4 digits","secret":true,"label":"Done"}),
            |app, answer| match answer {
                Some(pin) if child::valid_pin(&pin) => app.change(|f| { f.pin_on = true; f.pin = pin; }, true),
                Some(_) => app.change(|f| f.error = "PIN must be 4 digits".into(), true),
                None => app.editor(true),
            });
    }

    fn ratings(&self) {
        let Some(rating) = self.form(|f| f.access.rating.clone()) else { return };
        let all: Vec<_> = access::RATINGS.into_iter().map(Some).chain([None]).collect();
        let at = all.iter().position(|v| *v == rating.as_deref()).map(|n| n as i32).unwrap_or(-1);
        let lines: Vec<_> = all.iter().map(|r| json!({"label":r.unwrap_or("Any"),
            "on":*r == rating.as_deref(),"round":true})).collect();
        self.panel(json!({"title":"Maximum rating","text":access::rating_caption(rating.as_deref()),"at":at,"lines":lines}),
            move |app,n| {
                if let Some(value) = all.get(n) {
                    app.change(|f| f.access.set_rating(value.map(str::to_owned)), false);
                }
            }, |app| app.editor(false));
    }

    fn libraries(&self) {
        let Some((allowed, libraries)) = self.form(|f| (f.access.clone(), f.libraries.clone())) else { return };
        let mut lines = vec![
            json!({"label":"All libraries","on":!allowed.restricted,"round":true}),
            json!({"label":"Choose libraries","on":allowed.restricted,"round":true}),
        ];
        let words = if libraries.is_none() { "Couldn't load libraries." } else { "" };
        let mut ids = Vec::new();
        if allowed.restricted {
            for library in libraries.into_iter().flatten() {
                let Some(id) = library["id"].as_u64() else { continue };
                ids.push(id);
                lines.push(json!({"label":library["name"],"on":allowed.allowed.contains(&id)}));
            }
        }
        self.panel(json!({"title":"Libraries","text":words,"lines":lines}), move |app,n| {
            app.form(|f| {
                f.error.clear();
                if n < 2 { f.access.set_restricted(n == 1); }
                else if let Some(&id) = ids.get(n-2) { f.access.set_library(id, !f.access.allowed.contains(&id)); }
            });
            app.libraries();
        }, |app| app.editor(false));
    }

    pub(in crate::runtime::entry) fn avatar_picker(&self, browsed: Option<&str>) {
        let now = self.ui.now() / 1000;
        let stale = self.form(|f| avatars::shown_category(&f.groups, browsed, f.avatar.as_deref())
            .is_some_and(|group| rows(&group["presets"]).iter().filter_map(avatars::expires_at).any(|end| end <= now)));
        if stale != Some(true) { return self.show_avatars(browsed) }

        let category = browsed.map(str::to_owned);
        self.refresh_avatars(move |app| app.show_avatars(category.as_deref()));
    }

    fn refresh_avatars(&self, done: impl FnOnce(&Entry) + 'static) {
        // Back returns to the editor and retires the read, including a 401 replay.
        let Some((who,_)) = self.manager() else { return };
        let step = self.advance();
        self.ui.close();
        // Count a failed or cancelled read too. A later expiry can renew
        // automatically, and the user can still explicitly reopen the picker.
        self.form(|f| f.last_avatar_refresh = self.ui.now() / 1000);
        self.state.borrow_mut().managing.mode = Mode::RefreshingAvatars;
        self.wait("Loading avatars");
        let app = self.clone();
        self.ui.spawn(async move {
            let current = || step == app.step() && app.manager().is_some();
            let reply = app.ui.client().guarded(&who, "avatarCatalog", json!({}), &current).await;
            if !current() { return }
            if let Ok(data) = reply {
                app.form(|f| avatars::renew_images(&mut f.groups, &data, app.ui.now() / 1000));
            }
            done(&app);
        });
    }

    fn show_avatars(&self, browsed: Option<&str>) {
        let Some((who,_)) = self.manager() else { return };
        let page = self.form(|f| {
            let Some(group) = avatars::shown_category(&f.groups, browsed, f.avatar.as_deref()) else { return Value::Null };
            f.category = Some(text(group,"id").into());
            f.category_shown_at = self.ui.now() / 1000;
            let people: Vec<_> = rows(&group["presets"]).iter().map(|p| {
                let id = avatars::preset_ref(text(p,"id"));
                let image = avatars::url(who.server(), Some(&id), p["imageUrl"].as_str());
                let initial = text(p,"label").chars().take(1).collect::<String>();
                json!({"id":id,"name":"","image":image,"initial":initial})
            }).collect();
            let mut actions: Vec<_> = f.groups.iter().filter(|g| g["id"] != group["id"])
                .map(|g| json!([g["label"],format!("avatarsOf:{}",text(g,"id"))])).collect();
            actions.extend([json!(["No avatar","noAvatar"]),json!(["Cancel","avatarBack"])]);
            json!({"kind":"profiles","small":true,"title":"Choose an avatar","text":group["label"],
                "people":people,"actions":actions})
        });
        if let Some(page) = page.filter(Value::is_object) {
            self.ui.close();
            self.advance();
            self.state.borrow_mut().managing.mode = Mode::Avatar;
            self.draw(page);
        }
    }

    pub(in crate::runtime::entry) fn set_avatar(&self, id: Option<&str>) {
        // The larger preview needs its own fetch. Renew only if the tile
        // expired while visible, never retry a failed read on selection.
        if let Some(id) = id {
            let now = self.ui.now() / 1000;
            let stale = self.form(|f| f.tile(id).and_then(avatars::expires_at)
                .is_some_and(|end| f.category_shown_at < end && end <= now));
            if stale == Some(true) {
                let id = id.to_owned();
                return self.refresh_avatars(move |app| app.apply_avatar(Some(&id)));
            }
        }
        self.apply_avatar(id);
    }

    fn apply_avatar(&self, id: Option<&str>) {
        self.form(|f| {
            if let Some(id) = id {
                let item = f.tile(id)?;
                let image = item["imageUrl"].as_str().map(str::to_owned);
                f.avatar = Some(id.into());
                f.image = image;
            } else {
                f.avatar = None;
                f.image = None;
            }
            Some(())
        });
        self.editor(true);
    }
}
