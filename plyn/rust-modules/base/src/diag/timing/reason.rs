//! Every decision has a local, spoken code. There is deliberately no field
//! for a driver message, a server reply or a media identifier.
macro_rules! reasons {
    ($($name:ident => ($code:literal, $description:literal)),+ $(,)?) => {
        #[derive(Clone, Copy, PartialEq, Eq, Debug)]
        pub enum Reason { $($name),+ }

        impl Reason {
            pub fn code(self) -> &'static str { match self { $(Self::$name => $code),+ } }
            pub fn description(self) -> &'static str { match self { $(Self::$name => $description),+ } }
        }

        #[test]
        fn report_codes_are_distinct() {
            let all = [$($code),+];
            for (n, code) in all.iter().enumerate() {
                assert!(code.starts_with("L3-") && code.len() == 6);
                assert!(!all[..n].contains(code));
            }
        }
    };
}

reasons! {
    Watch => ("L3-S01", "Couldn’t read playback details"),
    MissingAudio => ("L3-A01", "That mix is missing. Choose another in Options."),
    Cancelled => ("L3-S02", "Playback cancelled"),
    Cannot => ("L3-S03", "No compatible route"),
    Rejected => ("L3-S04", "The server refused this copy"),
    NoPlan => ("L3-S05", "No playback plan"),
    AudioFallback => ("L3-A02", "Saved mix unavailable. Using the main track."),
    ViewerPick => ("L3-C01", "Selected copy"),
    Fidelity => ("L3-C02", "Preferred picture format"),
    Resolution => ("L3-C03", "Best resolution for this limit"),
    Bitrate => ("L3-C04", "Higher bitrate at equal resolution"),
    Incompatible => ("L3-C06", "Another copy was incompatible"),
    OnlyCopy => ("L3-C07", "Only copy in this edition"),
    NativeCopy => ("L3-C08", "Compatible copy avoids repackaging"),
    Timeout => ("L3-E01", "Timed out"),
    ReceiverLost => ("L3-E02", "Receiver disconnected"),
    DecodeFailed => ("L3-E03", "Decoder failed"),
    NetworkFailed => ("L3-E04", "Connection failed"),
    MainAudio => ("L3-A03", "Main soundtrack"),
    LocalConversion => ("L3-R01", "Converted on this TV"),
    ServerConversion => ("L3-R02", "Converted by the server"),
    Unknown => ("L3-U01", "Unknown"),
}
