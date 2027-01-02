//! A line and its callback share a revision. Copy the callback before invoking
//! it so it can replace the panel, close it or switch viewers immediately.
use super::Ui;
use serde_json::{json, Value};
use std::rc::Rc;

pub(super) struct Panel {
    revision: u64,
    title: String,
    selectable: Vec<bool>,
    choose: Rc<dyn Fn(usize)>,
    input: Option<Rc<dyn Fn(&str)>>,
    back: Option<Rc<dyn Fn()>>,
}

fn string<'a>(object: &'a Value, key: &str) -> &'a str {
    object[key].as_str().unwrap_or_default()
}

fn project(line: &Value) -> Value {
    let tick = match (line["selected"].as_bool(), line["on"].as_bool()) {
        (Some(true), _) => 4,
        (Some(false), _) => 3,
        (None, Some(true)) => 2,
        (None, Some(false)) => 1,
        (None, None) => 0,
    };
    json!({
        "label":string(line,"label"), "value":string(line,"value"), "under":string(line,"under"),
        "heading":line["heading"] == true, "more":line["more"] == true, "tick":tick,
        "round":line["round"] == true, "danger":line["danger"] == true,
    })
}

impl Ui {
    pub fn panel(&self, list: Value, choose: impl Fn(usize) + 'static, back: Option<Rc<dyn Fn()>>) -> u64 {
        let revision = self.0.revision.get() + 1;
        self.0.revision.set(revision);
        let lines: Vec<_> = list["lines"].as_array().into_iter().flatten().map(project).collect();
        let title = string(&list, "title");
        // Keep the controller identity stable when a translated caption is shown.
        let caption = list["caption"].as_str().unwrap_or(title);
        let shown = Panel {
            title: title.into(), revision, choose: Rc::new(choose), back, input: None,
            selectable: lines.iter().map(|line| line["heading"] != true).collect(),
        };
        self.0.panel.replace(Some(shown));
        let mut frame = json!({
            "action_menu":list["action_menu"] == true,
            "revision":revision, "reset":list["resetFocus"] == true, "at":list["at"].as_i64().unwrap_or(-1),
            "eyebrow":string(&list,"eyebrow"), "title":caption, "text":string(&list,"text"), "lines":lines,
        });
        if let Some(input) = list.get("input") { frame["input"] = input.clone(); }
        self.page("panel", "", frame);
        revision
    }

    pub(crate) fn panel_text(&self, title: &str, text: &str, value: &str, label: &str,
        submit: impl Fn(&str) + 'static, back: Rc<dyn Fn()>) {
        let version = self.panel(json!({"title":title,"input":{"kind":"type","title":title,
            "text":text,"value":value,"label":label}}), |_| {}, Some(back));
        if let Some(panel) = self.0.panel.borrow_mut().as_mut().filter(|p| p.revision == version) {
            panel.input = Some(Rc::new(submit));
        }
    }

    pub(crate) fn submit_panel_text(&self, revision: u64, value: &str) {
        if value.len() > 200 || value.chars().any(char::is_control) { return }
        let action = self.0.panel.borrow().as_ref().filter(|p| p.revision == revision)
            .and_then(|p| p.input.clone());
        if let Some(action) = action { action(value) }
    }

    pub fn current_panel(&self) -> u64 {
        self.0.panel.borrow().as_ref().map_or(0, |p| p.revision)
    }
    pub fn panel_is(&self, title: &str) -> bool {
        self.0.panel.borrow().as_ref().is_some_and(|p| p.title == title)
    }
    pub fn choose(&self, revision: u64, index: usize) {
        let run = self.0.panel.borrow().as_ref()
            .filter(|p| revision == p.revision && p.selectable.get(index) == Some(&true))
            .map(|p| p.choose.clone());
        if let Some(run) = run { run(index) }
    }
    pub fn panel_back(&self, revision: u64) {
        let back = {
            let shown = self.0.panel.borrow();
            let Some(p) = shown.as_ref().filter(|p| p.revision == revision) else { return };
            p.back.clone()
        };
        if let Some(run) = back { run() } else { self.close() }
    }
    pub fn close(&self) {
        if self.0.panel.take().is_some() { self.page("panel", "", Value::Null) }
    }

    pub fn ask(&self, title: &str, text: &str, yes: &str, run: impl Fn() + 'static, no: &str, danger: bool) {
        let ui = self.clone();
        let list = json!({"title":title,"text":text,"at":0,
            "lines":[{"label":no},{"label":yes,"danger":danger}]});
        self.panel(list, move |index| {
            ui.close();
            if index == 1 { run() }
        }, None);
    }
}
