use super::*;

#[test]
fn an_unusable_enhancement_layer_plays_on_in_8_1_for_one_pinned_play() {
    for audio in [false, true] {
        let (_f, play, host, who) = setup();
        play.ui.begin_page("film", "m");
        play.start_ready(who.clone(), movie(), json!(0), json!({"subtitleIndex":2}), watch());
        let n = host.last("open")["n"].clone();
        play.event(&json!({"is":"over","n":n,"how":"back","at":12,"offerP81":"8","sound":4,"recoveryUsed":true,
            "p81Mix":["truehd"],"localAudio":audio}));
        assert_eq!(host.all("open").len(), 2, "no question first");
        let again = host.last("open");
        assert!(again.get("convert").is_none());
        assert_eq!(again["localP81"], "8");
        assert_eq!(again["recoveryUsed"], true);
        assert_eq!(again.get("localAudio").is_some(), audio);
        if audio { assert_eq!(again["audioMix"], json!(["truehd"])); }
        assert_eq!(again["start"], 12);
        assert_eq!(again["choices"]["fileId"], "8");
        assert_eq!(again["choices"]["pinsVersion"], true);
        assert_eq!(again["choices"]["audioIndex"], 4);
        assert_eq!(again["choices"]["subtitleIndex"], 2);
        play.start_ready(who, movie(), json!(0), json!({}), watch());
        assert!(host.last("open").get("localP81").is_none());
    }
}
