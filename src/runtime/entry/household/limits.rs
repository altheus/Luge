use super::*;
use crate::localize::{Key, Language};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Caps {
    // None means unsupported. Zero means explicitly unlimited.
    pub age: Option<u8>,
    pub require: Option<bool>,
    pub quality: Option<u16>,
}

#[derive(Clone)]
pub(super) struct Edit {
    target: String,
    baseline: Value,
    original: Caps,
    pub draft: Caps,
    pin: bool,
}

impl Edit {
    pub fn read(data: &Value, proof: &Value, id: &str, viewer: &Value, blocked: bool) -> Option<Self> {
        let primary = text(proof, "id");
        if blocked || primary.trim().is_empty() || id.trim().is_empty() || primary == id
            || viewer["profileId"] == id || viewer["profileIsChild"] == true { return None; }
        let people = rows(&data["profiles"]);
        let unique = |key: &str| {
            let mut found = people.iter().filter(|p| p["id"] == key);
            found.next().filter(|_| found.next().is_none())
        };
        let manager = unique(primary)?;
        let pin = manager["hasPin"].as_bool()?;
        if manager["is_primary"] != true || manager["isChild"] != false
            || people.iter().filter(|p| p["is_primary"] == true).count() != 1
            || (pin && text(proof,"token").trim().is_empty()) { return None; }
        if let Some(active) = viewer["profileId"].as_str() {
            if viewer["profileIsChild"] != false || unique(active)?["isChild"] != false { return None; }
        }
        let row = unique(id)?;
        if row["is_primary"] != false { return None; }
        let require = row["require_advisory_age"].as_bool().filter(|_| data["requireAgeSupported"] == true);
        let age = match row.get("max_advisory_age") {
            Some(Value::Null) => Some(0),
            Some(v) => v.as_u64().filter(|n| (1..=21).contains(n)).map(|n| n as u8),
            None => None,
        }.filter(|_| data["ageSupported"] == true && (data["requireAgeSupported"] != true || require.is_some()));
        let quality = match row.get("max_playback_quality") {
            Some(Value::Null) => Some(0),
            Some(v) if v == "1080p" => Some(1080),
            Some(v) if v == "2160p" => Some(2160),
            _ => None,
        };
        if age.is_none() && quality.is_none() { return None; }
        let original = Caps { age, require: require.filter(|_| age.is_some()), quality };
        // Signed artwork can rotate between the two reads. Compare the
        // target's access controls, not transient presentation data.
        let mut baseline = json!({});
        for key in ["isChild","hasPin","maxContentRating","libraryRestrictionsEnabled",
            "allowedLibraryIds","requestsAllowed","excludedTags"] {
            baseline[key] = row[key].clone();
        }
        Some(Self { target: id.to_owned(), baseline, original, draft: original, pin })
    }

    // Clearing the age clears the rule on the wire, but keep the viewer's
    // choice in the editor in case they select an age again before saving.
    fn proposed(&self) -> Caps {
        let mut next = self.draft;
        if next.age == Some(0) && self.original.age != next.age {
            next.require = next.require.map(|_| false);
        }
        next
    }

    pub fn changed(&self) -> bool { self.original != self.proposed() }

    pub fn matches(&self, other: Option<&Self>, after: bool) -> bool {
        other.is_some_and(|live| live.target == self.target && live.pin == self.pin && (after || live.baseline == self.baseline)
            && live.original == if after { self.proposed() } else { self.original })
    }

    pub fn patch(&self, fields: &mut Value) {
        let next = self.proposed();
        let age = next.age != self.original.age;
        if age { fields["max_advisory_age"] = json!(next.age.filter(|a| *a != 0)); }
        if next.require.is_some() && (next.require != self.original.require || (age && next.age == Some(0))) {
            fields["require_advisory_age"] = json!(next.require);
        }
        if next.quality != self.original.quality {
            fields["max_playback_quality"] = json!(next.quality.filter(|q| *q != 0).map(|q| format!("{q}p")));
        }
    }

    pub fn confirmed(&self) -> Caps { self.original }

}

pub(super) fn label(language: Language, value: u16) -> String {
    match value {
        0 => language.word(Key::LugeLimitNoLimit).into(),
        1080 => "1080p".into(),
        2160 => "4K (2160p)".into(),
        _ => value.to_string(),
    }
}

impl Entry {
    pub(super) fn limit_picker(&self, age: bool) {
        let Some(Some(edit)) = self.form(|f| f.caps.clone()) else { return };
        let language = self.ui.language();
        let (key, selected, values) = if age {
            (Key::LugeLimitAge, edit.draft.age.map(u16::from), (0..=21).collect::<Vec<_>>())
        } else {
            (Key::LugeLimitQuality, edit.draft.quality, vec![0,1080,2160])
        };
        let Some(at) = values.iter().position(|v| Some(*v) == selected) else { return };
        let lines: Vec<_> = values.iter().map(|v| json!({"label":label(language,*v),
            "on":Some(*v)==selected,"round":true})).collect();
        self.panel(json!({"title":language.word(key),"at":at,"lines":lines}), move |app,n| {
            let Some(&v) = values.get(n) else { return };
            app.change(|f| {
                let Some(edit) = &mut f.caps else { return };
                if age {
                    edit.draft.age = Some(v as u8);
                } else { edit.draft.quality = Some(v); }
            }, false);
        }, |app| app.editor(false));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_proven_manager_can_edit_a_distinct_known_target() {
        let proof = json!({"id":"p","token":"proof"});
        let data = json!({"profiles":[{"id":"p","is_primary":true,"hasPin":true,"isChild":false},
            {"id":"t","is_primary":false,"max_playback_quality":null}]});
        let read = |data: &Value, manager: &Value, target, viewer: Value, blocked| {
            Edit::read(data,manager,target,&viewer,blocked)
        };
        assert!(read(&data,&proof,"t",json!({}),false).is_some());
        assert!(read(&data,&proof,"t",json!({}),true).is_none());
        assert!(read(&data,&proof,"t",json!({"profileIsChild":true}),false).is_none());
        assert!(read(&data,&proof,"t",json!({"profileId":"t"}),false).is_none());
        assert!(read(&data,&proof,"p",json!({}),false).is_none());
        assert!(read(&data,&proof,"missing",json!({}),false).is_none());
        assert!(read(&data,&json!({"id":"p"}),"t",json!({}),false).is_none());
        let mut old = data.clone();
        old["profiles"][1].as_object_mut().unwrap().remove("max_playback_quality");
        assert!(read(&old,&proof,"t",json!({}),false).is_none());
        let mut ambiguous = data.clone();
        ambiguous["profiles"].as_array_mut().unwrap().push(data["profiles"][1].clone());
        assert!(read(&ambiguous,&proof,"t",json!({}),false).is_none());
    }
}
