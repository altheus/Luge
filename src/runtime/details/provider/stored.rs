//! Stored subtitles are authorized for a file independently of provider
//! search. The server’s list order is not the v3 playback inventory order.
use super::{client, display, language, language_name, positive, Client, Error, Session};
use serde::Deserialize;
use std::collections::HashSet;

#[derive(Deserialize)]
struct Reply {
    subtitles: Vec<Row>,
}

#[derive(Deserialize)]
struct Row {
    id: String,
    media_file_id: String,
    provider: String,
    language: String,
    format: String,
    release_name: String,
    hearing_impaired: bool,
}

pub(in crate::runtime::details) struct Track {
    pub(in crate::runtime::details) id: String,
    pub(in crate::runtime::details) language: String,
    pub(in crate::runtime::details) hearing_impaired: bool,
    pub(in crate::runtime::details) label: String,
    pub(in crate::runtime::details) detail: String,
}

pub(in crate::runtime::details) struct Inventory {
    owner: Session,
    file: String,
    tracks: Vec<Track>,
}

impl Inventory {
    // At selection, check the current page and panel ticket in the caller,
    // then recover the row only against its original login, profile and file.
    pub(in crate::runtime::details) fn rows(&self, client: &Client, who: &Session, file: &str)
        -> client::Result<&[Track]> {
        client.check(who)?;
        if !self.owner.same_page_scope(who) || self.file != file { return Err(Error::Changed) }
        Ok(&self.tracks)
    }
}

fn caption(raw: &str, limit: usize, fallback: &str) -> String {
    // Keep names readable but never pass paths, controls or hidden separators
    // through to the display projection, even on older provider adapters.
    if !raw.chars().all(|c| c.is_alphanumeric() || " ._()-[]+,'".contains(c)) {
        return fallback.into();
    }
    display(raw, limit, fallback)
}

// Number only collisions in the safe text the viewer sees. Sort references so
// the list, focus and selection still follow the server's original positions.
fn distinguish_copies(tracks: &mut [Track]) {
    // positive() already requires canonical decimal IDs. Length then digits
    // gives the exact numeric order, even beyond floating-point precision.
    fn key(track: &Track) -> (&str, &str, usize, &str) {
        (&track.label, &track.detail, track.id.len(), &track.id)
    }

    let mut ranked: Vec<_> = tracks.iter_mut().collect();
    ranked.sort_unstable_by(|a, b| key(a).cmp(&key(b)));
    for group in ranked.chunk_by_mut(|a, b| a.label == b.label && a.detail == b.detail) {
        if group.len() > 1 {
            for (i, track) in group.iter_mut().enumerate() {
                track.detail.insert_str(0, &format!("Copy {} · ", i + 1));
            }
        }
    }
}

