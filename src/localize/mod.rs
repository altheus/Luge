//! Luge controls only. Never look up or translate text supplied by a viewer or server.
use icu_locale::Locale;
use icu_plurals::{PluralCategory, PluralRules};
use std::sync::OnceLock;

#[rustfmt::skip]
mod table;
mod settings;
pub(crate) use table::Key;
use table::{EPISODES, LANGUAGES, MISSING_EPISODES, WORDS};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Language(u8);

const ENGLISH: Language = Language(0);

pub(crate) fn supported_languages() -> impl Iterator<Item = Language> {
    (0..LANGUAGES.len()).map(|i| Language(i as u8))
}

pub(crate) const APP_LANGUAGE: &str = "ui.app_language";

pub(crate) fn preference(rows: &serde_json::Value) -> Option<Language> {
    Language::lookup(rows[APP_LANGUAGE]["value"].as_str()?)
}

fn fallback(local: &'static str, english: &'static str) -> &'static str {
    if local.is_empty() { english } else { local }
}

impl Language {
    pub(crate) fn lookup(tag: &str) -> Option<Self> {
        if tag.len() > 64 || !tag.is_ascii() || tag.bytes().any(|b| b.is_ascii_control()) {
            return None;
        }
        let id = tag.replace('_', "-").parse::<Locale>().ok()?.id;
        let region = id.region.as_ref().map(|r| r.as_str());
        let target = match id.language.as_str() {
            "zh" => match id.script.as_ref().map(|s| s.as_str()) {
                Some("Hant") => "zh-Hant",
                Some("Hans") => "zh-Hans",
                None if matches!(region, Some("TW" | "HK" | "MO")) => "zh-Hant",
                _ => "zh-Hans",
            },
            "pt" if region == Some("PT") => "pt-PT",
            "pt" => "pt-BR",
            "no" => "nb",
            "iw" => "he",
            "in" => "id",
            tag => tag,
        };
        LANGUAGES.iter().position(|v| v.0 == target).map(|i| Self(i as u8))
    }

    fn from_device(tv: Option<&str>) -> Self {
        // Only a system locale may carry the POSIX encoding/modifier suffix.
        tv.filter(|s| s.len() <= 64 && s.is_ascii() && !s.bytes().any(|b| b.is_ascii_control()))
            .and_then(|s| s.trim().split(['.', '@']).next())
            .and_then(Self::lookup)
            .unwrap_or(ENGLISH)
    }

    #[cfg(test)]
    fn resolve(viewer: Option<&str>, tv: Option<&str>) -> Self {
        viewer.and_then(Self::lookup).unwrap_or_else(|| Self::from_device(tv))
    }

    #[cfg(test)]
    pub(crate) fn resolve_for_test(tag: &str) -> Self {
        Self::lookup(tag).unwrap()
    }

    pub(crate) fn caption(self, key: Key, original: &str) -> &str {
        if self == ENGLISH { return original; }
        let translated = WORDS[self.0 as usize][key as usize];
        if translated.is_empty() { original } else { translated }
    }

    pub(crate) fn tag(self) -> &'static str { LANGUAGES[self.0 as usize].0 }

    pub(crate) fn watched_action(self, seen: bool) -> &'static str {
        if seen { self.caption(Key::MenuCardMarkUnwatched, "Mark as Unwatched") }
        else { self.caption(Key::MenuCardMarkWatched, "Mark as Watched") }
    }

    pub(crate) fn favorite_action(self, liked: bool) -> &'static str {
        if liked { self.caption(Key::DetailFavoriteRemove, "Remove from Favorites") }
        else { self.caption(Key::DetailFavoriteAdd, "Add to Favorites") }
    }

    pub(crate) fn watchlist_action(self, listed: bool) -> &'static str {
        if listed { self.caption(Key::DetailWatchlistRemove, "Remove from Watchlist") }
        else { self.caption(Key::CardMenuAddWatchlist, "Add to Watchlist") }
    }

    pub(crate) fn rtl(self) -> bool { LANGUAGES[self.0 as usize].1 }

    pub(crate) fn word(self, key: Key) -> &'static str {
        fallback(WORDS[self.0 as usize][key as usize], WORDS[0][key as usize])
    }

    pub(crate) fn sign_in(self, name: &str) -> String {
        self.word(Key::SignInCodeHeadline).replacen("{server}", name, 1)
    }

    pub(crate) fn season(self, n: u64) -> String {
        self.word(Key::DetailSeason).replacen("{number}", &n.to_string(), 1)
    }

    fn plural(self, n: u64) -> usize {
        static RULES: [OnceLock<PluralRules>; LANGUAGES.len()] =
            [const { OnceLock::new() }; LANGUAGES.len()];
        let rules = RULES[self.0 as usize].get_or_init(|| {
            // Generated tags are validated by the catalogue tests, never viewer input.
            let locale = self.tag().parse::<Locale>().expect("catalogue locale");
            PluralRules::try_new_cardinal(locale.into()).expect("bundled plural rules")
        });
        match rules.category_for(n) {
            PluralCategory::Zero => 0,
            PluralCategory::One => 1,
            PluralCategory::Two => 2,
            PluralCategory::Few => 3,
            PluralCategory::Many => 4,
            PluralCategory::Other => 5,
        }
    }

    pub(crate) fn episodes(self, n: u64) -> String {
        self.counted(n, &EPISODES)
    }

    pub(crate) fn missing_episodes(self, n: u64) -> String {
        self.counted(n, &MISSING_EPISODES)
    }

    fn counted(self, n: u64, labels: &'static [[&'static str; 6]]) -> String {
        let local = labels[self.0 as usize][self.plural(n)];
        let pattern = fallback(local, labels[0][if n == 1 { 1 } else { 5 }]);
        pattern.replacen("{count_text}", &n.to_string(), 1)
    }
}


// The renderer lives on its own thread. The core sends a small validated
// language identifier. No session, server text or storage reaches this cell.
thread_local! {
    static VIEWER: std::cell::Cell<Option<Language>> = const { std::cell::Cell::new(None) };
}

pub(crate) fn set_viewer(choice: Option<Language>) {
    VIEWER.with(|slot| slot.set(choice));
}

pub(crate) fn device() -> Language {
    #[cfg(feature = "player")]
    {
        static TV: OnceLock<Language> = OnceLock::new();
        // A core request may finish before the player has read the OS locale.
        // Leave the cache empty until the player has a device language.
        if let Some(selected) = TV.get() { return *selected; }
        let Some(tag) = plx_os::i18n::device_ui_tag() else { return ENGLISH };
        *TV.get_or_init(|| Language::from_device(Some(tag)))
    }
    #[cfg(not(feature = "player"))]
    {
        static SCRIPT: OnceLock<Language> = OnceLock::new();
        *SCRIPT.get_or_init(|| Language::from_device(std::env::var("PLXNATIVE_LOCALE").ok().as_deref()))
    }
}

pub(crate) fn active() -> Language {
    VIEWER.with(|slot| slot.get()).unwrap_or_else(device)
}

pub(crate) fn label(key: Key, original: &'static str) -> &'static str {
    active().caption(key, original)
}

#[cfg(test)]
pub(crate) fn available_for_test() -> impl Iterator<Item=Language> {
    supported_languages()
}

#[cfg(test)]
mod tests;
