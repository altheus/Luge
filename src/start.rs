//! Before Home: the server's address, signing in with a phone, and who is watching (`runtime/entry` decides, places are the
//! web app's, `web/start-*.json`). The keyboard is this program's own: the player's window has none of the television's.
use crate::draw::*;
use crate::localize::{active as language, label as tr, Key as K};
use crate::pictures::Fit;
use crate::Key;
use plx_gfx::gfx;
use serde::Deserialize;

const PILL: Ink = rgb(27, 28, 30);
const DARK: Ink = rgb(8, 9, 10);
const ROSE: Ink = rgb(255, 192, 192);
const FIELD_WIDTH: f32 = 810.0;
const FIELD_HEIGHT: f32 = 62.0;
const REVEAL_INSET: f32 = 8.0;
const REVEAL_SIDE: f32 = FIELD_HEIGHT - REVEAL_INSET * 2.0;

#[derive(Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum Kind { #[default] Wait, Server, Code, Profiles, Pin, Type, Ask, None }
#[derive(Deserialize, Clone, Debug)]
pub struct Who { pub id: String, pub name: String, pub image: String, pub initial: String }
#[derive(Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Step { pub kind: Kind, pub title: String, pub text: String, pub error: String, pub status: String, pub value: String, pub code: String, pub url: String, pub qr: Vec<String>, pub people: Vec<Who>, pub chosen: String,
    /// Input must go back to the same question, even when it looks like the next.
    pub prompt: Option<Prompt>,
    pub scan: bool,
    pub network: bool,
    pub same_account: bool,
    pub address_options_focus: bool,
    pub revision: u64,
    /// Over the pages, which stay as they are.
    pub over: bool,
    /// The word of the button that goes on (`Type`) or back (`Pin`).
    pub label: String,
    pub secret: bool,
    /// The pad takes nothing for now.
    pub busy: bool,
    pub forgot: bool,
    /// Many small pictures without names.
    pub small: bool,
    /// Buttons: the word, and what `act` is told.
    pub actions: Vec<(String, String)>,
}

/// A texture of the page's own, gone with it.
pub(crate) struct Tex(pub u32, pub f32);
impl Drop for Tex { fn drop(&mut self) { gfx::delete_tex(self.0) } }

