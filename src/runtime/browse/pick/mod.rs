use super::*;
use crate::runtime::catalog::pick::{Fill, PickVisit, Visits, LENGTHS};
mod play;
mod read;

#[derive(Clone)]
enum Work { Length(&'static str), Advance }

#[derive(Clone)]
enum Button {
    Run(Work), Mood(String), Change, Previous, More, Play, Back, Leave,
}

#[derive(Default)]
pub(super) struct Pick {
    visits: Visits,
    run: u64,
    busy: bool,
    failed: Option<(String, Work)>,
    options: Vec<Button>,
    reads: HashMap<String, Shared<Result<()>>>,
}

impl Pick {
    pub(super) fn interrupt(&mut self) {
        self.run += 1;
        self.options.clear();
        self.busy = false;
    }

    fn reset(&mut self) {
        self.interrupt();
        self.failed = None;
        self.visits.end();
        self.reads.clear();
    }

    fn screen(&mut self, p: &Page, now: i64) -> (Value, Option<Value>) {
        let who = p.who.fields();
        let visit = self.visits.visit(who,now);
        let mut options = vec![];
        let mut shown = None;
        let mut data = json!({"why":"Pick something for us","title":"","text":"","at":0,"hero":null});
        let current = visit.current().filter(|_| visit.step == "title");
        if let Some((words,work)) = &self.failed {
            data["title"] = "Suggestions unavailable".into();
            data["text"] = json!(words);
            options.push(("Try Again".into(),Button::Run(work.clone())));
            options.push(("Go Back".into(),Button::Back));
        } else if self.busy && current.is_none() {
            data["title"] = "Finding something…".into();
        } else if visit.step == "length" {
            data["title"] = "Choose a running time".into();
            data["text"] = "Select Any length to include series as well as movies.".into();
            for (id,label) in LENGTHS {
                if visit.answers["length"] == id { data["at"] = options.len().into(); }
                options.push((label.into(), Button::Run(Work::Length(id))));
            }
        } else if visit.step == "mood" {
            data["title"] = "Choose a genre".into();
            options.push(("Anything".into(), Button::Mood(String::new())));
            for mood in &visit.moods {
                if &visit.answers["mood"] == mood { data["at"] = options.len().into(); }
                options.push((mood.clone(),Button::Mood(mood.clone())));
            }
        } else {
            if let Some(choice) = current {
                let item = &choice.candidate.item;
                shown = Some(item.clone());
                let answers = &choice.answers;
                let mut why = vec![];
                if !text(&answers["mood"]).is_empty() { why.push(key(&answers["mood"])); }
                if let Some((_,label)) = LENGTHS.iter().find(|(id,_)| *id != "any" && answers["length"] == *id) {
                    why.push((*label).to_owned());
                }
                if choice.candidate.personal {
                    let name = who["username"].as_str().filter(|s| !s.is_empty()).unwrap_or("this profile");
                    why.push(format!("Close to what {name} likes"));
                }
                data["why"] = why.join(" · ").into();
                data["title"] = item["Name"].clone();
                data["at"] = json!(match visit.button {
                    "play" => 0, "more" => 2, "previous" if visit.before().is_some() => 3, _ => 1,
                });
                options.push(("Play".into(),Button::Play));
                let next = if self.busy { "Finding another…" } else { "Another one" };
                options.push((next.into(),Button::Run(Work::Advance)));
                options.push(("More about it".into(),Button::More));
            } else {
                let narrowed = !text(&visit.answers["mood"]).is_empty() || visit.answers["length"] != "any";
                let (title,words) = if visit.shown_any(None) {
                    ("No more suggestions",if narrowed { "Change your answers to see more suggestions." }
                        else { "You’ve seen every suggestion for this profile." })
                } else if narrowed { ("No matching titles","Try another mood or a longer running time.") }
                else { ("No suggestions yet","Add titles to your library or watch more with this profile to get suggestions.") };
                data["title"] = title.into();
                data["text"] = words.into();
                if narrowed { options.push(("Change Answers".into(),Button::Change)); }
                options.push(("Done".into(),Button::Leave));
            }
            if visit.before().is_some() { options.push(("Previous".into(),Button::Previous)); }
        }
        let (labels,actions): (Vec<String>,Vec<Button>) = options.into_iter().unzip();
        data["options"] = json!(labels);
        self.options = actions;
        (data,shown)
    }
}

impl Browse {
    fn visit_pick<T>(&self, p: &Page, work: impl FnOnce(&mut PickVisit) -> T) -> T {
        let now = self.ui.now() as i64;
        work(self.state.borrow_mut().pick.visits.visit(p.who.fields(),now))
    }

    fn active_pick(&self, p: &Page, run: u64) -> bool {
        self.current(p) && self.ui.at("pick","") && self.state.borrow().pick.run == run
    }

    fn draw_pick(&self, p: &Page) {
        if !self.current(p) || !self.ui.at("pick","") { return }
        let now = self.ui.now() as i64;
        let (mut data,item) = self.state.borrow_mut().pick.screen(p,now);
        if let Some(item) = item {
            let Ok(cards) = self.ui.cards(&p.who) else { return };
            let Ok(hero) = cards.borrow().hero(&item) else { return };
            data["hero"] = hero;
        }
        self.ui.page("pick","",data);
    }

    pub(super) fn pick_page(&self, p: &Page) -> Result<()> {
        let now = self.ui.now() as i64;
        let (title, current) = self.visit_pick(p,|visit| {
            visit.refresh_if_stale(now);
            (visit.step == "title",visit.current().is_some())
        });
        if !title {
            let answers = json!({"length":"any"});
            let fill = self.visit_pick(p,|visit| visit.fill(21,Some(&answers)));
            self.prefetch(p,fill,21,answers);
        } else if current { self.freshen(p); }
        else { self.attempt(p,Work::Advance); return Ok(()) }
        self.draw_pick(p);
        Ok(())
    }

    pub(super) fn pick_action(&self, name: &str, n: Option<usize>) {
        if !self.ui.at("pick","") { return }
        let Ok(p) = self.page() else { return };
        let button = if name == "pickBack" { Button::Back } else {
            let Some(button) = n.and_then(|i| self.state.borrow().pick.options.get(i).cloned()) else { return };
            button
        };
        self.ui.cancel_pick_start();
        match button {
            Button::Run(work) => {
                if self.state.borrow().pick.busy { return }
                if matches!(work,Work::Advance) && self.state.borrow().pick.failed.is_none() {
                    self.visit_pick(&p,|visit| visit.button = "next");
                }
                self.attempt(&p,work);
            }
            Button::Mood(mood) => {
                self.visit_pick(&p,|visit| visit.show_suggestions((!mood.is_empty()).then_some(mood.as_str())));
                self.attempt(&p,Work::Advance);
            }
            Button::Play => self.play_pick(&p),
            Button::More => {
                let Some(item) = self.visit_pick(&p,|visit| {
                    visit.button = "more";
                    visit.current().map(|one| one.candidate.item.clone())
                }) else { return };
                // Details opens by ID. Register the actual Pick copy just as a
                // grid would, even when a library has the same content ID.
                let Ok(cards) = self.ui.cards(&p.who) else { return };
                let Ok(mut card) = cards.borrow_mut().card(&item,false,false) else { return };
                self.state.borrow_mut().pick.interrupt();
                let target = (text(&card["open"][0]).into(), text(&card["open"][1]).into());
                self.ui.select_copy(&p.who, target, item["LibraryId"].as_str().map(String::from));
                self.ui.page("go","",card["open"].take());
            }
            Button::Previous => {
                if self.visit_pick(&p,|v| v.previous()) {
                    self.state.borrow_mut().pick.interrupt();
                    self.visit_pick(&p,|v| v.button = "previous");
                    self.freshen(&p);
                    self.draw_pick(&p);
                }
            }
            Button::Change => {
                self.visit_pick(&p,|v| v.step = "length");
                self.draw_pick(&p);
            }
            Button::Back => {
                let done = self.visit_pick(&p,|v| {
                    if v.step == "length" { true } else { v.back_to_questions(); false }
                });
                let mut state = self.state.borrow_mut();
                if done && !state.pick.busy && state.pick.failed.is_none() {
                    drop(state);
                    return self.leave_pick()
                }
                state.pick.interrupt();
                state.pick.failed = None;
                drop(state);
                self.draw_pick(&p);
            }
            Button::Leave => self.leave_pick(),
        }
    }

    fn leave_pick(&self) {
        self.state.borrow_mut().pick.reset();
        self.ui.page("leave","",Value::Null);
    }

    fn freshen(&self, p: &Page) {
        let now = self.ui.now() as i64;
        let Some(item) = self.visit_pick(p, |v| v.current().filter(|_| v.current_is_stale(now))
            .map(|one| one.candidate.item.clone())) else { return };
        let (this,p,run) = (self.clone(),p.clone(),self.state.borrow().pick.run);
        self.ui.spawn(async move {
            let logo_width = this.ui.library(&p.who).is_ok_and(|api| api.knows_logo_width());
            let result = titles::get_catalog_item_with_logo_width(
                this.ui.client(), &p.who, text(&item["Id"]), item["LibraryId"].as_str(), logo_width,
            ).await;
            if let Ok(fresh) = result {
                if this.active_pick(&p,run) && fresh["Id"] == item["Id"] {
                    let now = this.ui.now() as i64;
                    this.visit_pick(&p,|v| v.update_shown(&fresh,now));
                    this.draw_pick(&p);
                }
            }
        });
    }
}
