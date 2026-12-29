use super::*;

#[test]
fn local_p81_is_cancel_first_and_only_for_one_pinned_play() {
    for accept in [false, true] {
        let (_f, play, host, who) = setup();
        play.ui.begin_page("film", "m");
        play.start_ready(who.clone(), movie(), json!(0), json!({"subtitleIndex":2}), watch());
        let n = host.last("open")["n"].clone();
        play.event(&json!({"is":"over","n":n,"how":"back","at":12,"offerP81":"8","sound":4}));
        assert_eq!(host.all("open").len(), 1);
        play.ui.choose(play.ui.current_panel(), usize::from(accept));
        assert_eq!(host.all("open").len(), 1 + usize::from(accept));
        if accept {
            let again = host.last("open");
            assert!(again.get("convert").is_none());
            assert_eq!(again["localP81"], "8");
            assert_eq!(again["start"], 12);
            assert_eq!(again["choices"]["fileId"], "8");
            assert_eq!(again["choices"]["pinsVersion"], true);
            assert_eq!(again["choices"]["audioIndex"], 4);
            assert_eq!(again["choices"]["subtitleIndex"], 2);
        }
        play.start_ready(who, movie(), json!(0), json!({}), watch());
        assert!(host.last("open").get("localP81").is_none());
    }
}
