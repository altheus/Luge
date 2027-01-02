//! **The words on Spool's controls, in the viewer's language.** The pages know which that is and have the
//! translations, so they put the words here ([`say`]) and the look is laid out with them.
//! Without any they are English.
use std::sync::{Arc, Mutex};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Words {
    pub episodes: String,
    pub return_title: String,
    pub on_deck: String,
    pub on_deck_failed: String,
    pub loading: String,
    pub retry: String,
    pub empty: String,
    pub refused: String,
    pub play: String,
    pub pause: String,
    pub audio: String,
    pub subtitles: String,
    pub playback: String,
    pub next: String,
    pub stats: String,
    pub chapters: String,
    /// `{time}` is where the clock goes.
    pub ends: String,
    /// `{number}`, for a chapter without a name.
    pub chapter: String,
    pub return_position: String,
    pub watch_intro: String,
    pub episode_end: String,
    pub sleep_timer: String,
    pub timer_off: String,
    /// The catalog's short duration with a single `{minutes}` placeholder.
    pub timer_minutes: String,
}

impl Default for Words {
    fn default() -> Words {
        let s = str::to_owned;
        Words {
            episodes: s("Episodes"),
            return_title: s("Return to {title}"),
            on_deck: s("On Deck"),
            on_deck_failed: s("Something went wrong"),
            loading: s("Loading…"),
            retry: s("Retry"),
            empty: s("None"),
            refused: s("Could not load episodes"),
            play: s("Play"), pause: s("Pause"), audio: s("Audio"), subtitles: s("Subtitles"), playback: s("Playback"),
            next: s("Next episode"), stats: s("Stats"), chapters: s("Chapters"), ends: s("Ends {time}"), chapter: s("Chapter {number}"),
            return_position: s("Return to previous position"), watch_intro: s("Watch intro"),
            episode_end: s("End of episode"), sleep_timer: s("Sleep Timer"),
            timer_off: s("Off"), timer_minutes: s("{minutes}m"),
        }
    }
}

impl Words {
    pub fn shelf(&self, kind: super::command::ShelfKind) -> &str {
        match kind {
            super::command::ShelfKind::Episodes => &self.episodes,
            super::command::ShelfKind::OnDeck => &self.on_deck,
        }
    }

    pub fn ends_at(&self, time: &str) -> String {
        // between Arabic or Hebrew words `9:31 PM` is one thing, read left to right
        let rtl = self.ends.chars().any(|c| matches!(c, '\u{590}'..='\u{8ff}'));
        let time = if rtl { format!("\u{2066}{time}\u{2069}") } else { time.to_owned() };
        self.ends.replacen("{time}", &time, 1)
    }

    /// The name of chapter `i`, counted from 0.
    pub fn chapter_name(&self, title: &str, i: usize) -> String {
        match title.trim() {
            "" => self.chapter.replacen("{number}", &(i + 1).to_string(), 1),
            title => title.to_owned(),
        }
    }
}

static SAID: Mutex<Option<Arc<Words>>> = Mutex::new(None);

pub fn say(words: Words) {
    *SAID.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(words));
}

/// The same `Arc` until other words are said.
pub fn now() -> Arc<Words> {
    SAID.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Arc::default).clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_word_with_a_value_has_it_where_the_language_puts_it() {
        let w = Words { ends: "{time}に終了".into(), chapter: "{number}. fejezet".into(), ..Words::default() };
        assert_eq!(w.ends_at("22:14"), "22:14に終了");
        assert_eq!(Words { ends: "ينتهي {time}".into(), ..Words::default() }.ends_at("9:31 PM"), "ينتهي \u{2066}9:31 PM\u{2069}");
        assert_eq!([w.chapter_name(" ", 2), w.chapter_name("The Door", 2)], ["3. fejezet", "The Door"]);
    }
}
