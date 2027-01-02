//! A Pick visit owns its deck and a separate, persistent-in-visit trail.
//! Request completion only updates the pool. Re-evaluate the pending action
//! while it is still active, so Previous and Back always win over late reads.
use super::{home_rails_key, list, strings, text};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

const LIFETIME_MS: i64 = 20 * 60 * 1000;
const GENRES: &[&str] = &[
    "Action", "Adventure", "Animation", "Comedy", "Crime", "Documentary", "Drama",
    "Family", "Fantasy", "History", "Horror", "Music", "Mystery", "Romance",
    "Science Fiction", "Thriller", "War", "Western",
];

pub(crate) const LENGTHS: [(&str, &str); 3] = [
    ("any", "Any length"), ("short", "Under 105 min"), ("medium", "Under 135 min"),
];
pub(crate) const CARDS: &str = "/recommendations/watch-tonight/cards";
pub(crate) const PROBE: &str = "/recommendations/watch-tonight/cards?mode=discover&limit=1";
pub(crate) const WIDTHS: [(&str, u32); 2] = [("backdrop", 1920), ("logo", crate::TITLE_LOGO_WIDTH)];

pub(crate) fn fits_length(item: &Value, length: &str) -> bool {
    let limit = match length {
        "any" => return true,
        "short" => 105.0,
        "medium" => 135.0,
        _ => return false,
    };
    item["Type"] == "Movie" && item["RuntimeMinutes"].as_f64().is_some_and(|n| n > 0.0 && n < limit)
}

#[derive(Default)]
pub(crate) struct Offers {
    results: HashMap<String, bool>,
    pending: HashSet<String>,
}

impl Offers {
    pub(crate) fn offered(&self, who: &Value) -> bool {
        !text(&who["profileId"]).is_empty() && self.results.get(&home_rails_key(who)) == Some(&true)
    }

    pub(crate) fn begin(&mut self, who: &Value) -> Option<String> {
        let owner = home_rails_key(who);
        (!text(&who["profileId"]).is_empty() && !self.results.contains_key(&owner)
            && self.pending.insert(owner.clone())).then_some(owner)
    }

    pub(crate) fn finish(&mut self, owner: String, status: Option<u16>) {
        if !self.pending.remove(&owner) { return }
        let offered = match status {
            Some(200..=299) => true,
            Some(401 | 408 | 429) => return,
            Some(400..=499) => false,
            _ => return,
        };
        self.results.insert(owner, offered);
    }
}

pub(crate) struct PickPage {
    pub(crate) personal: bool,
    pub(crate) more: bool,
    pub(crate) items: Vec<Value>,
}

pub(crate) fn page(reply: &Value, card: impl FnMut(&Value) -> Value) -> PickPage {
    PickPage {
        personal: reply["is_cold"] == false,
        more: reply["paging_limited"] != true && reply["has_more"] == true,
        items: list(&reply["items"]).iter().map(card)
            .filter(|item| !text(&item["Id"]).is_empty()).collect(),
    }
}

pub(crate) struct Query {
    ticket: Arc<()>,
    genre: String,
    exclude: Vec<String>,
}

impl Query {
    // Append these ordered pairs to the supported artwork widths. Encoding is
    // owned by the client, including repeated parameters and '+' in IDs.
    pub(crate) fn params(&self) -> Vec<(&str, &str)> {
        let mut pairs = vec![("mode", "discover"), ("limit", "20")];
        if !self.genre.is_empty() { pairs.push(("genres", self.genre.as_str())); }
        pairs.extend(self.exclude.iter().map(|id| ("exclude_ids", id.as_str())));
        pairs
    }
}

pub(crate) enum Fill {
    Ready,
    Pending,
    Read(Query),
}

#[derive(Clone)]
pub(crate) struct Candidate {
    pub(crate) item: Value,
    pub(crate) personal: bool,
    read_at: i64,
    genres: HashSet<String>,
}

pub(crate) struct Choice {
    pub(crate) candidate: Candidate,
    pub(crate) answers: Value,
}

#[derive(Default)]
pub(crate) struct Visits(Option<PickVisit>);

