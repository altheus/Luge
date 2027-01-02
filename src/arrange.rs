//! Home Sections (`src/runtime/arrange.rs`): which rows Home and each library's own page show, and in what order.
use crate::action::Action;
use crate::draw::*;
use crate::localize::{label as tr, Key as K};
use crate::pages::{Did, Screen};
use crate::panel::{Overlay, Panel};
use crate::view::{Arrange, Data, Line, List, Shown};
use crate::Key;
use std::time::Instant;

const X: f32 = 654.0;
const TOP: f32 = 312.0;
const STEP: f32 = 114.0;
/// The rows end here; the sentence at the foot stands under them.
const FOOT: f32 = 996.0;

#[derive(Clone, Copy, PartialEq, Debug)]
enum What { Up, Down, Eye, Menu }
#[derive(Clone, Copy, PartialEq, Debug)]
enum At { Shelf(usize), Add, Reset, Edit, Done, Row(usize, What) }

/// Where the pointer is; a row's buttons follow `ROW` in the order of `What`.
const SHELF: u8 = 0;
const EDIT: u8 = 1;
const DONE: u8 = 2;
const RESET: u8 = 7;
const ADD: u8 = 8;
const ROW: u8 = 3;

struct RowMotion {
    position: Move,
    grab: Move,
    press: Move,
}
impl RowMotion {
    fn new(index: usize) -> Self {
        Self { position: Move::at(index as f32 * STEP), grab: Move::at(0.0), press: Move::at(0.0) }
    }
    fn moving(&self, now: Instant) -> bool {
        self.position.moving(now) || self.grab.moving(now) || self.press.moving(now)
    }
    // Only the frame grows. The two text baselines and all button spots stay put.
    fn frame(&self, now: Instant) -> (f32, f32, f32) {
        let lift = self.grab.now(now);
        let press = self.press.now(now);
        ((12.0 * lift).round(), 0.09 + 0.55 * lift, 0.07 + 0.06 * lift + 0.10 * press)
    }
}

struct Draft {
    row: usize,
    to: usize,
    cancel_pointer: bool,
}

#[derive(Clone, Copy)]
enum MenuAction { Reorder, MoveToTop, MoveToBottom, Visibility, Delete, Close }

struct RowMenu {
    panel: Panel,
    row: String,
    actions: Vec<MenuAction>,
}

pub struct Page {
    menu: Option<RowMenu>,
    overlay: Overlay,
    draft: Option<Draft>,
    data: Arrange, motion: Vec<RowMotion>, at: At, editing: bool, slide: Move, shelves: Move, /** The pointer chose what has the focus: nothing moves under it. */ pointed: bool }
impl Page {
    pub fn new(data: Arrange) -> Page {
        let motion = (0..data.rows.len()).map(RowMotion::new).collect();
        let mut p = Page { menu:None, overlay:Overlay::new(), draft:None, motion, at: At::Done, editing: false, slide: Move::at(0.0), shelves: Move::at(0.0), pointed: false, data };
        p.at = p.shelf();
        p
    }
    fn shelf(&self) -> At { self.data.pages.iter().position(|p| p.on).map_or(At::Done, At::Shelf) }
    fn edits(&self) -> bool { self.data.rows.len() > 1 }
    /// A row's button, or the other one where it can't move that way.
    fn button(&self, n: usize, what: What) -> At {
        let what = if !self.editing && what != What::Menu { What::Eye } else if what == What::Up && n == 0 { What::Down } else if what == What::Down && n + 1 == self.data.rows.len() { What::Up } else { what };
        At::Row(n, what)
    }
    fn go(&mut self, at: At, now: Instant) -> Did {
        if at == self.at { return Did::Nothing }
        self.at = at;
        self.follow(now);
        Did::Moved
    }
    fn row_menu(&mut self, n: usize) -> Did {
        let Some(row) = self.data.rows.get(n) else { return Did::Nothing };
        let mut lines = vec![];
        let mut actions = vec![];
        let mut add = |label: &str, danger, action| {
            lines.push(Line { label:label.into(), heading:false, value:String::new(), more:false, tick:0,
                round:false, danger, under:String::new() });
            actions.push(action);
        };
        use MenuAction::*;
        if self.edits() { add(&tr(K::LugeBrowseDragRow, "Reorder {title}").replacen("{title}",&row.title,1),false,Reorder); }
        if n > 0 { add(tr(K::LugeBrowseMoveToTop, "Move to Top"),false,MoveToTop); }
        if n + 1 < self.data.rows.len() { add(tr(K::LugeBrowseMoveToBottom, "Move to Bottom"),false,MoveToBottom); }
        add(if row.shown { tr(K::LugeBrowseHideRow, "Hide Row") } else { tr(K::LugeBrowseShowRow, "Show Row") },false,Visibility);
        if row.custom { add(tr(K::LugeBrowseDeleteRow,"Delete Row"),true,Delete); }
        add(tr(K::CommonCancel, "Cancel"),false,Close);
        self.menu = Some(RowMenu { row:row.id.clone(), actions,
            panel:Panel::new(List { action_menu:true, revision:1, reset:true, at:0,
                title:row.title.clone(), lines, input:None, eyebrow:String::new(), text:String::new() }) });
        Did::Moved
    }

