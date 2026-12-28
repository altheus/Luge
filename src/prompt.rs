//! The player's current button, shared with the phone thread. Visibility and
//! the action itself stay on the drawing thread. A frame never waits for a phone.
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

type Button = (&'static str, i64, i64);
#[derive(Default)]
struct Shown {
    order: String,
    button: Option<Button>,
    seconds: Option<u32>,
    serial: u64,
    pressed: bool,
    spent: bool,
}

#[derive(Clone, Default)]
pub struct Prompt(Arc<Mutex<Shown>>);
impl Prompt {
    /// Called by the player each frame. Retire a press if the button, its
    /// segment, or the film changed before the frame that would have used it.
    #[cfg(any(feature = "player", test))]
    pub fn frame(&self, order: &str, button: Option<Button>, seconds: Option<u32>) -> bool {
        let Ok(mut shown) = self.0.try_lock() else { return false };
        if shown.button != button || shown.order != order {
            shown.order.clear();
            shown.order.push_str(order);
            shown.button = button;
            shown.pressed = false;
            shown.spent = false;
            shown.serial = shown.serial.wrapping_add(1);
        }
        shown.seconds = seconds;
        std::mem::take(&mut shown.pressed)
    }

    pub fn actions(&self, order: &str) -> Vec<Value> {
        let Some((name, serial, seconds)) = self.0.lock().ok().and_then(|shown| {
            shown.button.filter(|_| shown.order == order && !shown.spent).map(|(name, _, _)| (name, shown.serial, shown.seconds))
        }) else { return Vec::new() };
        let mut action = json!({"id":serial.to_string(), "name":name});
        if let Some(s) = seconds { action["remainingSeconds"] = s.into() }
        vec![action]
    }

    pub fn press(&self, order: &str, id: &str) -> bool {
        let Ok(mut shown) = self.0.lock() else { return false };
        if shown.order != order || shown.button.is_none() || shown.spent || shown.serial.to_string() != id { return false }
        shown.pressed = true;
        shown.spent = true;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn one_press_per_offer_even_when_the_countdown_changes() {
        let p = Prompt::default();
        let next = Some(("play_next", 15, 20));
        assert!(!p.frame("first", next, Some(4)));
        let id = p.actions("first")[0]["id"].as_str().unwrap().to_string();
        assert!(!p.frame("first", next, Some(3)));
        assert_eq!(p.actions("first"), [json!({"id":id, "name":"play_next", "remainingSeconds":3})]);
        assert!(p.actions("second").is_empty());
        assert!(!p.press("second", &id));
        assert!(p.press("first", &id));
        assert!(p.actions("first").is_empty());
        assert!(!p.press("first", &id));
        assert!(p.frame("first", next, Some(2)));
        assert!(!p.frame("first", next, Some(2)));
        assert!(!p.press("first", &id));
    }
    #[test]
    fn a_queued_press_dies_with_the_prompt_even_if_the_same_film_seeks_back() {
        let p = Prompt::default();
        let skip = Some(("skip_intro", 2, 20));
        for (order, offer) in [("A", None), ("A", Some(("skip_intro", 2, 21))), ("B", skip)] {
            p.frame("A", skip, None);
            let one = &p.actions("A")[0];
            assert_eq!(one["name"], "skip_intro");
            let id = one["id"].as_str().unwrap();
            assert!(p.press("A", id));
            assert!(!p.frame(order, offer, None));
            assert!(!p.frame("A", skip, None));
            assert!(!p.press("A", id));
        }
    }
}
