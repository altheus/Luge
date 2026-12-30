//! Fixed groups only. A change of foreground surface breaks the interval
//! chain, even if a different animation continues behind the new surface.
use super::Times;
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Surface {
    Home, Browse, Detail, Episodes, Navigation, Menu, Settings, Arrange, Player, Picker,
}
use Surface::*;

const GROUPS: [(Surface, &str); 10] = [
    (Home, "Home"), (Browse, "Browse"), (Detail, "Detail"), (Episodes, "Episodes"),
    (Navigation, "Top navigation"), (Menu, "Menus"), (Settings, "Settings"),
    (Arrange, "Arrange"), (Player, "Player controls"), (Picker, "Player picker"),
];

impl Surface {
    pub(super) fn player(self) -> bool { matches!(self, Player | Picker) }
}

#[derive(Default)]
pub(super) struct Group {
    pub first: Times,
    pub settled: Times,
    pub changed: u64,
    intervals: Times,
    periods: u64,
    late: u64,
}
impl Group {
    pub fn add(&mut self, elapsed: Duration, period: Option<Duration>) {
        self.intervals.add(elapsed);
        if let Some(p) = period {
            self.periods += 1;
            if elapsed > p + p / 2 { self.late += 1 }
        }
    }
}

#[derive(Default)]
pub(super) struct Groups([Group; GROUPS.len()]);
impl Groups {
    pub fn at(&mut self, surface: Surface) -> &mut Group { &mut self.0[surface as usize] }
    pub fn report(&self, out: &mut Vec<String>) {
        let mut missing = vec![];
        out.push("Foreground surfaces · median / 95th / worst (ms)".into());
        out.push("Slow compares active intervals to that surface’s own median.".into());
        for (surface, label) in GROUPS {
            let g = &self.0[surface as usize];
            if g.intervals.count + g.first.count + g.changed == 0 {
                missing.push(label);
                continue
            }
            out.push(g.intervals.line(&format!("{label} frames")));
            if g.intervals.count != 0 { out.push(g.intervals.stalls(label)); }
            if g.periods != 0 {
                out.push(format!("{label} late vs refresh · {} of {}", g.late, g.periods));
            }
            out.push(g.first.line(&format!("{label} first feedback")));
            out.push(g.settled.line(&format!("{label} settled")));
            if g.changed != 0 { out.push(format!("{label} interrupted · {}", g.changed)); }
        }
        if !missing.is_empty() { out.push(format!("No samples · {}", missing.join(", "))); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::perf::Session;
    use std::time::Instant;

    #[test]
    fn surfaces_cannot_join_intervals_or_borrow_another_surfaces_focus() {
        let start = Instant::now();
        let at = |n| start + Duration::from_millis(n);
        let mut s = Session::new(start);
        s.input(start, false);
        for (ms, surface, active) in [(12, Home, true), (28, Home, true), (350, Menu, true), (372, Menu, false)] {
            s.view = surface;
            s.frame = Some(super::super::PageFrame::new(active, active, true));
            s.submit(at(ms), None, false);
        }
        assert_eq!((s.frames.count, s.frames.worst), (2, 22000));
        assert_eq!(s.groups.at(Home).first.worst, 12000);
        assert_eq!(s.groups.at(Home).changed, 1);
        assert_eq!(s.groups.at(Menu).settled.count, 0);
        assert_eq!(s.finish.count, 0);
    }

    #[test]
    fn picker_focus_finishes_even_while_an_unrelated_fade_is_running() {
        let start = Instant::now();
        let at = |n| start + Duration::from_millis(n);
        let mut s = Session::new(start);
        s.input(start, true);
        for (ms, active, focus, picker) in [(8,true,true,true),(25,true,false,true),
            (41,false,false,true),(105,true,false,false),(123,false,false,false)] {
            s.present(at(ms), None, active, focus, picker);
        }
        assert_eq!(s.groups.at(Picker).settled.worst, 25000);
        assert_eq!(s.groups.at(Picker).intervals.count, 2);
        assert_eq!(s.groups.at(Player).intervals.worst, 18000);
        assert_eq!(s.hud.count, 3);
        assert!(s.summary().join(" ").contains("Player picker settled · n=1"));
    }
}