    fn menu_key(&mut self, key: Key, now: Instant) -> Did {
        let did = self.menu.as_mut().unwrap().panel.key(key, now);
        let Did::Call(action) = did else { return did };
        let menu = self.menu.take().unwrap();
        let At::Row(n, _) = self.at else { return Did::Moved };
        if action.name != "choose" { return Did::Moved }
        let pick = action.args.get(1).and_then(|v| v.as_u64()).and_then(|n| menu.actions.get(n as usize));
        let Some(row) = self.data.rows.get(n).filter(|row| row.id == menu.row) else { return Did::Moved };
        let id = row.id.as_str();
        match pick {
            Some(MenuAction::Reorder) if self.edits() => {
                self.draft = Some(Draft { row:n, to:n, cancel_pointer:false });
                self.follow(now);
                Did::Moved
            }
            Some(MenuAction::MoveToTop) if n > 0 => Did::Call(Action::two("arrangeMove",id,-(n as i64))),
            Some(MenuAction::MoveToBottom) if n + 1 < self.data.rows.len() =>
                Did::Call(Action::two("arrangeMove",id,(self.data.rows.len() - 1 - n) as i64)),
            Some(MenuAction::Visibility) => Did::Call(Action::one("arrangeShow",id)),
            Some(MenuAction::Delete) if row.custom => Did::Call(Action::one("arrangeDelete",id)),
            _ => Did::Moved,
        }
    }

    fn draft_key(&mut self, key: Key, now: Instant) -> Did {
        let draft = self.draft.as_mut().unwrap();
        let key = if key == Key::Ok && std::mem::take(&mut draft.cancel_pointer) { Key::Back } else { key };
        match key {
            Key::Back => {
                self.draft = None;
                self.follow(now);
                Did::Moved
            }
            Key::Ok => {
                let draft = self.draft.take().unwrap();
                self.follow(now);
                if draft.row == draft.to { return Did::Moved }
                let row = &self.data.rows[draft.row].id;
                let ordered: Vec<_> = self.data.rows.iter().map(|row| row.id.as_str()).collect();
                Did::Call(Action::two("arrangePlace", row.as_str(),
                    serde_json::json!({"through":self.data.rows[draft.to].id,"order":ordered})))
            }
            Key::Up | Key::Down => {
                draft.to = if key == Key::Up { draft.to.saturating_sub(1) }
                    else { (draft.to + 1).min(self.data.rows.len() - 1) };
                self.follow(now);
                Did::Moved
            }
            _ => Did::Nothing,
        }
    }