pub(in crate::runtime::details) async fn list(client: &Client, who: &Session, file: &str)
    -> client::Result<Inventory> {
    if !positive(file) { return Err(Error::invalid()) }
    let data = client.get(who, format!("/subtitles/{file}")).await?;
    let reply: Reply = serde_json::from_value(data).map_err(|_| Error::invalid())?;
    let mut ids = HashSet::new();
    let mut tracks = Vec::with_capacity(reply.subtitles.len());
    for row in reply.subtitles {
        // A stored track can have a language that cannot be a preference.
        let metadata_only = matches!(row.language.to_ascii_lowercase().as_str(), "" | "und" | "zxx" | "mis" | "mul");
        if row.media_file_id != file || !positive(&row.id) || !ids.insert(row.id.clone())
            || (!metadata_only && !language(&row.language)) {
            return Err(Error::invalid());
        }
        let mut parts = vec![match row.language.to_ascii_lowercase().as_str() {
            "mul" => "Multiple languages".into(),
            "zxx" => "No dialogue".into(),
            "" | "und" | "mis" => "Unknown language".into(),
            _ => language_name(&row.language),
        }];
        if row.hearing_impaired { parts.push("SDH".into()); }
        parts.push(caption(&row.provider, 32, "Stored"));
        if matches!(row.format.as_str(), "srt" | "vtt" | "ass" | "ssa" | "sub") {
            parts.push(row.format.to_ascii_uppercase());
        }
        tracks.push(Track {
            id: row.id, language: row.language, hearing_impaired: row.hearing_impaired,
            label: caption(&row.release_name, 80, "Subtitle"), detail: parts.join(" · "),
        });
    }
    distinguish_copies(&mut tracks);
    Ok(Inventory { owner: who.clone(), file: file.into(), tracks })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::{client::fixture::{viewer, Fixture, HOME}, transport::Work};
    use serde_json::{json, Value};

    fn fixture() -> Value {
        json!({"subtitles":[{"id":"7","media_file_id":"42","provider":"example","language":"en",
            "format":"srt","release_name":"","score":0,"hearing_impaired":false,
            "created_at":"2026-01-02T03:04:05.678Z","timing":{"offset_ms":0,"scale":1}}]})
    }

    fn read(f: &mut Fixture, status: u16, data: Value) -> client::Result<Inventory> {
        let who = f.client.session().unwrap();
        let reply = f.launch(move |c| async move { list(&c, &who, "42").await });
        let (id, Work::Fetch { method, url, body, .. }) = f.fetch() else { unreachable!() };
        assert_eq!(method, "GET");
        assert_eq!(url, format!("{HOME}/api/v2/subtitles/42"));
        assert!(body.is_empty());
        f.answer(id, status, data);
        assert!(f.io.take().is_none());
        reply.take()
    }

    #[test]
    fn subtitle_boundary_language_metadata_is_independent_of_preferences() {
        let mut f = Fixture::new(viewer());
        let mut data = fixture();
        for (id, tag) in [("8", "und"), ("9", "mul")] {
            let mut row = data["subtitles"][0].clone();
            row["id"] = id.into();
            row["language"] = tag.into();
            data["subtitles"].as_array_mut().unwrap().push(row);
        }
        let found = read(&mut f, 200, data).unwrap();
        assert_eq!(found.tracks.iter().map(|t| t.language.as_str()).collect::<Vec<_>>(), ["en", "und", "mul"]);
    }

    #[test]
    fn stored_copy_numbers_follow_exact_ids_after_reversal() {
        let mut f = Fixture::new(viewer());
        let row = fixture()["subtitles"][0].clone();
        let make = |id: &str, label: &str, sdh: bool| {
            let mut item = row.clone();
            item["id"] = id.into();
            item["release_name"] = label.into();
            item["hearing_impaired"] = sdh.into();
            item
        };
        // These adjacent IDs round to the same f64. The first is the larger.
        let mut cases = [
            (make("9007199254740996", "Festival", false), "Festival", "Copy 2 · English · example · SRT"),
            (make("8", "Festival", true), "Festival", "English · SDH · example · SRT"),
            (make("9007199254740995", "Festival", false), "Festival", "Copy 1 · English · example · SRT"),
            (make("7", "Encore", false), "Encore", "English · example · SRT"),
            // Distinct unsafe names collapse to the same safe label.
            (make("10", "bad/name", false), "Subtitle", "Copy 2 · English · example · SRT"),
            (make("9", "bad:name", false), "Subtitle", "Copy 1 · English · example · SRT"),
        ];
        for _ in 0..2 {
            let rows: Vec<_> = cases.iter().map(|(item, _, _)| item).collect();
            let inventory = read(&mut f, 200, json!({"subtitles":rows})).unwrap();
            assert_eq!(inventory.tracks.len(), cases.len());
            for (track, (item, label, detail)) in inventory.tracks.iter().zip(&cases) {
                assert_eq!(track.id, item["id"].as_str().unwrap());
                assert_eq!(track.label, *label);
                assert_eq!(track.detail, *detail);
            }
            cases.reverse();
        }
    }

    #[test]
    fn exact_ids_follow_rows_even_when_names_match_and_order_changes() {
        let mut f = Fixture::new(viewer());
        let who = f.client.session().unwrap();
        let mut data = fixture();
        let mut extra = data["subtitles"][0].clone();
        extra["id"] = "9007199254740993".into();
        extra["language"] = "pt-BR".into();
        extra["hearing_impaired"] = true.into();
        data["subtitles"].as_array_mut().unwrap().push(extra);
        for index in [1, 0] {
            let inventory = read(&mut f, 200, data.clone()).unwrap();
            let rows = inventory.rows(&f.client, &who, "42").unwrap();
            assert_eq!(rows.len(), 2);
            assert_eq!(rows[0].label, rows[1].label);
            assert_eq!(rows[1-index].id, "7");
            assert_eq!(rows[index].id, "9007199254740993");
            assert_eq!(rows[index].language, "pt-BR");
            assert!(rows[index].hearing_impaired);
            assert_eq!(rows[index].detail, "Brazilian Portuguese · SDH · example · SRT");
            data["subtitles"].as_array_mut().unwrap().reverse();
        }
    }

    #[test]
    fn malformed_or_cross_file_lists_fail_closed_and_empty_is_distinct() {
        let mut f = Fixture::new(viewer());
        let empty = read(&mut f, 200, json!({"subtitles":[]})).unwrap();
        assert!(empty.tracks.is_empty());
        assert!(read(&mut f, 403, fixture()).is_err());
        assert!(read(&mut f, 200, json!({})).is_err());
        for (key, bad) in [("id", json!(7)), ("id", json!("07")), ("id", json!("0")),
            ("id", json!("9223372036854775808")), ("media_file_id", json!("43")),
            ("hearing_impaired", json!(1)), ("language", json!("en?"))] {
            let mut data = fixture();
            data["subtitles"][0][key] = bad;
            assert!(read(&mut f, 200, data).is_err());
        }
        let row = fixture()["subtitles"][0].clone();
        assert!(read(&mut f, 200, json!({"subtitles":[row,row]})).is_err());
        let who = f.client.session().unwrap();
        let invalid = f.launch(move |c| async move { list(&c, &who, "42/7").await });
        assert!(invalid.take().is_err() && f.io.take().is_none());
    }

    #[test]
    fn results_expire_with_the_viewer_and_do_not_disclose_untrusted_text() {
        let mut f = Fixture::new(viewer());
        let who = f.client.session().unwrap();
        let mut data = fixture();
        let row = &mut data["subtitles"][0];
        row["release_name"] = "Bearer\tfixture".into();
        row["provider"] = "https://example.test/fixture".into();
        row["format"] = "fixture?".into();
        let inventory = read(&mut f, 200, data).unwrap();
        let tracks = inventory.rows(&f.client, &who, "42").unwrap();
        assert_eq!(tracks[0].label, "Subtitle");
        assert_eq!(tracks[0].detail, "English · Stored");
        assert!(inventory.rows(&f.client, &who, "43").is_err());
        let mut next = viewer();
        next["profileId"] = "other".into();
        f.replace(next);
        assert!(inventory.rows(&f.client, &who, "42").is_err());
        assert!(inventory.rows(&f.client, &f.client.session().unwrap(), "42").is_err());
    }
}