impl Visits {
    pub(crate) fn visit(&mut self, who: &Value, now_ms: i64) -> &mut PickVisit {
        let owner = home_rails_key(who);
        if self.0.as_ref().is_some_and(|v| v.owner != owner) { self.end(); }
        self.0.get_or_insert_with(|| PickVisit::new(owner, now_ms))
    }

    // A reply must never re-open the visit which issued it.
    pub(crate) fn complete(&mut self, query: Query, result: Option<PickPage>, now_ms: i64) -> bool {
        self.0.as_mut().is_some_and(|visit| visit.complete(query, result, now_ms))
    }

    pub(crate) fn end(&mut self) { self.0 = None; }
}

pub(crate) struct PickVisit {
    owner: String,
    pub(crate) step: &'static str,
    pub(crate) button: &'static str,
    pub(crate) answers: Value,
    pub(crate) moods: Vec<String>,
    trail: Vec<Choice>,
    cursor: usize,
    // Preserve insertion order across overlapping genre requests.
    pool: Vec<Candidate>,
    used: HashSet<String>,
    ended: HashSet<String>,
    pending: HashMap<String, Arc<()>>,
    expires: i64,
}

impl PickVisit {
    pub(crate) fn new(owner: String, now_ms: i64) -> Self {
        Self {
            owner, step: "length", button: "play", answers: json!({"length":"any"}),
            moods: vec![], trail: vec![], cursor: 0, pool: vec![],
            used: HashSet::new(), ended: HashSet::new(), pending: HashMap::new(),
            expires: now_ms.saturating_add(LIFETIME_MS),
        }
    }

