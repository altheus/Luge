use super::{Action, Editor, Row, Sheet};
use crate::runtime::{picture,ui::VideoSettings};
use serde_json::json;

fn availability(saved: VideoSettings, dv: Option<bool>, parser: Option<bool>) -> &'static str {
    match (saved.hdr && saved.dolby_vision, dv, parser) {
        (false, _, _) => "HDR or Dolby Vision off",
        (_, Some(false), _) => "Dolby Vision unavailable",
        (_, _, Some(false)) => "Plays in 8.1",
        (_, Some(true), Some(true)) => "Ready",
        _ => "Not checked yet",
    }
}

impl Editor {
    pub(super) fn fel_row(&self) -> Row {
        let saved = self.ui.video_settings(&self.who);
        Row::value("fel-availability", "Profile 7 Details",
            availability(saved, picture::display().dv, plx_base::fel::observed()), Action::Fel)
    }

    pub(super) fn fel_details(&self) {
        let saved = self.ui.video_settings(&self.who);
        let display = picture::display().dv;
        let observed = plx_base::fel::observed();
        let parser = match observed {
            Some(true) => "Detected at the last playback check.",
            Some(false) => "Unavailable at the last playback check.",
            None => "Unknown until playback checks the bundled parser.",
        };
        let last = match plx_base::fel::outcome() {
            plx_base::fel::Outcome::BothLayers => "Both layers reached the decoder.",
            plx_base::fel::Outcome::NoFullLayer => "No full enhancement layer found, so it played in Dolby Vision 8.1.",
            plx_base::fel::Outcome::Unknown => "Unknown until a Profile 7 film plays.",
        };
        let screen = match display {
            Some(true) => "The TV reports Dolby Vision support.",
            Some(false) => "The TV reports no Dolby Vision support.",
            None => "TV support is unknown.",
        };
        self.over(Sheet::new(json!({"kind":"read","title":"Profile 7 Details","parts":[
            [availability(saved,display,observed),"Luge plays both layers when a film has a full enhancement layer (FEL). A film with a minimal layer (MEL) plays in Dolby Vision 8.1, with no picture detail lost.",""],
            ["Dolby Vision",screen,""],
            ["Parser",parser,""],
            ["Last film",last,""]
        ],"buttons":[]}), vec![]));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fel_eligibility_needs_both_picture_settings_display_support_and_an_observed_parser() {
        let saved = VideoSettings::default();
        for hdr in [true,false] {
            for dolby_vision in [true,false] {
                for dv in [None, Some(false), Some(true)] {
                    for parser in [None, Some(false), Some(true)] {
                        let label = availability(VideoSettings{hdr,dolby_vision},dv,parser);
                        assert_eq!((label == "Ready"),hdr && dolby_vision && dv == Some(true) && parser == Some(true));
                        assert!(!label.contains("active"));
                    }
                }
            }
        }
        assert_eq!(availability(saved,None,Some(true)),"Not checked yet");
    }
}
