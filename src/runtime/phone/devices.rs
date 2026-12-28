//! The native directory owns polling, visibility, freshness and deadlines.
//! Only the active TV profile can dispatch or acknowledge a device task.
use super::*;
use serde::Deserialize;

#[derive(Clone, Deserialize)]
pub(super) struct Device {
    pub id: String,
    pub name: String,
    pub session: Option<String>,
    pub group: Option<String>,
    pub leader: bool,
    pub paused: bool,
    pub position: Option<f64>,
}

#[derive(Deserialize)]
pub(super) struct Group {
    pub id: String,
    pub name: String,
    pub members: Vec<String>,
}

#[derive(Deserialize)]
pub(super) struct Directory {
    pub mine: String,
    pub moves: bool,
    pub groups: bool,
    pub launch: bool,
    pub devices: Vec<Device>,
    pub saved: Vec<Group>,
}

impl Phone {
    pub(super) fn directory(&self, viewer: &Viewer) -> Option<Directory> {
        if !self.current(viewer) { return None; }
        let menu = self.host.film(json!({"do":"deviceMenu","epoch":viewer.epoch}));
        serde_json::from_value(menu).ok()
    }

    fn availability(&self, viewer: &Viewer) {
        let next = self.directory(viewer).is_some_and(|d| {
            d.devices.iter().any(|device| device.id != d.mine) || !d.saved.is_empty()
        });
        if !self.current(viewer) { return; }
        let previous = std::mem::replace(&mut self.state.borrow_mut().available, next);
        if previous != next { self.ui.action("devicesChanged", vec![]); }
    }

    pub(crate) fn devices(&self, message: &Value) {
        let Some(viewer) = self.viewer() else { return };
        if message["epoch"].as_u64() != Some(viewer.epoch) { return; }
        let id = message["id"].clone();
        let weak = self.weak.clone();
        match text(message, "task") {
            "request" => {
                let route = text(message, "route");
                if !matches!(route, "capabilities" | "sync" | "operations" | "responses") { return; }
                let refresh = route != "capabilities";
                let args = json!({"profile":viewer.who.profile(),"route":route,"body":message["body"]});
                self.ui.spawn(async move {
                    let Some(app) = weak.upgrade() else { return };
                    let current = || app.current(&viewer);
                    let reply = app.ui.client().guarded(&viewer.who, "deviceCall", args, &current).await;
                    if !current() { return; }
                    let mut answer = json!({"do":"deviceAnswer","epoch":viewer.epoch,"id":id});
                    match reply {
                        Ok(data) => { answer["status"] = 200.into(); answer["data"] = data; }
                        Err(e) => answer["status"] = e.status().unwrap_or_default().into(),
                    }
                    app.host.film(answer);
                    if refresh { app.availability(&viewer); }
                });
            }
            "open" => {
                let order = message["start"].clone();
                self.ui.spawn(async move {
                    let Some(app) = weak.upgrade() else { return };
                    if !app.current(&viewer) { return; }
                    if !app.open_device(&viewer, &id, &order).await && app.current(&viewer) {
                        app.host.film(json!({"do":"deviceFailed","epoch":viewer.epoch,"id":id}));
                    }
                });
            }
            "notice" => self.ui.notice(text(message, "words")),
            _ => {}
        }
    }

    async fn open_device(&self, viewer: &Viewer, id: &Value, order: &Value) -> bool {
        let content = text(order, "item");
        if content.is_empty() { return false; }
        let Ok(item) = titles::get_catalog_item(self.ui.client(), &viewer.who, content, None).await else { return false };
        let Some(choices) = device_choices(order, &item) else { return false };
        if !self.current(viewer) { return false; }
        if self.ui.watches().audio_blocked(&self.ui, &viewer.who, &item) { return false; }
        let ready = self.host.film(json!({"do":"deviceReady","epoch":viewer.epoch,"id":id}));
        if ready != true || !self.current(viewer) { return false; }
        self.host.start_remote(viewer.who.clone(), item, json!({"seek":order["position"]}), choices, order["remote"].clone());
        true
    }
}

fn device_choices(order: &Value, item: &Value) -> Option<Value> {
    if item["Id"] != order["item"] || !matches!(text(item, "Type"), "Movie" | "Episode") { return None; }
    if !order["episode"].is_null() {
        let series = text(&order["episode"], "series");
        if item["Type"] != "Episode" || series.is_empty() || item["SeriesId"] != series { return None; }
    }
    let mut choices = order["choices"].clone();
    let raw = choices["fileId"].as_str()?;
    let file = raw.parse::<u64>().ok()?;
    if file > 9_007_199_254_740_991 || file.to_string() != raw { return None; }
    choices["fileId"] = file.into();
    Some(choices)
}
