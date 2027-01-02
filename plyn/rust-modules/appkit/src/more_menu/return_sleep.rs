//! Playback menu rows built from confirmed state. The caller supplies the host's
//! choice identities so the menu need not assign a special duration to Off or End.
use crate::player_hud::web_words::Words;
use plx_ui::table::Row;

/// Bind a press to the exact snapshot drawn by this menu. Consume even a stale
/// press so that a later release cannot act on a replacement offer.
pub fn take_current<T: Eq>(shown: &mut Option<T>, current: Option<T>) -> Option<T> {
    shown.take().filter(|old| Some(old) == current.as_ref())
}

/// Only a landed jump or automatically skipped intro has a receipt. Its lifetime
/// belongs to the provider, independent of the relative-jump burst clock.
pub fn return_row(words: &Words, auto_intro: Option<bool>) -> Option<Row> {
    auto_intro.map(|intro| Row::new(if intro { &words.watch_intro } else { &words.return_position }))
}

pub struct TimerMenu<C> {
    pub root: Row,
    pub choices: Vec<(C, Row)>,
}

const MINUTES: [u16; 7] = [5, 15, 30, 45, 60, 90, 120];

/// A missing confirmation or a choice outside the available set hides the
/// whole control. In particular, never infer Off from an unsupported state.
pub fn timer_menu<C: Eq>(
    words: &Words,
    confirmed: Option<C>,
    off: C,
    minutes: impl Fn(u16) -> C,
    episode_end: Option<C>,
) -> Option<TimerMenu<C>> {
    let confirmed = confirmed?;
    let mut choices = Vec::with_capacity(MINUTES.len() + 2);
    let mut selected = None;
    let mut add = |choice: C, label: String| {
        let checked = choice == confirmed;
        if checked {
            selected = Some(label.clone());
        }
        choices.push((choice, Row::new(label).checked(checked)));
    };
    add(off, words.timer_off.clone());
    for n in MINUTES {
        let label = words.timer_minutes.replacen("{minutes}", &n.to_string(), 1);
        add(minutes(n), label);
    }
    if let Some(end) = episode_end {
        add(end, words.episode_end.clone());
    }
    // A second line leaves the full width for long translated timer names.
    Some(TimerMenu { root: Row::new(&words.sleep_timer).detail(selected?), choices })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    enum Choice { Off, Minutes(u16), End }
    use Choice::*;

    #[test]
    fn only_a_current_receipt_can_be_taken_and_only_once() {
        let words = Words::default();
        assert!(return_row(&words, None).is_none());
        assert_eq!(return_row(&words, Some(false)).unwrap().label, "Return to previous position");
        assert_eq!(return_row(&words, Some(true)).unwrap().label, "Watch intro");
        let landed = Some((4, 17));
        for current in [None, Some((5, 17)), Some((4, 18)), landed] {
            let mut shown = landed;
            assert_eq!(take_current(&mut shown, current), landed.filter(|_| current == landed));
            assert_eq!(take_current(&mut shown, landed), None);
        }
    }

    #[test]
    fn timer_checks_only_the_confirmed_choice_and_keeps_episode_end_conditional() {
        let words = Words::default();
        for end in [None, Some(End)] {
            let expected = [Off, Minutes(5), Minutes(15), Minutes(30), Minutes(45), Minutes(60), Minutes(90), Minutes(120)];
            let all: Vec<_> = expected.into_iter().chain(end).collect();
            for &current in &all {
                let menu = timer_menu(&words, Some(current), Off, Minutes, end).unwrap();
                assert_eq!(menu.choices.iter().map(|(id, _)| *id).collect::<Vec<_>>(), all);
                for (id, row) in menu.choices {
                    assert_eq!(row.checked, id == current);
                    assert_eq!(row.label == menu.root.detail, row.checked);
                }
            }
        }
        for unavailable in [None, Some(End), Some(Minutes(0)), Some(Minutes(17))] {
            assert!(timer_menu(&words, unavailable, Off, Minutes, None).is_none());
        }
        let mut shown = Some((4, Minutes(90)));
        assert!(take_current(&mut shown, Some((4, Off))).is_none());
        assert!(take_current(&mut shown, Some((4, Minutes(90)))).is_none());
    }

    #[test]
    fn timer_respects_local_number_placement_and_right_to_left_units() {
        for (template, expected) in [("{minutes} د", "120 د"), ("{minutes} דק׳", "120 דק׳"),
            ("{minutes}分", "120分"), ("min {minutes}", "min 120")] {
            let words = Words { timer_minutes: template.into(), ..Words::default() };
            let menu = timer_menu(&words, Some(Minutes(120)), Off, Minutes, None).unwrap();
            assert_eq!(menu.root.detail, expected);
            assert_eq!(menu.choices.last().unwrap().1.label, expected);
        }
    }
}
