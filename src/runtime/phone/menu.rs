use super::{devices::{Device, Directory}, *};
use std::collections::BTreeSet;

pub(super) struct Adapter(pub(super) Weak<Phone>);

impl Screens for Adapter {
    fn available(&self) -> bool {
        self.0.upgrade().is_some_and(|app| app.viewer().is_some() && app.state.borrow().available)
    }

    fn launch(&self, item: &Value) -> Option<Rc<dyn Fn()>> {
        if !matches!(text(item, "Type"), "Movie" | "Episode") { return None; }
        let app = self.0.upgrade()?;
        let menu = app.menu()?;
        if !menu.data.launch || !menu.data.devices.iter().any(|d| d.id != menu.data.mine && idle(d)) {
            return None;
        }
        let (weak, item) = (self.0.clone(), item.clone());
        Some(Rc::new(move || {
            if let Some(app) = weak.upgrade() {
                menu.show(&app, Screen::Launch(item.clone()));
            }
        }))
    }
}

fn idle(device: &Device) -> bool {
    device.session.as_deref().is_none_or(str::is_empty)
}

fn timing(d: &Device) -> String {
    let seconds = d.position.unwrap_or_default().max(0.0).floor() as u64;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

fn act(source: &Device, name: &str) -> Value {
    json!({"action":name,"source":source.id,"session":source.session})
}

#[derive(Clone)]
struct Menu {
    viewer: Viewer,
    // Preserve the original opaque target and session IDs across redraws.
    data: Rc<Directory>,
}

#[derive(Clone)]
enum Screen {
    Root,
    Controls(usize),
    Targets(usize, &'static str),
    Group(Option<usize>, BTreeSet<usize>),
    Stop(usize),
    Delete(usize),
    Launch(Value),
}

enum Action {
    Close,
    Reopen,
    Visit(Screen),
    Send(Value),
    Launch(Value, String),
    Notice(&'static str),
}

struct Panel {
    page: Value,
    actions: Vec<Action>,
    back: Action,
}

impl Panel {
    fn new(title: &str, body: &str, back: Action) -> Self {
        Self { page: json!({"title":title,"text":body,"lines":[]}), actions: Vec::new(), back }
    }

    fn line(&mut self, line: Value, action: Action) {
        self.page["lines"].as_array_mut().expect("menu lines").push(line);
        self.actions.push(action);
    }
}

impl Phone {
    fn menu(&self) -> Option<Menu> {
        let viewer = self.viewer()?;
        let data = Rc::new(self.directory(&viewer)?);
        Some(Menu { viewer, data })
    }

    pub(super) fn open_screens(&self) {
        let Some(menu) = self.menu() else { return self.changed() };
        menu.show(self, Screen::Root);
    }

    fn changed(&self) {
        self.ui.close();
        self.ui.notice("The available screens changed. Try again.");
    }

    fn send_operation(&self, viewer: &Viewer, mut order: Value) {
        self.ui.close();
        if !self.current(viewer) { return; }
        order["do"] = "deviceOperation".into();
        order["epoch"] = viewer.epoch.into();
        let wait = matches!(text(&order, "action"), "move" | "launch" | "add");
        if self.host.film(order) != true { return self.changed(); }
        if wait { self.ui.notice("Waiting for the other screen…"); }
    }

    fn send_title(&self, viewer: Viewer, item: Value, target: String) {
        let (weak, panel) = (self.weak.clone(), self.ui.current_panel());
        self.ui.spawn(async move {
            let Some(app) = weak.upgrade() else { return };
            let waiting = || panel != 0 && app.ui.current_panel() == panel && app.current(&viewer);
            if !waiting() { return; }
            if app.ui.watches().audio_blocked(&app.ui, &viewer.who, &item) {
                return app.ui.close();
            }
            let detail = playback::get_watch_detail(&app.ui, &viewer.who, &item, false).await;
            if !waiting() { return; }
            let Ok(watch) = detail else {
                app.ui.close();
                return app.ui.notice("Couldn't load this title.");
            };
            let cap = app.ui.resolution();
            let version = playback::select_playback_version(&watch, &json!({}), cap);
            let Some(file) = version.filter(|f| {
                let total = &f["presentation_part_total"];
                total.as_f64().or_else(|| total.as_str()?.parse().ok()).unwrap_or(1.0) <= 1.0
            }) else {
                app.ui.close();
                return app.ui.notice("Choose a single-file version to play on another screen.");
            };
            let id = file["file_id"].as_str().map(str::to_owned).unwrap_or_else(|| file["file_id"].to_string());
            let start = playback::title_start(&item, Some(&watch), &json!({}), cap);
            let mut order = json!({"action":"launch","item":item["Id"],"file":id,"targets":[target]});
            if let Some(position) = start.get("startPosition") { order["position"] = position.clone(); }
            if let Some(audio) = file.get("effective_audio_track_index") { order["audio"] = audio.clone(); }
            app.send_operation(&viewer, order);
        });
    }
}

impl Menu {
    fn name<'a>(&self, device: &'a Device) -> &'a str {
        if device.id == self.data.mine { "This TV" }
        else if device.name.is_empty() { "Other screen" }
        else { &device.name }
    }

    fn run(&self, app: &Phone, action: &Action) {
        if !app.current(&self.viewer) { return; }
        match action {
            Action::Close => app.ui.close(),
            Action::Reopen => app.open_screens(),
            Action::Visit(screen) => self.show(app, screen.clone()),
            Action::Send(order) => app.send_operation(&self.viewer, order.clone()),
            Action::Launch(item, target) => app.send_title(self.viewer.clone(), item.clone(), target.clone()),
            Action::Notice(words) => app.ui.notice(words),
        }
    }

    fn show(&self, app: &Phone, screen: Screen) {
        if !app.current(&self.viewer) { return; }
        let panel = match screen {
            Screen::Root => self.root(),
            Screen::Controls(i) => self.controls(i),
            Screen::Targets(i, action) => self.targets(i, action),
            Screen::Group(source, members) => self.group(source, members),
            Screen::Stop(i) => self.stop(i),
            Screen::Delete(i) => self.delete(i),
            Screen::Launch(item) => {
                let mut panel = Panel::new("Play on Another Screen", "", Action::Close);
                for to in self.data.devices.iter().filter(|d| idle(d) && d.id != self.data.mine) {
                    panel.line(json!({"label":self.name(to)}), Action::Launch(item.clone(), to.id.clone()));
                }
                panel
            }
        };
        let Panel { page, actions, back } = panel;
        if actions.is_empty() { return app.changed(); }
        let (weak, menu) = (app.weak.clone(), self.clone());
        let (other, previous) = (weak.clone(), menu.clone());
        app.ui.panel(page, move |index| {
            if let (Some(phone), Some(action)) = (weak.upgrade(), actions.get(index)) { menu.run(&phone, action); }
        }, Some(Rc::new(move || {
            if let Some(phone) = other.upgrade() { previous.run(&phone, &back); }
        })));
    }

    fn root(&self) -> Panel {
        let d = &self.data;
        let idle_names: Vec<_> = d.devices.iter().filter(|v| idle(v) && v.id != d.mine)
            .map(|v| self.name(v)).collect();
        let words = if idle_names.is_empty() { "Only screens using this profile appear here.".into() }
            else { format!("Ready to play on {}.", idle_names.join(", ")) };
        let mut panel = Panel::new("Other Screens", &words, Action::Close);
        for (i, device) in d.devices.iter().enumerate().filter(|(_,v)| !idle(v)) {
            let under = format!("{} · {}{}", if device.paused { "Paused" } else { "Playing" },
                timing(device), if device.leader { " · Group leader" } else { "" });
            panel.line(json!({"label":self.name(device),"more":true,"under":under}), Action::Visit(Screen::Controls(i)));
        }
        if d.groups {
            for (i, group) in d.saved.iter().enumerate() {
                panel.line(json!({"label":group.name,"more":true,"under":"Saved group"}), Action::Visit(Screen::Delete(i)));
            }
            if d.devices.len() > 1 && d.devices.iter().any(|v| v.id == d.mine) {
                panel.line(json!({"label":"New Screen Group","more":true}), Action::Visit(Screen::Group(None, BTreeSet::new())));
            }
        }
        if panel.actions.is_empty() { panel.line(json!({"label":"Done"}), Action::Close); }
        panel
    }

    fn member(&self, from: &Device, to: &Device) -> bool {
        !idle(to) && to.group.as_deref().is_some_and(|g| !g.is_empty()) && to.group == from.group
    }

    fn multiple(&self, from: &Device) -> bool {
        self.data.devices.iter().filter(|d| self.member(from, d)).nth(1).is_some()
    }

    fn controls(&self, index: usize) -> Panel {
        let d = &self.data;
        let from = &d.devices[index];
        let position = from.position.unwrap_or_default();
        let words = format!("{} at {}", if from.paused { "Paused" } else { "Playing" }, timing(from));
        let mut panel = Panel::new(self.name(from), &words, Action::Reopen);
        let free = d.devices.iter().any(idle);
        if d.moves && free {
            panel.line(json!({"label":"Move Playback","more":true}), Action::Visit(Screen::Targets(index, "move")));
        }
        if d.groups && free {
            panel.line(json!({"label":"Add Screens","more":true}), Action::Visit(Screen::Group(Some(index), BTreeSet::new())));
            for group in &d.saved {
                let ready: Vec<_> = d.devices.iter().filter(|v| idle(v) && group.members.contains(&v.id)).collect();
                if ready.is_empty() { continue; }
                let under = ready.iter().map(|v| self.name(v)).collect::<Vec<_>>().join(", ");
                let mut send = act(from, "add");
                send["targets"] = Value::Array(ready.iter().map(|v| json!(v.id)).collect());
                panel.line(json!({"label":format!("Add {}",group.name),"under":under}), Action::Send(send));
            }
        }
        let (label, action) = if from.paused { ("Resume","play") } else { ("Pause","pause") };
        panel.line(json!({"label":label}), Action::Send(act(from, action)));
        for (label, at) in [("Back 10 Seconds",(position-10.0).max(0.0)), ("Forward 30 Seconds",position+30.0)] {
            let mut send = act(from, "seek");
            send["position"] = at.into();
            panel.line(json!({"label":label}), Action::Send(send));
        }
        if d.groups {
            let many = self.multiple(from);
            if many {
                panel.line(json!({"label":"Keep One Screen","more":true}), Action::Visit(Screen::Targets(index, "only")));
                panel.line(json!({"label":"Remove a Screen","more":true}), Action::Visit(Screen::Targets(index, "remove")));
            }
            let stop = if many { "Stop Everywhere" } else { "Stop Playback" };
            panel.line(json!({"label":stop,"danger":true}), Action::Visit(Screen::Stop(index)));
        }
        panel
    }

    fn targets(&self, index: usize, action: &str) -> Panel {
        let from = &self.data.devices[index];
        let title = match action { "move" => "Move Playback To", "only" => "Keep Playing On", _ => "Stop Playing On" };
        let mut panel = Panel::new(title, "", Action::Visit(Screen::Controls(index)));
        for to in &self.data.devices {
            if !(if action == "move" { idle(to) } else { self.member(from, to) }) { continue; }
            let mut send = act(from, action);
            send["targets"] = json!([to.id]);
            panel.line(json!({"label":self.name(to)}), Action::Send(send));
        }
        panel
    }

    fn group(&self, source: Option<usize>, members: BTreeSet<usize>) -> Panel {
        let back = source.map_or(Action::Reopen, |i| Action::Visit(Screen::Controls(i)));
        let mut panel = Panel::new(if source.is_some() { "Add Screens" } else { "New Screen Group" }, "", back);
        for (i, to) in self.data.devices.iter().enumerate() {
            if source.is_some() && !idle(to) { continue; }
            let mut next = members.clone();
            let selected = next.remove(&i);
            let action = if !selected && next.len() >= 16 { Action::Notice("A group can have up to 16 screens.") }
                else {
                    if !selected { next.insert(i); }
                    Action::Visit(Screen::Group(source, next))
                };
            panel.line(json!({"label":self.name(to),"on":selected}), action);
        }
        let label = if source.is_some() { "Play Together" } else { "Save Group" };
        let action = if members.is_empty() { Action::Notice("Choose at least one screen.") }
            else {
                let selected: Vec<_> = members.iter().map(|&i| &self.data.devices[i]).collect();
                let mut op = if let Some(i) = source { act(&self.data.devices[i], "add") }
                    else { json!({"action":"save_group","name":selected.iter().map(|v| self.name(v)).collect::<Vec<_>>().join(" + ")}) };
                op["targets"] = Value::Array(selected.iter().map(|v| json!(v.id)).collect());
                Action::Send(op)
            };
        panel.line(json!({"label":label,"value":members.len().to_string()}), action);
        panel
    }

    fn stop(&self, i: usize) -> Panel {
        let from = &self.data.devices[i];
        let (label, body) = if self.multiple(from) {
            ("Stop Everywhere", "This will stop playback on every screen in the group.".to_owned())
        } else { ("Stop Playback", format!("This will stop playback on {}.", self.name(from))) };
        let mut panel = Panel::new(&format!("{label}?"), &body, Action::Visit(Screen::Controls(i)));
        panel.line(json!({"label":"Cancel"}), Action::Visit(Screen::Controls(i)));
        panel.line(json!({"label":label,"danger":true}), Action::Send(act(from, "stop_all")));
        panel
    }

    fn delete(&self, i: usize) -> Panel {
        let group = &self.data.saved[i];
        let mut panel = Panel::new("Remove Group?", &group.name, Action::Reopen);
        panel.line(json!({"label":"Cancel"}), Action::Reopen);
        panel.line(json!({"label":"Remove Group","danger":true}),
            Action::Send(json!({"action":"delete_group","group":group.id})));
        panel
    }
}
