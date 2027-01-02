//! Page messages from the Rust controllers carry text ready for drawing.
use crate::action::Action;
use serde::{Deserialize, Serialize};

/// Page kind and identifier.
pub type Open = (String, String);

#[derive(Deserialize, Clone, Debug, PartialEq)]
pub struct Part {
    pub text: String,
    #[serde(default)]
    pub tmdb: bool,
    #[serde(default)]
    pub mark: Option<String>,
}
#[derive(Deserialize, Clone, Debug, PartialEq)]
pub struct Left {
    pub part: f32,
    pub text: String,
}
#[derive(Deserialize, Clone, Debug, PartialEq)]
pub struct Hero {
    pub title: String,
    #[serde(default)]
    pub logo: Option<String>,
    pub chip: String,
    pub parts: Vec<Part>,
    pub overview: String,
    #[serde(default)]
    pub backdrop: Option<String>,
    pub left: Option<Left>,
}
#[derive(Deserialize, Clone, Debug, PartialEq)]
pub struct PosterBadge {
    pub label: String,
    pub position: String,
    #[serde(default)]
    pub id: String,
    pub preset: Option<String>,
    #[serde(default)]
    pub style: serde_json::Value,
    #[serde(rename = "accentColor")]
    pub accent: Option<String>,
    #[serde(rename = "showIcon")]
    pub show_icon: Option<bool>,
    pub image: Option<String>,
    pub replacement: Option<String>,
    pub second: Option<String>,
    #[serde(default, rename = "imageOnly")]
    pub image_only: bool,
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(untagged)]
pub enum MediaBadges {
    Single(String),
    Positioned(Vec<PosterBadge>),
    Status { remaining: u64, items: Vec<PosterBadge> },
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
pub struct Card {
    #[serde(default)]
    pub library: Option<String>,
    #[serde(default)]
    pub episode: bool,
    pub id: String,
    pub open: Open,
    pub title: String,
    pub meta: String,
    #[serde(default)]
    pub image: Option<String>,
    #[serde(default, rename = "mediaBadge")]
    pub media_badge: Option<MediaBadges>,
    pub progress: f32,
    pub watched: bool,
    #[serde(default)]
    pub logo: Option<String>,
    pub hero: Option<Hero>,
    /// Only a title, Home row or request-record menu.
    #[serde(default, deserialize_with = "card_menu")]
    pub hold: Option<Action>,
}

fn card_menu<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Option<Action>, D::Error> {
    let Some(action) = Option::<Action>::deserialize(input)? else { return Ok(None) };
    match (action.name.as_str(), action.args.as_slice()) {
        ("titleMenu", [id]) if id.is_string() => Ok(Some(action)),
        ("cardMenu", [row, id]) if row.is_string() && id.is_string() => Ok(Some(action)),
        ("requestHold", [key, record]) if key.as_str().is_some_and(|s| s.starts_with("request:"))
            && record.as_str().is_some_and(|s| !s.is_empty()) => Ok(Some(action)),
        _ => Err(serde::de::Error::custom("invalid card menu")),
    }
}
// Older frames and non-section rows may have no usable identity.
fn row_id<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Option<String>, D::Error> {
    Ok(match serde_json::Value::deserialize(input)? {
        serde_json::Value::String(id) if !id.trim().is_empty() => Some(id),
        _ => None,
    })
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
pub struct Row {
    #[serde(default, deserialize_with = "row_id")]
    pub id: Option<String>,
    pub title: String,
    pub wide: bool,
    /// Where "Explore all" leads.
    #[serde(default)]
    pub explore: Option<Open>,
    pub cards: Vec<Card>,
}
#[derive(Deserialize, Serialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum PosterSize { Compact, #[default] Standard, Large }

impl PosterSize {
    pub fn scale(self) -> f32 {
        match self { Self::Compact => 0.86, Self::Standard => 1.0, Self::Large => 1.2 }
    }
}

#[derive(Deserialize, Clone, Debug, Default)]
pub struct Rails {
    #[serde(default)]
    pub title_art_pending: bool,
    #[serde(default)]
    pub poster_size: PosterSize,
    pub rows: Vec<Row>,
    #[serde(default)]
    pub empty: Option<EmptyRails>,
}
#[derive(Deserialize, Clone, Debug)]
pub struct EmptyRails {
    pub title: String,
    #[serde(default)]
    pub settings: bool,
}
#[derive(Deserialize, Clone, Debug)]
pub struct Person {
    pub id: String,
    pub name: String,
    pub role: String,
    pub photo: String,
}
#[derive(Deserialize, Clone, Debug)]
pub struct Trailer {
    pub title: String,
    pub image: String,
    pub length: String,
}
#[derive(Deserialize, Clone, Debug)]
pub struct Film {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub logo: Option<String>,
    #[serde(default)]
    pub backdrop: Option<String>,
    pub chip: String,
    pub parts: Vec<Part>,
    pub left: Option<Left>,
    pub tagline: String,
    pub overview: String,
    pub rating: f32,
    pub credit: String,
    pub choices: Vec<(String, String)>,
    pub resume: bool,
    pub listed: bool,
    pub options: bool,
    pub cast: Vec<Person>,
    pub trailers: Vec<Trailer>,
    pub similar: Option<Row>,
    pub franchise: Option<Row>,
    #[serde(default)]
    pub box_pending: bool,
    pub facts: Vec<(String, String)>,
    pub series: Option<Series>,
}
#[derive(Deserialize, Clone, Debug)]
pub struct Series {
    #[serde(default)]
    pub seasons_failed: bool,
    #[serde(default)]
    pub focus_episode: bool,
    /// Something of it was watched.
    pub started: bool,
    pub season: usize,
    pub seasons: Vec<Season>,
}
#[derive(Deserialize, Clone, Debug)]
pub struct Season {
    pub label: String,
    /// The episode it offers.
    pub at: usize,
    pub episodes: Vec<Episode>,
}
#[derive(Deserialize, Clone, Debug)]
pub struct Episode {
    #[serde(default)]
    pub request_season: Option<String>,
    #[serde(default)]
    pub gap_run: Option<String>,
    #[serde(default)]
    pub gap_tail: bool,
    #[serde(default)]
    pub spans: Vec<EpisodeSpan>,
    /// Empty for one the server doesn't have.
    pub id: String,
    pub title: String,
    pub meta: String,
    #[serde(default)]
    pub image: Option<String>,
    pub progress: f32,
    pub watched: bool,
    pub badge: String,
    pub parts: Vec<Part>,
    pub overview: String,
    pub left: Option<Left>,
    pub play: String,
    pub resume: bool,
}
#[derive(Deserialize, Clone, Debug)]
pub struct EpisodeSpan {
    pub id: String,
    pub number: u64,
    pub overview: String,
}
#[derive(Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Look { Browse, Collection, Collections, Personal, Search, Person }
#[derive(Deserialize, Clone, Debug, PartialEq)]
pub struct Pill {
    pub what: String,
    pub icon: String,
    pub label: String,
    pub dim: String,
}
/// One of a few choices beside each other.
#[derive(Deserialize, Clone, Debug)]
pub struct Tab {
    pub what: String,
    pub label: String,
    pub on: bool,
}
#[derive(Deserialize, Clone, Debug)]
pub struct Day {
    pub what: String,
    pub name: String,
    pub number: String,
    pub count: String,
    pub on: bool,
}
#[derive(Deserialize, Clone, Debug)]
pub struct Release {
    pub card: Card,
    /// When, and what is special about it.
    pub marks: Vec<String>,
}
#[derive(Deserialize, Clone, Debug)]
pub struct Calendar {
    pub filters: Vec<Tab>,
    pub days: Vec<Day>,
    /// Another week than this one is shown.
    pub today: bool,
    pub month: String,
    pub heading: String,
    pub cards: Vec<Release>,
    pub busy: bool,
    pub error: String,
}
#[derive(Deserialize, Clone, Debug)]
pub struct Who {
    pub photo: String,
    pub initial: String,
    pub facts: String,
    pub bio: String,
}
#[derive(Deserialize, Clone, Debug)]
pub struct Grid {
    #[serde(default)]
    pub poster_size: PosterSize,
    #[serde(default)]
    pub person: Option<Who>,
    #[serde(default)]
    pub tabs: Vec<Vec<Tab>>,
    pub look: Look,
    pub eyebrow: String,
    pub title: String,
    pub pills: Vec<Pill>,
    pub letters: Vec<String>,
    pub letter: usize,
    pub query: String,
    pub words: Vec<String>,
    #[serde(default)]
    pub awaiting_search: bool,
    pub note: String,
    pub cards: Vec<Card>,
    pub more: bool,
    pub busy: bool,
    pub error: String,
    pub empty: (String, String),
}
#[derive(Deserialize, Clone, Debug)]
pub struct Go {
    pub label: String,
    pub icon: String,
    #[serde(default)]
    pub show: Option<Open>,
    #[serde(default)]
    pub call: Option<String>,
    #[serde(default)]
    pub more: Vec<Go>,
}
#[derive(Deserialize, Clone, Debug)]
pub struct Bar {
    pub items: Vec<Go>,
    pub menu: Vec<Vec<Go>>,
    pub name: String,
    pub under: String,
    #[serde(default)]
    pub image: Option<String>,
    pub initial: String,
}
#[derive(Deserialize, Clone, Debug)]
pub struct Line {
    pub label: String,
    pub heading: bool,
    pub value: String,
    pub more: bool,
    /// 0 none, 1–2 checkbox or radio, 3–4 single-choice marker. The higher value in each pair is selected.
    pub tick: u8,
    pub round: bool,
    pub danger: bool,
    /// Smaller words below, what it does.
    pub under: String,
}
#[derive(Deserialize, Clone, Debug)]
pub struct List {
    #[serde(default)]
    pub input: Option<crate::start::Step>,
    #[serde(default)]
    pub action_menu: bool,
    pub revision: u64,
    pub reset: bool,
    pub eyebrow: String,
    pub title: String,
    pub text: String,
    /// The line with the focus; below 0 it stays where it is.
    pub at: i32,
    pub lines: Vec<Line>,
}
#[derive(Deserialize, Clone, Copy, Debug, Default, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Kind { #[default] Value, Toggle, Pills, Static, Note }
/// One row of Settings.
#[derive(Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Setting {
    /// What OK sends back.
    pub key: String,
    pub kind: Kind,
    pub label: String,
    pub value: String,
    pub on: bool,
    pub pills: Vec<String>,
    pub at: usize,
    /// This television has a value of its own.
    pub custom: bool,
    pub danger: bool,
    pub dim: bool,
    /// Another of the page's own sections.
    pub leads: Option<String>,
    pub open: Option<Open>,
    /// The subtitle preview shows this range while the row has the focus.
    pub range: Option<usize>,
    pub caption: String,
}
#[derive(Deserialize, Clone, Debug)]
pub struct Group { pub title: String, pub rows: Vec<Setting> }
#[derive(Deserialize, Clone, Debug)]
pub struct Section { #[serde(default)] pub id: String, pub label: String, pub blurb: String, pub groups: Vec<Group> }
#[derive(Deserialize, Clone, Debug)]
pub struct Account { pub name: String, pub under: String, #[serde(default)] pub image: Option<String>, pub initial: String }
#[derive(Deserialize, Clone, Debug)]
pub struct Range { pub name: String, pub percent: String, pub ink: [f32; 4], pub ground: [f32; 4], pub line: [f32; 4] }
#[derive(Deserialize, Clone, Debug)]
pub struct Preview { pub size: i32, pub place: String, pub shadow: bool, pub ranges: Vec<Range> }
#[derive(Deserialize, Clone, Debug)]
pub struct Choice { pub label: String, pub detail: String, #[serde(default)] pub swatch: Option<String>, pub on: bool }
#[derive(Deserialize, Clone, Debug)]
pub struct Button { pub label: String, pub danger: bool }
/// What lies over Settings.
#[derive(Deserialize, Clone, Debug)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Over {
    Pick { title: String, lines: Vec<Choice> },
    Ask { title: String, text: String, buttons: Vec<Button> },
    Code { title: String, text: String, note: String, address: String, wide: bool, qr: Vec<String>, buttons: Vec<Button>, at: usize },
    Thanks { title: String, parts: Vec<(String, String, String)>, note: String, text: String, buttons: Vec<Button>, at: usize },
    Read { title: String, parts: Vec<(String, String, String)>, buttons: Vec<Button> },
}
#[derive(Deserialize, Clone, Debug)]
pub struct Settings {
    #[serde(default)]
    pub limited: bool,
    pub who: Account,
    pub version: String,
    pub sections: Vec<Section>,
    #[serde(default)]
    pub preview: Option<Preview>,
    #[serde(default)]
    pub over: Option<Over>,
}
/// Home Sections (`src/runtime/arrange.rs`).
#[derive(Deserialize, Clone, Debug)]
pub struct Arrange {
    pub pages: Vec<Shelf>,
    pub title: String,
    pub about: String,
    pub rows: Vec<Shown>,
    pub message: String,
    pub notice: String,
    pub note: String,
    #[serde(default)]
    pub resettable: bool,
    #[serde(default)]
    pub addable: bool,
}
#[derive(Deserialize, Clone, Debug)]
pub struct Shelf { pub name: String, pub on: bool }
#[derive(Deserialize, Clone, Debug)]
pub struct Shown {
    pub id: String,
    pub title: String,
    pub shown: bool,
    pub detail: String,
    #[serde(default)]
    pub custom: bool,
}
/// Pick Something for Us: a question, or a title (`hero`).
#[derive(Deserialize, Clone, Debug)]
pub struct Pick {
    pub why: String,
    pub title: String,
    pub text: String,
    pub at: usize,
    pub options: Vec<String>,
    pub hero: Option<Hero>,
}
#[derive(Debug)]
pub enum Data {
    Rails(Rails),
    Film(Box<Film>),
    Grid(Box<Grid>),
    Settings(Box<Settings>),
    Arrange(Arrange),
    Calendar(Box<Calendar>),
    Pick(Pick),
}
#[derive(Debug)]
pub enum Message {
    Language(Option<crate::localize::Language>),
    Group(Option<String>),
    #[cfg(feature = "player")]
    Recovery(serde_json::Value),
    Start(crate::start::Step),
    Bar(Bar),
    Panel(Option<List>),
    Page(Open, Data),
    /// The first page is another one now.
    Lead(Open, Open),
    Failed(Open, String),
    /// As Back, by a button.
    Leave,
    /// To another page, from a list over this one.
    Go(Open),
    /// A sentence for the viewer.
    Notice(String),
}
impl Message {
    /// Decode on the page thread.
    pub fn read(kind: &str, id: String, json: &str) -> serde_json::Result<Message> {
        let page = |data| Message::Page((kind.to_string(), id.clone()), data);
        Ok(match kind {
            "start" => Message::Start(serde_json::from_str(json)?),
            "bar" => Message::Bar(serde_json::from_str(json)?),
            "panel" => Message::Panel(serde_json::from_str(json)?),
            "lead" => { let (from, to) = serde_json::from_str(json)?; Message::Lead(from, to) }
            "leave" => Message::Leave,
            "pick" => page(Data::Pick(serde_json::from_str(json)?)),
            "go" => Message::Go(serde_json::from_str(json)?),
            "rails" => {
                let mut rails: Rails = serde_json::from_str(json)?;
                // For You synthesizes IDs from type and position, which change on reorder.
                if id.split(':').next() == Some("foryou") {
                    for row in &mut rails.rows { row.id = None; }
                }
                page(Data::Rails(rails))
            }
            "settings" => page(Data::Settings(serde_json::from_str(json)?)),
            "arrange" => page(Data::Arrange(serde_json::from_str(json)?)),
            "calendar" => page(Data::Calendar(serde_json::from_str(json)?)),
            "grid" => page(Data::Grid(serde_json::from_str(json)?)),
            _ => page(Data::Film(serde_json::from_str(json)?)),
        })
    }
}
