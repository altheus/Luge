use super::*;
use crate::runtime::library::discovery::request_artwork_url;
use std::cell::Cell;

#[derive(Default)]
pub(super) struct Requests {
    status: Value,
    discover: Vec<Value>,
    mine: Vec<Value>,
    known: HashMap<String, Value>,
    revision: u64,
    follow_updates: HashMap<String, bool>,
}

pub(super) fn may(status: &Value) -> bool {
    status["requests_enabled"] == true && status["allowed"] == true && status["state"] == "available"
}

const REFUSED: Error = Error::Plain("This profile can’t make requests here.");

fn id(item: &Value) -> String {
    format!("request:{}:{}", text(&item["mediaType"]), key(&item["tmdbId"]))
}

fn words(state: &Value, other: &Value) -> String {
    let source = [text(state),text(other),"pending"].into_iter().find(|s| !s.is_empty()).unwrap();
    let mut chars = source.chars();
    let first = chars.next().unwrap();
    format!("{}{}", first.to_uppercase(), chars.as_str()).replace('_', " ")
}

fn caption(year: &Value, label: &str) -> String {
    let year = key(year);
    [year.as_str(),label].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ")
}

impl Requests {
    // Following changes only the notification flag. Preserve the rest of
    // each result, including fresher details from a concurrent list read.
    fn set_following(&mut self, key: &str, on: bool) {
        if let Some(item) = self.known.get_mut(key) { item["following"] = on.into(); }
        for rail in &mut self.discover {
            if let Some(items) = rail["items"].as_array_mut() {
                for item in items {
                    if id(item) == key { item["following"] = on.into(); }
                }
            }
        }
    }

    fn item(&mut self, data: &Value) -> Value {
        let id = id(data);
        self.known.insert(id.clone(), data.clone());
        let label = if data["availability"] == "available" { "Available".to_string() }
            else if data["requestable"] == true { String::new() }
            else { words(&Value::Null, &data["reason"]) };
        let mut item = json!({"Id":id,"Name":data["title"],
            "Type":if data["mediaType"] == "series" { "Series" } else { "Movie" },
            "Overview":data["overview"],"CardCaption":caption(&data["year"],&label)});
        if let Some(year) = data.get("year") { item["ProductionYear"] = year.clone(); }
        for (from,to,size) in [("posterPath","PosterUrl","w342"),("backdropPath","BackdropUrl","w1280")] {
            let path = request_artwork_url(text(&data[from]));
            if !path.is_empty() { item[to] = path.replace("/t/p/w780/", &format!("/t/p/{size}/")).into(); }
        }
        item
    }

    fn own(&mut self, row: &Value) -> Value {
        let status = words(&row["state"], &row["status"]);
        let found = self.known.get(&id(row)).cloned().unwrap_or_else(|| {
            let reason = if text(&row["state"]).is_empty() { &row["status"] } else { &row["state"] };
            json!({"mediaType":row["mediaType"],"tmdbId":row["tmdbId"],"title":row["title"],"year":row["year"],
                "overview":"","availability":"missing","requestable":false,"reason":reason,"requestId":row["id"],"following":false})
        });
        let mut item = self.item(&found);
        item["CardCaption"] = caption(&row["year"], &status).into();
        item
    }

    fn rows(&mut self) -> Vec<Value> {
        let mut rows = vec![];
        for rail in self.discover.clone() {
            let items: Vec<_> = list(&rail["items"]).iter().map(|one| self.item(one)).collect();
            rows.push(json!({"id":rail["key"],"title":rail["title"],"items":items}));
        }
        let items: Vec<_> = self.mine.clone().iter().map(|one| self.own(one)).collect();
        rows.insert(0, json!({"id":"mine","title":"Your Requests","items":items}));
        rows
    }
}

#[derive(Clone, Copy)]
enum Action { Go, Create, Follow, Cancel, Remove, Close }

struct Dialog {
    page: Page,
    id: String,
    busy: Cell<bool>,
}

impl Browse {
    fn draw_requests(&self, p: &Page) -> Result<()> {
        let cards = self.ui.cards(&p.who)?;
        let rails = self.state.borrow_mut().requests.rows();
        let mut rows = vec![];
        for (i,rail) in rails.iter().enumerate() {
            let mut row = cards.borrow_mut().row(rail, true)?;
            if i == 0 {
                row["cards"].as_array_mut().unwrap().insert(0, json!({
                    "hold":null,"id":"search","open":["grid","requestsearch"],"title":"Search",
                    "meta":"Movies and series","image":"","progress":0,"watched":false,
                    "hero":{"title":"Requests","logo":"","chip":"","parts":[],"backdrop":"","left":null,
                        "overview":"Ask for a movie or series that isn't in your library yet."}
                }));
            }
            if !list(&row["cards"]).is_empty() { rows.push(row); }
        }
        self.ui.page("rails", "requests", json!({"rows":rows}));
        Ok(())
    }

