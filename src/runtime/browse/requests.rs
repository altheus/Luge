use super::*;
use crate::localize::Key as K;
use crate::runtime::library::discovery::request_artwork_url;
use std::cell::Cell;

#[derive(Default)]
pub(super) struct Requests {
    pub(super) status: Value,
    discover: Vec<Value>,
    mine: Vec<Value>,
    known: HashMap<String, Value>,
    revision: u64,
    follow_updates: HashMap<String, bool>,
}

pub(super) fn may(status: &Value) -> bool {
    status["requests_enabled"] == true && status["allowed"] == true && status["state"] == "available"
}

pub(super) fn denied(reply: &Result<Value>) -> bool {
    match reply {
        Ok(status) => !may(status),
        Err(e) => matches!(e.status(),Some(403 | 404 | 409)),
    }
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

fn stage(row: &Value) -> String {
    let state = text(&row["state"]);
    let status = text(&row["status"]);
    let label = match state {
        "pending" => "Pending",
        "declined" => "Declined",
        "failed" => "Failed",
        "cancelled" => "Unavailable",
        "available" => "In library",
        "partially_available" => "Partly in library",
        _ => {
            if !matches!(state, "approved" | "processing") {
                match text(&row["outcome"]) {
                    "declined" => return "Declined".into(),
                    "failed" => return "Failed".into(),
                    "cancelled" => return "Unavailable".into(),
                    _ => {}
                }
                match status {
                    "pending" => return "Pending".into(),
                    "completed" => return "In library".into(),
                    "failed" => return "Failed".into(),
                    "cancelled" => return "Unavailable".into(),
                    "" => return words(&row["state"], &row["status"]),
                    _ => {}
                }
            }
            match status {
                "approved" | "queued" => "Queued",
                "downloading" => "Downloading",
                "completed" => "Adding to library",
                _ => "On the way",
            }
        }
    };
    label.into()
}

fn progress(row: &Value) -> String {
    list(&row["seasons"]).iter().filter_map(|season| {
        let n = season.as_u64().filter(|n| *n > 0)?;
        let counts = list(&row["seasonProgress"]).iter().find(|p| p["season_number"] == n)
            .and_then(|p| Some((p["episodes_available"].as_u64()?,p["episodes_aired"].as_u64()?)));
        Some(match counts {
            Some((available,aired)) if aired > 0 => format!("S{n} · {available}/{aired}"),
            _ => format!("S{n}"),
        })
    }).collect::<Vec<_>>().join(" · ")
}

fn caption(year: &Value, label: &str) -> String {
    let year = key(year);
    [year.as_str(),label].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ")
}

impl Requests {
    #[cfg(test)]
    pub(super) fn follows(&self, key: &str) -> bool {
        self.known.get(key).is_some_and(|item| item["following"] == true)
    }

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
        let label = if data["watchlistStatus"] == "needs_review" { "Needs review".to_owned() }
            else if data["watchlistStatus"] == "removed" { "Removed".to_owned() }
            else if data["availability"] == "available" { "Available".to_string() }
            else if data["requestable"] == true { String::new() }
            else { words(&Value::Null, &data["reason"]) };
        let mut item = json!({"Id":id,"Name":data["title"],
            "Type":if data["mediaType"] == "series" { "Series" } else { "Movie" },
            "Overview":data["overview"],"CardCaption":caption(&data["year"],&label)});
        // The caption fallback "Pending" is not evidence that a request exists.
        let has_status = data["availability"] == "available"
            || matches!(text(&data["watchlistStatus"]), "needs_review" | "removed")
            || !text(&data["reason"]).is_empty() || !key(&data["requestId"]).is_empty();
        if has_status && !label.is_empty() { item["RequestStatus"] = label.into(); }
        if let Some(rating) = data["voteAverage"].as_f64().or_else(|| data["vote_average"].as_f64()) {
            item["TmdbRating"] = rating.into();
        }
        if let Some(rating) = data["contentRating"].as_str().or_else(|| data["content_rating"].as_str()) {
            item["ContentRating"] = rating.into();
        }
        if let Some(year) = data.get("year") { item["ProductionYear"] = year.clone(); }
        for (from,to,size) in [("posterPath","PosterUrl","w342"),("backdropPath","BackdropUrl","w1280")] {
            let path = request_artwork_url(text(&data[from]));
            if !path.is_empty() { item[to] = path.replace("/t/p/w780/", &format!("/t/p/{size}/")).into(); }
        }
        item
    }

    fn own(&mut self, row: &Value) -> Value {
        let mut status = stage(row);
        let seasons = progress(row);
        if !seasons.is_empty() { status = format!("{seasons} · {status}"); }
        let found = self.known.get(&id(row)).cloned().unwrap_or_else(|| {
            let reason = if text(&row["state"]).is_empty() { &row["status"] } else { &row["state"] };
            json!({"mediaType":row["mediaType"],"tmdbId":row["tmdbId"],"title":row["title"],"year":row["year"],
                "overview":"","availability":"missing","requestable":false,"reason":reason,"requestId":row["id"],"following":false})
        });
        let mut item = self.item(&found);
        item["CardCaption"] = caption(&row["year"], &status).into();
        item["RequestStatus"] = stage(row).into();
        if record_action(row, &self.status).is_some() {
            item["RequestHoldRecord"] = row["id"].clone();
        }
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

#[derive(Clone, Copy, PartialEq)]
enum Action { Go, Create, Season(u64), Watchlist(bool), Follow, Cancel, Remove, Related(usize), Retry, Close }

fn record_action(row: &Value, status: &Value) -> Option<Action> {
    if !may(status) || text(&row["id"]).is_empty() { return None }
    if row["outcome"] == "active" && row["state"] == "pending" { Some(Action::Cancel) }
    else if status["remove_failed_supported"] == true && row["removable"] == true { Some(Action::Remove) }
    else { None }
}

struct Dialog {
    page: Page,
    epoch: u64,
    id: String,
    busy: Cell<bool>,
    previous: Option<Rc<Dialog>>,
    focus: Cell<Option<usize>>,
    shortcut: bool,
}

impl Browse {
    fn current_request(&self, d: &Dialog) -> bool {
        self.current(&d.page) && self.request_epoch() == d.epoch && !self.requests_denied()
    }

    fn draw_requests(&self, p: &Page) -> Result<()> {
        let cards = self.ui.cards(&p.who)?;
        cards.borrow_mut().begin_badge_page(p.visit);
        let rails = self.state.borrow_mut().requests.rows();
        let mut rows = vec![];
        for (i,rail) in rails.iter().enumerate() {
            let mut row = cards.borrow_mut().row(rail, true)?;
            if i == 0 {
                for (card, item) in row["cards"].as_array_mut().unwrap().iter_mut().zip(list(&rail["items"])) {
                    if let Some(record) = item["RequestHoldRecord"].as_str() {
                        card["hold"] = json!({"name":"requestHold","args":[card["id"],record]});
                    }
                }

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
        let (this,page) = (self.clone(),p.clone());
        self.ui.read_card_badges(&p.who,false,move |enabled| {
            if enabled && this.current(&page) && this.ui.at("rails","requests") {
                let _ = this.draw_requests(&page);
            }
        });
        Ok(())
    }

    pub(super) async fn requests_page(&self, p: &Page) -> Result<()> {
        if childs_app(p.who.fields()) { return Err(REFUSED) }
        // A previous visit's grant cannot authorize a fresh Requests page.
        let api = self.ui.library(&p.who)?;
        {
            let mut state = self.state.borrow_mut();
            state.requests.status = Value::Null;
            state.requests.follow_updates.clear();
        }
        let epoch = self.request_epoch();
        let current = || self.current(p) && self.request_epoch() == epoch;
        let api = api.requests_while(&current);
        let reply = api.get_requests_feature_status().await;
        if denied(&reply) { self.revoke_requests(p,epoch); }
        if !self.current(p) { return Err(Error::Changed) }
        if self.request_epoch() != epoch { return Err(reply.err().unwrap_or(REFUSED)) }
        let status = reply.inspect_err(|_| {
            self.ui.page("rails", "requests", json!({"rows":[]}));
        })?;
        self.requests_allowed(status);
        let revision = self.state.borrow().requests.revision;
        if !self.state.borrow().requests.discover.is_empty() { self.draw_requests(p)?; }
        let reply = pair(api.get_requests_discover(),api.get_my_requests()).await;
        if reply.as_ref().is_err_and(|e| e.status() == Some(403)) { self.revoke_requests(p,epoch); }
        if !self.current(p) || self.request_epoch() != epoch { return Err(Error::Changed) }
        let (discover,mine) = reply?;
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
        self.open_request(key, None);
    }

    pub(super) fn request_hold(&self, key: &str, record: &str) {
        if !self.ui.at("rails","requests") || self.requests_denied() { return }
        let Ok(page) = self.page() else { return };
        if childs_app(page.who.fields()) || page.who.temporary() { return }
        let find = |app: &Browse| {
            let state = app.state.borrow();
            let requests = &state.requests;
            let row = requests.mine.iter().find(|row| row["id"] == record && id(row) == key)?;
            Some((row.clone(), record_action(row, &requests.status)?))
        };
        let Some((row, action)) = find(self) else { return };
        let entry = Rc::new(Dialog { page, epoch:self.request_epoch(), id:key.into(),
            busy:Cell::new(false), previous:None, focus:Cell::new(None), shortcut:true });
        let lang = self.ui.language();
        let label = if action == Action::Cancel { lang.word(K::LugeBrowseRequestCancel) }
            else { lang.word(K::LugeBrowseRequestRemove) };
        let close = lang.word(K::CommonCancel);
        let this = self.clone();
        let (key, record) = (key.to_owned(),record.to_owned());
        self.ui.panel(json!({"title":row["title"],"action_menu":true,
            "lines":[{"label":label,"danger":true},{"label":close}]}),move |n| {
            if n != 0 { this.ui.close(); return }
            if !this.current_request(&entry) { return }
            let caption = if action == Action::Remove { lang.word(K::LugeBrowseRequestRemoveConfirm) } else { label };
            let (app, entry, key, record) = (this.clone(),entry.clone(),key.clone(),record.clone());
            this.ui.ask(caption,text(&row["title"]),label,move || {
                if !app.current_request(&entry) || !app.ui.at("rails","requests") { return }
                let actual = {
                    let state = app.state.borrow();
                    let requests = &state.requests;
                    requests.mine.iter().find(|row| row["id"] == record && id(row) == key
                        && record_action(row,&requests.status) == Some(action)).cloned()
                };
                let Some(row) = actual else { return };
                if action == Action::Remove { app.remove_request(entry.clone(), &row); }
                else if !entry.busy.replace(true) {
                    app.write_request(entry.clone(), Action::Cancel, Value::Null, row);
                }
            },lang.word(K::LugeBrowseRequestKeep),true);
        },None);
    }

    fn open_request(&self, key: &str, previous: Option<Rc<Dialog>>) {
        if self.requests_denied() || self.ui.at("rails","requests") && !may(&self.state.borrow().requests.status) { return }
        let Ok(p) = self.page() else { return };
        if childs_app(p.who.fields()) { return }
        let Some(item) = self.state.borrow().requests.known.get(key).cloned() else { return };
        let Ok(api) = self.ui.library(&p.who) else { return };
        let search = self.ui.at("grid","search");
        if search && self.request_grant(&p).is_none() { return }
        let dialog = Rc::new(Dialog { page:p, epoch:self.request_epoch(), id:key.into(), busy:Cell::new(true), previous, focus:Cell::new(None), shortcut:false });
        let revision = self.request_list(&dialog, "");
        let this = self.clone();
        self.ui.spawn(async move {
            let current = || this.current_request(&dialog) && this.ui.current_panel() == revision;
            if !current() { return }
            let api = api.requests_while(&current);
            if search {
                let reply = api.get_requests_feature_status().await;
                if denied(&reply) { this.revoke_requests(&dialog.page,dialog.epoch); }
                if !this.current(&dialog.page) || this.ui.current_panel() != revision { return }
                if !this.current_request(&dialog) || reply.is_err() {
                    this.ui.close();
                    this.ui.notice("Requests are unavailable for this profile.");
                    return
                }
                if let Ok(status) = reply { this.requests_allowed(status); }
            }
            let reply = api.get_request_detail(&item).await;
            if reply.as_ref().is_err_and(|e| e.status() == Some(403)) {
                this.revoke_requests(&dialog.page,dialog.epoch);
            }
            if !this.current(&dialog.page) || this.ui.current_panel() != revision { return }
            if !this.current_request(&dialog) {
                this.ui.close();
                return
            }
            dialog.busy.set(false);
            let failed = this.ui.language().word(K::LugeBrowseRequestDetailFailed);
            let error = match reply {
                Ok(found) if id(&found) == dialog.id => {
                    this.state.borrow_mut().requests.known.insert(dialog.id.clone(),found);
                    String::new()
                }
                Err(Error::Changed) => return,
                Err(Error::Network) => this.ui.language().word(K::LugeBrowseRequestNetworkFailed).into(),
                _ => failed.into(),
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
        let ready = error.is_empty() && !dialog.busy.get() && id(&item) == dialog.id;
        let series = item["mediaType"] == "series";
        let in_library = available || item["availability"] == "partial" || !key(&item["libraryContentId"]).is_empty();
        if item["requestable"] == true && may(&status) && ready {
            if series && status["season_requests_supported"] == true
                && (!in_library || status["missing_seasons_requestable"] == true) {
                for season in list(&item["seasons"]) {
                    let Some(n) = season["season_number"].as_u64().filter(|n| *n > 0) else { continue };
                    if season["requested"] == false && matches!(text(&season["availability"]),"missing" | "partial") {
                        add(json!({"label":format!("Request Season {n}")}),Action::Season(n));
                    }
                }
            }
            if !in_library || series && status["missing_seasons_requestable"] == true {
                let label = if series && status["season_requests_supported"] == true { "Request all incomplete aired seasons" } else { "Request" };
                add(json!({"label":label}),Action::Create);
            }
        } else if dialog.busy.get() && item["requestable"] == true {
            add(json!({"label":"One moment…","heading":true}),Action::Close);
        }
        if ready && may(&status) && !in_library && status["watchlist_titles_supported"] == true
            && item["tmdbId"].as_u64().unwrap_or(0) > 0 && matches!(text(&item["mediaType"]),"movie" | "series") {
            if let Some(listed) = item["inWatchlist"].as_bool() {
                add(json!({"label":if listed { "Remove from Watchlist" } else { "Add to Watchlist" }}),Action::Watchlist(!listed));
            }
        }
        if ready && may(&status) && status["follow_supported"] == true && item["requestedByViewer"] == false
            && !key(&item["requestId"]).is_empty() {
            add(json!({"label":"Notify me","on":item["following"]}), Action::Follow);
        }
        if ready && may(&status) && own["outcome"] == "active" { add(json!({"label":"Cancel request","danger":true}), Action::Cancel); }
        if ready && may(&status) && status["remove_failed_supported"] == true && own["removable"] == true {
            add(json!({"label":"Remove request","danger":true}), Action::Remove);
        }
        if !error.is_empty() {
            add(json!({"label":self.ui.language().caption(K::CommonRetry,"Retry")}), Action::Retry);
        }
        let related = list(&item["related"]);
        if ready && may(&status) && !related.is_empty() {
            let heading = self.ui.language().caption(K::ForYouRecommendations,"Recommendations");
            add(json!({"label":heading,"heading":true}), Action::Close);
            for (n,item) in related.iter().enumerate() {
                add(json!({"label":item["title"],"more":true}), Action::Related(n));
            }
        }
        add(json!({"label":"Close"}), Action::Close);
        let reason = if own["status"].is_null() { &item["reason"] } else { &own["status"] };
        let mut message = if available { "Available in your library.".to_owned() }
            else if own.is_object() { format!("{}.", stage(&own)) }
            else if text(reason).is_empty() { "Not in your library.".to_owned() }
            else { format!("{}.", words(&own["state"], reason)) };
        let seasons = progress(&own);
        if !seasons.is_empty() { message = format!("{seasons} · {message}"); }
        if !text(&item["overview"]).is_empty() { message.push(' '); message.push_str(text(&item["overview"])); }
        let eyebrow = [text(&item["mediaType"]),&key(&item["year"])].into_iter()
            .filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ").to_uppercase();
        let focus = dialog.focus.take();
        let input = json!({"at":focus,"resetFocus":focus.is_some(),"eyebrow":eyebrow,"title":item["title"],"text":if error.is_empty() { &message } else { error },"lines":lines});
        let (this,d) = (self.clone(),dialog.clone());
        let back = dialog.previous.as_ref().map(|previous| {
            let (app, previous) = (self.clone(), previous.clone());
            Rc::new(move || {
                if app.current_request(&previous) { app.request_list(&previous, ""); }
                else { app.ui.close(); }
            }) as Rc<dyn Fn()>
        });
        let close = back.clone();
        self.ui.panel(input, move |n| {
            if !this.current(&d.page) { return }
            if !this.current_request(&d) {
                this.ui.close();
                return
            }
            let Some(&action) = actions.get(n) else { return };
            match action {
                Action::Go => {
                    this.ui.close();
                    let kind = if item["mediaType"] == "series" { "series" } else { "film" };
                    this.ui.go_title(&d.page.who, kind, &key(&item["libraryContentId"]), None, &item["title"], None);
                }
                Action::Close => {
                    if let Some(back) = &close { back(); } else { this.ui.close(); }
                }
                Action::Retry => this.open_request(&d.id, d.previous.clone()),
                Action::Related(index) => {
                    let Some(related) = list(&item["related"]).get(index) else { return };
                    let key = id(related);
                    this.state.borrow_mut().requests.known.entry(key.clone()).or_insert_with(|| related.clone());
                    d.focus.set(Some(n));
                    this.open_request(&key, Some(d.clone()));
                }
                Action::Watchlist(on) => this.confirm_watchlist(&d,&item,on),
                Action::Season(n) if !d.busy.replace(true) => {
                    let mut selected = item.clone();
                    selected["selectedSeason"] = n.into();
                    this.write_request(d.clone(),Action::Create,selected,own.clone());
                }
                Action::Remove => {
                    let (app,entry,row) = (this.clone(),d.clone(),own.clone());
                    this.ui.ask("Remove this request?",text(&own["title"]),"Remove request",move || {
                        if app.current_request(&entry) { app.remove_request(entry.clone(), &row); }
                    },"Keep request",true);
                }
                _ if !d.busy.replace(true) => this.write_request(d.clone(),action,item.clone(),own.clone()),
                _ => {}
            }
        }, back)
    }

    fn confirm_watchlist(&self, dialog: &Rc<Dialog>, item: &Value, on: bool) {
        let (this,d,item) = (self.clone(),dialog.clone(),item.clone());
        let (label,warning) = if on {
            ("Add to Watchlist","Silo may also request this title or follow an existing request.")
        } else {
            ("Remove from Watchlist","This also removes the library entry and may withdraw an unsent Watchlist request.")
        };
        let message = format!("{} · {warning}",text(&item["title"]));
        self.ui.ask(label,&message,label,move || {
            if !this.current_request(&d) || d.busy.replace(true) { return }
            let Ok(api) = this.ui.library(&d.page.who) else { return };
            let (app,entry,item) = (this.clone(),d.clone(),item.clone());
            this.ui.spawn(async move {
                if !app.current_request(&entry) { return }
                let result = api.requests_while(&|| app.current_request(&entry))
                    .change_watchlist_title(&item,on).await;
                if result.as_ref().is_err_and(|e| e.status() == Some(403)) {
                    let visible = app.current_request(&entry);
                    app.revoke_requests(&entry.page,entry.epoch);
                    if visible { app.ui.notice("Watchlist titles are unavailable for this profile."); }
                    return
                }
                if !app.current_request(&entry) { return }
                let words = match result {
                    Ok(()) if on => "Added to Watchlist.",
                    Ok(()) => "Removed from Watchlist.",
                    Err(Error::Changed) => return,
                    Err(e) if e.status() == Some(409) => {
                        app.state.borrow_mut().requests.status["watchlist_titles_supported"] = false.into();
                        "Watchlist titles are unavailable for this profile."
                    }
                    Err(_) => "Couldn’t confirm the change. Check your Watchlist.",
                };
                app.ui.notice(words);
                if app.ui.at("grid","watchlist") { app.ui.again(); }
            });
        },"Cancel",!on);
    }

    fn write_request(&self, d: Rc<Dialog>, action: Action, mut item: Value, own: Value) {
        let Ok(api) = self.ui.library(&d.page.who) else { return };
        let (this, revision) = (self.clone(),self.ui.current_panel());
        self.ui.spawn(async move {
            let current = || this.current_request(&d) && this.ui.current_panel() == revision;
            if !current() { return }
            let api = api.requests_while(&current);
            let (result,failed) = match action {
                Action::Create => (api.create_media_request(&item).await,"Couldn't submit this request."),
                Action::Follow => (api.set_request_follow(&item, item["following"] != true).await.map(|_| Value::Null),
                    "Couldn't update notifications."),
                Action::Cancel => (api.cancel_media_request(text(&own["id"])).await,"Couldn't cancel this request."),
                _ => return,
            };
            if result.as_ref().is_err_and(|e| e.status() == Some(403)) {
                let visible = this.current_request(&d) && this.ui.current_panel() == revision;
                this.revoke_requests(&d.page,d.epoch);
                if visible {
                    this.ui.close();
                    this.ui.notice("Requests are unavailable for this profile.");
                }
                return
            }
            if !this.current_request(&d) { return }
            d.busy.set(false);
            let visible = this.ui.current_panel() == revision;
            let row = match result {
                Ok(row) => row,
                Err(Error::Changed) => return,
                Err(error) => {
                    let message = if matches!(action,Action::Create) { error.refusal(failed) } else { error.text(failed) };
                    if visible {
                        if d.shortcut { this.ui.notice(&message); }
                        else { this.request_list(&d, &message); }
                    }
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
                        item["requestedByViewer"] = true.into();
                        if let Some(fields) = item.as_object_mut() { fields.remove("selectedSeason"); }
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
                } else if !d.shortcut { this.request_list(&d,""); }
            }
            if !matches!(action,Action::Follow) && this.ui.at("rails","requests") { let _ = this.draw_requests(&d.page); }
        });
    }

    fn remove_request(&self, entry: Rc<Dialog>, request: &Value) {
        let Ok(api) = self.ui.library(&entry.page.who) else { return };
        let (this,p,id) = (self.clone(),entry.page.clone(),key(&request["id"]));
        self.ui.spawn(async move {
            let current = || this.current_request(&entry);
            if !current() { return }
            let api = api.requests_while(&current);
            let result = async {
                let result = api.remove_failed_request(&id).await?;
                if !this.current_request(&entry) { return Err(Error::Changed) }
                if result == "removed" {
                    this.state.borrow_mut().requests.mine.retain(|row| row["id"] != id);
                    this.ui.notice("Request removed");
                } else {
                    this.ui.notice("The request has changed. Refreshing your list.");
                    let rows = api.get_my_requests().await?;
                    if !this.current_request(&entry) { return Err(Error::Changed) }
                    this.state.borrow_mut().requests.mine = list(&rows).to_vec();
                }
                this.state.borrow_mut().requests.revision += 1;
                this.draw_requests(&p)
            }.await;
            if let Err(error) = result {
                if error != Error::Changed && this.current_request(&entry) {
                    this.ui.notice(&error.text("Couldn't remove the request."));
                }
                if error.status() == Some(403) { this.revoke_requests(&p,entry.epoch); }
            }
        });
    }
}