#[derive(Clone, PartialEq, Debug)]
pub enum Act { AddressOptions, Layer(u8), Named(usize), Type(String), Erase, Clear, Mic, Reveal, Go, Call(&'static str), Person(usize) }
pub(crate) struct Box4 { pub x: f32, pub y: f32, pub w: f32, pub h: f32, pub act: Act }
#[derive(Debug, PartialEq)]
pub enum Did { Nothing, Moved, Call(&'static str, Option<String>) }

pub struct Page {
    pub data: Step,
    /// What has the focus, by what it does: it stays when others come or go.
    on: Act,
    typed: String,
    revealed: bool,
    /// Of the full keyboard: small letters, capitals, signs.
    layer: u8,
    /// The PIN is on its way to the server.
    sent: bool,
    qr: Option<Tex>,
    ground: Option<(u8, Tex)>,
}

/// The nearest box from `on` in one direction. Left and right stay in their line.
pub(crate) fn near(all: &[Box4], on: usize, key: Key) -> Option<usize> {
    let a = &all[on];
    let gap = |a0: f32, a1: f32, b0: f32, b1: f32| (b0 - a1).max(a0 - b1).max(0.0);
    let score = |b: &Box4| {
        let (main, cross, off) = match key {
            Key::Right => (b.x - a.x - a.w, gap(a.y, a.y + a.h, b.y, b.y + b.h), 0.0),
            Key::Left => (a.x - b.x - b.w, gap(a.y, a.y + a.h, b.y, b.y + b.h), 0.0),
            Key::Down => (b.y - a.y - a.h, gap(a.x, a.x + a.w, b.x, b.x + b.w), (b.x + b.w / 2.0 - a.x - a.w / 2.0).abs()),
            Key::Up => (a.y - b.y - b.h, gap(a.x, a.x + a.w, b.x, b.x + b.w), (b.x + b.w / 2.0 - a.x - a.w / 2.0).abs()),
            _ => return None,
        };
        (main >= -1.0 && (cross == 0.0 || matches!(key, Key::Up | Key::Down))).then_some(main * 4.0 + cross + off * 0.1)
    };
    all.iter().enumerate().filter(|(n, _)| *n != on).filter_map(|(n, b)| Some((n, score(b)?))).min_by(|a, b| a.1.total_cmp(&b.1)).map(|(n, _)| n)
}

const PAD: [&str; 12] = ["1", "2", "3", "4", "5", "6", "7", "8", "9", "Clear", "0", "<"];
const LETTERS: [&str; 4] = ["1234567890", "qwertyuiop", "asdfghjkl-", "zxcvbnm.:/"];
/// The full keyboard: small letters, capitals, signs.
const KEYS: [[&str; 4]; 3] = [["1234567890", "qwertyuiop", "asdfghjkl'", "zxcvbnm.-_"], ["1234567890", "QWERTYUIOP", "ASDFGHJKL'", "ZXCVBNM.-_"], ["!@#$%^&*()", "-_=+[]{}\\|", ";:'\",.<>/?", "`~£€äöüßéñ"]];
/// The address card: its left edge inside, and its top.
const CARD: (f32, f32) = (555.0, 234.0);

// The first sign-in page can arrive before Plyn knows the TV language.
// Only an explicit control marker permits translating a field. Names, links,
// input and service notices continue to use their original bytes.
#[derive(Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub enum Prompt { Server, Viewer, Create, Approval, Failed, Denied, Expired }

impl Step {
    fn heading(&self, lang: crate::localize::Language) -> &str {
        let key = match (self.kind, self.prompt) {
            (Kind::Server, Some(Prompt::Server)) => K::ServersHeadline,
            (Kind::Profiles, Some(Prompt::Viewer)) => K::ProfilesHeadline,
            (Kind::Code, Some(Prompt::Create | Prompt::Approval | Prompt::Failed | Prompt::Denied | Prompt::Expired)) => K::SyncUseAnotherDevice,
            _ => return &self.title,
        };
        lang.caption(key, &self.title)
    }

    fn instruction(&self, lang: crate::localize::Language) -> &str {
        match (self.kind, self.prompt) {
            (Kind::Server, Some(Prompt::Server)) => lang.caption(K::SetupPhoneEnterAddress, &self.text),
            (Kind::Code, _) if self.scan => lang.caption(K::LugeScan, &self.text),
            _ => &self.text,
        }
    }

    fn pairing_status(&self, lang: crate::localize::Language) -> &str {
        if self.kind != Kind::Code { return &self.status; }
        let key = match self.prompt {
            Some(Prompt::Create) => K::CommonLoading,
            Some(Prompt::Approval) => K::TvSignInStatusWaiting,
            Some(Prompt::Failed) => K::TvSignInStatusCouldntFinish,
            Some(Prompt::Denied) => K::TvSignInStatusDenied,
            Some(Prompt::Expired) => K::TvPairApprovalExpired,
            _ => return &self.status,
        };
        lang.caption(key, &self.status)
    }
}

impl Page {
    pub fn new(data: Step) -> Page {
        let on = match data.kind { Kind::Server if data.address_options_focus => Act::AddressOptions, Kind::Server | Kind::Type => Act::Type("q".into()), Kind::Ask => Act::Named(0), Kind::Pin => Act::Type("1".into()), Kind::Profiles if data.people.is_empty() => Act::Named(0),
            Kind::Profiles => Act::Person(0),
            _ => Act::Call(if !data.error.is_empty() { "newCode" } else if data.same_account { "password" } else { "changeServer" }) };
        let typed = if matches!(data.kind, Kind::Server | Kind::Type) { data.value.clone() } else { String::new() };
        Page { data, on, typed, revealed: false, layer: 0, sent: false, qr: None, ground: None }
    }
    /// The same step with news keeps its focus; the ground stays in any case.
    pub fn renew(&mut self, data: Step) {
        let ground = self.ground.take();
        let same = self.data.kind == data.kind && (data.kind == Kind::Code && data.same_account == self.data.same_account || data.kind == Kind::Pin && data.busy && self.data.busy);
        let (failed, qr) = (self.data.error.is_empty() && !data.error.is_empty(), if same && self.data.qr == data.qr { self.qr.take() } else { None });
        let on = self.on.clone();
        *self = Page::new(data);
        // A retry or a recovered connection removes New code. Never leave OK
        // attached to the old, now invisible, button.
        if same && !failed && !(on == Act::Call("newCode") && self.data.error.is_empty()) { self.on = on }
        self.ground = ground;
        self.qr = qr;
    }

    fn boxes(&self) -> Vec<Box4> {
        let b = |x: f32, y: f32, w: f32, h: f32, act: Act| Box4 { x, y, w, h, act };
        match self.data.kind {
            Kind::Wait | Kind::None => vec![],
            Kind::Server => {
                let (x, y) = (CARD.0, CARD.1 + 282.0);
                let mut all: Vec<Box4> = LETTERS.iter().enumerate().flat_map(|(r, line)| line.chars().enumerate().map(move |(c, ch)| b(x + c as f32 * 82.0, y + r as f32 * 68.0, 72.0, 58.0, Act::Type(ch.into())))).collect();
                let y = y + 4.0 * 68.0;
                for (at, w, act) in [(0.0, 154.0, Act::Type("https://".into())), (164.0, 72.0, Act::Type("_".into())), (246.0, 113.0, Act::Type(".com".into())), (369.0, 113.0, Act::Erase), (492.0, 113.0, Act::Clear), (615.0, 195.0, Act::Go)] { all.push(b(x + at, y, w, 58.0, act)) }
                all.push(b(x,y+72.0,320.0,58.0,Act::AddressOptions));
                all
            }
            Kind::Type => {
                let (x, y) = (CARD.0, CARD.1 + 282.0);
                let mut all: Vec<Box4> = KEYS[self.layer as usize].iter().enumerate().flat_map(|(r, line)| line.chars().enumerate().map(move |(c, ch)| b(x + c as f32 * 82.0, y + r as f32 * 68.0, 72.0, 58.0, Act::Type(ch.into())))).collect();
                let y = y + 4.0 * 68.0;
                for (at, w, act) in [(0.0, 113.0, Act::Layer(if self.layer == 1 { 0 } else { 1 })), (123.0, 113.0, Act::Layer(if self.layer == 2 { 0 } else { 2 })), (246.0, 113.0, Act::Type(" ".into())), (369.0, 113.0, Act::Erase), (492.0, 113.0, Act::Clear), (615.0, 195.0, Act::Go)] { all.push(b(x + at, y, w, 58.0, act)) }
                if self.data.secret {
                    all.push(b(x + FIELD_WIDTH - REVEAL_INSET - REVEAL_SIDE,
                        CARD.1 + 196.0 + REVEAL_INSET, REVEAL_SIDE, REVEAL_SIDE, Act::Reveal));
                }
                all
            }
            Kind::Ask => self.buttons(640.0),
            Kind::Code => code_controls(!self.data.error.is_empty(), self.data.network, self.data.same_account, self.code_top() + 424.0 + self.error_room())
                .into_iter().map(|(area, _)| area).collect(),
            Kind::Profiles => {
                let n = self.data.people.len();
                let lines = n.div_ceil(6).max(1);
                let top = 400.0 - (lines - 1) as f32 * 158.0;
                let mut all: Vec<Box4> = (0..n).map(|i| {
                    let (r, c) = (i / 6, i % 6);
                    let here = (n - r * 6).min(6) as f32;
                    b(((1920.0 - here * 284.0 + 28.0) / 2.0 + c as f32 * 284.0 + 18.0).round(), top + r as f32 * 316.0, 220.0, 220.0, Act::Person(i))
                }).collect();
                if self.data.small {
                    let lines = n.div_ceil(10).max(1);
                    for (i, one) in all.iter_mut().enumerate() {
                        let (r, c) = (i / 10, i % 10);
                        let here = (n - r * 10).min(10) as f32;
                        (one.x, one.y, one.w, one.h) = (((1920.0 - here * 152.0 + 32.0) / 2.0 + c as f32 * 152.0).round(), (540.0 - lines as f32 * 76.0).round() + r as f32 * 152.0, 120.0, 120.0);
                    }
                }
                // One alone is what the list in the middle makes.
                if n == 1 && self.data.actions.is_empty() { (all[0].x, all[0].y) = (370.0, 400.0) }
                all.extend(self.buttons(878.0));
                all
            }
            Kind::Pin => {
                let mut all = vec![b(72.0, 152.0, 146.0, 54.0, Act::Call("pinBack"))];
                if self.data.forgot { all.push(b(230.0, 152.0, 176.0, 54.0, Act::Call("padForgot"))) }
                for (n, word) in PAD.iter().enumerate() {
                    let act = match *word { "Clear" => Act::Clear, "<" => Act::Erase, d => Act::Type(d.into()) };
                    all.push(b([730.0, 887.0, 1043.0][n % 3], 534.0 + (n / 3) as f32 * 68.0, 147.0, 58.0, act));
                }
                if !self.typed.is_empty() { all.push(b(888.0, 838.0, 144.0, 54.0, Act::Go)) }
                all
            }
        }
    }

    /// The named buttons, centred in one line from `y` on.
    fn buttons(&self, y: f32) -> Vec<Box4> {
        let widths: Vec<f32> = self.data.actions.iter().map(|w| (wide(&w.0, face(22, 600)).round() + 38.0).max(150.0)).collect();
        let mut x = ((1920.0 - widths.iter().sum::<f32>() - 12.0 * widths.len().saturating_sub(1) as f32) / 2.0).round();
        widths.into_iter().enumerate().map(|(n, w)| { let one = Box4 { x, y, w, h: 48.0, act: Act::Named(n) }; x += w + 12.0; one }).collect()
    }

    /// The pointer is on the box with this number.
    pub fn point(&mut self, n: usize) -> bool {
        let Some(act) = self.boxes().into_iter().nth(n).map(|b| b.act).filter(|a| *a != self.on) else { return false };
        self.on = act;
        true
    }
    pub fn conceal(&mut self) { self.revealed = false; }
    pub fn key(&mut self, key: Key) -> Did {
        if key == Key::Back {
            self.conceal();
            return match self.data.kind { Kind::Server if !self.typed.is_empty() && self.typed != self.data.value => { self.typed.pop(); Did::Moved } Kind::Pin => Did::Call("pinBack", None), Kind::Type => Did::Call("typeBack", None), Kind::Ask => Did::Call("act", self.data.actions.first().map(|a| a.1.clone())), _ => Did::Call("startBack", None) };
        }
        let all = self.boxes();
        if all.is_empty() { return Did::Nothing }
        let on = all.iter().position(|b| b.act == self.on).unwrap_or(0);
        if key != Key::Ok {
            let Some(to) = near(&all, on, key) else { return Did::Nothing };
            self.on = all[to].act.clone();
            return Did::Moved;
        }
        let pin = self.data.kind == Kind::Pin;
        if self.data.busy && !matches!(all[on].act, Act::Call(_)) { return Did::Nothing }
        if self.sent { return Did::Nothing }
        match all[on].act.clone() {
            // The same button leads back.
            Act::Layer(n) => { self.on = Act::Layer(if n == 0 { self.layer } else { 0 }); self.layer = n }
            Act::Named(n) => return self.data.actions.get(n).map_or(Did::Nothing, |a| Did::Call("act", Some(a.1.clone()))),
            Act::Type(s) => {
                if self.typed.len() + s.len() <= if pin { 12 } else { 200 } { self.typed += &s }
                if pin && self.typed.len() == 4 { self.sent = true; return Did::Call("pin", Some(self.typed.clone())) }
            }
            Act::Erase => { self.typed.pop(); }
            Act::Clear => self.typed.clear(),
            Act::Mic => return Did::Nothing,
            Act::Reveal => self.revealed = !self.revealed,
            Act::Go if self.typed.is_empty() => return Did::Nothing,
            Act::Go => { self.conceal(); self.sent = true; return Did::Call(match self.data.kind { Kind::Pin => "pin", Kind::Type => "typed", _ => "server" }, Some(self.typed.clone())) }
            Act::AddressOptions => return Did::Call("serverOptions",Some(self.typed.clone())),
            Act::Call(what) => return Did::Call(what, None),
            Act::Person(n) => return self.data.people.get(n).map_or(Did::Nothing, |p| Did::Call("profile", Some(p.id.clone()))),
        }
        Did::Moved
    }

    fn error_lines(&self) -> Vec<String> { if self.data.error.is_empty() { vec![] } else { wrap(&self.data.error, 639.0, face(22, 400), 3) } }
    fn error_room(&self) -> f32 { let n = self.error_lines().len(); if n == 0 { 0.0 } else { 42.0 + 26.0 * n as f32 } }
    fn code_top(&self) -> f32 { (540.0 - (478.0 + self.error_room()) / 2.0).floor() }

    pub fn draw(&mut self, ui: &mut Ui) {
        let kind = match self.data.kind { Kind::Code => 1, Kind::Profiles | Kind::Pin | Kind::Ask => 2, Kind::Server | Kind::Type => 0, _ => self.ground.as_ref().map_or(2, |g| g.0) };
        if self.ground.as_ref().is_none_or(|g| g.0 != kind) { self.ground = Some((kind, ground(kind))) }
        gfx::draw_tex(self.ground.as_ref().unwrap().1 .0, 0.0, 0.0, 1920.0, 1080.0, 0.0, white(1.0).as_ptr());
        for (n, b) in self.boxes().iter().enumerate() { spot(b.x, b.y, b.w, b.h, (0, n)) }
        match self.data.kind {
            Kind::Wait | Kind::None => centred(&self.data.text, 960.0, 524.0, face(27, 400), faint(TEXT, 0.7)),
            Kind::Server | Kind::Type => self.server(ui),
            Kind::Ask => self.ask(),
            Kind::Code => self.code(),
            Kind::Profiles => self.profiles(ui),
            Kind::Pin => self.pin(ui),
        }
    }

    fn server(&mut self, ui: &mut Ui) {
        let (x, y) = CARD;
        card(x - 49.0, y - 49.0, 908.0, if self.data.kind == Kind::Server { 772.0 } else { 710.0 }, 28.0, 80.0, 0.45);
        let full = self.data.kind == Kind::Type;
        spaced(&format!("{} FOR LG WEBOS", crate::APP.to_uppercase()), x, y, face(22, 700), GREY, 2.0);
        let lang = crate::localize::device();
        let title = self.data.heading(lang);
        let title_font = control_face(title, 810.0, 48, 700);
        put(&cut(title, 810.0, title_font), x, y + 33.0, title_font, TEXT);
        let (words, ink) = if self.data.error.is_empty() { (self.data.instruction(lang), faint(TEXT, 0.7)) } else { (self.data.error.as_str(), ROSE) };
        for (n, line) in wrap(words, 810.0, face(22, 400), 2).iter().enumerate() { put(line, x, y + 114.0 + 28.0 * n as f32, face(22, 400), ink) ; }
        let field = y + 196.0;
        outline(x, field, FIELD_WIDTH, FIELD_HEIGHT, 14.0, 2.0, white(0.4), rgb(11, 16, 25));
        let f = face(24, 400);
        let typed = if self.data.secret && !self.revealed { "•".repeat(self.typed.chars().count()) } else { self.typed.clone() };
        if full && typed.is_empty() { fill(x + 21.0, field + 16.0, 2.0, 30.0, 0.0, TEXT) } else if typed.is_empty() { put("silo.example.com", x + 20.0, field + 16.0, f, white(0.4)); fill(x + 19.0, field + 16.0, 2.0, 30.0, 0.0, TEXT) } else {
            // The end is what is being typed.
            let mut from = 0;
            while wide(&typed[from..], f) > if self.data.secret { 760.0 - REVEAL_SIDE } else { 760.0 } { from += typed[from..].chars().next().map_or(1, char::len_utf8) }
            let end = put(&typed[from..], x + 20.0, field + 16.0, f, TEXT);
            fill((x + 21.0 + end).round(), field + 16.0, 2.0, 30.0, 0.0, TEXT);
        }
        for b in self.boxes() {
            let on = b.act == self.on;
            if b.act == Act::Reveal {
                fill(b.x, b.y, b.w, b.h, 9.0, if on { TEXT } else { white(0.10) });
                let icon = if self.revealed { Icon::Eye } else { Icon::EyeOff };
                ui.icon(icon, b.x + 11.0, b.y + 11.0, 24, 24, if on { DARK } else { TEXT });
                continue
            }
            let word = match &b.act { Act::Type(s) if s == " " => language().word(K::LugeSpace), Act::Type(s) => s.as_str(), Act::AddressOptions => lang.word(K::LugeSetupAdvanced), Act::Clear => language().word(K::ShellFieldClear), Act::Layer(0) => "abc", Act::Layer(1) => "ABC", Act::Layer(_) => "#+=", Act::Go if full => self.data.label.as_str(), Act::Go => language().word(K::CompanionContinue), _ => "" };
            if b.act == Act::Go { button(&b, word, on, !self.typed.is_empty() && !self.sent); continue }
            if b.act == Act::AddressOptions { button(&b, word, on, !self.sent); continue }
            cap(ui, &b, word, on);
        }
    }

    fn code(&mut self) {
        let d = &self.data;
        let (x, y) = (415.0, self.code_top());
        card(350.0, y - 59.0, 1220.0, 596.0 + self.error_room(), 32.0, 90.0, 0.48);
        let sign_in = language().sign_in("Silo").to_uppercase();
        spaced(&sign_in, x, y, face(22, 700), GREY, 2.0);
        let lang = crate::localize::device();
        let title = d.heading(lang);
        let title_font = control_face(title, 667.0, 48, 700);
        put(&cut(title, 667.0, title_font), x, y + 33.0, title_font, TEXT);
        if d.scan {
            let (lines, f) = flowing_hint(d.instruction(lang), 650.0, 2);
            for (n, line) in lines.into_iter().take(2).enumerate() {
                put(&cut(line, 650.0, f), x, y + 118.0 + 34.0 * n as f32, f, faint(TEXT, 0.72));
            }
        } else {
            for (n, line) in wrap(&d.text, 650.0, face(22, 400), 2).iter().enumerate() { put(line, x, y + 118.0 + 34.0 * n as f32, face(22, 400), faint(TEXT, 0.72)); }
        }
        if d.code.is_empty() { spaced("•••• ••••", x, y + 212.0, face(86, 700), faint(TEXT, 0.28), 10.0) } else { spaced(&d.code, x, y + 212.0, face(86, 700), TEXT, 10.0) }
        gfx::draw_shadow(x, y + 342.0, 10.0, 10.0, 5.0, 18.0, 0.0, 5.0, faint(rgb(241, 196, 83), 0.35).as_ptr());
        fill(x, y + 342.0, 10.0, 10.0, 5.0, faint(rgb(241, 196, 83), 0.78));
        put(&cut(d.pairing_status(lang), 647.0, face(22, 700)), x + 20.0, y + 334.0, face(22, 700), faint(TEXT, 0.78));
        put(&cut(&d.url, 666.0, face(22, 400)), x, y + 374.0, face(22, 400), faint(TEXT, 0.55));
        let lines = self.error_lines();
        if !lines.is_empty() {
            fill(x, y + 418.0, 667.0, 24.0 + 26.0 * lines.len() as f32, 12.0, [210.0 / 255.0, 64.0 / 255.0, 64.0 / 255.0, 0.15]);
            for (n, line) in lines.iter().enumerate() { put(line, x + 14.0, y + 430.0 + 26.0 * n as f32, face(22, 400), ROSE); }
        }
        for (area, word) in code_controls(!d.error.is_empty(), d.network, d.same_account, y + 424.0 + self.error_room()) {
            button(&area, word, area.act == self.on, true);
        }
        let (qx, qy) = (1145.0, 305.0);
        fill(qx, qy, 360.0, 360.0, 22.0, white(if d.qr.is_empty() { 0.25 } else { 1.0 }));
        if self.qr.is_none() && !d.qr.is_empty() { self.qr = Some(squares(&d.qr, 360)) }
        if let Some(q) = &self.qr { let at = ((360.0 - q.1) / 2.0).floor(); gfx::draw_tex(q.0, qx + at, qy + at, q.1, q.1, 0.0, white(1.0).as_ptr()) }
        let (lines, f) = hint(language().word(K::LugeApproveTv));
        for (n, line) in lines.into_iter().take(3).enumerate() {
            centred(&cut(line, 359.0, f), 1325.0, 685.0 + 31.0 * n as f32, f, faint(TEXT, 0.58));
        }
    }

    fn profiles(&mut self, ui: &mut Ui) {
        let d = &self.data;
        let title = d.heading(crate::localize::device());
        let w = spaced_wide(title, face(40, 900), -1.0);
        spaced(title, (960.0 - w / 2.0).round(), 144.0, face(40, 900), rgb(245, 245, 243), -1.0);
        centred(&cut(&d.text, 1600.0, face(22, 400)), 960.0, 200.0, face(22, 400), [235.0 / 255.0, 238.0 / 255.0, 245.0 / 255.0, 0.62]);
        for (n, line) in wrap(&d.error, 1100.0, face(24, 400), 2).iter().enumerate() { centred(line, 960.0, if d.people.is_empty() { 480.0 } else { 260.0 } + 34.0 * n as f32, face(24, 400), ROSE) }
        for b in self.boxes() {
            let on = b.act == self.on;
            let Act::Person(n) = b.act else {
                self.named(&b, on);
                continue;
            };
            let who = &d.people[n];
            if on {
                let (rim, side) = if d.small { (6.0, 132.0) } else { (10.0, 240.0) };
                gfx::draw_shadow(b.x - rim, b.y - rim, side, side, side / 2.0, 40.0, 0.0, side / 2.0, white(0.24).as_ptr());
                fill(b.x - rim, b.y - rim, side, side, side / 2.0, white(0.96));
            }
            if d.small { avatar(ui, who, b.x, b.y, 120.0, face(32, 900), 40.0); continue }
            avatar(ui, who, b.x, b.y, 220.0, face(74, 900), 65.0);
            centred(&cut(&who.name, 240.0, face(32, 700)), b.x + 110.0, b.y + 244.0, face(32, 700), if on { TEXT } else { white(0.68) });
        }
    }

    fn pin(&mut self, ui: &mut Ui) {
        let d = &self.data;
        // Its picture is Profiles' own; here only the letter is known.
        let who = Who { id: String::new(), name: d.title.clone(), image: d.url.clone(), initial: d.code.clone() };
        if !d.code.is_empty() || !d.url.is_empty() { avatar(ui, &who, 912.0, 234.0, 96.0, face(32, 900), 28.0) }
        centred(&cut(&d.title, 1200.0, face(48, 700)), 960.0, 337.0, face(48, 700), TEXT);
        if d.error.is_empty() { centred(if d.text.is_empty() { tr(K::PinPrompt, "Enter this profile’s PIN") } else { &d.text }, 960.0, 418.0, face(22, 400), TEXT) } else { centred(&cut(&d.error, 1200.0, face(22, 400)), 960.0, 418.0, face(22, 400), ROSE) }
        let words = if self.typed.is_empty() { tr(K::ProfilesFormPinTitle, "Enter PIN").to_string() } else { "•".repeat(self.typed.len()) };
        let w = spaced_wide(&words, face(22, 400), 7.0);
        spaced(&words, (960.0 - w / 2.0).round(), 466.0, face(22, 400), TEXT, 7.0);
        let back_label = format!("‹ {}", language().word(K::AccountProfiles));
        let mut go = Box4 { x: 888.0, y: 838.0, w: 144.0, h: 54.0, act: Act::Go };
        for b in self.boxes() {
            let on = b.act == self.on;
            match &b.act { Act::Call("padForgot") => button(&b, language().word(K::LugeForgotPin), on, true), Act::Call(_) => button(&b, if d.label.is_empty() { &back_label } else { &d.label }, on, true), Act::Go => go = b, Act::Type(s) => cap(ui, &b, s, on), Act::Clear => cap(ui, &b, language().word(K::ShellFieldClear), on), _ => cap(ui, &b, "", on) }
        }
        button(&go, if self.sent { language().word(K::PinChecking) } else { language().word(K::CompanionContinue) }, self.on == Act::Go && !self.typed.is_empty(), !self.typed.is_empty() && !self.sent);
    }
}

impl Page {
    fn named(&self, b: &Box4, on: bool) {
        let Act::Named(n) = b.act else { return };
        if on { ring(b, 24.0) }
        outline(b.x, b.y, b.w, b.h, 24.0, 1.0, white(0.13), white(0.08));
        centred(&self.data.actions[n].0, b.x + b.w / 2.0, b.y + 11.0, face(22, 600), TEXT);
    }
    fn ask(&self) {
        centred(&self.data.title, 960.0, 380.0, face(48, 700), TEXT);
        for (n, line) in wrap(&self.data.text, 900.0, face(24, 400), 4).iter().enumerate() { centred(line, 960.0, 464.0 + 34.0 * n as f32, face(24, 400), faint(TEXT, 0.72)) }
        for b in self.boxes() { self.named(&b, b.act == self.on) }
    }
}
fn avatar(ui: &mut Ui, who: &Who, x: f32, y: f32, size: f32, f: i32, down: f32) {
    let got = ui.art.get(&who.image, size as u32, size as u32, Fit::Cover, ui.now);
    if got.is_none_or(|p| p.shown < 1.0) {
        fill(x, y, size, size, size / 2.0, TEXT);
        if who.image.is_empty() || ui.art.failed(&who.image, size as u32, size as u32, Fit::Cover) { centred(&who.initial, x + size / 2.0, y + down, f, DARK) }
    }
    if let Some(p) = got { picture(p, x, y, size, size, size / 2.0, p.shown) }
}
fn card(x: f32, y: f32, w: f32, h: f32, r: f32, blur: f32, dark: f32) {
    gfx::draw_shadow(x, y + 32.0, w, h, r, blur, 0.0, -1.0, [0.0, 0.0, 0.0, dark].as_ptr());
    outline(x, y, w, h, r, 1.0, white(0.08), [17.0 / 255.0, 22.0 / 255.0, 32.0 / 255.0, 0.95]);
}
fn ring(b: &Box4, r: f32) { crate::draw::ring(b.x, b.y, b.w, b.h, r) }
/// The light one goes on, the dark ones lead elsewhere.
// The action names also drive OK and pointer input. Translate only the
// caption. Use shorter wording if all three buttons share the same row.
fn code_actions(error: bool) -> [(&'static str, &'static str); 3] {
    let language = crate::localize::active();
    let mut row = [
        (language.caption(K::LugeNewCode, "New code"), "newCode"),
        (language.caption(K::TvSignInActionPassword, "Use password instead"), "password"),
        (language.caption(K::CommonChangeServer, "Change server"), "changeServer"),
    ];
    let need = row[usize::from(!error)..].iter()
        .map(|(text, _)| wide(text, face(22,600)).round() + 60.0).sum::<f32>() - 12.0;
    if need > 667.0 {
        row[1].0 = language.caption(K::SignInPassword, "Use password instead");
    }
    row
}

fn code_controls(error: bool, network: bool, same: bool, y: f32) -> Vec<(Box4, &'static str)> {
    let mut actions = code_actions(error);
    if network { actions[1].0 = language().word(K::CommonSignIn); }
    let shown = &actions[usize::from(!error)..3-usize::from(same)];
    let natural = |word| wide(word, face(22, 600)).round() + 48.0;
    let need: f32 = shown.iter().map(|(w, _)| natural(*w)).sum();
    let room = 667.0 - 12.0 * (shown.len() - 1) as f32;
    let scale = (room / need).min(1.0);
    let mut x = 415.0;
    shown.iter().map(|&(word, act)| {
        let w = (natural(word) * scale).floor();
        let area = Box4 { x, y, w, h: 54.0, act: Act::Call(act) };
        x += w + 12.0;
        (area, word)
    }).collect()
}

// The approval hint contains no server or account text. Keep mark clusters
// together and allow flowing scripts without spaces, including Thai and CJK.
fn hint_lines(text: &str, room: f32, font: i32) -> Vec<&str> {
    let mut lines = vec![];
    let mut rest = text;
    while !rest.is_empty() {
        if wide(rest, font) <= room { lines.push(rest); break; }
        let stop = rest.char_indices().skip(1).filter(|&(_, c)| {
            c.is_whitespace() || matches!(u32::from(c),
                0x3041..=0x3096 | 0x30a1..=0x30fa | 0x3400..=0x9fff | 0xac00..=0xd7a3
                | 0x0e01..=0x0e2e | 0x0e40..=0x0e44)
        }).map(|(i, _)| i).collect::<Vec<_>>();
        let count = stop.partition_point(|&i| wide(&rest[..i],font) <= room);
        if count == 0 { lines.push(rest); break; }
        let (one, next) = rest.split_at(stop[count-1]);
        lines.push(one.trim_end());
        rest = next.trim_start();
    }
    lines
}

fn hint(text: &str) -> (Vec<&str>, i32) {
    flowing_hint(text, 359.0, 3)
}

fn flowing_hint(text: &str, room: f32, count: usize) -> (Vec<&str>, i32) {
    for px in (17..=22).rev() {
        let f = face(px, 400);
        let lines = hint_lines(text, room, f);
        if lines.len() <= count && lines.iter().all(|l| wide(l, f) <= room) {
            return (lines, f);
        }
    }
    (hint_lines(text, room, face(16, 400)), face(16, 400))
}

fn button(b: &Box4, word: &str, on: bool, can: bool) {
    let r = b.h / 2.0;
    if on { ring(b, r) }
    let (ground, ink) = if b.act == Act::Go { (TEXT, DARK) } else { (PILL, TEXT) };
    fill(b.x, b.y, b.w, b.h, r, faint(ground, if can { 1.0 } else { 0.45 }));
    control_centre(word, b.x + b.w / 2.0, b.y + (b.h - 26.0) / 2.0, b.w - 16.0, 22, 600, ink);
}
/// A key of a pad or keyboard.
pub(crate) fn cap(ui: &mut Ui, b: &Box4, word: &str, on: bool) {
    if on {
        gfx::draw_shadow(b.x, b.y, b.w, b.h, 14.0, 24.0, 0.0, 14.0, white(0.28).as_ptr());
        outline(b.x - 2.0, b.y - 2.0, b.w + 4.0, b.h + 4.0, 16.0, 2.0, white(0.88), white(0.0));
    }
    outline(b.x, b.y, b.w, b.h, 14.0, 1.0, white(0.12), white(if on { 0.15 } else { 0.07 }));
    if word.is_empty() { ui.icon(if b.act == Act::Mic { Icon::Mic } else { Icon::Erase }, b.x + (b.w / 2.0).floor() - 14.0, b.y + 15.0, 28, 28, TEXT) } else { control_centre(word, b.x + b.w / 2.0, b.y + 14.0, b.w - 12.0, 24, 400, TEXT) }
}

/// Whole-pixel modules with four clear modules on every side of the code.
pub(crate) fn squares(rows: &[String], room: usize) -> Tex {
    let n = rows.len();
    let one = (room / (n + 8)).max(1);
    let side = n * one;
    let px: Vec<u8> = (0..side * side).flat_map(|i| { let v = if rows[i / side / one].as_bytes().get(i % side / one) == Some(&b'1') { 0 } else { 255 }; [v, v, v, 255] }).collect();
    Tex(gfx::upload_rgba(0, side as i32, side as i32, px.as_ptr()), side as f32)
}

/// The grounds of the web app's CSS: a light over a slope (0 address, 1 code), two lights (2 profiles). Half size, with a
/// grain finer than a step of colour, so the dark slopes have no bands.
fn ground(kind: u8) -> Tex {
    const W: usize = 960;
    const H: usize = 540;
    type Light = ((f32, f32), (f32, f32), [f32; 3], f32, f32);
    let blue = [47.0, 84.0, 255.0];
    let lights: &[Light] = match kind {
        0 => &[((384.0, 162.0), (1789.0, 1789.0), blue, 0.16, 0.33)],
        1 => &[((1497.6, 270.0), (1703.0, 1703.0), blue, 0.14, 0.28)],
        _ => &[((345.6, 885.6), (2226.5, 1252.4), [75.0, 96.0, 142.0], 0.12, 0.45), ((960.0, 367.2), (1357.6, 1008.0), [116.0, 128.0, 164.0], 0.2, 0.48)],
    };
    let mut px = Vec::with_capacity(W * H * 4);
    let mut seed = 0x9E37_79B9u32;
    for y in 0..H {
        for x in 0..W {
            let (x, y) = (x as f32 * 2.0 + 1.0, y as f32 * 2.0 + 1.0);
            let mut c = if kind == 2 { [9.0, 11.0, 16.0] } else {
                let t = ((x - 960.0) * 0.5736 + (y - 540.0) * 0.8192) / 1986.0 + 0.5;
                [9.0 - 4.0 * t, 13.0 - 6.0 * t, 21.0 - 10.0 * t]
            };
            for (at, size, ink, a, end) in lights {
                let far = (((x - at.0) / size.0).powi(2) + ((y - at.1) / size.1).powi(2)).sqrt();
                let a = a * (1.0 - far / end).max(0.0);
                for (c, i) in c.iter_mut().zip(ink) { *c += (i - *c) * a }
            }
            seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5;
            let grain = (seed >> 24) as f32 / 256.0;
            px.extend(c.map(|v| (v + grain) as u8));
            px.push(255);
        }
    }
    Tex(gfx::upload_rgba(0, W as i32, H as i32, px.as_ptr()), W as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn early_entry_uses_the_device_language_available_when_the_page_is_painted() {
        let mut d: Step = serde_json::from_value(serde_json::json!({
            "kind":"code", "title":"Use another device", "text":"Scan with your phone.",
            "prompt":"approval", "scan":true, "status":"Waiting for approval…", "code":"KLMN-4821"
        })).unwrap();
        let en = crate::localize::Language::resolve_for_test("en");
        let fr = crate::localize::Language::resolve_for_test("fr");
        assert_eq!(d.heading(en), "Use another device");
        assert_eq!(d.instruction(en), "Scan with your phone.");
        assert_eq!(d.pairing_status(en), "Waiting for approval…");
        assert_ne!(d.heading(en),d.heading(fr));
        assert_eq!(d.heading(fr), fr.word(K::SyncUseAnotherDevice));
        assert_eq!(d.instruction(fr), fr.word(K::LugeScan));
        assert_eq!(d.pairing_status(fr), fr.word(K::TvSignInStatusWaiting));
        assert_eq!(d.code,"KLMN-4821");
        d.scan = false;
        assert_eq!(d.instruction(fr), "Scan with your phone.");
        d.kind = Kind::Profiles;
        d.title = "Who's watching?".into();
        assert_eq!(d.heading(fr), "Who's watching?");
        d.prompt = Some(Prompt::Viewer);
        assert_eq!(d.heading(fr), fr.word(K::ProfilesHeadline));
        d.kind = Kind::Pin;
        assert_eq!(d.heading(fr), "Who's watching?");
    }

    #[test]
    fn phone_approval_hit_targets_use_the_labels_that_are_drawn() {
        let mut p = page(Kind::Code);
        let mut tags = 0;
        for lang in crate::localize::available_for_test() {
            crate::localize::set_viewer(Some(lang));
            tags += 1;
            for expired in [true, false] {
                p.data.error = if expired { "expired".into() } else { String::new() };
                let expected = code_controls(expired, false, false, p.code_top() + 424.0 + p.error_room());
                let boxes = p.boxes();
                assert_eq!(boxes.len(), if expired { 3 } else { 2 });
                assert_eq!(expected.len(), boxes.len());
                for ((area, word), hit) in expected.iter().zip(boxes.iter()) {
                    assert!(!word.is_empty());
                    assert!(area.x >= 415.0 && area.x + area.w <= 1082.0, "{}", lang.tag());
                    assert!(area.act == hit.act && hit.x == area.x && hit.w == area.w && hit.y == area.y);
                }
                assert!(matches!(boxes.last().unwrap().act, Act::Call("changeServer")));
                assert!(matches!(boxes[usize::from(expired)].act, Act::Call("password")));
            }
            let text = lang.word(K::LugeApproveTv);
            let (lines, _) = hint(text);
            assert_eq!(lines.concat().split_whitespace().collect::<String>(), text.split_whitespace().collect::<String>());
        }
        crate::localize::set_viewer(None);
        assert_eq!(tags, 39);
    }
    fn page(kind: Kind) -> Page { Page::new(Step { kind, title: "Finn".into(), ..Step::default() }) }
    #[test]
    fn same_account_code_has_no_change_server_target() {
        let mut p = page(Kind::Code);
        p.data.same_account = true;
        for error in ["", "Expired"] {
            p.data.error = error.into();
            let controls = p.boxes();
            assert!(controls.iter().all(|b| b.act != Act::Call("changeServer")));
            assert!(controls.iter().any(|b| b.act == Act::Call("password")));
            assert_eq!(controls.iter().any(|b| b.act == Act::Call("newCode")), !error.is_empty());
        }
    }

    #[test]
    fn an_address_is_typed_with_the_arrows() {
        let mut p = page(Kind::Server);
        for k in [Key::Ok, Key::Right, Key::Ok, Key::Down, Key::Down, Key::Right, Key::Ok] { p.key(k); }
        assert_eq!(p.typed, "qwc");
        assert_eq!(p.key(Key::Back), Did::Moved);
        for _ in 0..12 { p.key(Key::Right); }
        assert_eq!(p.on, Act::Type("/".into()));
        p.key(Key::Down);
        assert_eq!(p.on, Act::Go);
        assert_eq!(p.key(Key::Ok), Did::Call("server", Some("qw".into())));
        assert_eq!(p.key(Key::Ok), Did::Nothing, "one question at a time");
    }
    #[test]
    fn a_pin_goes_out_with_its_fourth_digit() {
        let mut p = page(Kind::Pin);
        for k in [Key::Ok, Key::Right, Key::Ok, Key::Right, Key::Ok, Key::Left, Key::Left, Key::Down] { p.key(k); }
        assert_eq!(p.key(Key::Ok), Did::Call("pin", Some("1234".into())));
        assert_eq!(p.key(Key::Back), Did::Call("pinBack", None));
    }
    #[test]
    fn a_new_code_cannot_keep_focus_on_the_button_it_replaced() {
        let code = || Step { kind: Kind::Code, ..Step::default() };
        let mut p = Page::new(code());
        p.renew(Step { error: "Expired".into(), ..code() });
        assert_eq!(p.on, Act::Call("newCode"));
        p.renew(code());
        assert_eq!(p.on, Act::Call("changeServer"));
        p.on = Act::Call("password");
        p.renew(code());
        assert_eq!(p.on, Act::Call("password"));
    }

    #[test]
    fn password_keyboard_offers_a_visibility_control() {
        let p = Page::new(Step { kind: Kind::Type, secret: true, ..Step::default() });
        let area = p.boxes().into_iter().find(|b| b.act == Act::Reveal).unwrap();
        assert_eq!(area.y - (CARD.1 + 196.0), REVEAL_INSET);
        assert_eq!(FIELD_HEIGHT - (area.y - (CARD.1 + 196.0)) - area.h, REVEAL_INSET);
        assert_eq!(CARD.0 + FIELD_WIDTH - area.x - area.w, REVEAL_INSET);
        let p = Page::new(Step { kind: Kind::Type, secret: false, ..Step::default() });
        assert!(!p.boxes().iter().any(|b| b.act == Act::Reveal));
    }

    #[test]
    fn password_visibility_is_temporary_and_keeps_focus() {
        let mut p = Page::new(Step { kind: Kind::Type, secret: true, ..Step::default() });
        p.typed = "Example123".into();
        assert!(!p.revealed);
        let index = p.boxes().iter().position(|b| b.act == Act::Reveal).unwrap();
        assert!(p.point(index));
        assert_eq!(p.key(Key::Ok), Did::Moved);
        assert!(p.revealed && p.on == Act::Reveal);
        p.conceal();
        assert!(!p.revealed);
        p.key(Key::Ok);
        assert!(p.revealed);
        p.key(Key::Back);
        assert!(!p.revealed);
        p.key(Key::Ok);
        p.on = Act::Go;
        assert!(matches!(p.key(Key::Ok), Did::Call("typed", Some(_))));
        assert!(!p.revealed);
        p.renew(Step { kind: Kind::Type, secret: true, ..Step::default() });
        assert!(!p.revealed);
    }

    #[test]
    fn a_password_has_capitals_and_signs() {
        let mut p = Page::new(Step { kind: Kind::Type, secret: true, label: "Sign in".into(), ..Step::default() });
        let press = |p: &mut Page, act: Act| { p.on = act; p.key(Key::Ok) };
        for act in [Act::Layer(1), Act::Type("Q".into()), Act::Layer(2), Act::Type("!".into()), Act::Layer(0), Act::Type("a".into())] { press(&mut p, act); }
        assert_eq!(p.typed, "Q!a");
        assert_eq!(press(&mut p, Act::Go), Did::Call("typed", Some("Q!a".into())));
        assert_eq!(p.key(Key::Back), Did::Call("typeBack", None));
    }
}
