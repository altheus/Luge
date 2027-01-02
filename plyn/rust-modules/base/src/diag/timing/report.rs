//! Derive a local readout from a single snapshot. Never fill gaps from a
//! different attempt, or sum durations for overlapping phases.
use super::{Reason, Record, Snapshot, Step, Ticket};

type Row = (&'static str, String);
const UNKNOWN: &str = "Unknown · L3-U01";

fn why(reason: Reason) -> String {
    format!("{} · {}", reason.description(), reason.code())
}

struct Operation<'a> {
    rows: &'a [Record],
    ticket: Ticket,
}

impl Operation<'_> {
    fn time(&self, step: Step) -> Option<u32> {
        let mut rows = self.rows.iter().filter(|r| r.ticket == self.ticket && r.step == step);
        let ms = rows.next()?.ms;
        rows.next().is_none().then_some(ms)
    }

    fn elapsed(&self, from: Step, to: Step) -> String {
        match self.time(to).and_then(|end| end.checked_sub(self.time(from)?)) {
            Some(ms) => format!("{ms} ms"),
            None => UNKNOWN.to_owned(),
        }
    }

    fn spans(&self, steps: &[(&str, Step)], from: Step) -> String {
        let mut previous = from;
        let mut parts = Vec::new();
        for &(name, step) in steps {
            parts.push(format!("{name} {}", self.elapsed(previous, step)));
            previous = step;
        }
        parts.join(" · ")
    }
}

impl Snapshot {
    pub fn report(&self) -> Vec<Row> {
        use Step::*;
        let mut out = Vec::new();
        if self.lost != 0 { out.push(("Incomplete", format!("{} missing", self.lost))); }
        let Some(last) = self.rows.last() else {
            out.push(("Debug", "No playback timings yet.".into()));
            return out;
        };
        let start = Operation { rows: &self.rows, ticket: Ticket { op: 0, ..last.ticket } };
        let observed = self.rows.iter().filter(|r| r.ticket.order() == start.ticket.order());
        let choice = observed.clone().find_map(|r| match r.step {
            Choice { copy, copies, reason } => {
                let info = if copy > 0 && copy <= copies {
                    format!("{copy} of {copies} · {}", why(reason))
                } else { UNKNOWN.to_owned() };
                out.push(("Copy", info));
                Some(r.step)
            }
            _ => None,
        });
        if choice.is_none() { out.push(("Copy", UNKNOWN.to_owned())); }
        let outcome = observed.clone().rev().find_map(|r| match r.step {
            Refused(reason) => Some(("Refused", why(reason))),
            Cancelled => Some(("Cancelled", why(Reason::Cancelled))),
            Fallback(reason) => Some(("Change", why(reason))),
            _ => None,
        });
        if let Some(row) = outcome { out.push(row); }
        out.push(("Play to picture", start.elapsed(Intent, Picture)));
        out.push(("Start", start.spans(&[("Request", Request), ("Answer", Answer)], Intent)));
        if let Some(chosen) = choice {
            out.push(("Selection", start.spans(&[("Choose", chosen), ("Route", Route)], Answer)));
        }
        out.push(("Player", start.spans(&[("Load", Open), ("Fill", Prime), ("Show", Picture)], Route)));
        if last.ticket.op != 0 {
            let skip = Operation { rows: &self.rows, ticket: last.ticket };
            out.push(("Last skip", skip.elapsed(Intent, Picture)));
            let dispatched = skip.elapsed(Intent, Dispatch);
            if skip.time(Closing).is_some() {
                out.push(("Dispatch", format!("{dispatched} · To close {}", skip.elapsed(Dispatch, Closing))));
                out.push(("Reload", skip.spans(&[("Close", Closed), ("Load", Source)], Closing)));
                out.push(("Find", skip.elapsed(Source, Key)));
            } else if skip.time(InPlace).is_some() {
                out.push(("Dispatch", format!("{dispatched} · In place · No reload")));
                out.push(("Find", skip.elapsed(Dispatch, Key)));
            } else {
                out.push(("Dispatch", dispatched));
                out.push(("Seek path", UNKNOWN.into()));
            }
            out.push(("Landing", skip.spans(&[("Refill", Prime), ("Show", Picture)], Key)));
        }
        out.push(("Receiver input", UNKNOWN.into()));
        out.push(("Video drops", UNKNOWN.into()));
        out
    }
}