    pub(super) async fn requests_page(&self, p: &Page) -> Result<()> {
        if childs_app(p.who.fields()) { return Err(REFUSED) }
        if !self.state.borrow().requests.discover.is_empty() { self.draw_requests(p)?; }
        let api = self.ui.library(&p.who)?;
        self.state.borrow_mut().requests.follow_updates.clear();
        let status = api.get_requests_feature_status().await?;
        if !self.current(p) { return Err(Error::Changed) }
        if !may(&status) {
            self.state.borrow_mut().requests = Requests::default();
            return Err(REFUSED)
        }
        let revision = {
            let mut state = self.state.borrow_mut();
            state.requests.status = status;
            state.requests.revision
        };
        let (discover,mine) = pair(api.get_requests_discover(),api.get_my_requests()).await?;
        if !self.current(p) { return Err(Error::Changed) }
        {
            let mut state = self.state.borrow_mut();
            if state.requests.revision != revision { return Ok(()) }
            state.requests.discover = list(&discover).to_vec();
            state.requests.mine = list(&mine).to_vec();
            for (key,on) in std::mem::take(&mut state.requests.follow_updates) {
                state.requests.set_following(&key,on);
            }
        }
        self.draw_requests(p)
    }

    pub(super) fn request_items(&self, rows: &[Value]) -> Vec<Value> {
        let mut state = self.state.borrow_mut();
        rows.iter().map(|row| state.requests.item(row)).collect()
    }

    pub(super) fn request(&self, key: &str) {
        let Ok(p) = self.page() else { return };
        if childs_app(p.who.fields()) { return }
        let Some(item) = self.state.borrow().requests.known.get(key).cloned() else { return };
        let Ok(api) = self.ui.library(&p.who) else { return };
        let dialog = Rc::new(Dialog { page:p, id:key.into(), busy:Cell::new(true) });
        let revision = self.request_list(&dialog, "");
        let this = self.clone();
        self.ui.spawn(async move {
            let reply = api.get_request_detail(&item).await;
            if !this.current(&dialog.page) || this.ui.current_panel() != revision { return }
            dialog.busy.set(false);
            let error = match reply {
                Ok(found) => {
                    this.state.borrow_mut().requests.known.insert(dialog.id.clone(),found);
                    String::new()
                }
                Err(Error::Changed) => return,
                Err(error) => error.text("Couldn't load request details."),
            };
            this.request_list(&dialog, &error);
        });
    }

    fn request_list(&self, dialog: &Rc<Dialog>, error: &str) -> u64 {
        let (item,own,status) = {
            let state = self.state.borrow();
            let requests = &state.requests;
            let Some(item) = requests.known.get(&dialog.id) else { return 0 };
            let own = requests.mine.iter().find(|one| id(one) == dialog.id).cloned().unwrap_or_default();
            (item.clone(),own,requests.status.clone())
        };
        let mut lines = vec![];
        let mut actions = vec![];
        let mut add = |line,action| { lines.push(line); actions.push(action); };
        let available = item["availability"] == "available";
        if available && !key(&item["libraryContentId"]).is_empty() {
            add(json!({"label":"Go to title","more":true}), Action::Go);
        }
        if item["requestable"] == true {
            add(json!({"label":if dialog.busy.get() { "One moment…" } else { "Request" }}), Action::Create);
        }
        if status["follow_supported"] == true && !available && !dialog.busy.get() {
            add(json!({"label":"Notify me","on":item["following"]}), Action::Follow);
        }
        if own["outcome"] == "active" { add(json!({"label":"Cancel request","danger":true}), Action::Cancel); }
        if status["remove_failed_supported"] == true && own["removable"] == true {
            add(json!({"label":"Remove request","danger":true}), Action::Remove);
        }
        add(json!({"label":"Close"}), Action::Close);
        let reason = if own["status"].is_null() { &item["reason"] } else { &own["status"] };
        let mut message = if available { "Available in your library.".to_owned() } else { format!("{}.", words(&own["state"], reason)) };
        if !text(&item["overview"]).is_empty() { message.push(' '); message.push_str(text(&item["overview"])); }
        let eyebrow = [text(&item["mediaType"]),&key(&item["year"])].into_iter()
            .filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ").to_uppercase();
        let input = json!({"eyebrow":eyebrow,"title":item["title"],"text":if error.is_empty() { &message } else { error },"lines":lines});
        let (this,d) = (self.clone(),dialog.clone());
        self.ui.panel(input, move |n| {
            if !this.current(&d.page) { return }
            let Some(&action) = actions.get(n) else { return };
            match action {
                Action::Go => {
                    this.ui.close();
                    let kind = if item["mediaType"] == "series" { "series" } else { "film" };
                    this.ui.page("go", "", json!([kind,item["libraryContentId"]]));
                }
                Action::Close => this.ui.close(),
                Action::Remove => {
                    let (app,p,row) = (this.clone(),d.page.clone(),own.clone());
                    this.ui.ask("Remove this request?",text(&own["title"]),"Remove request",move || {
                        if app.current(&p) { app.remove_request(&p, &row); }
                    },"Keep request",true);
                }
                _ if !d.busy.replace(true) => this.write_request(d.clone(),action,item.clone(),own.clone()),
                _ => {}
            }
        }, None)
    }

