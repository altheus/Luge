use super::*;

impl Entry {
    pub(super) fn exclusions(&self, message: &str) {
        let Some(Some(tags)) = self.form(|f| f.tags.clone()) else { return };
        let mut lines = vec![];
        if tags.len() < 50 { lines.push(json!({"label":"Add tag","more":true})); }
        let offset = lines.len();
        for tag in &tags {
            lines.push(json!({"label":tag,"value":"Remove"}));
        }
        if !tags.is_empty() { lines.push(json!({"label":"Clear exclusions","danger":true})); }
        let text = if !message.is_empty() { message } else { "Hide movies and shows with these tags. Save the profile to apply changes." };
        self.panel(json!({"title":"Excluded tags","text":text,"lines":lines}), move |app,n| {
            if n < offset {
                app.ui.close();
                app.type_line(json!({"title":"Excluded tags","text":"Enter one tag","label":"Add"}),
                    |app, answer| {
                        app.editor(true);
                        let Some(answer) = answer else { return app.exclusions("") };
                        let tag = answer.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
                        if tag.is_empty() || tag.chars().count() > 64 || tag.chars().any(char::is_control) {
                            return app.exclusions("Enter a tag of 1 to 64 characters.");
                        }
                        let added = app.form(|f| {
                            let list = f.tags.as_mut()?;
                            if list.len() >= 50 || list.iter().any(|t| t.to_lowercase()==tag) { return None }
                            list.push(tag);
                            Some(())
                        });
                        app.exclusions(if added == Some(Some(())) { "" } else { "That tag is already excluded." });
                    });
            } else if let Some(tag) = tags.get(n-offset) {
                app.form(|f| { if let Some(list) = &mut f.tags { list.retain(|t| t!=tag); } });
                app.exclusions("");
            } else {
                app.panel(json!({"title":"Clear exclusions?","text":"This will remove every excluded tag when you save.",
                    "lines":[{"label":"Cancel"},{"label":"Clear","danger":true}]}), |app, n| {
                    if n==1 { app.form(|f| { if let Some(list) = &mut f.tags { list.clear(); } }); }
                    app.exclusions("");
                }, |app| app.exclusions(""));
            }
        }, |app| app.editor(true));
    }
}
