use super::*;
use crate::localize::{Key as K, Language};
use crate::runtime::titles::cards::Cards;

pub(super) const LETTERS: &[&str] = &["All","#","A","B","C","D","E","F","G","H","I","J","K","L",
    "M","N","O","P","Q","R","S","T","U","V","W","X","Y","Z"];

// These names are the fixed search sources used by read.rs. A result title,
// query or tab action never goes through the label catalogue.
fn source_label(lang: Language, part: &str) -> &str {
    let key = match part {
        "Titles" => K::CurationTitles,
        "People" => K::SearchPeople,
        "Box sets" => K::SearchBoxSets,
        "Requests" => K::RequestsTitle,
        _ => return part,
    };
    lang.caption(key, part)
}

fn person_card(person: &Value) -> Value {
    let id = format!("person:{}",key(&person["id"]));
    let mut card = json!({"id":id,"open":["grid",id],"title":person["name"],"meta":"","progress":0,"watched":false});
    if let Some(photo) = person.get("photoUrl") { card["image"] = photo.clone(); }
    card
}

impl Grid {
    pub(super) fn shown(&self) -> Vec<&Value> {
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
        if self.sort != "added" && self.saved_sort.is_none() {
            let first = match self.sort.as_str() { "movies" => "Movie", "series" => "Series", _ => "" };
            items.sort_by_cached_key(|item| (!first.is_empty() && item["Type"] != first, text(&item["Name"]).to_lowercase()));
        }
        items
    }

    fn search_groups(&self, titles: usize) -> (bool,bool) {
        let requests = !self.parts.requests.is_empty() &&
            (self.parts.showing_requests || (titles == 0 && self.people.is_empty()));
        let people = !requests && !self.people.is_empty() && (self.showing_people || titles == 0);
        (people,requests)
    }

    fn failed_sources(&self, lang: Language) -> String {
        self.parts.failed.iter().map(|name| source_label(lang, name)).collect::<Vec<_>>().join(", ")
    }