    fn write_request(&self, d: Rc<Dialog>, action: Action, mut item: Value, own: Value) {
        let Ok(api) = self.ui.library(&d.page.who) else { return };
        let (this, revision) = (self.clone(),self.ui.current_panel());
        self.ui.spawn(async move {
            let (result,failed) = match action {
                Action::Create => (api.create_media_request(&item).await,"Couldn't submit this request."),
                Action::Follow => (api.set_request_follow(&item, item["following"] != true).await.map(|_| Value::Null),
                    "Couldn't update notifications."),
                Action::Cancel => (api.cancel_media_request(text(&own["id"])).await,"Couldn't cancel this request."),
                _ => return,
            };
            if !this.current(&d.page) { return }
            d.busy.set(false);
            let visible = this.ui.current_panel() == revision;
            let row = match result {
                Ok(row) => row,
                Err(Error::Changed) => return,
                Err(error) => {
                    let message = if matches!(action,Action::Create) { error.refusal(failed) } else { error.text(failed) };
                    if visible { this.request_list(&d, &message); }
                    return
                }
            };
            {
                let mut state = this.state.borrow_mut();
                let requests = &mut state.requests;
                if !matches!(action,Action::Follow) { requests.revision += 1; }
                match action {
                    Action::Create => {
                        requests.mine.retain(|one| one["id"] != row["id"]);
                        requests.mine.insert(0,row.clone());
                        item["requestable"] = false.into();
                        item["reason"] = if text(&row["state"]).is_empty() { row["status"].clone() } else { row["state"].clone() };
                        requests.known.insert(d.id.clone(),item);
                    }
                    Action::Follow => {
                        let on = item["following"] != true;
                        requests.set_following(&d.id,on);
                        requests.follow_updates.insert(d.id.clone(),on);
                    }
                    Action::Cancel => {
                        for one in &mut requests.mine { if one["id"] == row["id"] { *one = row.clone(); } }
                    }
                    _ => return,
                }
            }
            if visible {
                if matches!(action, Action::Create) {
                    this.ui.close();
                    this.ui.notice(&format!("Request submitted for {}.",text(&row["title"])));
                } else { this.request_list(&d,""); }
            }
            if !matches!(action,Action::Follow) { let _ = this.draw_requests(&d.page); }
        });
    }

    fn remove_request(&self, p: &Page, request: &Value) {
        let Ok(api) = self.ui.library(&p.who) else { return };
        let (this,p,id) = (self.clone(),p.clone(),key(&request["id"]));
        self.ui.spawn(async move {
            let result = async {
                let result = api.remove_failed_request(&id).await?;
                if !this.current(&p) { return Err(Error::Changed) }
                if result == "removed" {
                    this.state.borrow_mut().requests.mine.retain(|row| row["id"] != id);
                    this.ui.notice("Request removed");
                } else {
                    this.ui.notice("The request has changed. Refreshing your list.");
                    let rows = api.get_my_requests().await?;
                    if !this.current(&p) { return Err(Error::Changed) }
                    this.state.borrow_mut().requests.mine = list(&rows).to_vec();
                }
                this.state.borrow_mut().requests.revision += 1;
                this.draw_requests(&p)
            }.await;
            if let Err(error) = result {
                if error != Error::Changed && this.current(&p) {
                    this.ui.notice(&error.text("Couldn't remove the request."));
                }
            }
        });
    }
}
