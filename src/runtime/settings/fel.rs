use super::{Action, Editor, Row, Sheet};
use crate::runtime::{picture,ui::VideoSettings};
use serde_json::json;

fn availability(saved: VideoSettings, dv: Option<bool>, parser: Option<bool>) -> &'static str {
    match (saved.hdr && saved.dolby_vision, dv, parser) {
        (false, _, _) => "HDR or Dolby Vision off",
        (_, Some(false), _) => "Dolby Vision unavailable",
        (_, _, Some(false)) => "Parser unavailable",
        (_, Some(true), Some(true)) => "Auto · Parser detected",
        _ => "Auto · Unknown",
    }
}

impl Editor {
    pub(super) fn fel_row(&self) -> Row {
        let saved = self.ui.video_settings(&self.who);
        Row::value("fel-availability", "Dolby Vision Profile 7 FEL",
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
        let screen = match display {
            Some(true) => "The TV reports Dolby Vision support.",
            Some(false) => "The TV reports no Dolby Vision support.",
            None => "TV support is unknown.",
        };
        self.over(Sheet::new(json!({"kind":"read","title":"Dolby Vision Profile 7 FEL","parts":[
            [availability(saved,display,observed),"Auto selects the full enhancement layer for compatible Profile 7 originals when the TV, parser and picture settings allow it.",""],
            ["Dolby Vision",screen,""],
            ["Parser",parser,""],
            ["During playback","Enhancement layer processing and the final picture output are unknown here. A parser check cannot confirm either.",""]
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
                        assert_eq!(label.contains("detected"),hdr && dolby_vision && dv == Some(true) && parser == Some(true));
                        assert!(!label.contains("active"));
                    }
                }
            }
        }
        assert_eq!(availability(saved,None,Some(true)),"Auto · Unknown");
    }
}