    fn tabs(&self, lang: Language) -> Value {
        if self.id == "search" {
            let count = self.items.len() + self.parts.boxes.len();
            let mut tabs = vec![];
            let (people,requests) = self.search_groups(count);
            if count > 0 {
                tabs.push(json!({"what":"titles","label":format!("{}  {count}",source_label(lang,"Titles")),"on":!people && !requests}));
            }
            if !self.people.is_empty() {
                tabs.push(json!({"what":"people","label":format!("{}  {}",source_label(lang,"People"),self.people.len()),"on":people}));
            }
            if !self.parts.requests.is_empty() {
                tabs.push(json!({"what":"requests","label":format!("{}  {}",source_label(lang,"Requests"),self.parts.requests.len()),"on":requests}));
            }
            let hits = !tabs.is_empty();
            if tabs.len() == 1 { tabs.clear(); }
            if !self.parts.failed.is_empty() && hits && !self.busy {
                tabs.push(json!({"what":"retry","label":format!("{} · {}",lang.caption(K::CommonRetry,"Retry"),self.failed_sources(lang)),"on":false}));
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

    fn project(&self, cache: &mut Cards, prefix: &mut Vec<Value>, lang: Language) -> Result<Value> {
        let shown = self.shown();
        let (people,requests) = self.search_groups(shown.len());
        let empty = shown.is_empty() && !people && !requests;
        let note = if self.parts.pending != 0 && !empty { lang.caption(K::CommonLoading,"Loading more results…").into() }
            else if requests { source_label(lang,"Requests").to_string() }
            else if people { source_label(lang,"People").to_string() }
            else if self.look == "collection" && self.here {
                format!("{}{} {}",shown.len(),if self.cursor.is_some() { "+" } else { "" },
                    if shown.len() == 1 { "item" } else { "items" })
            } else { String::new() };
        let mut cards = vec![];
        if people { cards.extend(self.people.iter().map(person_card)); }
        else {
            let items = if requests { self.parts.requests.iter().collect() } else { shown };
            // Catalog pages append distinct IDs in order. Never cache the source,
            // episodes with spoiler controls, or request and search results.
            const LIMIT: usize = 512;
            let library = self.look == "browse" && matches!(self.source, Source::Catalog(Some(_)));
            cards.reserve(items.len());
            for (n,item) in items.into_iter().enumerate() {
                let id = text(&item["Id"]);
                if let Some(card) = prefix.get(n).filter(|card| !card.is_null()) {
                    // latest checks the session and the item currently targeted by
                    // OK and Hold. A competing projection must register ours again.
                    if card["id"] == id && cache.latest(id)? == Some(item) {
                        cards.push(card.clone());
                        continue
                    }
                }
                #[cfg(test)]
                self.projection.set((self.projection.get().0 + 1, std::time::Duration::ZERO));
                let mut card = cache.card(item,false,false)?;
                card.as_object_mut().unwrap().remove("hero");
                if self.look == "collections" {
                    card["meta"] = item["Group"].as_str().unwrap_or("Library").into();
                    card["id"] = card["open"][1].clone();
                }
                else if matches!(self.look,"browse" | "collection" | "person") && item["Type"] != "Episode" {
                    card["meta"] = key(&item["ProductionYear"]).into();
                }
                if library && self.cursor.is_some() && n < LIMIT {
                    // Keep the prefix positional, including gaps. Large artwork
                    // URLs and arbitrary overlay documents stay on the full path.
                    let keep = matches!(text(&item["Type"]), "Movie" | "Series")
                        && !id.starts_with("request:") && card["mediaBadge"].is_null()
                        && ["id","title","image","meta"].iter().all(|k| text(&card[*k]).len() <= 1024);
                    let saved = if keep { card.clone() } else { Value::Null };
                    if n == prefix.len() { prefix.push(saved); } else { prefix[n] = saved; }
                }
                cards.push(card);
            }
        }
        let letter = LETTERS.iter().position(|&s| s == self.letter).unwrap_or(0);
        let waiting = self.parts.pending != 0;
        let error = if empty && !self.busy && !self.parts.failed.is_empty() {
            let failed = self.failed_sources(lang);
            if lang.tag() == "en" { format!("Couldn’t load {failed}") }
            else { format!("{} · {failed}",lang.word(K::SearchFailed)) }
        } else { self.error.clone() };
        let empty = if self.here && error.is_empty() && !self.busy && !waiting && empty && (self.look != "search" || !self.query.trim().is_empty()) {
            if self.look == "search" {
                [lang.caption(K::SearchEmpty,self.empty[0]), lang.caption(K::SearchEmptyBody,self.empty[1])]
            } else { self.empty }
        } else { ["",""] };
        let title = if self.id == "search" { lang.caption(K::SearchTitle,&self.title) } else { &self.title };
        let mut data = json!({
            "tabs":self.tabs(lang),"look":if self.look == "collections" { "collection" } else { self.look },"eyebrow":self.eyebrow,"title":title,"pills":self.pills(lang),
            "letters":if self.look == "browse" { LETTERS } else { &[] as &[&str] },
            "letter":letter,"query":self.query,"words":self.words,"note":note,
            "awaiting_search":self.pending_search || (waiting && cards.is_empty() && error.is_empty()),
            "more":!people && !requests && self.cursor.is_some(),"busy":(self.busy || waiting) && cards.is_empty() && error.is_empty(),"error":error,"empty":empty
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
        {
            let mut grid = handle.borrow_mut();
            if grid.parts.grant.is_some() && grid.parts.grant != self.request_grant(p) {
                grid.parts.requests.clear();
                grid.parts.showing_requests = false;
            }
        }
        let (id, data) = {
            let mut grid = handle.borrow_mut();
            #[cfg(test)]
            let start = {
                grid.projection.set(Default::default());
                std::time::Instant::now()
            };
            let mut prefix = std::mem::take(&mut grid.prefix);
            let data = grid.project(&mut cache.borrow_mut(), &mut prefix, self.ui.language());
            if data.is_ok() && grid.cursor.is_some() { grid.prefix = prefix; }
            #[cfg(test)]
            grid.projection.set((grid.projection.get().0, start.elapsed()));
            (grid.id.clone(),data)
        };
        if let Ok(mut data) = data {
            data["poster_size"] = json!(cache.borrow().poster_size);
            self.ui.page("grid",&id,data);
            if !self.ui.at("grid", &id) { return }
            let (this, page, handle) = (self.clone(), p.clone(), handle.clone());
            self.ui.read_card_badges(&p.who, false, move |enabled| {
                if enabled && this.current(&page) && this.ui.at("grid", &id)
                    && this.state.borrow().grids.get(&id).is_some_and(|active| Rc::ptr_eq(active, &handle)) {
                    handle.borrow_mut().prefix.clear();
                    this.draw_grid(&page, &handle);
                }
            });
        }
    }
}
