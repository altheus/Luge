//! One event stream per core. Requests return to the same page with its ticket.
//! No credentials or storage handles cross this boundary.
mod rooms;
mod arrange;
mod calendar;
mod inbox;
mod caption_jobs;
mod catalog;
mod tasks;
#[cfg(feature = "player")]
mod theme_music;
mod transport;
pub(crate) mod prefs;
mod account;
mod client;
#[cfg(test)]
pub(crate) use client::fixture as client_fixture;
mod library;
mod titles;
mod ui;
mod details;
mod browse;
mod entry;
mod phone;
pub(crate) mod play;
mod picture;
#[cfg(feature = "player")]
mod lossless;
mod settings;
mod layout;

mod driver;
mod host;

pub(crate) use account::child::{PinReply, PinWork};
#[cfg(any(test, feature = "tv"))]
pub(crate) use account::child as cxgx_child;
#[cfg(any(test, feature = "tv"))]
pub(crate) use account::profile::SetupVisibility;
pub(crate) use driver::Driver;
pub(crate) use host::Native;
pub(crate) use transport::{Reply, Work};

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn page_messages_and_save_requests_match_the_previous_pages() {
        let mut calendar = calendar::Calendar::default();
        let mut arrange = arrange::Arrange::default();
        for (i, line) in include_str!("messages.jsonl").lines().enumerate() {
            let step: Value = serde_json::from_str(line).unwrap();
            let effects = match step["page"].as_str().unwrap() {
                "calendar" => calendar.handle(&step["event"]),
                "arrange" => arrange.handle(&step["event"]),
                _ => panic!("unexpected page in fixture"),
            };
            assert_eq!(Value::Array(effects), step["effects"], "event {}", i + 1);
        }
    }
}

#[cfg(test)]
pub(crate) use play::{recovery_launch, bookmark_page, borrowed_launch, saving_page};

#[cfg(test)]
pub(crate) static DEBUG_TEST: std::sync::Mutex<()> = std::sync::Mutex::new(());