    fn matches<'a>(&'a self, answers: &Value, used: bool) -> impl Iterator<Item = &'a Candidate> + 'a {
        let mood = text(&answers["mood"]).to_owned();
        let length = text(&answers["length"]).to_owned();
        self.pool.iter().filter(move |entry| {
            let item = &entry.item;
            matches!(text(&item["Type"]), "Series" | "Movie")
                && self.used.contains(text(&item["Id"])) == used
                && fits_length(item, &length)
                && (mood.is_empty() || entry.genres.contains(&mood))
        })
    }

    pub(crate) fn moods_for(&self, length: &str) -> Vec<String> {
        let mut votes = HashMap::<&str, usize>::new();
        for candidate in self.matches(&json!({"length":length}), false) {
            for name in strings(&candidate.item["Genres"]).collect::<HashSet<_>>() {
                if GENRES.contains(&name) { *votes.entry(name).or_default() += 1; }
            }
        }
        let mut names: Vec<_> = votes.into_iter().collect();
        names.sort_by(|(a, av), (b, bv)| bv.cmp(av).then(a.cmp(b)));
        names.into_iter().take(8).map(|(name, _)| name.to_owned()).collect()
    }

    pub(crate) fn choose_length(&mut self, length: &str) {
        self.answers["length"] = json!(length);
        self.moods = self.moods_for(length);
        if self.moods.is_empty() { self.show_suggestions(None); } else { self.step = "mood"; }
    }

    pub(crate) fn show_suggestions(&mut self, mood: Option<&str>) {
        self.answers = json!({"length":self.answers["length"]});
        if let Some(mood) = mood { self.answers["mood"] = json!(mood); }
        self.put_away();
        self.step = "title";
        self.button = "play";
    }

    pub(crate) fn back_to_questions(&mut self) {
        self.step = if !self.moods.is_empty() && self.step == "title" { "mood" } else { "length" };
        self.put_away();
    }

    pub(crate) fn shown_any(&self, answers: Option<&Value>) -> bool {
        self.matches(answers.unwrap_or(&self.answers), true).next().is_some()
    }

    pub(crate) fn before(&self) -> Option<&Choice> { self.trail.get(self.cursor.checked_sub(1)?) }
    pub(crate) fn current(&self) -> Option<&Choice> { self.trail.get(self.cursor) }

    pub(crate) fn after(&self) -> Option<&Candidate> {
        self.trail.get(self.cursor + 1).map(|choice| &choice.candidate)
            .or_else(|| self.matches(&self.answers, false).next())
    }

    pub(crate) fn take(&mut self) -> Option<&Choice> {
        if self.cursor + 1 < self.trail.len() {
            self.cursor += 1;
        } else {
            let candidate = self.after()?.clone();
            self.used.insert(text(&candidate.item["Id"]).to_owned());
            self.cursor = self.trail.len();
            self.trail.push(Choice { candidate, answers: self.answers.clone() });
        }
        self.current()
    }

    pub(crate) fn put_away(&mut self) { self.cursor = self.trail.len(); }

    pub(crate) fn previous(&mut self) -> bool {
        if self.cursor == 0 { return false }
        self.cursor -= 1;
        true
    }

    pub(crate) fn start(&mut self) -> Fill { self.fill(1, Some(&json!({"length":"any"}))) }

    /// The first result means the advance completed. In that case any returned
    /// read is a background fill(3), never a second advance.
    pub(crate) fn advance(&mut self, now_ms: i64) -> (bool, Fill) {
        self.refresh_if_stale(now_ms);
        if self.cursor + 1 < self.trail.len() {
            self.take();
            return (true, Fill::Ready);
        }
        match self.fill(1, None) {
            Fill::Ready if self.take().is_some() => (true, self.fill(3, None)),
            Fill::Ready => {
                self.put_away();
                (true, Fill::Ready)
            }
            request => (false, request),
        }
    }

    pub(crate) fn fill(&mut self, count: usize, answers: Option<&Value>) -> Fill {
        let answers = answers.unwrap_or(&self.answers);
        let mood = text(&answers["mood"]);
        if self.ended.contains(mood) || self.matches(answers, false).take(count).count() >= count {
            return Fill::Ready;
        }
        if self.pending.contains_key(mood) { return Fill::Pending }
        let exclude: Vec<_> = self.pool.iter().filter(|c| mood.is_empty() || c.genres.contains(mood))
            .map(|c| text(&c.item["Id"]).to_owned()).collect();
        if exclude.len() >= 160 {
            self.ended.insert(mood.to_owned());
            return Fill::Ready;
        }
        let ticket = Arc::new(());
        self.pending.insert(mood.to_owned(), ticket.clone());
        Fill::Read(Query { ticket, genre: mood.to_owned(), exclude })
    }

    /// None means a failed request and permits retry. Consume only the exact
    /// pending ticket, even after expiry or an exit and re-entry by the same user.
    pub(crate) fn complete(&mut self, query: Query, result: Option<PickPage>, now_ms: i64) -> bool {
        let mood = query.genre;
        if !self.pending.get(&mood).is_some_and(|t| Arc::ptr_eq(t, &query.ticket)) { return false }
        self.pending.remove(&mood);
        let Some(page) = result else { return true };
        let mut advanced = false;
        for item in page.items {
            let id = text(&item["Id"]);
            if id.is_empty() || query.exclude.iter().any(|key| key == id) { continue }
            advanced = true;
            if let Some(entry) = self.pool.iter_mut().find(|c| c.item["Id"] == id) {
                if !mood.is_empty() { entry.genres.insert(mood.clone()); }
            } else {
                let mut genres: HashSet<_> = strings(&item["Genres"]).map(str::to_owned).collect();
                if !mood.is_empty() { genres.insert(mood.clone()); }
                self.pool.push(Candidate { item, personal: page.personal, read_at: now_ms, genres });
            }
        }
        if !advanced || !page.more { self.ended.insert(mood); }
        true
    }

    pub(crate) fn refresh_if_stale(&mut self, now_ms: i64) -> bool {
        if now_ms < self.expires { return false }
        self.expires = now_ms.saturating_add(LIFETIME_MS);
        self.pending.clear();
        self.ended.clear();
        self.pool.retain(|entry| self.used.contains(text(&entry.item["Id"])));
        true
    }

    pub(crate) fn current_is_stale(&self, now_ms: i64) -> bool {
        self.current().is_some_and(|choice| now_ms >= choice.candidate.read_at.saturating_add(LIFETIME_MS))
    }

    pub(crate) fn update_shown(&mut self, fresh: &Value, now_ms: i64) {
        let Some(choice) = self.trail.iter_mut().find(|c| c.candidate.item["Id"] == fresh["Id"]) else {
            return;
        };
        choice.candidate.read_at = now_ms;
        for key in ["PosterUrl", "LogoUrl", "BackdropUrl"] {
            if !fresh[key].is_null() { choice.candidate.item[key] = fresh[key].clone(); }
        }
    }
}
