use super::*;

impl Editor {
    pub(super) fn caption(&self, s: &State, key: &str) -> Option<String> {
        let words = match key {
            "subtitle-appearance-reset" => "Return to the initial caption style and full brightness for every video format.",
            k if k.starts_with("subtitle-appearance-") => if s.device_captions() {
                "This style applies to your profile on this TV."
            } else { "All devices that follow your profile use this style." },
            k if k.starts_with("subtitle-brightness-") => "Adjust the colour intensity of captions in this video format. Opacity stays the same.",
            k if k.starts_with("child-pin") => return Some(format!("Protect Settings and profile switching for children on this TV. Home can still exit {}.", app())),
            k if k.starts_with("account-") => "Manage this TV’s sign-in for the selected account.",
            k if k.starts_with("player.video_skip_") => "Set how far the remote and video controls jump for this profile.",
            k if k.starts_with("player.audiobook_skip_") => "Set the jump length for audiobook controls on this profile.",
            k if k.starts_with("use-profile-") => "Remove this TV’s override and follow the profile again.",
            "profile-launch" => rows::launch(&self.ui).2,
            "subtitle-device-only" => if s.device_captions() { "Turn off to restore the profile’s subtitle style and brightness." }
                else { "Turn on to adjust subtitles separately on this TV." },
            ART | "ui.title_art.all" if s.saving.contains(ART) => "Saving title art…",
            "ui.title_art.all" => if s.sources.get(ART).is_some_and(|v| v == "profile") {
                "This profile shares the title artwork choice across devices."
            } else { "This TV has its own title artwork choice." },
            QUALITY => return Some(resolution_words(&s.value(QUALITY))),
            "fel-availability" => "See what Luge found the last time it played a Profile 7 film.",
            "signal-info" => "Find the source frame rate, decoder readings and motion settings during playback.",
            "picture-output" => "See which formats the TV reports and how your HDR and Dolby Vision choices affect playback.",
            #[cfg(feature = "player")]
            "receiver-output" => {
                use crate::runtime::lossless;
                lossless::reason(lossless::status(), lossless::mode(&self.ui))
            }
            #[cfg(feature = "player")]
            "dts-enabler" => "Find DTS Enabler in Homebrew Channel on a supported rooted TV. Turn it on separately in DTS Enabler.",
            "force-audio-passthrough" => match local::local_force_audio_passthrough(&self.ui.saved().store.borrow()) {
                "off" => "Luge won’t send TrueHD or DTS-HD to the receiver. The TV still handles Dolby Digital, DD+ and DTS.",
                "dts" => "Luge always sends DTS-HD and DTS:X over eARC. If they can’t be sent, the film plays with decoded sound.",
                "dts_truehd" => "Luge always sends TrueHD, Atmos, DTS-HD and DTS:X over eARC. If one can’t be sent, the film plays with decoded sound.",
                _ => "Luge sends every format your receiver supports and decodes the rest.",
            },
            "dolby-vision-profile7" => if local::profile7_always(&self.ui.saved().store.borrow()) {
                "Luge tries both layers of the selected FEL film even if TV support is unconfirmed. This doesn’t change which version plays."
            } else { "Luge uses the full enhancement layer when a film has one. Other Profile 7 films play in Dolby Vision 8.1." },
            META => "Choose the language Silo should look for when filling in title details and artwork.",
            BOOKS => "Include audiobook libraries in this TV’s navigation.",
            LANGUAGE => "Choose the language to look for when subtitles start automatically.",
            MODE => "Auto uses full subtitles when the soundtrack differs from your chosen language.",
            FORCED => "Allow short translations in the audio language even with subtitles off.",
            "subtitles-after-skip-back" => "Replay up to 30 seconds with captions. They disappear when you reach the point you left.",
            "home-sections" => "Pick and arrange rows on Home and in library recommendations.",
            "reduce-motion" => "Skip fades and sliding transitions on this TV.",
            ART => "Use a title’s logo when artwork is available.",
            IMAGES => "Keep episode pictures hidden until you begin watching.",
            DESCRIPTIONS => "Reveal an episode’s synopsis once you start it.",
            RATE => "Set a limit for clients that request conversions. This player streams original files.",
            BUFFER => "Choose how Silo can respond to buffering on clients that support quality changes.",
            "playback-learned-limit" => "Clear the speed limit Silo learned from recent interruptions.",
            "playback-connection-speed" => "Check the connection between this TV and your Silo server.",
            AUDIO => "Prefer this soundtrack language unless you picked a specific track.",
            "next-episode" => "Continue automatically, wait for a choice or stop after each episode.",
            RECAP => "Jump past recaps when the server marks their start and end.",
            CREDITS => "Move past the closing credits when Silo has marked them.",
            INTRO => "Choose whether to play the opening, offer a skip or jump straight to the episode.",
            PROMPT => "Choose when the next episode appears on screen.",
            REWIND => "Replay a few seconds for context when you resume.",
            PASSOUT => "Choose how many consecutive episodes play before a check-in.",
            "missing-episodes" => "Show gaps for episodes that have aired but are absent from this library.",
            HDR => crate::runtime::picture::hdr_help(self.ui.video_settings(&self.who)),
            VISION => crate::runtime::picture::dv_help(self.ui.video_settings(&self.who)),
            "reset-playback" => "Remove playback overrides for this TV. Keep subtitle and hardware choices.",
            "playback-advanced" => "HDR, Dolby Vision and receiver passthrough.",
            "playback-advanced-back" => "Return to the main playback controls.",
            "acknowledgements" => return Some(format!("The services whose data {} shows, and {}'s license.", app(), app())),
            "source-code" => "Matching source and build instructions",
            "report-problem" => "Scan with your phone to review a bug report that includes the app version.",
            "diag-debug-logging" | "diag-view-logs" => "Keep diagnostic messages on this TV until you clear them.",
            _ => return None,
        };
        Some(words.into())
    }
}
