//! Translate values only in their own control. Usernames, track names,
//! server choices and saved settings never pass through a global text lookup.
use super::{Key, Language, ENGLISH};

impl Language {
    pub(crate) fn setting<'a>(self, key: &str, value: &'a str) -> &'a str {
        let word = match (key, value) {
            ("profile-launch", "Automatic") => Key::SettingsProfileLaunchAutomatic,
            ("force-audio-passthrough", "Automatic") => Key::SettingsAudioSurroundAutomatic,
            ("receiver-output", "Unconfirmed") => Key::LugeUnconfirmed,
            ("dolby-vision-profile7", "Automatic") => Key::PlayerSettingsAutomatic,
            ("dolby-vision-profile7", "Always") => Key::SettingsSubtitlesModeAlways,
            ("catalog.metadata_language", "Library default") => Key::SettingsManifestCatalogMetadataLanguageUnsetLabel,
            ("playback.subtitle_language", "None") => Key::DetailNone,
            ("playback.subtitle_mode", "Auto") => Key::DetailAuto,
            ("playback.subtitle_mode", "Always") => Key::SettingsSubtitlesModeAlways,
            ("playback.subtitle_mode", "Off") => Key::OptionsOff,
            ("subtitle-appearance-backgroundStyle", "None") => Key::SettingsSubtitlesStyleNone,
            ("subtitle-appearance-backgroundStyle", "Outline") => Key::SettingsSubtitlesStyleOutline,
            ("subtitle-appearance-backgroundStyle", "Box") => Key::SettingsSubtitlesStyleBox,
            ("subtitle-appearance-backgroundStyle", "Shadow") => Key::PlayerSubtitlesBackgroundShadow,
            ("subtitle-appearance-position", "Top") => Key::SettingsSubtitlesPositionTop,
            ("subtitle-appearance-position", "Lower Third") => Key::SettingsSubtitlesPositionLowerThird,
            ("subtitle-appearance-position", "Bottom") => Key::SettingsSubtitlesPositionBottom,
            ("subtitle-appearance-fontColor" | "subtitle-appearance-backgroundColor" |
             "subtitle-appearance-textOutlineColor", name) => match name {
                "White" => Key::SettingsSubtitlesColorWhite,
                "Yellow" => Key::SettingsSubtitlesColorYellow,
                "Green" => Key::SettingsSubtitlesColorGreen,
                "Cyan" => Key::SettingsSubtitlesColorCyan,
                "Magenta" => Key::SettingsSubtitlesColorMagenta,
                "Red" => Key::SettingsSubtitlesColorRed,
                "Blue" => Key::SettingsSubtitlesColorBlue,
                "Gray" => Key::SettingsSubtitlesColorGray,
                "Black" => Key::SettingsSubtitlesColorBlack,
                "Dark Gray" => Key::SettingsSubtitlesColorDarkGray,
                "Dark Red" => Key::SettingsSubtitlesColorDarkRed,
                "Dark Green" => Key::SettingsSubtitlesColorDarkGreen,
                "Navy" => Key::SettingsSubtitlesColorNavy,
                _ => return value,
            },
            _ => return value,
        };
        self.caption(word, value)
    }

    pub(crate) fn picture_status(self, value: &str) -> String {
        if self == ENGLISH { return value.into() }
        match value {
            "HDR unconfirmed" => self.word(Key::PlayerStatsDynamicRangeUnconfirmed).replacen("{range}", "HDR", 1),
            "Auto · Dolby Vision" | "Auto · HDR10" | "Auto · SDR" =>
                value.replacen("Auto", self.word(Key::DetailAuto), 1),
            "SDR · HDR off" => format!("SDR · HDR {}", self.word(Key::OptionsOff)),
            _ => value.into(),
        }
    }

    #[cfg(feature = "player")]
    pub(crate) fn sound_format(self, name: &str, output: &str) -> (String, String) {
        if self == ENGLISH { return (name.into(), output.into()) }
        let name = match name {
            "Dolby Digital, DD+ and DD+ Atmos" => "Dolby Digital · DD+ · DD+ Atmos".into(),
            "TrueHD and TrueHD Atmos" => "TrueHD · TrueHD Atmos".into(),
            "DTS-HD and DTS:X" => "DTS-HD · DTS:X".into(),
            "Multichannel FLAC, ALAC and PCM" => format!("{} · FLAC, ALAC, PCM", self.word(Key::LugeMultichannel)),
            _ => name.into(),
        };
        let output = match output {
            "Stereo" => self.word(Key::DetailStereo),
            "LG sound settings" => self.word(Key::LugeLgSound),
            _ => output,
        };
        (name, output.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_known_local_values_are_translated_and_originals_stay_intact() {
        for lang in super::super::available_for_test() {
            assert_eq!(lang.setting("account", "Automatic"), "Automatic");
            assert_eq!(lang.setting("playback.audio_language", "None"), "None");
            assert_eq!(lang.setting("subtitle-appearance-fontColor", "#998877"), "#998877");
            let hdr = lang.picture_status("HDR unconfirmed");
            assert!(hdr.contains("HDR") && !hdr.contains("{range}"));
            assert_eq!(lang.picture_status("Dolby Vision"), "Dolby Vision");
        }
        let ar = Language::resolve_for_test("ar");
        assert_ne!(ar.setting("playback.subtitle_mode", "Always"), "Always");
        assert_ne!(ar.setting("receiver-output", "Unconfirmed"), "Unconfirmed");
        assert_eq!(ENGLISH.setting("force-audio-passthrough", "Automatic"), "Automatic");
        #[cfg(feature = "player")]
        {
            let (name, output) = ar.sound_format("Multichannel FLAC, ALAC and PCM", "Stereo");
            assert!(name.contains("FLAC") && name.contains("ALAC") && name.contains("PCM"));
            assert_eq!(output, ar.word(Key::DetailStereo));
        }
    }
}