    fn follow(&mut self, now: Instant) {
        // The move arrows are this editor's equivalent of holding a row.
        for (i, row) in self.motion.iter_mut().enumerate() {
            let held = self.draft.as_ref().map_or_else(
                || self.editing && matches!(self.at, At::Row(n, What::Up | What::Down) if n == i),
                |draft| draft.row == i);
            let position = self.draft.as_ref().map_or(i, |draft| {
                if i == draft.row { draft.to }
                else if (draft.row..=draft.to).contains(&i) { i - 1 }
                else if (draft.to..draft.row).contains(&i) { i + 1 }
                else { i }
            }) as f32 * STEP;
            if row.position.to != position { row.position.go_spring(position, 280, 0.84, now) }
            row.grab.go_smooth(if held { 1.0 } else { 0.0 }, 160, now);
        }
        if self.pointed { return }
        match self.at {
            At::Row(n, _) => {
                let index = self.draft.as_ref().map_or(n, |draft| draft.to);
                let (y, most) = (index as f32 * STEP, (self.data.rows.len() as f32 * STEP - (FOOT - TOP)).max(0.0));
                self.slide.go(self.slide.to.clamp((y + STEP * 2.0 - (FOOT - TOP)).min(y), (y - STEP).max(0.0)).clamp(0.0, most), 180, now);
            }
            At::Shelf(n) => { let most = (self.data.pages.len() as f32 * 88.0 - 836.0).max(0.0); self.shelves.go((n as f32 * 88.0 - 374.0).clamp(0.0, most).round(), 180, now) }
            _ => {}
        }
    }
}
impl Screen for Page {
    fn surface(&self) -> crate::perf::Surface { crate::perf::Surface::Arrange }
    fn barred(&self) -> bool { false }
    fn key(&mut self, key: Key, now: Instant) -> Did {
        self.pointed &= key == Key::Ok;
        if self.menu.is_some() { return self.menu_key(key,now) }
        if self.draft.is_some() { return self.draft_key(key,now) }
        let rows = self.data.rows.len();
        let to = match (self.at, key) {
            (_, Key::Back) => return Did::Nothing,
            (At::Done, Key::Ok) => return Did::Back,
            (At::Add, Key::Ok) if self.data.addable => return Did::Call(Action::new("arrangeAdd")),
            (At::Reset, Key::Ok) if self.data.resettable => return Did::Call(Action::new("arrangeReset")),
            (At::Edit, Key::Ok) => { self.editing = !self.editing; return Did::Moved }
            (At::Shelf(n), Key::Ok) => { self.editing = false; self.slide = Move::at(0.0); return Did::Call(Action::one("arrangePage", n)) }
            (At::Row(n, What::Menu), Key::Ok) => return self.row_menu(n),
            (At::Row(n, what), Key::Ok) => {
                let Some(row) = self.data.rows.get(n) else { return Did::Nothing };
                let id = row.id.as_str();
                let press = &mut self.motion[n].press;
                *press = Move::at(1.0);
                press.go(0.0, 120, now);
                return Did::Call(match what {
                    What::Eye => Action::one("arrangeShow", id),
                    What::Up => Action::two("arrangeMove", id, -1),
                    What::Down => Action::two("arrangeMove", id, 1),
                    What::Menu => unreachable!(),
                });
            }
            (At::Shelf(n), Key::Up) if n > 0 => At::Shelf(n - 1),
            (At::Shelf(n), Key::Down) if n + 1 < self.data.pages.len() => At::Shelf(n + 1),
            (At::Shelf(0), Key::Right) => if self.edits() { At::Edit } else { At::Done },
            (At::Shelf(n), Key::Right) => if rows > 0 { self.button((n - 1).min(rows - 1), What::Up) } else { At::Done },
            (At::Edit, Key::Right) => At::Done,
            (At::Reset, Key::Right) => if self.edits() { At::Edit } else { At::Done },
            (At::Edit | At::Done, Key::Left) if self.data.resettable && (self.at == At::Edit || !self.edits()) => At::Reset,
            (At::Reset, Key::Left) => if self.data.addable { At::Add } else { self.shelf() },
            (At::Add, Key::Right) => At::Reset,
            (At::Add, Key::Left) => self.shelf(),
            (At::Done, Key::Left) if self.edits() => At::Edit,
            (At::Edit | At::Done, Key::Left) => self.shelf(),
            // From Edit, go straight to the first available move. Done
            // still leads to visibility, even with both controls shown.
            (At::Edit, Key::Down) if self.editing && rows > 1 => self.button(0, What::Down),
            (At::Add | At::Reset | At::Edit | At::Done, Key::Down) if rows > 0 => self.button(0, What::Eye),
            (At::Row(0, _), Key::Up) => At::Done,
            (At::Row(n, what), Key::Up) => self.button(n - 1, what),
            (At::Row(n, what), Key::Down) if n + 1 < rows => self.button(n + 1, what),
            (At::Row(n, What::Up), Key::Right) if n + 1 < rows => At::Row(n, What::Down),
            (At::Row(n, What::Up | What::Down), Key::Right) => At::Row(n, What::Eye),
            (At::Row(n, What::Eye), Key::Right) => At::Row(n, What::Menu),
            (At::Row(n, What::Menu), Key::Left) => At::Row(n, What::Eye),
            (At::Row(n, What::Eye), Key::Left) if self.editing && rows > 1 => self.button(n, What::Down),
            (At::Row(n, What::Down), Key::Left) if n > 0 => At::Row(n, What::Up),
            (At::Row(..), Key::Left) => match self.shelf() { At::Done => return Did::Nothing, at => at },
            _ => return Did::Nothing,
        };
        self.go(to, now)
    }
    fn focused_play(&mut self) -> Did {
        if self.draft.is_some() || self.menu.is_some() { return Did::Nothing }
        if let At::Row(n, _) = self.at { return self.row_menu(n) }
        Did::Nothing
    }
    fn point(&mut self, (part, n): Spot, press: bool, now: Instant) -> Did {
        if let Some(menu) = &mut self.menu {
            return if menu.panel.point(n) { Did::Moved } else { Did::Nothing };
        }
        if let Some(draft) = &mut self.draft {
            draft.cancel_pointer = press && part == EDIT;
            if n < self.data.rows.len() && (ROW..=ROW+What::Menu as u8).contains(&part) && draft.row != n {
                draft.to = n;
                self.follow(now);
                return Did::Moved
            }
            return Did::Nothing
        }
        self.pointed = true;
        self.go(match part { SHELF => At::Shelf(n), ADD => At::Add, RESET => At::Reset, EDIT => At::Edit, DONE => At::Done, _ => At::Row(n, [What::Up, What::Down, What::Eye, What::Menu][(part - ROW).min(3) as usize]) }, now)
    }
    fn moving(&self, now: Instant) -> bool { self.slide.moving(now) || self.shelves.moving(now)
        || self.motion.iter().any(|r| r.moving(now))
        || self.menu.as_ref().is_some_and(|p| p.panel.moving(now)) || self.overlay.moving(now) }
    fn renew(&mut self, data: Data, now: Instant) {
        let Data::Arrange(data) = data else { return };
        let was = match self.at { At::Row(n, what) => self.data.rows.get(n).map(|r| (r.id.clone(), n, what)), _ => None };
        let begun = self.at == At::Done && self.data.pages.is_empty() && !data.pages.is_empty();
        // A save acknowledgement can arrive during another swap. Keep both
        // trajectories by row identity, never by the slot now underneath.
        let same_page = self.data.pages.iter().position(|p| p.on) == data.pages.iter().position(|p| p.on);
        if !same_page || self.data.rows.iter().map(|r| &r.id).ne(data.rows.iter().map(|r| &r.id)) {
            self.draft = None;
            self.menu = None;
        }
        let mut previous: std::collections::HashMap<_, _> = self.data.rows.iter()
            .map(|r| r.id.as_str()).zip(self.motion.drain(..)).collect();
        self.motion = data.rows.iter().enumerate().map(|(i, row)| {
            if same_page {
                if let Some(mut m) = previous.remove(row.id.as_str()) {
                    let target = i as f32 * STEP;
                    if m.position.to != target { m.position.go_spring(target, 280, 0.84, now) }
                    return m;
                }
            }
            RowMotion::new(i)
        }).collect();
        self.data = data;
        self.editing &= self.edits();
        if let Some((id, n, what)) = was {
            // The focus goes with the row that was moved.
            let rows = self.data.rows.len();
            self.at = if rows == 0 { self.shelf() } else { self.button(self.data.rows.iter().position(|r| r.id == id).unwrap_or(n.min(rows - 1)), what) };
        } else if begun || matches!(self.at, At::Shelf(n) if n >= self.data.pages.len()) { self.at = self.shelf() } else if self.at == At::Edit && !self.edits() { self.at = At::Done }
        if self.at == At::Add && !self.data.addable || self.at == At::Reset && !self.data.resettable { self.at = At::Done; }
        self.follow(now);
    }
    fn draw(&mut self, ui: &mut Ui) {
        fill(0.0, 0.0, 1920.0, 1080.0, 0.0, [0.0, 0.0, 0.0, 1.0]);
        let (d, at) = (&self.data, (!ui.away).then_some(self.at));
        if matches!(at, Some(At::Shelf(_) | At::Row(..))) { expect_cue() }
        clip(170.0, 140.0, 460.0, 866.0);
        for (n, page) in d.pages.iter().enumerate() {
            let y = 170.0 + 88.0 * n as f32 - self.shelves.sample(ui.now, matches!(at, Some(At::Shelf(_)))).round();
            if !(60.0..1010.0).contains(&y) { continue }
            if at == Some(At::Shelf(n)) { cue(198.0, y, 404.0, 76.0, 140.0, 1006.0) }
            spot(198.0, y, 404.0, 76.0, (SHELF, n));
            let ink = key(198.0, y, 404.0, at == Some(At::Shelf(n)), if page.on { 0.18 } else { 0.09 });
            put(&cut(&page.name, 310.0, face(27, 600)), 224.0, y + 22.0, face(27, 600), ink);
            if page.on { put("✓", 553.0, y + 22.0, face(27, 600), ink); }
        }
        unclip();
        let heading = tr(K::SettingsHomeSectionsTitle, "Home Sections");
        put(&cut(heading, 1080.0, face(40, 700)), 650.0, 37.0, face(40, 700), white(1.0));
        spaced(&heading.to_uppercase(), 650.0, 113.0, face(27, 600), white(0.6), 3.0);
        framed(650.0, 170.0, 1080.0, 112.0, 14.0, 2.0, 0.09, 0.07);
        let word = if self.draft.is_some() { tr(K::CommonCancel, "Cancel") } else if self.editing { tr(K::SettingsHomeSectionsDoneEditing, "Done Editing") } else { tr(K::SettingsHomeSectionsEdit, "Edit") };
        let done = tr(K::CommonDone, "Done");
        let done_w = (wide(done, face(27, 600)) + 36.0).ceil().clamp(136.0, 245.0);
        let done_x = 1704.0 - done_w;
        let max_width = if d.addable && self.draft.is_none() { 260.0 } else { 335.0 };
        let w = (wide(word, face(27, 600)) + 36.0).ceil()
            .clamp(if self.editing { 216.0 } else { 136.0 }, max_width);
        let x = done_x - 14.0 - w;
        let reset = tr(K::LugeBrowseResetConfirmAction,"Reset Layout");
        let reset_w = (wide(reset, face(24,600)) + 36.0).ceil().clamp(116.0,230.0);
        let reset_x = x - 14.0 - reset_w;
        let reset_on = d.resettable && self.draft.is_none();
        let add = tr(K::LugeBrowseAddRow,"Add Row");
        let add_w = (wide(add,face(24,600)) + 36.0).ceil().clamp(116.0,198.0);
        let add_x = reset_x - 14.0 - add_w;
        let add_on = reset_on && d.addable;
        let edge = if add_on { add_x } else if reset_on { reset_x } else { x };
        let room = (edge - 690.0).clamp(0.0,640.0);
        if add_on {
            spot(add_x,188.0,add_w,76.0,(ADD,0));
            let ink = key(add_x,188.0,add_w,at == Some(At::Add),0.09);
            control_centre(add,add_x+add_w/2.0,210.0,add_w-20.0,24,600,ink);
        }
        if reset_on {
            spot(reset_x,188.0,reset_w,76.0,(RESET,0));
            let ink = key(reset_x,188.0,reset_w,at == Some(At::Reset),0.09);
            control_centre(reset,reset_x+reset_w/2.0,210.0,reset_w-20.0,24,600,ink);
        }
        let title_font = control_face(&d.title, room, 32, 500);
        put(&cut(&d.title, room, title_font), 676.0, 188.0, title_font, white(1.0));
        let hint = if self.editing { tr(K::SettingsHomeSectionsEditingHint, "Move rows into your preferred order.") } else { &d.about };
        let hint_font = face(24,400);
        if wide(hint,hint_font) <= room {
            put(hint, 676.0, 228.0, hint_font, white(0.6));
        }
        for (word, x, w, on, can) in [(word, x, w, At::Edit, self.edits()), (done, done_x, done_w, At::Done, true)] {
            if can { spot(x, 188.0, w, 76.0, (if on == At::Edit { EDIT } else { DONE }, 0)) }
            let ink = key(x, 188.0, w, at == Some(on), if can { 0.09 } else { 0.04 });
            control_centre(word, x + w / 2.0, 210.0, w - 20.0, 27, 600, faint(ink, if can { 1.0 } else { 0.28 }));
        }
        if d.rows.is_empty() {
            framed(X, TOP, 1072.0, 104.0, 14.0, 2.0, 0.09, 0.07);
            put(&cut(&d.message, 1020.0, face(27, 400)), 680.0, TOP + 35.0, face(27, 400), white(0.6));
        }
        clip(X - 24.0, TOP - 24.0, 1130.0, FOOT - TOP + 24.0);
        let by = self.slide.sample(ui.now, matches!(at, Some(At::Row(..)))).round();
        let swapping = self.motion.iter().any(|m| m.position.moving(ui.now));
        let front = match self.at { At::Row(n, _) if swapping => Some(n), _ => None };
        // During a crossing draw the selected row last. The opaque backing
        // also masks hit targets behind a disabled arrow or a gap.
        for n in (0..d.rows.len()).filter(|&n| Some(n) != front).chain(front) {
            let Some(row) = d.rows.get(n) else { continue };
            let y = TOP + self.motion[n].position.px(ui.now) - by;
            if !(TOP - 130.0..FOOT).contains(&y) { continue }
            if swapping {
                fill(X, y, 1072.0, 104.0, 14.0, rgb(0, 0, 0));
                spot(X, y, 1072.0, 104.0, WALL);
            }
            if matches!(at, Some(At::Row(i,_)) if i == n) { cue(X, y, 1072.0, 104.0, TOP - 24.0, FOOT) }
            self.row(ui, row, n, y, at);
        }
        unclip();
        let notice = if self.draft.is_some() { tr(K::LugeBrowsePlaceRow, "Up or Down to move · OK to place · Back to cancel") } else if !d.notice.is_empty() { &d.notice } else if self.at == At::Reset { tr(K::LugeBrowseResetLayout,"Removes your custom order, hidden rows, and pinned rows for this page.") } else if self.editing { tr(K::SettingsHomeSectionsEditingHint,"Move rows into your preferred order.") }
            else { tr(K::LugeBrowseEditorHiddenEye,"A crossed eye means hidden.") };
        let note = if d.note == "This layout follows your profile across devices." {
            tr(K::LugeBrowseEditorProfileLayout,"This layout follows your profile across devices.")
        } else { &d.note };
        let footer = if self.draft.is_some() { notice.to_owned() } else { format!("{notice} {note}") };
        let font = control_face(&footer, 1080.0, 27, 400);
        put(&cut(&footer, 1080.0, font), 650.0, 1009.0, font, white(0.6));
        self.overlay.draw(ui,self.menu.as_mut().map(|menu| &mut menu.panel));
    }
}
impl Page {
    fn row(&self, ui: &mut Ui, row: &Shown, n: usize, y: f32, at: Option<At>) {
        let (pad, edge, ground) = if ui.away { (0.0, 0.09, 0.07) } else { self.motion[n].frame(ui.now) };
        framed(X - pad, y, 1072.0 + 2.0 * pad, 104.0, 14.0, 2.0, edge, ground);
        let (a, room) = (if row.shown { 1.0 } else { 0.42 }, if self.editing { 660.0 } else { 840.0 });
        put(&cut(&row.title, room, face(32, 500)), 680.0, y + 14.0, face(32, 500), white(a));
        let detail = if row.detail == "Shown when it has something in it" {
            tr(K::LugeBrowseEditorWhenPopulated,"Shown when it has something in it")
        } else { &row.detail };
        put(&cut(detail, room, face(27, 400)), 680.0, y + 54.0, face(27, 400), white(0.6 * a));
        let mut one = |what, x: f32, icon, can: bool| {
            if can { spot(x, y + 14.0, 76.0, 76.0, (ROW + what as u8, n)) }
            let on = at == Some(At::Row(n, what));
            let ink = key(x, y + 14.0, 76.0, on, if can { 0.09 } else { 0.04 });
            ui.icon(icon, x + 20.0, y + 34.0, 36, 36, faint(ink, if can { 1.0 } else { 0.28 }));
        };
        if self.editing {
            one(What::Up, 1354.0, Icon::Up, n > 0);
            one(What::Down, 1444.0, Icon::Down, n + 1 < self.data.rows.len());
        }
        one(What::Eye, 1534.0, if row.shown { Icon::Eye } else { Icon::EyeOff }, true);
        one(What::Menu, 1624.0, Icon::More, true);
    }
}
/// A button's ground, 76 high; gives the colour of what stands on it.
fn key(x: f32, y: f32, w: f32, on: bool, ground: f32) -> Ink {
    if on { ring(x, y, w, 76.0, 12.0); fill(x, y, w, 76.0, 12.0, rgb(237, 237, 237)); return rgb(17, 17, 17) }
    framed(x, y, w, 76.0, 12.0, 2.0, 0.1, ground);
    white(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::Shelf;
    fn data(rows: &[&str]) -> Arrange {
        Arrange { resettable:false, addable:false, pages: vec![Shelf { name: "Home".into(), on: true }], title: "Home".into(), about: String::new(), rows: rows.iter().map(|r| Shown { custom:false, id: r.to_string(), title: r.to_string(), shown: true, detail: String::new() }).collect(), message: String::new(), notice: String::new(), note: String::new() }
    }
    #[test]
    fn grab_and_reorder_follow_identity_even_on_an_immediate_reverse() {
        let (mut p, t) = (Page::new(data(&["a", "b"])), Instant::now());
        let at = |ms| t + std::time::Duration::from_millis(ms);
        for k in [Key::Right, Key::Ok, Key::Down] { p.key(k, t); }
        assert!(p.motion[0].grab.moving(at(159)));
        assert_eq!(p.motion[0].grab.now(at(160)), 1.0);
        assert_eq!(p.key(Key::Ok, at(160)), Did::Call(Action::two("arrangeMove", "a", 1)));
        p.renew(Data::Arrange(data(&["b", "a"])), at(160));
        assert_eq!(p.motion[1].frame(at(160)).0, 12.0);
        assert_eq!(p.motion[1].press.now(at(160)), 1.0);
        assert_eq!(p.motion[0].press.now(at(160)), 0.0);
        assert_eq!(p.motion[1].position.px(at(160)), 0.0);
        assert_eq!(p.motion[0].position.px(at(160)), STEP);
        let y = p.motion[1].position.px(at(230));
        assert!(y > 0.0 && y < STEP && y.fract() == 0.0);
        assert_eq!(p.motion[1].grab.now(at(230)), 1.0);
        p.renew(Data::Arrange(data(&["b", "a"])), at(230));
        assert_eq!(p.motion[1].position.px(at(230)), y);
        assert_eq!(p.key(Key::Ok, at(230)), Did::Call(Action::two("arrangeMove", "a", -1)));
        p.renew(Data::Arrange(data(&["a", "b"])), at(230));
        assert_eq!(p.motion[0].position.px(at(230)), y);
        assert_eq!(p.motion[0].position.now(at(2230)), 0.0);
        assert_eq!(p.motion[1].position.now(at(2230)), STEP);
        assert_eq!(p.motion[0].press.now(at(2230)), 0.0);
        assert!(!p.moving(at(2230)));
    }

    #[test]
    fn pointer_grab_retargets_and_removed_rows_leave_no_motion() {
        let (mut p, t) = (Page::new(data(&["a", "b"])), Instant::now());
        p.key(Key::Right, t);
        p.key(Key::Ok, t);
        p.point((ROW + What::Down as u8, 0), false, t);
        let mid = t + std::time::Duration::from_millis(80);
        let frame = p.motion[0].frame(mid);
        assert!(frame.0 > 0.0 && frame.0 < 12.0 && frame.0.fract() == 0.0);
        let lift = p.motion[0].grab.now(mid);
        assert!(lift > 0.0 && lift < 1.0);
        p.point((ROW + What::Eye as u8, 0), false, mid);
        assert_eq!(p.motion[0].grab.now(mid), lift);
        assert_eq!(p.motion[0].grab.to, 0.0);
        assert_eq!(p.motion[0].frame(mid), frame);
        let settled = mid + std::time::Duration::from_millis(160);
        assert_eq!(p.motion[0].frame(settled), (0.0, 0.09, 0.07));
        p.point((ROW + What::Down as u8, 0), false, settled);
        assert!(p.moving(settled));
        p.renew(Data::Arrange(data(&[])), settled);
        assert!(p.motion.is_empty());
        assert!(!p.moving(settled));
    }

    #[test]
    fn play_opens_row_actions_and_back_discards_an_unsaved_move() {
        let now = Instant::now();
        let mut p = Page::new(data(&["one","two","three"]));
        p.at = At::Row(0,What::Eye);
        assert_eq!(p.focused_play(),Did::Moved);
        assert_eq!(p.key(Key::Ok,now),Did::Moved);
        assert_eq!(p.key(Key::Down,now),Did::Moved);
        assert_eq!(p.motion[0].position.to,STEP);
        assert_eq!(p.key(Key::Back,now),Did::Moved);
        assert_eq!(p.motion[0].position.to,0.0);
        assert_eq!(p.at,At::Row(0,What::Eye));
        p.focused_play();
        p.key(Key::Ok,now);
        p.key(Key::Down,now);
        p.key(Key::Down,now);
        assert_eq!(p.key(Key::Ok,now),Did::Call(Action::two("arrangePlace","one",
            serde_json::json!({"through":"three","order":["one","two","three"]}))));
    }

    #[test]
    fn row_menu_moves_only_to_available_ends() {
        let now = Instant::now();
        for (row, down, distance) in [(0,1,2), (1,1,-1), (1,2,1), (2,1,-2)] {
            let mut page = Page::new(data(&["one","two","three"]));
            page.at = At::Row(row,What::Menu);
            assert_eq!(page.key(Key::Ok,now),Did::Moved);
            for _ in 0..down { page.key(Key::Down,now); }
            assert_eq!(page.key(Key::Ok,now),Did::Call(Action::two("arrangeMove",
                ["one","two","three"][row],distance)));
        }
        let mut page = Page::new(data(&["one"]));
        page.at = At::Row(0,What::Menu);
        page.key(Key::Ok,now);
        assert_eq!(page.key(Key::Ok,now),Did::Call(Action::one("arrangeShow","one")));
    }

    #[test]
    fn movement_keeps_the_row_id_and_signed_direction_separate() {
        let now = Instant::now();
        let id = "row \"2\", \\";
        let mut p = Page::new(data(&["first", id]));
        assert_eq!(p.key(Key::Ok, now), Did::Call(Action::one("arrangePage", 0)));
        p.at = At::Row(1, What::Up);
        assert_eq!(p.key(Key::Ok, now), Did::Call(Action::two("arrangeMove", id, -1)));
        p.at = At::Row(1, What::Eye);
        assert_eq!(p.key(Key::Ok, now), Did::Call(Action::one("arrangeShow", id)));
    }

    #[test]
    fn the_focus_goes_with_the_row_and_turns_round_at_the_end() {
        let (mut p, now) = (Page::new(data(&["a", "b", "c"])), Instant::now());
        for k in [Key::Right, Key::Ok, Key::Down] { p.key(k, now); }
        assert_eq!(p.at, At::Row(0, What::Down));
        assert_eq!(p.key(Key::Ok, now), Did::Call(Action::two("arrangeMove", "a", 1)));
        p.renew(Data::Arrange(data(&["b", "a", "c"])), now);
        assert_eq!(p.at, At::Row(1, What::Down));
        p.renew(Data::Arrange(data(&["b", "c", "a"])), now);
        assert_eq!(p.at, At::Row(2, What::Up));
    }
    #[test]
    fn done_still_reaches_visibility_while_editing_and_after_a_save() {
        let (mut p, now) = (Page::new(data(&["a", "b"])), Instant::now());
        for k in [Key::Right, Key::Ok, Key::Right, Key::Down] { p.key(k, now); }
        assert_eq!(p.key(Key::Ok, now), Did::Call(Action::one("arrangeShow", "a")));
        p.renew(Data::Arrange(data(&["b", "a"])), now);
        assert_eq!(p.at, At::Row(1, What::Eye));
        p.key(Key::Left, now);
        assert_eq!(p.at, At::Row(1, What::Up));
    }
    #[test]
    fn it_opens_on_its_page_and_done_goes_back() {
        let (mut p, now) = (Page::new(Arrange { resettable:false, pages: vec![], ..data(&[]) }), Instant::now());
        p.renew(Data::Arrange(data(&["a"])), now);
        assert_eq!(p.at, At::Shelf(0));
        p.key(Key::Right, now);
        assert_eq!(p.at, At::Done, "one row can't be put in order");
        assert_eq!(p.key(Key::Ok, now), Did::Back);
        assert_eq!(p.key(Key::Back, now), Did::Nothing);
    }
}
