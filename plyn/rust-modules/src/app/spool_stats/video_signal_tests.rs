use super::signal::*;
use plx_media::spool::SignalRate;
use plx_playback_contract::feed::VideoSignal;
use std::time::{Duration, Instant};

#[test]
fn video_signal_rate_labels_keep_the_original_time_base_and_precision() {
    for (n,d) in [(24000,1001),(24,1),(25,1),(50,1),(30000,1001),(60000,1001)] {
        let expected = if d == 1 { format!("{n} fps") } else { format!("{n}/{d} fps") };
        assert_eq!(rate(Some(SignalRate::Ratio(n,d))),expected);
    }
    assert_eq!(rate(Some(SignalRate::Variable)),"Variable");
    assert_eq!(rate(Some(SignalRate::Decimal { units:239760, places:4 })),"23.9760 fps");
    for bad in [None, Some(SignalRate::Ratio(10,0)), Some(SignalRate::Ratio(0,10)),
        Some(SignalRate::Decimal { units:23976, places:255 })] {
        assert_eq!(rate(bad),"Unknown");
    }
}

fn batch(start: Instant, second: u64) -> VideoSignal {
    VideoSignal { epoch: 9, revision: 1, bound: true,
        last: Some(start+Duration::from_secs(second)), batches: 1+second*5,
        shown: 3+second*24, ..VideoSignal::default() }
}

#[test]
fn video_signal_counts_displayed_frames_excluding_the_first_batch() {
    let now=Instant::now();
    let mut time=Window::default();
    for second in 0..4 {
        let f=batch(now,second);
        assert!(time.observe(f,f.last.unwrap()).is_none());
    }
    let f=batch(now,4);
    let point=time.observe(f,f.last.unwrap()).unwrap();
    assert_eq!((point.frames,point.interval),(96,Duration::from_secs(4)));
    assert_eq!(point.text(),"~24.000 fps (96 in 4.00 s)");
    assert_eq!(drops(f,f.last.unwrap()),"Unknown");
    let mut f=batch(now,5);
    f.last_drop=f.last;
    f.drop_events=1;
    assert_eq!(drops(f,f.last.unwrap()),"0 reported");
    f.drops=3;
    assert_eq!(drops(f,f.last.unwrap()),"3 reported");
    assert_eq!(drops(f,now+Duration::from_secs(9)),"Unknown");
    assert!(time.observe(f,now+Duration::from_secs(9)).is_none());
}

#[test]
fn video_signal_drops_old_windows_on_bind_pause_seek_gaps_or_new_playback() {
    let start=Instant::now();
    for reset in 0..7 {
        let mut time=Window::default();
        for sec in 0..=4 {
            let f=batch(start,sec);
            assert_eq!(time.observe(f,f.last.unwrap()).is_some(),sec==4);
        }
        let mut f=batch(start,5);
        match reset {
            0 => f.bound=false,
            1 => f.epoch+=1,
            2 => f.revision+=1,
            3 => f.shown=1,
            4 => f=batch(start,8),
            5 => f.batches=1,
            _ => f.last=None,
        }
        assert!(time.observe(f,start+Duration::from_secs(if reset==4 {8} else {5})).is_none());
    }
}

#[test]
fn video_signal_a_late_picture_read_cannot_cross_a_feed_or_a_return() {
    use plx_os::tv::signal::Picture;
    let start=Instant::now();
    let mut panel=Panel::default();
    let old=(1,3);
    let current=(1,4);
    let snap=Picture { width:1920,height:1080, ..Picture::default() };
    panel.accept(old,start,Some(snap),old,start);
    assert_eq!(panel.picture(old,start),Some(snap));
    assert!(panel.picture(current,start).is_none());
    assert!(panel.picture(old,start+Duration::from_secs(6)).is_none());
    panel.accept(old,start,Some(snap),current,start);
    assert!(panel.picture(current,start).is_none());
    panel.accept(old,start,Some(snap),old,start+Duration::from_secs(3));
    assert!(panel.picture(old,start+Duration::from_secs(3)).is_none());
    panel.accept(old,start,Some(snap),old,start);
    panel.clear();
    assert!(panel.picture(old,start).is_none());
}
