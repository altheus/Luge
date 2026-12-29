//! Local performance sessions are independent of debug logging and reports.
use super::*;
use crate::perf;

#[derive(Clone, Copy)]
pub(super) enum Command {
    Start,
    Stop,
    View,
    Reset,
}

pub(super) fn group(running: bool, data: bool) -> Group {
    let (label, status, command, hint) = if running {
        ("Stop Measurements", "Running", Command::Stop, "Stop measuring and keep the results in memory on this TV.")
    } else {
        ("Start Measurements", "Off", Command::Start, "Off by default. Results stay in TV memory. Starting clears them.")
    };
    // Stable keys preserve focus and keep status changes out of the row listing.
    Group::new("Local Performance", vec![
        Row::value("diag-measure", label, status, Action::Performance(command))
            .with("caption", hint),
        Row::value("diag-performance", "View Performance", if running { "Snapshot" } else if data { "Last run" } else { "No samples yet" },
            Action::Performance(Command::View))
            .with("caption", "See a snapshot of frame and artwork timings on this TV."),
        Row::value("diag-reset-performance", "Reset Measurements", "", Action::Performance(Command::Reset))
            .with("caption", "Stop measuring and clear the results from memory.")
            .with("dim", !running && !data),
    ])
}

pub(super) fn snapshot(lines: &[String]) -> Sheet {
    let words = if lines.is_empty() { "No samples yet.".into() } else { lines.join("\n") };
    // A read sheet without buttons opens at the top, like the license reader.
    let mut sheet = Sheet::new(json!({
        "kind":"read", "title":"Performance", "buttons":[],
        "parts":[
            ["", "Luge measures frame submissions. It cannot tell which frames the TV showed.\nUse Up and Down to scroll. Press Back to close.", ""],
            ["", words, ""]
        ]
    }), vec![]);
    sheet.performance = true;
    sheet
}

impl Editor {
    pub(super) fn performance(&self, command: Command) {
        if !self.visible() || !self.state.borrow().adult { return }
        match command {
            Command::Start if !perf::enabled() => perf::start(),
            Command::Stop if perf::enabled() => perf::stop(),
            Command::Reset => perf::reset(),
            Command::View => return self.over(snapshot(&perf::summary())),
            _ => {}
        }
        self.draw();
    }
}
