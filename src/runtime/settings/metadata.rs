use super::*;
use std::collections::BTreeSet;

const ORIGINAL: &str = "x-silo-original";

impl State {
    pub(super) fn metadata_rows(&self) -> Vec<Row> {
        let mut rows: Vec<_> = self.plain(META, "Metadata Language").into_iter().collect();
        if self.remote(EXCEPTIONS) && self.has(META) {
            if let Some(map) = self.values[EXCEPTIONS].as_object() {
                rows.push(Row::value(EXCEPTIONS, "Language Exceptions", &map.len().to_string(),
                    Action::Exceptions(None)));
            }
        }
        rows
    }
}

impl Editor {
    pub(super) fn exceptions(&self, source: Option<String>) {
        let s = self.state.borrow();
        let Some(map) = s.values[EXCEPTIONS].as_object() else { return };
        let choices = s.choices(META, &s.values[META], false);
        let mut rows = vec![];
        let title = if let Some(code) = source {
            let options = [Choice::new("Use Metadata Language", Value::Null),
                Choice::new("Original Language", ORIGINAL)];
            for choice in options.into_iter().chain(choices.into_iter().filter(|c| c.value.is_string())) {
                let mut next = map.clone();
                let selected = map.get(&code).unwrap_or(&Value::Null) == &choice.value;
                if choice.value.is_null() { next.remove(&code); }
                else { next.insert(code.clone(), choice.value.clone()); }
                rows.push((choice, selected, Action::Save(EXCEPTIONS, Value::Object(next))));
            }
            format!("Metadata for {} titles", language::language_name(&code))
        } else {
            let mut codes: BTreeSet<_> = map.keys().cloned().collect();
            for choice in choices {
                let code = text(&choice.value).split(['-', '_']).next().unwrap_or_default().to_ascii_lowercase();
                if (2..=3).contains(&code.len()) && code.bytes().all(|b| b.is_ascii_lowercase()) {
                    codes.insert(code);
                }
            }
            for code in codes {
                let detail = match map.get(&code).and_then(Value::as_str) {
                    Some(ORIGINAL) => "Original Language".into(),
                    Some(tag) => language::language_name(tag),
                    None => "Use Metadata Language".into(),
                };
                let choice = Choice::new(language::language_name(&code), &code[..]).detail(detail);
                rows.push((choice, false, Action::Exceptions(Some(code))));
            }
            "Original Language".into()
        };
        drop(s);
        self.pick(&title, rows);
    }
}
