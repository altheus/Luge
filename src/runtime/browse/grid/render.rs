use super::*;
use crate::runtime::titles::cards::Cards;

pub(super) const LETTERS: &[&str] = &["All","#","A","B","C","D","E","F","G","H","I","J","K","L",
    "M","N","O","P","Q","R","S","T","U","V","W","X","Y","Z"];

fn person_card(person: &Value) -> Value {
    let id = format!("person:{}",key(&person["id"]));
    let mut card = json!({"id":id,"open":["grid",id],"title":person["name"],"meta":"","progress":0,"watched":false});
    if let Some(photo) = person.get("photoUrl") { card["image"] = photo.clone(); }
    card
}

impl Grid {
    fn shown(&self) -> Vec<&Value> {
        if self.look != "personal" || self.sort.is_empty() { return self.parts.boxes.iter().chain(&self.items).collect() }
        let filter = text(&self.filters["is"][0]);
        let mut items: Vec<_> = self.items.iter().filter(|item| {
            let data = &item["UserData"];
            let watched = data["Played"] == true;
            match filter {
                "movies" => item["Type"] == "Movie",
                "series" => item["Type"] == "Series",
                "episodes" => item["Type"] == "Episode",
                "watched" => watched,
                "unwatched" => !watched,
                "in-progress" => !watched && ["PlaybackPositionTicks","PlayedPercentage"].iter()
                    .any(|&field| data[field].as_f64().is_some_and(|v| v > 0.0)),
                _ => true,
            }
        }).collect();
        if self.sort != "added" {
            let first = match self.sort.as_str() { "movies" => "Movie", "series" => "Series", _ => "" };
            items.sort_by_cached_key(|item| (!first.is_empty() && item["Type"] != first, text(&item["Name"]).to_lowercase()));
        }
        items
    }

    fn tabs(&self) -> Value {
        if self.id == "search" {
            let count = self.items.len() + self.parts.boxes.len();
            let mut tabs = vec![];
            if !self.people.is_empty() && count > 0 {
                tabs.push(json!({"what":"titles","label":format!("Titles  {count}"),"on":!self.showing_people}));
                tabs.push(json!({"what":"people","label":format!("People  {}",self.people.len()),"on":self.showing_people}));
            }
            if !self.parts.failed.is_empty() && (count > 0 || !self.people.is_empty()) && !self.busy {
                tabs.push(json!({"what":"retry","label":format!("Retry · {}",self.parts.failed.join(", ")),"on":false}));
            }
            return if tabs.is_empty() { json!([]) } else { json!([tabs]) }
        }
        let controls = metadata::filmography_controls(self.counts.as_ref().unwrap_or(&Value::Null));
        if self.person.is_none() || controls["sort"] != true { return json!([]) }
        let mut rows = vec![];
        if !list(&controls["types"]).is_empty() {
            let mut types = vec![json!({"what":"all","label":"All","on":self.view["type"].is_null()})];
            for kind in list(&controls["types"]) {
                types.push(json!({"what":kind,"label":if kind == "movie" { "Movies" } else { "Series" },
                    "on":&self.view["type"] == kind}));
            }
            rows.push(Value::Array(types));
        }
        rows.push(json!([{"what":"newest","label":"Newest First","on":self.view["sort"] == "newest"},
            {"what":"title","label":"Title A–Z","on":self.view["sort"] == "title"}]));
        Value::Array(rows)
    }

    fn project(&self, cache: &mut Cards) -> Result<Value> {
        let shown = self.shown();
        let people = !self.people.is_empty() && (self.showing_people || shown.is_empty());
        let empty = shown.is_empty() && !people;
        let note = if self.parts.pending != 0 && !empty { "Loading more results…".into() }
            else if people { "People".to_string() }
            else if self.look == "collection" && self.here {
                format!("{}{} {}",shown.len(),if self.cursor.is_some() { "+" } else { "" },
                    if shown.len() == 1 { "item" } else { "items" })
            } else { String::new() };
        let mut cards = vec![];
        if people { cards.extend(self.people.iter().map(person_card)); }
        else {
            for item in shown {
                let mut card = cache.card(item,false,false)?;
                card.as_object_mut().unwrap().remove("hero");
                if self.look == "collections" {
                    card["meta"] = item["Group"].as_str().unwrap_or("Library").into();
                    card["id"] = card["open"][1].clone();
                }
                else if matches!(self.look,"browse" | "collection" | "person") && item["Type"] != "Episode" {
                    card["meta"] = key(&item["ProductionYear"]).into();
                }
                cards.push(card);
            }
        }
        let letter = LETTERS.iter().position(|&s| s == self.letter).unwrap_or(0);
        let waiting = self.parts.pending != 0;
        let error = if empty && !self.busy && !self.parts.failed.is_empty() {
            format!("Couldn’t load {}",self.parts.failed.join(", "))
        } else { self.error.clone() };
        let empty = if self.here && error.is_empty() && !self.busy && !waiting && empty && (self.look != "search" || !self.query.trim().is_empty()) {
            self.empty
        } else { ["",""] };
        let mut data = json!({
            "tabs":self.tabs(),"look":if self.look == "collections" { "collection" } else { self.look },"eyebrow":self.eyebrow,"title":self.title,"pills":self.pills(),
            "letters":if self.look == "browse" { LETTERS } else { &[] as &[&str] },
            "letter":letter,"query":self.query,"words":self.words,"note":note,
            "awaiting_search":self.pending_search || (waiting && cards.is_empty() && error.is_empty()),
            "more":!people && self.cursor.is_some(),"busy":(self.busy || waiting) && cards.is_empty() && error.is_empty(),"error":error,"empty":empty
        });
        if let Some(person) = &self.person { data["person"] = person.clone(); }
        data["cards"] = Value::Array(cards);
        Ok(data)
    }
}

impl Browse {
    pub(super) fn draw_grid(&self, p: &Page, handle: &Handle) {
        if !self.current(p) { return }
        let Ok(cache) = self.ui.cards(&p.who) else { return };
        cache.borrow_mut().begin_badge_page(p.visit);
        let (id, data) = {
            let grid = handle.borrow();
            (grid.id.clone(),grid.project(&mut cache.borrow_mut()))
        };
        if let Ok(data) = data {
            self.ui.page("grid",&id,data);
            if !self.ui.at("grid", &id) { return }
            let (this, page, handle) = (self.clone(), p.clone(), handle.clone());
            self.ui.read_card_badges(&p.who, false, move |enabled| {
                if enabled && this.current(&page) && this.ui.at("grid", &id)
                    && this.state.borrow().grids.get(&id).is_some_and(|active| Rc::ptr_eq(active, &handle)) {
                    this.draw_grid(&page, &handle);
                }
            });
        }
    }
}
